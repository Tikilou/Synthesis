// SPDX-License-Identifier: AGPL-3.0-only
//! Shared defensive primitives for local, versioned state files.
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

#[path = "score_transaction.rs"]
pub mod score_transaction;

#[cfg(test)]
mod preference_formats;

/// A regular-file identity, including ctime to detect equal-sized rewrites
/// even when an editor preserves mtime. Never infer content identity from
/// the pathname alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FileStamp {
    dev: u64,
    ino: u64,
    size: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}
impl FileStamp {
    pub(crate) fn from_metadata(m: &fs::Metadata) -> Option<Self> {
        m.is_file().then_some(Self {
            dev: m.dev(),
            ino: m.ino(),
            size: m.size(),
            modified: (m.mtime(), m.mtime_nsec()),
            changed: (m.ctime(), m.ctime_nsec()),
        })
    }
    pub(crate) fn read(path: &Path) -> Option<Self> {
        Self::from_metadata(&fs::metadata(path).ok()?)
    }
}

/// Read from a single opened regular descriptor, with a byte budget even
/// if the file grows concurrently. The consumer must read to EOF.
pub(crate) fn with_regular_file<T>(
    path: &Path,
    limit: u64,
    consume: impl FnOnce(&mut dyn Read) -> io::Result<T>,
) -> io::Result<T> {
    with_regular_file_flags(path, limit, 0, consume)
}
fn with_regular_file_flags<T>(
    path: &Path,
    limit: u64,
    flags: i32,
    consume: impl FnOnce(&mut dyn Read) -> io::Result<T>,
) -> io::Result<T> {
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | flags)
        .open(path)?;
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Fichier non régulier, trop volumineux ou modifié pendant la lecture",
        )
    };
    let before = FileStamp::from_metadata(&file.metadata()?).ok_or_else(invalid)?;
    if before.size > limit {
        return Err(invalid());
    }
    let budget = limit.checked_add(1).ok_or_else(invalid)?;
    let mut reader = (&mut file).take(budget);
    let result = consume(&mut reader)?;
    let consumed = budget - reader.limit();
    if consumed != before.size
        || consumed > limit
        || FileStamp::from_metadata(&file.metadata()?) != Some(before)
        || FileStamp::read(path) != Some(before)
    {
        return Err(invalid());
    }
    Ok(result)
}

pub(crate) fn read_regular_bytes(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    with_regular_file(path, limit, |reader| {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes)?;
        Ok(bytes)
    })
}

pub(crate) fn read_regular_bytes_nofollow(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    with_regular_file_flags(path, limit, libc::O_NOFOLLOW, |reader| {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes)?;
        Ok(bytes)
    })
}

pub(crate) fn read_regular_text(path: &Path, limit: u64) -> io::Result<String> {
    String::from_utf8(read_regular_bytes(path, limit)?)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

/// Bounded text read used by the synthetic file safety tests.
#[cfg(test)]
pub(crate) fn read_resource_xml(path: &Path) -> io::Result<String> {
    read_regular_text(path, 16 * 1024 * 1024)
}

/// Bound a sanitized stem by UTF-8 bytes, leaving room for suffixes.
/// The existing character limit is applied by the caller first.
pub(crate) fn truncate_filename(stem: &mut String) {
    let mut end = stem.len().min(240);
    while !stem.is_char_boundary(end) {
        end -= 1;
    }
    stem.truncate(end);
}

/// Publish a complete file without replacing any existing destination.
/// The staging directory is private, on the target filesystem, and the
/// payload has no music extension so an abandoned staging file cannot
/// enter the library. A crash before link leaves no final file; a crash
/// after link/rename leaves a complete file. Never unlink the final name.
/// If hard links are unsupported, Linux renameat2(NOREPLACE) provides
/// the same atomic no-replacement guarantee; no plain rename fallback.
pub(crate) fn publish_unique(
    dir: &Path,
    bytes: &[u8],
    mut filename: impl FnMut(usize) -> String,
) -> io::Result<std::path::PathBuf> {
    publish_unique_with(dir, bytes, &mut filename, |from, to| {
        fs::hard_link(from, to)
    })
}

/// Publish to the exact chosen filename, never replacing an existing file.
pub(crate) fn publish_named(path: &Path, bytes: &[u8]) -> io::Result<std::path::PathBuf> {
    let dir = path.parent().filter(|p| p.is_dir()).ok_or_else(|| {
        io::Error::new(io::ErrorKind::NotFound, "Dossier de destination invalide")
    })?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Nom du fichier invalide"))?;
    if fs::symlink_metadata(path).is_ok() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "Le fichier de destination existe déjà",
        ));
    }
    publish_with_limit(
        dir,
        bytes,
        |_| name.into(),
        |from, to| fs::hard_link(from, to),
        1,
    )
}

fn publish_unique_with(
    dir: &Path,
    bytes: &[u8],
    filename: impl FnMut(usize) -> String,
    link: impl Fn(&Path, &Path) -> io::Result<()>,
) -> io::Result<std::path::PathBuf> {
    publish_with_limit(dir, bytes, filename, link, 1000)
}

fn publish_with_limit(
    dir: &Path,
    bytes: &[u8],
    mut filename: impl FnMut(usize) -> String,
    link: impl Fn(&Path, &Path) -> io::Result<()>,
    attempts: usize,
) -> io::Result<std::path::PathBuf> {
    fs::create_dir_all(dir)?;
    let stage = PublicationStage::create(dir)?;
    let temp = stage.path.join("payload");
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    for i in 0..attempts {
        let name = filename(i);
        if name.is_empty()
            || name.len() > 255
            || name == "."
            || name == ".."
            || name.contains('/')
            || name.contains('\0')
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Nom de publication invalide",
            ));
        }
        let path = dir.join(name);
        match publish_noreplace(&temp, &path, &link) {
            Ok(()) => {
                // The link or no-replace rename is the commit point. On a sync error report
                // uncertainty without causing the caller to retry a commit.
                drop(stage);
                if let Err(e) = sync_parent(&path) {
                    eprintln!(
                        "Publication visible, durabilité non confirmée : {} : {e}",
                        path.display()
                    );
                }
                return Ok(path);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        if attempts == 1 {
            "Le fichier de destination existe déjà"
        } else {
            "Limite de doublons atteinte"
        },
    ))
}

/// Versioned stage names isolate this cooperative locking protocol from
/// older writers. Never reap legacy directories: their owner is unknown.
struct PublicationStage {
    path: std::path::PathBuf,
    _lock: Option<File>,
}
impl PublicationStage {
    fn create(dir: &Path) -> io::Result<Self> {
        // Serialize only stage creation/locking/reaping, never payload
        // writes or publication. Unsupported/contended locks fall back to
        // the old uncollected name space; no cleanup is attempted there.
        if let Ok(parent) = open_stage_directory(dir, false)
            && try_stage_lock(&parent)
        {
            reap_stages(&parent);
            let path = create_stage_path(dir, ".osyn-stage-v2-")?;
            if let Ok(lock) = open_stage_directory(&path, true)
                && try_stage_lock(&lock)
            {
                return Ok(Self {
                    path,
                    _lock: Some(lock),
                });
            }
            fs::remove_dir(&path)?;
        }
        Ok(Self {
            path: create_stage_path(dir, ".osyn-stage-")?,
            _lock: None,
        })
    }
}
impl Drop for PublicationStage {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.path.join("payload"));
        let _ = fs::remove_dir(&self.path);
    }
}
fn create_stage_path(dir: &Path, prefix: &str) -> io::Result<std::path::PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    loop {
        let p = dir.join(format!(
            "{prefix}{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        match fs::DirBuilder::new().mode(0o700).create(&p) {
            Ok(()) => return Ok(p),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
}
fn open_stage_directory(path: &Path, nofollow: bool) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | if nofollow { libc::O_NOFOLLOW } else { 0 })
        .open(path)
}
fn try_stage_lock(file: &File) -> bool {
    use std::os::fd::AsRawFd;
    // SAFETY: valid owned descriptor; non-blocking advisory lock.
    unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) == 0 }
}
/// Called only under the parent directory lock. The descriptor of each
/// candidate remains locked until after removal, even for a dead writer
/// that was interrupted between stage creation and payload creation.
fn reap_stages(parent: &File) {
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;
    let fd = parent.as_raw_fd();
    let pinned = std::path::PathBuf::from(format!("/proc/self/fd/{fd}"));
    let Ok(entries) = fs::read_dir(pinned) else {
        return;
    };
    let mut candidates = 0;
    // Bound directory work even if publishing into a large song library.
    for entry in entries.take(4096).flatten() {
        let name = entry.file_name();
        let Some(suffix) = name
            .to_str()
            .and_then(|s| s.strip_prefix(".osyn-stage-v2-"))
        else {
            continue;
        };
        let Some((pid, serial)) = suffix.split_once('-') else {
            continue;
        };
        if pid.parse::<u32>().is_err() || serial.parse::<u64>().is_err() {
            continue;
        }
        candidates += 1;
        if candidates > 32 {
            break;
        }
        let Ok(name) = std::ffi::CString::new(name.as_bytes()) else {
            continue;
        };
        // SAFETY: parent is pinned; reject symlink directories and use
        // an owned descriptor for all subsequent payload operations.
        let raw = unsafe {
            libc::openat(
                fd,
                name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if raw < 0 {
            continue;
        }
        let stage = unsafe { File::from_raw_fd(raw) };
        let Ok(meta) = stage.metadata() else {
            continue;
        };
        let uid = unsafe { libc::geteuid() };
        if meta.uid() != uid || meta.mode() & 0o7777 != 0o700 || !try_stage_lock(&stage) {
            continue;
        }
        let path = std::path::PathBuf::from(format!("/proc/self/fd/{raw}"));
        let Ok(children) = fs::read_dir(&path) else {
            continue;
        };
        // Do not descend, delete foreign children, or follow symlinks.
        let mut children = children.take(2);
        if let Some(child) = children.next() {
            let Ok(child) = child else {
                continue;
            };
            if child.file_name() != "payload" || children.next().is_some() {
                continue;
            }
            let Ok(m) = fs::symlink_metadata(path.join("payload")) else {
                continue;
            };
            if !m.is_file() || m.uid() != uid || m.mode() & 0o7777 != 0o600 {
                continue;
            }
            // SAFETY: fixed relative name inside pinned directory.
            if unsafe { libc::unlinkat(raw, c"payload".as_ptr(), 0) } != 0 {
                continue;
            }
        }
        // Ensure the directory still names the inode inspected above.
        let mut st = std::mem::MaybeUninit::<libc::stat>::uninit();
        if unsafe {
            libc::fstatat(
                fd,
                name.as_ptr(),
                st.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        } != 0
        {
            continue;
        }
        let st = unsafe { st.assume_init() };
        if u128::from(st.st_dev) == u128::from(meta.dev())
            && u128::from(st.st_ino) == u128::from(meta.ino())
        {
            // SAFETY: no recursive deletion; rmdir fails on nonempty dirs.
            let _ = unsafe { libc::unlinkat(fd, name.as_ptr(), libc::AT_REMOVEDIR) };
        }
    }
}

fn publish_noreplace(
    from: &Path,
    to: &Path,
    link: impl Fn(&Path, &Path) -> io::Result<()>,
) -> io::Result<()> {
    match link(from, to) {
        Ok(()) => return Ok(()),
        Err(e)
            if matches!(
                e.raw_os_error(),
                Some(libc::EOPNOTSUPP | libc::EPERM | libc::ENOSYS | libc::EMLINK)
            ) => {}
        Err(e) => return Err(e),
    }
    use std::os::unix::ffi::OsStrExt;
    let from = std::ffi::CString::new(from.as_os_str().as_bytes())?;
    let to = std::ffi::CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: both C strings remain live for the entire call. RENAME_NOREPLACE
    // never replaces an existing destination, including a symlink.
    let result = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Encode UTF-8 bytes as lowercase hexadecimal pairs, the exact inverse of decode_hex. Shared by
/// application state files.
pub(crate) fn encode_hex(text: &str) -> String {
    use std::fmt::Write as _;
    let mut encoded = String::with_capacity(text.len() * 2);
    for byte in text.bytes() {
        let _ = write!(encoded, "{byte:02x}");
    }
    encoded
}

/// Decode only ASCII hexadecimal pairs, then validate the resulting UTF-8.
pub(crate) fn decode_hex(raw: &str) -> Option<String> {
    if !raw.len().is_multiple_of(2) || !raw.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let bytes = raw
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            let hi = char::from(pair[0]).to_digit(16)?;
            let lo = char::from(pair[1]).to_digit(16)?;
            Some((hi * 16 + lo) as u8)
        })
        .collect::<Option<Vec<_>>>()?;
    String::from_utf8(bytes).ok()
}

/// Explicit unlock also releases the lock if a concurrent fork temporarily
/// inherited the open file description before exec closes its descriptor.
pub(crate) struct HistoryLock(File);
impl Drop for HistoryLock {
    fn drop(&mut self) {
        // SAFETY: this guard owns a live locked file descriptor.
        loop {
            if unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN) } == 0
                || io::Error::last_os_error().kind() != io::ErrorKind::Interrupted
            {
                break;
            }
        }
    }
}

/// Use a stable sibling file, not the data inode (which may be replaced by
/// atomic rename). Every cooperating writer must hold it across validation and commit.
pub(crate) fn lock(path: &Path) -> io::Result<HistoryLock> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut name = path.as_os_str().to_os_string();
    name.push(".lock");
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(name)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Fichier de verrou non régulier",
        ));
    }
    loop {
        // SAFETY: the live File owns this valid descriptor. flock does not
        // retain pointers; the descriptor's lifetime controls the lock.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Ok(HistoryLock(file));
        }
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::WouldBlock {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "Une autre écriture est en cours ; réessayez.",
            ));
        }
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

/// Reject a stale snapshot before it can overwrite somebody else's changes.
/// The caller keeps its displayed indices stable on error.
pub(crate) fn ensure_current<T: PartialEq + ?Sized>(current: &T, snapshot: &T) -> io::Result<()> {
    if current == snapshot {
        Ok(())
    } else {
        Err(io::Error::other(
            "Réglages modifiés dans une autre fenêtre ; rouvrez cette fenêtre.",
        ))
    }
}

/// Read existing history without discarding all complete records when an
/// older writer exceeded the limit. Never modify the original file. A
/// truncated final line or an invalid UTF-8 line is ignored independently.
pub(crate) fn read_history<T>(
    path: &Path,
    max_bytes: u64,
    decode: impl Fn(&str) -> Option<T>,
) -> Vec<T> {
    let pair_gate = score_transaction::legacy_gate(path);
    let (_guard, recovery_failed) = if let Err(error) = &pair_gate {
        eprintln!("Récupération de {} : {error}", path.display());
        (None, true)
    } else {
        history_read_guard(path, max_bytes)
    };
    let Ok(file) = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
    else {
        return Vec::new();
    };
    let Some(stamp) = file
        .metadata()
        .ok()
        .and_then(|m| FileStamp::from_metadata(&m))
    else {
        return Vec::new();
    };
    let mut bytes = Vec::new();
    if file.take(max_bytes + 1).read_to_end(&mut bytes).is_err() {
        return Vec::new();
    }
    if pair_gate.is_err() {
        match score_transaction::visible_legacy_len(path, stamp, &bytes) {
            Ok(len) => bytes.truncate(len),
            Err(error) => {
                eprintln!("Lecture de {} : {error}", path.display());
                return Vec::new();
            }
        }
    }
    if bytes.len() as u64 > max_bytes {
        bytes.truncate(max_bytes as usize);
        bytes.truncate(bytes.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1));
    }
    if recovery_failed && bytes.last() != Some(&b'\n') {
        bytes.truncate(bytes.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1));
    }
    decode_history(&bytes, decode)
}
/// Strict background snapshot after the caller acquired and recovered the
/// shared score gate. Keep the old bounded-prefix semantics for oversized
/// histories, but surface I/O/lock errors rather than publishing an empty view.
fn read_history_under_gate<T>(
    path: &Path,
    max_bytes: u64,
    decode: impl Fn(&str) -> Option<T>,
) -> io::Result<Vec<T>> {
    let _guard = lock(path)?;
    recover_locked(path, max_bytes)?;
    let mut file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)
    {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let stamp = FileStamp::from_metadata(&file.metadata()?)
        .ok_or_else(|| intent_error("historique non régulier"))?;
    let mut bytes = Vec::new();
    (&mut file).take(max_bytes + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != stamp.size.min(max_bytes + 1)
        || FileStamp::from_metadata(&file.metadata()?) != Some(stamp)
        || FileStamp::from_metadata(&fs::symlink_metadata(path)?) != Some(stamp)
    {
        return Err(intent_error("historique modifié pendant la lecture"));
    }
    if bytes.len() as u64 > max_bytes {
        bytes.truncate(max_bytes as usize);
        bytes.truncate(bytes.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1));
    }
    Ok(decode_history(&bytes, decode))
}
pub(crate) fn decode_history<T>(bytes: &[u8], decode: impl Fn(&str) -> Option<T>) -> Vec<T> {
    bytes
        .split(|&b| b == b'\n')
        .filter_map(|line| std::str::from_utf8(line).ok())
        .filter_map(|line| decode(line.strip_suffix('\r').unwrap_or(line)))
        .collect()
}

/// A bounded, exact snapshot of a versioned settings file. Parse this same
/// text at load time and compare it under the writer lock before replacing it.
/// Wrong identities and unsupported formats are read-only, not empty files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Snapshot {
    Missing,
    Present(String),
    Unreadable,
}

/// A published snapshot is visible to all cooperating readers even when
/// the final directory sync fails. Returning a normal write error would
/// make callers roll back their memory state after an actual publication.
#[derive(Debug)]
enum SnapshotCommit {
    Durable,
    PublishedUnsynced(io::Error),
}

impl Snapshot {
    pub(crate) fn read(path: &Path, limit: u64) -> Self {
        match read_regular_text(path, limit) {
            Ok(content) => Self::Present(content),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Self::Missing,
            Err(_) => Self::Unreadable,
        }
    }

    pub(crate) fn load(path: &Path, limit: u64, headers: &[&str], identity: Option<&str>) -> Self {
        let snapshot = Self::read(path, limit);
        if let Self::Present(content) = &snapshot {
            let mut lines = content.lines();
            if !lines.next().is_some_and(|header| headers.contains(&header))
                || identity.is_some_and(|id| lines.next() != Some(id))
            {
                return Self::Unreadable;
            }
        }
        snapshot
    }

    pub(crate) fn text(&self) -> Option<&str> {
        match self {
            Self::Present(content) => Some(content),
            _ => None,
        }
    }

    /// Serialise into a bounded buffer, compare under the stable sibling lock,
    /// then publish with a fresh exclusively created temporary file. Never
    /// delete a temporary file that this operation did not create.
    pub(crate) fn replace(
        &mut self,
        path: &Path,
        limit: u64,
        encode: impl FnOnce(&mut Vec<u8>) -> io::Result<()>,
    ) -> io::Result<()> {
        match self.replace_with_sync(path, limit, encode, sync_parent)? {
            SnapshotCommit::Durable => {}
            SnapshotCommit::PublishedUnsynced(error) => {
                eprintln!(
                    "Réglages publiés, durabilité incertaine pour {} : {error}",
                    path.display()
                );
            }
        }
        Ok(())
    }

    fn replace_with_sync(
        &mut self,
        path: &Path,
        limit: u64,
        encode: impl FnOnce(&mut Vec<u8>) -> io::Result<()>,
        sync_directory: impl FnOnce(&Path) -> io::Result<()>,
    ) -> io::Result<SnapshotCommit> {
        if matches!(self, Self::Unreadable) {
            return Err(io::Error::other(
                "Fichier de réglages illisible ou identité incorrecte ; original conservé.",
            ));
        }
        let mut bytes = Vec::new();
        encode(&mut bytes)?;
        if bytes.len() as u64 > limit {
            return Err(io::Error::other(
                "Limite de taille des réglages atteinte ; original conservé.",
            ));
        }
        let content = String::from_utf8(bytes)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid UTF-8 settings"))?;
        let _lock = lock(path)?;
        ensure_current(&Self::read(path, limit), self)?;

        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQUENCE: AtomicU64 = AtomicU64::new(0);
        let (mut file, temporary) = loop {
            let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
            let candidate = path.with_extension(format!("tmp-{}-{sequence}", std::process::id()));
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&candidate)
            {
                Ok(file) => break (file, candidate),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        };
        let result = (|| {
            file.write_all(content.as_bytes())?;
            file.sync_all()?;
            fs::rename(&temporary, path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        result?;
        *self = Self::Present(content);
        Ok(match sync_directory(path) {
            Ok(()) => SnapshotCommit::Durable,
            Err(error) => SnapshotCommit::PublishedUnsynced(error),
        })
    }
}

/// Read a small typed preference from the actual bounded regular descriptor.
/// The caller's parser retains the existing format and fallback semantics.
pub(crate) fn load_value<T: Default>(
    path: &Path,
    limit: u64,
    decode: impl FnOnce(&str) -> Option<T>,
) -> T {
    Snapshot::read(path, limit)
        .text()
        .and_then(decode)
        .unwrap_or_default()
}

/// Apply only the intended changes to the latest valid stored value.
/// Unknown formats and malformed files are never silently replaced.
/// Snapshot::replace checks the exact bytes again under the stable writer lock.
pub(crate) fn update_value<T: Default>(
    path: &Path,
    limit: u64,
    decode: impl FnOnce(&str) -> Option<T>,
    change: impl FnOnce(&mut T) -> io::Result<()>,
    encode: impl FnOnce(&T) -> io::Result<String>,
) -> io::Result<T> {
    let mut snapshot = Snapshot::read(path, limit);
    let invalid = || io::Error::other("Fichier de réglages illisible ; original conservé.");
    let mut stored = match &snapshot {
        Snapshot::Missing => T::default(),
        Snapshot::Present(text) => decode(text).ok_or_else(invalid)?,
        Snapshot::Unreadable => return Err(invalid()),
    };
    change(&mut stored)?;
    let text = encode(&stored)?;
    snapshot.replace(path, limit, |bytes| bytes.write_all(text.as_bytes()))?;
    Ok(stored)
}

/// Three-way field merge; a change to another field is preserved, and a
/// competing edit of the same field is refused unless already identical.
pub(crate) fn merge_field<T: Clone + PartialEq>(
    stored: &mut T,
    previous: &T,
    desired: &T,
) -> io::Result<()> {
    if previous != desired {
        if stored != desired {
            ensure_current(stored, previous)?;
        }
        *stored = desired.clone();
    }
    Ok(())
}

#[derive(Debug)]
struct UncertainAppend {
    message: String,
    receipt: AppendReceipt,
}
impl std::fmt::Display for UncertainAppend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.message.fmt(f)
    }
}
impl std::error::Error for UncertainAppend {}

/// The exact bounded journal, not the score's textual equality, identifies
/// a transaction that may already have committed.
#[derive(Clone, Debug)]
pub(crate) struct AppendReceipt {
    journal: std::path::PathBuf,
    intent: Vec<u8>,
}

fn uncertain_error(journal: &Path, intent: &[u8], message: String) -> io::Error {
    io::Error::other(UncertainAppend {
        message,
        receipt: AppendReceipt {
            journal: journal.to_owned(),
            intent: intent.to_vec(),
        },
    })
}

pub(crate) fn uncertain_append(error: &io::Error) -> Option<AppendReceipt> {
    error
        .get_ref()?
        .downcast_ref::<UncertainAppend>()
        .map(|source| source.receipt.clone())
}

// The intent is a private, bounded binary record. The public TSV is unchanged.
// MD5 here detects accidental corruption/foreign content, not malicious edits.
const INTENT_MAGIC: &[u8; 8] = b"OSAPP01\n";
const MAX_INTENT_PAYLOAD: usize = 128 * 1024;
const INTENT_HEADER: usize = 8 + 8 + 8 + 8 + 16;
fn intent_path(path: &Path) -> std::path::PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".intent");
    name.into()
}
pub(crate) fn has_append_intent(path: &Path) -> bool {
    !matches!(fs::symlink_metadata(intent_path(path)), Err(e) if e.kind() == io::ErrorKind::NotFound)
}
fn sync_parent(path: &Path) -> io::Result<()> {
    File::open(
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
    )?
    .sync_all()
}
fn intent_error(message: &str) -> io::Error {
    io::Error::other(format!("Journal d'historique conservé : {message}"))
}
fn open_history(path: &Path, create: bool) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .append(true)
        .create(create)
        .mode(0o600)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(intent_error("historique non régulier"));
    }
    Ok(file)
}
fn history_bytes(file: &mut File, path: &Path, limit: u64) -> io::Result<(FileStamp, Vec<u8>)> {
    let before = FileStamp::from_metadata(&file.metadata()?)
        .ok_or_else(|| intent_error("historique non régulier"))?;
    if before.size > limit {
        return Err(io::Error::other(
            "Historique saturé : limite de taille atteinte ; données conservées.",
        ));
    }
    file.seek(SeekFrom::Start(0))?;
    let mut bytes = Vec::new();
    (&mut *file).take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != before.size
        || FileStamp::from_metadata(&file.metadata()?) != Some(before)
        || FileStamp::from_metadata(&fs::symlink_metadata(path)?) != Some(before)
    {
        return Err(intent_error("historique modifié pendant la lecture"));
    }
    Ok((before, bytes))
}
fn encode_intent(stamp: FileStamp, prefix: &[u8], payload: &[u8]) -> io::Result<Vec<u8>> {
    if payload.is_empty() || payload.len() > MAX_INTENT_PAYLOAD || !payload.ends_with(b"\n") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid history append",
        ));
    }
    let mut bytes = Vec::with_capacity(INTENT_HEADER + payload.len() + 16);
    bytes.extend_from_slice(INTENT_MAGIC);
    bytes.extend_from_slice(&stamp.dev.to_le_bytes());
    bytes.extend_from_slice(&stamp.ino.to_le_bytes());
    bytes.extend_from_slice(&(prefix.len() as u64).to_le_bytes());
    bytes.extend_from_slice(&md5::compute(prefix).0);
    bytes.extend_from_slice(payload);
    let checksum = md5::compute(&bytes);
    bytes.extend_from_slice(&checksum.0);
    Ok(bytes)
}
fn publish_intent(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let (mut file, temp) = loop {
        let mut name = path.as_os_str().to_os_string();
        name.push(format!(
            ".tmp-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let temp = std::path::PathBuf::from(name);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)
        {
            Ok(file) => break (file, temp),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    };
    let published = file
        .write_all(bytes)
        .and_then(|()| file.sync_all())
        // Publish without replacing any existing intent, even after a crash.
        .and_then(|()| fs::hard_link(&temp, path));
    let _ = fs::remove_file(&temp);
    published?;
    // The intent now exists; a failed directory sync is an uncertain outcome.
    sync_parent(path).map_err(|e| {
        uncertain_error(
            path,
            bytes,
            format!("Publication du journal incertaine : {e}"),
        )
    })
}
fn read_intent(path: &Path) -> io::Result<Vec<u8>> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)?;
    let max = (INTENT_HEADER + MAX_INTENT_PAYLOAD + 16) as u64;
    if !file.metadata().is_ok_and(|m| m.is_file() && m.len() <= max) {
        return Err(intent_error("intention non régulière ou trop volumineuse"));
    }
    let mut bytes = Vec::new();
    file.take(max + 1).read_to_end(&mut bytes)?;
    if bytes.len() < INTENT_HEADER + 17
        || bytes.len() as u64 > max
        || !bytes.starts_with(INTENT_MAGIC)
        || md5::compute(&bytes[..bytes.len() - 16]).0 != bytes[bytes.len() - 16..]
    {
        return Err(intent_error("intention invalide ou corrompue"));
    }
    Ok(bytes)
}
// Caller holds the stable history lock. No truncation of a foreign suffix.
fn finish_intent(path: &Path, file: &mut File, max_bytes: u64, intent: &[u8]) -> io::Result<()> {
    let (stamp, bytes) = history_bytes(file, path, max_bytes)?;
    let u64_at =
        |at: usize| u64::from_le_bytes(intent[at..at + 8].try_into().expect("validated intent"));
    let offset = usize::try_from(u64_at(24)).map_err(|_| intent_error("offset invalide"))?;
    let payload = &intent[INTENT_HEADER..intent.len() - 16];
    if stamp.dev != u64_at(8)
        || stamp.ino != u64_at(16)
        || offset > bytes.len()
        || (offset as u64).saturating_add(payload.len() as u64) > max_bytes
        || !payload.ends_with(b"\n")
        || md5::compute(&bytes[..offset]).0 != intent[32..48]
        || !payload.starts_with(&bytes[offset..])
    {
        return Err(intent_error(
            "identité, préfixe ou suffixe incompatible ; récupération manuelle requise",
        ));
    }
    file.write_all(&payload[bytes.len() - offset..])?;
    file.sync_all()?;
    Ok(())
}
fn clear_intent(path: &Path) -> io::Result<()> {
    fs::remove_file(intent_path(path))?;
    sync_parent(path)
}
/// Finish a previous append before accepting a new operation. Never deduce
/// transaction identity from equal score lines; only the recorded offset.
pub(crate) fn recover_locked(path: &Path, max_bytes: u64) -> io::Result<()> {
    if !has_append_intent(path) {
        return Ok(());
    }
    let intent = read_intent(&intent_path(path))?;
    let mut file = open_history(path, false)?;
    sync_parent(path)?;
    finish_intent(path, &mut file, max_bytes, &intent)?;
    clear_intent(path)
}
/// Verify a complete recorded transaction, allowing later legitimate appends.
/// The receipt is privately constructed from encode_intent, so its header
/// and checksum were generated by us. It is never loaded from an external file.
fn verify_receipt(stamp: FileStamp, bytes: &[u8], receipt: &AppendReceipt) -> io::Result<()> {
    let intent = &receipt.intent;
    let u64_at =
        |at: usize| u64::from_le_bytes(intent[at..at + 8].try_into().expect("receipt header"));
    let offset = usize::try_from(u64_at(24)).map_err(|_| intent_error("offset invalide"))?;
    let payload = &intent[INTENT_HEADER..intent.len() - 16];
    let end = offset
        .checked_add(payload.len())
        .ok_or_else(|| intent_error("offset invalide"))?;
    if stamp.dev != u64_at(8)
        || stamp.ino != u64_at(16)
        || end > bytes.len()
        || md5::compute(&bytes[..offset]).0 != intent[32..48]
        || bytes[offset..end] != *payload
    {
        return Err(intent_error(
            "transaction non confirmée ; récupération manuelle requise",
        ));
    }
    Ok(())
}

/// Reconcile an uncertain result without ever creating a second append.
/// A different pending journal may be recovered only after the receipt's
/// exact committed range is established.
pub(crate) fn reconcile_append(
    path: &Path,
    max_bytes: u64,
    receipt: &AppendReceipt,
) -> io::Result<Vec<u8>> {
    let journal = intent_path(path);
    if journal != receipt.journal {
        return Err(intent_error("reçu destiné à un autre historique"));
    }
    let _pair = score_transaction::legacy_gate(path)?;
    let _guard = lock(path)?;
    let mut file = open_history(path, false)?;
    let (stamp, bytes) = history_bytes(&mut file, path, max_bytes)?;
    if has_append_intent(path) {
        let current = read_intent(&journal)?;
        if current != receipt.intent {
            verify_receipt(stamp, &bytes, receipt)?;
        }
        recover_locked(path, max_bytes)?;
    } else {
        verify_receipt(stamp, &bytes, receipt)?;
    }
    // Read back from the original descriptor and verify its pathname identity.
    let (stamp, bytes) = history_bytes(&mut file, path, max_bytes)?;
    verify_receipt(stamp, &bytes, receipt)?;
    file.sync_all()?;
    sync_parent(path)?;
    Ok(bytes)
}

/// Keep a cooperating writer out while loading the recovered history. A
/// contended or read-only history is still viewable, but never treat a
/// possibly interrupted tail as an ordinary legacy final record.
pub(crate) fn history_read_guard(path: &Path, max_bytes: u64) -> (Option<HistoryLock>, bool) {
    if matches!(fs::symlink_metadata(path), Err(e) if e.kind() == io::ErrorKind::NotFound)
        && !has_append_intent(path)
    {
        return (None, false);
    }
    match lock(path) {
        Ok(guard) => {
            let failed = recover_locked(path, max_bytes)
                .map_err(|error| {
                    eprintln!("Récupération de {} : {error}", path.display());
                })
                .is_err();
            (Some(guard), failed)
        }
        Err(error) => {
            let pending = has_append_intent(path) || error.kind() == io::ErrorKind::WouldBlock;
            if pending {
                eprintln!("Récupération de {} : {error}", path.display());
            }
            (None, pending)
        }
    }
}
#[cfg(test)]
thread_local! {
    static INTERRUPT_APPEND: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub(crate) fn interrupt_next_append() {
    INTERRUPT_APPEND.with(|flag| flag.set(true));
}

/// Append an exact payload under the caller's stable lock. Once publication
/// starts, a failed commit is uncertain and must not be automatically retried
/// as a new transaction. Recovery will finish the existing intention.
pub(crate) fn durable_append_locked(
    path: &Path,
    file: &mut File,
    prefix: &[u8],
    payload: &[u8],
    max_bytes: u64,
) -> io::Result<()> {
    let (stamp, actual) = history_bytes(file, path, max_bytes)?;
    if actual != prefix {
        return Err(intent_error("préfixe modifié avant écriture"));
    }
    if stamp.size.saturating_add(payload.len() as u64) > max_bytes {
        return Err(io::Error::other(
            "Historique saturé : limite de taille atteinte ; données conservées.",
        ));
    }
    let intent = encode_intent(stamp, prefix, payload)?;
    // Ensure a newly created history inode and its directory entry survive
    // before publishing an intent that references that inode.
    file.sync_all()?;
    sync_parent(path)?;
    publish_intent(&intent_path(path), &intent)?;
    #[cfg(test)]
    if INTERRUPT_APPEND.with(|flag| flag.replace(false)) {
        file.write_all(&payload[..payload.len() / 2]).unwrap();
        return Err(uncertain_error(
            &intent_path(path),
            &intent,
            "Panne injectée après append partiel".into(),
        ));
    }
    finish_intent(path, file, max_bytes, &intent).map_err(|error| {
        uncertain_error(
            &intent_path(path),
            &intent,
            format!("Écriture de l'historique incertaine ; journal conservé : {error}"),
        )
    })?;
    // The exact payload is durable. A cleanup failure must not turn a
    // committed score into a retryable error.
    if let Err(error) = clear_intent(path) {
        eprintln!(
            "Historique enregistré ; nettoyage du journal {} : {error}",
            path.display()
        );
    }
    Ok(())
}

/// Keep an independent, exact legacy-format record when its main history
/// cannot be written. Never replay a rescue automatically: a failed sync
/// or a crash between append and cleanup can leave an already saved score.
#[cfg(test)]
pub(crate) fn rescue_score(history_path: &Path, record: &str) -> io::Result<std::path::PathBuf> {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    if record.len() > 64 * 1024 || !record.ends_with('\n') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid recovery record",
        ));
    }
    let directory = history_path.with_file_name("score-recovery");
    fs::create_dir_all(&directory)?;
    let stem = history_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("score");
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let (mut file, path) = loop {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = directory.join(format!("{stem}-{timestamp}-{}-{n}.tsv", std::process::id()));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(file) => break (file, path),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    };
    let result = file
        .write_all(record.as_bytes())
        .and_then(|()| file.sync_all())
        .and_then(|()| File::open(&directory)?.sync_all())
        .and_then(|()| File::open(directory.parent().unwrap_or(Path::new(".")))?.sync_all());
    if let Err(error) = result {
        let _ = fs::remove_file(&path);
        return Err(error);
    }
    Ok(path)
}

#[cfg(test)]
pub(crate) fn remove_rescue(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => {
            if let Some(parent) = path.parent() {
                File::open(parent)?.sync_all()?;
            }
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// Append a complete line without exceeding the reader's limit, including
/// the separator needed after an interrupted previous write. Never truncate
/// a saturated log. Serialize competing writers and the projected-size check.
#[cfg(test)]
pub(crate) fn append_line(path: &Path, line: &str, max_bytes: u64) -> io::Result<Vec<u8>> {
    let _pair = score_transaction::legacy_gate(path)?;
    let _lock = lock(path)?;
    recover_locked(path, max_bytes)?;
    let mut file = open_history(path, true)?;
    let (_, mut prefix) = history_bytes(&mut file, path, max_bytes)?;
    let mut payload = Vec::with_capacity(line.len().saturating_add(1));
    if !prefix.is_empty() && prefix.last() != Some(&b'\n') {
        payload.push(b'\n');
    }
    payload.extend_from_slice(line.as_bytes());
    durable_append_locked(path, &mut file, &prefix, &payload, max_bytes)?;
    prefix.extend_from_slice(&payload);
    Ok(prefix)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shared encode_hex must preserve the exact output of the previous encoders.
    mod legacy_hex {
        pub fn history(data: &str) -> String {
            let mut s = String::with_capacity(data.len() * 2);
            for byte in data.bytes() {
                s.push_str(&format!("{byte:02x}"));
            }
            s
        }
        pub fn hand_history(v: &str) -> String {
            v.bytes().map(|b| format!("{b:02x}")).collect()
        }
        pub fn rhythm_history(s: &str) -> String {
            s.as_bytes().iter().map(|b| format!("{b:02x}")).collect()
        }
        pub fn fingering(source: &str) -> String {
            source.bytes().map(|b| format!("{b:02x}")).collect()
        }
        pub fn loop_store(source: &str) -> String {
            let mut encoded = String::with_capacity(source.len() * 2);
            for byte in source.bytes() {
                encoded.push_str(&format!("{byte:02x}"));
            }
            encoded
        }
        pub fn library_stats(value: &str) -> String {
            let mut encoded = String::with_capacity(value.len() * 2);
            for byte in value.as_bytes() {
                encoded.push_str(&format!("{byte:02x}"));
            }
            encoded
        }
    }

    #[test]
    fn encode_hex_matches_the_six_legacy_encoders() {
        let all_bytes: String = (0u8..=127).map(char::from).collect();
        let samples = [
            "",
            "Joueur 1",
            "morceau.mid",
            "/home/é/Musique/Chopin – Nocturne №2.mid",
            "\t\n\r\0",
            "日本語🎹",
            all_bytes.as_str(),
        ];
        let legacy: [fn(&str) -> String; 6] = [
            legacy_hex::history,
            legacy_hex::hand_history,
            legacy_hex::rhythm_history,
            legacy_hex::fingering,
            legacy_hex::loop_store,
            legacy_hex::library_stats,
        ];
        for sample in samples {
            let encoded = encode_hex(sample);
            for old in legacy {
                assert_eq!(encoded, old(sample));
            }
            assert_eq!(decode_hex(&encoded).as_deref(), Some(sample));
        }
        assert_eq!(encode_hex("é\n"), "c3a90a");
    }

    #[test]
    fn history_lock_releases_even_with_inherited_file_description() {
        let dir = std::env::temp_dir().join(format!("osyn-lock-dup-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("scores.tsv");
        let first = lock(&path).unwrap();
        // A duplicated fd shares the same open file description, as after fork.
        let inherited = first.0.try_clone().unwrap();
        assert!(matches!(lock(&path), Err(e) if e.kind() == io::ErrorKind::WouldBlock));
        drop(first);
        let second = lock(&path).unwrap();
        drop(inherited);
        assert!(matches!(lock(&path), Err(e) if e.kind() == io::ErrorKind::WouldBlock));
        drop(second);
        drop(lock(&path).unwrap());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn named_publication_never_renames_or_overwrites_even_during_a_race() {
        let dir = std::env::temp_dir().join(format!("synthesis-named-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("My score.mid");
        let winners = std::thread::scope(|scope| {
            let mut workers = Vec::new();
            for i in 0..8 {
                let path = &path;
                workers.push(scope.spawn(move || publish_named(path, &[i; 4096])));
            }
            workers
                .into_iter()
                .map(|w| w.join().unwrap())
                .collect::<Vec<_>>()
        });
        assert_eq!(winners.iter().filter(|w| w.is_ok()).count(), 1);
        assert!(
            winners
                .iter()
                .filter_map(|w| w.as_ref().err())
                .all(|e| e.kind() == io::ErrorKind::AlreadyExists)
        );
        let content = fs::read(&path).unwrap();
        assert_eq!(content.len(), 4096);
        assert!(content.iter().all(|&b| b == content[0]));
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        assert!(publish_named(&path, b"do not replace").is_err());
        assert_eq!(fs::read(&path).unwrap(), content);
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn unique_publication_is_complete_without_replacement() {
        let dir = std::env::temp_dir().join(format!("osyn-publish-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("0.mid"), b"foreign").unwrap();
        std::thread::scope(|scope| {
            for i in 1..=8 {
                let dir = &dir;
                scope.spawn(move || {
                    let bytes = vec![i; 65536];
                    let p = publish_unique(dir, &bytes, |n| format!("{n}.mid")).unwrap();
                    assert_eq!(fs::read(p).unwrap(), bytes);
                });
            }
        });
        assert_eq!(fs::read(dir.join("0.mid")).unwrap(), b"foreign");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 9);
        let mut name = "𠀀".repeat(100);
        truncate_filename(&mut name);
        assert_eq!(name.len(), 240);
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn publication_reaps_only_inactive_v2_stages() {
        let dir = std::env::temp_dir().join(format!("osyn-reap-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        use std::os::unix::fs::DirBuilderExt;
        let make = |name: &str| {
            let p = dir.join(name);
            fs::DirBuilder::new().mode(0o700).create(&p).unwrap();
            p
        };
        let payload = |p: &Path| {
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(p.join("payload"))
                .unwrap()
                .write_all(b"private")
                .unwrap();
        };
        let orphan = make(".osyn-stage-v2-123-1");
        payload(&orphan);
        let empty = make(".osyn-stage-v2-123-2");
        let active = make(".osyn-stage-v2-123-3");
        payload(&active);
        let foreign = make(".osyn-stage-v2-123-4");
        payload(&foreign);
        fs::write(foreign.join("extra"), b"foreign").unwrap();
        let legacy = make(".osyn-stage-123-5");
        payload(&legacy);
        let symlink = make(".osyn-stage-v2-123-6");
        std::os::unix::fs::symlink(legacy.join("payload"), symlink.join("payload")).unwrap();
        let active_lock = open_stage_directory(&active, true).unwrap();
        assert!(try_stage_lock(&active_lock));
        let published = publish_unique(&dir, b"complete", |n| format!("{n}.mid")).unwrap();
        assert_eq!(fs::read(published).unwrap(), b"complete");
        assert!(!orphan.exists() && !empty.exists());
        for p in [&active, &foreign, &legacy, &symlink] {
            assert!(p.join("payload").exists());
        }
        drop(active_lock);
        publish_unique(&dir, b"second", |n| format!("{n}.mid")).unwrap();
        assert!(!active.exists());
        assert!(foreign.exists() && legacy.exists() && symlink.exists());
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn unique_publication_rename_noreplace_fallback_is_atomic_and_non_destructive() {
        let dir = std::env::temp_dir().join(format!("osyn-publish-rename-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("0.mid"), b"foreign").unwrap();
        std::os::unix::fs::symlink("missing", dir.join("1.mid")).unwrap();
        std::thread::scope(|scope| {
            for i in 1..=8 {
                let dir = &dir;
                scope.spawn(move || {
                    let bytes = vec![i; 65536];
                    let path = publish_unique_with(
                        dir,
                        &bytes,
                        |n| format!("{n}.mid"),
                        |_, _| Err(io::Error::from_raw_os_error(libc::EOPNOTSUPP)),
                    )
                    .unwrap();
                    assert_eq!(fs::read(path).unwrap(), bytes);
                });
            }
        });
        assert_eq!(fs::read(dir.join("0.mid")).unwrap(), b"foreign");
        assert_eq!(
            fs::read_link(dir.join("1.mid")).unwrap(),
            Path::new("missing")
        );
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 10);
        let error = publish_unique_with(
            &dir,
            b"x",
            |n| format!("new{n}.mid"),
            |_, _| Err(io::Error::from_raw_os_error(libc::EIO)),
        )
        .unwrap_err();
        assert_eq!(error.raw_os_error(), Some(libc::EIO));
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 10);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn audit_regression_regular_file_rejects_growth_and_in_place_rewrite() {
        let root = std::env::temp_dir().join(format!("osyn-read-identity-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let path = root.join("score");
        fs::write(&path, b"abc").unwrap();
        assert_eq!(read_regular_bytes(&path, 3).unwrap(), b"abc");
        assert!(read_regular_bytes(&path, 2).is_err());
        let grown = with_regular_file(&path, 3, |reader| {
            fs::write(&path, b"abcde")?;
            let mut bytes = Vec::new();
            reader.read_to_end(&mut bytes)?;
            assert_eq!(bytes.len(), 4); // budget + detection byte
            Ok(bytes)
        });
        assert!(grown.is_err());
        let rewritten = with_regular_file(&path, 5, |reader| {
            let mut bytes = Vec::new();
            reader.read_to_end(&mut bytes)?;
            fs::write(&path, b"12345")?;
            Ok(bytes)
        });
        assert!(rewritten.is_err());
        let replacement = with_regular_file(&path, 5, |reader| {
            let mut bytes = Vec::new();
            reader.read_to_end(&mut bytes)?;
            fs::rename(&path, root.join("old"))?;
            fs::write(&path, b"12345")?;
            Ok(bytes)
        });
        assert!(replacement.is_err());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn audit_regression_resource_and_snapshot_read_limits() {
        use std::os::unix::ffi::OsStrExt;
        let root = std::env::temp_dir().join(format!("osyn-resource-read-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let path = root.join("ui.xml");
        assert_eq!(Snapshot::read(&path, 8), Snapshot::Missing);
        fs::write(&path, b"<ui/>").unwrap();
        assert_eq!(Snapshot::read(&path, 5), Snapshot::Present("<ui/>".into()));
        assert_eq!(Snapshot::read(&path, 4), Snapshot::Unreadable);
        assert_eq!(read_resource_xml(&path).unwrap(), "<ui/>");
        fs::write(&path, [0xff]).unwrap();
        assert_eq!(Snapshot::read(&path, 8), Snapshot::Unreadable);
        assert!(read_resource_xml(&path).is_err());
        File::create(&path)
            .unwrap()
            .set_len(16 * 1024 * 1024 + 1)
            .unwrap();
        assert!(read_resource_xml(&path).is_err());
        fs::remove_file(&path).unwrap();
        let fifo = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: valid C string pointing to the test's private path.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        assert_eq!(Snapshot::read(&path, 8), Snapshot::Unreadable);
        assert!(read_resource_xml(&path).is_err());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn audit_regression_snapshot_publication_and_sync_are_distinct() {
        let root = std::env::temp_dir().join(format!("osyn-snapshot-sync-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let path = root.join("prefs.tsv");
        fs::write(&path, "old\n").unwrap();
        let mut snapshot = Snapshot::read(&path, 64);
        let failed = snapshot.replace_with_sync(
            &path,
            64,
            |_| Err(io::Error::other("encode")),
            |_| panic!("sync must not run before publication"),
        );
        assert!(failed.is_err());
        assert_eq!(snapshot, Snapshot::Present("old\n".into()));
        assert_eq!(fs::read_to_string(&path).unwrap(), "old\n");
        let outcome = snapshot
            .replace_with_sync(
                &path,
                64,
                |out| out.write_all(b"new\n"),
                |p| {
                    assert_eq!(fs::read_to_string(p).unwrap(), "new\n");
                    Err(io::Error::other("injected directory sync failure"))
                },
            )
            .unwrap();
        assert!(matches!(outcome, SnapshotCommit::PublishedUnsynced(_)));
        assert_eq!(snapshot, Snapshot::Present("new\n".into()));
        assert_eq!(Snapshot::read(&path, 64), snapshot);
        let outcome = snapshot
            .replace_with_sync(&path, 64, |out| out.write_all(b"next\n"), sync_parent)
            .unwrap();
        assert!(matches!(outcome, SnapshotCommit::Durable));
        assert_eq!(fs::read_to_string(&path).unwrap(), "next\n");
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        let _ = fs::remove_dir_all(root);
    }

    // Spawned by the parent test in a separate process. SIGKILL bypasses
    // Rust destructors, simulating interruption at a known durable boundary.
    #[test]
    #[ignore = "child process of the crash recovery test"]
    fn journal_crash_child() {
        let path =
            std::path::PathBuf::from(std::env::var_os("OSYN_CRASH_HISTORY").expect("child path"));
        let phase = std::env::var("OSYN_CRASH_PHASE").expect("child phase");
        let _guard = lock(&path).unwrap();
        let mut file = open_history(&path, false).unwrap();
        let (stamp, prefix) = history_bytes(&mut file, &path, 1024).unwrap();
        let payload = b"same score\n";
        let intent = encode_intent(stamp, &prefix, payload).unwrap();
        file.sync_all().unwrap();
        sync_parent(&path).unwrap();
        publish_intent(&intent_path(&path), &intent).unwrap();
        match phase.as_str() {
            "intent" => {}
            "partial" => {
                file.write_all(&payload[..4]).unwrap();
                file.sync_all().unwrap();
            }
            "complete" => {
                file.write_all(payload).unwrap();
            }
            "synced" => {
                file.write_all(payload).unwrap();
                file.sync_all().unwrap();
            }
            "cleaned" => {
                file.write_all(payload).unwrap();
                file.sync_all().unwrap();
                clear_intent(&path).unwrap();
            }
            _ => panic!("invalid phase"),
        }
        // SAFETY: deliberately stop only this dedicated child process.
        unsafe {
            libc::raise(libc::SIGKILL);
        }
        panic!("SIGKILL returned");
    }

    #[test]
    fn audit_regression_durable_history_recovery_after_sigkill() {
        use std::os::unix::process::ExitStatusExt;
        let root = std::env::temp_dir().join(format!("osyn-journal-crash-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        for phase in ["intent", "partial", "complete", "synced", "cleaned"] {
            let path = root.join(format!("{phase}.tsv"));
            fs::write(&path, b"same score\n").unwrap();
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "persistence::tests::journal_crash_child",
                    "--ignored",
                ])
                .env("OSYN_CRASH_HISTORY", &path)
                .env("OSYN_CRASH_PHASE", phase)
                .stdout(std::process::Stdio::null())
                .status()
                .unwrap();
            assert_eq!(status.signal(), Some(libc::SIGKILL), "{phase}");
            let lines = read_history(&path, 1024, |s| (!s.is_empty()).then(|| s.to_owned()));
            assert_eq!(lines, vec!["same score", "same score"], "{phase}");
            assert_eq!(fs::read(&path).unwrap(), b"same score\nsame score\n");
            assert!(!has_append_intent(&path));
            append_line(&path, "same score\n", 1024).unwrap();
            assert_eq!(
                fs::read(&path).unwrap(),
                b"same score\nsame score\nsame score\n"
            );
        }
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn audit_regression_journal_preserves_conflicts_and_invalid_intents() {
        let root =
            std::env::temp_dir().join(format!("osyn-journal-conflicts-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        for variant in ["foreign", "prefix", "replaced", "corrupt"] {
            let path = root.join(format!("{variant}.tsv"));
            fs::write(&path, b"old\n").unwrap();
            let mut file = open_history(&path, false).unwrap();
            let (stamp, prefix) = history_bytes(&mut file, &path, 1024).unwrap();
            let mut intent = encode_intent(stamp, &prefix, b"new\n").unwrap();
            if variant == "corrupt" {
                intent[32] ^= 1;
            }
            publish_intent(&intent_path(&path), &intent).unwrap();
            match variant {
                "foreign" => file.write_all(b"alien\n").unwrap(),
                "prefix" => fs::write(&path, b"bad\n").unwrap(),
                "replaced" => {
                    fs::rename(&path, path.with_extension("old")).unwrap();
                    fs::write(&path, b"old\n").unwrap();
                }
                _ => {}
            }
            let before = fs::read(&path).unwrap();
            assert!(append_line(&path, "another\n", 1024).is_err(), "{variant}");
            assert_eq!(fs::read(&path).unwrap(), before);
            assert_eq!(fs::read(intent_path(&path)).unwrap(), intent);
        }
        let path = root.join("locked.tsv");
        fs::write(&path, b"existing\n").unwrap();
        let guard = lock(&path).unwrap();
        assert!(append_line(&path, "new\n", 1024).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"existing\n");
        drop(guard);
        append_line(&path, "new\n", 1024).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"existing\nnew\n");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn audit_regression_uncertain_receipt_reconciles_exact_range() {
        let root = std::env::temp_dir().join(format!("osyn-receipt-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        for variant in [
            "partial",
            "recovered",
            "later-pending",
            "missing",
            "prefix",
            "inode",
            "other-intent",
            "wrong-path",
            "locked",
        ] {
            let path = root.join(format!("{variant}.tsv"));
            fs::write(&path, b"same score\n").unwrap();
            interrupt_next_append();
            let err = append_line(&path, "same score\n", 1024).unwrap_err();
            let receipt = uncertain_append(&err).unwrap();
            let journal = intent_path(&path);
            let mut guard = None;
            match variant {
                "recovered" => {
                    append_line(&path, "same score\n", 1024).unwrap();
                }
                "later-pending" => {
                    append_line(&path, "same score\n", 1024).unwrap();
                    interrupt_next_append();
                    assert!(append_line(&path, "later\n", 1024).is_err());
                }
                "missing" => {
                    fs::remove_file(&journal).unwrap();
                }
                "prefix" => {
                    fs::write(&path, b"bad prefix\n").unwrap();
                }
                "inode" => {
                    fs::rename(&path, path.with_extension("old")).unwrap();
                    fs::write(&path, b"same score\nsame score\n").unwrap();
                }
                "other-intent" => {
                    fs::remove_file(&journal).unwrap();
                    fs::write(&path, b"same score\n").unwrap();
                    let mut file = open_history(&path, false).unwrap();
                    let (stamp, prefix) = history_bytes(&mut file, &path, 1024).unwrap();
                    let other = encode_intent(stamp, &prefix, b"alien\n").unwrap();
                    publish_intent(&journal, &other).unwrap();
                }
                "locked" => {
                    guard = Some(lock(&path).unwrap());
                }
                _ => {}
            }
            let before = fs::read(&path).unwrap();
            let journal_before = fs::read(&journal).ok();
            let result = if variant == "wrong-path" {
                reconcile_append(&root.join("elsewhere.tsv"), 1024, &receipt)
            } else {
                reconcile_append(&path, 1024, &receipt)
            };
            match variant {
                "partial" | "recovered" | "later-pending" => {
                    let expected: &[u8] = match variant {
                        "partial" => b"same score\nsame score\n",
                        "recovered" => b"same score\nsame score\nsame score\n",
                        _ => b"same score\nsame score\nsame score\nlater\n",
                    };
                    assert_eq!(result.unwrap(), expected, "{variant}");
                    assert_eq!(fs::read(&path).unwrap(), expected);
                    assert!(!has_append_intent(&path));
                    assert_eq!(reconcile_append(&path, 1024, &receipt).unwrap(), expected);
                }
                _ => {
                    assert!(result.is_err(), "{variant}");
                    assert_eq!(fs::read(&path).unwrap(), before);
                    assert_eq!(fs::read(&journal).ok(), journal_before);
                }
            }
            drop(guard);
        }
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn audit_regression_independent_score_rescue() {
        let root = std::env::temp_dir().join(format!("osyn-append-rescue-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let path = root.join("scores.tsv");
        fs::write(&path, b"original\n").unwrap();
        let a = rescue_score(&path, "score\n").unwrap();
        let b = rescue_score(&path, "score\n").unwrap();
        assert_ne!(a, b);
        assert_eq!(fs::read(&a).unwrap(), b"score\n");
        assert_eq!(fs::read(&b).unwrap(), b"score\n");
        remove_rescue(&a).unwrap();
        assert!(!a.exists());
        assert!(b.exists());
        assert_eq!(fs::read(&path).unwrap(), b"original\n");
        let _ = fs::remove_dir_all(root);
    }
}
