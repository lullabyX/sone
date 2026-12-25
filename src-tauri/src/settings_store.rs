use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use crate::crypto::Crypto;
use crate::{Settings, SoneError};

/// Why an existing settings file could not be read. `Io` may pass on its own,
/// so the file is left alone; `Corrupt` will not, so it may be set aside.
#[derive(Debug)]
pub enum ReadError {
    Io(std::io::Error),
    Corrupt(String),
}

impl From<ReadError> for SoneError {
    fn from(e: ReadError) -> Self {
        match e {
            ReadError::Io(e) => SoneError::Io(format!("cannot read settings: {e}")),
            ReadError::Corrupt(e) => SoneError::Parse(format!("settings file is unreadable: {e}")),
        }
    }
}

/// The settings file. Every write goes through `update`, which holds one lock
/// across read, change and write and never writes when the read failed, so a
/// failed read can no longer replace the user's settings with defaults.
pub struct SettingsStore {
    path: PathBuf,
    crypto: Arc<Crypto>,
    lock: Mutex<()>,
}

impl SettingsStore {
    pub fn new(path: PathBuf, crypto: Arc<Crypto>) -> Self {
        Self {
            path,
            crypto,
            lock: Mutex::new(()),
        }
    }

    fn guard(&self) -> MutexGuard<'_, ()> {
        self.lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// `Ok(None)` only when there is no settings file.
    pub fn read(&self) -> Result<Option<Settings>, ReadError> {
        let _g = self.guard();
        self.read_locked()
    }

    fn read_locked(&self) -> Result<Option<Settings>, ReadError> {
        let data = match fs::read(&self.path) {
            Ok(d) => d,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(ReadError::Io(e)),
        };
        let plain = self
            .crypto
            .decrypt(&data)
            .map_err(|e| ReadError::Corrupt(e.to_string()))?;
        serde_json::from_slice(&plain)
            .map(Some)
            .map_err(|e| ReadError::Corrupt(e.to_string()))
    }

    /// Apply `f` to the stored settings (defaults when there is no file) and
    /// write the result. Fails without writing when the file can't be read.
    pub fn update<R>(&self, f: impl FnOnce(&mut Settings) -> R) -> Result<R, SoneError> {
        let _g = self.guard();
        let mut settings = self.read_locked()?.unwrap_or_default();
        let out = f(&mut settings);
        self.write_locked(&settings)?;
        Ok(out)
    }

    /// `update` for signing in and out: a corrupt file must not lock the user
    /// out forever, so it is set aside and replaced. An I/O error still fails.
    pub fn update_or_reset<R>(&self, f: impl FnOnce(&mut Settings) -> R) -> Result<R, SoneError> {
        let _g = self.guard();
        let mut settings = match self.read_locked() {
            Ok(s) => s.unwrap_or_default(),
            Err(ReadError::Corrupt(e)) => {
                log::error!("Settings file is unreadable ({e}); starting from defaults");
                // Never replace a file we couldn't keep a copy of.
                self.set_aside_locked()?;
                Settings::default()
            }
            Err(e) => return Err(e.into()),
        };
        let out = f(&mut settings);
        self.write_locked(&settings)?;
        Ok(out)
    }

    /// Replace the stored settings outright. Only for startup migrations,
    /// which run on settings they have just read.
    pub fn write(&self, settings: &Settings) -> Result<(), SoneError> {
        let _g = self.guard();
        self.write_locked(settings)
    }

    /// Move the file out of the way, keeping it for recovery.
    pub fn set_aside(&self) -> Result<PathBuf, SoneError> {
        let _g = self.guard();
        self.set_aside_locked()
    }

    fn set_aside_locked(&self) -> Result<PathBuf, SoneError> {
        let backup = set_aside(&self.path)?;
        log::warn!("Kept the unreadable settings file as {backup:?}");
        Ok(backup)
    }

    fn write_locked(&self, settings: &Settings) -> Result<(), SoneError> {
        let json = serde_json::to_string_pretty(settings)?;
        let encrypted = self.crypto.encrypt(json.as_bytes())?;
        write_atomic(&self.path, &encrypted).map(drop)
    }
}

/// Rename the file to `<name>.broken-<seconds>` and return the new path. A
/// second one in the same second gets a number.
pub(crate) fn set_aside(path: &Path) -> Result<PathBuf, SoneError> {
    let name = path
        .file_name()
        .ok_or_else(|| SoneError::Io(format!("bad settings path {path:?}")))?
        .to_string_lossy()
        .into_owned();
    let name = format!("{name}.broken-{}", crate::now_secs());
    let mut backup = path.with_file_name(&name);
    let mut number = 2;
    while backup.exists() {
        backup = path.with_file_name(format!("{name}-{number}"));
        number += 1;
    }
    fs::rename(path, &backup)
        .map_err(|e| SoneError::Io(format!("cannot set aside the settings file: {e}")))?;
    Ok(backup)
}

/// Write to a temp file and rename it over `path`, so a reader sees the old
/// file or the new one, never a half-written one. Returns what the new file's
/// metadata is.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<fs::Metadata, SoneError> {
    let name = path
        .file_name()
        .ok_or_else(|| SoneError::Io(format!("bad settings path {path:?}")))?
        .to_string_lossy()
        .into_owned();
    let tmp = path.with_file_name(format!("{name}.tmp-{}", std::process::id()));

    let mut opts = fs::OpenOptions::new();
    opts.create(true).truncate(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let result = (|| {
        let mut f = opts.open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        let metadata = f.metadata()?;
        drop(f);
        fs::rename(&tmp, path)?;
        Ok(metadata)
    })();
    result.map_err(|e: std::io::Error| {
        let _ = fs::remove_file(&tmp);
        e.into()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(dir: &Path) -> SettingsStore {
        SettingsStore::new(dir.join("settings.json"), Arc::new(Crypto::for_tests()))
    }

    fn signed_in(store: &SettingsStore) {
        store
            .update(|s| {
                s.auth_tokens = Some(crate::tidal_api::AuthTokens {
                    access_token: "a".into(),
                    refresh_token: "r".into(),
                    expires_in: 1,
                    token_type: "Bearer".into(),
                    user_id: Some(7),
                });
                s.minimize_to_tray = true;
            })
            .unwrap();
    }

    #[test]
    fn missing_file_reads_as_none_and_update_creates_it() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(dir.path());
        assert!(store.read().unwrap().is_none());
        store.update(|s| s.gapless = false).unwrap();
        let s = store.read().unwrap().unwrap();
        assert!(!s.gapless);
        assert!(s.auth_tokens.is_none());
    }

    #[test]
    fn update_keeps_every_other_field() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(dir.path());
        signed_in(&store);
        store.update(|s| s.volume = 0.25).unwrap();
        let s = store.read().unwrap().unwrap();
        assert!(s.auth_tokens.is_some());
        assert!(s.minimize_to_tray);
        assert_eq!(s.volume, 0.25);
    }

    #[test]
    fn corrupt_file_is_never_overwritten_by_update() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(dir.path());
        signed_in(&store);
        // A truncated encrypted file: header present, ciphertext cut short.
        let full = fs::read(&store.path).unwrap();
        fs::write(&store.path, &full[..full.len() / 2]).unwrap();
        let before = fs::read(&store.path).unwrap();

        assert!(matches!(store.read(), Err(ReadError::Corrupt(_))));
        assert!(store.update(|s| s.minimize_to_tray = false).is_err());
        assert_eq!(fs::read(&store.path).unwrap(), before);
    }

    #[test]
    fn a_wrong_key_leaves_the_file_for_the_right_one() {
        let dir = tempfile::tempdir().unwrap();
        let right = store(dir.path());
        signed_in(&right);
        let wrong = store(dir.path());

        assert!(wrong.read().is_err());
        assert!(wrong.update(|s| s.volume = 0.5).is_err());
        let s = right.read().unwrap().unwrap();
        assert!(s.auth_tokens.is_some());
        assert!(s.minimize_to_tray);
    }

    #[test]
    fn empty_file_is_corrupt_not_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(dir.path());
        fs::write(&store.path, b"").unwrap();
        assert!(matches!(store.read(), Err(ReadError::Corrupt(_))));
        assert!(store.update(|s| s.volume = 0.5).is_err());
        assert_eq!(fs::read(&store.path).unwrap(), b"");
    }

    #[test]
    fn update_or_reset_sets_the_corrupt_file_aside() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(dir.path());
        fs::write(&store.path, b"SONE\x01garbage").unwrap();

        store.update_or_reset(|s| s.volume = 0.5).unwrap();
        assert_eq!(store.read().unwrap().unwrap().volume, 0.5);
        let kept: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("settings.json.broken-"))
            .collect();
        assert_eq!(kept.len(), 1);
        assert_eq!(
            fs::read(dir.path().join(&kept[0])).unwrap(),
            b"SONE\x01garbage"
        );
    }

    #[test]
    fn no_temp_file_is_left_behind() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(dir.path());
        signed_in(&store);
        let names: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["settings.json".to_string()]);
    }

    #[test]
    fn concurrent_updates_lose_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(store(dir.path()));
        signed_in(&store);
        let handles: Vec<_> = (0..8)
            .map(|i| {
                let store = Arc::clone(&store);
                std::thread::spawn(move || {
                    for _ in 0..20 {
                        if i % 2 == 0 {
                            store.update(|s| s.legacy_auth_notice_count += 1).unwrap();
                        } else {
                            store.read().unwrap().unwrap();
                        }
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        let s = store.read().unwrap().unwrap();
        assert_eq!(s.legacy_auth_notice_count, 80);
        assert!(s.auth_tokens.is_some());
    }
}
