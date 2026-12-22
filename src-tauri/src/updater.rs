use std::collections::HashMap;
use std::ffi::OsStr;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use futures_util::{Stream, StreamExt};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

use minisign_verify::{PublicKey, Signature};

pub const RELEASE_PUBKEY: &str = "RWSLsz9kmCo0xyDNMxWoB1xZxAfC2MecS9IgnkI3ZC1XTR7Pev1ZPUKg";

// option_env! is Some("") for a variable that is set but empty.
fn build_override(value: Option<&'static str>) -> Option<&'static str> {
    value.filter(|v| !v.is_empty())
}

pub fn release_pubkey() -> &'static str {
    build_override(option_env!("SONE_TEST_RELEASE_PUBKEY")).unwrap_or(RELEASE_PUBKEY)
}

fn key_configured(key: &str) -> bool {
    PublicKey::from_base64(key.trim()).is_ok()
}

pub fn release_key_configured() -> bool {
    key_configured(release_pubkey())
}

const GITHUB_LATEST_RELEASE_URL: &str =
    "https://api.github.com/repos/lullabyX/sone/releases/latest";

pub(crate) fn latest_release_url() -> &'static str {
    build_override(option_env!("SONE_TEST_RELEASE_URL")).unwrap_or(GITHUB_LATEST_RELEASE_URL)
}

pub fn is_rehearsal_build() -> bool {
    build_override(option_env!("SONE_TEST_RELEASE_URL")).is_some()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseAssets {
    pub version: String,
    pub appimage_name: String,
    pub appimage_url: String,
    pub size: u64,
    pub sums_url: String,
    pub sig_url: String,
}

pub fn pick_assets(release: &serde_json::Value) -> Option<ReleaseAssets> {
    let version = release
        .get("tag_name")?
        .as_str()?
        .trim()
        .trim_start_matches('v');
    if version.is_empty() {
        return None;
    }
    let appimage_name = format!("SONE_{version}_x86_64.AppImage");
    let assets = release.get("assets")?.as_array()?;
    let find = |name: &str| {
        assets
            .iter()
            .find(|a| a.get("name").and_then(|n| n.as_str()) == Some(name))
    };
    let url = |asset: &serde_json::Value| {
        asset
            .get("browser_download_url")
            .and_then(|u| u.as_str())
            .map(str::to_string)
    };
    let find = |name: &str| {
        find(name).filter(|a| a.get("state").and_then(|s| s.as_str()) == Some("uploaded"))
    };
    let appimage = find(&appimage_name)?;
    Some(ReleaseAssets {
        version: version.to_string(),
        appimage_url: url(appimage)?,
        size: appimage.get("size")?.as_u64()?,
        sums_url: url(find("SHA256SUMS")?)?,
        sig_url: url(find("SHA256SUMS.minisig")?)?,
        appimage_name,
    })
}

#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error("the release signature did not verify")]
    BadSignature,
    #[error("the release is not newer than this version")]
    StaleVersion,
    #[error("{} is not writable", .0.display())]
    NotWritable(PathBuf),
    #[error("the downloaded update failed verification: {0}")]
    Mismatch(&'static str),
    #[error("network error: {0}")]
    Network(String),
    #[error("{0}")]
    Io(String),
}

static ACTIVE_APPIMAGE: OnceLock<Option<PathBuf>> = OnceLock::new();

pub fn appimage_from(
    appimage: Option<&OsStr>,
    appdir: Option<&OsStr>,
    current_exe: &Path,
    runtime_exe: Option<&Path>,
) -> Option<PathBuf> {
    let appimage = Path::new(appimage.filter(|s| !s.is_empty())?);
    let appdir = Path::new(appdir.filter(|s| !s.is_empty())?);
    if !appimage.is_absolute() || !current_exe.starts_with(appdir) {
        return None;
    }
    // Children of any AppImage inherit APPIMAGE; only our launching runtime proves it is ours.
    let image = std::fs::canonicalize(appimage).ok()?;
    if runtime_exe? != image || !std::fs::metadata(&image).ok()?.is_file() {
        return None;
    }
    Some(image)
}

fn detect_launch_appimage() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let appdir = std::env::var_os("APPDIR")
        .map(|d| std::fs::canonicalize(&d).map_or(d, PathBuf::into_os_string));
    let runtime =
        std::fs::read_link(format!("/proc/{}/exe", std::os::unix::process::parent_id())).ok();
    appimage_from(
        std::env::var_os("APPIMAGE").as_deref(),
        appdir.as_deref(),
        &exe,
        runtime.as_deref(),
    )
}

pub fn remember_launch_appimage() {
    ACTIVE_APPIMAGE.get_or_init(detect_launch_appimage);
}

pub fn active_appimage() -> Option<PathBuf> {
    ACTIVE_APPIMAGE.get_or_init(detect_launch_appimage).clone()
}

pub fn verify_sums(
    sums: &[u8],
    minisig: &str,
    pubkey: &str,
    current: &semver::Version,
) -> Result<semver::Version, UpdateError> {
    let key = PublicKey::from_base64(pubkey.trim()).map_err(|_| UpdateError::BadSignature)?;
    let sig = Signature::decode(minisig).map_err(|_| UpdateError::BadSignature)?;
    key.verify(sums, &sig, false)
        .map_err(|_| UpdateError::BadSignature)?;
    let version = sig
        .trusted_comment()
        .strip_prefix("sone ")
        .and_then(|v| semver::Version::parse(v).ok())
        .filter(|v| v.pre.is_empty() && v.build.is_empty())
        .ok_or(UpdateError::BadSignature)?;
    if version > *current {
        Ok(version)
    } else {
        Err(UpdateError::StaleVersion)
    }
}

pub fn parse_sums(body: &str) -> HashMap<String, [u8; 32]> {
    body.lines()
        .filter_map(|line| {
            let (hex, name) = line.split_once("  ")?;
            if name.is_empty() || name.contains('/') {
                return None;
            }
            Some((name.to_string(), decode_sha256(hex)?))
        })
        .collect()
}

fn decode_sha256(hex: &str) -> Option<[u8; 32]> {
    let hex = hex.as_bytes();
    if hex.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (byte, pair) in out.iter_mut().zip(hex.chunks_exact(2)) {
        let hi = (pair[0] as char).to_digit(16)?;
        let lo = (pair[1] as char).to_digit(16)?;
        *byte = (hi * 16 + lo) as u8;
    }
    Some(out)
}

pub fn looks_like_appimage(head: &[u8]) -> bool {
    head.len() >= 11 && head[..4] == *b"\x7fELF" && head[8..11] == *b"AI\x02"
}

const BUSY: &str = "An update is already in progress";

impl From<std::io::Error> for UpdateError {
    fn from(e: std::io::Error) -> Self {
        UpdateError::Io(e.to_string())
    }
}

impl UpdateError {
    pub fn user_message(&self) -> String {
        match self {
            UpdateError::NotWritable(dir) => format!(
                "Can't update here: {} isn't writable. Download the new version from the release page.",
                dir.display()
            ),
            other => {
                let msg = other.to_string();
                let mut chars = msg.chars();
                chars
                    .next()
                    .map(|c| c.to_uppercase().chain(chars).collect())
                    .unwrap_or(msg)
            }
        }
    }
}

fn folder_of(appimage: &Path) -> &Path {
    appimage
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("/"))
}

fn sibling(appimage: &Path, name: impl AsRef<OsStr>) -> PathBuf {
    folder_of(appimage).join(name.as_ref())
}

fn open_private(path: &Path) -> std::io::Result<std::fs::File> {
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
}

pub fn ensure_writable(appimage: &Path) -> Result<(), UpdateError> {
    let dir = folder_of(appimage);
    let probe = sibling(appimage, format!(".SONE.write-test-{}", std::process::id()));
    open_private(&probe)
        .and_then(|_| std::fs::remove_file(&probe))
        .map_err(|_| UpdateError::NotWritable(dir.to_path_buf()))
}

pub fn staged_path(appimage: &Path) -> PathBuf {
    sibling(appimage, format!(".SONE.update-{}", std::process::id()))
}

fn is_staged_name(name: &OsStr) -> bool {
    name.to_str()
        .and_then(|n| n.strip_prefix(".SONE.update-"))
        .is_some_and(|pid| !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit()))
}

fn stale_staged(appimage: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(folder_of(appimage)) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|e| is_staged_name(&e.file_name()) && e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| e.path())
        .collect()
}

pub fn remove_stale_staged(appimage: &Path) {
    for path in stale_staged(appimage) {
        let _ = std::fs::remove_file(path);
    }
}

pub fn clear_interrupted_downloads(appimage: &Path) {
    if stale_staged(appimage).is_empty() {
        return;
    }
    let Ok(_lock) = lock_file(appimage) else {
        return;
    };
    for path in stale_staged(appimage) {
        match std::fs::remove_file(&path) {
            Ok(()) => log::info!("[updater] removed interrupted download {}", path.display()),
            Err(e) => log::warn!("[updater] could not remove {}: {e}", path.display()),
        }
    }
}

pub fn previous_path(appimage: &Path) -> PathBuf {
    let mut name = appimage.file_name().unwrap_or_default().to_os_string();
    name.push(".previous");
    sibling(appimage, name)
}

const LAST_VERSION_FILE: &str = "appimage-last-version";

pub fn cleanup_previous(config_dir: &Path, appimage: &Path, current: &str) -> bool {
    let record = config_dir.join(LAST_VERSION_FILE);
    let last = std::fs::read_to_string(&record).unwrap_or_default();
    if last.trim() == current {
        return false;
    }
    let previous = previous_path(appimage);
    match std::fs::remove_file(&previous) {
        Ok(()) => log::info!("[updater] removed {} after updating", previous.display()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            log::warn!("[updater] could not remove {}: {e}", previous.display());
            return false;
        }
    }
    if let Err(e) = std::fs::write(&record, current) {
        log::warn!("[updater] could not record the running version: {e}");
    }
    true
}

pub fn expected_hash(
    assets: &ReleaseAssets,
    verified: &semver::Version,
    sums: &str,
) -> Result<[u8; 32], UpdateError> {
    let name = format!("SONE_{verified}_x86_64.AppImage");
    if semver::Version::parse(&assets.version).ok().as_ref() != Some(verified)
        || assets.appimage_name != name
    {
        return Err(UpdateError::Mismatch("version"));
    }
    parse_sums(sums)
        .remove(&name)
        .ok_or(UpdateError::Mismatch("SHA256SUMS entry"))
}

pub async fn stage<S, B>(
    dest: &Path,
    chunks: S,
    expected: &[u8; 32],
    size: u64,
    progress: impl FnMut(u64),
) -> Result<(), UpdateError>
where
    S: Stream<Item = Result<B, UpdateError>>,
    B: AsRef<[u8]>,
{
    let result = write_staged(dest, chunks, expected, size, progress).await;
    if result.is_err() {
        let _ = tokio::fs::remove_file(dest).await;
    }
    result
}

async fn write_staged<S, B>(
    dest: &Path,
    chunks: S,
    expected: &[u8; 32],
    size: u64,
    mut progress: impl FnMut(u64),
) -> Result<(), UpdateError>
where
    S: Stream<Item = Result<B, UpdateError>>,
    B: AsRef<[u8]>,
{
    match tokio::fs::remove_file(dest).await {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(dest)
        .await?;
    let mut hasher = Sha256::new();
    let mut head = Vec::with_capacity(16);
    let mut done = 0u64;
    futures_util::pin_mut!(chunks);
    while let Some(chunk) = chunks.next().await {
        let chunk = chunk?;
        let bytes = chunk.as_ref();
        done += bytes.len() as u64;
        if done > size {
            return Err(UpdateError::Mismatch("size"));
        }
        let want = 16usize.saturating_sub(head.len()).min(bytes.len());
        head.extend_from_slice(&bytes[..want]);
        hasher.update(bytes);
        file.write_all(bytes).await?;
        progress(done);
    }
    file.flush().await?;
    drop(file);
    if done != size {
        return Err(UpdateError::Mismatch("size"));
    }
    if hasher.finalize().as_slice() != expected {
        return Err(UpdateError::Mismatch("SHA-256"));
    }
    if !looks_like_appimage(&head) {
        return Err(UpdateError::Mismatch("not an AppImage"));
    }
    Ok(())
}

pub fn swap_in(appimage: &Path, staged: &Path) -> Result<(), UpdateError> {
    swap_in_with(appimage, staged, |from, to| std::fs::hard_link(from, to))
}

fn swap_in_with(
    appimage: &Path,
    staged: &Path,
    link: impl FnOnce(&Path, &Path) -> std::io::Result<()>,
) -> Result<(), UpdateError> {
    let result = try_swap_in(appimage, staged, link);
    if result.is_err() {
        let _ = std::fs::remove_file(staged);
    }
    result
}

fn try_swap_in(
    appimage: &Path,
    staged: &Path,
    link: impl FnOnce(&Path, &Path) -> std::io::Result<()>,
) -> Result<(), UpdateError> {
    let old_mode = std::fs::metadata(appimage)?.permissions().mode();
    std::fs::set_permissions(
        staged,
        std::fs::Permissions::from_mode((old_mode & 0o777) | 0o111),
    )?;
    std::fs::File::open(staged)?.sync_all()?;

    let previous = previous_path(appimage);
    match std::fs::remove_file(&previous) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    let linked = match link(appimage, &previous) {
        Ok(()) => true,
        Err(e) => {
            log::info!("[updater] hard link to .previous failed ({e}), replacing without a backup");
            false
        }
    };

    if let Err(e) = std::fs::rename(staged, appimage) {
        if linked {
            let _ = std::fs::remove_file(&previous);
        }
        return Err(e.into());
    }

    if let Err(e) = std::fs::File::open(folder_of(appimage)).and_then(|d| d.sync_all()) {
        log::warn!("[updater] could not sync the AppImage folder: {e}");
    }
    Ok(())
}

static INSTALLING: AtomicBool = AtomicBool::new(false);

pub struct InstallLock {
    file: Option<std::fs::File>,
}

fn lock_file(appimage: &Path) -> Result<std::fs::File, UpdateError> {
    let file = open_private(&sibling(appimage, ".SONE.update.lock"))?;
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let err = std::io::Error::last_os_error();
        return Err(if err.kind() == std::io::ErrorKind::WouldBlock {
            UpdateError::Io(BUSY.into())
        } else {
            err.into()
        });
    }
    Ok(file)
}

impl InstallLock {
    pub fn acquire(appimage: &Path) -> Result<Self, UpdateError> {
        if INSTALLING.swap(true, Ordering::SeqCst) {
            return Err(UpdateError::Io(BUSY.into()));
        }
        match lock_file(appimage) {
            Ok(file) => Ok(Self { file: Some(file) }),
            Err(e) => {
                INSTALLING.store(false, Ordering::SeqCst);
                Err(e)
            }
        }
    }
}

impl Drop for InstallLock {
    fn drop(&mut self) {
        drop(self.file.take());
        INSTALLING.store(false, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fx(name: &str) -> &'static [u8] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/updater")
            .join(name);
        Box::leak(std::fs::read(path).unwrap().into_boxed_slice())
    }

    fn fxs(name: &str) -> String {
        String::from_utf8(fx(name).to_vec()).unwrap()
    }

    fn v(s: &str) -> semver::Version {
        semver::Version::parse(s).unwrap()
    }

    fn image(dir: &tempfile::TempDir, name: &str) -> PathBuf {
        let img = dir.path().join(name);
        std::fs::write(&img, b"x").unwrap();
        std::fs::canonicalize(img).unwrap()
    }

    #[test]
    fn active_only_when_running_inside_the_mount() {
        let dir = tempfile::tempdir().unwrap();
        let img = image(&dir, "SONE.AppImage");
        let mount = OsStr::new("/tmp/.mount_SONEab");
        let exe = Path::new("/tmp/.mount_SONEab/usr/bin/sone");
        let runtime = Some(img.as_path());
        assert_eq!(
            appimage_from(Some(img.as_os_str()), Some(mount), exe, runtime),
            Some(img.clone())
        );
        assert_eq!(
            appimage_from(
                Some(img.as_os_str()),
                Some(mount),
                Path::new("/usr/bin/sone"),
                runtime
            ),
            None
        );
        assert_eq!(
            appimage_from(Some(img.as_os_str()), None, exe, runtime),
            None
        );
        assert_eq!(
            appimage_from(
                Some(OsStr::new("/nope/SONE.AppImage")),
                Some(mount),
                exe,
                runtime
            ),
            None
        );
        assert_eq!(
            appimage_from(Some(OsStr::new("")), Some(mount), exe, runtime),
            None
        );
    }

    #[test]
    fn extract_and_run_without_fuse_is_active() {
        let dir = tempfile::tempdir().unwrap();
        let img = image(&dir, "SONE.AppImage");
        let appdir = OsStr::new("/tmp/appimage_extracted_SONE0174");
        let exe = Path::new("/tmp/appimage_extracted_SONE0174/bin/sone");
        assert_eq!(
            appimage_from(Some(img.as_os_str()), Some(appdir), exe, Some(&img)),
            Some(img.clone())
        );
    }

    #[test]
    fn extracted_apprun_with_an_inherited_appimage_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let other = image(&dir, "Other.AppImage");
        assert_eq!(
            appimage_from(
                Some(other.as_os_str()),
                Some(OsStr::new("/work/AppDir")),
                Path::new("/work/AppDir/bin/sone"),
                Some(Path::new("/usr/bin/bash"))
            ),
            None
        );
    }

    #[test]
    fn native_binary_with_inherited_appimage_vars_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let other = image(&dir, "Other.AppImage");
        for appdir in ["/", "/usr"] {
            assert_eq!(
                appimage_from(
                    Some(other.as_os_str()),
                    Some(OsStr::new(appdir)),
                    Path::new("/usr/bin/sone"),
                    Some(Path::new("/usr/bin/zsh"))
                ),
                None,
                "APPDIR={appdir}"
            );
        }
    }

    #[test]
    fn an_unreadable_runtime_fails_closed() {
        let dir = tempfile::tempdir().unwrap();
        let img = image(&dir, "SONE.AppImage");
        assert_eq!(
            appimage_from(
                Some(img.as_os_str()),
                Some(OsStr::new("/tmp/.mount_SONEab")),
                Path::new("/tmp/.mount_SONEab/bin/sone"),
                None
            ),
            None
        );
    }

    #[test]
    fn a_symlinked_appimage_resolves_to_the_running_image() {
        let dir = tempfile::tempdir().unwrap();
        let img = image(&dir, "SONE.AppImage");
        let link = dir.path().join("sone");
        std::os::unix::fs::symlink(&img, &link).unwrap();
        assert_eq!(
            appimage_from(
                Some(link.as_os_str()),
                Some(OsStr::new("/tmp/.mount_SONEab")),
                Path::new("/tmp/.mount_SONEab/bin/sone"),
                Some(&img)
            ),
            Some(img.clone())
        );
    }

    #[test]
    fn appdir_must_be_a_whole_path_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let img = image(&dir, "SONE.AppImage");
        let exe = Path::new("/tmp/.mount_SONEabc/bin/sone");
        let runtime = Some(img.as_path());
        assert_eq!(
            appimage_from(
                Some(img.as_os_str()),
                Some(OsStr::new("/tmp/.mount_SONEab")),
                exe,
                runtime
            ),
            None
        );
        assert_eq!(
            appimage_from(Some(img.as_os_str()), Some(OsStr::new("")), exe, runtime),
            None
        );
        let canonical_dir = std::fs::canonicalize(dir.path()).unwrap();
        assert_eq!(
            appimage_from(
                Some(canonical_dir.as_os_str()),
                Some(OsStr::new("/tmp/.mount_SONEabc")),
                exe,
                Some(&canonical_dir)
            ),
            None
        );
    }

    #[test]
    fn good_signature_newer_version_passes() {
        assert_eq!(
            verify_sums(
                fx("SHA256SUMS"),
                &fxs("SHA256SUMS.minisig"),
                &fxs("test.pub"),
                &v("0.23.0")
            )
            .unwrap(),
            v("0.99.0")
        );
    }

    #[test]
    fn replayed_old_release_is_rejected() {
        assert!(matches!(
            verify_sums(
                fx("SHA256SUMS"),
                &fxs("SHA256SUMS.old.minisig"),
                &fxs("test.pub"),
                &v("0.23.0")
            ),
            Err(UpdateError::StaleVersion)
        ));
    }

    #[test]
    fn same_version_is_stale() {
        assert!(matches!(
            verify_sums(
                fx("SHA256SUMS"),
                &fxs("SHA256SUMS.minisig"),
                &fxs("test.pub"),
                &v("0.99.0")
            ),
            Err(UpdateError::StaleVersion)
        ));
    }

    #[test]
    fn pre_release_and_build_metadata_versions_are_rejected() {
        let key = PublicKey::from_base64(fxs("test.pub").trim()).unwrap();
        for (sig, current) in [
            ("SHA256SUMS.build.minisig", "0.23.0"),
            ("SHA256SUMS.build.minisig", "0.99.0"),
            ("SHA256SUMS.rc.minisig", "0.23.0"),
        ] {
            let minisig = fxs(sig);
            key.verify(
                fx("SHA256SUMS"),
                &Signature::decode(&minisig).unwrap(),
                false,
            )
            .unwrap();
            assert!(
                matches!(
                    verify_sums(fx("SHA256SUMS"), &minisig, &fxs("test.pub"), &v(current)),
                    Err(UpdateError::BadSignature)
                ),
                "{sig} against {current}"
            );
        }
    }

    #[test]
    fn tampered_sums_fail() {
        assert!(matches!(
            verify_sums(
                fx("SHA256SUMS.tampered"),
                &fxs("SHA256SUMS.minisig"),
                &fxs("test.pub"),
                &v("0.23.0")
            ),
            Err(UpdateError::BadSignature)
        ));
    }

    #[test]
    fn the_release_key_rejects_test_signatures() {
        assert!(matches!(
            verify_sums(
                fx("SHA256SUMS"),
                &fxs("SHA256SUMS.minisig"),
                RELEASE_PUBKEY,
                &v("0.23.0")
            ),
            Err(UpdateError::BadSignature)
        ));
    }

    #[test]
    fn only_a_real_key_counts_as_configured() {
        assert!(key_configured(RELEASE_PUBKEY));
        assert!(!key_configured("RELEASE_PUBKEY_NOT_CONFIGURED"));
        assert!(!key_configured(""));
        assert!(key_configured(&fxs("test.pub")));
    }

    #[test]
    fn sums_parse_by_basename() {
        let m = parse_sums(&format!(
            "{}  SONE_0.99.0_x86_64.AppImage\n{}  SHA256SUMS.minisig\n",
            "aa".repeat(32),
            "bb".repeat(32)
        ));
        assert_eq!(m["SONE_0.99.0_x86_64.AppImage"], [0xaa; 32]);
        assert_eq!(m.len(), 2);
    }

    #[test]
    fn malformed_sums_lines_are_ignored() {
        let m = parse_sums(&format!(
            "garbage\n{}  short\n{}  dir/SONE.AppImage\n{}  \n{} SONE.AppImage\nzz{}  bad-hex\n{}  ok\n",
            "aa".repeat(31),
            "aa".repeat(32),
            "aa".repeat(32),
            "aa".repeat(32),
            "a".repeat(62),
            "cc".repeat(32)
        ));
        assert_eq!(m.len(), 1);
        assert_eq!(m["ok"], [0xcc; 32]);
    }

    fn release(tag: &str, names: &[&str]) -> serde_json::Value {
        let assets: Vec<_> = names
            .iter()
            .enumerate()
            .map(|(i, n)| {
                serde_json::json!({
                    "name": n,
                    "state": "uploaded",
                    "size": 1000 + i as u64,
                    "browser_download_url": format!("https://dl.example/{tag}/{n}"),
                })
            })
            .collect();
        serde_json::json!({ "tag_name": tag, "assets": assets })
    }

    const ALL: [&str; 4] = [
        "sone_0.24.0_amd64.deb",
        "SONE_0.24.0_x86_64.AppImage",
        "SHA256SUMS",
        "SHA256SUMS.minisig",
    ];

    #[test]
    fn pick_assets_requires_all_three() {
        let a = pick_assets(&release("v0.24.0", &ALL)).unwrap();
        assert_eq!(a.version, "0.24.0");
        assert_eq!(a.appimage_name, "SONE_0.24.0_x86_64.AppImage");
        assert_eq!(
            a.appimage_url,
            "https://dl.example/v0.24.0/SONE_0.24.0_x86_64.AppImage"
        );
        assert_eq!(a.size, 1001);
        assert_eq!(a.sums_url, "https://dl.example/v0.24.0/SHA256SUMS");
        assert_eq!(a.sig_url, "https://dl.example/v0.24.0/SHA256SUMS.minisig");
        for missing in &ALL[1..] {
            let names: Vec<_> = ALL.iter().copied().filter(|n| n != missing).collect();
            assert!(
                pick_assets(&release("v0.24.0", &names)).is_none(),
                "{missing}"
            );
        }
        assert!(pick_assets(&serde_json::json!({ "tag_name": "v0.24.0" })).is_none());
    }

    #[test]
    fn pick_assets_ignores_other_versions_appimage() {
        let names = [
            "SONE_0.23.0_x86_64.AppImage",
            "SHA256SUMS",
            "SHA256SUMS.minisig",
        ];
        assert!(pick_assets(&release("v0.24.0", &names)).is_none());
        assert!(pick_assets(&release("0.23.0", &names)).is_some());
    }

    #[test]
    fn empty_build_overrides_count_as_unset() {
        assert_eq!(build_override(None), None);
        assert_eq!(build_override(Some("")), None);
        assert_eq!(build_override(Some("x")), Some("x"));
    }

    #[test]
    fn latest_release_url_defaults_to_github() {
        if !is_rehearsal_build() {
            assert_eq!(
                latest_release_url(),
                "https://api.github.com/repos/lullabyX/sone/releases/latest"
            );
        }
    }

    #[test]
    fn pick_assets_requires_every_asset_fully_uploaded() {
        assert!(pick_assets(&release("v0.24.0", &ALL)).is_some());
        for i in 1..ALL.len() {
            for state in [serde_json::json!("open"), serde_json::Value::Null] {
                let mut r = release("v0.24.0", &ALL);
                r["assets"][i]["state"] = state.clone();
                assert!(pick_assets(&r).is_none(), "{} {state}", ALL[i]);
            }
        }
    }

    fn assets(version: &str) -> ReleaseAssets {
        ReleaseAssets {
            version: version.to_string(),
            appimage_name: format!("SONE_{version}_x86_64.AppImage"),
            appimage_url: String::new(),
            size: 1,
            sums_url: String::new(),
            sig_url: String::new(),
        }
    }

    #[test]
    fn expected_hash_comes_from_the_signed_version() {
        let sums = format!(
            "{}  SONE_0.24.0_x86_64.AppImage\n{}  SONE_0.25.0_x86_64.AppImage\n",
            "aa".repeat(32),
            "bb".repeat(32)
        );
        assert_eq!(
            expected_hash(&assets("0.24.0"), &v("0.24.0"), &sums).unwrap(),
            [0xaa; 32]
        );
        assert!(matches!(
            expected_hash(&assets("0.24.0"), &v("0.25.0"), &sums),
            Err(UpdateError::Mismatch(_))
        ));
        assert!(matches!(
            expected_hash(&assets("0.26.0"), &v("0.26.0"), &sums),
            Err(UpdateError::Mismatch(_))
        ));
        let mut odd = assets("0.24.0");
        odd.appimage_name = "SONE_0.25.0_x86_64.AppImage".into();
        assert!(matches!(
            expected_hash(&odd, &v("0.24.0"), &sums),
            Err(UpdateError::Mismatch(_))
        ));
    }

    fn is_root() -> bool {
        unsafe { libc::geteuid() == 0 }
    }

    fn mode(p: &Path) -> u32 {
        std::fs::metadata(p).unwrap().permissions().mode() & 0o7777
    }

    fn chmod(p: &Path, m: u32) {
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
    }

    #[test]
    fn read_only_dir_is_refused_before_download() {
        if is_root() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let img = image(&dir, "SONE.AppImage");
        ensure_writable(&img).unwrap();
        let canonical_dir = img.parent().unwrap().to_path_buf();
        chmod(&canonical_dir, 0o555);
        let result = ensure_writable(&img);
        chmod(&canonical_dir, 0o755);
        assert!(
            matches!(&result, Err(UpdateError::NotWritable(d)) if *d == canonical_dir),
            "{result:?}"
        );
        assert_eq!(std::fs::read(&img).unwrap(), b"x");
        assert_eq!(std::fs::read_dir(&canonical_dir).unwrap().count(), 1);
    }

    #[test]
    fn not_writable_reads_as_the_user_message() {
        assert_eq!(
            UpdateError::NotWritable("/opt/sone".into()).user_message(),
            "Can't update here: /opt/sone isn't writable. Download the new version from the release page."
        );
        assert_eq!(
            UpdateError::BadSignature.user_message(),
            "The release signature did not verify"
        );
    }

    #[test]
    fn update_paths_sit_next_to_the_appimage() {
        let img = Path::new("/home/u/Apps/SONE.AppImage");
        assert_eq!(
            staged_path(img),
            PathBuf::from(format!("/home/u/Apps/.SONE.update-{}", std::process::id()))
        );
        assert_eq!(
            previous_path(img),
            PathBuf::from("/home/u/Apps/SONE.AppImage.previous")
        );
    }

    fn names_in(folder: &Path) -> Vec<String> {
        let mut left: Vec<_> = std::fs::read_dir(folder)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        left
    }

    fn leftovers(dir: &tempfile::TempDir) -> PathBuf {
        let img = image(dir, "SONE.AppImage");
        let folder = img.parent().unwrap();
        for name in [
            ".SONE.update-4242",
            ".SONE.update-12x",
            ".SONE.update-",
            ".SONE.update.lock",
            "SONE.AppImage.previous",
        ] {
            std::fs::write(folder.join(name), b"x").unwrap();
        }
        std::fs::create_dir(folder.join(".SONE.update-77")).unwrap();
        std::os::unix::fs::symlink(folder.join("SONE.AppImage"), folder.join(".SONE.update-99"))
            .unwrap();
        img
    }

    const KEPT: [&str; 7] = [
        ".SONE.update-",
        ".SONE.update-12x",
        ".SONE.update-77",
        ".SONE.update-99",
        ".SONE.update.lock",
        "SONE.AppImage",
        "SONE.AppImage.previous",
    ];

    #[test]
    fn stale_staged_downloads_are_removed() {
        let dir = tempfile::tempdir().unwrap();
        let img = leftovers(&dir);
        remove_stale_staged(&img);
        assert_eq!(names_in(img.parent().unwrap()), KEPT);
    }

    #[test]
    fn interrupted_downloads_are_cleared_at_startup() {
        let dir = tempfile::tempdir().unwrap();
        let img = leftovers(&dir);
        clear_interrupted_downloads(&img);
        assert_eq!(names_in(img.parent().unwrap()), KEPT);
    }

    #[test]
    fn startup_cleanup_leaves_a_running_install_alone() {
        let dir = tempfile::tempdir().unwrap();
        let img = image(&dir, "SONE.AppImage");
        let staged = img.parent().unwrap().join(".SONE.update-4242");
        std::fs::write(&staged, b"x").unwrap();
        let held = lock_file(&img).unwrap();
        clear_interrupted_downloads(&img);
        assert!(staged.exists());
        drop(held);
        clear_interrupted_downloads(&img);
        assert!(!staged.exists());
    }

    #[test]
    fn startup_cleanup_with_nothing_to_clear_creates_no_lock() {
        let dir = tempfile::tempdir().unwrap();
        let img = image(&dir, "SONE.AppImage");
        clear_interrupted_downloads(&img);
        assert_eq!(names_in(img.parent().unwrap()), ["SONE.AppImage"]);
    }

    fn fake_appimage(len: usize) -> Vec<u8> {
        let mut b = vec![0x7f, b'E', b'L', b'F', 2, 1, 1, 0, b'A', b'I', 2];
        b.extend((b.len()..len).map(|i| (i * 7) as u8));
        b
    }

    fn sha(bytes: &[u8]) -> [u8; 32] {
        Sha256::digest(bytes).into()
    }

    fn feed(
        parts: Vec<Result<Vec<u8>, UpdateError>>,
    ) -> impl Stream<Item = Result<Vec<u8>, UpdateError>> {
        futures_util::stream::iter(parts)
    }

    fn split(data: &[u8], n: usize) -> Vec<Result<Vec<u8>, UpdateError>> {
        data.chunks(n).map(|c| Ok(c.to_vec())).collect()
    }

    #[tokio::test]
    async fn stage_writes_a_verified_appimage() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join(".SONE.update-1");
        let data = fake_appimage(10_000);
        stage(&dest, feed(split(&data, 333)), &sha(&data), 10_000, |_| {})
            .await
            .unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), data);
    }

    #[tokio::test]
    async fn stage_rejects_wrong_hash_and_cleans_up() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join(".SONE.update-1");
        let data = fake_appimage(10_000);
        let result = stage(&dest, feed(split(&data, 333)), &[0u8; 32], 10_000, |_| {}).await;
        assert!(
            matches!(result, Err(UpdateError::Mismatch(_))),
            "{result:?}"
        );
        assert!(!dest.exists());
    }

    #[tokio::test]
    async fn stage_rejects_short_download_and_cleans_up() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join(".SONE.update-1");
        let data = fake_appimage(10_000);
        let hash = sha(&data);

        let short = split(&data[..6_000], 333);
        assert!(stage(&dest, feed(short), &hash, 10_000, |_| {})
            .await
            .is_err());
        assert!(!dest.exists());

        let mut broken = split(&data[..6_000], 333);
        broken.push(Err(UpdateError::Network("connection reset".into())));
        broken.extend(split(&data[6_000..], 333));
        assert!(matches!(
            stage(&dest, feed(broken), &hash, 10_000, |_| {}).await,
            Err(UpdateError::Network(_))
        ));
        assert!(!dest.exists());

        let mut long = data.clone();
        long.extend_from_slice(b"trailing");
        let long_hash = sha(&long);
        assert!(
            stage(&dest, feed(split(&long, 333)), &long_hash, 10_000, |_| {})
                .await
                .is_err()
        );
        assert!(!dest.exists());
    }

    #[tokio::test]
    async fn stage_rejects_non_appimage_with_matching_hash() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join(".SONE.update-1");
        let html = b"<!doctype html><html><body>Not Found</body></html>".to_vec();
        let result = stage(
            &dest,
            feed(split(&html, 7)),
            &sha(&html),
            html.len() as u64,
            |_| {},
        )
        .await;
        assert!(
            matches!(result, Err(UpdateError::Mismatch("not an AppImage"))),
            "{result:?}"
        );
        assert!(!dest.exists());
    }

    #[tokio::test]
    async fn stage_replaces_a_leftover_staged_file() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join(".SONE.update-1");
        std::fs::write(&dest, b"stale partial download").unwrap();
        let data = fake_appimage(500);
        stage(&dest, feed(split(&data, 64)), &sha(&data), 500, |_| {})
            .await
            .unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), data);
    }

    #[tokio::test]
    async fn progress_is_reported_monotonically() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join(".SONE.update-1");
        let data = fake_appimage(10_000);
        let mut seen = Vec::new();
        stage(&dest, feed(split(&data, 333)), &sha(&data), 10_000, |n| {
            seen.push(n)
        })
        .await
        .unwrap();
        assert!(!seen.is_empty());
        assert!(seen.windows(2).all(|w| w[0] <= w[1]), "{seen:?}");
        assert_eq!(*seen.last().unwrap(), 10_000);
    }

    #[test]
    fn swap_in_replaces_and_keeps_previous() {
        let dir = tempfile::tempdir().unwrap();
        let img = dir.path().join("SONE.AppImage");
        std::fs::write(&img, b"A").unwrap();
        chmod(&img, 0o755);
        std::fs::write(previous_path(&img), b"older").unwrap();
        let staged = staged_path(&img);
        std::fs::write(&staged, b"B").unwrap();
        chmod(&staged, 0o600);
        swap_in(&img, &staged).unwrap();
        assert_eq!(std::fs::read(&img).unwrap(), b"B");
        assert_eq!(mode(&img), 0o755);
        assert_eq!(std::fs::read(previous_path(&img)).unwrap(), b"A");
        assert!(!staged.exists());
    }

    #[test]
    fn swap_in_makes_the_new_file_executable() {
        let dir = tempfile::tempdir().unwrap();
        let img = dir.path().join("SONE.AppImage");
        std::fs::write(&img, b"A").unwrap();
        chmod(&img, 0o640);
        let staged = staged_path(&img);
        std::fs::write(&staged, b"B").unwrap();
        swap_in(&img, &staged).unwrap();
        assert_eq!(mode(&img), 0o751);
    }

    #[test]
    fn swap_in_leaves_original_when_staged_missing() {
        let dir = tempfile::tempdir().unwrap();
        let img = dir.path().join("SONE.AppImage");
        std::fs::write(&img, b"A").unwrap();
        chmod(&img, 0o755);
        assert!(swap_in(&img, &staged_path(&img)).is_err());
        assert_eq!(std::fs::read(&img).unwrap(), b"A");
        assert_eq!(mode(&img), 0o755);
        assert!(!previous_path(&img).exists());
    }

    #[test]
    fn swap_in_rolls_back_when_the_final_rename_fails() {
        let dir = tempfile::tempdir().unwrap();
        let img = dir.path().join("SONE.AppImage");
        std::fs::write(&img, b"A").unwrap();
        let staged = staged_path(&img);
        std::fs::create_dir(&staged).unwrap();
        assert!(swap_in(&img, &staged).is_err());
        assert_eq!(std::fs::read(&img).unwrap(), b"A");
        assert!(!previous_path(&img).exists());
    }

    #[test]
    fn swap_in_removes_the_staged_file_on_failure() {
        let dir = tempfile::tempdir().unwrap();
        let img = dir.path().join("SONE.AppImage");
        let staged = staged_path(&img);
        std::fs::write(&staged, b"B").unwrap();
        assert!(swap_in(&img, &staged).is_err());
        assert!(!staged.exists());
        assert!(!img.exists());
    }

    #[test]
    fn swap_in_without_hard_links_replaces_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let img = dir.path().join("SONE.AppImage");
        std::fs::write(&img, b"A").unwrap();
        chmod(&img, 0o755);
        let staged = staged_path(&img);
        std::fs::write(&staged, b"B").unwrap();
        chmod(&staged, 0o600);
        swap_in_with(&img, &staged, |_, _| {
            Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
        })
        .unwrap();
        assert_eq!(std::fs::read(&img).unwrap(), b"B");
        assert_eq!(mode(&img), 0o755);
        assert!(!previous_path(&img).exists());
        assert!(!staged.exists());
    }

    fn record(dir: &tempfile::TempDir) -> PathBuf {
        dir.path().join("appimage-last-version")
    }

    fn recorded(dir: &tempfile::TempDir) -> String {
        std::fs::read_to_string(record(dir))
            .unwrap()
            .trim()
            .to_owned()
    }

    #[test]
    fn previous_removed_on_first_start_of_new_version() {
        let config = tempfile::tempdir().unwrap();
        let apps = tempfile::tempdir().unwrap();
        let img = image(&apps, "SONE.AppImage");
        std::fs::write(previous_path(&img), b"old").unwrap();
        std::fs::write(record(&config), "0.23.0\n").unwrap();
        assert!(cleanup_previous(config.path(), &img, "0.24.0"));
        assert!(!previous_path(&img).exists());
        assert!(img.exists());
        assert_eq!(recorded(&config), "0.24.0");
    }

    #[test]
    fn previous_kept_on_same_version() {
        let config = tempfile::tempdir().unwrap();
        let apps = tempfile::tempdir().unwrap();
        let img = image(&apps, "SONE.AppImage");
        std::fs::write(previous_path(&img), b"old").unwrap();
        std::fs::write(record(&config), "0.24.0\n").unwrap();
        assert!(!cleanup_previous(config.path(), &img, "0.24.0"));
        assert_eq!(std::fs::read(previous_path(&img)).unwrap(), b"old");
    }

    #[test]
    fn missing_record_counts_as_new() {
        let config = tempfile::tempdir().unwrap();
        let apps = tempfile::tempdir().unwrap();
        let img = image(&apps, "SONE.AppImage");
        std::fs::write(previous_path(&img), b"old").unwrap();
        assert!(cleanup_previous(config.path(), &img, "0.24.0"));
        assert!(!previous_path(&img).exists());
        assert_eq!(recorded(&config), "0.24.0");
    }

    #[test]
    fn new_version_without_a_previous_copy_still_records() {
        let config = tempfile::tempdir().unwrap();
        let apps = tempfile::tempdir().unwrap();
        let img = image(&apps, "SONE.AppImage");
        std::fs::write(record(&config), "0.23.0").unwrap();
        assert!(cleanup_previous(config.path(), &img, "0.24.0"));
        assert_eq!(recorded(&config), "0.24.0");
    }

    #[test]
    fn only_one_install_at_a_time() {
        let dir = tempfile::tempdir().unwrap();
        let img = image(&dir, "SONE.AppImage");
        let lock = InstallLock::acquire(&img).unwrap();
        let second = InstallLock::acquire(&img);
        assert!(
            matches!(&second, Err(UpdateError::Io(m)) if m == "An update is already in progress"),
            "{:?}",
            second.err()
        );
        let other_process = lock_file(&img);
        assert!(
            matches!(&other_process, Err(UpdateError::Io(m)) if m == "An update is already in progress"),
            "{:?}",
            other_process.err()
        );
        drop(lock);
        drop(InstallLock::acquire(&img).unwrap());
    }

    #[test]
    fn appimage_magic() {
        let mut h = vec![0x7f, b'E', b'L', b'F', 2, 1, 1, 0, b'A', b'I', 2, 0];
        assert!(looks_like_appimage(&h));
        h[10] = 1;
        assert!(!looks_like_appimage(&h));
        assert!(!looks_like_appimage(b"<html>"));
    }
}
