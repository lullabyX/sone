use crate::discord_ipc::SoneDiscordClient;
use discord_rich_presence::error::Error;
use discord_rich_presence::{activity, DiscordIpc};
use std::sync::mpsc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const APPLICATION_ID: &str = "1482171472167436308";

/// SONE logo drawn as the small badge over the album art's corner.
const SONE_LOGO_URL: &str = "https://raw.githubusercontent.com/lullabyX/sone/master/sone.png";

/// How often an idle Discord thread retries, or re-publishes to notice that
/// the connection has gone away.
const RECONNECT_INTERVAL: Duration = Duration::from_secs(30);

pub enum DiscordCommand {
    SetMetadata {
        title: String,
        artist: String,
        album: String,
        art_url: String,
        duration_secs: f64,
        url: String,
        quality_text: String,
        /// A song from the user's own files, which has no online cover or page.
        local: bool,
    },
    SetPlaying {
        is_playing: bool,
        position_secs: f64,
    },
    Stop,
    Seeked {
        position_secs: f64,
    },
    SetStatusText {
        text: String,
    },
    Connect,
    Disconnect,
}

pub struct DiscordHandle {
    tx: mpsc::Sender<DiscordCommand>,
}

#[derive(Default)]
struct CurrentActivity {
    title: String,
    artist: String,
    album: String,
    art_url: String,
    duration_secs: f64,
    url: String,
    quality_text: String,
    local: bool,
    status_text: String,
    is_playing: bool,
    play_start_epoch: i64,
}

impl DiscordHandle {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel::<DiscordCommand>();

        std::thread::spawn(move || {
            let mut client = SoneDiscordClient::new(APPLICATION_ID);

            let mut connected = false;
            let mut want_connected = false;
            // Set once a connect failure has been logged, cleared on the next
            // success, so the 30s tick reports state *transitions* rather than
            // repeating the same line twice a minute forever.
            let mut logged_failure = false;
            let mut current = CurrentActivity::default();

            // Try to establish or re-establish the IPC connection.
            // Always creates a fresh client to avoid stale socket issues.
            let try_connect = |client: &mut SoneDiscordClient,
                               connected: &mut bool,
                               logged_failure: &mut bool|
             -> bool {
                if *connected {
                    return true;
                }
                *client = SoneDiscordClient::new(APPLICATION_ID);
                match client.connect() {
                    Ok(()) => {
                        *connected = true;
                        *logged_failure = false;
                        log::info!("Discord Rich Presence connected");
                        true
                    }
                    Err(e) => {
                        if !*logged_failure {
                            *logged_failure = true;
                            // No socket at all just means Discord is not
                            // running, the normal state for most users.
                            if matches!(e, Error::IPCNotFound) {
                                log::debug!("Discord IPC socket not present");
                            } else {
                                log::warn!("Failed to connect Discord IPC: {e}");
                            }
                        }
                        false
                    }
                }
            };

            loop {
                // Only wake on a timer when there is something to retry or
                // re-verify; otherwise block so a disabled or idle integration
                // costs nothing.
                let cmd = if want_connected {
                    match rx.recv_timeout(RECONNECT_INTERVAL) {
                        Ok(cmd) => cmd,
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            if !connected {
                                // Discord may have started after we did.
                                if try_connect(&mut client, &mut connected, &mut logged_failure)
                                    && current.is_playing
                                    && !current.title.is_empty()
                                    && publish_activity(&mut client, &current).is_err()
                                {
                                    client.close().ok();
                                    connected = false;
                                }
                            } else if current.is_playing && !current.title.is_empty() {
                                // Re-publishing is the only way we learn the
                                // socket died: a write to a departed Discord
                                // fails. One update per 30s is well inside
                                // every documented SET_ACTIVITY rate limit.
                                if publish_activity(&mut client, &current).is_err() {
                                    client.close().ok();
                                    connected = false;
                                }
                            }
                            continue;
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                } else {
                    match rx.recv() {
                        Ok(cmd) => cmd,
                        Err(_) => break,
                    }
                };

                match cmd {
                    DiscordCommand::Connect => {
                        want_connected = true;
                        try_connect(&mut client, &mut connected, &mut logged_failure);
                        if connected
                            && current.is_playing
                            && !current.title.is_empty()
                            && publish_activity(&mut client, &current).is_err()
                        {
                            client.close().ok();
                            connected = false;
                        }
                    }
                    DiscordCommand::Disconnect => {
                        want_connected = false;
                        if connected {
                            client.clear_activity().ok();
                            client.close().ok();
                            connected = false;
                            log::info!("Discord Rich Presence disconnected");
                        }
                    }
                    DiscordCommand::SetMetadata {
                        title,
                        artist,
                        album,
                        art_url,
                        duration_secs,
                        url,
                        quality_text,
                        local,
                    } => {
                        current.title = title;
                        current.artist = artist;
                        current.album = album;
                        current.art_url = art_url;
                        current.duration_secs = duration_secs;
                        current.url = url;
                        current.quality_text = quality_text;
                        current.local = local;

                        if current.is_playing {
                            current.play_start_epoch = now_epoch_secs();
                        }

                        if want_connected {
                            try_connect(&mut client, &mut connected, &mut logged_failure);
                            if connected && publish_activity(&mut client, &current).is_err() {
                                client.close().ok();
                                connected = false;
                            }
                        }
                    }
                    DiscordCommand::SetPlaying {
                        is_playing: playing,
                        position_secs,
                    } => {
                        current.is_playing = playing;

                        if playing {
                            current.play_start_epoch = now_epoch_secs() - position_secs as i64;
                        }

                        if want_connected {
                            try_connect(&mut client, &mut connected, &mut logged_failure);
                            if connected {
                                let failed = if !playing {
                                    client.clear_activity().is_err()
                                } else {
                                    publish_activity(&mut client, &current).is_err()
                                };
                                if failed {
                                    client.close().ok();
                                    connected = false;
                                }
                            }
                        }
                    }
                    DiscordCommand::SetStatusText { text } => {
                        current.status_text = text;
                        if want_connected
                            && connected
                            && current.is_playing
                            && !current.title.is_empty()
                            && publish_activity(&mut client, &current).is_err()
                        {
                            client.close().ok();
                            connected = false;
                        }
                    }
                    DiscordCommand::Stop => {
                        current.title.clear();
                    }
                    DiscordCommand::Seeked { position_secs } => {
                        if current.is_playing {
                            current.play_start_epoch = now_epoch_secs() - position_secs as i64;
                            if want_connected
                                && connected
                                && publish_activity(&mut client, &current).is_err()
                            {
                                client.close().ok();
                                connected = false;
                            }
                        }
                    }
                }
            }

            // Channel closed — clean up
            if connected {
                client.clear_activity().ok();
                client.close().ok();
            }
        });

        Self { tx }
    }

    pub fn send(&self, cmd: DiscordCommand) {
        self.tx.send(cmd).ok();
    }
}

fn now_epoch_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn publish_activity(client: &mut SoneDiscordClient, current: &CurrentActivity) -> Result<(), ()> {
    if let Err(e) = client.set_activity(build_activity(current)) {
        log::warn!("Failed to set Discord activity: {e}");
        return Err(());
    }
    Ok(())
}

fn build_activity(current: &CurrentActivity) -> activity::Activity<'static> {
    let state_text = if current.artist.is_empty() {
        current.album.clone()
    } else if current.album.is_empty() {
        format!("by {}", current.artist)
    } else {
        format!("by {} on {}", current.artist, current.album)
    };

    let mut act = activity::Activity::new()
        .activity_type(activity::ActivityType::Listening)
        .details(current.title.clone())
        .state(state_text);

    if !current.status_text.trim().is_empty() {
        let custom_name = render_status_text(
            &current.status_text,
            &current.title,
            &current.artist,
            &current.album,
        );
        if !custom_name.trim().is_empty() {
            act = act.name(custom_name);
        }
    }

    // Timestamps: show elapsed time while playing
    let timestamps;
    if current.is_playing && current.play_start_epoch > 0 {
        timestamps = if current.duration_secs > 0.0 {
            activity::Timestamps::new()
                .start(current.play_start_epoch)
                .end(current.play_start_epoch + current.duration_secs as i64)
        } else {
            activity::Timestamps::new().start(current.play_start_epoch)
        };
        act = act.timestamps(timestamps);
    }

    // Album art + quality hover text
    let assets;
    if current.local {
        assets = activity::Assets::new()
            .large_image(SONE_LOGO_URL)
            .large_text("SONE");
        act = act.assets(assets);
    } else if !current.art_url.is_empty() {
        let mut a = activity::Assets::new()
            .large_image(current.art_url.clone())
            .small_image(SONE_LOGO_URL)
            .small_text("SONE for TIDAL");
        if !current.quality_text.is_empty() {
            a = a.large_text(current.quality_text.clone());
        }
        assets = a;
        act = act.assets(assets);
    }

    // "Listen on TIDAL" button
    let buttons;
    if !current.local && !current.url.is_empty() {
        buttons = vec![activity::Button::new(
            "Listen on TIDAL",
            current.url.clone(),
        )];
        act = act.buttons(buttons);
    }

    act
}

fn render_status_text(template: &str, title: &str, artist: &str, album: &str) -> String {
    template
        .replace("{track}", title)
        .replace("{artist}", artist)
        .replace("{album}", album)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn playing() -> CurrentActivity {
        CurrentActivity {
            title: "Song".into(),
            artist: "Artist".into(),
            album: "Album".into(),
            art_url: "https://resources.tidal.com/images/ab/cd/320x320.jpg".into(),
            duration_secs: 200.0,
            url: "tidal://track/123".into(),
            quality_text: "24-BIT 96KHZ FLAC".into(),
            local: false,
            status_text: "{track} - {artist}".into(),
            is_playing: true,
            play_start_epoch: 1000,
        }
    }

    fn sent(current: &CurrentActivity) -> Value {
        serde_json::to_value(build_activity(current)).unwrap()
    }

    #[test]
    fn an_online_song_keeps_its_cover_badge_and_button() {
        assert_eq!(
            sent(&playing()),
            json!({
                "name": "Song - Artist",
                "type": 2,
                "details": "Song",
                "state": "by Artist on Album",
                "timestamps": { "start": 1000, "end": 1200 },
                "assets": {
                    "large_image": "https://resources.tidal.com/images/ab/cd/320x320.jpg",
                    "large_text": "24-BIT 96KHZ FLAC",
                    "small_image": SONE_LOGO_URL,
                    "small_text": "SONE for TIDAL",
                },
                "buttons": [{ "label": "Listen on TIDAL", "url": "tidal://track/123" }],
            })
        );
        let coverless = CurrentActivity {
            art_url: String::new(),
            ..playing()
        };
        assert!(sent(&coverless).get("assets").is_none());
    }

    #[test]
    fn a_local_song_shows_the_logo_and_no_button() {
        let expected = json!({
            "name": "Song - Artist",
            "type": 2,
            "details": "Song",
            "state": "by Artist on Album",
            "timestamps": { "start": 1000, "end": 1200 },
            "assets": { "large_image": SONE_LOGO_URL, "large_text": "SONE" },
        });
        // Whatever addresses come along with it.
        let with_addresses = CurrentActivity {
            local: true,
            ..playing()
        };
        assert_eq!(sent(&with_addresses), expected);
        let without = CurrentActivity {
            art_url: String::new(),
            url: String::new(),
            ..with_addresses
        };
        assert_eq!(sent(&without), expected);
    }
}
