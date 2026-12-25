use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::tidal_api::StreamInfo;

pub const CAST_MAX_SAMPLE_RATE: u32 = 96_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamFormat {
    pub sample_rate: u32,
    pub bit_depth: u32,
}

pub fn stream_format(info: &StreamInfo) -> Option<StreamFormat> {
    Some(StreamFormat {
        sample_rate: info.sample_rate?,
        bit_depth: info.bit_depth?,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReceiverKind {
    Sone,
    Default,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RunKey {
    pub format: Option<StreamFormat>,
    pub album_id: Option<u64>,
}

pub fn same_run(current: &RunKey, next: &RunKey, receiver: ReceiverKind) -> bool {
    let same_format = current.format.is_some() && current.format == next.format;
    match receiver {
        ReceiverKind::Sone => same_format,
        ReceiverKind::Default => {
            same_format && current.album_id.is_some() && current.album_id == next.album_id
        }
    }
}

/// The default receiver shows the LOAD's title for the whole stream: the
/// album's only when the next track will join this stream.
pub fn shows_album_title(
    receiver: ReceiverKind,
    gapless: bool,
    album_id: Option<u64>,
    next_album_id: Option<u64>,
) -> bool {
    receiver == ReceiverKind::Default && gapless && album_id.is_some() && album_id == next_album_id
}

/// The run a new stream starts. A stream the default receiver titled with
/// one song takes no other track: the device would keep showing that song.
pub fn stream_run(
    receiver: ReceiverKind,
    format: Option<StreamFormat>,
    album_id: Option<u64>,
    album_title: bool,
) -> RunKey {
    let album_id = match receiver {
        ReceiverKind::Default if !album_title => None,
        _ => album_id,
    };
    RunKey { format, album_id }
}

pub fn needs_downgrade(info: &StreamInfo) -> bool {
    info.sample_rate
        .is_some_and(|rate| rate > CAST_MAX_SAMPLE_RATE)
}

#[derive(Deserialize, Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TrackMeta {
    pub track_id: u64,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_id: Option<u64>,
    pub art_url: Option<String>,
}

pub fn track_metadata(meta: &TrackMeta) -> Value {
    music_metadata(&meta.title, meta)
}

pub fn album_metadata(meta: &TrackMeta) -> Value {
    music_metadata(&meta.album, meta)
}

fn music_metadata(title: &str, meta: &TrackMeta) -> Value {
    let mut value = json!({
        "metadataType": 3,
        "title": title,
        "artist": meta.artist,
        "albumName": meta.album,
    });
    if let Some(url) = &meta.art_url {
        value["images"] = json!([{ "url": url }]);
    }
    value
}

pub struct StreamTimeline {
    rate: u32,
    first_track_start_secs: f64,
    boundaries: Vec<u64>,
}

impl StreamTimeline {
    pub fn new(rate: u32, first_track_start_secs: f64) -> Self {
        Self {
            rate,
            first_track_start_secs,
            boundaries: Vec::new(),
        }
    }

    pub fn push_boundary(&mut self, sample: u64) {
        self.boundaries.push(sample);
    }

    pub fn locate(&self, device_secs: f64) -> (usize, f64) {
        let rate = f64::from(self.rate);
        let device_sample = device_secs * rate;
        let index = self
            .boundaries
            .partition_point(|&boundary| boundary as f64 <= device_sample);
        if index == 0 {
            (0, self.first_track_start_secs + device_secs)
        } else {
            (
                index,
                device_secs - self.boundaries[index - 1] as f64 / rate,
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tidal_api::StreamInfo;
    use serde_json::json;

    fn info(sample_rate: Option<u32>, bit_depth: Option<u32>) -> StreamInfo {
        serde_json::from_value(json!({
            "url": "http://example/stream",
            "sampleRate": sample_rate,
            "bitDepth": bit_depth,
        }))
        .unwrap()
    }

    fn key(sample_rate: u32, bit_depth: u32, album_id: Option<u64>) -> RunKey {
        RunKey {
            format: Some(StreamFormat {
                sample_rate,
                bit_depth,
            }),
            album_id,
        }
    }

    fn meta(art_url: Option<&str>) -> TrackMeta {
        TrackMeta {
            track_id: 7,
            title: "Song".into(),
            artist: "Singer".into(),
            album: "Record".into(),
            album_id: Some(3),
            art_url: art_url.map(Into::into),
        }
    }

    #[test]
    fn stream_format_requires_both_fields() {
        assert_eq!(
            stream_format(&info(Some(44_100), Some(16))),
            Some(StreamFormat {
                sample_rate: 44_100,
                bit_depth: 16
            })
        );
        assert_eq!(stream_format(&info(Some(44_100), None)), None);
        assert_eq!(stream_format(&info(None, Some(16))), None);
    }

    #[test]
    fn same_format_is_same_run() {
        assert!(same_run(
            &key(44_100, 16, None),
            &key(44_100, 16, None),
            ReceiverKind::Sone
        ));
    }

    #[test]
    fn rate_change_breaks_run() {
        assert!(!same_run(
            &key(44_100, 16, None),
            &key(96_000, 16, None),
            ReceiverKind::Sone
        ));
    }

    #[test]
    fn depth_change_breaks_run() {
        assert!(!same_run(
            &key(44_100, 16, None),
            &key(44_100, 24, None),
            ReceiverKind::Sone
        ));
    }

    #[test]
    fn unknown_format_breaks_run() {
        let unknown = RunKey {
            format: None,
            album_id: None,
        };
        assert!(!same_run(&unknown, &unknown, ReceiverKind::Sone));
        assert!(!same_run(
            &key(44_100, 16, None),
            &unknown,
            ReceiverKind::Sone
        ));
    }

    #[test]
    fn default_receiver_breaks_run_at_album_change() {
        let a = key(44_100, 16, Some(1));
        let b = key(44_100, 16, Some(2));
        assert!(!same_run(&a, &b, ReceiverKind::Default));
        assert!(same_run(&a, &b, ReceiverKind::Sone));
        assert!(same_run(&a, &a, ReceiverKind::Default));
        let no_album = key(44_100, 16, None);
        assert!(!same_run(&no_album, &no_album, ReceiverKind::Default));
    }

    #[test]
    fn album_title_only_when_the_next_track_joins_the_stream() {
        use ReceiverKind::{Default, Sone};
        assert!(shows_album_title(Default, true, Some(3), Some(3)));
        assert!(
            !shows_album_title(Default, false, Some(3), Some(3)),
            "gapless off"
        );
        assert!(
            !shows_album_title(Default, true, Some(3), Some(4)),
            "the next track is on another album"
        );
        assert!(
            !shows_album_title(Default, true, Some(3), None),
            "nothing follows"
        );
        assert!(!shows_album_title(Default, true, None, None));
        assert!(
            !shows_album_title(Sone, true, Some(3), Some(3)),
            "the SONE receiver shows each title"
        );
    }

    #[test]
    fn a_song_titled_default_stream_takes_no_other_track() {
        let format = Some(StreamFormat {
            sample_rate: 44_100,
            bit_depth: 16,
        });
        let next = RunKey {
            format,
            album_id: Some(3),
        };
        let song_titled = stream_run(ReceiverKind::Default, format, Some(3), false);
        assert!(!same_run(&song_titled, &next, ReceiverKind::Default));
        let album_titled = stream_run(ReceiverKind::Default, format, Some(3), true);
        assert!(same_run(&album_titled, &next, ReceiverKind::Default));
        let sone = stream_run(ReceiverKind::Sone, format, Some(3), false);
        assert!(same_run(&sone, &next, ReceiverKind::Sone));
    }

    #[test]
    fn downgrade_only_above_96k() {
        assert!(!needs_downgrade(&info(Some(96_000), Some(24))));
        assert!(needs_downgrade(&info(Some(176_400), Some(24))));
        assert!(needs_downgrade(&info(Some(192_000), Some(24))));
        assert!(!needs_downgrade(&info(None, Some(24))));
    }

    #[test]
    fn track_meta_deserializes_camel_case() {
        let parsed: TrackMeta = serde_json::from_value(json!({
            "trackId": 7,
            "title": "Song",
            "artist": "Singer",
            "album": "Record",
            "albumId": 3,
            "artUrl": "http://art/1.jpg",
        }))
        .unwrap();
        assert_eq!(parsed, meta(Some("http://art/1.jpg")));
    }

    #[test]
    fn track_metadata_shape() {
        assert_eq!(
            track_metadata(&meta(Some("http://art/1.jpg"))),
            json!({
                "metadataType": 3,
                "title": "Song",
                "artist": "Singer",
                "albumName": "Record",
                "images": [{ "url": "http://art/1.jpg" }],
            })
        );
    }

    #[test]
    fn album_metadata_uses_album_as_title() {
        assert_eq!(
            album_metadata(&meta(Some("http://art/1.jpg"))),
            json!({
                "metadataType": 3,
                "title": "Record",
                "albumName": "Record",
                "artist": "Singer",
                "images": [{ "url": "http://art/1.jpg" }],
            })
        );
    }

    #[test]
    fn no_art_omits_images() {
        assert_eq!(
            track_metadata(&meta(None)),
            json!({
                "metadataType": 3,
                "title": "Song",
                "artist": "Singer",
                "albumName": "Record",
            })
        );
        assert_eq!(
            album_metadata(&meta(None)),
            json!({
                "metadataType": 3,
                "title": "Record",
                "albumName": "Record",
                "artist": "Singer",
            })
        );
    }

    #[test]
    fn timeline_first_track_includes_start_offset() {
        let timeline = StreamTimeline::new(44_100, 30.0);
        assert_eq!(timeline.locate(5.0), (0, 35.0));
    }

    #[test]
    fn timeline_after_boundary() {
        let mut timeline = StreamTimeline::new(44_100, 0.0);
        timeline.push_boundary(441_000);
        let (index, position) = timeline.locate(12.5);
        assert_eq!(index, 1);
        assert!((position - 2.5).abs() < 1e-9);
        assert_eq!(timeline.locate(9.99).0, 0);
    }

    #[test]
    fn timeline_picks_last_boundary_reached() {
        let mut timeline = StreamTimeline::new(48_000, 10.0);
        timeline.push_boundary(480_000);
        timeline.push_boundary(960_000);
        assert_eq!(timeline.locate(10.0), (1, 0.0));
        assert_eq!(timeline.locate(25.0), (2, 5.0));
    }
}
