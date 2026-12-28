//! Two OpenTimestamps calendars and two sources of Bitcoin block headers, as
//! far as kunai asks them, on ports of this machine. A block here has a header
//! with a Merkle root and a time, and no work in it.
#![allow(dead_code, reason = "every test file has this module, and each uses a part of it")]

use kunai_core::cids::sha256;
use kunai_core::util::put_varint;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// What a server does with a request.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mood {
    Well,
    /// Answers 503.
    Down,
    /// Takes the request and says nothing.
    Silent,
    /// A calendar: names another calendar. A source: has other headers.
    Lies,
    /// Sends whoever asks somewhere else.
    Redirects,
}

#[derive(Default)]
struct Block {
    header: Vec<u8>,
    /// What leads from each value to the root: before, after.
    paths: BTreeMap<Vec<u8>, (Vec<u8>, Vec<u8>)>,
}

#[derive(Default)]
struct World {
    waiting: Vec<Vec<u8>>,
    blocks: BTreeMap<u64, Block>,
    /// Every request as it came: which server, its head and its body.
    asked: Vec<(usize, String, Vec<u8>)>,
}

pub struct Sky {
    world: Arc<Mutex<World>>,
    moods: Arc<Mutex<[Mood; 4]>>,
    at: Vec<String>,
}

const PENDING: &[u8] = b"\x00\x83\xdf\xe3\x0d\x2e\xf9\x0c\x8e";
const BITCOIN: &[u8] = b"\x00\x05\x88\x96\x0d\x73\xd7\x19\x01";

fn sized(b: &[u8]) -> Vec<u8> {
    let mut out = vec![];
    put_varint(&mut out, b.len() as u64);
    [out, b.to_vec()].concat()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

fn hash_of(header: &[u8]) -> String {
    hex(&sha256(&sha256(header)).into_iter().rev().collect::<Vec<_>>())
}

impl Sky {
    pub fn new() -> Sky {
        let ls: Vec<TcpListener> = (0..4).map(|_| TcpListener::bind("127.0.0.1:0").unwrap()).collect();
        let s = Sky {
            world: Default::default(),
            moods: Arc::new(Mutex::new([Mood::Well; 4])),
            at: ls.iter().map(|l| format!("http://{}", l.local_addr().unwrap())).collect(),
        };
        for (i, l) in ls.into_iter().enumerate() {
            let (world, moods, me) = (s.world.clone(), s.moods.clone(), s.at[i].clone());
            std::thread::spawn(move || {
                for c in l.incoming().flatten() {
                    let (world, moods, me) = (world.clone(), moods.clone(), me.clone());
                    std::thread::spawn(move || serve(c, i, &me, &world, &moods));
                }
            });
        }
        s
    }
    pub fn calendars(&self) -> String {
        self.at[..2].join(",")
    }
    pub fn sources(&self) -> String {
        self.at[2..].join(",")
    }
    /// 0 and 1 are the calendars, 2 and 3 the sources.
    pub fn mood(&self, i: usize, m: Mood) {
        self.moods.lock().unwrap()[i] = m;
    }
    /// All that waits is in this block.
    pub fn confirm(&self, height: u64, time: u32) {
        let mut w = self.world.lock().unwrap();
        let leaves = std::mem::take(&mut w.waiting);
        let root = sha256(&leaves.concat());
        let header = [&[2, 0, 0, 0][..], &[7; 32], &root, &time.to_le_bytes(), &[0; 8]].concat();
        let paths = leaves.iter().enumerate().map(|(i, l)| (l.clone(), (leaves[..i].concat(), leaves[i + 1..].concat()))).collect();
        w.blocks.insert(height, Block { header, paths });
    }
    /// What the calendars were sent to stamp.
    pub fn digests(&self) -> Vec<Vec<u8>> {
        self.world.lock().unwrap().asked.iter().filter(|a| a.0 < 2 && a.1.starts_with("POST ")).map(|a| a.2.clone()).collect()
    }
    /// All that any of the four was sent, as one text.
    pub fn heard(&self) -> String {
        self.world.lock().unwrap().asked.iter().map(|a| format!("{}\n{}\n{}\n", a.1, String::from_utf8_lossy(&a.2), hex(&a.2))).collect()
    }
    pub fn requests(&self) -> usize {
        self.world.lock().unwrap().asked.len()
    }
}

fn serve(c: TcpStream, i: usize, me: &str, world: &Mutex<World>, moods: &Mutex<[Mood; 4]>) {
    let mut r = BufReader::new(c.try_clone().unwrap());
    loop {
        let (mut head, mut length) = (String::new(), 0);
        loop {
            let mut l = String::new();
            if r.read_line(&mut l).unwrap_or(0) == 0 {
                return;
            }
            if let Some(n) = l.to_ascii_lowercase().strip_prefix("content-length:") {
                length = n.trim().parse().unwrap();
            }
            head += &l;
            if l == "\r\n" {
                break;
            }
        }
        let mut body = vec![0; length];
        r.read_exact(&mut body).unwrap();
        world.lock().unwrap().asked.push((i, head.clone(), body.clone()));
        let mood = moods.lock().unwrap()[i];
        let (status, said) = match mood {
            Mood::Down => ("503 Service Unavailable", vec![]),
            Mood::Redirects => ("302 Found\r\nLocation: http://127.0.0.1:1/x", vec![]),
            Mood::Silent => {
                std::thread::sleep(Duration::from_secs(30));
                return;
            }
            _ => match answer(&mut world.lock().unwrap(), head.split(' ').nth(1).unwrap(), &body, me, mood) {
                Some(b) => ("200 OK", b),
                None => ("404 Not Found", b"Pending confirmation in Bitcoin blockchain".to_vec()),
            },
        };
        if write!(&c, "HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n", said.len()).and_then(|()| (&c).write_all(&said)).is_err() {
            return;
        }
    }
}

fn answer(w: &mut World, path: &str, body: &[u8], me: &str, mood: Mood) -> Option<Vec<u8>> {
    if path == "/digest" {
        // Each calendar says something of its own to it first.
        let mark = me.as_bytes();
        let value = sha256(&[mark, body].concat());
        if !w.waiting.iter().any(|v| *v == value) {
            w.waiting.push(value.to_vec());
        }
        let named = if mood == Mood::Lies { "https://elsewhere.example" } else { me };
        return Some([&b"\xf1"[..], &sized(mark), b"\x08", PENDING, &sized(&sized(named.as_bytes()))].concat());
    }
    if let Some(v) = path.strip_prefix("/timestamp/") {
        let (height, b) = w.blocks.iter().find(|(_, b)| b.paths.keys().any(|k| hex(k) == v))?;
        let (before, after) = b.paths.iter().find(|(k, _)| hex(k) == v)?.1;
        let mut out = vec![];
        for (op, x) in [(0xf1, before), (0xf0, after)] {
            if !x.is_empty() {
                out.push(op);
                out.extend(sized(x));
            }
        }
        let mut at = vec![];
        put_varint(&mut at, *height);
        return Some([&out[..], b"\x08", BITCOIN, &sized(&at)].concat());
    }
    let of = |b: &Block| {
        let mut h = b.header.clone();
        if mood == Mood::Lies {
            h[40] ^= 1;
        }
        h
    };
    // A node of one's own is asked by JSON-RPC, at one address.
    if path == "/" {
        let v: serde_json::Value = serde_json::from_slice(body).ok()?;
        let result = match v["method"].as_str()? {
            "getblockcount" => return Some(serde_json::json!({ "result": w.blocks.keys().last()?, "error": null, "id": v["id"] }).to_string().into_bytes()),
            "getblockhash" => hash_of(&of(w.blocks.get(&v["params"][0].as_u64()?)?)),
            "getblockheader" if v["params"][1] == false => hex(&w.blocks.values().map(of).find(|h| hash_of(h) == v["params"][0])?),
            _ => return None,
        };
        return Some(serde_json::json!({ "result": result, "error": null, "id": v["id"] }).to_string().into_bytes());
    }
    if path == "/blocks/tip/height" {
        return Some(w.blocks.keys().last()?.to_string().into_bytes());
    }
    if let Some(n) = path.strip_prefix("/block-height/") {
        return w.blocks.get(&n.parse().ok()?).map(|b| hash_of(&of(b)).into_bytes());
    }
    let hash = path.strip_prefix("/block/")?.strip_suffix("/header")?;
    w.blocks.values().map(of).find(|h| hash_of(h) == hash).map(|h| hex(&h).into_bytes())
}
