use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use minisign_verify::{PublicKey, Signature};

pub const RELEASE_PUBKEY: &str = "RELEASE_PUBKEY_NOT_CONFIGURED";

pub fn release_pubkey() -> &'static str {
    option_env!("SONE_TEST_RELEASE_PUBKEY").unwrap_or(RELEASE_PUBKEY)
}

#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error("the release signature did not verify")]
    BadSignature,
    #[error("the release is not newer than this version")]
    StaleVersion,
    #[error("{} is not writable", .0.display())]
    NotWritable(PathBuf),
    #[error("{0} does not match")]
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
) -> Option<PathBuf> {
    let appimage = Path::new(appimage.filter(|s| !s.is_empty())?);
    let appdir = Path::new(appdir.filter(|s| !s.is_empty())?);
    if !appimage.is_absolute() || !current_exe.starts_with(appdir) {
        return None;
    }
    std::fs::metadata(appimage)
        .ok()?
        .is_file()
        .then(|| appimage.to_path_buf())
}

fn detect_launch_appimage() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let appdir = std::env::var_os("APPDIR")
        .map(|d| std::fs::canonicalize(&d).map_or(d, PathBuf::into_os_string));
    appimage_from(
        std::env::var_os("APPIMAGE").as_deref(),
        appdir.as_deref(),
        &exe,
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

    #[test]
    fn active_only_when_running_inside_the_mount() {
        let dir = tempfile::tempdir().unwrap();
        let img = dir.path().join("SONE.AppImage");
        std::fs::write(&img, b"x").unwrap();
        let mount = OsStr::new("/tmp/.mount_SONEab");
        assert_eq!(
            appimage_from(
                Some(img.as_os_str()),
                Some(mount),
                Path::new("/tmp/.mount_SONEab/usr/bin/sone")
            ),
            Some(img.clone())
        );
        assert_eq!(
            appimage_from(
                Some(img.as_os_str()),
                Some(mount),
                Path::new("/usr/bin/sone")
            ),
            None
        );
        assert_eq!(
            appimage_from(
                Some(img.as_os_str()),
                None,
                Path::new("/tmp/.mount_SONEab/usr/bin/sone")
            ),
            None
        );
        assert_eq!(
            appimage_from(
                Some(OsStr::new("/nope/SONE.AppImage")),
                Some(mount),
                Path::new("/tmp/.mount_SONEab/usr/bin/sone")
            ),
            None
        );
        assert_eq!(
            appimage_from(
                Some(OsStr::new("")),
                Some(mount),
                Path::new("/tmp/.mount_SONEab/usr/bin/sone")
            ),
            None
        );
    }

    #[test]
    fn appdir_must_be_a_whole_path_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let img = dir.path().join("SONE.AppImage");
        std::fs::write(&img, b"x").unwrap();
        let exe = Path::new("/tmp/.mount_SONEabc/bin/sone");
        assert_eq!(
            appimage_from(
                Some(img.as_os_str()),
                Some(OsStr::new("/tmp/.mount_SONEab")),
                exe
            ),
            None
        );
        assert_eq!(
            appimage_from(Some(img.as_os_str()), Some(OsStr::new("")), exe),
            None
        );
        assert_eq!(
            appimage_from(
                Some(dir.path().as_os_str()),
                Some(OsStr::new("/tmp/.mount_SONEabc")),
                exe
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
            Err(UpdateError::StaleVersion | UpdateError::BadSignature)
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
    fn the_placeholder_release_key_verifies_nothing() {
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

    #[test]
    fn appimage_magic() {
        let mut h = vec![0x7f, b'E', b'L', b'F', 2, 1, 1, 0, b'A', b'I', 2, 0];
        assert!(looks_like_appimage(&h));
        h[10] = 1;
        assert!(!looks_like_appimage(&h));
        assert!(!looks_like_appimage(b"<html>"));
    }
}
