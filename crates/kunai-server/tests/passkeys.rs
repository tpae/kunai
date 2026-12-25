//! Several passkeys for one seed: which there are, and taking one away.
//! What the instance is told, and what it takes to change it.

mod common;
use common::{Server, http};
use kunai_cli::now;
use kunai_core::build::{prepare_passkey, prepare_passkeys};
use kunai_core::keychain::{KeychainKeys, KeychainPut, seal, sign_get};
use kunai_core::keys::Seed;
use kunai_core::util::b64url;
use serde_json::Value;

struct Passkey {
    cred: Vec<u8>,
    keys: KeychainKeys,
}

impl Passkey {
    fn new(n: u8) -> Self {
        Passkey { cred: vec![n; 20], keys: KeychainKeys::from_prf(&[n; 32]).unwrap() }
    }
    fn put(&self, s: &Server, seed: &Seed) -> u16 {
        let data = seal(&self.keys, &self.cred, seed.as_bytes());
        http().put(s.url("/api/v1/keychain")).body(KeychainPut::new(&self.keys, &self.cred, data, 0, now()).encode()).send().unwrap().status().as_u16()
    }
    fn signed(&self, r: reqwest::blocking::RequestBuilder) -> reqwest::blocking::RequestBuilder {
        let ts = now();
        r.header("Kunai-Credential", b64url(&self.cred))
            .header("Kunai-Time", ts.to_string())
            .header("Kunai-Signature", b64url(&sign_get(&self.keys, &self.cred, ts)))
    }
    fn opens(&self, s: &Server) -> u16 {
        self.signed(http().get(s.url("/api/v1/keychain"))).send().unwrap().status().as_u16()
    }
    /// Tell the instance whose it is, as `seed` says, proved by `by`.
    fn add(&self, s: &Server, seed: &Seed, by: &Passkey) -> u16 {
        let body = prepare_passkey(seed, &s.base, "passkey-add", &self.cred, now()).unwrap().encode();
        by.signed(http().post(s.url("/api/v1/passkeys/add"))).body(body).send().unwrap().status().as_u16()
    }
    fn remove(&self, s: &Server, seed: &Seed) -> (u16, Value) {
        let r = http()
            .post(s.url("/api/v1/passkeys/remove"))
            .body(prepare_passkey(seed, &s.base, "passkey-remove", &self.cred, now()).unwrap().encode())
            .send()
            .unwrap();
        (r.status().as_u16(), r.json().unwrap_or_default())
    }
}

fn list(s: &Server, seed: &Seed) -> Vec<String> {
    let r = http().post(s.url("/api/v1/passkeys")).body(prepare_passkeys(seed, &s.base, now()).unwrap().encode()).send().unwrap();
    assert_eq!((r.status().as_u16(), r.headers()["cache-control"].to_str().unwrap()), (200, "no-store"));
    let v: Value = r.json().unwrap();
    v["passkeys"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            assert!(now().abs_diff(p["created"].as_u64().unwrap()) < 60);
            p["credential"].as_str().unwrap().to_string()
        })
        .collect()
}

#[test]
fn one_seed_has_several_passkeys_and_any_can_be_taken_away() {
    let s = Server::start(&[]);
    let (mine, theirs) = (Seed::generate(), Seed::generate());
    let (a, b, c) = (Passkey::new(1), Passkey::new(2), Passkey::new(3));
    for p in [&a, &b] {
        assert_eq!((p.put(&s, &mine), p.add(&s, &mine, p)), (201, 200));
    }
    assert_eq!((c.put(&s, &theirs), c.add(&s, &theirs, &c)), (201, 200));
    assert_eq!(a.add(&s, &mine, &a), 200, "to say it again changes nothing");
    assert_eq!(list(&s, &mine), [b64url(&a.cred), b64url(&b.cred)]);
    assert_eq!(list(&s, &theirs), [b64url(&c.cred)]);
    assert!(list(&s, &Seed::generate()).is_empty());

    // Removed by the seed, from any device, without the passkey.
    let (code, v) = a.remove(&s, &mine);
    assert_eq!((code, v["left"].as_u64()), (200, Some(1)));
    assert_eq!((a.opens(&s), b.opens(&s)), (401, 200), "it opens nothing any more, the other does");
    assert_eq!(a.remove(&s, &mine).0, 404);
    assert_eq!(b.remove(&s, &mine).1["left"], 0, "the last one can go too: the app asks twice");
    assert!(list(&s, &mine).is_empty());
}

#[test]
fn a_passkey_is_tied_to_an_account_only_by_both() {
    let s = Server::start(&[]);
    let (mine, theirs) = (Seed::generate(), Seed::generate());
    let (a, b) = (Passkey::new(1), Passkey::new(2));
    a.put(&s, &mine);
    b.put(&s, &theirs);
    // Somebody who knows the credential's ID has not the passkey.
    assert_eq!(a.add(&s, &theirs, &b), 400);
    let guess = Passkey { cred: a.cred.clone(), keys: KeychainKeys::from_prf(&[9; 32]).unwrap() };
    assert_eq!(guess.add(&s, &theirs, &guess), 401);
    assert_eq!(a.remove(&s, &theirs).0, 404);
    assert_eq!(a.add(&s, &mine, &a), 200);
    // Nor does the passkey move to another account.
    assert_eq!(a.add(&s, &theirs, &a), 409);
    assert_eq!(a.remove(&s, &theirs).0, 404);
    assert_eq!(a.opens(&s), 200);
    // A command for one thing does not do another, nor elsewhere.
    let post = |path: &str, body: Vec<u8>| http().post(s.url(path)).body(body).send().unwrap().status().as_u16();
    let add = prepare_passkey(&mine, &s.base, "passkey-add", &a.cred, now()).unwrap().encode();
    assert_eq!(post("/api/v1/passkeys/remove", add), 400);
    for (at, when) in [("https://elsewhere.example", now()), (s.base.as_str(), now() - 1000)] {
        assert_eq!(post("/api/v1/passkeys/remove", prepare_passkey(&mine, at, "passkey-remove", &a.cred, when).unwrap().encode()), 400);
        assert_eq!(post("/api/v1/passkeys", prepare_passkeys(&mine, at, when).unwrap().encode()), 400);
    }
    assert_eq!(list(&s, &mine).len(), 1);
}
