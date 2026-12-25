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
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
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

/// The name of a new file is in its directory, which is written apart from it.
pub fn sync_dir(path: &Path) {
    #[cfg(unix)]
    let _ = File::open(path).and_then(|d| d.sync_all());
}

/// Whether kunai writes a file of this name into the config directory.
fn ours(name: &str) -> bool {
    ["seed", "state.json", "seen.json"].contains(&name) || ["account-", "made-", "state.tmp", "seen.tmp"].iter().any(|p| name.starts_with(p))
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
