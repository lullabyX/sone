mod covers;
pub mod library;
pub mod play;
pub mod scan;
mod tags;

pub use covers::is_local_cover;

use sha2::{Digest, Sha256};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

/// Local ids fill `[2^52, 2^53)`: far above any catalog id, still exact as a JS number.
pub const LOCAL_ID_BASE: u64 = 1 << 52;

pub fn is_local_id(id: u64) -> bool {
    (LOCAL_ID_BASE..1 << 53).contains(&id)
}

/// Id of a song file or a folder.
pub fn song_id(path: &Path) -> u64 {
    hashed_id(b"song\0", path.as_os_str().as_bytes())
}

pub fn album_id(key: &str) -> u64 {
    hashed_id(b"album\0", key.as_bytes())
}

fn hashed_id(prefix: &[u8], key: &[u8]) -> u64 {
    let digest = Sha256::new()
        .chain_update(prefix)
        .chain_update(key)
        .finalize();
    let mut first = [0; 8];
    first.copy_from_slice(&digest[..8]);
    LOCAL_ID_BASE + (u64::from_be_bytes(first) >> 12)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn ids_are_stable_and_in_range() {
        let a = song_id(Path::new("/m/a.flac"));
        assert_eq!(a, song_id(Path::new("/m/a.flac")));
        assert_ne!(a, song_id(Path::new("/m/b.flac")));
        assert_ne!(a, album_id("/m/a.flac"));
        assert!(is_local_id(a) && a <= 9_007_199_254_740_991);
    }

    #[test]
    fn range_edges() {
        assert!(!is_local_id(0) && !is_local_id((1 << 52) - 1));
        assert!(is_local_id(1 << 52) && is_local_id((1 << 53) - 1));
        assert!(!is_local_id(1 << 53));
    }

    #[test]
    fn ids_never_change_between_releases() {
        assert_eq!(song_id(Path::new("/m/a.flac")), 8_843_696_017_280_163);
        assert_eq!(album_id("/m/a.flac"), 6_841_600_756_369_939);
    }

    #[test]
    fn paths_that_are_not_utf8_get_their_own_ids() {
        let path = |bytes| Path::new(OsStr::from_bytes(bytes));
        assert_ne!(song_id(path(b"/m/\xff.mp3")), song_id(path(b"/m/\xfe.mp3")));
    }
}
