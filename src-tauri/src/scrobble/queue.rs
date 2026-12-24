use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use crate::crypto::Crypto;
use crate::SoneError;

use super::ScrobbleTrack;

const MAX_ENTRIES: usize = 500;
const MAX_ATTEMPTS: u32 = 10;

#[derive(Serialize, Deserialize, Clone)]
struct QueueEntry {
    provider: String,
    /// The account and server it failed for; `None` if queued before those
    /// were recorded.
    #[serde(default)]
    account: Option<String>,
    track: ScrobbleTrack,
    attempts: u32,
    last_attempt: Option<i64>,
    #[serde(default)]
    queued_at: i64,
}

pub struct ScrobbleQueue {
    entries: Mutex<Vec<QueueEntry>>,
    path: PathBuf,
    crypto: Arc<Crypto>,
}

impl ScrobbleQueue {
    pub fn new(path: &Path, crypto: Arc<Crypto>) -> Self {
        let queue_path = path.to_path_buf();
        let entries = match std::fs::read(&queue_path) {
            Ok(data) => match crypto.decrypt(&data) {
                Ok(plain) => match serde_json::from_slice::<Vec<QueueEntry>>(&plain) {
                    Ok(v) => {
                        log::info!("Loaded {} scrobble queue entries from disk", v.len());
                        v
                    }
                    Err(e) => {
                        log::warn!("Failed to deserialize scrobble queue: {e}");
                        Vec::new()
                    }
                },
                Err(e) => {
                    log::warn!("Failed to decrypt scrobble queue: {e}");
                    Vec::new()
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => {
                log::warn!("Failed to read scrobble queue file: {e}");
                Vec::new()
            }
        };

        Self {
            entries: Mutex::new(entries),
            path: queue_path,
            crypto,
        }
    }

    pub async fn persist(&self) -> Result<(), SoneError> {
        let snapshot = self.entries.lock().await.clone();
        let json = serde_json::to_vec(&snapshot)?;
        let encrypted = self.crypto.encrypt(&json)?;
        let tmp_path = self.path.with_extension("bin.tmp");
        std::fs::write(&tmp_path, &encrypted)?;
        std::fs::rename(&tmp_path, &self.path)?;
        Ok(())
    }

    /// Drop all queued scrobbles and persist the now-empty queue. Used on
    /// logout to fully purge pending scrobbles.
    pub async fn clear(&self) {
        {
            let mut entries = self.entries.lock().await;
            entries.clear();
        }
        // Release the entries lock before persist() (which re-locks it).
        if let Err(e) = self.persist().await {
            log::warn!("Failed to persist cleared scrobble queue: {e}");
        }
    }

    pub async fn push(&self, provider: &str, account: &str, track: ScrobbleTrack) {
        let mut entries = self.entries.lock().await;
        entries.push(QueueEntry {
            provider: provider.to_string(),
            account: Some(account.to_string()),
            track,
            attempts: 0,
            last_attempt: None,
            queued_at: crate::now_secs() as i64,
        });

        // Cap at MAX_ENTRIES, drop oldest
        if entries.len() > MAX_ENTRIES {
            let excess = entries.len() - MAX_ENTRIES;
            log::warn!("Scrobble queue exceeded {MAX_ENTRIES} entries, dropping {excess} oldest");
            entries.drain(..excess);
        }

        drop(entries);
        if let Err(e) = self.persist().await {
            log::warn!("Failed to persist scrobble queue after push: {e}");
        }
    }

    pub async fn flush(&self) {
        if let Err(e) = self.persist().await {
            log::warn!("Failed to persist scrobble queue on flush: {e}");
        }
    }

    pub async fn len(&self) -> usize {
        self.entries.lock().await.len()
    }

    /// Remove entries for disconnected providers and entries that have exceeded
    /// the maximum retry attempts.
    pub async fn cleanup(&self, connected_providers: &[String]) {
        let now = crate::now_secs() as i64;
        let max_age_secs = 14 * 86400; // 14 days
        let mut entries = self.entries.lock().await;
        let before = entries.len();
        entries.retain(|e| {
            if e.attempts >= MAX_ATTEMPTS {
                return false;
            }
            if e.queued_at > 0 && now - e.queued_at > max_age_secs {
                return false;
            }
            connected_providers.contains(&e.provider)
        });
        let removed = before - entries.len();
        if removed > 0 {
            log::info!("Cleaned up {removed} scrobble queue entries");
            drop(entries);
            if let Err(e) = self.persist().await {
                log::warn!("Failed to persist scrobble queue after cleanup: {e}");
            }
        }
    }

    /// Drop a provider's entries that were queued for another account or
    /// server than the one now connected.
    pub async fn keep_account(&self, provider: &str, account: &str) {
        let mut entries = self.entries.lock().await;
        let before = entries.len();
        entries.retain(|e| {
            e.provider != provider || e.account.as_deref().is_none_or(|a| a == account)
        });
        let removed = before - entries.len();
        if removed > 0 {
            log::info!("Dropped {removed} scrobbles queued for another {provider} account");
            drop(entries);
            if let Err(e) = self.persist().await {
                log::warn!("Failed to persist scrobble queue after an account change: {e}");
            }
        }
    }

    /// Remove and return all entries for a given provider (with attempt counts).
    pub async fn take_for_provider(&self, provider: &str) -> Vec<(ScrobbleTrack, u32)> {
        let mut entries = self.entries.lock().await;
        let mut taken = Vec::new();
        let mut remaining = Vec::new();
        for entry in entries.drain(..) {
            if entry.provider == provider {
                taken.push((entry.track, entry.attempts));
            } else {
                remaining.push(entry);
            }
        }
        *entries = remaining;

        if !taken.is_empty() {
            drop(entries);
            if let Err(e) = self.persist().await {
                log::warn!("Failed to persist scrobble queue after take: {e}");
            }
        }

        taken
    }

    /// Re-add failed tracks. `attempted` is false when the provider could not
    /// be reached at all, which does not count against them.
    pub async fn requeue(
        &self,
        provider: &str,
        account: Option<&str>,
        tracks: Vec<(ScrobbleTrack, u32)>,
        attempted: bool,
    ) {
        if tracks.is_empty() {
            return;
        }
        let now = crate::now_secs() as i64;
        let mut entries = self.entries.lock().await;
        for (track, prev_attempts) in tracks {
            entries.push(QueueEntry {
                provider: provider.to_string(),
                account: account.map(str::to_string),
                track,
                attempts: prev_attempts + u32::from(attempted),
                last_attempt: Some(now),
                queued_at: now,
            });
        }

        // Cap at MAX_ENTRIES
        if entries.len() > MAX_ENTRIES {
            let excess = entries.len() - MAX_ENTRIES;
            log::warn!(
                "Scrobble queue exceeded {MAX_ENTRIES} entries after requeue, dropping {excess} oldest"
            );
            entries.drain(..excess);
        }

        drop(entries);
        if let Err(e) = self.persist().await {
            log::warn!("Failed to persist scrobble queue after requeue: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(name: &str) -> ScrobbleTrack {
        ScrobbleTrack {
            artist: "A".to_string(),
            track: name.to_string(),
            album: None,
            album_artist: None,
            duration_secs: 200,
            track_number: None,
            timestamp: 0,
            chosen_by_user: true,
            isrc: None,
            track_id: None,
            recording_mbid: None,
            artist_primary: "A".to_string(),
            artist_mbids: vec![],
        }
    }

    fn queue(dir: &tempfile::TempDir, crypto: &Arc<Crypto>) -> ScrobbleQueue {
        ScrobbleQueue::new(&dir.path().join("queue.bin"), crypto.clone())
    }

    async fn names(queue: &ScrobbleQueue) -> Vec<(String, String)> {
        let entries = queue.entries.lock().await;
        entries
            .iter()
            .map(|e| (e.provider.clone(), e.track.track.clone()))
            .collect()
    }

    #[tokio::test]
    async fn another_account_or_server_drops_what_was_queued_for_the_old_one() {
        let dir = tempfile::tempdir().unwrap();
        let crypto = Arc::new(Crypto::for_tests());
        let queue = queue(&dir, &crypto);
        queue
            .push("listenbrainz", "me@http://home", track("home"))
            .await;
        queue.push("listenbrainz", "me@", track("public")).await;
        queue.push("lastfm", "me@", track("lastfm")).await;

        queue.keep_account("listenbrainz", "me@").await;

        let kept = [("listenbrainz", "public"), ("lastfm", "lastfm")]
            .map(|(p, t)| (p.to_string(), t.to_string()));
        assert_eq!(names(&queue).await, kept);
        assert_eq!(names(&self::queue(&dir, &crypto)).await, kept);
    }

    #[tokio::test]
    async fn scrobbles_queued_before_accounts_were_recorded_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let old = r#"[{"provider":"listenbrainz","track":{"artist":"A","track":"old",
            "duration_secs":200,"timestamp":0,"chosen_by_user":true},"attempts":2,"last_attempt":null}]"#;
        let crypto = Arc::new(Crypto::for_tests());
        let stored = crypto.encrypt(old.as_bytes()).unwrap();
        std::fs::write(dir.path().join("queue.bin"), stored).unwrap();
        let queue = queue(&dir, &crypto);

        queue.keep_account("listenbrainz", "me@").await;

        assert_eq!(names(&queue).await.len(), 1);
    }

    #[tokio::test]
    async fn only_an_answered_retry_counts_as_an_attempt() {
        let dir = tempfile::tempdir().unwrap();
        let queue = queue(&dir, &Arc::new(Crypto::for_tests()));
        queue.push("listenbrainz", "me@", track("song")).await;

        for _ in 0..MAX_ATTEMPTS + 2 {
            let pending = queue.take_for_provider("listenbrainz").await;
            queue
                .requeue("listenbrainz", Some("me@"), pending, false)
                .await;
        }
        queue.cleanup(&["listenbrainz".to_string()]).await;
        assert_eq!(queue.len().await, 1);

        for _ in 0..MAX_ATTEMPTS {
            let pending = queue.take_for_provider("listenbrainz").await;
            queue
                .requeue("listenbrainz", Some("me@"), pending, true)
                .await;
        }
        queue.cleanup(&["listenbrainz".to_string()]).await;
        assert_eq!(queue.len().await, 0);
    }
}
