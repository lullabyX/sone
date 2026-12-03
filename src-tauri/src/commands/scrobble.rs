use serde::{Deserialize, Serialize};
use tauri::State;

use crate::scrobble::details::ListenDetails;
use crate::scrobble::listenbrainz::{self, ListenBrainzProvider};
use crate::scrobble::{ProviderStatus, ScrobbleTrack};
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
    /// The name of the container the queue was filled from, for the
    /// playback details of a listen.
    #[serde(default)]
    pub source_name: Option<String>,
    /// Whether shuffle was on when the track came up.
    #[serde(default)]
    pub shuffle: Option<bool>,
    /// The album's cover image on TIDAL.
    #[serde(default)]
    pub cover_url: Option<String>,
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

#[tauri::command(rename_all = "camelCase")]
pub async fn notify_track_started(
    state: State<'_, AppState>,
    payload: TrackStartedPayload,
) -> Result<(), SoneError> {
    let details = ListenDetails {
        shuffle: payload.shuffle,
        queue_source: payload
            .source_name
            .map(|name| name.trim().to_string())
            .filter(|name| !name.is_empty()),
        ..ListenDetails::default()
    };
    let source = match (payload.source_type, payload.source_id) {
        (Some(t), Some(id)) => Some((t, id)),
        _ => None,
    };
    let track = ScrobbleTrack {
        artist: payload.artist,
        track: payload.title,
        album: payload.album,
        album_artist: payload.album_artist,
        duration_secs: payload.duration_secs,
        track_number: payload.track_number,
        timestamp: crate::now_secs() as i64,
        chosen_by_user: payload.chosen_by_user,
        isrc: payload.isrc,
        track_id: payload.track_id,
        recording_mbid: None,
        artist_primary: payload.artist_primary,
        artist_mbids: Vec::new(),
        cover_url: payload.cover_url,
        details: Some(details),
    };
    state
        .tidal_reporter
        .on_track_started(payload.track_id, payload.duration_secs, source)
        .await;
    state.scrobble_manager.on_track_started(track).await;
    Ok(())
}

#[tauri::command(rename_all = "camelCase")]
pub async fn notify_track_paused(state: State<'_, AppState>) -> Result<(), SoneError> {
    state.tidal_reporter.on_pause().await;
    state.scrobble_manager.on_pause().await;
    Ok(())
}

#[tauri::command(rename_all = "camelCase")]
pub async fn notify_track_resumed(state: State<'_, AppState>) -> Result<(), SoneError> {
    state.tidal_reporter.on_resume().await;
    state.scrobble_manager.on_resume().await;
    Ok(())
}

#[tauri::command(rename_all = "camelCase")]
pub async fn notify_track_seeked(state: State<'_, AppState>) -> Result<(), SoneError> {
    state.tidal_reporter.on_seek().await;
    state.scrobble_manager.on_seek(None).await;
    Ok(())
}

#[tauri::command(rename_all = "camelCase")]
pub async fn notify_track_stopped(state: State<'_, AppState>) -> Result<(), SoneError> {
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

/// Links ListenBrainz, or a ListenBrainz-compatible server of the user's own
/// such as Tapedeck, Maloja or Koito when `server` names one.
#[tauri::command(rename_all = "camelCase")]
pub async fn connect_listenbrainz(
    state: State<'_, AppState>,
    token: String,
    server: Option<String>,
) -> Result<String, SoneError> {
    let server = listenbrainz::custom_server(server.as_deref());
    // Validation needs a live client, so a blocked proxy fails the connect
    // outright rather than reaching ListenBrainz directly.
    let client = state
        .proxied_http
        .client()
        .map_err(|e| SoneError::ProxyBlocked { reason: e.cause })?;
    let api_base = listenbrainz::api_root(server.as_deref());
    let username = ListenBrainzProvider::validate_token(&client, &api_base, &token).await?;

    // Create and register the provider. Playback details start off, so a
    // public server never hears a device name unasked.
    let provider = ListenBrainzProvider::new(state.proxied_http.clone(), server.as_deref(), false);
    provider.set_token(token.clone(), username.clone()).await;
    state
        .scrobble_manager
        .add_provider(Box::new(provider))
        .await;

    // Save credentials to settings
    if let Some(mut settings) = state.load_settings() {
        settings.scrobble.listenbrainz = Some(ListenBrainzCredentials {
            token,
            username: username.clone(),
            server,
            details: false,
        });
        state.save_settings(&settings)?;
    }

    Ok(username)
}

/// Turns on or off sending each listen's playback details (audio format,
/// output device, shuffle and play position) to a provider that can carry
/// them, for a server such as Tapedeck that reads them.
#[tauri::command(rename_all = "camelCase")]
pub async fn set_scrobble_details(
    state: State<'_, AppState>,
    provider: String,
    enabled: bool,
) -> Result<(), SoneError> {
    if provider != "listenbrainz" {
        return Err(SoneError::Scrobble(format!(
            "{provider} cannot carry playback details"
        )));
    }
    if let Some(mut settings) = state.load_settings() {
        if let Some(creds) = settings.scrobble.listenbrainz.as_mut() {
            creds.details = enabled;
            state.save_settings(&settings)?;
        }
    }
    state.scrobble_manager.set_details(&provider, enabled).await;
    Ok(())
}

#[tauri::command(rename_all = "camelCase")]
pub async fn disconnect_provider(
    state: State<'_, AppState>,
    provider: String,
) -> Result<(), SoneError> {
    // Clear credentials from settings
    if let Some(mut settings) = state.load_settings() {
        match provider.as_str() {
            "lastfm" => settings.scrobble.lastfm = None,
            "listenbrainz" => settings.scrobble.listenbrainz = None,
            "librefm" => settings.scrobble.librefm = None,
            _ => {
                return Err(SoneError::Scrobble(format!("unknown provider: {provider}")));
            }
        }
        state.save_settings(&settings)?;
    }

    state.scrobble_manager.remove_provider(&provider).await;
    Ok(())
}

/// Fetch a request token and return the auth URL + token for Last.fm desktop auth.
#[tauri::command(rename_all = "camelCase")]
pub async fn connect_lastfm(state: State<'_, AppState>) -> Result<AuthStartResponse, SoneError> {
    if !crate::embedded_lastfm::has_stream_keys() {
        return Err(SoneError::Scrobble("Last.fm not configured".into()));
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
        return Err(SoneError::Scrobble("Libre.fm not configured".into()));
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
                return Err(SoneError::Scrobble("Last.fm not configured".into()));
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
                return Err(SoneError::Scrobble("Libre.fm not configured".into()));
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
    if let Some(mut settings) = state.load_settings() {
        let creds = LastfmCredentials {
            session_key,
            username: username.clone(),
        };
        match provider_name.as_str() {
            "lastfm" => settings.scrobble.lastfm = Some(creds),
            "librefm" => settings.scrobble.librefm = Some(creds),
            _ => {}
        }
        state.save_settings(&settings)?;
    }

    // Register provider with the scrobble manager
    state
        .scrobble_manager
        .add_provider(Box::new(provider))
        .await;

    Ok(username)
}
