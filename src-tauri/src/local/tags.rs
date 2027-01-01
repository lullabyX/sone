use super::{album_id, song_id};
use gstreamer as gst;
use lofty::config::{apply_global_options, GlobalOptions, ParseOptions};
use lofty::file::{AudioFile, FileType, TaggedFile, TaggedFileExt};
use lofty::iff::wav::{WavFile, WavFormat};
use lofty::mp4::{Mp4Codec, Mp4File};
use lofty::picture::PictureType;
use lofty::probe::Probe;
use lofty::tag::{ItemKey, Tag};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::BufReader;
use std::panic::catch_unwind;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// File extensions a scan picks up, in lower case.
pub const EXTENSIONS: [&str; 6] = ["mp3", "flac", "m4a", "ogg", "opus", "wav"];

pub(super) const MAX_PICTURE_BYTES: usize = 20 * 1024 * 1024;
/// lofty rejects a whole file over one tag item above its 16 MiB default, so leave room for
/// pictures we then ignore.
const MAX_TAG_ITEM_BYTES: usize = 64 * 1024 * 1024;
const MAX_TEXT_CHARS: usize = 1000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LocalSong {
    pub id: u64,
    /// `file://` URI: ASCII, and lossless for names that aren't UTF-8.
    pub uri: String,
    pub size: u64,
    pub mtime_ms: i64,
    pub title: String,
    pub artist: Option<String>,
    /// The first of several artists, which `artist` joins. `None` for a single one.
    #[serde(default)]
    pub main_artist: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub album_id: Option<u64>,
    pub track_number: Option<u32>,
    pub disc_number: Option<u32>,
    pub year: Option<String>,
    pub duration_secs: u32,
    pub codec: String,
    pub bit_depth: Option<u32>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u32>,
    pub float: bool,
    pub bitrate: Option<u32>,
    pub isrc: Option<String>,
    pub recording_mbid: Option<String>,
    pub track_gain: Option<f64>,
    pub track_peak: Option<f64>,
    pub album_gain: Option<f64>,
    pub album_peak: Option<f64>,
    /// Cover key, filled in by the scan.
    pub cover: Option<String>,
    /// Stamp of the folder image the cover came from. `None` for an embedded or missing cover.
    #[serde(default)]
    pub cover_image: Option<u64>,
    /// Has both a title and an artist tag.
    pub tagged: bool,
}

impl LocalSong {
    pub fn path(&self) -> PathBuf {
        gst::glib::filename_from_uri(&self.uri)
            .map(|(path, _)| path)
            .unwrap_or_default()
    }

    /// "FLAC 24/96" for lossless, "MP3 320" for lossy.
    pub fn format_label(&self) -> String {
        let codec = &self.codec;
        match (self.bit_depth, self.sample_rate, self.bitrate) {
            (Some(bits), Some(rate), _) => format!("{codec} {bits}/{}", f64::from(rate) / 1000.0),
            (_, _, Some(bitrate)) => format!("{codec} {bitrate}"),
            _ => codec.clone(),
        }
    }
}

/// Reads one music file: the song and its embedded picture. `None` if it isn't playable music.
pub fn read_song(path: &Path) -> Option<(LocalSong, Option<Vec<u8>>)> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let uri = gst::glib::filename_to_uri(path, None).ok()?.to_string();
    let audio = catch_unwind(|| read_audio(path)).ok()??;

    let tags = tags_by_priority(&audio.file);
    let text = |key| first_value(&tags, key, |v| Some(v.to_string()));
    let artists = |key| tags.iter().find_map(|tag| all_values(tag, key));
    let number = |key| first_value(&tags, key, parse_number);
    let gain = |key| first_value(&tags, key, parse_gain);
    let gain_or_r128 = |key, r128_key| {
        let r128 = first_value(&tags, r128_key, r128_to_replaygain);
        if audio.codec == "OPUS" {
            r128.or(gain(key))
        } else {
            gain(key).or(r128)
        }
    };

    let title = text(ItemKey::TrackTitle);
    let artist = artists(ItemKey::TrackArtist);
    let album = text(ItemKey::AlbumTitle);
    let album_artist = artists(ItemKey::AlbumArtist).map(|names| join(&names));
    let properties = audio.file.properties();

    let song = LocalSong {
        id: song_id(path),
        uri,
        size: meta.len(),
        mtime_ms: mtime_ms(&meta),
        tagged: title.is_some() && artist.is_some(),
        title: title.unwrap_or_else(|| {
            let stem = path.file_stem().unwrap_or_default();
            stem.to_string_lossy().into_owned()
        }),
        album_id: album
            .as_deref()
            .map(|album| album_id(&album_key(album, album_artist.as_deref(), path))),
        artist: artist.as_ref().map(|names| join(names)),
        main_artist: artist
            .filter(|names| names.len() > 1)
            .map(|mut names| names.swap_remove(0)),
        album,
        album_artist,
        track_number: number(ItemKey::TrackNumber),
        disc_number: number(ItemKey::DiscNumber),
        year: tags.iter().find_map(|tag| {
            [ItemKey::RecordingDate, ItemKey::Year]
                .into_iter()
                .find_map(|key| first_value(&[tag], key, parse_year))
        }),
        duration_secs: properties.duration().as_secs_f64().round() as u32,
        codec: audio.codec.to_string(),
        bit_depth: properties
            .bit_depth()
            .filter(|bits| audio.lossless && *bits > 0)
            .map(u32::from),
        sample_rate: properties.sample_rate().filter(|rate| *rate > 0),
        channels: properties.channels().filter(|n| *n > 0).map(u32::from),
        float: audio.float,
        bitrate: properties
            .audio_bitrate()
            .or(properties.overall_bitrate())
            .filter(|kbps| *kbps > 0),
        isrc: first_value(&tags, ItemKey::Isrc, parse_isrc),
        recording_mbid: text(ItemKey::MusicBrainzRecordingId),
        track_gain: gain_or_r128(ItemKey::ReplayGainTrackGain, ItemKey::R128TrackGain),
        track_peak: gain(ItemKey::ReplayGainTrackPeak),
        album_gain: gain_or_r128(ItemKey::ReplayGainAlbumGain, ItemKey::R128AlbumGain),
        album_peak: gain(ItemKey::ReplayGainAlbumPeak),
        cover: None,
        cover_image: None,
    };
    Some((song, tags.into_iter().find_map(embedded_picture)))
}

struct Audio {
    file: TaggedFile,
    codec: &'static str,
    lossless: bool,
    float: bool,
}

fn read_audio(path: &Path) -> Option<Audio> {
    // Per thread in lofty, and scans read from several.
    apply_global_options(
        GlobalOptions::new()
            .allocation_limit(MAX_TAG_ITEM_BYTES)
            .preserve_format_specific_items(false),
    );
    // Not Probe::open: it logs the path.
    let mut probe = Probe::new(BufReader::new(File::open(path).ok()?));
    if let Some(from_extension) = FileType::from_path(path) {
        probe = probe.set_file_type(from_extension);
    }
    let probe = probe.guess_file_type().ok()?;

    let (file, codec, lossless, float) = match probe.file_type()? {
        // The generic result has neither the MP4 codec nor the WAV sample type.
        FileType::Mp4 => {
            let file = Mp4File::read_from(&mut probe.into_inner(), ParseOptions::new()).ok()?;
            let (codec, lossless) = match file.properties().codec()? {
                Mp4Codec::AAC => ("AAC", false),
                Mp4Codec::ALAC => ("ALAC", true),
                Mp4Codec::MP3 => ("MP3", false),
                Mp4Codec::FLAC => ("FLAC", true),
                _ => return None,
            };
            (file.into(), codec, lossless, false)
        }
        FileType::Wav => {
            let file = WavFile::read_from(&mut probe.into_inner(), ParseOptions::new()).ok()?;
            let format = *file.properties().format();
            let float = format == WavFormat::IEEE_FLOAT;
            (file.into(), "WAV", float || format == WavFormat::PCM, float)
        }
        kind => {
            let (codec, lossless) = match kind {
                FileType::Mpeg => ("MP3", false),
                FileType::Flac => ("FLAC", true),
                FileType::Aac => ("AAC", false),
                FileType::Vorbis => ("OGG", false),
                FileType::Opus => ("OPUS", false),
                _ => return None,
            };
            (probe.read().ok()?, codec, lossless, false)
        }
    };
    Some(Audio {
        file,
        codec,
        lossless,
        float,
    })
}

/// The format's main tag first, then any others the file has.
fn tags_by_priority(file: &TaggedFile) -> Vec<&Tag> {
    let primary = file.primary_tag_type();
    let mut tags: Vec<&Tag> = file.tags().iter().collect();
    tags.sort_by_key(|tag| tag.tag_type() != primary);
    tags
}

fn first_value<T>(tags: &[&Tag], key: ItemKey, parse: impl Fn(&str) -> Option<T>) -> Option<T> {
    tags.iter()
        .flat_map(|tag| tag.get_strings(key))
        .filter_map(clean)
        .find_map(|value| parse(&value))
}

fn all_values(tag: &Tag, key: ItemKey) -> Option<Vec<String>> {
    let values: Vec<_> = tag.get_strings(key).filter_map(clean).collect();
    (!values.is_empty()).then_some(values)
}

fn embedded_picture(tag: &Tag) -> Option<Vec<u8>> {
    let usable = || {
        tag.pictures()
            .iter()
            .filter(|p| (1..=MAX_PICTURE_BYTES).contains(&p.data().len()))
    };
    usable()
        .find(|p| p.pic_type() == PictureType::CoverFront)
        .or_else(|| usable().next())
        .map(|p| p.data().to_vec())
}

/// Without an album artist the folder tells albums apart, so a compilation isn't split by artist.
fn album_key(album: &str, album_artist: Option<&str>, path: &Path) -> String {
    let owner = match album_artist {
        Some(artist) => artist.into(),
        None => path.parent().unwrap_or(path).to_string_lossy(),
    };
    format!("{album}\0{owner}").to_lowercase()
}

pub(super) fn mtime_ms(meta: &std::fs::Metadata) -> i64 {
    let Ok(modified) = meta.modified() else {
        return 0;
    };
    match modified.duration_since(UNIX_EPOCH) {
        Ok(after) => after.as_millis() as i64,
        Err(before) => -(before.duration().as_millis() as i64),
    }
}

/// A blank tag counts as missing.
fn clean(value: &str) -> Option<String> {
    let value = value.trim_matches(|c: char| c.is_whitespace() || c == '\0');
    (!value.is_empty()).then(|| cut(value))
}

/// A tag can hold many MB, which would all go into the index and the page.
fn cut(text: &str) -> String {
    text.chars().take(MAX_TEXT_CHARS).collect()
}

fn join(names: &[String]) -> String {
    cut(&names.join(", "))
}

/// Without the hyphens and spaces some taggers write.
fn parse_isrc(value: &str) -> Option<String> {
    let isrc: String = value
        .chars()
        .filter(|c| *c != '-' && !c.is_whitespace())
        .map(|c| c.to_ascii_uppercase())
        .collect();
    (isrc.len() == 12 && isrc.chars().all(|c| c.is_ascii_alphanumeric())).then_some(isrc)
}

/// "3" or "3/9".
fn parse_number(value: &str) -> Option<u32> {
    value.split('/').next()?.trim().parse().ok()
}

fn parse_year(date: &str) -> Option<String> {
    date.split(|c: char| !c.is_ascii_digit())
        .find(|digits| digits.len() >= 4)
        .map(|digits| digits[..4].to_string())
}

/// ReplayGain gain ("-7.5 dB") or peak ("0.98").
fn parse_gain(value: &str) -> Option<f64> {
    let value = value.to_ascii_lowercase().replace(',', ".");
    let number: f64 = value.trim().trim_end_matches("db").trim().parse().ok()?;
    number.is_finite().then_some(number)
}

/// R128 gains are Q7.8 integers relative to -23 LUFS; ReplayGain's reference is 5 dB louder.
fn r128_to_replaygain(value: &str) -> Option<f64> {
    let q7_8: i16 = value.trim().parse().ok()?;
    Some(f64::from(q7_8) / 256.0 + 5.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gst::prelude::*;
    use lofty::config::WriteOptions;
    use lofty::picture::{MimeType, Picture};
    use lofty::tag::{ItemValue, Tag, TagExt, TagItem, TagType};
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use tempfile::TempDir;

    fn dir() -> TempDir {
        tempfile::tempdir().unwrap()
    }

    /// One second of 16-bit silence, written by hand so it needs no encoder.
    fn silent_wav(path: &Path) {
        const DATA: u32 = 44_100 * 4;
        let mut bytes = Vec::new();
        bytes.extend(b"RIFF");
        bytes.extend((36 + DATA).to_le_bytes());
        bytes.extend(b"WAVEfmt ");
        bytes.extend(16u32.to_le_bytes());
        bytes.extend(1u16.to_le_bytes());
        bytes.extend(2u16.to_le_bytes());
        bytes.extend(44_100u32.to_le_bytes());
        bytes.extend((44_100u32 * 4).to_le_bytes());
        bytes.extend(4u16.to_le_bytes());
        bytes.extend(16u16.to_le_bytes());
        bytes.extend(b"data");
        bytes.extend(DATA.to_le_bytes());
        bytes.resize(bytes.len() + DATA as usize, 0);
        std::fs::write(path, bytes).unwrap();
    }

    /// Encodes one second of stereo tone, or returns false when an element isn't installed.
    fn encode(path: &Path, format: &str, rate: u32, elements: &[&str]) -> bool {
        gst::init().unwrap();
        let installed = |e: &&str| {
            let name = e.split(' ').next().unwrap();
            gst::ElementFactory::find(name).is_some()
        };
        if !elements.iter().all(installed) {
            eprintln!("skipped: {elements:?} not installed");
            return false;
        }
        let pipeline = gst::parse::launch(&format!(
            "audiotestsrc num-buffers=10 samplesperbuffer={} ! audioconvert ! \
             audio/x-raw,format={format},rate={rate},channels=2 ! {} ! filesink name=out",
            rate / 10,
            elements.join(" ! "),
        ))
        .unwrap()
        .downcast::<gst::Pipeline>()
        .unwrap();
        pipeline
            .by_name("out")
            .unwrap()
            .set_property("location", path.to_str().unwrap());
        pipeline.set_state(gst::State::Playing).unwrap();
        let end = pipeline.bus().unwrap().timed_pop_filtered(
            gst::ClockTime::from_seconds(30),
            &[gst::MessageType::Eos, gst::MessageType::Error],
        );
        pipeline.set_state(gst::State::Null).unwrap();
        let end = end.expect("encode finishes");
        assert!(matches!(end.view(), gst::MessageView::Eos(_)), "{end:?}");
        true
    }

    fn write_tags(path: &Path, items: &[(ItemKey, &str)], pictures: Vec<Picture>) {
        let kind = lofty::read_from_path(path).unwrap().primary_tag_type();
        let mut tag = Tag::new(kind);
        for (key, value) in items {
            assert!(tag.insert_text(*key, value.to_string()), "{key:?}");
        }
        for picture in pictures {
            tag.push_picture(picture);
        }
        tag.save_to_path(path, WriteOptions::default()).unwrap();
    }

    fn picture(kind: PictureType, data: Vec<u8>) -> Picture {
        Picture::unchecked(data)
            .pic_type(kind)
            .mime_type(MimeType::Jpeg)
            .build()
    }

    const FULL_TAGS: &[(ItemKey, &str)] = &[
        (ItemKey::TrackTitle, "Title"),
        (ItemKey::TrackArtist, "Artist"),
        (ItemKey::AlbumTitle, "Album"),
        (ItemKey::AlbumArtist, "Album Artist"),
        (ItemKey::TrackNumber, "3"),
        (ItemKey::DiscNumber, "2"),
        (ItemKey::RecordingDate, "2019-05-01"),
        (ItemKey::Isrc, "USRC17607839"),
        (
            ItemKey::MusicBrainzRecordingId,
            "b1a9c0e9-d987-4042-ae91-78d6a3267d69",
        ),
        (ItemKey::ReplayGainTrackGain, "-7.50 dB"),
        (ItemKey::ReplayGainTrackPeak, "0.98"),
        (ItemKey::ReplayGainAlbumGain, "-6.25 dB"),
        (ItemKey::ReplayGainAlbumPeak, "1.00"),
    ];

    fn read_fully_tagged(path: &Path) -> LocalSong {
        let cover = picture(PictureType::CoverFront, vec![1, 2, 3]);
        write_tags(path, FULL_TAGS, vec![cover]);
        let (song, picture) = read_song(path).unwrap();
        assert_eq!(song.title, "Title");
        assert_eq!(song.artist.as_deref(), Some("Artist"));
        assert_eq!(song.album.as_deref(), Some("Album"));
        assert_eq!(song.album_artist.as_deref(), Some("Album Artist"));
        assert_eq!(song.album_id, Some(album_id("album\0album artist")));
        assert_eq!(song.track_number, Some(3));
        assert_eq!(song.disc_number, Some(2));
        assert_eq!(song.year.as_deref(), Some("2019"));
        assert_eq!(song.isrc.as_deref(), Some("USRC17607839"));
        assert_eq!(
            song.recording_mbid.as_deref(),
            Some("b1a9c0e9-d987-4042-ae91-78d6a3267d69")
        );
        assert_eq!(song.track_gain, Some(-7.5));
        assert_eq!(song.track_peak, Some(0.98));
        assert_eq!(song.album_gain, Some(-6.25));
        assert_eq!(song.album_peak, Some(1.0));
        assert!(song.tagged);
        assert_eq!(song.duration_secs, 1);
        assert_eq!(song.channels, Some(2));
        assert_eq!(picture, Some(vec![1, 2, 3]));
        song
    }

    #[test]
    fn long_texts_are_cut() {
        let dir = dir();
        let path = dir.path().join("a.wav");
        silent_wav(&path);
        let long = "é".repeat(500_000);
        let names = vec!["Name"; 100_000].join("\0");
        write_tags(
            &path,
            &[
                (ItemKey::TrackTitle, &long),
                (ItemKey::AlbumTitle, &long),
                (ItemKey::TrackArtist, &long),
                (ItemKey::AlbumArtist, &names),
            ],
            vec![],
        );
        let (song, _) = read_song(&path).unwrap();
        let cut = "é".repeat(1000);
        assert_eq!(song.title, cut);
        assert_eq!(song.album.as_deref(), Some(cut.as_str()));
        assert_eq!(song.artist.as_deref(), Some(cut.as_str()));
        let album_artist = song.album_artist.unwrap();
        assert!(album_artist.starts_with("Name"));
        assert_eq!(album_artist.chars().count(), 1000);
    }

    #[test]
    fn a_text_of_1000_characters_is_kept_whole() {
        let text = "é".repeat(1000);
        assert_eq!(clean(&format!(" {text} ")).as_ref(), Some(&text));
        assert_eq!(clean(&format!("{text}!")).as_ref(), Some(&text));
        assert_eq!(clean(" \0 "), None);
    }

    #[test]
    fn gains_are_parsed_from_text() {
        assert_eq!(parse_gain("-7.5dB"), Some(-7.5));
        assert_eq!(parse_gain("+2,10 dB"), Some(2.1));
        assert_eq!(parse_gain(" -3 DB "), Some(-3.0));
        assert_eq!(parse_gain("0.98"), Some(0.98));
        assert_eq!(parse_gain("abc"), None);
        assert_eq!(parse_gain("é"), None);
        assert_eq!(parse_gain("nan dB"), None);
        assert_eq!(parse_gain("inf"), None);
    }

    #[test]
    fn r128_gains_move_to_the_replaygain_reference() {
        assert_eq!(r128_to_replaygain("-512"), Some(3.0));
        assert_eq!(r128_to_replaygain("0"), Some(5.0));
        assert_eq!(r128_to_replaygain("-7.5 dB"), None);
    }

    #[test]
    fn only_a_real_isrc_is_kept() {
        for written in ["USRC17607839", "US-RC1-76-07839", "us rc1 76 07839"] {
            assert_eq!(parse_isrc(written).as_deref(), Some("USRC17607839"));
        }
        for wrong in [
            "",
            "USRC1760783",
            "USRC176078390",
            "USRC1/607839",
            "USRC17607839?fmt=xml",
            "USRC1760783?",
            "ÜSRC17607839",
        ] {
            assert_eq!(parse_isrc(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn numbers_years_and_blank_tags() {
        assert_eq!(parse_number("3/9"), Some(3));
        assert_eq!(parse_number(" 07 "), Some(7));
        assert_eq!(parse_number("A1"), None);
        assert_eq!(parse_year("2019-05-01").as_deref(), Some("2019"));
        assert_eq!(parse_year("01.05.2019").as_deref(), Some("2019"));
        assert_eq!(parse_year("20190501").as_deref(), Some("2019"));
        assert_eq!(parse_year("19"), None);
        assert_eq!(clean("  "), None);
        assert_eq!(clean(" a b "), Some("a b".to_string()));
    }

    #[test]
    fn format_labels() {
        let dir = dir();
        let path = dir.path().join("a.wav");
        silent_wav(&path);
        let song = read_song(&path).unwrap().0;
        let label = |codec: &str, bit_depth, sample_rate, bitrate| {
            LocalSong {
                codec: codec.to_string(),
                bit_depth,
                sample_rate: Some(sample_rate),
                bitrate,
                ..song.clone()
            }
            .format_label()
        };
        assert_eq!(label("FLAC", Some(24), 96_000, Some(2900)), "FLAC 24/96");
        assert_eq!(label("FLAC", Some(16), 44_100, Some(900)), "FLAC 16/44.1");
        assert_eq!(label("MP3", None, 44_100, Some(320)), "MP3 320");
        assert_eq!(label("MP3", None, 44_100, None), "MP3");
    }

    #[test]
    fn a_song_without_tags_is_named_after_its_file() {
        let dir = dir();
        let path = dir.path().join("01 - Some song.live.wav");
        silent_wav(&path);
        let (song, picture) = read_song(&path).unwrap();
        assert_eq!(song.title, "01 - Some song.live");
        assert_eq!(song.id, song_id(&path));
        assert_eq!((song.artist.as_ref(), song.album.as_ref()), (None, None));
        assert_eq!(song.album_id, None);
        assert_eq!(song.track_gain, None);
        assert!(!song.tagged);
        assert_eq!(picture, None);

        let meta = std::fs::metadata(&path).unwrap();
        let mtime = meta.modified().unwrap().duration_since(UNIX_EPOCH).unwrap();
        assert_eq!(song.size, meta.len());
        assert_eq!(song.mtime_ms, mtime.as_millis() as i64);
    }

    #[test]
    fn tagged_needs_both_a_title_and_an_artist() {
        let dir = dir();
        let path = dir.path().join("a.wav");
        silent_wav(&path);
        write_tags(&path, &[(ItemKey::TrackArtist, "Artist")], vec![]);
        assert!(!read_song(&path).unwrap().0.tagged);
        write_tags(&path, &[(ItemKey::TrackTitle, "Title")], vec![]);
        assert!(!read_song(&path).unwrap().0.tagged);
        let blank = [(ItemKey::TrackTitle, "Title"), (ItemKey::TrackArtist, "  ")];
        write_tags(&path, &blank, vec![]);
        assert!(!read_song(&path).unwrap().0.tagged);
    }

    #[test]
    fn several_artists_are_joined() {
        let dir = dir();
        let read = |name: &str, artists: &[(ItemKey, &str)]| {
            let path = dir.path().join(name);
            silent_wav(&path);
            let mut tag = Tag::new(TagType::Id3v2);
            tag.insert_text(ItemKey::AlbumTitle, "Album".to_string());
            for (key, name) in artists {
                assert!(tag.push(TagItem::new(*key, ItemValue::Text(name.to_string()))));
            }
            tag.save_to_path(&path, WriteOptions::default()).unwrap();
            read_song(&path).unwrap().0
        };
        let song = read(
            "a.wav",
            &[
                (ItemKey::TrackArtist, "One"),
                (ItemKey::TrackArtist, " "),
                (ItemKey::TrackArtist, "Two"),
                (ItemKey::AlbumArtist, "Three"),
                (ItemKey::AlbumArtist, "Four"),
            ],
        );
        assert_eq!(song.artist.as_deref(), Some("One, Two"));
        assert_eq!(song.main_artist.as_deref(), Some("One"));
        assert_eq!(song.album_artist.as_deref(), Some("Three, Four"));
        assert_eq!(song.album_id, Some(album_id("album\0three, four")));

        let blank = read("b.wav", &[(ItemKey::TrackArtist, " ")]);
        assert_eq!((blank.artist, blank.main_artist), (None, None));

        let one = [
            (ItemKey::TrackArtist, "One, Two"),
            (ItemKey::TrackArtist, " "),
        ];
        let one = read("c.wav", &one);
        assert_eq!(one.artist.as_deref(), Some("One, Two"));
        assert_eq!(one.main_artist, None);
    }

    #[test]
    fn fields_missing_from_the_primary_tag_come_from_the_others() {
        let dir = dir();
        let path = dir.path().join("a.wav");
        silent_wav(&path);
        let write = |kind, items: &[(ItemKey, &str)], pictures: Vec<Picture>| {
            let mut tag = Tag::new(kind);
            for (key, value) in items {
                assert!(tag.insert_text(*key, value.to_string()), "{key:?}");
            }
            for picture in pictures {
                tag.push_picture(picture);
            }
            tag.save_to_path(&path, WriteOptions::default()).unwrap();
        };
        let info = [
            (ItemKey::TrackTitle, "Info title"),
            (ItemKey::TrackArtist, "Info artist"),
            (ItemKey::TrackNumber, "4"),
        ];
        write(TagType::RiffInfo, &info, vec![]);
        let id3 = [
            (ItemKey::TrackTitle, " "),
            (ItemKey::TrackArtist, "Artist"),
            (ItemKey::TrackNumber, "A1"),
        ];
        let front = picture(PictureType::CoverFront, vec![7]);
        write(TagType::Id3v2, &id3, vec![front]);

        let (song, picture) = read_song(&path).unwrap();
        assert_eq!(song.title, "Info title");
        assert_eq!(song.artist.as_deref(), Some("Artist"));
        assert_eq!(song.track_number, Some(4));
        assert!(song.tagged);
        assert_eq!(picture, Some(vec![7]));

        // The main artist is one of the joined ones, not another tag's.
        let mut several = Tag::new(TagType::RiffInfo);
        several.insert_text(ItemKey::TrackArtist, "Info artist".to_string());
        let mut id3 = Tag::new(TagType::Id3v2);
        for name in ["One", "Two"] {
            id3.push(TagItem::new(
                ItemKey::TrackArtist,
                ItemValue::Text(name.to_string()),
            ));
        }
        for tag in [several, id3] {
            tag.save_to_path(&path, WriteOptions::default()).unwrap();
        }
        let song = read_song(&path).unwrap().0;
        assert_eq!(song.artist.as_deref(), Some("One, Two"));
        assert_eq!(song.main_artist.as_deref(), Some("One"));
    }

    #[test]
    fn files_that_hold_no_music_are_skipped() {
        let dir = dir();
        for ext in EXTENSIONS {
            let empty = dir.path().join(format!("empty.{ext}"));
            std::fs::write(&empty, b"").unwrap();
            assert!(read_song(&empty).is_none(), "empty {ext}");
            let text = dir.path().join(format!("text.{ext}"));
            std::fs::write(&text, "just some notes\n".repeat(200)).unwrap();
            assert!(read_song(&text).is_none(), "text {ext}");
            let folder = dir.path().join(format!("folder.{ext}"));
            std::fs::create_dir(&folder).unwrap();
            assert!(read_song(&folder).is_none(), "folder {ext}");
        }
        assert!(read_song(&dir.path().join("missing.mp3")).is_none());
    }

    #[test]
    fn any_file_name_survives_the_uri() {
        let dir = dir();
        for name in [&b"a #1 100% \xc3\xa9.wav"[..], b"latin-\xe9.wav"] {
            let path = dir.path().join(OsStr::from_bytes(name));
            silent_wav(&path);
            let song = read_song(&path).unwrap().0;
            assert!(song.uri.starts_with("file:///") && song.uri.is_ascii());
            assert_eq!(song.path(), path);
        }
    }

    #[test]
    fn albums_group_by_album_artist_else_by_folder() {
        let dir = dir();
        let read = |name: &str, album: &str, album_artist: Option<&str>| {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            silent_wav(&path);
            let mut tags = vec![(ItemKey::AlbumTitle, album)];
            tags.extend(album_artist.map(|a| (ItemKey::AlbumArtist, a)));
            write_tags(&path, &tags, vec![]);
            read_song(&path).unwrap().0.album_id.unwrap()
        };
        let with_artist = read("cd1/a.wav", "Best Of", Some("Someone"));
        assert_eq!(with_artist, read("cd2/a.wav", "best of", Some("SOMEONE")));
        assert_ne!(with_artist, read("cd1/b.wav", "Best Of", Some("Else")));
        let in_folder = read("cd1/c.wav", "Best Of", None);
        assert_eq!(in_folder, read("cd1/d.wav", "BEST OF", None));
        assert_ne!(in_folder, read("cd2/c.wav", "Best Of", None));
    }

    #[test]
    fn the_front_cover_wins_and_huge_pictures_are_ignored() {
        let dir = dir();
        let path = dir.path().join("a.wav");
        let read_with = |pictures| {
            silent_wav(&path);
            write_tags(&path, &[(ItemKey::TrackTitle, "Title")], pictures);
            let (song, picture) = read_song(&path).unwrap();
            assert_eq!(song.title, "Title");
            picture
        };
        let back = || picture(PictureType::CoverBack, vec![1]);
        let front = |size| picture(PictureType::CoverFront, vec![2; size]);
        assert_eq!(read_with(vec![back(), front(1)]), Some(vec![2]));
        assert_eq!(read_with(vec![back()]), Some(vec![1]));
        let large = 18 * 1024 * 1024;
        assert_eq!(read_with(vec![front(large)]).unwrap().len(), large);
        assert_eq!(read_with(vec![front(21 * 1024 * 1024)]), None);
    }

    #[test]
    fn reads_flac() {
        let dir = dir();
        let path = dir.path().join("a.flac");
        if !encode(&path, "S24LE", 96_000, &["flacenc"]) {
            return;
        }
        let song = read_fully_tagged(&path);
        assert_eq!(song.format_label(), "FLAC 24/96");

        let r128 = (ItemKey::R128TrackGain, "-512");
        write_tags(&path, &[r128], vec![]);
        assert_eq!(read_song(&path).unwrap().0.track_gain, Some(3.0));
        write_tags(
            &path,
            &[r128, (ItemKey::ReplayGainTrackGain, "-1 dB")],
            vec![],
        );
        assert_eq!(read_song(&path).unwrap().0.track_gain, Some(-1.0));
    }

    #[test]
    fn reads_mp3() {
        let dir = dir();
        let path = dir.path().join("a.mp3");
        let encoder = "lamemp3enc target=bitrate cbr=true bitrate=320";
        if !encode(&path, "S16LE", 44_100, &[encoder]) {
            return;
        }
        let song = read_fully_tagged(&path);
        assert_eq!(song.format_label(), "MP3 320");
        assert_eq!((song.bit_depth, song.sample_rate), (None, Some(44_100)));
    }

    #[test]
    fn reads_aac() {
        let dir = dir();
        let path = dir.path().join("a.m4a");
        if !encode(&path, "F32LE", 44_100, &["avenc_aac", "mp4mux"]) {
            return;
        }
        let song = read_fully_tagged(&path);
        assert_eq!(song.codec, "AAC");
        assert_eq!((song.bit_depth, song.sample_rate), (None, Some(44_100)));
        assert!(song.bitrate.is_some());
    }

    #[test]
    fn reads_alac() {
        let dir = dir();
        let path = dir.path().join("a.m4a");
        if !encode(&path, "S16LE", 44_100, &["avenc_alac", "mp4mux"]) {
            return;
        }
        assert_eq!(read_fully_tagged(&path).format_label(), "ALAC 16/44.1");
    }

    #[test]
    fn reads_ogg() {
        let dir = dir();
        let path = dir.path().join("a.ogg");
        if !encode(&path, "F32LE", 44_100, &["vorbisenc", "oggmux"]) {
            return;
        }
        let song = read_fully_tagged(&path);
        assert_eq!(song.codec, "OGG");
        assert_eq!((song.bit_depth, song.sample_rate), (None, Some(44_100)));
    }

    #[test]
    fn reads_opus_and_prefers_its_r128_gain() {
        let dir = dir();
        let path = dir.path().join("a.opus");
        if !encode(&path, "S16LE", 48_000, &["opusenc", "oggmux"]) {
            return;
        }
        let song = read_fully_tagged(&path);
        assert_eq!((song.codec.as_str(), song.bit_depth), ("OPUS", None));

        let gains = [
            (ItemKey::ReplayGainTrackGain, "-1 dB"),
            (ItemKey::R128TrackGain, "-512"),
            (ItemKey::R128AlbumGain, "256"),
        ];
        write_tags(&path, &gains, vec![]);
        let song = read_song(&path).unwrap().0;
        assert_eq!((song.track_gain, song.album_gain), (Some(3.0), Some(6.0)));
    }

    #[test]
    fn reads_wav() {
        let dir = dir();
        let path = dir.path().join("a.wav");
        silent_wav(&path);
        let song = read_fully_tagged(&path);
        assert_eq!(song.format_label(), "WAV 16/44.1");
        assert!(!song.float);
    }

    #[test]
    fn reads_float_wav() {
        let dir = dir();
        let path = dir.path().join("a.wav");
        if !encode(&path, "F32LE", 48_000, &["wavenc"]) {
            return;
        }
        let song = read_fully_tagged(&path);
        assert_eq!((song.codec.as_str(), song.bit_depth), ("WAV", Some(32)));
        assert!(song.float);
    }
}
