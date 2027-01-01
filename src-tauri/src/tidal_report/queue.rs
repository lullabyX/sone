//! Encrypted, disk-persisted outbox for play-report events that failed to send
//! (offline / transient errors). Stores only the frozen MessageBody — the
//! Headers attribute carries the access token and is rebuilt at send time.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use crate::crypto::Crypto;
use crate::SoneError;

const MAX_ENTRIES: usize = 500;
const MAX_ATTEMPTS: u32 = 10;
const MAX_AGE_SECS: i64 = 14 * 86400;

#[derive(Serialize, Deserialize, Clone)]
struct QueueEntry {
    body: String,
    attempts: u32,
    queued_at: i64,
    /// Being sent right now. It stays in the file until `finish_batch`, so
    /// quitting meanwhile does not lose it.
    #[serde(skip)]
    sending: bool,
}

pub struct ReportQueue {
    entries: Mutex<Vec<QueueEntry>>,
    path: PathBuf,
    crypto: Arc<Crypto>,
}

impl ReportQueue {
    pub fn new(path: &Path, crypto: Arc<Crypto>) -> Self {
        let entries = match std::fs::read(path) {
            Ok(data) => crypto
                .decrypt(&data)
                .ok()
                .and_then(|plain| serde_json::from_slice::<Vec<QueueEntry>>(&plain).ok())
                .unwrap_or_default(),
            Err(_) => Vec::new(),
        };
        if !entries.is_empty() {
            log::info!("Loaded {} tidal-report queue entries", entries.len());
        }
        Self {
            entries: Mutex::new(entries),
            path: path.to_path_buf(),
            crypto,
        }
    }

    async fn persist(&self) {
        let snapshot = self.entries.lock().await.clone();
        let write = || -> Result<(), SoneError> {
            let json = serde_json::to_vec(&snapshot)?;
            let encrypted = self.crypto.encrypt(&json)?;
            let tmp = self.path.with_extension("bin.tmp");
            std::fs::write(&tmp, &encrypted)?;
            std::fs::rename(&tmp, &self.path)?;
            Ok(())
        };
        if let Err(e) = write() {
            log::warn!("Failed to persist tidal-report queue: {e}");
        }
    }

    pub async fn len(&self) -> usize {
        self.entries.lock().await.len()
    }

    /// Up to `max` non-expired entries (with attempt counts), to be sent,
    /// dropping any that exceeded the age/attempt caps. They stay queued until
    /// `finish_batch`.
    pub async fn take_batch(&self, max: usize) -> Vec<(String, u32)> {
        let now = crate::now_secs() as i64;
        let mut entries = self.entries.lock().await;
        entries.retain(|e| e.attempts < MAX_ATTEMPTS && now - e.queued_at <= MAX_AGE_SECS);
        entries
            .iter_mut()
            .filter(|e| !e.sending)
            .take(max)
            .map(|e| {
                e.sending = true;
                (e.body.clone(), e.attempts)
            })
            .collect()
    }

    /// Drops the batch `take_batch` returned, once it was accepted or its
    /// failures were queued again.
    pub async fn finish_batch(&self) {
        self.entries.lock().await.retain(|e| !e.sending);
        self.persist().await;
    }

    /// Re-add failed entries with incremented attempt counts.
    pub async fn requeue(&self, items: Vec<(String, u32)>) {
        if items.is_empty() {
            return;
        }
        let now = crate::now_secs() as i64;
        {
            let mut entries = self.entries.lock().await;
            for (body, attempts) in items {
                if attempts + 1 >= MAX_ATTEMPTS {
                    continue;
                }
                entries.push(QueueEntry {
                    body,
                    attempts: attempts + 1,
                    queued_at: now,
                    sending: false,
                });
            }
            if entries.len() > MAX_ENTRIES {
                let excess = entries.len() - MAX_ENTRIES;
                entries.drain(..excess);
            }
        }
        self.persist().await;
    }

    pub async fn clear(&self) {
        self.entries.lock().await.clear();
        self.persist().await;
    }

    pub async fn flush(&self) {
        self.persist().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_batch_being_sent_stays_in_the_file_until_it_is_finished() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("queue.bin");
        let crypto = Arc::new(Crypto::for_tests());
        let queue = ReportQueue::new(&path, crypto.clone());
        queue
            .requeue(vec![("a".into(), 0), ("b".into(), 0)])
            .await;

        let batch = queue.take_batch(1).await;
        assert_eq!(batch, [("a".to_string(), 1)]);
        // Another play that failed meanwhile writes the file too.
        queue.requeue(vec![("c".into(), 0)]).await;
        assert_eq!(ReportQueue::new(&path, crypto.clone()).len().await, 3);

        queue.finish_batch().await;
        assert_eq!(ReportQueue::new(&path, crypto).len().await, 2);
        assert_eq!(queue.take_batch(5).await.len(), 2);
    }
}
