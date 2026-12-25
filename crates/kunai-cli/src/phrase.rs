//! `kunai key new`, `phrase` and `restore`: the recovery phrase on a terminal.
//! The words are shown on stderr, so that nothing that keeps stdout keeps them.

use crate::{config_dir, load_seed, write_secret};
use anyhow::{Context, Result, bail};
use kunai_core::keys::{Seed, random_bytes};
use kunai_core::phrase::WORDS;
use std::io::{BufRead, IsTerminal, Read, Write};
use zeroize::Zeroizing;

/// How many words are asked for, and how often a wrong one is asked again.
const ASKED: usize = 3;
const TRIES: usize = 5;

/// Whether somebody is there to read and to answer.
pub fn somebody() -> bool {
    std::io::stdin().is_terminal() && std::io::stderr().is_terminal()
}

fn answer(question: &str) -> Result<Zeroizing<String>> {
    eprint!("{question}");
    std::io::stderr().flush()?;
    let mut said = Zeroizing::new(String::new());
    if std::io::stdin().lock().read_line(&mut said)? == 0 {
        bail!("no answer");
    }
    Ok(said)
}

/// `ASKED` different places in the phrase, in order.
fn places() -> Vec<usize> {
    let mut out = Vec::new();
    while out.len() < ASKED {
        let [b] = random_bytes::<1>();
        // 240 is the last multiple of 24 in a byte: every place is as likely.
        let n = usize::from(b) % WORDS;
        if b < 240 && !out.contains(&n) {
            out.push(n);
        }
    }
    out.sort_unstable();
    out
}

/// Show the phrase once and ask for a few of its words.
pub fn write_down(seed: &Seed) -> Result<()> {
    let phrase = seed.to_phrase();
    let words: Vec<&str> = phrase.split(' ').collect();
    eprintln!("\nYour recovery phrase. These {WORDS} words are your key itself, written another way,");
    eprintln!("and not a second password. Whoever has them controls every pin you made.");
    eprintln!("Write them on paper, in this order. They are shown this once.\n");
    for (row, four) in words.chunks(4).enumerate() {
        let line: Vec<String> = four.iter().enumerate().map(|(i, w)| format!("{:>2}. {w:<10}", row * 4 + i + 1)).collect();
        eprintln!("  {}", line.join("  "));
    }
    answer("\nWhen they are on paper, press Enter: ")?;
    if std::io::stderr().is_terminal() {
        // The screen and what can be scrolled back to.
        eprint!("\x1b[2J\x1b[3J\x1b[H");
    }
    let mut left = TRIES;
    for n in places() {
        loop {
            let said = answer(&format!("Word {}: ", n + 1))?;
            if words.get(n).is_some_and(|w| said.trim().eq_ignore_ascii_case(w)) {
                break;
            }
            left -= 1;
            if left == 0 {
                bail!(
                    "that is not word {} either. What you wrote down is nothing to go by: run `kunai key phrase` and start again. Your key is still here",
                    n + 1
                );
            }
            eprintln!("that is not word {}. Look at your paper.", n + 1);
        }
    }
    eprintln!("your phrase is right. `kunai key restore` and the app's sign-in take it.");
    Ok(())
}

/// `kunai key new`: a key if there is none, and the offer of its phrase.
pub fn new(phrase: bool) -> Result<()> {
    let there = config_dir().join("seed").exists() || std::env::var_os("KUNAI_SEED").is_some();
    let seed = load_seed(true)?;
    println!("{}", config_dir().join("seed").display());
    if phrase {
        return write_down(&seed);
    }
    if there {
        return Ok(());
    }
    if somebody()
        && !matches!(
            answer("Write down a recovery phrase now? Without it or a copy of the file, losing this machine loses your pins. [Y/n] ")?.trim(),
            "n" | "N" | "no"
        )
    {
        return write_down(&seed);
    }
    eprintln!("`kunai key phrase` shows the key as {WORDS} words to write on paper.");
    Ok(())
}

/// `kunai key restore`: the key of a phrase, or of a key file's text, that
/// comes on stdin. It never takes the place of another key.
pub fn restore() -> Result<()> {
    let mut text = Zeroizing::new(String::new());
    if std::io::stdin().is_terminal() {
        eprintln!("Type the {WORDS} words of your recovery phrase, in order. An empty line ends them.");
        while text.split_whitespace().count() < WORDS {
            let line = answer("> ")?;
            if line.trim().is_empty() {
                break;
            }
            text.push_str(&line);
        }
    } else {
        std::io::stdin().lock().take(4096).read_to_string(&mut text)?;
    }
    let seed = Seed::from_any(&text).context("that is no recovery phrase and no key")?;
    let path = config_dir().join("seed");
    if path.exists() {
        let here = std::fs::read_to_string(&path).map(Zeroizing::new)?;
        if Seed::from_text(&here).is_ok_and(|s| s.as_bytes() == seed.as_bytes()) {
            eprintln!("this machine has that key already");
        } else {
            bail!("this machine holds another key, in {}. Move that file somewhere safe first: it may be the only copy", path.display());
        }
    } else {
        write_secret(&path, &seed.to_text())?;
        eprintln!("the key is back. `kunai pins` lists what it made.");
    }
    println!("{}", path.display());
    Ok(())
}
