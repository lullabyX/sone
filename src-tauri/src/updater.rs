use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use minisign_verify::{PublicKey, Signature};

pub const RELEASE_PUBKEY: &str = "RELEASE_PUBKEY_NOT_CONFIGURED";

pub fn release_pubkey() -> &'static str {
    option_env!("SONE_TEST_RELEASE_PUBKEY").unwrap_or(RELEASE_PUBKEY)
}

const GITHUB_LATEST_RELEASE_URL: &str =
    "https://api.github.com/repos/lullabyX/sone/releases/latest";

pub(crate) fn latest_release_url() -> &'static str {
    option_env!("SONE_TEST_RELEASE_URL").unwrap_or(GITHUB_LATEST_RELEASE_URL)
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

    fn release(tag: &str, names: &[&str]) -> serde_json::Value {
        let assets: Vec<_> = names
            .iter()
            .enumerate()
            .map(|(i, n)| {
                serde_json::json!({
                    "name": n,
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
    fn latest_release_url_defaults_to_github() {
        if option_env!("SONE_TEST_RELEASE_URL").is_none() {
            assert_eq!(
                latest_release_url(),
                "https://api.github.com/repos/lullabyX/sone/releases/latest"
            );
        }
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
