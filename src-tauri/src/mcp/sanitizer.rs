use serde::Serialize;

use crate::tidal_api::{TidalAlbumDetail, TidalArtist, TidalArtistDetail, TidalPlaylist, TidalTrack};

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SanitizedTrack {
    pub id: u64,
    pub title: String,
    /// What sets it apart from others with its title, e.g. "Acoustic".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// All credited artists, separated by commas.
    pub artist: String,
    pub album: String,
    pub duration_seconds: u32,
    /// Tidal's 0-100 score.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub popularity: Option<u32>,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SanitizedAlbum {
    pub id: u64,
    pub title: String,
    pub artist: String,
    pub track_count: u32,
    pub release_year: Option<u16>,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SanitizedArtist {
    pub id: u64,
    pub name: String,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SanitizedPlaylist {
    pub uuid: String,
    pub title: String,
    pub track_count: u32,
}

impl SanitizedTrack {
    pub fn from_tidal(t: &TidalTrack) -> Self {
        let mut artists: Vec<&str> = Vec::new();
        for a in t.artist.iter().chain(t.artists.iter().flatten()) {
            if !artists.contains(&a.name.as_str()) {
                artists.push(&a.name);
            }
        }
        Self {
            id: t.id,
            title: t.title.clone(),
            version: t.version.clone().filter(|v| !v.trim().is_empty()),
            artist: artists.join(", "),
            album: t.album.as_ref().map(|a| a.title.clone()).unwrap_or_default(),
            duration_seconds: t.duration,
            popularity: t.popularity,
        }
    }
}

impl SanitizedAlbum {
    pub fn from_tidal(a: &TidalAlbumDetail) -> Self {
        let artist = a
            .artist
            .as_ref()
            .map(|x| x.name.clone())
            .or_else(|| {
                a.artists
                    .as_ref()
                    .and_then(|v| v.first())
                    .map(|x| x.name.clone())
            })
            .unwrap_or_default();
        let release_year = a.release_date.as_ref().and_then(|d| {
            d.split('-').next().and_then(|y| y.parse::<u16>().ok())
        });
        Self {
            id: a.id,
            title: a.title.clone(),
            artist,
            track_count: a.number_of_tracks.unwrap_or(0),
            release_year,
        }
    }
}

impl SanitizedArtist {
    pub fn from_tidal(a: &TidalArtist) -> Self {
        Self { id: a.id, name: a.name.clone() }
    }

    pub fn from_tidal_detail(a: &TidalArtistDetail) -> Self {
        Self { id: a.id, name: a.name.clone() }
    }
}

impl SanitizedPlaylist {
    pub fn from_tidal(p: &TidalPlaylist) -> Self {
        Self {
            uuid: p.uuid.clone(),
            title: p.title.clone(),
            track_count: p.number_of_tracks.unwrap_or(0),
        }
    }
}

pub fn backfill_and_sanitize_tracks(mut tracks: Vec<TidalTrack>) -> Vec<SanitizedTrack> {
    for t in &mut tracks {
        t.backfill_artist();
    }
    tracks.iter().map(SanitizedTrack::from_tidal).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tidal_api::{TidalAlbum, TidalArtist, TidalTrack};

    fn make_track(artist: Option<TidalArtist>) -> TidalTrack {
        TidalTrack {
            id: 42,
            title: "Test Title".to_string(),
            duration: 180,
            version: None,
            artist,
            artists: None,
            album: Some(TidalAlbum {
                id: 99,
                title: "Test Album".to_string(),
                cover: None,
                vibrant_color: None,
                video_cover: None,
                release_date: None,
            }),
            audio_quality: None,
            track_number: None,
            volume_number: None,
            date_added: None,
            isrc: None,
            explicit: None,
            ai: None,
            popularity: None,
            replay_gain: None,
            peak: None,
            copyright: None,
            url: None,
            stream_ready: None,
            allow_streaming: None,
            premium_streaming_only: None,
            stream_start_date: None,
            audio_modes: None,
            media_metadata: None,
            mixes: None,
            item_type: None,
            item_uuid: None,
            image_id: None,
        }
    }

    fn make_artist(name: &str) -> TidalArtist {
        TidalArtist {
            id: 7,
            name: name.to_string(),
            picture: None,
            artwork_id: None,
            selected_album_cover_fallback: None,
            artist_type: None,
            handle: None,
        }
    }

    #[test]
    fn every_credited_artist_is_named_once() {
        let mut t = make_track(Some(make_artist("A")));
        t.artists = Some(vec![make_artist("A"), make_artist("B")]);
        assert_eq!(SanitizedTrack::from_tidal(&t).artist, "A, B");
    }

    #[test]
    fn version_is_kept_unless_empty() {
        let mut t = make_track(None);
        t.version = Some("Acoustic".to_string());
        let json = serde_json::to_value(SanitizedTrack::from_tidal(&t)).unwrap();
        assert_eq!(json["version"], "Acoustic");
        t.version = Some(String::new());
        let json = serde_json::to_value(SanitizedTrack::from_tidal(&t)).unwrap();
        assert!(json.get("version").is_none());
    }

    #[test]
    fn sanitized_track_keeps_only_public_fields() {
        let t = make_track(Some(make_artist("Test Artist")));
        let s = SanitizedTrack::from_tidal(&t);
        assert_eq!(s.id, 42);
        assert_eq!(s.title, "Test Title");
        assert_eq!(s.artist, "Test Artist");
        assert_eq!(s.album, "Test Album");
        assert_eq!(s.duration_seconds, 180);
    }

    #[test]
    fn popularity_is_kept() {
        let mut t = make_track(None);
        t.popularity = Some(83);
        assert_eq!(SanitizedTrack::from_tidal(&t).popularity, Some(83));
    }

    #[test]
    fn missing_popularity_is_left_out() {
        let json = serde_json::to_value(SanitizedTrack::from_tidal(&make_track(None))).unwrap();
        assert!(json.get("popularity").is_none());
        assert!(json.get("durationSeconds").is_some());
    }

    #[test]
    fn missing_artist_yields_empty_string_not_panic() {
        let t = make_track(None);
        let s = SanitizedTrack::from_tidal(&t);
        assert_eq!(s.artist, "");
    }
}
