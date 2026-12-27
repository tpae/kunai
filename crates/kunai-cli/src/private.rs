//! The config directory holds a key, and names what it opens: it and every
//! file in it are for their owner alone (D297).

use std::fs::{File, OpenOptions};
use std::io::{Result, Write};
use std::path::Path;

/// To write a file that only its owner may read.
pub fn options() -> OpenOptions {
    let mut o = OpenOptions::new();
    o.write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o
}

/// Make a directory, and those above it, that only its owner may enter.
pub fn dir(path: &Path) -> Result<()> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(0o700);
    }
    b.create(path)
}

/// Put `text` into the place of whatever is at `path`, in one step: a reader
/// and a power cut find the old text or the new one.
pub fn write(path: &Path, text: &str) -> Result<()> {
    static NTH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    // Two threads of a program may write the same file at once.
    let nth = NTH.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = path.with_extension(format!("tmp{}-{nth}", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let mut f = options().create_new(true).open(&tmp)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()?;
    std::fs::rename(&tmp, path)?;
    if let Some(d) = path.parent() {
        sync_dir(d);
    }
    Ok(())
}

/// Write a file that is not there yet, in one step: nobody finds a part of
/// it, and of two that do this at once one gets `AlreadyExists`.
pub fn write_new(path: &Path, text: &str) -> Result<()> {
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let mut f = options().create_new(true).open(&tmp)?;
    let done = f.write_all(text.as_bytes()).and_then(|()| f.sync_all()).and_then(|()| match std::fs::hard_link(&tmp, path) {
        // Not every file system has hard links.
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => {
            let mut f = options().create_new(true).open(path)?;
            f.write_all(text.as_bytes())?;
            f.sync_all()
        }
        r => r,
    });
    let _ = std::fs::remove_file(&tmp);
    done?;
    if let Some(d) = path.parent() {
        sync_dir(d);
    }
    Ok(())
}

/// The name of a new file is in its directory, which is written apart from it.
pub fn sync_dir(path: &Path) {
    #[cfg(unix)]
    let _ = File::open(path).and_then(|d| d.sync_all());
}

/// Whether kunai writes a file of this name into the config directory.
fn ours(name: &str) -> bool {
    ["seed", "state.json", "seen.json", "agents"].contains(&name)
        || ["account-", "made-", "wait.tmp", "state.tmp", "seen.tmp", "seed.tmp"].iter().any(|p| name.starts_with(p))
}

/// Take from others what an older kunai let them read. kunai's own directory
/// is closed with all the files in it. One that `KUNAI_CONFIG_DIR` names may
/// be used for more: there kunai's files are closed, and the directory only
/// if it holds nothing else.
pub fn close(config: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let Ok(files) = std::fs::read_dir(config) else { return };
        let own = std::env::var_os("KUNAI_CONFIG_DIR").is_none();
        let mut all_ours = true;
        // A file of somebody else's, or a link to one, is not ours to change.
        let shut = |p: &Path, mode: u32| {
            if let Ok(m) = std::fs::symlink_metadata(p)
                && !m.is_symlink()
                && m.mode() & 0o077 != 0
                && let Err(e) = std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode))
            {
                eprintln!("warning: others on this machine can read {}, and it cannot be changed: {e}", p.display());
            }
        };
        for f in files.flatten() {
            let dir = f.file_type().is_ok_and(|t| t.is_dir());
            if own || ours(&f.file_name().to_string_lossy()) {
                shut(&f.path(), if dir { 0o700 } else { 0o600 });
            } else {
                all_ours = false;
            }
        }
        if all_ours {
            shut(config, 0o700);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn threads_that_write_one_file_do_not_disturb_each_other() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("state.json");
        std::thread::scope(|s| {
            for n in 0..8 {
                let p = &p;
                s.spawn(move || (0..50).for_each(|_| super::write(p, &format!("{n}").repeat(5000)).unwrap()));
            }
        });
        let got = std::fs::read_to_string(&p).unwrap();
        assert!(got.len() == 5000 && got.bytes().all(|b| b == got.as_bytes()[0]));
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 1);
    }
}
