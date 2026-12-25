//! `git-remote-kunai <remote> [<url>]`: git starts this for `kunai://`
//! URLs and speaks the remote-helper protocol on stdin and stdout.

fn main() {
    kunai_cli::return_freed_blocks();
    kunai_cli::private::close(&kunai_cli::config_dir());
    let args: Vec<String> = std::env::args().collect();
    let url = match (args.get(1), args.get(2)) {
        (_, Some(u)) => u.clone(),
        (Some(u), None) => u.clone(),
        _ => {
            eprintln!("usage: git-remote-kunai <remote> [<url>]; git runs this for kunai:// URLs");
            std::process::exit(2);
        }
    };
    let stdin = std::io::stdin();
    let mut input = stdin.lock();
    let stdout = std::io::stdout();
    let mut output = stdout.lock();
    if let Err(e) = kunai_cli::remote_helper::run(&url, &mut input, &mut output) {
        eprintln!("fatal: kunai: {}", kunai_core::util::shown_lines(&format!("{e:#}")));
        std::process::exit(128);
    }
}
