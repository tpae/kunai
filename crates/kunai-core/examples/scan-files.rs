//! Run the secret scanner over files, to measure false positives on real
//! code: `cargo run -p kunai-core --example scan-files -- <files...>`.
//! Prints one line per finding: kind, file, line.
fn main() {
    for path in std::env::args().skip(1) {
        let Ok(bytes) = std::fs::read(&path) else { continue };
        let Ok(text) = std::str::from_utf8(&bytes) else { continue };
        for f in kunai_core::scan::scan(text) {
            println!("{}\t{path}\t{}", f.kind, f.line);
        }
    }
}
