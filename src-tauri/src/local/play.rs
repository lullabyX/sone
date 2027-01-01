use super::library::LocalLibrary;
use crate::commands::local::not_found;
use crate::commands::playback::{compute_norm_gain, select_replay_gain, ResolvedStream};
use crate::tidal_api::StreamInfo;
use crate::SoneError;
use std::fs::File;
use std::path::Path;

/// Typical gain, so an untagged song isn't much louder than normalized ones around it.
const UNTAGGED_GAIN: f64 = -8.0;
/// Asking for more is a wrong tag, and could be dangerously loud.
const MAX_TAG_GAIN: f64 = 12.0;

fn is_readable(path: &Path) -> bool {
    // First, as opening a pipe would wait for its other end.
    path.is_file() && File::open(path).is_ok()
}

/// Stream of an indexed song. A song that is missing, can't be opened, or is in no connected
/// folder, is a 404.
/// Checks the disk, so it can block.
pub fn resolve(
    library: &LocalLibrary,
    id: u64,
    use_track_gain: bool,
    normalize: bool,
) -> Result<ResolvedStream, SoneError> {
    resolve_checked(library, id, use_track_gain, normalize, is_readable)
}

fn resolve_checked(
    library: &LocalLibrary,
    id: u64,
    use_track_gain: bool,
    normalize: bool,
    is_readable: impl Fn(&Path) -> bool,
) -> Result<ResolvedStream, SoneError> {
    let state = library.state();
    let song = state
        .songs
        .get(id)
        .filter(|indexed| state.is_reachable(indexed) && is_readable(&indexed.path))
        // A drive can stall that check for so long that the song has been deleted meanwhile.
        .filter(|_| library.state().songs.get(id).is_some())
        .map(|indexed| &indexed.song)
        .ok_or_else(|| not_found("local song not found"))?;

    let sample_type = if song.float {
        Some("float")
    } else {
        // Only lossless songs have a bit depth.
        song.bit_depth.map(|_| "int")
    };
    let info = StreamInfo {
        // The frontend never needs the path.
        url: String::new(),
        codec: Some(song.codec.clone()),
        bit_depth: song.bit_depth,
        sample_rate: song.sample_rate,
        channels: song.channels,
        sample_type: sample_type.map(Into::into),
        audio_quality: Some("LOCAL".into()),
        track_id: Some(id),
        album_replay_gain: song.album_gain,
        album_peak_amplitude: song.album_peak,
        track_replay_gain: song.track_gain,
        track_peak_amplitude: song.track_peak,
        ..Default::default()
    };

    let (replay_gain, peak) = select_replay_gain(&info, use_track_gain);
    let replay_gain = replay_gain
        .filter(|gain| gain.is_finite())
        .map_or(UNTAGGED_GAIN, |gain| gain.min(MAX_TAG_GAIN));
    let norm_gain = if normalize {
        compute_norm_gain(Some(replay_gain), peak)
    } else {
        1.0
    };
    let peak = peak.unwrap_or(f64::NAN);
    Ok((info, song.uri.clone(), norm_gain, replay_gain, peak, false))
}

#[cfg(test)]
mod tests {
    use super::super::library::IndexedSong;
    use super::super::song_id;
    use super::super::tags::LocalSong;
    use super::*;
    use gstreamer::glib;
    use serde_json::json;
    use std::ffi::OsStr;
    use std::fs;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::sync::Arc;
    use tempfile::TempDir;

    struct Fixture {
        dir: TempDir,
        library: Arc<LocalLibrary>,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let library = LocalLibrary::open(dir.path().join("local"));
            let fixture = Self { dir, library };
            fs::create_dir(fixture.music()).unwrap();
            fixture.library.add_folder(&fixture.music()).unwrap();
            fixture
        }

        fn music(&self) -> PathBuf {
            self.dir.path().join("music")
        }

        fn file(&self, name: impl AsRef<OsStr>) -> PathBuf {
            let path = self.music().join(name.as_ref());
            fs::write(&path, b"music").unwrap();
            path
        }

        fn index(&self, song: LocalSong) -> u64 {
            let id = song.id;
            let generation = self.library.begin_scan();
            let writer = self.library.scan_writer(generation).unwrap();
            writer.set_songs([IndexedSong::from(song)].into_iter().collect());
            id
        }

        /// Indexes a song with these gains and resolves it.
        fn gains(
            &self,
            track_gain: Option<f64>,
            album_gain: Option<f64>,
            use_track_gain: bool,
            normalize: bool,
        ) -> ResolvedStream {
            let id = self.index(LocalSong {
                track_gain,
                album_gain,
                track_peak: track_gain.map(|_| 0.5),
                album_peak: album_gain.map(|_| 0.9),
                ..song(&self.file("a.flac"))
            });
            resolve(&self.library, id, use_track_gain, normalize).unwrap()
        }
    }

    fn song(path: &Path) -> LocalSong {
        serde_json::from_value(json!({
            "id": song_id(path),
            "uri": glib::filename_to_uri(path, None).unwrap().as_str(),
            "size": 5,
            "mtime_ms": 0,
            "title": "Title",
            "duration_secs": 60,
            "codec": "FLAC",
            "bit_depth": 24,
            "sample_rate": 96_000,
            "channels": 6,
            "float": false,
            "tagged": false,
        }))
        .unwrap()
    }

    fn assert_not_found(result: Result<ResolvedStream, SoneError>) {
        let error = result.unwrap_err();
        assert!(
            matches!(error, SoneError::Api { status: 404, .. }),
            "{error}"
        );
        assert!(error.is_terminal_unplayable());
        assert!(!error.to_string().contains("music"), "{error}");
    }

    #[test]
    fn resolves_awkward_names() {
        let f = Fixture::new();
        for name in [
            OsStr::new("a #1 100% é.flac"),
            OsStr::from_bytes(b"caf\xe9.mp3"),
        ] {
            let path = f.file(name);
            let id = f.index(song(&path));
            let (_, uri, .., is_dash) = resolve(&f.library, id, true, true).unwrap();
            assert!(uri.starts_with("file:///"), "{uri}");
            assert!(uri.is_ascii() && !uri.contains(['#', ' ']), "{uri}");
            assert_eq!(glib::filename_from_uri(&uri).unwrap().0, path);
            assert!(!is_dash);
        }
    }

    #[test]
    fn stream_info_url_is_empty() {
        let f = Fixture::new();
        let id = f.index(song(&f.file("secret.flac")));
        let (info, ..) = resolve(&f.library, id, true, true).unwrap();
        assert_eq!(info.url, "");
        let sent = serde_json::to_string(&info).unwrap();
        assert!(
            !sent.contains("secret") && !sent.contains("music"),
            "{sent}"
        );
    }

    #[test]
    fn missing_file_is_404() {
        let f = Fixture::new();
        let path = f.file("gone.flac");
        let id = f.index(song(&path));
        fs::remove_file(&path).unwrap();
        assert_not_found(resolve(&f.library, id, true, true));

        fs::create_dir(&path).unwrap();
        assert_not_found(resolve(&f.library, id, true, true));

        let damaged = LocalSong {
            uri: "broken".into(),
            ..song(&f.file("a.flac"))
        };
        let id = f.index(damaged);
        assert_not_found(resolve(&f.library, id, true, true));
    }

    #[test]
    fn a_file_that_cannot_be_opened_is_404() {
        let f = Fixture::new();
        let path = f.file("locked.flac");
        let id = f.index(song(&path));
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
        // Root opens it anyway.
        if fs::File::open(&path).is_err() {
            assert_not_found(resolve(&f.library, id, true, true));
        }
    }

    #[test]
    fn a_song_in_no_connected_folder_is_404() {
        let f = Fixture::new();
        let id = f.index(song(&f.file("a.flac")));
        let folder = song_id(&f.music());
        let connect = |connected| {
            let generation = f.library.begin_scan();
            let writer = f.library.scan_writer(generation).unwrap();
            writer.set_connected(folder, connected);
        };
        connect(false);
        assert_not_found(resolve(&f.library, id, true, true));
        connect(true);
        assert!(resolve(&f.library, id, true, true).is_ok());
        f.library.remove_folder(folder).unwrap();
        assert_not_found(resolve(&f.library, id, true, true));
    }

    #[test]
    fn a_song_deleted_during_the_disk_check_is_404() {
        let f = Fixture::new();
        let id = f.index(song(&f.file("a.flac")));
        let clear = |_: &Path| {
            f.library.clear().unwrap();
            true
        };
        assert_not_found(resolve_checked(&f.library, id, true, true, clear));
    }

    #[test]
    fn unknown_id_is_404() {
        let f = Fixture::new();
        assert_not_found(resolve(&f.library, song_id(Path::new("/x")), true, true));
    }

    #[test]
    fn stream_info_comes_from_the_index() {
        let f = Fixture::new();
        let path = f.file("a.flac");
        let id = f.index(song(&path));
        let (info, ..) = resolve(&f.library, id, true, true).unwrap();
        assert_eq!(info.track_id, Some(id));
        assert_eq!(info.audio_quality.as_deref(), Some("LOCAL"));
        assert_eq!(info.codec.as_deref(), Some("FLAC"));
        assert_eq!(info.bit_depth, Some(24));
        assert_eq!(info.sample_rate, Some(96_000));
        assert_eq!(info.channels, Some(6));
        assert_eq!(info.sample_type.as_deref(), Some("int"));

        let sample_type = |float, bit_depth| {
            let id = f.index(LocalSong {
                float,
                bit_depth,
                ..song(&path)
            });
            resolve(&f.library, id, true, true).unwrap().0.sample_type
        };
        assert_eq!(sample_type(true, Some(32)).as_deref(), Some("float"));
        assert_eq!(sample_type(false, None), None, "lossy");
    }

    #[test]
    fn untagged_gain() {
        let f = Fixture::new();
        for use_track_gain in [true, false] {
            let (info, _, gain, replay_gain, peak, _) = f.gains(None, None, use_track_gain, true);
            assert_eq!(gain, compute_norm_gain(Some(-8.0), None));
            assert!((gain - 0.505).abs() < 0.001, "{gain}");
            assert_eq!(replay_gain, -8.0);
            assert!(peak.is_nan());
            assert_eq!(
                (info.track_replay_gain, info.album_replay_gain),
                (None, None)
            );
        }
    }

    #[test]
    fn album_and_track_gain_follow_use_track_gain() {
        let f = Fixture::new();
        let (track, album) = (Some(-3.0), Some(-6.0));
        for (track_gain, album_gain, use_track_gain, expected) in [
            (track, album, true, (-3.0, 0.5)),
            (track, album, false, (-6.0, 0.9)),
            (None, album, true, (-6.0, 0.9)),
            (track, None, false, (-3.0, 0.5)),
        ] {
            let (info, _, gain, replay_gain, peak, _) =
                f.gains(track_gain, album_gain, use_track_gain, true);
            assert_eq!((replay_gain, peak), expected);
            assert_eq!(gain, compute_norm_gain(Some(expected.0), Some(expected.1)));
            assert_eq!(
                (info.track_replay_gain, info.album_replay_gain),
                (track_gain, album_gain)
            );
        }
    }

    #[test]
    fn a_tag_cannot_ask_for_more_than_12_db() {
        let f = Fixture::new();
        for (tag, used) in [(11.5, 11.5), (12.0, 12.0), (20.0, 12.0), (60.0, 12.0)] {
            for (track, album) in [(Some(tag), None), (None, Some(tag))] {
                let (.., gain, replay_gain, peak, _) = f.gains(track, album, true, true);
                assert_eq!(replay_gain, used);
                assert_eq!(gain, compute_norm_gain(Some(used), Some(peak)));
            }
        }
    }

    #[test]
    fn a_gain_that_is_no_number_counts_as_untagged() {
        let f = Fixture::new();
        for broken in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let (.., replay_gain, _, _) = f.gains(Some(broken), None, true, true);
            assert_eq!(replay_gain, -8.0);
        }
    }

    #[test]
    fn normalization_off_is_unity() {
        let f = Fixture::new();
        let (_, _, gain, replay_gain, ..) = f.gains(Some(-3.0), None, true, false);
        assert_eq!((gain, replay_gain), (1.0, -3.0));
        let (_, _, gain, replay_gain, ..) = f.gains(None, None, true, false);
        assert_eq!((gain, replay_gain), (1.0, -8.0));
    }
}
