use serde::{Deserialize, Serialize};
use tauri::State;

use crate::local::is_local_id;
use crate::scrobble::listenbrainz::ListenBrainzProvider;
use crate::scrobble::{ProviderStatus, ScrobbleProvider, ScrobbleTrack};
use crate::{AppState, LastfmCredentials, ListenBrainzCredentials, SoneError};

#[derive(Debug, Serialize)]
pub struct AuthStartResponse {
    pub url: String,
    pub token: String,
}

// ---------------------------------------------------------------------------
// Payload types
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackStartedPayload {
    pub artist: String,
    #[serde(default)]
    pub artist_primary: String,
    pub title: String,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub duration_secs: u32,
    pub track_number: Option<u32>,
    pub chosen_by_user: bool,
    pub isrc: Option<String>,
    pub track_id: Option<u64>,
    /// Container the play was started from (album/playlist/artist/mix), for
    /// TIDAL play-reporting attribution. Absent for radio/single-track plays.
    #[serde(default)]
    pub source_type: Option<String>,
    #[serde(default)]
    pub source_id: Option<String>,
    /// From a local song's own tags.
    #[serde(default)]
    pub recording_mbid: Option<String>,
    /// False for a local song without title and artist tags. Absent = true.
    #[serde(default)]
    pub scrobble: Option<bool>,
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

/// "No track" for a local song: the reporter then closes the previous song's
/// session and opens none.
fn reportable_id(id: Option<u64>) -> Option<u64> {
    id.filter(|&id| !is_local_id(id))
}

/// An online song queued among a local album's songs was not played from
/// anything TIDAL knows.
fn reportable_source(kind: Option<String>, id: Option<String>) -> Option<(String, String)> {
    kind.zip(id)
        .filter(|(_, id)| !id.parse().is_ok_and(is_local_id))
}

/// `None` for a song that must not be scrobbled.
fn scrobble_track(payload: &TrackStartedPayload) -> Option<ScrobbleTrack> {
    if payload.scrobble == Some(false) {
        return None;
    }
    Some(ScrobbleTrack {
        artist: payload.artist.clone(),
        track: payload.title.clone(),
        album: payload.album.clone(),
        album_artist: payload.album_artist.clone(),
        duration_secs: payload.duration_secs,
        track_number: payload.track_number,
        timestamp: crate::now_secs() as i64,
        chosen_by_user: payload.chosen_by_user,
        isrc: payload.isrc.clone(),
        track_id: payload.track_id,
        // A tag can hold anything.
        recording_mbid: payload
            .recording_mbid
            .as_deref()
            .and_then(|id| uuid::Uuid::parse_str(id).ok())
            .map(|id| id.to_string()),
        artist_primary: payload.artist_primary.clone(),
        artist_mbids: Vec::new(),
    })
}

#[tauri::command(rename_all = "camelCase")]
pub async fn notify_track_started(
    state: State<'_, AppState>,
    payload: TrackStartedPayload,
) -> Result<(), SoneError> {
    if state
        .private_session
        .load(std::sync::atomic::Ordering::Relaxed)
    {
        return Ok(());
    }
    let track = scrobble_track(&payload);
    state
        .tidal_reporter
        .on_track_started(
            reportable_id(payload.track_id),
            payload.duration_secs,
            reportable_source(payload.source_type, payload.source_id),
        )
        .await;
    match track {
        Some(track) => state.scrobble_manager.on_track_started(track).await,
        None => state.scrobble_manager.on_track_stopped().await,
    }
    Ok(())
}

#[tauri::command(rename_all = "camelCase")]
pub async fn notify_track_paused(state: State<'_, AppState>) -> Result<(), SoneError> {
    if state
        .private_session
        .load(std::sync::atomic::Ordering::Relaxed)
    {
        return Ok(());
    }
    state.tidal_reporter.on_pause().await;
    state.scrobble_manager.on_pause().await;
    Ok(())
}

#[tauri::command(rename_all = "camelCase")]
pub async fn notify_track_resumed(state: State<'_, AppState>) -> Result<(), SoneError> {
    if state
        .private_session
        .load(std::sync::atomic::Ordering::Relaxed)
    {
        return Ok(());
    }
    state.tidal_reporter.on_resume().await;
    state.scrobble_manager.on_resume().await;
    Ok(())
}

#[tauri::command(rename_all = "camelCase")]
pub async fn notify_track_seeked(state: State<'_, AppState>) -> Result<(), SoneError> {
    if state
        .private_session
        .load(std::sync::atomic::Ordering::Relaxed)
    {
        return Ok(());
    }
    state.tidal_reporter.on_seek().await;
    state.scrobble_manager.on_seek().await;
    Ok(())
}

#[tauri::command(rename_all = "camelCase")]
pub async fn notify_track_stopped(state: State<'_, AppState>) -> Result<(), SoneError> {
    if state
        .private_session
        .load(std::sync::atomic::Ordering::Relaxed)
    {
        return Ok(());
    }
    state.tidal_reporter.on_track_stopped().await;
    state.scrobble_manager.on_track_stopped().await;
    Ok(())
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_scrobble_status(
    state: State<'_, AppState>,
) -> Result<Vec<ProviderStatus>, SoneError> {
    Ok(state.scrobble_manager.provider_statuses().await)
}

#[tauri::command(rename_all = "camelCase")]
pub async fn get_scrobble_queue_size(state: State<'_, AppState>) -> Result<usize, SoneError> {
    Ok(state.scrobble_manager.queue_size().await)
}

#[tauri::command(rename_all = "camelCase")]
pub async fn connect_listenbrainz(
    state: State<'_, AppState>,
    token: String,
    server: Option<String>,
) -> Result<String, SoneError> {
    // The proxy carries every request, one to the user's own network included.
    let proxied = state.load_settings().is_some_and(|s| s.proxy.enabled);
    let (provider, username) = ListenBrainzProvider::connect(
        state.proxied_http.clone(),
        server.as_deref(),
        &token,
        proxied,
    )
    .await?;
    let server = provider.server();

    state
        .scrobble_manager
        .add_provider(Box::new(provider))
        .await;

    // Save credentials to settings
    state.update_settings(|s| {
        s.scrobble.listenbrainz = Some(ListenBrainzCredentials {
            token,
            username: username.clone(),
            server,
        });
    })?;

    Ok(username)
}

#[tauri::command(rename_all = "camelCase")]
pub async fn disconnect_provider(
    state: State<'_, AppState>,
    provider: String,
) -> Result<(), SoneError> {
    // Clear credentials from settings
    if !matches!(provider.as_str(), "lastfm" | "listenbrainz" | "librefm") {
        return Err(SoneError::Scrobble(format!("unknown provider: {provider}")));
    }
    state.update_settings(|s| match provider.as_str() {
        "lastfm" => s.scrobble.lastfm = None,
        "listenbrainz" => s.scrobble.listenbrainz = None,
        _ => s.scrobble.librefm = None,
    })?;

    state.scrobble_manager.remove_provider(&provider).await;
    Ok(())
}

/// Fetch a request token and return the auth URL + token for Last.fm desktop auth.
#[tauri::command(rename_all = "camelCase")]
pub async fn connect_lastfm(state: State<'_, AppState>) -> Result<AuthStartResponse, SoneError> {
    if !crate::embedded_lastfm::has_stream_keys() {
        return Err(SoneError::user_with("scrobble.notConfigured", "Last.fm"));
    }
    let http_client = state.proxied_http.clone();
    let provider = crate::scrobble::lastfm::AudioscrobblerProvider::new(
        "lastfm",
        "https://ws.audioscrobbler.com/2.0/",
        "https://www.last.fm/api/auth/",
        crate::embedded_lastfm::stream_key_a(),
        crate::embedded_lastfm::stream_key_b(),
        http_client,
    );
    let token = provider.get_token().await?;
    let url = provider.auth_url_with_token(&token);
    Ok(AuthStartResponse { url, token })
}

/// Fetch a request token and return the auth URL + token for Libre.fm desktop auth.
#[tauri::command(rename_all = "camelCase")]
pub async fn connect_librefm(state: State<'_, AppState>) -> Result<AuthStartResponse, SoneError> {
    if !crate::embedded_librefm::has_stream_keys() {
        return Err(SoneError::user_with("scrobble.notConfigured", "Libre.fm"));
    }
    let http_client = state.proxied_http.clone();
    let provider = crate::scrobble::lastfm::AudioscrobblerProvider::new(
        "librefm",
        crate::scrobble::librefm::LIBREFM_API_URL,
        "https://libre.fm/api/auth/",
        crate::embedded_librefm::stream_key_a(),
        crate::embedded_librefm::stream_key_b(),
        http_client,
    );
    let token = provider.get_token().await?;
    let url = provider.auth_url_with_token(&token);
    Ok(AuthStartResponse { url, token })
}

/// Exchange an auth token for a permanent session key.
/// The frontend calls this after the user authorizes in the browser and
/// provides the token.
#[tauri::command(rename_all = "camelCase")]
pub async fn complete_audioscrobbler_auth(
    state: State<'_, AppState>,
    provider_name: String,
    token: String,
) -> Result<String, SoneError> {
    let (api_key, api_secret, api_url, auth_base_url) = match provider_name.as_str() {
        "lastfm" => {
            if !crate::embedded_lastfm::has_stream_keys() {
                return Err(SoneError::user_with("scrobble.notConfigured", "Last.fm"));
            }
            (
                crate::embedded_lastfm::stream_key_a(),
                crate::embedded_lastfm::stream_key_b(),
                "https://ws.audioscrobbler.com/2.0/",
                "https://www.last.fm/api/auth/",
            )
        }
        "librefm" => {
            if !crate::embedded_librefm::has_stream_keys() {
                return Err(SoneError::user_with("scrobble.notConfigured", "Libre.fm"));
            }
            (
                crate::embedded_librefm::stream_key_a(),
                crate::embedded_librefm::stream_key_b(),
                crate::scrobble::librefm::LIBREFM_API_URL,
                "https://libre.fm/api/auth/",
            )
        }
        _ => {
            return Err(SoneError::Scrobble(format!(
                "Unknown provider: {provider_name}"
            )));
        }
    };

    let http_client = state.proxied_http.clone();
    let provider = crate::scrobble::lastfm::AudioscrobblerProvider::new(
        if provider_name == "lastfm" {
            "lastfm"
        } else {
            "librefm"
        },
        api_url,
        auth_base_url,
        api_key,
        api_secret,
        http_client,
    );

    let (session_key, username) = provider.get_session(&token).await?;
    provider
        .set_session(session_key.clone(), username.clone())
        .await;

    // Save credentials
    let creds = LastfmCredentials {
        session_key,
        username: username.clone(),
    };
    state.update_settings(|s| match provider_name.as_str() {
        "lastfm" => s.scrobble.lastfm = Some(creds),
        "librefm" => s.scrobble.librefm = Some(creds),
        _ => {}
    })?;

    // Register provider with the scrobble manager
    state
        .scrobble_manager
        .add_provider(Box::new(provider))
        .await;

    Ok(username)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local::LOCAL_ID_BASE;

    fn payload(extra: serde_json::Value) -> TrackStartedPayload {
        let mut payload = serde_json::json!({
            "artist": "A, B",
            "artistPrimary": "A",
            "title": "Song",
            "album": "Album",
            "albumArtist": null,
            "durationSecs": 200,
            "trackNumber": 3,
            "chosenByUser": true,
            "isrc": "USRC17607839",
            "trackId": 123,
            "sourceType": "album",
            "sourceId": "456",
        });
        let fields = extra.as_object().unwrap().clone();
        payload.as_object_mut().unwrap().extend(fields);
        serde_json::from_value(payload).unwrap()
    }

    #[test]
    fn an_online_song_is_scrobbled_as_before() {
        let track = scrobble_track(&payload(serde_json::json!({}))).unwrap();
        assert_eq!(
            (track.artist.as_str(), track.track.as_str()),
            ("A, B", "Song")
        );
        assert_eq!(track.artist_primary, "A");
        assert_eq!(track.album.as_deref(), Some("Album"));
        assert_eq!(track.isrc.as_deref(), Some("USRC17607839"));
        assert_eq!((track.track_id, track.track_number), (Some(123), Some(3)));
        assert_eq!((track.album_artist, track.recording_mbid), (None, None));
    }

    #[test]
    fn a_tagged_local_song_is_scrobbled_with_its_tags() {
        let mbid = "b1a9c0e9-d987-4042-ae91-78d6a3267d69";
        let track = scrobble_track(&payload(serde_json::json!({
            "trackId": LOCAL_ID_BASE,
            "albumArtist": "Various Artists",
            "recordingMbid": mbid,
            "scrobble": true,
        })))
        .unwrap();
        assert_eq!(track.track_id, Some(LOCAL_ID_BASE));
        assert_eq!(track.album_artist.as_deref(), Some("Various Artists"));
        assert_eq!(track.recording_mbid.as_deref(), Some(mbid));

        // Written as MusicBrainz does, to compare it with a lookup's.
        let extra = serde_json::json!({ "recordingMbid": mbid.to_uppercase() });
        let track = scrobble_track(&payload(extra)).unwrap();
        assert_eq!(track.recording_mbid.as_deref(), Some(mbid));
    }

    #[test]
    fn a_tag_that_is_no_recording_id_is_left_out() {
        for tag in ["unknown", "", "b1a9c0e9-d987-4042-ae91-78d6a3267d69/2"] {
            let extra = serde_json::json!({ "recordingMbid": tag });
            assert_eq!(
                scrobble_track(&payload(extra)).unwrap().recording_mbid,
                None
            );
        }
    }

    #[test]
    fn an_untagged_local_song_is_not_scrobbled() {
        let extra = serde_json::json!({ "trackId": LOCAL_ID_BASE, "scrobble": false });
        assert!(scrobble_track(&payload(extra)).is_none());
    }

    #[test]
    fn a_local_song_has_no_reportable_id() {
        assert_eq!(reportable_id(Some(LOCAL_ID_BASE)), None);
        assert_eq!(reportable_id(Some(123)), Some(123));
        assert_eq!(reportable_id(None), None);
    }

    #[test]
    fn a_local_source_is_not_reported() {
        let source = |t: &str, id: &str| reportable_source(Some(t.into()), Some(id.into()));
        assert_eq!(source("album", &LOCAL_ID_BASE.to_string()), None);
        for (t, id) in [
            ("album", "123"),
            ("playlist", "abb75ff9-951f"),
            ("search", "x"),
        ] {
            assert_eq!(source(t, id), Some((t.into(), id.into())));
        }
        assert_eq!(reportable_source(Some("album".into()), None), None);
    }
}
