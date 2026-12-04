// SPDX-License-Identifier: AGPL-3.0-only
//! Bounded diagnostic log of normalized MIDI events after ALSA filtering and routing.
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const MAX_LOG_BYTES: usize = 2 * 1024 * 1024;
const MAX_ENTRY_BYTES: usize = 2048;

pub struct DiagnosticLog {
    path: PathBuf,
    enabled: bool,
}

impl DiagnosticLog {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            enabled: false,
        }
    }

    pub fn default_path() -> PathBuf {
        crate::app_paths::state_file("diagnostics.log")
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn toggle(&mut self) -> io::Result<bool> {
        let next = !self.enabled;
        if next {
            if let Some(parent) = self.path.parent() {
                fs::create_dir_all(parent)?;
            }
            append_bounded(&self.path, "Synthesis diagnostic logging enabled")?;
        } else {
            append_bounded(&self.path, "Synthesis diagnostic logging disabled")?;
        }
        self.enabled = next;
        Ok(next)
    }

    pub fn record(&self, message: &str) -> io::Result<()> {
        if !self.enabled {
            return Ok(());
        }
        append_bounded(&self.path, message)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

fn append_bounded(path: &Path, line: &str) -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut end = line.len().min(MAX_ENTRY_BYTES);
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    let entry = &line[..end];
    let _lock = crate::persistence::lock(path)?;
    let mut file = OpenOptions::new()
        .append(true)
        .create(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Journal non régulier",
        ));
    }
    if metadata.len().saturating_add(entry.len() as u64 + 1) > MAX_LOG_BYTES as u64 {
        // Rotation is intentional only for this disposable diagnostic log.
        file.set_len(0)?;
        file.write_all(b"Synthesis diagnostic log truncated at 2 MiB\n")?;
    }
    writeln!(file, "{entry}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audit_regression_diagnostic_log_bounds_utf8_and_rejects_special_files() {
        use std::os::unix::{ffi::OsStrExt, fs::symlink};
        let dir =
            std::env::temp_dir().join(format!("osynth-diagnostic-bounds-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("log");
        append_bounded(&path, &"é".repeat(MAX_ENTRY_BYTES)).unwrap();
        let content = fs::read_to_string(&path).unwrap();
        assert_eq!(content.len(), MAX_ENTRY_BYTES + 1);
        let link = dir.join("link");
        symlink(&path, &link).unwrap();
        assert!(append_bounded(&link, "bad").is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), content);
        let fifo = dir.join("fifo");
        let name = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
        // SAFETY: private scratch directory, NUL-terminated pathname.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        assert!(append_bounded(&fifo, "bad").is_err());
        let lock = crate::persistence::lock(&path).unwrap();
        assert_eq!(
            append_bounded(&path, "busy").unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        drop(lock);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn records_only_while_enabled_and_toggles_persistently() {
        let dir = std::env::temp_dir().join(format!("osynth-diagnostic-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("diagnostics.log");
        let mut log = DiagnosticLog::new(path.clone());
        log.record("ignored").unwrap();
        assert!(!path.exists());
        assert!(log.toggle().unwrap());
        log.record("MIDI NoteOn ch=0 pitch=60 velocity=90").unwrap();
        assert!(!log.toggle().unwrap());
        let data = fs::read_to_string(path).unwrap();
        assert!(!data.contains("ignored"));
        assert!(data.contains("logging enabled"));
        assert!(data.contains("MIDI NoteOn ch=0 pitch=60 velocity=90"));
        assert!(data.contains("logging disabled"));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn truncates_a_full_log_before_appending() {
        let dir =
            std::env::temp_dir().join(format!("osynth-diagnostic-limit-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("diagnostics.log");
        fs::write(&path, vec![b'x'; MAX_LOG_BYTES]).unwrap();
        let mut log = DiagnosticLog::new(path.clone());
        log.toggle().unwrap();
        let data = fs::read_to_string(path).unwrap();
        assert!(data.starts_with("Synthesis diagnostic log truncated"));
        assert!(data.ends_with("Synthesis diagnostic logging enabled\n"));
        assert!(data.len() < 256);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn an_entry_that_would_cross_limit_restarts_within_the_limit() {
        let dir =
            std::env::temp_dir().join(format!("osynth-diagnostic-edge-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("diagnostics.log");
        fs::write(&path, vec![b'x'; MAX_LOG_BYTES - 4]).unwrap();
        let mut log = DiagnosticLog::new(path.clone());
        log.toggle().unwrap();
        let data = fs::read_to_string(path).unwrap();
        assert!(data.starts_with("Synthesis diagnostic log truncated"));
        assert!(data.len() < MAX_LOG_BYTES);
        let _ = fs::remove_dir_all(dir);
    }
}
