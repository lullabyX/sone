pub mod client;
pub mod discovery;
pub mod encoder;
pub mod protocol;
pub mod rules;
pub mod session;
pub mod stream_host;
pub mod stream_server;
pub mod tap;
#[cfg(test)]
pub mod test_util;

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use discovery::CastDeviceInfo;
use rules::{RunKey, TrackMeta};
use session::CastSession;
use stream_host::StreamHosts;
use stream_server::StreamServer;

const META_CAPACITY: usize = 200;

#[derive(Default)]
pub struct CastManager {
    pub devices: Mutex<Vec<CastDeviceInfo>>,
    pub session: Mutex<Option<Arc<CastSession>>>,
    pub meta: Arc<Mutex<HashMap<u64, TrackMeta>>>,
    /// Track ids in `meta`, least recently remembered first.
    meta_order: Mutex<VecDeque<u64>>,
    pub run: Mutex<Option<RunKey>>,
    /// Started on the first connect and kept for the app's lifetime.
    pub server: tokio::sync::OnceCell<Arc<StreamServer>>,
    pub stream_hosts: Arc<StreamHosts>,
    /// Held while connecting or disconnecting, so one switch ends before the next.
    pub switching: tokio::sync::Mutex<()>,
}

impl CastManager {
    pub fn is_casting(&self) -> bool {
        self.session.lock().unwrap().is_some()
    }

    pub fn session(&self) -> Option<Arc<CastSession>> {
        self.session.lock().unwrap().clone()
    }

    pub fn remember_meta(&self, meta: TrackMeta) {
        let mut order = self.meta_order.lock().unwrap();
        let mut map = self.meta.lock().unwrap();
        order.retain(|&id| id != meta.track_id);
        order.push_back(meta.track_id);
        map.insert(meta.track_id, meta);
        while order.len() > META_CAPACITY {
            if let Some(oldest) = order.pop_front() {
                map.remove(&oldest);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(track_id: u64, title: &str) -> TrackMeta {
        TrackMeta {
            track_id,
            title: title.into(),
            artist: "Singer".into(),
            album: "Record".into(),
            album_id: None,
            art_url: None,
        }
    }

    #[test]
    fn remember_meta_keeps_the_last_200() {
        let cast = CastManager::default();
        for id in 0..200 {
            cast.remember_meta(meta(id, "Song"));
        }
        cast.remember_meta(meta(0, "Again"));
        cast.remember_meta(meta(200, "Song"));
        cast.remember_meta(meta(201, "Song"));
        let map = cast.meta.lock().unwrap();
        assert_eq!(map.len(), 200);
        assert_eq!(
            map[&0].title, "Again",
            "remembering again refreshes the entry"
        );
        assert!(!map.contains_key(&1) && !map.contains_key(&2));
        assert!(map.contains_key(&3) && map.contains_key(&201));
    }

    #[test]
    fn not_casting_without_a_session() {
        let cast = CastManager::default();
        assert!(!cast.is_casting());
        assert!(cast.session().is_none());
    }
}
