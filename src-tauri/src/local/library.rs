use super::covers::{parse_reference, reference, Cover, CoverSize, Covers};
use super::song_id;
use super::tags::LocalSong;
use crate::settings_store::write_atomic;
use crate::SoneError;
use gstreamer as gst;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io;
use std::mem;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock};

const FILE_VERSION: u32 = 1;
const UNKNOWN_ARTIST: &str = "Unknown artist";
const VARIOUS_ARTISTS: &str = "Various artists";
const GUEST_SEPARATORS: [&str; 6] = [", ", " feat. ", " feat ", " ft. ", " ft ", " featuring "];

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryView {
    pub folders: Vec<FolderView>,
    pub songs: Vec<LocalTrack>,
    pub albums: Vec<LocalAlbum>,
    pub last_scan: Option<i64>,
    pub scanning: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderView {
    pub id: u64,
    pub path: String,
    pub song_count: usize,
    pub connected: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalAlbum {
    pub id: u64,
    pub title: String,
    pub artist: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cover: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub year: Option<String>,
    pub song_count: usize,
    pub duration: u32,
}

/// A song in the shape of the frontend's `Track`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalTrack {
    pub id: u64,
    pub title: String,
    pub duration: u32,
    pub artist: TrackArtist,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album: Option<TrackAlbum>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub track_number: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub volume_number: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub isrc: Option<String>,
    pub audio_quality: &'static str,
    /// False when no connected folder covers the song.
    pub stream_ready: bool,
    pub local: LocalInfo,
}

#[derive(Serialize)]
pub struct TrackArtist {
    pub id: u64,
    pub name: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackAlbum {
    /// 0 when the song has a cover but no album.
    pub id: u64,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cover: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release_date: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalInfo {
    pub format: String,
    pub tagged: bool,
    /// The first of several artists, for services that take only one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub main_artist: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album_artist: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recording_mbid: Option<String>,
}

impl LocalTrack {
    fn new(song: &LocalSong, stream_ready: bool) -> Self {
        let has_album = song.album_id.is_some() || song.cover.is_some();
        Self {
            id: song.id,
            title: song.title.clone(),
            duration: song.duration_secs,
            artist: TrackArtist {
                id: 0,
                name: song.artist.as_deref().unwrap_or(UNKNOWN_ARTIST).to_string(),
            },
            album: has_album.then(|| TrackAlbum {
                id: song.album_id.unwrap_or(0),
                title: song.album.clone().unwrap_or_default(),
                cover: song.cover.as_deref().map(reference),
                release_date: song.year.clone(),
            }),
            track_number: song.track_number,
            volume_number: song.disc_number,
            isrc: song.isrc.clone(),
            audio_quality: "LOCAL",
            stream_ready,
            local: LocalInfo {
                format: song.format_label(),
                tagged: song.tagged,
                main_artist: song.main_artist.clone(),
                album_artist: song.album_artist.clone(),
                recording_mbid: song.recording_mbid.clone(),
            },
        }
    }
}

impl LocalAlbum {
    fn new(id: u64, mut songs: Vec<&LocalSong>) -> Self {
        songs.sort_by_key(|song| (song.disc_number, song.track_number, song.id));
        let first = |field: fn(&LocalSong) -> Option<&String>| songs.iter().find_map(|s| field(s));
        Self {
            id,
            title: first(|s| s.album.as_ref()).cloned().unwrap_or_default(),
            artist: first(|s| s.album_artist.as_ref())
                .map_or_else(|| shared_artist(&songs), String::as_str)
                .to_string(),
            cover: first(|s| s.cover.as_ref()).map(|key| reference(key)),
            year: first(|s| s.year.as_ref()).cloned(),
            song_count: songs.len(),
            duration: songs.iter().map(|s| s.duration_secs).sum(),
        }
    }
}

fn shared_artist<'a>(songs: &[&'a LocalSong]) -> &'a str {
    let artists = || songs.iter().filter_map(|s| s.artist.as_deref());
    let Some(main) = artists().min_by_key(|artist| artist.len()) else {
        return UNKNOWN_ARTIST;
    };
    if artists().all(|artist| is_artist_or_with_guests(artist, main)) {
        main
    } else {
        VARIOUS_ARTISTS
    }
}

/// "A", "A, B" and "A feat. B" are all by "A".
fn is_artist_or_with_guests(artist: &str, main: &str) -> bool {
    let artist = artist.to_lowercase();
    artist
        .strip_prefix(&main.to_lowercase())
        .is_some_and(|rest| rest.is_empty() || GUEST_SEPARATORS.iter().any(|s| rest.starts_with(s)))
}

fn albums(songs: &[&LocalSong]) -> Vec<LocalAlbum> {
    let mut by_id: BTreeMap<u64, Vec<&LocalSong>> = BTreeMap::new();
    for song in songs {
        if let Some(id) = song.album_id {
            by_id.entry(id).or_default().push(song);
        }
    }
    let mut albums: Vec<_> = by_id
        .into_iter()
        .map(|(id, songs)| LocalAlbum::new(id, songs))
        .collect();
    albums.sort_by_cached_key(|a| (a.artist.to_lowercase(), a.title.to_lowercase()));
    albums
}

#[derive(Clone)]
pub(super) struct Folder {
    pub id: u64,
    pub path: PathBuf,
    /// Set by the scan; a folder counts as connected until one has looked.
    pub connected: bool,
}

impl Folder {
    fn new(path: PathBuf) -> Self {
        Self {
            id: song_id(&path),
            path,
            connected: true,
        }
    }

    fn display_path(&self) -> String {
        let parts: Vec<_> = self.path.iter().collect();
        let shown = match parts.as_slice() {
            // A folder picked through the document portal: /run/user/<uid>/doc/<id>/<name>.
            [_, run, user, _, doc, _, name @ ..]
                if *run == "run" && *user == "user" && *doc == "doc" && !name.is_empty() =>
            {
                &name.iter().collect::<PathBuf>()
            }
            _ => &self.path,
        };
        shown.to_string_lossy().into_owned()
    }
}

/// A song with its path decoded once, since every view checks it against the folders.
pub(super) struct IndexedSong {
    pub song: LocalSong,
    pub path: PathBuf,
}

impl From<LocalSong> for IndexedSong {
    fn from(song: LocalSong) -> Self {
        let path = song.path();
        Self { song, path }
    }
}

/// Never changed once built: a scan builds a new one, reusing the songs that stay.
#[derive(Default)]
pub(super) struct Songs {
    by_id: BTreeMap<u64, Arc<IndexedSong>>,
    covers: HashSet<String>,
}

impl Songs {
    pub fn get(&self, id: u64) -> Option<&Arc<IndexedSong>> {
        self.by_id.get(&id)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Arc<IndexedSong>> {
        self.by_id.values()
    }
}

impl<S: Into<Arc<IndexedSong>>> FromIterator<S> for Songs {
    fn from_iter<I: IntoIterator<Item = S>>(songs: I) -> Self {
        let by_id: BTreeMap<_, _> = songs
            .into_iter()
            .map(Into::into)
            .map(|indexed| (indexed.song.id, indexed))
            .collect();
        let covers = by_id
            .values()
            .filter_map(|indexed| indexed.song.cover.clone())
            .collect();
        Self { by_id, covers }
    }
}

/// Cheap to clone, so readers take a copy and let go of the lock.
#[derive(Clone, Default)]
pub(super) struct State {
    pub folders: Arc<Vec<Folder>>,
    pub songs: Arc<Songs>,
    last_scan: Option<i64>,
    scanning: bool,
}

impl State {
    pub fn is_reachable(&self, indexed: &IndexedSong) -> bool {
        self.folders
            .iter()
            .any(|folder| folder.connected && indexed.path.starts_with(&folder.path))
    }
}

#[derive(Serialize, Deserialize)]
struct FoldersFile {
    version: u32,
    /// `file://` URIs, lossless for names that aren't UTF-8.
    folders: Vec<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct IndexFile<S> {
    version: u32,
    last_scan: Option<i64>,
    songs: Vec<S>,
}

pub struct LocalLibrary {
    dir: PathBuf,
    covers: Covers,
    /// Held only to copy or swap, never during disk access.
    memory: RwLock<State>,
    /// Taken before `memory`, for every change.
    disk: Mutex<()>,
    /// Names the scan that may write; `clear` and newer scans move it on.
    generation: AtomicU64,
}

impl LocalLibrary {
    pub fn open(dir: PathBuf) -> Arc<Self> {
        let index = load_index(&dir.join("index.json"));
        let state = State {
            folders: Arc::new(load_folders(&dir.join("folders.json"))),
            songs: Arc::new(index.songs.into_iter().map(IndexedSong::from).collect()),
            last_scan: index.last_scan,
            scanning: false,
        };
        Arc::new(Self {
            covers: Covers::new(dir.join("covers")),
            dir,
            memory: RwLock::new(state),
            disk: Mutex::new(()),
            generation: AtomicU64::new(0),
        })
    }

    pub fn view(&self) -> LibraryView {
        let state = self.state();
        let songs: Vec<_> = state
            .songs
            .iter()
            .filter(|indexed| state.is_reachable(indexed))
            .map(|indexed| &indexed.song)
            .collect();
        LibraryView {
            folders: state
                .folders
                .iter()
                .map(|folder| FolderView {
                    id: folder.id,
                    path: folder.display_path(),
                    song_count: state
                        .songs
                        .iter()
                        .filter(|indexed| indexed.path.starts_with(&folder.path))
                        .count(),
                    connected: folder.connected,
                })
                .collect(),
            albums: albums(&songs),
            songs: songs
                .into_iter()
                .map(|song| LocalTrack::new(song, true))
                .collect(),
            last_scan: state.last_scan,
            scanning: state.scanning,
        }
    }

    pub fn song(&self, id: u64) -> Option<LocalSong> {
        let state = self.state();
        state.songs.get(id).map(|indexed| indexed.song.clone())
    }

    /// Unknown ids are left out.
    pub fn tracks(&self, ids: &[u64]) -> Vec<LocalTrack> {
        let state = self.state();
        ids.iter()
            .filter_map(|id| state.songs.get(*id))
            .map(|indexed| LocalTrack::new(&indexed.song, state.is_reachable(indexed)))
            .collect()
    }

    pub fn add_folder(&self, path: &Path) -> Result<(), SoneError> {
        // Drops a trailing slash, which would give the same folder a second id.
        let folder = Folder::new(path.components().collect());
        let writer = self.writer();
        let mut folders = self.state().folders.to_vec();
        if folders.iter().any(|known| known.id == folder.id) {
            return Ok(());
        }
        folders.push(folder);
        writer.save_folders(folders)
    }

    /// Its songs stay in the index, hidden, until the next scan.
    pub fn remove_folder(&self, id: u64) -> Result<(), SoneError> {
        let writer = self.writer();
        let mut folders = self.state().folders.to_vec();
        folders.retain(|folder| folder.id != id);
        writer.save_folders(folders)
    }

    /// False for a library with nothing in it, where a scan would only write an empty index.
    pub fn needs_scan(&self) -> bool {
        let state = self.state();
        state.scanning || !state.folders.is_empty() || state.songs.iter().next().is_some()
    }

    /// The JPEG behind "local:<key>/320" or "/1280", only for covers of indexed songs.
    pub fn cover_bytes(&self, reference: &str) -> Option<Vec<u8>> {
        let (key, size) = parse_reference(reference)?;
        let known = self.state().songs.covers.contains(key);
        known.then(|| self.covers.read(key, size))?
    }

    /// `file://` URI of the small cover, for other programs on this computer.
    pub fn cover_file_uri(&self, song_id: u64) -> Option<String> {
        let key = self.state().songs.get(song_id)?.song.cover.clone()?;
        let path = self.covers.path(&key, CoverSize::Small);
        if !path.is_file() {
            return None;
        }
        let uri = gst::glib::filename_to_uri(path, None).ok()?;
        Some(uri.into())
    }

    /// Forgets everything and deletes the library's own files, never the music.
    pub fn clear(&self) -> Result<(), SoneError> {
        self.next_generation();
        let _disk = self.writer();
        // Again, for a scan that started during the wait.
        self.next_generation();
        let mut old = State::default();
        self.update(|state| mem::swap(state, &mut old));
        Ok(remove_contents(&self.dir)?)
    }

    /// Starts a scan and returns its generation. Once this returns, no older scan writes
    /// anything, so read `state()` after it.
    pub(super) fn begin_scan(&self) -> u64 {
        let generation = self.next_generation();
        if let Some(writer) = self.scan_writer(generation) {
            writer.set_scanning(true);
        }
        generation
    }

    /// False once `clear` or a newer scan has replaced this one.
    pub(super) fn is_current(&self, generation: u64) -> bool {
        self.generation.load(Ordering::SeqCst) == generation
    }

    /// The only way for a scan to write: `None` once it has been replaced. `clear` and newer
    /// scans wait until the writer is dropped, so keep it short.
    /// Calling `notify`, `add_folder`, `remove_folder`, `clear` or `begin_scan` on the same
    /// thread while holding it deadlocks.
    pub(super) fn scan_writer(&self, generation: u64) -> Option<Writer<'_>> {
        let writer = self.writer();
        self.is_current(generation).then_some(writer)
    }

    pub(super) fn has_cover(&self, key: &str) -> bool {
        self.covers.has(key)
    }

    pub(super) fn state(&self) -> State {
        self.memory
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn next_generation(&self) -> u64 {
        self.generation.fetch_add(1, Ordering::SeqCst) + 1
    }

    fn writer(&self) -> Writer<'_> {
        Writer {
            library: self,
            _disk: self.disk.lock().unwrap_or_else(PoisonError::into_inner),
        }
    }

    /// Only with a `Writer` alive.
    fn update(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.memory.write().unwrap_or_else(PoisonError::into_inner));
    }
}

/// Holds the disk mutex; every change to memory or files goes through one.
pub(super) struct Writer<'a> {
    library: &'a LocalLibrary,
    _disk: MutexGuard<'a, ()>,
}

impl Writer<'_> {
    /// In memory only; `save_index` writes them.
    pub fn set_songs(&self, songs: Songs) {
        // Swapped out, so the old songs are freed after the lock.
        let mut songs = Arc::new(songs);
        self.library
            .update(|state| mem::swap(&mut state.songs, &mut songs));
    }

    pub fn save_index(&self) -> Result<(), SoneError> {
        let state = self.library.state();
        self.save(
            "index.json",
            &IndexFile {
                version: FILE_VERSION,
                last_scan: state.last_scan,
                songs: state.songs.iter().map(|indexed| &indexed.song).collect(),
            },
        )
    }

    /// Save covers before the songs that use them.
    pub fn save_cover(&self, cover: &Cover) -> Result<(), SoneError> {
        Ok(self.library.covers.save(cover)?)
    }

    pub fn remove_unused_covers(&self) {
        let state = self.library.state();
        self.library.covers.remove_unused(&state.songs.covers);
    }

    /// Ignores a folder that has been removed meanwhile.
    pub fn set_connected(&self, folder_id: u64, connected: bool) {
        self.library.update(|state| {
            let folders = Arc::make_mut(&mut state.folders);
            if let Some(folder) = folders.iter_mut().find(|f| f.id == folder_id) {
                folder.connected = connected;
            }
        });
    }

    pub fn set_scanning(&self, scanning: bool) {
        self.library.update(|state| state.scanning = scanning);
    }

    /// In memory only; `save_index` writes it.
    pub fn set_last_scan(&self, time: i64) {
        self.library.update(|state| state.last_scan = Some(time));
    }

    fn save_folders(&self, folders: Vec<Folder>) -> Result<(), SoneError> {
        let uris: Result<_, _> = folders
            .iter()
            .map(|folder| gst::glib::filename_to_uri(&folder.path, None).map(Into::into))
            .collect();
        self.save(
            "folders.json",
            &FoldersFile {
                version: FILE_VERSION,
                // Not glib's own message, which names the path.
                folders: uris.map_err(|_| SoneError::Io("not a full folder path".into()))?,
            },
        )?;
        self.library
            .update(|state| state.folders = Arc::new(folders));
        Ok(())
    }

    fn save(&self, name: &str, contents: &impl Serialize) -> Result<(), SoneError> {
        let json = serde_json::to_vec(contents)?;
        fs::create_dir_all(&self.library.dir)?;
        write_atomic(&self.library.dir.join(name), &json).map(drop)
    }
}

/// The index can be rebuilt by a scan, so an unreadable one is simply dropped.
fn load_index(path: &Path) -> IndexFile<LocalSong> {
    fs::read(path)
        .ok()
        .and_then(|json| serde_json::from_slice(&json).ok())
        .filter(|index: &IndexFile<_>| index.version == FILE_VERSION)
        .unwrap_or(IndexFile {
            version: FILE_VERSION,
            last_scan: None,
            songs: Vec::new(),
        })
}

/// The folder list can't be rebuilt, so an unreadable one is kept for recovery.
fn load_folders(path: &Path) -> Vec<Folder> {
    let folders = match fs::read(path) {
        Ok(json) => parse_folders(&json),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Vec::new(),
        Err(_) => None,
    };
    folders.unwrap_or_else(|| {
        let kept = fs::rename(path, path.with_extension("json.corrupt")).is_ok();
        log::warn!("The local folder list is unreadable (kept aside: {kept})");
        Vec::new()
    })
}

fn parse_folders(json: &[u8]) -> Option<Vec<Folder>> {
    let file: FoldersFile = serde_json::from_slice(json).ok()?;
    if file.version != FILE_VERSION {
        return None;
    }
    file.folders
        .iter()
        .map(|uri| {
            let (path, _) = gst::glib::filename_from_uri(uri).ok()?;
            Some(Folder::new(path))
        })
        .collect()
}

/// Deletes what it can and returns the first error.
fn remove_contents(dir: &Path) -> io::Result<()> {
    let entries = match fs::read_dir(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        entries => entries?,
    };
    let mut result = Ok(());
    for entry in entries {
        let removed = entry.and_then(|entry| {
            if entry.file_type()?.is_dir() {
                fs::remove_dir_all(entry.path())
            } else {
                fs::remove_file(entry.path())
            }
        });
        result = result.and(removed);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::super::{album_id, song_id};
    use super::*;

    /// The interface replaces these two names with its own, translated ones.
    #[test]
    fn the_interface_knows_the_names_for_missing_artists() {
        let api = include_str!("../../../src/api/local.ts");
        let tracks = include_str!("../../../src/lib/localTracks.ts");
        assert!(api.contains(&format!("\"{UNKNOWN_ARTIST}\"")));
        assert!(tracks.contains(&format!("\"{UNKNOWN_ARTIST}\"")));
        assert!(tracks.contains(&format!("\"{VARIOUS_ARTISTS}\"")));
    }
    use serde_json::json;
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::PermissionsExt;
    use tempfile::TempDir;

    struct Fixture {
        config: TempDir,
        library: Arc<LocalLibrary>,
    }

    impl Fixture {
        fn new() -> Self {
            let config = tempfile::tempdir().unwrap();
            let library = LocalLibrary::open(config.path().join("local"));
            Self { config, library }
        }

        fn file(&self, name: &str) -> PathBuf {
            self.config.path().join("local").join(name)
        }

        fn reopen(&self) -> Arc<LocalLibrary> {
            LocalLibrary::open(self.config.path().join("local"))
        }
    }

    fn song(path: impl AsRef<OsStr>) -> LocalSong {
        let path = Path::new(&path);
        LocalSong {
            id: song_id(path),
            uri: gst::glib::filename_to_uri(path, None).unwrap().into(),
            size: 1,
            mtime_ms: 2,
            title: "Title".into(),
            artist: None,
            main_artist: None,
            album: None,
            album_artist: None,
            album_id: None,
            track_number: None,
            disc_number: None,
            year: None,
            duration_secs: 60,
            codec: "FLAC".into(),
            bit_depth: Some(24),
            sample_rate: Some(96_000),
            channels: Some(2),
            float: false,
            bitrate: None,
            isrc: None,
            recording_mbid: None,
            track_gain: None,
            track_peak: None,
            album_gain: None,
            album_peak: None,
            cover: None,
            cover_image: None,
            tagged: false,
        }
    }

    /// `album_key` is what the tag reader groups by.
    fn album_song(path: &str, album_key: &str, artist: Option<&str>) -> LocalSong {
        LocalSong {
            album: Some("Album".into()),
            album_id: Some(album_id(album_key)),
            artist: artist.map(Into::into),
            ..song(path)
        }
    }

    fn store(library: &LocalLibrary, songs: Vec<LocalSong>) {
        let writer = library.writer();
        writer.set_songs(songs.into_iter().map(IndexedSong::from).collect());
        writer.save_index().unwrap();
    }

    fn titles_by_folder(view: &LibraryView) -> Vec<(&str, usize, bool)> {
        view.folders
            .iter()
            .map(|f| (f.path.as_str(), f.song_count, f.connected))
            .collect()
    }

    fn ids(view: &LibraryView) -> Vec<u64> {
        view.songs.iter().map(|s| s.id).collect()
    }

    fn a_cover(shade: u8) -> Cover {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(8, 8, image::Rgb([shade, 0, 0]))
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        Cover::from_image(&png.into_inner()).unwrap()
    }

    #[test]
    fn non_utf8_path_survives_save_and_load() {
        let f = Fixture::new();
        let folder = Path::new(OsStr::from_bytes(b"/m\xe9"));
        let path = folder.join(OsStr::from_bytes(b"caf\xe9.mp3"));
        let saved = song(&path);
        f.library.add_folder(folder).unwrap();
        store(&f.library, vec![saved.clone()]);

        let reopened = f.reopen();
        let loaded = reopened.song(song_id(&path)).unwrap();
        assert_eq!(loaded, saved);
        assert_eq!(loaded.path(), path);
        let view = reopened.view();
        assert_eq!(ids(&view), [saved.id]);
        assert_eq!(view.folders[0].id, song_id(folder));
    }

    #[test]
    fn last_scan_survives_a_restart_but_scanning_does_not() {
        let f = Fixture::new();
        let generation = f.library.begin_scan();
        let writer = f.library.scan_writer(generation).unwrap();
        writer.set_last_scan(1_700_000_000);
        writer.save_index().unwrap();
        drop(writer);
        assert!(f.library.view().scanning);
        let view = f.reopen().view();
        assert_eq!(
            (view.last_scan, view.scanning),
            (Some(1_700_000_000), false)
        );
    }

    #[test]
    fn only_an_empty_library_needs_no_scan() {
        let f = Fixture::new();
        assert!(!f.library.needs_scan());

        f.library.begin_scan();
        assert!(f.library.needs_scan(), "to replace the running scan");
        f.library.clear().unwrap();
        assert!(!f.library.needs_scan());

        f.library.add_folder(Path::new("/m")).unwrap();
        assert!(f.library.needs_scan());
        store(&f.library, vec![song("/m/a.mp3")]);
        f.library.remove_folder(song_id(Path::new("/m"))).unwrap();
        assert!(f.library.needs_scan(), "to drop the songs left behind");
    }

    #[test]
    fn a_corrupt_index_opens_empty_and_keeps_folders() {
        let f = Fixture::new();
        f.library.add_folder(Path::new("/m")).unwrap();
        store(&f.library, vec![song("/m/a.mp3")]);
        let index = fs::read(f.file("index.json")).unwrap();
        fs::write(f.file("index.json"), &index[..index.len() / 2]).unwrap();

        let view = f.reopen().view();
        assert_eq!(titles_by_folder(&view), [("/m", 0, true)]);
        assert!(view.songs.is_empty());
    }

    #[test]
    fn a_corrupt_folder_list_is_kept_aside() {
        for bad in [
            &b"{\"version\":1,\"folders\":[\"file:///m\""[..],
            b"{\"version\":1,\"folders\":[\"file:///m\",\"broken\"]}",
            b"{\"version\":99,\"folders\":[]}",
            b"\xff",
        ] {
            let f = Fixture::new();
            fs::create_dir(f.file("")).unwrap();
            fs::write(f.file("folders.json"), bad).unwrap();
            let library = f.reopen();
            assert!(library.view().folders.is_empty());
            library.add_folder(Path::new("/new")).unwrap();
            assert_eq!(fs::read(f.file("folders.json.corrupt")).unwrap(), bad);
            assert_eq!(titles_by_folder(&f.reopen().view()), [("/new", 0, true)]);
        }
    }

    #[test]
    fn overlapping_folders_list_a_song_once() {
        let f = Fixture::new();
        f.library.add_folder(Path::new("/m")).unwrap();
        f.library.add_folder(Path::new("/m/a")).unwrap();
        store(&f.library, vec![song("/m/a/x.mp3"), song("/m/y.mp3")]);
        let view = f.library.view();
        assert_eq!(view.songs.len(), 2);
        assert_eq!(
            titles_by_folder(&view),
            [("/m", 2, true), ("/m/a", 1, true)]
        );
    }

    #[test]
    fn removing_a_folder_keeps_songs_another_covers() {
        let f = Fixture::new();
        f.library.add_folder(Path::new("/m")).unwrap();
        f.library.add_folder(Path::new("/m/a")).unwrap();
        let covered = song("/m/a/x.mp3");
        store(&f.library, vec![covered.clone(), song("/m/y.mp3")]);
        f.library.remove_folder(song_id(Path::new("/m"))).unwrap();
        for library in [f.library.clone(), f.reopen()] {
            let view = library.view();
            assert_eq!(titles_by_folder(&view), [("/m/a", 1, true)]);
            assert_eq!(ids(&view), [covered.id]);
        }
        f.library.remove_folder(12345).unwrap();
        assert_eq!(f.library.view().folders.len(), 1);
    }

    #[test]
    fn adding_the_same_folder_twice_is_ok_and_lists_it_once() {
        let f = Fixture::new();
        f.library.add_folder(Path::new("/m")).unwrap();
        f.library.add_folder(Path::new("/m")).unwrap();
        f.library.add_folder(Path::new("/m/")).unwrap();
        assert_eq!(titles_by_folder(&f.reopen().view()), [("/m", 0, true)]);
    }

    #[test]
    fn a_folder_that_cannot_be_saved_is_not_added() {
        let f = Fixture::new();
        let error = f.library.add_folder(Path::new("music/mine")).unwrap_err();
        assert!(!error.to_string().contains("mine"), "{error}");
        assert!(f.library.view().folders.is_empty());

        fs::write(f.config.path().join("local"), b"a file in the way").unwrap();
        assert!(f.library.add_folder(Path::new("/m")).is_err());
        assert!(f.library.view().folders.is_empty());
    }

    #[test]
    fn a_song_in_a_sibling_with_the_same_prefix_is_not_covered() {
        let f = Fixture::new();
        f.library.add_folder(Path::new("/music")).unwrap();
        store(&f.library, vec![song("/music2/x.mp3")]);
        let view = f.library.view();
        assert_eq!(titles_by_folder(&view), [("/music", 0, true)]);
        assert!(view.songs.is_empty());
    }

    #[test]
    fn a_song_with_a_damaged_uri_is_in_no_folder() {
        let f = Fixture::new();
        f.library.add_folder(Path::new("/")).unwrap();
        let damaged = LocalSong {
            uri: "broken".into(),
            ..song("/m/a.mp3")
        };
        store(&f.library, vec![damaged.clone()]);
        assert!(f.library.view().songs.is_empty());
        assert!(!f.library.tracks(&[damaged.id])[0].stream_ready);
    }

    #[test]
    fn a_portal_folder_shows_only_its_name() {
        let f = Fixture::new();
        for path in [
            "/run/user/1000/doc/ab12cd/My Music",
            "/run/user/1000/doc/ab12cd",
            "/home/me/doc/Music",
        ] {
            f.library.add_folder(Path::new(path)).unwrap();
        }
        let view = f.library.view();
        let paths: Vec<_> = view.folders.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "My Music",
                "/run/user/1000/doc/ab12cd",
                "/home/me/doc/Music"
            ]
        );
    }

    #[test]
    fn songs_of_a_disconnected_folder_leave_view_but_stay_in_song_and_tracks() {
        let f = Fixture::new();
        f.library.add_folder(Path::new("/usb")).unwrap();
        f.library.add_folder(Path::new("/m")).unwrap();
        let away = album_song("/usb/a.mp3", "a", None);
        let here = song("/m/b.mp3");
        store(&f.library, vec![away.clone(), here.clone()]);

        let generation = f.library.begin_scan();
        let usb = song_id(Path::new("/usb"));
        let writer = f.library.scan_writer(generation).unwrap();
        writer.set_connected(usb, false);
        drop(writer);

        let view = f.library.view();
        assert_eq!(
            titles_by_folder(&view),
            [("/usb", 1, false), ("/m", 1, true)]
        );
        assert_eq!(ids(&view), [here.id]);
        assert!(view.albums.is_empty());
        assert_eq!(f.library.song(away.id), Some(away.clone()));
        let ready: Vec<_> = f
            .library
            .tracks(&[away.id, 7, here.id])
            .iter()
            .map(|t| (t.id, t.stream_ready))
            .collect();
        assert_eq!(ready, [(away.id, false), (here.id, true)]);
    }

    #[test]
    fn tracks_have_the_shape_of_the_frontend_type() {
        let f = Fixture::new();
        f.library.add_folder(Path::new("/m")).unwrap();
        let full = LocalSong {
            title: "Song".into(),
            main_artist: Some("One".into()),
            album_artist: Some("Owner".into()),
            track_number: Some(3),
            disc_number: Some(2),
            year: Some("2019".into()),
            isrc: Some("USRC17607839".into()),
            recording_mbid: Some("mbid".into()),
            cover: Some("0123456789abcdef".into()),
            tagged: true,
            ..album_song("/m/a.flac", "a", Some("One, Two"))
        };
        let bare = song("/m/b.flac");
        let covered = LocalSong {
            cover: Some("0123456789abcdef".into()),
            ..song("/m/c.flac")
        };
        let ids = [full.id, bare.id, covered.id];
        store(&f.library, vec![full, bare, covered]);
        let tracks = serde_json::to_value(f.library.tracks(&ids)).unwrap();
        assert_eq!(
            tracks[0],
            json!({
                "id": ids[0],
                "title": "Song",
                "duration": 60,
                "artist": { "id": 0, "name": "One, Two" },
                "album": {
                    "id": album_id("a"),
                    "title": "Album",
                    "cover": "local:0123456789abcdef",
                    "releaseDate": "2019",
                },
                "trackNumber": 3,
                "volumeNumber": 2,
                "isrc": "USRC17607839",
                "audioQuality": "LOCAL",
                "streamReady": true,
                "local": {
                    "format": "FLAC 24/96",
                    "tagged": true,
                    "mainArtist": "One",
                    "albumArtist": "Owner",
                    "recordingMbid": "mbid",
                },
            })
        );
        assert_eq!(
            tracks[1],
            json!({
                "id": ids[1],
                "title": "Title",
                "duration": 60,
                "artist": { "id": 0, "name": "Unknown artist" },
                "audioQuality": "LOCAL",
                "streamReady": true,
                "local": { "format": "FLAC 24/96", "tagged": false },
            })
        );
        // A song without an album still shows its picture; id 0 links to no album.
        assert_eq!(
            tracks[2]["album"],
            json!({ "id": 0, "title": "", "cover": "local:0123456789abcdef" })
        );
    }

    #[test]
    fn compilation_with_album_artist_is_one_album() {
        let f = Fixture::new();
        f.library.add_folder(Path::new("/m")).unwrap();
        let with_owner = |song: LocalSong| LocalSong {
            album_artist: Some("Soundtrack".into()),
            ..song
        };
        store(
            &f.library,
            vec![
                LocalSong {
                    track_number: Some(2),
                    cover: Some("2222222222222222".into()),
                    ..with_owner(album_song("/m/cd1/b.mp3", "a", Some("Two")))
                },
                LocalSong {
                    track_number: Some(1),
                    cover: Some("1111111111111111".into()),
                    year: Some("1999".into()),
                    ..with_owner(album_song("/m/cd2/a.mp3", "a", Some("One")))
                },
            ],
        );
        let view = serde_json::to_value(f.library.view()).unwrap();
        assert_eq!(
            view["albums"],
            json!([{
                "id": album_id("a"),
                "title": "Album",
                "artist": "Soundtrack",
                "cover": "local:1111111111111111",
                "year": "1999",
                "songCount": 2,
                "duration": 120,
            }])
        );
    }

    #[test]
    fn no_album_artist_groups_by_folder_and_shows_single_or_various_artists() {
        let f = Fixture::new();
        f.library.add_folder(Path::new("/m")).unwrap();
        store(
            &f.library,
            vec![
                album_song("/m/1/a.mp3", "1", Some("Solo")),
                album_song("/m/1/b.mp3", "1", Some("SOLO")),
                album_song("/m/1/c.mp3", "1", None),
                album_song("/m/2/a.mp3", "2", Some("One")),
                album_song("/m/2/b.mp3", "2", Some("Two")),
                album_song("/m/3/a.mp3", "3", None),
            ],
        );
        let view = f.library.view();
        let mut albums: Vec<_> = view
            .albums
            .iter()
            .map(|a| (a.artist.to_lowercase(), a.song_count))
            .collect();
        albums.sort();
        let expected = [("solo", 3), ("unknown artist", 1), ("various artists", 2)];
        assert_eq!(albums, expected.map(|(artist, n)| (artist.to_string(), n)));
    }

    #[test]
    fn guests_do_not_change_the_album_artist() {
        let shown = |artists: &[&str]| {
            let songs: Vec<_> = artists
                .iter()
                .enumerate()
                .map(|(i, artist)| album_song(&format!("/m/{i}.mp3"), "a", Some(artist)))
                .collect();
            shared_artist(&songs.iter().collect::<Vec<_>>()).to_string()
        };
        for guest in [
            "A, B",
            "A feat. B",
            "A feat B",
            "A ft. B",
            "A ft B",
            "A featuring B",
            "a FEAT. B",
        ] {
            assert_eq!(shown(&["A", guest]), "A", "{guest}");
            assert_eq!(shown(&[guest, "A", "A, C"]), "A", "{guest}");
        }
        for artists in [
            &["Queen", "Queen Latifah"][..],
            &["A, B", "A, C"],
            &["A", "A, B", "C"],
            &["A", "B, A"],
        ] {
            assert_eq!(shown(artists), VARIOUS_ARTISTS, "{artists:?}");
        }
    }

    #[test]
    fn songs_without_album_are_in_no_album() {
        let f = Fixture::new();
        f.library.add_folder(Path::new("/m")).unwrap();
        store(&f.library, vec![song("/m/a.mp3")]);
        let view = f.library.view();
        assert_eq!(view.songs.len(), 1);
        assert!(view.albums.is_empty());
    }

    #[test]
    fn cover_reference_must_be_known() {
        let f = Fixture::new();
        let (known, unknown) = (a_cover(1), a_cover(2));
        let writer = f.library.writer();
        writer.save_cover(&known).unwrap();
        writer.save_cover(&unknown).unwrap();
        drop(writer);
        let with_cover = LocalSong {
            cover: Some(known.key.clone()),
            ..song("/m/a.mp3")
        };
        let without = song("/m/b.mp3");
        store(&f.library, vec![with_cover.clone(), without.clone()]);
        fs::write(f.config.path().join("x-320.jpg"), b"secret").unwrap();

        let bytes = |reference: &str| f.library.cover_bytes(reference);
        let key = &known.key;
        assert_eq!(bytes(&format!("local:{key}/320")), Some(known.small));
        assert_eq!(bytes(&format!("local:{key}/1280")), Some(known.large));
        assert_eq!(bytes(&format!("local:{key}/640")), None);
        assert_eq!(bytes(&format!("local:{}/320", unknown.key)), None);
        assert_eq!(bytes("local:../../x/320"), None);
        assert_eq!(bytes("local:abc"), None);

        let uri = f.library.cover_file_uri(with_cover.id).unwrap();
        let (path, _) = gst::glib::filename_from_uri(&uri).unwrap();
        assert_eq!(path, f.file(&format!("covers/{key}-320.jpg")));
        assert_eq!(f.library.cover_file_uri(without.id), None);
        assert_eq!(f.library.cover_file_uri(7), None);
        fs::remove_file(path).unwrap();
        assert_eq!(f.library.cover_file_uri(with_cover.id), None);
    }

    #[test]
    fn covers_no_song_uses_are_removed() {
        let f = Fixture::new();
        let (used, unused) = (a_cover(1), a_cover(2));
        let writer = f.library.writer();
        writer.save_cover(&used).unwrap();
        writer.save_cover(&unused).unwrap();
        drop(writer);
        let with_cover = LocalSong {
            cover: Some(used.key.clone()),
            ..song("/m/a.mp3")
        };
        store(&f.library, vec![with_cover]);
        f.library.writer().remove_unused_covers();
        assert!(f.file(&format!("covers/{}-320.jpg", used.key)).exists());
        assert_eq!(fs::read_dir(f.file("covers")).unwrap().count(), 2);
    }

    #[test]
    fn clear_removes_everything_in_the_local_dir_and_nothing_else() {
        let f = Fixture::new();
        f.library.clear().unwrap();

        let music = f.config.path().join("music");
        fs::create_dir(&music).unwrap();
        fs::write(music.join("a.mp3"), b"music").unwrap();
        fs::write(f.config.path().join("settings.json"), b"{}").unwrap();
        f.library.add_folder(&music).unwrap();
        store(&f.library, vec![song(music.join("a.mp3"))]);
        f.library.writer().save_cover(&a_cover(1)).unwrap();
        fs::write(f.file("folders.json.corrupt"), b"old").unwrap();
        std::os::unix::fs::symlink(&music, f.file("link")).unwrap();

        f.library.clear().unwrap();
        for library in [f.library.clone(), f.reopen()] {
            let view = library.view();
            assert!(view.folders.is_empty() && view.songs.is_empty());
        }
        assert_eq!(fs::read_dir(f.file("")).unwrap().count(), 0);
        assert_eq!(fs::read(music.join("a.mp3")).unwrap(), b"music");
        assert!(f.config.path().join("settings.json").exists());

        f.library.add_folder(&music).unwrap();
        assert_eq!(f.reopen().view().folders.len(), 1);
    }

    #[test]
    fn clear_reports_a_file_it_could_not_delete() {
        let f = Fixture::new();
        f.library.add_folder(Path::new("/m")).unwrap();
        store(&f.library, vec![song("/m/a.mp3")]);
        f.library.writer().save_cover(&a_cover(1)).unwrap();
        let covers = f.file("covers");
        let allow = |mode| fs::set_permissions(&covers, fs::Permissions::from_mode(mode)).unwrap();
        allow(0o555);
        if fs::write(covers.join("probe"), b"").is_ok() {
            eprintln!("skipped: running as root");
            return;
        }
        let result = f.library.clear();
        allow(0o755);
        assert!(result.is_err());
        assert!(!f.file("folders.json").exists() && !f.file("index.json").exists());
        assert!(f.library.view().folders.is_empty());
    }

    #[test]
    fn a_scan_cannot_write_after_clear_or_a_newer_scan() {
        let f = Fixture::new();
        let first = f.library.begin_scan();
        assert!(f.library.is_current(first));
        let second = f.library.begin_scan();
        assert!(!f.library.is_current(first));
        assert!(f.library.scan_writer(first).is_none());
        assert!(f.library.scan_writer(second).is_some());
        assert!(f.library.view().scanning);

        f.library.clear().unwrap();
        assert!(f.library.scan_writer(second).is_none());
        assert!(!f.library.view().scanning);
        assert!(f.library.scan_writer(f.library.begin_scan()).is_some());
    }

    #[test]
    fn clear_also_ends_a_scan_that_started_while_it_waited() {
        let f = Fixture::new();
        let writer = f.library.writer();
        let before = f.library.generation.load(Ordering::SeqCst);
        let clearing = std::thread::spawn({
            let library = f.library.clone();
            move || library.clear().unwrap()
        });
        while f.library.generation.load(Ordering::SeqCst) == before {
            std::thread::yield_now();
        }
        let late = f.library.next_generation();
        assert!(f.library.is_current(late));
        drop(writer);
        clearing.join().unwrap();
        assert!(f.library.scan_writer(late).is_none());
    }

    #[test]
    fn reading_does_not_wait_for_the_disk() {
        let f = Fixture::new();
        f.library.add_folder(Path::new("/m")).unwrap();
        let a = song("/m/a.mp3");
        store(&f.library, vec![a.clone()]);
        let _busy = f.library.writer();
        assert!(f.library.song(a.id).is_some());
        assert_eq!(f.library.tracks(&[a.id]).len(), 1);
        assert_eq!(f.library.view().songs.len(), 1);
    }
}
