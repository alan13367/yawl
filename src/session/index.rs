//! Bounded, process-local cache for repeatedly opening the session picker.

use super::{SessionHeader, read_header};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// What identifies one version of a session file. A rewrite that keeps the
/// length and modification time still changes the file's identity, which is
/// what catches replacement by rename.
#[derive(PartialEq, Eq)]
struct Signature {
    device: u64,
    inode: u64,
    bytes: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

#[cfg(unix)]
fn signature(path: &Path) -> Option<Signature> {
    use std::os::unix::fs::MetadataExt;
    let metadata = fs::metadata(path).ok()?;
    Some(Signature {
        device: metadata.dev(),
        inode: metadata.ino(),
        bytes: metadata.len(),
        modified: (metadata.mtime(), metadata.mtime_nsec()),
        changed: (metadata.ctime(), metadata.ctime_nsec()),
    })
}

/// The volume serial number and file index play the part of device and inode.
/// The change time is not available on stable Rust, and the creation time is
/// not used because NTFS file tunneling keeps it across a delete and
/// recreate, so the write time stands in for both.
#[cfg(windows)]
fn signature(path: &Path) -> Option<Signature> {
    use std::os::windows::fs::MetadataExt;
    let metadata = fs::metadata(path).ok()?;
    let info = crate::paths::file_info(path).ok()?;
    let written = i64::try_from(metadata.last_write_time()).unwrap_or(i64::MAX);
    Some(Signature {
        device: u64::from(info.volume),
        inode: info.index,
        bytes: metadata.len(),
        modified: (written, 0),
        changed: (written, 0),
    })
}

/// Enough for the sessions of every project, which the desktop app lists.
const MAX_HEADERS: usize = 4096;

#[derive(Default)]
struct HeaderCache(HashMap<PathBuf, (Signature, SessionHeader)>);

impl HeaderCache {
    fn get(&self, path: &Path, signature: &Signature) -> Option<SessionHeader> {
        self.0
            .get(path)
            .filter(|(saved, _)| saved == signature)
            .map(|(_, header)| header.clone())
    }

    fn insert(&mut self, path: &Path, signature: Signature, header: SessionHeader) {
        // A picker needs little metadata. Bound retained entries even when
        // projects or session files disappear during this process's lifetime.
        if self.0.len() >= MAX_HEADERS && !self.0.contains_key(path) {
            self.0.clear();
        }
        self.0.insert(path.to_path_buf(), (signature, header));
    }
}

pub(super) fn header(path: &Path) -> SessionHeader {
    static CACHE: OnceLock<Mutex<HeaderCache>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HeaderCache::default()));
    let before = signature(path);
    if let Some(signature) = &before
        && let Ok(guard) = cache.lock()
        && let Some(header) = guard.get(path, signature)
    {
        return header;
    }
    // Never hold the cache lock while scanning a potentially large log.
    let header = read_header(path);
    if before == signature(path)
        && let Some(signature) = before
        && !header.model.is_empty()
        && let Ok(mut guard) = cache.lock()
    {
        guard.insert(path, signature, header.clone());
    }
    header
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::Message;
    use crate::session::Session;

    #[test]
    fn metadata_invalidates_on_append_and_file_replacement() {
        let directory = crate::test_support::unique_temp_dir("index");
        let mut session = Session::create(&directory, &directory, "first").unwrap();
        session.append_message(Message::user("Preview")).unwrap();
        let path = directory.join(format!("{}.jsonl", session.id));
        assert_eq!(header(&path).model, "first");
        assert_eq!(header(&path).preview, "Preview");
        session.append_model_switch("second").unwrap();
        assert_eq!(header(&path).model, "second");
        let previous = signature(&path).unwrap();
        // Windows cannot replace a file this process still holds open.
        drop(session);
        let replacement = path.with_extension("replacement");
        fs::write(&replacement, fs::read(&path).unwrap()).unwrap();
        fs::rename(replacement, &path).unwrap();
        assert!(signature(&path).unwrap() != previous);
        assert_eq!(header(&path).model, "second");
        fs::remove_dir_all(directory).unwrap();
    }
}
