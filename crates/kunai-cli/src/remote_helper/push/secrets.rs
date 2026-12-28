//! The warning about what looks like a secret in what is pushed.

use super::*;

/// The scan of a push: every new or changed file of one commit, by the
/// rules of `kunai publish` and `kunai update`.
#[derive(Default)]
pub(super) struct Secrets {
    /// Files read and not scanned yet: they are scanned side by side, some
    /// megabytes at a time. Or what was found, for one that was scanned.
    pub(super) waiting: Vec<(String, std::result::Result<Vec<u8>, Vec<Finding>>)>,
    pub(super) bytes: usize,
    pub(super) found: Vec<Finding>,
}

impl Secrets {
    pub(super) const AT_ONCE: usize = 32 << 20;

    pub(super) fn file(&mut self, path: &str, data: Vec<u8>) {
        self.bytes += data.len();
        self.waiting.push((path.to_string(), Ok(data)));
        if self.bytes >= Self::AT_ONCE {
            self.scan();
        }
    }

    /// A file that was scanned ahead.
    pub(super) fn scanned(&mut self, found: &[Finding]) {
        if !found.is_empty() {
            self.waiting.push((String::new(), Err(found.to_vec())));
        }
    }

    /// A file that is not in memory.
    pub(super) fn large(&mut self, path: &str, data: &pieces::Content, size: u64) -> Result<()> {
        self.scan();
        self.found.extend(build::findings(path, &data.reader(size).and_then(pieces::scan)?));
        Ok(())
    }

    pub(super) fn scan(&mut self) {
        let files = std::mem::take(&mut self.waiting);
        self.bytes = 0;
        for f in crate::par::map(&files, |(path, data)| match data {
            Ok(data) => build::findings(path, &kunai_core::scan::scan_bytes(data)),
            Err(found) => found.clone(),
        }) {
            self.found.extend(f);
        }
    }

    /// Name what was found, never the secret itself. Nobody else can open
    /// the pin, so the push goes on; a share link that reaches it is
    /// refused later, from the owner's note.
    pub(super) fn report(mut self, commit: &Oid) -> Vec<Finding> {
        self.scan();
        warn(&self.found, "", commit);
        self.found
    }
}

pub(super) fn warn(found: &[Finding], name: &str, commit: &Oid) {
    for f in found {
        let path = if f.path.is_empty() { name } else { &f.path };
        eprintln!("kunai: warning: {}:{} looks like a {} (commit {})", kunai_core::util::shown(path), f.line, f.kind, short(commit));
    }
    if !found.is_empty() {
        eprintln!("kunai: only you can open this pin, so it is published; `kunai share` will ask before making a link that reaches this");
    }
}
