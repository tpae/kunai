//! IPNS records (https://specs.ipfs.tech/ipns/ipns-record/), signed by the
//! pin key. Kunai writes V1+V2 compatible records, as Kubo does by default.

use crate::cids::Cid;
use crate::keys::{PinKey, verify_sig};
use crate::pinid::PinId;
use crate::util::{get_varint, parse_rfc3339, put_varint, rfc3339};
use crate::{Error, Result};
use serde::Deserialize;

/// 100 years. DHT nodes drop records after 48 hours regardless, so validity
/// only bounds how long a record stays usable if nobody can re-sign it.
pub const DEFAULT_VALIDITY_SECS: u64 = 100 * 365 * 24 * 3600;
/// Cache hint for resolvers: 5 minutes, in nanoseconds.
pub const DEFAULT_TTL_NS: u64 = 300 * 1_000_000_000;
pub const MAX_IPNS_RECORD: usize = 10 * 1024;

const SIG_V2_PREFIX: &[u8] = b"ipns-signature:";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IpnsRecord {
    pub value: Vec<u8>,
    pub validity: Vec<u8>,
    pub sequence: u64,
    pub ttl: u64,
    pub data: Vec<u8>,
    pub sig_v1: Option<Vec<u8>>,
    pub sig_v2: Vec<u8>,
    pub pub_key: Option<Vec<u8>>,
}

/// The verified content of an IPNS record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IpnsInfo {
    pub value: String,
    pub head: Cid,
    pub sequence: u64,
    pub eol: u64,
    pub ttl_ns: u64,
}

fn cbor_head(out: &mut Vec<u8>, major: u8, v: u64) {
    let m = major << 5;
    match v {
        0..=23 => out.push(m | v as u8),
        24..=0xff => out.extend([m | 24, v as u8]),
        0x100..=0xffff => {
            out.push(m | 25);
            out.extend((v as u16).to_be_bytes())
        }
        0x1_0000..=0xffff_ffff => {
            out.push(m | 26);
            out.extend((v as u32).to_be_bytes())
        }
        _ => {
            out.push(m | 27);
            out.extend(v.to_be_bytes())
        }
    }
}

fn cbor_text(out: &mut Vec<u8>, s: &str) {
    cbor_head(out, 3, s.len() as u64);
    out.extend_from_slice(s.as_bytes());
}

fn cbor_bytes(out: &mut Vec<u8>, b: &[u8]) {
    cbor_head(out, 2, b.len() as u64);
    out.extend_from_slice(b);
}

/// The DAG-CBOR `data` field, keys in canonical (length-first) order:
/// TTL, Value, Sequence, Validity, ValidityType.
fn data_cbor(value: &[u8], validity: &[u8], sequence: u64, ttl: u64) -> Vec<u8> {
    let mut d = Vec::new();
    cbor_head(&mut d, 5, 5);
    cbor_text(&mut d, "TTL");
    cbor_head(&mut d, 0, ttl);
    cbor_text(&mut d, "Value");
    cbor_bytes(&mut d, value);
    cbor_text(&mut d, "Sequence");
    cbor_head(&mut d, 0, sequence);
    cbor_text(&mut d, "Validity");
    cbor_bytes(&mut d, validity);
    cbor_text(&mut d, "ValidityType");
    cbor_head(&mut d, 0, 0);
    d
}

fn pb_bytes(out: &mut Vec<u8>, field: u64, b: &[u8]) {
    put_varint(out, field << 3 | 2);
    put_varint(out, b.len() as u64);
    out.extend_from_slice(b);
}
fn pb_varint(out: &mut Vec<u8>, field: u64, v: u64) {
    put_varint(out, field << 3);
    put_varint(out, v);
}

impl IpnsRecord {
    /// Build and sign a record pointing at `/ipfs/<head>`.
    pub fn sign(key: &PinKey, head: &Cid, sequence: u64, eol_unix: u64, ttl_ns: u64) -> Self {
        let value = format!("/ipfs/{head}").into_bytes();
        let validity = rfc3339(eol_unix).into_bytes();
        let data = data_cbor(&value, &validity, sequence, ttl_ns);
        let mut m2 = SIG_V2_PREFIX.to_vec();
        m2.extend_from_slice(&data);
        let sig_v2 = key.sign(&m2).to_vec();
        // V1 signature: value ‖ validity ‖ "EOL".
        let mut m1 = value.clone();
        m1.extend_from_slice(&validity);
        m1.extend_from_slice(b"EOL");
        let sig_v1 = Some(key.sign(&m1).to_vec());
        IpnsRecord { value, validity, sequence, ttl: ttl_ns, data, sig_v1, sig_v2, pub_key: None }
    }

    /// Protobuf `IpnsEntry`, fields in number order.
    pub fn encode(&self) -> Vec<u8> {
        let mut o = Vec::new();
        pb_bytes(&mut o, 1, &self.value);
        if let Some(s) = &self.sig_v1 {
            pb_bytes(&mut o, 2, s);
        }
        pb_varint(&mut o, 3, 0);
        pb_bytes(&mut o, 4, &self.validity);
        pb_varint(&mut o, 5, self.sequence);
        pb_varint(&mut o, 6, self.ttl);
        if let Some(k) = &self.pub_key {
            pb_bytes(&mut o, 7, k);
        }
        pb_bytes(&mut o, 8, &self.sig_v2);
        pb_bytes(&mut o, 9, &self.data);
        o
    }

    /// The TTL in the signed data, in seconds: the copy that counts, and the
    /// only one a record with no V1 signature has.
    pub fn signed_ttl(&self) -> Option<u64> {
        #[derive(serde::Deserialize)]
        struct Data {
            #[serde(rename = "TTL")]
            ttl: u64,
        }
        serde_ipld_dagcbor::from_slice::<Data>(&self.data).ok().map(|d| d.ttl / 1_000_000_000)
    }

    pub fn decode(buf: &[u8]) -> Result<Self> {
        if buf.len() > MAX_IPNS_RECORD {
            return Err(Error::TooLarge("ipns record".into()));
        }
        let mut r = IpnsRecord {
            value: vec![], validity: vec![], sequence: 0, ttl: 0, data: vec![],
            sig_v1: None, sig_v2: vec![], pub_key: None,
        };
        let mut p = 0;
        while p < buf.len() {
            let tag = get_varint(buf, &mut p)?;
            let (field, wt) = (tag >> 3, tag & 7);
            match wt {
                0 => {
                    let v = get_varint(buf, &mut p)?;
                    match field {
                        5 => r.sequence = v,
                        6 => r.ttl = v,
                        _ => {}
                    }
                }
                2 => {
                    let len = get_varint(buf, &mut p)? as usize;
                    let end = p.checked_add(len).filter(|e| *e <= buf.len())
                        .ok_or_else(|| Error::Encoding("ipns: truncated".into()))?;
                    let b = buf[p..end].to_vec();
                    p = end;
                    match field {
                        1 => r.value = b,
                        2 => r.sig_v1 = Some(b),
                        4 => r.validity = b,
                        7 => r.pub_key = Some(b),
                        8 => r.sig_v2 = b,
                        9 => r.data = b,
                        _ => {}
                    }
                }
                _ => return Err(Error::Encoding("ipns: unsupported wire type".into())),
            }
        }
        Ok(r)
    }

    /// Verify the V2 signature against the pin key, check that the signed
    /// data matches the protobuf fields, and check expiry against `now`.
    pub fn verify(&self, pin: &PinId, now: u64) -> Result<IpnsInfo> {
        let mut m2 = SIG_V2_PREFIX.to_vec();
        m2.extend_from_slice(&self.data);
        verify_sig(pin.public(), &m2, &self.sig_v2, "ipns record")?;
        #[derive(Deserialize)]
        struct Data {
            #[serde(rename = "Value", with = "serde_bytes")]
            value: Vec<u8>,
            #[serde(rename = "Validity", with = "serde_bytes")]
            validity: Vec<u8>,
            #[serde(rename = "ValidityType")]
            validity_type: u64,
            #[serde(rename = "Sequence")]
            sequence: u64,
            #[serde(rename = "TTL", default)]
            ttl: u64,
        }
        let d: Data = serde_ipld_dagcbor::from_slice(&self.data).map_err(|e| Error::Record(format!("ipns data: {e}")))?;
        if d.validity_type != 0 {
            return Err(Error::Record("ipns: only EOL validity is supported".into()));
        }
        // V1 fields, when present, must agree with the signed data.
        if (!self.value.is_empty() && self.value != d.value)
            || (!self.validity.is_empty() && self.validity != d.validity)
            || (self.sequence != 0 && self.sequence != d.sequence)
        {
            return Err(Error::Record("ipns: protobuf fields disagree with signed data".into()));
        }
        let validity = String::from_utf8(d.validity).map_err(|_| Error::Record("ipns: validity".into()))?;
        let eol = parse_rfc3339(&validity)?;
        if eol < now {
            return Err(Error::Expired(format!("ipns record expired at {validity}")));
        }
        let value = String::from_utf8(d.value).map_err(|_| Error::Record("ipns: value".into()))?;
        let head = value
            .strip_prefix("/ipfs/")
            .ok_or_else(|| Error::Record("ipns: value must be /ipfs/<cid>".into()))
            .and_then(crate::cids::parse)?;
        Ok(IpnsInfo { value, head, sequence: d.sequence, eol, ttl_ns: d.ttl })
    }
}
