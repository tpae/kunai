//! Every input the fuzzer kept, run once by an ordinary compiler: what was
//! found stays found.

#[test]
fn the_corpus_runs_clean() {
    let mut all = 0;
    for (name, f) in kunai_fuzz::TARGETS {
        for dir in ["corpus", "regressions"] {
            let Ok(files) = std::fs::read_dir(format!("{}/{dir}/{name}", env!("CARGO_MANIFEST_DIR"))) else {
                assert!(dir != "corpus", "{name} has no corpus");
                continue;
            };
            for e in files {
                let p = e.unwrap().path();
                let t = std::time::Instant::now();
                let r = std::panic::catch_unwind(|| f(&std::fs::read(&p).unwrap()));
                assert!(r.is_ok(), "{name} failed on {}", p.display());
                assert!(t.elapsed().as_secs() < 20, "{name} took {:?} on {}", t.elapsed(), p.display());
                all += 1;
            }
        }
    }
    println!("{all} inputs");
    assert!(all > 80);
}
