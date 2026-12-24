//! Lets browsing pages load without waiting for the client mutex, on a
//! read-only copy of the login.

use std::sync::{Arc, Mutex as StdMutex, MutexGuard, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::Instant;

use futures_util::future::BoxFuture;
use tokio::sync::{Mutex, Semaphore};

use crate::language::read_locale;
use crate::proxy_http::ProxiedHttp;
use crate::rate_gate::RateGate;
use crate::tidal_api::TidalClient;
use crate::SoneError;

const MAX_PARALLEL_PAGES: usize = 3;
const MAX_PARALLEL_LISTS: usize = 2;

/// No `Debug`: it holds a token.
#[derive(Clone)]
pub struct BrowseSession {
    pub user_id: u64,
    pub access_token: String,
    pub country_code: String,
    account: u64,
}

#[derive(Default)]
struct Slot {
    session: Option<BrowseSession>,
    last_account: u64,
}

/// The confirmed login, readable without the client mutex. Empty whenever the
/// login is in doubt.
#[derive(Default)]
pub struct BrowseSlot(RwLock<Slot>);

impl BrowseSlot {
    pub fn get(&self) -> Option<BrowseSession> {
        self.read().session.clone()
    }

    /// The same user while open keeps the account number; anything else gets a
    /// new one.
    pub fn open(&self, user_id: u64, access_token: &str, country_code: &str) {
        let mut slot = self.write();
        let account = match &slot.session {
            Some(s) if s.user_id == user_id => s.account,
            _ => slot.last_account + 1,
        };
        slot.last_account = account;
        slot.session = Some(BrowseSession {
            user_id,
            access_token: access_token.to_string(),
            country_code: country_code.to_string(),
            account,
        });
    }

    /// Swap the token after a refresh. Does nothing while closed.
    pub fn renew(&self, access_token: &str) {
        if let Some(s) = &mut self.write().session {
            s.access_token = access_token.to_string();
        }
    }

    pub fn close(&self) {
        self.write().session = None;
    }

    pub fn is_current(&self, session: &BrowseSession) -> bool {
        self.read()
            .session
            .as_ref()
            .is_some_and(|s| s.account == session.account)
    }

    fn read(&self) -> RwLockReadGuard<'_, Slot> {
        self.0.read().unwrap_or_else(|p| p.into_inner())
    }

    fn write(&self) -> RwLockWriteGuard<'_, Slot> {
        self.0.write().unwrap_or_else(|p| p.into_inner())
    }
}

fn log_read(started: Instant, what: &str, path: &str) {
    log::debug!(
        "[browse] {what} read took {} ms ({path})",
        started.elapsed().as_millis()
    );
}

/// `SONE_PARALLEL_PAGES=0` sends every page through the queue.
pub fn parallel_pages_enabled(value: Option<&str>) -> bool {
    value != Some("0")
}

pub struct BrowseLane {
    slot: Arc<BrowseSlot>,
    http: ProxiedHttp,
    gate: Arc<RateGate>,
    locale: Arc<RwLock<&'static str>>,
    pages: Semaphore,
    lists: Semaphore,
    edits: StdMutex<Edits>,
    enabled: bool,
}

#[derive(Clone, Copy, Default)]
struct Edits {
    pending: usize,
    started: u64,
}

/// Held for the whole of an edit command. A marker, not a lock.
pub struct EditMark<'a>(&'a BrowseLane);

impl Drop for EditMark<'_> {
    fn drop(&mut self) {
        self.0.edits().pending -= 1;
    }
}

impl BrowseLane {
    pub fn new(
        client: &TidalClient,
        http: ProxiedHttp,
        locale: Arc<RwLock<&'static str>>,
        enabled: bool,
    ) -> Self {
        Self {
            slot: client.browse_slot(),
            http,
            gate: client.gate(),
            locale,
            pages: Semaphore::new(MAX_PARALLEL_PAGES),
            lists: Semaphore::new(MAX_PARALLEL_LISTS),
            edits: StdMutex::default(),
            enabled,
        }
    }

    fn edits(&self) -> MutexGuard<'_, Edits> {
        self.edits.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Mark an edit before it joins the queue, so no list can overtake it.
    pub fn begin_edit(&self) -> EditMark<'_> {
        let mut edits = self.edits();
        edits.pending += 1;
        edits.started += 1;
        drop(edits);
        EditMark(self)
    }

    /// Run a page read on the copy of the login. Any doubt about that login
    /// sends it through the queue instead, so `f` may run twice.
    pub async fn run<T, F>(&self, queue: &Mutex<TidalClient>, f: F) -> Result<T, SoneError>
    where
        T: Send,
        F: for<'a> Fn(&'a mut TidalClient) -> BoxFuture<'a, Result<T, SoneError>> + Send + Sync,
    {
        self.run_in(&self.pages, false, "page", queue, f)
            .await
            .map(|(value, _)| value)
    }

    /// Like `run`, with the locale the page came in, to save it under: the
    /// language can change while it loads.
    pub async fn run_localized<T, F>(
        &self,
        queue: &Mutex<TidalClient>,
        f: F,
    ) -> Result<(T, &'static str), SoneError>
    where
        T: Send,
        F: for<'a> Fn(&'a mut TidalClient) -> BoxFuture<'a, Result<T, SoneError>> + Send + Sync,
    {
        self.run_in(&self.pages, false, "page", queue, f).await
    }

    /// Like `run`, for a list the user can edit: a result that overlapped an
    /// edit is read again behind it.
    pub async fn run_list<T, F>(&self, queue: &Mutex<TidalClient>, f: F) -> Result<T, SoneError>
    where
        T: Send,
        F: for<'a> Fn(&'a mut TidalClient) -> BoxFuture<'a, Result<T, SoneError>> + Send + Sync,
    {
        self.run_in(&self.lists, true, "list", queue, f)
            .await
            .map(|(value, _)| value)
    }

    /// Like `run_list`, but edits don't matter: the UI re-applies its own.
    pub async fn run_lookup<T, F>(&self, queue: &Mutex<TidalClient>, f: F) -> Result<T, SoneError>
    where
        T: Send,
        F: for<'a> Fn(&'a mut TidalClient) -> BoxFuture<'a, Result<T, SoneError>> + Send + Sync,
    {
        self.run_in(&self.lists, false, "lookup", queue, f)
            .await
            .map(|(value, _)| value)
    }

    async fn run_in<T, F>(
        &self,
        slots: &Semaphore,
        check_edits: bool,
        what: &str,
        queue: &Mutex<TidalClient>,
        f: F,
    ) -> Result<(T, &'static str), SoneError>
    where
        T: Send,
        F: for<'a> Fn(&'a mut TidalClient) -> BoxFuture<'a, Result<T, SoneError>> + Send + Sync,
    {
        let started = Instant::now();
        if self.enabled && self.slot.get().is_some() {
            let _permit = slots.acquire().await;
            let before = *self.edits();
            let edit_pending = check_edits && before.pending > 0;
            // Read again: the login may have changed while waiting.
            if let Some(session) = self.slot.get().filter(|_| !edit_pending) {
                let mut client =
                    TidalClient::read_only(self.http.clone(), self.gate.clone(), &session);
                client.locale = read_locale(&self.locale);
                let result = f(&mut client).await;
                let edited = check_edits && self.edits().started != before.started;
                if !edited && !client.was_rejected() && self.slot.is_current(&session) {
                    log_read(started, what, "parallel");
                    return result.map(|value| (value, client.locale));
                }
            }
        }
        let mut client = queue.lock().await;
        let result = f(&mut client).await;
        log_read(started, what, "queue");
        result.map(|value| (value, client.locale))
    }
}

#[cfg(test)]
mod slot_tests {
    use super::*;

    #[test]
    fn opening_again_for_the_same_user_keeps_the_account() {
        let slot = BrowseSlot::default();
        slot.open(1, "a", "GB");
        let s = slot.get().unwrap();
        slot.open(1, "b", "GB");
        assert!(slot.is_current(&s));
        assert_eq!(slot.get().unwrap().access_token, "b");
    }

    #[test]
    fn another_user_is_a_new_account() {
        let slot = BrowseSlot::default();
        slot.open(1, "a", "GB");
        let s = slot.get().unwrap();
        slot.open(2, "b", "US");
        assert!(!slot.is_current(&s));
    }

    #[test]
    fn closing_and_reopening_for_the_same_user_is_a_new_account() {
        let slot = BrowseSlot::default();
        slot.open(1, "a", "GB");
        let s = slot.get().unwrap();
        slot.close();
        assert!(!slot.is_current(&s));
        slot.open(1, "a", "GB");
        assert!(!slot.is_current(&s));
    }

    #[test]
    fn a_refresh_keeps_the_account_and_swaps_the_token() {
        let slot = BrowseSlot::default();
        slot.open(1, "a", "GB");
        let s = slot.get().unwrap();
        slot.renew("b");
        assert!(slot.is_current(&s));
        assert_eq!(slot.get().unwrap().access_token, "b");
    }

    #[test]
    fn a_refresh_while_closed_stays_closed() {
        let slot = BrowseSlot::default();
        slot.renew("b");
        assert!(slot.get().is_none());
    }
}

#[cfg(test)]
mod lane_tests {
    use super::*;
    use crate::proxy::{plan, HostCaps};
    use crate::{AuthTokens, ProxySettings, ProxyType};
    use futures_util::future::join_all;
    use futures_util::FutureExt;
    use std::future::Future;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const PAGE: &str = "http://pages.test/x";

    /// Stands in for the API as an HTTP proxy, so requests reach it whatever
    /// proxy the environment sets.
    struct Api {
        http: ProxiedHttp,
        /// Bearer token of each request, in order of arrival.
        seen: Arc<std::sync::Mutex<Vec<String>>>,
        /// An answer goes out for each permit.
        answers: Arc<Semaphore>,
    }

    impl Api {
        async fn start(status: fn(&str) -> u16) -> Self {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
            let answers = Arc::new(Semaphore::new(0));
            let (log, gate) = (seen.clone(), answers.clone());
            tokio::spawn(async move {
                while let Ok((mut sock, _)) = listener.accept().await {
                    let (log, gate) = (log.clone(), gate.clone());
                    tokio::spawn(async move {
                        let mut buf = vec![0u8; 8192];
                        let mut n = 0;
                        while !buf[..n].windows(4).any(|w| w == b"\r\n\r\n") {
                            match sock.read(&mut buf[n..]).await {
                                Ok(0) | Err(_) => return,
                                Ok(read) => n += read,
                            }
                        }
                        let head = String::from_utf8_lossy(&buf[..n]).to_string();
                        let token = match head.split("Bearer ").nth(1) {
                            Some(rest) if head.starts_with("GET ") => {
                                rest.lines().next().unwrap().to_string()
                            }
                            _ => "not a page request".to_string(),
                        };
                        log.lock().unwrap().push(token.clone());
                        gate.acquire().await.unwrap().forget();
                        let body = format!("for {token}");
                        let reply = format!(
                            "HTTP/1.1 {} X\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                            status(&token),
                            body.len()
                        );
                        let _ = sock.write_all(reply.as_bytes()).await;
                        let _ = sock.shutdown().await;
                    });
                }
            });
            let caps = HostCaps::assume_all_present();
            let p = plan(
                &ProxySettings {
                    enabled: true,
                    proxy_type: ProxyType::Http,
                    host: "127.0.0.1".into(),
                    port,
                    username: None,
                    password: None,
                },
                &caps,
            )
            .unwrap();
            Self {
                http: ProxiedHttp::from_plan(&p, &caps),
                seen,
                answers,
            }
        }

        async fn answering(status: fn(&str) -> u16) -> Self {
            let api = Self::start(status).await;
            api.answers.add_permits(100);
            api
        }

        fn seen(&self) -> Vec<String> {
            self.seen.lock().unwrap().clone()
        }

        async fn wait_for_requests(&self, n: usize) {
            soon(async {
                while self.seen().len() < n {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
        }

        /// The queue's client holds `queued`; the slot, when given, `copied`.
        fn client(&self, queued: &str, copied: Option<&str>) -> TidalClient {
            let mut tc = TidalClient::new(self.http.clone());
            tc.tokens = Some(tokens(queued));
            if let Some(token) = copied {
                tc.browse_slot().open(1, token, "GB");
            }
            tc
        }

        fn lane(&self, queued: &str, copied: Option<&str>) -> (BrowseLane, Mutex<TidalClient>) {
            let client = self.client(queued, copied);
            let lane = BrowseLane::new(&client, self.http.clone(), english(), true);
            (lane, Mutex::new(client))
        }
    }

    fn english() -> Arc<RwLock<&'static str>> {
        Arc::new(RwLock::new(crate::language::DEFAULT_LOCALE))
    }

    fn tokens(access: &str) -> AuthTokens {
        AuthTokens {
            access_token: access.into(),
            refresh_token: "r".into(),
            expires_in: 3600,
            token_type: "Bearer".into(),
            user_id: None,
        }
    }

    async fn soon<T>(f: impl Future<Output = T>) -> T {
        tokio::time::timeout(Duration::from_secs(5), f)
            .await
            .expect("still waiting after 5 s")
    }

    fn page(c: &mut TidalClient) -> BoxFuture<'_, Result<String, SoneError>> {
        c.api_get_body(PAGE, &[]).boxed()
    }

    #[test]
    fn only_zero_switches_it_off() {
        for on in [None, Some(""), Some("1")] {
            assert!(parallel_pages_enabled(on), "{on:?}");
        }
        assert!(!parallel_pages_enabled(Some("0")));
    }

    fn ok(_: &str) -> u16 {
        200
    }

    fn old_is_expired(token: &str) -> u16 {
        if token == "old" {
            401
        } else {
            200
        }
    }

    #[tokio::test]
    async fn a_page_loads_while_the_queue_is_busy() {
        let api = Api::answering(ok).await;
        let (lane, queue) = api.lane("queue", Some("copy"));
        let _busy = queue.lock().await;
        assert_eq!(soon(lane.run(&queue, page)).await.unwrap(), "for copy");
    }

    #[tokio::test]
    async fn the_copy_brings_the_accounts_country() {
        let api = Api::answering(ok).await;
        let (lane, queue) = api.lane("queue", Some("copy"));
        let country = lane
            .run(&queue, |c| {
                let cc = c.country_code.clone();
                async move { Ok(cc) }.boxed()
            })
            .await;
        assert_eq!(country.unwrap(), "GB");
    }

    #[tokio::test]
    async fn the_copy_uses_the_current_language() {
        let api = Api::answering(ok).await;
        let (lane, queue) = api.lane("queue", Some("copy"));
        *lane.locale.write().unwrap() = "de_DE";
        let sent = lane
            .run(&queue, |c| {
                let locale = c.locale;
                async move { Ok(locale) }.boxed()
            })
            .await;
        assert_eq!(sent.unwrap(), "de_DE");
    }

    #[tokio::test]
    async fn a_page_reports_the_language_it_was_asked_for_in() {
        let api = Api::start(ok).await;
        let (lane, queue) = api.lane("queue", Some("copy"));
        let switch = async {
            api.wait_for_requests(1).await;
            *lane.locale.write().unwrap() = "de_DE";
            api.answers.add_permits(5);
        };
        let (page, ()) =
            soon(async { tokio::join!(lane.run_localized(&queue, page), switch) }).await;
        assert_eq!(page.unwrap(), ("for copy".to_string(), "en_US"));
    }

    #[tokio::test]
    async fn a_page_from_the_queue_reports_the_queues_language() {
        let api = Api::answering(ok).await;
        let (lane, queue) = api.lane("queue", None);
        queue.lock().await.locale = "pl_PL";
        let page = soon(lane.run_localized(&queue, page)).await;
        assert_eq!(page.unwrap(), ("for queue".to_string(), "pl_PL"));
    }

    #[tokio::test]
    async fn only_three_run_at_once() {
        let api = Api::start(ok).await;
        let (lane, queue) = api.lane("queue", Some("copy"));
        let pages = join_all((0..5).map(|_| lane.run(&queue, page)));
        let watch = async {
            api.wait_for_requests(3).await;
            tokio::time::sleep(Duration::from_millis(200)).await;
            assert_eq!(api.seen().len(), 3);
            api.answers.add_permits(5);
        };
        let (pages, ()) = soon(async { tokio::join!(pages, watch) }).await;
        assert!(pages.iter().all(|p| p.is_ok()));
        assert_eq!(api.seen(), vec!["copy"; 5]);
    }

    #[tokio::test]
    async fn no_session_goes_through_the_queue() {
        let api = Api::answering(ok).await;
        let (lane, queue) = api.lane("queue", None);
        assert_eq!(soon(lane.run(&queue, page)).await.unwrap(), "for queue");
        assert_eq!(api.seen(), ["queue"]);
    }

    #[tokio::test]
    async fn switched_off_goes_through_the_queue() {
        let api = Api::answering(ok).await;
        let client = api.client("queue", Some("copy"));
        let lane = BrowseLane::new(&client, api.http.clone(), english(), false);
        let queue = Mutex::new(client);
        assert_eq!(soon(lane.run(&queue, page)).await.unwrap(), "for queue");
        assert_eq!(api.seen(), ["queue"]);
    }

    #[tokio::test]
    async fn an_expired_token_falls_back_without_refreshing_itself() {
        let api = Api::answering(old_is_expired).await;
        let (lane, queue) = api.lane("fresh", Some("old"));
        assert_eq!(soon(lane.run(&queue, page)).await.unwrap(), "for fresh");
        assert_eq!(api.seen(), ["old", "fresh"]);
    }

    #[tokio::test]
    async fn several_expired_pages_all_load() {
        let api = Api::answering(old_is_expired).await;
        let (lane, queue) = api.lane("fresh", Some("old"));
        let pages = soon(join_all((0..3).map(|_| lane.run(&queue, page)))).await;
        assert!(pages.iter().all(|p| p.as_deref().ok() == Some("for fresh")));
        let mut seen = api.seen();
        seen.sort();
        assert_eq!(seen, ["fresh", "fresh", "fresh", "old", "old", "old"]);
    }

    /// Home and mixes try a second endpoint when the first fails, and Home can
    /// turn both failures into an empty page.
    #[tokio::test]
    async fn a_swallowed_401_still_falls_back() {
        let api = Api::answering(old_is_expired).await;
        let (lane, queue) = api.lane("fresh", Some("old"));
        let body = soon(lane.run(&queue, |c| {
            async move {
                if let Ok(body) = c.api_get_body(PAGE, &[]).await {
                    return Ok(body);
                }
                let _ = c.api_get_body(PAGE, &[]).await;
                Ok("empty".to_string())
            }
            .boxed()
        }))
        .await;
        assert_eq!(body.unwrap(), "for fresh");
        assert_eq!(api.seen(), ["old", "fresh"]);
    }

    #[tokio::test]
    async fn signing_out_mid_page_discards_it() {
        let api = Api::start(ok).await;
        let (lane, queue) = api.lane("copy", Some("copy"));
        let sign_out = async {
            api.wait_for_requests(1).await;
            queue.lock().await.end_session();
            api.answers.add_permits(5);
        };
        let (page, ()) = soon(async { tokio::join!(lane.run(&queue, page), sign_out) }).await;
        assert!(matches!(page, Err(SoneError::NotAuthenticated)));
        assert_eq!(api.seen(), ["copy"]);
    }

    #[tokio::test]
    async fn switching_accounts_mid_page_discards_it() {
        let api = Api::start(ok).await;
        let (lane, queue) = api.lane("a", Some("a"));
        let switch = async {
            api.wait_for_requests(1).await;
            let mut client = queue.lock().await;
            client.end_session();
            client.tokens = Some(tokens("b"));
            client.browse_slot().open(2, "b", "US");
            api.answers.add_permits(5);
        };
        let (page, ()) = soon(async { tokio::join!(lane.run(&queue, page), switch) }).await;
        assert_eq!(page.unwrap(), "for b");
        assert_eq!(api.seen(), ["a", "b"]);
    }

    #[tokio::test]
    async fn a_refresh_mid_page_keeps_the_page() {
        let api = Api::start(ok).await;
        let (lane, queue) = api.lane("queue", Some("a"));
        let refresh = async {
            api.wait_for_requests(1).await;
            queue.lock().await.browse_slot().renew("b");
            api.answers.add_permits(5);
        };
        let (page, ()) = soon(async { tokio::join!(lane.run(&queue, page), refresh) }).await;
        assert_eq!(page.unwrap(), "for a");
        assert_eq!(api.seen(), ["a"]);
    }

    #[tokio::test]
    async fn a_rate_limit_is_returned_and_shared() {
        let api = Api::answering(|_| 429).await;
        let (lane, queue) = api.lane("queue", Some("copy"));
        let e = soon(lane.run(&queue, page)).await.unwrap_err();
        assert!(e.is_rate_limited());
        assert_eq!(api.seen(), ["copy"]);
        assert!(queue.lock().await.gate().cooling_down().is_some());
    }

    #[tokio::test]
    async fn a_list_loads_while_the_queue_is_busy() {
        let api = Api::answering(ok).await;
        let (lane, queue) = api.lane("queue", Some("copy"));
        let _busy = queue.lock().await;
        assert_eq!(soon(lane.run_list(&queue, page)).await.unwrap(), "for copy");
    }

    #[tokio::test]
    async fn lists_leave_page_slots_free() {
        let api = Api::start(ok).await;
        let (lane, queue) = api.lane("queue", Some("copy"));
        let lists = join_all((0..3).map(|_| lane.run_list(&queue, page)));
        let pages = async {
            api.wait_for_requests(2).await;
            tokio::time::sleep(Duration::from_millis(150)).await;
            assert_eq!(api.seen().len(), 2);
            join_all((0..3).map(|_| lane.run(&queue, page))).await
        };
        let watch = async {
            api.wait_for_requests(5).await;
            tokio::time::sleep(Duration::from_millis(150)).await;
            assert_eq!(api.seen().len(), 5);
            api.answers.add_permits(10);
        };
        soon(async { tokio::join!(lists, pages, watch) }).await;
    }

    #[tokio::test]
    async fn a_list_waits_for_an_edit_already_pending() {
        let api = Api::answering(ok).await;
        let (lane, queue) = api.lane("queue", Some("copy"));
        let edit = lane.begin_edit();
        let busy = queue.lock().await;
        let finish_edit = async {
            tokio::time::sleep(Duration::from_millis(150)).await;
            assert!(api.seen().is_empty());
            drop(busy);
            drop(edit);
        };
        let (list, ()) =
            soon(async { tokio::join!(lane.run_list(&queue, page), finish_edit) }).await;
        assert_eq!(list.unwrap(), "for queue");
        assert_eq!(api.seen(), ["queue"]);
    }

    /// Starts `read`, makes an edit before its answer, and returns the tokens
    /// that were used.
    async fn edit_during<F>(
        read: impl FnOnce(Arc<BrowseLane>, Arc<Mutex<TidalClient>>) -> F,
    ) -> Vec<String>
    where
        F: Future<Output = Result<String, SoneError>>,
    {
        let api = Api::start(ok).await;
        let (lane, queue) = api.lane("queue", Some("copy"));
        let (lane, queue) = (Arc::new(lane), Arc::new(queue));
        let edit = async {
            api.wait_for_requests(1).await;
            drop(lane.begin_edit());
            api.answers.add_permits(5);
        };
        let (result, ()) =
            soon(async { tokio::join!(read(lane.clone(), queue.clone()), edit) }).await;
        result.unwrap();
        api.seen()
    }

    #[tokio::test]
    async fn an_edit_during_a_list_discards_it() {
        let used = edit_during(|l, q| async move { l.run_list(&q, page).await }).await;
        assert_eq!(used, ["copy", "queue"]);
    }

    #[tokio::test]
    async fn an_edit_does_not_disturb_a_page() {
        let used = edit_during(|l, q| async move { l.run(&q, page).await }).await;
        assert_eq!(used, ["copy"]);
    }

    #[tokio::test]
    async fn an_edit_does_not_discard_a_lookup() {
        let used = edit_during(|l, q| async move { l.run_lookup(&q, page).await }).await;
        assert_eq!(used, ["copy"]);
    }

    #[tokio::test]
    async fn a_finished_edit_lets_lists_run_in_parallel_again() {
        let api = Api::answering(ok).await;
        let (lane, queue) = api.lane("queue", Some("copy"));
        drop(lane.begin_edit());
        let _busy = queue.lock().await;
        assert_eq!(soon(lane.run_list(&queue, page)).await.unwrap(), "for copy");
    }

    #[tokio::test]
    async fn overlapping_edits_count_separately() {
        let api = Api::answering(ok).await;
        let (lane, queue) = api.lane("queue", Some("copy"));
        let _first = lane.begin_edit();
        drop(lane.begin_edit());
        assert_eq!(
            soon(lane.run_list(&queue, page)).await.unwrap(),
            "for queue"
        );
    }
}
