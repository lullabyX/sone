use super::covers::{cover_key, Cover};
use super::library::{IndexedSong, LocalLibrary, Songs, State, Writer};
use super::song_id;
use super::tags::{mtime_ms, read_song, LocalSong, EXTENSIONS, MAX_PICTURE_BYTES};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use walkdir::WalkDir;

const MAX_THREADS: usize = 4;
/// Best first.
const COVER_NAMES: [&str; 3] = ["cover", "folder", "front"];
const COVER_EXTENSIONS: [&str; 3] = ["jpg", "jpeg", "png"];

pub enum ScanEvent {
    /// Unchanged songs count as read.
    Progress {
        read: usize,
        found: usize,
    },
    /// Part of the results can be shown.
    Changed,
    Done,
}

type ReadSong<'a> = dyn Fn(&Path) -> Option<(LocalSong, Option<Vec<u8>>)> + Sync + 'a;

/// What tests replace.
struct Options<'a> {
    read_song: &'a ReadSong<'a>,
    /// How long a scan may take before it reports that it runs. Quick ones never do, as the page
    /// would only flicker.
    notice_after: Duration,
    progress_every: Duration,
    commit_every: Duration,
}

impl LocalLibrary {
    /// Brings the library up to date with its folders; blocks until that is done. Ends early,
    /// without `Done`, when `clear` or a newer scan replaces it. No lock is held during `notify`.
    pub fn scan(&self, notify: &(dyn Fn(ScanEvent) + Sync)) {
        let options = Options {
            read_song: &read_song,
            notice_after: Duration::from_millis(250),
            progress_every: Duration::from_millis(250),
            commit_every: Duration::from_secs(5),
        };
        self.scan_with(&options, notify);
    }

    fn scan_with(&self, options: &Options, notify: &(dyn Fn(ScanEvent) + Sync)) {
        let scan = Scan {
            library: self,
            generation: self.begin_scan(),
            options,
            notify,
            covers: Mutex::default(),
            reported: AtomicBool::new(false),
        };
        // Whatever happens, the library must not stay marked as scanning.
        if catch_unwind(AssertUnwindSafe(|| scan.run_with_notice())).is_err() {
            log::error!("The local scan stopped on an internal error");
        }
        let Some(writer) = scan.writer() else {
            return;
        };
        writer.set_scanning(false);
        drop(writer);
        notify(ScanEvent::Done);
    }
}

struct Scan<'a> {
    library: &'a LocalLibrary,
    generation: u64,
    options: &'a Options<'a>,
    notify: &'a (dyn Fn(ScanEvent) + Sync),
    /// Whether each picture key met so far is a usable cover.
    covers: Mutex<HashMap<String, Arc<OnceLock<bool>>>>,
    /// Whether anything has been sent to `notify`.
    reported: AtomicBool,
}

type SongsById = BTreeMap<u64, Arc<IndexedSong>>;

/// Work for the reader threads.
struct Job {
    path: PathBuf,
    known: Option<Arc<IndexedSong>>,
    /// The known song is up to date, but the image in its folder is not the one it used.
    only_cover: bool,
}

/// Every step returns `None` once the scan has been replaced.
impl Scan<'_> {
    /// Reports that it runs if it isn't done soon. From a thread of its own, because a drive that
    /// is slow to answer holds up the scan before it has anything to report.
    fn run_with_notice(&self) -> Option<()> {
        let (running, done) = mpsc::channel::<()>();
        thread::scope(|scope| {
            scope.spawn(move || {
                let waited = done.recv_timeout(self.options.notice_after);
                if waited == Err(RecvTimeoutError::Timeout) && !self.reported.load(Ordering::SeqCst)
                {
                    self.notify(ScanEvent::Progress { read: 0, found: 0 });
                }
            });
            let result = self.run();
            drop(running);
            result
        })
    }

    fn run(&self) -> Option<()> {
        let state = self.library.state();
        let mut progress = Throttle::new(self.options.progress_every);
        let mut commit = Throttle::new(self.options.commit_every);

        let walk = self.walk(&state, &mut progress)?;
        let writer = self.writer()?;
        for folder in &walk.folders {
            writer.set_connected(folder.id, folder.connected);
        }
        drop(writer);

        let mut songs: SongsById = state
            .songs
            .iter()
            .filter(|known| walk.keeps(known))
            .map(|known| (known.song.id, known.clone()))
            .collect();
        let jobs = self.jobs(&state, &walk);
        let found = walk.files.len();
        let mut read = found - jobs.len();
        let mut unreadable = 0;
        self.process(&jobs, &walk, |id, song| {
            match song {
                Some(song) => songs.insert(id, song),
                None => {
                    unreadable += 1;
                    songs.remove(&id)
                }
            };
            read += 1;
            if progress.is_due() {
                self.notify(ScanEvent::Progress { read, found })?;
            }
            if commit.is_due() {
                let songs = songs.values().cloned().collect();
                self.writer()?.set_songs(songs);
                self.notify(ScanEvent::Changed)?;
            }
            Some(())
        })?;

        log::info!(
            "Local scan: {found} files found, {} read, {unreadable} not playable, {} songs",
            jobs.len(),
            songs.len(),
        );
        self.finish(songs.into_values().collect())
    }

    fn finish(&self, songs: Songs) -> Option<()> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let writer = self.writer()?;
        writer.set_songs(songs);
        writer.set_last_scan(now.map_or(0, |time| time.as_secs() as i64));
        if let Err(e) = writer.save_index() {
            log::warn!("Could not save the local song index: {e}");
        }
        writer.remove_unused_covers();
        Some(())
    }

    fn writer(&self) -> Option<Writer<'_>> {
        self.library.scan_writer(self.generation)
    }

    fn check_current(&self) -> Option<()> {
        self.library.is_current(self.generation).then_some(())
    }

    fn notify(&self, event: ScanEvent) -> Option<()> {
        self.check_current()?;
        self.reported.store(true, Ordering::SeqCst);
        (self.notify)(event);
        self.check_current()
    }

    fn walk(&self, state: &State, progress: &mut Throttle) -> Option<Walk> {
        let mut walk = Walk::default();
        for folder in state.folders.iter() {
            let root = &folder.path;
            let real_root = fs::canonicalize(root).unwrap_or_else(|_| root.clone());
            let mut is_open = true;
            let mut is_empty = true;
            let mut entries = WalkDir::new(root).follow_links(true).into_iter();
            while let Some(entry) = entries.next() {
                self.check_current()?;
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(e) => {
                        let is_root = e.depth() == 0;
                        is_open &= !is_root;
                        is_empty &= e.path().is_none_or(is_hidden);
                        if let Some(io) = e.io_error() {
                            walk.count_error(io.kind());
                            // A root that doesn't open is disconnected, which `keeps` handles.
                            if !is_root {
                                // Without a path, a folder's listing failed partway.
                                walk.unreadable.insert(e.path().unwrap_or(root).into());
                            }
                        }
                        continue;
                    }
                };
                if entry.depth() == 0 {
                    is_open = entry.file_type().is_dir();
                    continue;
                }
                if is_hidden(entry.path()) {
                    if entry.file_type().is_dir() {
                        entries.skip_current_dir();
                    }
                    continue;
                }
                is_empty = false;
                if entry.path_is_symlink()
                    && entry.file_type().is_dir()
                    && leads_out_of(&real_root, entry.path())
                {
                    entries.skip_current_dir();
                    continue;
                }
                if entry.file_type().is_file() {
                    let is_new_song = walk.add_file(&entry);
                    if is_new_song && progress.is_due() {
                        let found = walk.files.len();
                        self.notify(ScanEvent::Progress { read: 0, found })?;
                    }
                }
            }
            // Not songs of a hidden folder inside, which this walk skips.
            let is_listed = |song: &Path| {
                song.strip_prefix(root)
                    .is_ok_and(|rest| !rest.iter().any(|part| is_hidden(Path::new(part))))
            };
            let has_songs = || state.songs.iter().any(|s| is_listed(&s.path));
            walk.folders.push(WalkedFolder {
                id: folder.id,
                path: root.clone(),
                connected: is_open && !(is_empty && has_songs()),
            });
        }
        for (kind, count) in &walk.errors {
            log::warn!("Local scan: {count} files or folders could not be opened: {kind}");
        }
        Some(walk)
    }

    fn jobs(&self, state: &State, walk: &Walk) -> Vec<Job> {
        let mut saved_covers: HashMap<&str, bool> = HashMap::new();
        let mut has_saved_cover = |key| {
            *saved_covers
                .entry(key)
                .or_insert_with(|| self.library.has_cover(key))
        };
        let mut jobs = Vec::new();
        for file in &walk.files {
            let known = state.songs.get(file.id).filter(|s| s.path == file.path);
            let unchanged =
                known.filter(|s| s.song.size == file.size && s.song.mtime_ms == file.mtime_ms);
            let only_cover = match unchanged.map(|s| (&s.song.cover, s.song.cover_image)) {
                None => false,
                Some((Some(key), _)) if !has_saved_cover(key) => false,
                Some((Some(_), None)) => continue,
                Some((_, used)) => {
                    if walk.image_beside(&file.path).map(|image| image.stamp) == used {
                        continue;
                    }
                    true
                }
            };
            jobs.push(Job {
                path: file.path.clone(),
                known: known.cloned(),
                only_cover,
            });
        }
        jobs
    }

    /// Calls `done` on this thread with each song id and what is now indexed under it.
    fn process(
        &self,
        jobs: &[Job],
        walk: &Walk,
        mut done: impl FnMut(u64, Option<Arc<IndexedSong>>) -> Option<()>,
    ) -> Option<()> {
        let cores = thread::available_parallelism().map_or(1, |n| n.get());
        let threads = (cores / 2).clamp(1, MAX_THREADS).min(jobs.len());
        let next = AtomicUsize::new(0);
        let (sender, results) = mpsc::channel();
        thread::scope(|scope| {
            for _ in 0..threads {
                let (sender, next) = (sender.clone(), &next);
                scope.spawn(move || {
                    while self.check_current().is_some() {
                        let Some(job) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) else {
                            break;
                        };
                        let song = catch_unwind(AssertUnwindSafe(|| self.read(job, walk)));
                        let result = (song_id(&job.path), song.unwrap_or(None));
                        if sender.send(result).is_err() {
                            break;
                        }
                    }
                });
            }
            drop(sender);
            results
                .into_iter()
                .try_for_each(|(id, song)| done(id, song))
        })?;
        self.check_current()
    }

    fn read(&self, job: &Job, walk: &Walk) -> Option<Arc<IndexedSong>> {
        if let (true, Some(known)) = (job.only_cover, &job.known) {
            let mut song = known.song.clone();
            (song.cover, song.cover_image) = self.folder_cover(job, walk).unzip();
            return Some(Arc::new(song.into()));
        }
        let Some((mut song, picture)) = (self.options.read_song)(&job.path) else {
            return job.known.clone().filter(|_| is_out_of_reach(&job.path));
        };
        song.cover = picture.and_then(|image| self.cover(&image));
        if song.cover.is_none() {
            (song.cover, song.cover_image) = self.folder_cover(job, walk).unzip();
        }
        Some(Arc::new(song.into()))
    }

    /// Cover key and image stamp from the song's folder. Keeps the ones it had from there while
    /// the folder or its image can't be read.
    fn folder_cover(&self, job: &Job, walk: &Walk) -> Option<(String, u64)> {
        let known = || {
            let song = &job.known.as_ref()?.song;
            song.cover.clone().zip(song.cover_image)
        };
        if walk.may_miss_images_beside(&job.path) {
            return known();
        }
        let image = walk.image_beside(&job.path)?;
        // Read once for all songs beside it.
        let cover = image.cover.get_or_init(|| {
            let bytes = read_image(&image.path).ok()?;
            Some(bytes.and_then(|bytes| self.cover(&bytes)))
        });
        match cover {
            Some(key) => key.clone().map(|key| (key, image.stamp)),
            None => known(),
        }
    }

    /// The key of a picture, saved first if it is new. Threads that meet the same picture at the
    /// same time wait for one of them to decode it.
    fn cover(&self, image: &[u8]) -> Option<String> {
        let key = cover_key(image);
        let is_usable = self
            .covers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(key.clone())
            .or_default()
            .clone();
        is_usable
            .get_or_init(|| self.library.has_cover(&key) || self.save_cover(image))
            .then_some(key)
    }

    /// False if the image doesn't decode. One that can't be saved still counts: the next scan
    /// notices the missing file and tries again.
    fn save_cover(&self, image: &[u8]) -> bool {
        let Some(cover) = Cover::from_image(image) else {
            return false;
        };
        if let Some(Err(e)) = self.writer().map(|writer| writer.save_cover(&cover)) {
            log::warn!("Could not save a local cover: {e}");
        }
        true
    }
}

/// What is in the folders right now.
#[derive(Default)]
struct Walk {
    folders: Vec<WalkedFolder>,
    files: Vec<FoundFile>,
    ids: HashSet<u64>,
    /// By the folder they are in.
    images: HashMap<PathBuf, FolderImage>,
    /// Nothing is known about what is at or below these.
    unreadable: HashSet<PathBuf>,
    errors: HashMap<io::ErrorKind, usize>,
}

struct WalkedFolder {
    id: u64,
    path: PathBuf,
    connected: bool,
}

struct FoundFile {
    id: u64,
    path: PathBuf,
    size: u64,
    mtime_ms: i64,
}

struct FolderImage {
    /// Position in `COVER_NAMES`, then in `COVER_EXTENSIONS`.
    rank: (usize, usize),
    path: PathBuf,
    /// Changes with the image's path, size or time.
    stamp: u64,
    /// `None` if the image can't be read, `Some(None)` if it is no usable cover.
    cover: OnceLock<Option<Option<String>>>,
}

impl Walk {
    fn count_error(&mut self, kind: io::ErrorKind) {
        *self.errors.entry(kind).or_default() += 1;
    }

    /// True for a song that no overlapping folder has listed yet.
    fn add_file(&mut self, entry: &walkdir::DirEntry) -> bool {
        let path = entry.path();
        let image_rank = image_rank(path);
        let is_song = position(path.extension(), &EXTENSIONS).is_some();
        if !is_song && image_rank.is_none() {
            return false;
        }
        let meta = match entry.metadata() {
            Ok(meta) => meta,
            Err(e) => {
                let kind = e.io_error().map_or(io::ErrorKind::Other, io::Error::kind);
                self.count_error(kind);
                self.unreadable.insert(path.into());
                return false;
            }
        };
        if let Some(rank) = image_rank {
            self.add_image(path, rank, image_stamp(path, &meta));
        }
        if !is_song {
            return false;
        }
        let id = song_id(path);
        let is_new = self.ids.insert(id);
        if is_new {
            self.files.push(FoundFile {
                id,
                path: path.into(),
                size: meta.len(),
                mtime_ms: mtime_ms(&meta),
            });
        }
        is_new
    }

    fn add_image(&mut self, path: &Path, rank: (usize, usize), stamp: u64) {
        let folder = path.parent().unwrap_or(path);
        let is_better = |known: &FolderImage| (rank, path) < (known.rank, &known.path);
        if self.images.get(folder).is_none_or(is_better) {
            let image = FolderImage {
                rank,
                path: path.into(),
                stamp,
                cover: OnceLock::new(),
            };
            self.images.insert(folder.into(), image);
        }
    }

    fn image_beside(&self, song: &Path) -> Option<&FolderImage> {
        self.images.get(song.parent()?)
    }

    fn may_miss_images_beside(&self, song: &Path) -> bool {
        let is_beside = |path: &PathBuf| path.parent() == song.parent();
        self.is_unreadable(song)
            || self
                .unreadable
                .iter()
                .any(|path| is_beside(path) && image_rank(path).is_some())
    }

    fn is_unreadable(&self, path: &Path) -> bool {
        path.ancestors().any(|p| self.unreadable.contains(p))
    }

    /// Whether a known song stays, at least until it has been read again. One that wasn't found
    /// stays only if the scan could not look for it.
    fn keeps(&self, known: &IndexedSong) -> bool {
        let is_covered = |connected| {
            self.folders
                .iter()
                .any(|f| f.connected == connected && known.path.starts_with(&f.path))
        };
        self.ids.contains(&known.song.id)
            || self.is_unreadable(&known.path)
            || (is_covered(false) && !is_covered(true))
    }
}

/// Not broken, only unreadable right now, such as on a drive that was just unplugged.
fn is_out_of_reach(path: &Path) -> bool {
    let read = |file: File| file.take(16).read_to_end(&mut Vec::new());
    File::open(path).and_then(read).is_err()
}

fn image_stamp(path: &Path, meta: &fs::Metadata) -> u64 {
    let digest = Sha256::new()
        .chain_update(meta.len().to_le_bytes())
        .chain_update(mtime_ms(meta).to_le_bytes())
        .chain_update(path.as_os_str().as_bytes())
        .finalize();
    let mut first = [0; 8];
    first.copy_from_slice(&digest[..8]);
    u64::from_le_bytes(first)
}

/// `None` if it is too large or no longer a file. The limit is on what is read, because the
/// image can change at any time.
fn read_image(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let file = File::open(path)?;
    if !file.metadata()?.is_file() {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    file.take(MAX_PICTURE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    Ok((bytes.len() <= MAX_PICTURE_BYTES).then_some(bytes))
}

/// Whether a link inside `root` (a real path) leads to `root` itself or a folder around it, and so
/// to everything beside it. Wine's "z:" is a link to "/".
fn leads_out_of(root: &Path, link: &Path) -> bool {
    fs::canonicalize(link).is_ok_and(|target| root.starts_with(target))
}

fn is_hidden(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.as_bytes().starts_with(b"."))
}

fn image_rank(path: &Path) -> Option<(usize, usize)> {
    Some((
        position(path.file_stem(), &COVER_NAMES)?,
        position(path.extension(), &COVER_EXTENSIONS)?,
    ))
}

/// In any letter case.
fn position(name: Option<&OsStr>, names: &[&str]) -> Option<usize> {
    let name = name?;
    names.iter().position(|n| name.eq_ignore_ascii_case(n))
}

struct Throttle {
    every: Duration,
    last: Instant,
}

impl Throttle {
    fn new(every: Duration) -> Self {
        Self {
            every,
            last: Instant::now(),
        }
    }

    fn is_due(&mut self) -> bool {
        let is_due = self.last.elapsed() >= self.every;
        if is_due {
            self.last = Instant::now();
        }
        is_due
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lofty::config::WriteOptions;
    use lofty::picture::{MimeType, Picture, PictureType};
    use lofty::tag::{Tag, TagExt, TagType};
    use std::fs;
    use std::os::unix::fs::{symlink, PermissionsExt};
    use tempfile::TempDir;

    struct Fixture {
        temp: TempDir,
        library: Arc<LocalLibrary>,
        /// Paths handed to the tag reader, in no fixed order.
        reads: Mutex<Vec<PathBuf>>,
    }

    impl Fixture {
        /// A library with the still empty folder "music" added.
        fn new() -> Self {
            let temp = tempfile::tempdir().unwrap();
            let library = LocalLibrary::open(temp.path().join("local"));
            let f = Self {
                temp,
                library,
                reads: Mutex::default(),
            };
            fs::create_dir(f.path("")).unwrap();
            f.library.add_folder(&f.path("")).unwrap();
            f
        }

        fn path(&self, name: &str) -> PathBuf {
            self.temp.path().join("music").join(name)
        }

        fn wav(&self, name: &str) -> PathBuf {
            self.wav_with_samples(name, 4)
        }

        fn wav_with_samples(&self, name: &str, samples: u32) -> PathBuf {
            let path = self.path(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, silent_wav(samples)).unwrap();
            path
        }

        fn scan(&self) {
            self.scan_with(&read_song, &|_| {});
        }

        /// Reports every step instead of a few per second.
        fn scan_with(&self, read: &ReadSong, notify: &(dyn Fn(ScanEvent) + Sync)) {
            let read_song = |path: &Path| {
                self.reads.lock().unwrap().push(path.into());
                read(path)
            };
            let options = Options {
                read_song: &read_song,
                notice_after: Duration::MAX,
                progress_every: Duration::ZERO,
                commit_every: Duration::ZERO,
            };
            self.library.scan_with(&options, notify);
        }

        fn take_reads(&self) -> Vec<PathBuf> {
            let mut reads = std::mem::take(&mut *self.reads.lock().unwrap());
            reads.sort();
            reads
        }

        /// Names of the indexed songs, relative to "music".
        fn indexed(&self) -> Vec<String> {
            let root = self.path("");
            let state = self.library.state();
            let mut names: Vec<_> = state
                .songs
                .iter()
                .map(|s| s.path.strip_prefix(&root).unwrap_or(&s.path))
                .map(|path| path.to_str().unwrap().to_string())
                .collect();
            names.sort();
            names
        }

        fn cover(&self, name: &str) -> Option<String> {
            self.library.song(song_id(&self.path(name))).unwrap().cover
        }

        fn connected(&self) -> Vec<bool> {
            let view = self.library.view();
            view.folders.iter().map(|folder| folder.connected).collect()
        }

        fn saved_files(&self) -> usize {
            fs::read_dir(self.temp.path().join("local")).map_or(0, |entries| entries.count())
        }
    }

    fn silent_wav(samples: u32) -> Vec<u8> {
        let data = samples * 2;
        let mut bytes = Vec::new();
        bytes.extend(b"RIFF");
        bytes.extend((36 + data).to_le_bytes());
        bytes.extend(b"WAVEfmt ");
        bytes.extend(16u32.to_le_bytes());
        bytes.extend(1u16.to_le_bytes());
        bytes.extend(1u16.to_le_bytes());
        bytes.extend(44_100u32.to_le_bytes());
        bytes.extend((44_100u32 * 2).to_le_bytes());
        bytes.extend(2u16.to_le_bytes());
        bytes.extend(16u16.to_le_bytes());
        bytes.extend(b"data");
        bytes.extend(data.to_le_bytes());
        bytes.resize(bytes.len() + data as usize, 0);
        bytes
    }

    fn png(shade: u8) -> Vec<u8> {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(8, 8, image::Rgb([shade, 0, 0]))
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        png.into_inner()
    }

    fn embed(path: &Path, image: Vec<u8>) {
        let mut tag = Tag::new(TagType::Id3v2);
        tag.push_picture(
            Picture::unchecked(image)
                .pic_type(PictureType::CoverFront)
                .mime_type(MimeType::Png)
                .build(),
        );
        tag.save_to_path(path, WriteOptions::default()).unwrap();
    }

    fn key(image: &[u8]) -> Option<String> {
        Some(cover_key(image))
    }

    #[test]
    fn finds_nested_files_with_any_letter_case() {
        let f = Fixture::new();
        for name in [
            "A.MP3",
            "b.Flac",
            "sub/deep/c.wav",
            "d.txt",
            "e.aiff",
            "mp3",
        ] {
            f.wav(name);
        }
        f.scan();
        assert_eq!(f.indexed(), ["A.MP3", "b.Flac", "sub/deep/c.wav"]);
        assert!(f.library.view().last_scan.is_some());
        assert_eq!(f.library.view().songs.len(), 3);
        let reopened = LocalLibrary::open(f.temp.path().join("local"));
        assert_eq!(reopened.view().songs.len(), 3);
    }

    #[test]
    fn skips_dotfiles() {
        let f = Fixture::new();
        for name in ["._a.mp3", ".hidden/a.wav", "sub/.b.wav", "b.wav"] {
            f.wav(name);
        }
        let added = f.path(".hidden");
        f.scan();
        assert_eq!(f.indexed(), ["b.wav"]);

        // A hidden folder the user picked is scanned.
        f.library.add_folder(&added).unwrap();
        f.scan();
        assert_eq!(f.indexed(), [".hidden/a.wav", "b.wav"]);
    }

    #[test]
    fn unchanged_files_are_not_read_again() {
        let f = Fixture::new();
        f.wav("a.wav");
        f.wav("sub/b.wav");
        f.scan();
        assert_eq!(f.take_reads().len(), 2);
        f.scan();
        assert!(f.take_reads().is_empty());
        assert_eq!(f.indexed(), ["a.wav", "sub/b.wav"]);
    }

    #[test]
    fn changed_size_or_mtime_is_read_again() {
        let f = Fixture::new();
        let size = f.wav("size.wav");
        let mtime = f.wav("mtime.wav");
        f.wav("same.wav");
        f.scan();
        f.take_reads();

        let before = fs::metadata(&size).unwrap().modified().unwrap();
        f.wav_with_samples("size.wav", 9);
        let set_time = |path, time| {
            fs::File::options()
                .write(true)
                .open(path)?
                .set_modified(time)
        };
        set_time(&size, before).unwrap();
        set_time(&mtime, before + Duration::from_secs(5)).unwrap();
        f.scan();
        assert_eq!(f.take_reads(), [mtime, size]);
        f.scan();
        assert!(f.take_reads().is_empty());
    }

    #[test]
    fn a_deleted_file_leaves_the_index() {
        let f = Fixture::new();
        let gone = f.wav("sub/a.wav");
        f.wav("b.wav");
        f.scan();
        fs::remove_file(gone).unwrap();
        f.scan();
        assert_eq!(f.indexed(), ["b.wav"]);
    }

    #[test]
    fn songs_of_a_removed_folder_leave_the_index() {
        let f = Fixture::new();
        f.wav("a/x.wav");
        f.wav("y.wav");
        f.library.add_folder(&f.path("a")).unwrap();
        f.scan();
        assert_eq!(f.take_reads().len(), 2, "an overlap is read once");
        f.library
            .remove_folder(f.library.view().folders[0].id)
            .unwrap();
        f.scan();
        assert_eq!(f.indexed(), ["a/x.wav"]);
    }

    #[test]
    fn a_missing_root_or_an_empty_one_with_known_songs_is_disconnected_and_keeps_songs() {
        let f = Fixture::new();
        f.scan();
        assert_eq!(f.connected(), [true], "empty without known songs");
        f.wav("a.wav");
        f.scan();
        let away = f.temp.path().join("away");
        let changed = || {
            f.scan();
            (f.connected()[0], f.library.view().songs.len(), f.indexed())
        };

        fs::rename(f.path(""), &away).unwrap();
        assert_eq!(changed(), (false, 0, vec!["a.wav".into()]), "missing");
        fs::create_dir(f.path("")).unwrap();
        assert_eq!(changed(), (false, 0, vec!["a.wav".into()]), "empty");
        fs::remove_dir(f.path("")).unwrap();
        let root = f.temp.path().join("music");
        fs::write(&root, b"").unwrap();
        assert_eq!(changed(), (false, 0, vec!["a.wav".into()]), "a file");
        fs::remove_file(root).unwrap();
        fs::rename(&away, f.path("")).unwrap();
        f.take_reads();
        assert_eq!(changed(), (true, 1, vec!["a.wav".into()]), "back");
        assert!(f.take_reads().is_empty());
    }

    #[test]
    fn a_disconnected_folder_inside_a_connected_one_shows_no_missing_songs() {
        for is_missing in [false, true] {
            let f = Fixture::new();
            f.wav("usb/a.wav");
            f.wav("b.wav");
            f.library.add_folder(&f.path("usb")).unwrap();
            f.scan();
            fs::remove_dir_all(f.path("usb")).unwrap();
            if !is_missing {
                fs::create_dir(f.path("usb")).unwrap();
            }
            f.scan();
            assert_eq!(f.connected(), [true, false], "missing: {is_missing}");
            assert_eq!(f.indexed(), ["b.wav"], "missing: {is_missing}");
        }
    }

    #[test]
    fn a_locked_folder_inside_a_connected_one_keeps_its_songs() {
        let f = Fixture::new();
        f.wav("usb/a.wav");
        f.wav("b.wav");
        f.library.add_folder(&f.path("usb")).unwrap();
        f.scan();
        let lock = |mode| {
            fs::set_permissions(f.path("usb"), fs::Permissions::from_mode(mode)).unwrap();
        };
        lock(0o000);
        let is_root = fs::read_dir(f.path("usb")).is_ok();
        f.scan();
        lock(0o755);
        if !is_root {
            assert_eq!(f.indexed(), ["b.wav", "usb/a.wav"]);
        }
    }

    /// walkdir reports a listing that fails partway without a path, and the root is then
    /// marked unreadable.
    #[test]
    fn a_folder_that_was_listed_only_partly_keeps_its_songs() {
        let f = Fixture::new();
        let path = f.wav("usb/a.wav");
        let song = IndexedSong::from(read_song(&path).unwrap().0);
        let folder = |name, connected| WalkedFolder {
            id: 0,
            path: f.path(name),
            connected,
        };
        for folders in [
            vec![folder("usb", true)],
            vec![folder("usb", false)],
            vec![folder("", true), folder("usb", true)],
            vec![folder("", true), folder("usb", false)],
        ] {
            let mut walk = Walk {
                folders,
                ..Walk::default()
            };
            walk.unreadable.insert(f.path("usb"));
            assert!(walk.keeps(&song));
        }
    }

    #[test]
    fn a_root_with_only_dotfiles_counts_as_empty() {
        let f = Fixture::new();
        let song = f.wav("a.wav");
        f.wav(".directory");
        f.wav(".Trash/b.wav");
        symlink("nowhere", f.path(".link")).unwrap();
        f.scan();
        assert_eq!(f.connected(), [true]);
        fs::remove_file(song).unwrap();
        f.scan();
        assert_eq!(f.connected(), [false]);
        assert_eq!(f.indexed(), ["a.wav"]);
    }

    #[test]
    fn songs_of_an_added_hidden_folder_do_not_disconnect_the_one_around_it() {
        let f = Fixture::new();
        f.wav(".hidden/a.wav");
        f.library.add_folder(&f.path(".hidden")).unwrap();
        f.scan();
        f.scan();
        assert_eq!(f.connected(), [true, true]);
        assert_eq!(f.indexed(), [".hidden/a.wav"]);
    }

    #[test]
    fn a_file_that_opens_but_cannot_be_read_is_out_of_reach() {
        let f = Fixture::new();
        fs::write(f.path("empty.mp3"), b"").unwrap();
        assert!(!is_out_of_reach(&f.path("empty.mp3")));
        assert!(!is_out_of_reach(&f.wav("a.wav")));
        assert!(is_out_of_reach(&f.path("missing.mp3")));
        // A directory opens too, and reading it is an error.
        assert!(is_out_of_reach(&f.path("")));
    }

    #[test]
    fn unreadable_subfolder_keeps_its_songs() {
        let f = Fixture::new();
        f.wav("locked/a.wav");
        let gone = f.wav("b.wav");
        f.wav("c.wav");
        f.scan();
        let lock =
            |mode| fs::set_permissions(f.path("locked"), fs::Permissions::from_mode(mode)).unwrap();
        fs::remove_file(gone).unwrap();
        // 0o444 lists the names but refuses to open the files.
        for mode in [0o000, 0o444] {
            lock(mode);
            let is_root = fs::metadata(f.path("locked/a.wav")).is_ok();
            f.scan();
            lock(0o755);
            if is_root {
                return;
            }
            assert_eq!(f.indexed(), ["c.wav", "locked/a.wav"], "{mode:o}");
        }
    }

    #[test]
    fn a_broken_file_does_not_stop_the_scan() {
        let f = Fixture::new();
        f.wav("a.wav");
        f.wav("b.wav");
        f.wav("panics.wav");
        fs::write(f.path("broken.flac"), b"not music").unwrap();
        fs::write(f.path("empty.mp3"), b"").unwrap();
        let done = AtomicBool::new(false);
        let read = |path: &Path| {
            assert!(!path.ends_with("panics.wav"), "expected by this test");
            read_song(path)
        };
        f.scan_with(&read, &|event| {
            done.fetch_or(matches!(event, ScanEvent::Done), Ordering::SeqCst);
        });
        assert_eq!(f.indexed(), ["a.wav", "b.wav"]);
        assert!(done.into_inner() && !f.library.view().scanning);

        // A known song that breaks is no longer playable.
        fs::write(f.path("a.wav"), b"not music").unwrap();
        f.scan();
        assert_eq!(f.indexed(), ["b.wav", "panics.wav"]);
    }

    #[test]
    fn a_changed_song_that_cannot_be_opened_is_kept() {
        let f = Fixture::new();
        let path = f.wav("a.wav");
        f.scan();
        f.wav_with_samples("a.wav", 9);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
        f.scan();
        assert_eq!(f.indexed(), ["a.wav"]);
    }

    #[test]
    fn a_panic_outside_the_readers_still_ends_the_scan() {
        let f = Fixture::new();
        f.wav("a.wav");
        let done = AtomicBool::new(false);
        f.scan_with(&read_song, &|event| match event {
            ScanEvent::Done => done.store(true, Ordering::SeqCst),
            _ => panic!("expected by this test"),
        });
        assert!(done.into_inner());
        assert!(!f.library.view().scanning);
    }

    #[test]
    fn symlink_loop_ends() {
        let f = Fixture::new();
        f.wav("sub/a.wav");
        let gone = f.wav("sub/b.wav");
        symlink(f.path(""), f.path("sub/up")).unwrap();
        symlink(f.path("sub/self"), f.path("sub/self")).unwrap();
        f.scan();
        assert_eq!(f.indexed(), ["sub/a.wav", "sub/b.wav"]);
        fs::remove_file(gone).unwrap();
        f.scan();
        assert_eq!(f.indexed(), ["sub/a.wav"]);
    }

    #[test]
    fn linked_folders_are_scanned() {
        let f = Fixture::new();
        let elsewhere = f.temp.path().join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        fs::write(elsewhere.join("a.wav"), silent_wav(4)).unwrap();
        symlink(&elsewhere, f.path("link")).unwrap();
        f.scan();
        assert_eq!(f.indexed(), ["link/a.wav"]);
    }

    #[test]
    fn a_link_does_not_lead_out_through_a_parent_folder() {
        let f = Fixture::new();
        let elsewhere = f.temp.path().join("elsewhere");
        for folder in ["other", "elsewhere/deep"] {
            fs::create_dir_all(f.temp.path().join(folder)).unwrap();
        }
        fs::write(f.temp.path().join("other/a.wav"), silent_wav(4)).unwrap();
        fs::write(elsewhere.join("deep/b.wav"), silent_wav(4)).unwrap();
        f.wav("wine/dosdevices/c.wav");
        // As in Wine: "c:" stays inside, "z:" is everything (not "/", which a broken scan would
        // walk for real).
        symlink("../drive_c", f.path("wine/dosdevices/c:")).unwrap();
        f.wav("wine/drive_c/d.wav");
        symlink(f.temp.path(), f.path("wine/dosdevices/z:")).unwrap();
        symlink(f.path(""), f.path("wine/self")).unwrap();
        // Out through a folder elsewhere, which itself stays in.
        symlink(&elsewhere, f.path("link")).unwrap();
        symlink(f.temp.path(), elsewhere.join("back")).unwrap();
        f.scan();
        let found = [
            "link/deep/b.wav",
            "wine/dosdevices/c.wav",
            "wine/dosdevices/c:/d.wav",
            "wine/drive_c/d.wav",
        ];
        assert_eq!(f.indexed(), found);
    }

    #[test]
    fn only_a_link_to_the_folder_or_its_parents_leads_out() {
        let f = Fixture::new();
        fs::create_dir_all(f.path("sub")).unwrap();
        fs::create_dir(f.temp.path().join("mus")).unwrap();
        let root = fs::canonicalize(f.path("")).unwrap();
        let link = f.path("link");
        for (target, leads_out) in [
            ("/", true),
            ("..", true),
            (".", true),
            ("sub/..", true),
            ("sub", false),
            ("../mus", false),
            ("missing", false),
        ] {
            symlink(target, &link).unwrap();
            assert_eq!(leads_out_of(&root, &link), leads_out, "{target}");
            fs::remove_file(&link).unwrap();
        }
    }

    #[test]
    fn a_folder_added_by_way_of_a_link_has_the_same_parents() {
        let f = Fixture::new();
        f.wav("real/a.wav");
        symlink(f.path(""), f.path("real/up")).unwrap();
        let link = f.temp.path().join("link");
        symlink(f.path("real"), &link).unwrap();
        let music = f.library.view().folders[0].id;
        f.library.remove_folder(music).unwrap();
        f.library.add_folder(&link).unwrap();
        f.scan();
        let songs = f.library.state().songs;
        let paths: Vec<_> = songs.iter().map(|s| s.path.clone()).collect();
        assert_eq!(paths, [link.join("a.wav")]);
    }

    #[test]
    fn songs_known_through_a_skipped_link_leave_the_index() {
        let f = Fixture::new();
        let other = f.temp.path().join("other");
        fs::create_dir(&other).unwrap();
        fs::write(other.join("a.wav"), silent_wav(4)).unwrap();
        // A link to a folder at first, so that its songs get indexed.
        let up = f.path("up");
        symlink(&other, &up).unwrap();
        f.scan();
        assert_eq!(f.indexed(), ["up/a.wav"]);

        fs::write(f.temp.path().join("a.wav"), silent_wav(4)).unwrap();
        fs::remove_file(&up).unwrap();
        symlink(f.temp.path(), &up).unwrap();
        f.scan();
        assert!(f.indexed().is_empty());
        assert_eq!(f.connected(), [true]);
    }

    #[test]
    fn folder_cover_any_case() {
        let f = Fixture::new();
        for (name, shade) in [
            ("a/Cover.JPG", 1),
            ("b/folder.png", 2),
            ("c/FRONT.jpeg", 3),
            ("d/front.jpg", 4),
            ("d/folder.jpg", 5),
            ("d/cover.png", 6),
            ("e/other.png", 7),
            ("f/cover.png", 8),
        ] {
            f.wav(name);
            fs::write(f.path(name), png(shade)).unwrap();
        }
        for name in [
            "a/x.wav", "b/x.wav", "c/x.wav", "d/x.wav", "e/x.wav", "f/x.wav",
        ] {
            f.wav(name);
        }
        embed(&f.path("f/x.wav"), png(9));
        f.wav("f/broken.wav");
        embed(&f.path("f/broken.wav"), b"not an image".to_vec());
        f.scan();

        assert_eq!(f.cover("a/x.wav"), key(&png(1)));
        assert_eq!(f.cover("b/x.wav"), key(&png(2)));
        assert_eq!(f.cover("c/x.wav"), key(&png(3)));
        assert_eq!(f.cover("d/x.wav"), key(&png(6)));
        assert_eq!(f.cover("e/x.wav"), None);
        assert_eq!(f.cover("f/x.wav"), key(&png(9)));
        assert_eq!(f.cover("f/broken.wav"), key(&png(8)));
        let reference = format!("local:{}/320", cover_key(&png(9)));
        assert!(f.library.cover_bytes(&reference).is_some());
    }

    #[test]
    fn a_folder_image_over_the_size_limit_is_no_cover() {
        let f = Fixture::new();
        for (name, size) in [("at", MAX_PICTURE_BYTES), ("over", MAX_PICTURE_BYTES + 1)] {
            f.wav(&format!("{name}/a.wav"));
            let image = f.path(&format!("{name}/cover.png"));
            fs::write(&image, png(1)).unwrap();
            let file = File::options().write(true).open(&image).unwrap();
            file.set_len(size as u64).unwrap();
        }
        f.scan();
        assert_eq!(
            f.cover("at/a.wav"),
            key(&fs::read(f.path("at/cover.png")).unwrap())
        );
        assert_eq!(f.cover("over/a.wav"), None);
    }

    #[test]
    fn a_folder_cover_added_later_is_used_without_reading_songs() {
        let f = Fixture::new();
        f.wav("a.wav");
        f.scan();
        f.take_reads();
        fs::write(f.path("cover.png"), png(1)).unwrap();
        f.scan();
        assert_eq!(f.cover("a.wav"), key(&png(1)));
        assert!(f.take_reads().is_empty());
    }

    #[test]
    fn a_replaced_folder_cover_is_noticed_without_reading_songs() {
        let f = Fixture::new();
        f.wav("a.wav");
        fs::write(f.path("folder.png"), png(1)).unwrap();
        f.scan();
        f.take_reads();

        let image = f.path("folder.png");
        fs::write(&image, png(2)).unwrap();
        let time = SystemTime::now() + Duration::from_secs(5);
        let file = File::options().write(true).open(&image).unwrap();
        file.set_modified(time).unwrap();
        f.scan();
        assert_eq!(f.cover("a.wav"), key(&png(2)), "same file");
        assert!(!f.library.has_cover(&cover_key(&png(1))));

        fs::write(f.path("cover.png"), png(3)).unwrap();
        f.scan();
        assert_eq!(f.cover("a.wav"), key(&png(3)), "better name");
        fs::remove_file(f.path("cover.png")).unwrap();
        f.scan();
        assert_eq!(f.cover("a.wav"), key(&png(2)), "next best name");
        assert!(f.take_reads().is_empty());
    }

    #[test]
    fn a_deleted_folder_cover_is_removed() {
        let f = Fixture::new();
        f.wav("a.wav");
        fs::write(f.path("cover.png"), png(1)).unwrap();
        f.scan();
        f.take_reads();
        fs::remove_file(f.path("cover.png")).unwrap();
        f.scan();
        assert_eq!(f.cover("a.wav"), None);
        assert!(f.take_reads().is_empty());
    }

    #[test]
    fn an_embedded_cover_stays_when_a_folder_image_changes() {
        let f = Fixture::new();
        embed(&f.wav("a.wav"), png(1));
        let image = f.path("cover.png");
        fs::write(&image, png(2)).unwrap();
        f.scan();
        f.take_reads();
        fs::write(&image, b"another size").unwrap();
        f.scan();
        assert_eq!(f.cover("a.wav"), key(&png(1)), "changed");
        fs::remove_file(&image).unwrap();
        f.scan();
        assert_eq!(f.cover("a.wav"), key(&png(1)), "deleted");
        assert!(f.take_reads().is_empty());
    }

    #[test]
    fn a_folder_cover_that_cannot_be_reached_is_kept() {
        let f = Fixture::new();
        f.wav("a.wav");
        let target = f.temp.path().join("target.png");
        fs::write(&target, png(1)).unwrap();
        symlink(&target, f.path("cover.png")).unwrap();
        f.scan();

        fs::write(&target, b"another size").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o000)).unwrap();
        if File::open(&target).is_err() {
            f.scan();
            assert_eq!(f.cover("a.wav"), key(&png(1)), "locked");
        }
        fs::remove_file(&target).unwrap();
        f.scan();
        assert_eq!(f.cover("a.wav"), key(&png(1)), "on a drive that is away");
        // Reading the song again doesn't lose it either.
        f.wav_with_samples("a.wav", 9);
        f.scan();
        assert_eq!(f.cover("a.wav"), key(&png(1)), "song changed too");
    }

    #[test]
    fn a_lost_cover_file_is_made_again_and_an_unused_one_removed() {
        let f = Fixture::new();
        let covers = f.temp.path().join("local/covers");
        let count = || fs::read_dir(&covers).unwrap().count();
        for (name, shade) in [("a.wav", 1), ("b.wav", 2)] {
            embed(&f.wav(name), png(shade));
        }
        f.scan();
        assert_eq!(count(), 4);
        fs::remove_dir_all(&covers).unwrap();
        fs::remove_file(f.path("b.wav")).unwrap();
        f.scan();
        assert!(f.library.has_cover(&cover_key(&png(1))));
        assert_eq!(count(), 2);
    }

    #[test]
    fn progress_and_partial_results_arrive_before_the_end() {
        let f = Fixture::new();
        for name in ["a.wav", "b.wav", "c.wav"] {
            f.wav(name);
        }
        let events = Mutex::new(Vec::new());
        f.scan_with(&read_song, &|event| {
            let view = f.library.view();
            events.lock().unwrap().push(match event {
                ScanEvent::Progress { read, found } => format!("{read}/{found}"),
                ScanEvent::Changed => format!("{} songs", view.songs.len()),
                ScanEvent::Done => format!("done, scanning: {}", view.scanning),
            });
        });
        assert_eq!(
            events.into_inner().unwrap(),
            [
                "0/1",
                "0/2",
                "0/3", // while looking for files
                "1/3",
                "1 songs",
                "2/3",
                "2 songs",
                "3/3",
                "3 songs",
                "done, scanning: false",
            ]
        );
    }

    /// Scans with one song that takes `reading`, and tells what was reported before it was read.
    fn reports_while_reading(notice_after: Duration, reading: Duration) -> Vec<String> {
        let f = Fixture::new();
        f.wav("a.wav");
        let events = Mutex::new(Vec::new());
        let slow = |path: &Path| {
            thread::sleep(reading);
            read_song(path)
        };
        let options = Options {
            read_song: &slow,
            notice_after,
            progress_every: Duration::MAX,
            commit_every: Duration::MAX,
        };
        f.library.scan_with(&options, &|event| {
            assert!(f.library.view().scanning != matches!(event, ScanEvent::Done));
            events.lock().unwrap().push(match event {
                ScanEvent::Progress { read, found } => format!("{read}/{found}"),
                ScanEvent::Changed => "changed".into(),
                ScanEvent::Done => "done".into(),
            });
        });
        events.into_inner().unwrap()
    }

    #[test]
    fn a_slow_scan_says_that_it_runs() {
        let ms = Duration::from_millis;
        assert_eq!(reports_while_reading(ms(10), ms(400)), ["0/0", "done"]);
    }

    #[test]
    fn a_quick_scan_only_says_that_it_is_done() {
        let start = Instant::now();
        let minute = Duration::from_secs(60);
        assert_eq!(reports_while_reading(minute, Duration::ZERO), ["done"]);
        assert!(start.elapsed() < minute, "it waited for the notice");
    }

    #[test]
    fn a_scan_started_before_clear_writes_nothing_back() {
        let is_searching = |e: &ScanEvent| matches!(e, ScanEvent::Progress { read: 0, .. });
        let is_reading = |e: &ScanEvent| matches!(e, ScanEvent::Progress { read: 1, .. });
        let is_partial = |e: &ScanEvent| matches!(e, ScanEvent::Changed);
        let moments: [&(dyn Fn(&ScanEvent) -> bool + Sync); 3] =
            [&is_searching, &is_reading, &is_partial];
        for moment in moments {
            let f = Fixture::new();
            for i in 0..20 {
                embed(&f.wav(&format!("{i}.wav")), png(i));
            }
            let after_clear = AtomicUsize::new(0);
            let cleared = AtomicBool::new(false);
            f.scan_with(&read_song, &|event| {
                if cleared.load(Ordering::SeqCst) {
                    after_clear.fetch_add(1, Ordering::SeqCst);
                } else if moment(&event) {
                    f.library.clear().unwrap();
                    cleared.store(true, Ordering::SeqCst);
                }
            });
            assert!(cleared.into_inner());
            assert_eq!(after_clear.into_inner(), 0);
            assert_eq!(f.saved_files(), 0);
            let view = f.library.view();
            assert!(view.songs.is_empty() && view.folders.is_empty() && !view.scanning);
        }
    }

    #[test]
    fn clear_leaves_music_files_untouched() {
        let f = Fixture::new();
        embed(&f.wav("Album/1.wav"), png(1));
        f.wav("2.WAV");
        fs::write(f.path("Album/cover.png"), png(2)).unwrap();
        fs::write(f.path("notes.txt"), b"mine").unwrap();
        let contents = || -> BTreeMap<PathBuf, (Vec<u8>, SystemTime)> {
            WalkDir::new(f.path(""))
                .into_iter()
                .map(Result::unwrap)
                .filter(|entry| entry.file_type().is_file())
                .map(|entry| {
                    let modified = entry.metadata().unwrap().modified().unwrap();
                    let bytes = fs::read(entry.path()).unwrap();
                    (entry.into_path(), (bytes, modified))
                })
                .collect()
        };
        let before = contents();
        assert_eq!(before.len(), 4);

        f.scan();
        assert_eq!(f.indexed().len(), 2);
        assert!(f.saved_files() > 0);
        f.library.clear().unwrap();
        assert_eq!(f.saved_files(), 0);
        assert_eq!(contents(), before);
    }

    #[test]
    fn a_second_scan_replaces_the_first() {
        let f = Fixture::new();
        for i in 0..20 {
            f.wav(&format!("{i}.wav"));
        }
        let second_started = AtomicBool::new(false);
        let (first_done, second_done) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let count = |event: &ScanEvent, done: &AtomicUsize| {
            done.fetch_add(matches!(event, ScanEvent::Done).into(), Ordering::SeqCst);
        };
        f.scan_with(&read_song, &|event| {
            count(&event, &first_done);
            if matches!(event, ScanEvent::Changed) && !second_started.swap(true, Ordering::SeqCst) {
                fs::remove_file(f.path("0.wav")).unwrap();
                f.scan_with(&read_song, &|event| count(&event, &second_done));
            }
        });
        assert_eq!(first_done.into_inner(), 0);
        assert_eq!(second_done.into_inner(), 1);
        assert_eq!(f.indexed().len(), 19);
        assert!(!f.library.view().scanning);
    }
}
