//! The index is copied to the object store as it changes (Litestream beside
//! the server, deploy/litestream.yml), so a lost disk costs seconds. Needs
//! KUNAI_TEST_S3 (scripts/minio.sh) and KUNAI_LITESTREAM_BIN
//! (scripts/litestream.sh).

mod common;

use common::{Server, get, within};
use kunai_cli::share::{self, Ask};
use kunai_core::fetch::Which;
use kunai_core::keys::Seed;
use kunai_core::pinid::PinId;
use std::process::{Child, Command};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

struct Replica {
    env: Vec<(String, String)>,
    bin: String,
    child: Option<Child>,
}

impl Drop for Replica {
    fn drop(&mut self) {
        self.kill();
    }
}

impl Replica {
    fn command(&self) -> Command {
        let mut c = Command::new(&self.bin);
        c.envs(self.env.iter().cloned());
        c
    }
    fn config() -> String {
        format!("{}/../../deploy/litestream.yml", env!("CARGO_MANIFEST_DIR"))
    }
    fn start(&mut self, s: &Server) {
        let log = std::fs::OpenOptions::new().create(true).append(true).open(s.dir.path().join("litestream.log")).unwrap();
        self.child = Some(self.command().args(["replicate", "-config", &Self::config()]).stdout(log.try_clone().unwrap()).stderr(log).spawn().unwrap());
    }
    fn kill(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
    fn restored(&self, to: &str) -> std::process::Output {
        self.command().args(["restore", "-config", &Self::config(), "-o", to]).arg(&self.env[0].1).output().unwrap()
    }
}

/// A server with its blocks in a bucket, and what copies its index to
/// another.
fn both() -> Option<(Server, Replica)> {
    let probe = kunai_server::Config::for_tests("", None).at(&format!("{:?}-{}", Instant::now(), std::process::id()));
    let (Some(b), Some(e), Ok(bin)) = (probe.s3_bucket, probe.s3_endpoint, std::env::var("KUNAI_LITESTREAM_BIN")) else {
        eprintln!("skipped: needs KUNAI_TEST_S3 (scripts/minio.sh) and KUNAI_LITESTREAM_BIN (scripts/litestream.sh)");
        return None;
    };
    let mut s = Server::stopped(&[("KUNAI_BLOCKSTORE", "s3"), ("KUNAI_S3_BUCKET", &b), ("KUNAI_S3_ENDPOINT", &e)]);
    // The load comes from one address and no account.
    let plans = s.dir.path().join("plans.toml");
    std::fs::write(&plans, "default = \"t\"\n[plans.t]\n[unclaimed]\npins_per_address_per_day = 1000000\nbytes_per_address_per_day = 1000000000000\n").unwrap();
    s.env.push(("KUNAI_PLANS".into(), plans.to_str().unwrap().into()));
    s.run(&[]);
    let var = |k: &str| std::env::var(k).unwrap();
    let env = vec![
        ("KUNAI_DB".to_string(), s.data().join("kunai.db").to_str().unwrap().to_string()),
        ("KUNAI_REPLICA_BUCKET".into(), b),
        ("KUNAI_REPLICA_PATH".into(), "index".into()),
        ("KUNAI_REPLICA_ENDPOINT".into(), e),
        ("KUNAI_REPLICA_ACCESS_KEY_ID".into(), var("AWS_ACCESS_KEY_ID")),
        ("KUNAI_REPLICA_SECRET_ACCESS_KEY".into(), var("AWS_SECRET_ACCESS_KEY")),
    ];
    let mut r = Replica { env, bin, child: None };
    r.start(&s);
    within("the first copy", 20, || r.restored(s.dir.path().join("first.db").to_str().unwrap()).status.success());
    Some((s, r))
}

/// Litestream keeps a read of the index open, and takes over when its log is
/// written back. The server must not wait for that at every link turned off.
#[test]
fn nothing_waits_for_the_replica() {
    let Some((s, _r)) = both() else { return };
    let seed = Seed::generate();
    let (pin, _) = s.publish(&seed, "links come and go\n");
    let mut worst = Duration::ZERO;
    for _ in 0..8 {
        let l = share::create(&s.inst(), &seed, &pin, &Ask::default()).unwrap();
        let t = Instant::now();
        share::revoke(&s.inst(), &seed, &pin, &kunai_core::cids::parse(&l.id).unwrap()).unwrap();
        worst = worst.max(t.elapsed());
        assert_eq!(get(&l.link).status(), 404);
    }
    assert!(worst < Duration::from_millis(1500), "turning off a link took {worst:?}");
    let mut s = s;
    let t = Instant::now();
    unsafe { libc::kill(s.child.as_ref().unwrap().id() as i32, libc::SIGTERM) };
    s.child.take().unwrap().wait().unwrap();
    assert!(t.elapsed() < Duration::from_secs(6), "a stop took {:?}", t.elapsed());
}

/// The disk is destroyed while clients write. The index comes back from the
/// replica, and what is in the bucket and newer is taken from there.
#[test]
fn a_disk_lost_under_load_costs_seconds() {
    let Some((mut s, mut r)) = both() else { return };
    let owner = Seed::generate();
    let (gone, _) = s.publish(&owner, "to be unpinned\n");
    /// What a client was told had been done, and when.
    struct Told {
        at: Instant,
        pin: PinId,
        link: String,
        seed: usize,
    }
    let seeds: Vec<Seed> = (0..3).map(|_| Seed::generate()).collect();
    let (told, stop) = (Mutex::new(vec![]), AtomicBool::new(false));
    let lost_at = std::thread::scope(|t| {
        for (k, seed) in seeds.iter().enumerate() {
            let (s, told, stop) = (&s, &told, &stop);
            t.spawn(move || {
                let inst = s.inst();
                for n in 0.. {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    let Ok(p) = kunai_cli::publish_new(&inst, seed, format!("{k}/{n}\n").as_bytes(), kunai_core::lang::meta_for("text", None), &[]) else {
                        break;
                    };
                    let pin = PinId::parse(&p.pin).unwrap();
                    let Ok(l) = share::create(&inst, seed, &pin, &Ask::default()) else { break };
                    told.lock().unwrap().push(Told { at: Instant::now(), pin, link: l.link, seed: k });
                }
            });
        }
        std::thread::sleep(Duration::from_secs(12));
        kunai_cli::unpin(&s.inst(), &owner, &gone, None).unwrap();
        let at = Instant::now();
        let id = |c: &Option<Child>| c.as_ref().unwrap().id() as i32;
        unsafe {
            libc::kill(id(&s.child), libc::SIGKILL);
            libc::kill(id(&r.child), libc::SIGKILL);
        }
        stop.store(true, Ordering::Relaxed);
        at
    });
    s.kill();
    r.kill();
    std::fs::remove_dir_all(s.data()).unwrap();

    std::fs::create_dir_all(s.data()).unwrap();
    let copy = s.dir.path().join("copy.db");
    let t = Instant::now();
    let o = r.restored(copy.to_str().unwrap());
    assert!(o.status.success(), "{o:?}");
    let out = s.cli(&["restore", "--replica", copy.to_str().unwrap()]);
    // A publish that the end cut short can leave blocks that nothing names, and
    // nothing else is wrong; --repair takes them away.
    let o = s.output(&["fsck"]);
    let said = String::from_utf8_lossy(&o.stdout).into_owned();
    let wrong: Vec<&str> = said.lines().filter(|l| !l.contains("blocks that nothing names") && !l.contains(" WARN")).collect();
    assert!(o.status.success() || wrong.is_empty(), "{wrong:?}");
    s.cli(&["fsck", "--repair"]);
    s.cli(&["fsck"]);
    s.run(&[]);
    let back = t.elapsed();

    let told = told.into_inner().unwrap();
    assert!(told.len() > 20, "too little load: {}", told.len());
    // Every pin whose owner was told that it is published is there and reads.
    let (inst, web) = (s.inst(), common::http());
    for p in &told {
        let g = kunai_cli::get(&inst, &s.base, &kunai_cli::Reader::owner(&seeds[p.seed], &p.pin, Which::Latest).unwrap());
        assert!(g.is_ok(), "{}: {:?}", p.pin, g.err());
    }
    // An unpin of the last moment is remembered by the bucket.
    assert_eq!(s.inst().pin_info(&gone).unwrap()["removed"], true);
    // What only the index knows is lost for as long as the replica was
    // behind: a link of then says that it does not exist.
    let missing: Vec<&Told> = told.iter().filter(|p| web.get(&p.link).send().unwrap().status() != 200).collect();
    assert!(missing.iter().all(|p| get(&p.link).status() == 404));
    let secs = missing.iter().map(|p| lost_at.saturating_duration_since(p.at)).max().unwrap_or_default().as_secs_f64();
    println!(
        "{} pins and as many links in 12 s; {} links lost, the oldest {secs:.2} s before the disk; running again {back:.1?} later\n{out}",
        told.len(),
        missing.len()
    );
    assert!(secs < 5.0, "{secs} s of links were lost");
    assert!(missing.len() < told.len());
    // Their owners make them again.
    for p in missing.iter().take(3) {
        let l = share::create(&s.inst(), &seeds[p.seed], &p.pin, &Ask::default()).unwrap();
        assert_eq!(get(&l.link).status(), 200);
    }
    // The copying goes on where it was, beside the restored index.
    r.start(&s);
    let (late, _) = s.publish(&owner, "after the disk\n");
    within("the replica has the new pin", 20, || {
        let again = s.dir.path().join("again.db");
        let _ = std::fs::remove_file(&again);
        r.restored(again.to_str().unwrap()).status.success()
            && rusqlite::Connection::open(&again)
                .unwrap()
                .query_row("SELECT count(*) FROM pins WHERE id = ?1", [late.to_string()], |r| r.get::<_, i64>(0))
                .unwrap()
                == 1
    });
}
