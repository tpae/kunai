//! What one staging request costs must not depend on how much the pin has
//! staged already: a large first publish is over a thousand of them.

use kunai_cli::Instance;
use kunai_core::cids;
use kunai_core::keys::Seed;
use kunai_server::{AppState, Config};
use std::time::Instant;

fn rows(state: &AppState, pin: &str, from: usize, to: usize) {
    let mut c = state.db.conn();
    let tx = c.transaction().unwrap();
    {
        let mut ins = tx.prepare("INSERT INTO staged (pin, cid, mh, size, expires) VALUES (?1, ?2, ?3, 1000, 4102444800)").unwrap();
        for i in from..to {
            let cid = cids::raw_cid(format!("staged {i}").as_bytes());
            ins.execute(rusqlite::params![pin, cid.to_string(), kunai_server::db::mh_of(&cid)]).unwrap();
        }
    }
    tx.commit().unwrap();
}

#[test]
fn a_staging_request_costs_the_same_whatever_is_staged() {
    let dir = tempfile::tempdir().unwrap();
    // SAFETY: set before any request, and this test is alone in its process.
    unsafe { std::env::set_var("KUNAI_CONFIG_DIR", dir.path().join("cfg")) };
    let mut cfg = Config::for_tests(dir.path().to_str().unwrap(), None);
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.set_nonblocking(true).unwrap();
    cfg.public_url = format!("http://{}", l.local_addr().unwrap());
    cfg.rate_ip_burst = 1e9;
    cfg.rate_pin_burst = 1e9;
    let plans = dir.path().join("plans.toml");
    std::fs::write(&plans, "default = \"open\"\n[plans.open]\n").unwrap();
    cfg.plans = Some(plans.to_str().unwrap().into());
    let inst = Instance::new(&cfg.public_url);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        tokio::runtime::Runtime::new().unwrap().block_on(async move {
            let st = AppState::open(cfg).await.unwrap();
            tx.send(st.clone()).unwrap();
            kunai_server::serve(tokio::net::TcpListener::from_std(l).unwrap(), st).await.unwrap();
        });
    });
    let state = rx.recv().unwrap();
    let seed = Seed::generate();
    let pin = seed.pin_key(0).pin_id().to_string();
    let mut have = 0;
    let mut serial = 0;
    // The time that a quarter of the requests beat: a disk that is busy with
    // something else holds up some of them, a cost that grows holds up all.
    let mut quarters = vec![];
    for n in [0, 10_000, 20_000, 40_000, 80_000] {
        rows(&state, &pin, have, n);
        have = n;
        let mut t: Vec<f64> = (0..15)
            .map(|_| {
                let blocks: Vec<_> = (0..60)
                    .map(|_| {
                        serial += 1;
                        let b = format!("block {serial}").into_bytes();
                        (cids::raw_cid(&b), b)
                    })
                    .collect();
                let t = Instant::now();
                inst.stage(&seed, 0, &blocks).unwrap();
                t.elapsed().as_secs_f64() * 1e3
            })
            .collect();
        t.sort_by(f64::total_cmp);
        let count = Instant::now();
        let used = state.db.staged_usage(&pin).unwrap();
        let count = count.elapsed().as_secs_f64() * 1e3;
        println!(
            "{n:6} blocks staged before: {:.1} ms a request of 60 blocks ({:.1} to {:.1}, a quarter under {:.1}); working out the staged total {count:.2} ms",
            t[7], t[0], t[14], t[3]
        );
        assert_eq!(used.0 as usize, n + serial);
        quarters.push(t[3]);
    }
    let (first, last) = (quarters[0], quarters[quarters.len() - 1]);
    assert!(last < first * 2.0 + 5.0, "a request takes {last:.1} ms with 80,000 blocks staged, {first:.1} ms with none");
}
