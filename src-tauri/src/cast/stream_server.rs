use std::collections::HashMap;
use std::future::Future;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::pin::{pin, Pin};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{header, HeaderMap, Method, StatusCode, Uri};
use axum::response::Response;
use futures_util::Stream;
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tokio_util::sync::CancellationToken;

pub const CAST_STREAM_PORT: u16 = 5579;
const FEED_CAPACITY: usize = 64;

type Feeds = Arc<Mutex<HashMap<String, Slot>>>;

struct Slot {
    rx: Option<mpsc::Receiver<Bytes>>,
    state: Arc<FeedState>,
}

#[derive(Default)]
struct FeedState {
    /// Any request for the stream arrived, whether or not it was served.
    requested: AtomicBool,
    fetched: AtomicBool,
    connected: AtomicBool,
    /// The client went away before the end of the stream.
    cut: AtomicBool,
    /// The client asked for a part other than the start: it seeked.
    range_refused: AtomicBool,
}

pub struct StreamServer {
    port: u16,
    feeds: Feeds,
}

impl StreamServer {
    pub async fn start() -> Result<Arc<StreamServer>, String> {
        let listener =
            match tokio::net::TcpListener::bind((Ipv4Addr::UNSPECIFIED, CAST_STREAM_PORT)).await {
                Ok(listener) => listener,
                Err(_) => tokio::net::TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0))
                    .await
                    .map_err(|e| format!("cast stream server bind: {e}"))?,
            };
        let port = listener
            .local_addr()
            .map_err(|e| format!("cast stream server address: {e}"))?
            .port();
        let feeds: Feeds = Arc::default();
        let app = axum::Router::new()
            .fallback(serve)
            .with_state(Arc::clone(&feeds));
        tokio::spawn(async move {
            if let Err(e) = axum::serve(listener, app).await {
                log::error!("Cast stream server exited with error: {e}");
            }
        });
        Ok(Arc::new(StreamServer { port, feeds }))
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn open(&self) -> (String, StreamFeed) {
        let path = format!("/cast/{}.flac", uuid::Uuid::new_v4());
        let (tx, rx) = mpsc::channel(FEED_CAPACITY);
        let state = Arc::new(FeedState::default());
        self.feeds.lock().unwrap().insert(
            path.clone(),
            Slot {
                rx: Some(rx),
                state: Arc::clone(&state),
            },
        );
        let feed = StreamFeed {
            path: path.clone(),
            tx: Mutex::new(Some(tx)),
            closed: CancellationToken::new(),
            state,
            feeds: Arc::clone(&self.feeds),
        };
        (path, feed)
    }
}

pub struct StreamFeed {
    path: String,
    tx: Mutex<Option<mpsc::Sender<Bytes>>>,
    closed: CancellationToken,
    state: Arc<FeedState>,
    feeds: Feeds,
}

impl StreamFeed {
    pub fn push(&self, chunk: Vec<u8>) -> bool {
        let Some(tx) = self.tx.lock().unwrap().clone() else {
            return false;
        };
        block_on(async {
            tokio::select! {
                biased;
                _ = self.closed.cancelled() => false,
                sent = tx.send(Bytes::from(chunk)) => sent.is_ok(),
            }
        })
    }

    pub fn requested(&self) -> bool {
        self.state.requested.load(Ordering::SeqCst)
    }

    pub fn fetched(&self) -> bool {
        self.state.fetched.load(Ordering::SeqCst)
    }

    pub fn connected(&self) -> bool {
        self.state.connected.load(Ordering::SeqCst)
    }

    pub fn cut(&self) -> bool {
        self.state.cut.load(Ordering::SeqCst)
    }

    pub fn range_refused(&self) -> bool {
        self.state.range_refused.load(Ordering::SeqCst)
    }

    pub(super) fn ended(&self) -> bool {
        self.closed.is_cancelled() || (self.fetched() && !self.connected())
    }

    pub fn close(&self) {
        self.closed.cancel();
        self.tx.lock().unwrap().take();
    }
}

impl Drop for StreamFeed {
    fn drop(&mut self) {
        self.close();
        self.feeds.lock().unwrap().remove(&self.path);
    }
}

struct FeedBody {
    rx: ReceiverStream<Bytes>,
    state: Arc<FeedState>,
    done: bool,
}

impl Stream for FeedBody {
    type Item = Result<Bytes, io::Error>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let next = Pin::new(&mut self.rx).poll_next(cx);
        if let Poll::Ready(None) = next {
            self.done = true;
        }
        next.map(|chunk| chunk.map(Ok))
    }
}

impl Drop for FeedBody {
    fn drop(&mut self) {
        if !self.done {
            self.state.cut.store(true, Ordering::SeqCst);
        }
        self.state.connected.store(false, Ordering::SeqCst);
    }
}

async fn serve(
    State(feeds): State<Feeds>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let status = |code: StatusCode| {
        Response::builder()
            .status(code)
            .body(Body::empty())
            .unwrap()
    };
    let audio = |body: Body| {
        Response::builder()
            .header(header::CONTENT_TYPE, "audio/flac")
            .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
            .header(header::CACHE_CONTROL, "no-store")
            .body(body)
            .unwrap()
    };
    let from_start = match headers.get(header::RANGE) {
        None => true,
        Some(range) => range.as_bytes() == b"bytes=0-",
    };

    let mut feeds = feeds.lock().unwrap();
    let Some(slot) = feeds.get_mut(uri.path()) else {
        return status(StatusCode::NOT_FOUND);
    };
    slot.state.requested.store(true, Ordering::SeqCst);
    if method != Method::GET && method != Method::HEAD {
        return status(StatusCode::METHOD_NOT_ALLOWED);
    }
    if !from_start {
        slot.state.range_refused.store(true, Ordering::SeqCst);
        return status(StatusCode::RANGE_NOT_SATISFIABLE);
    }
    if slot.rx.is_none() {
        return status(StatusCode::RANGE_NOT_SATISFIABLE);
    }
    if method == Method::HEAD {
        // An empty Body has an exact size hint, which makes axum add Content-Length: 0.
        return audio(Body::from_stream(futures_util::stream::empty::<
            Result<Bytes, io::Error>,
        >()));
    }
    let Some(rx) = slot.rx.take() else {
        return status(StatusCode::RANGE_NOT_SATISFIABLE);
    };
    slot.state.fetched.store(true, Ordering::SeqCst);
    slot.state.connected.store(true, Ordering::SeqCst);
    audio(Body::from_stream(FeedBody {
        rx: ReceiverStream::new(rx),
        state: Arc::clone(&slot.state),
        done: false,
    }))
}

pub fn local_addr_for(device: IpAddr) -> io::Result<IpAddr> {
    let socket = UdpSocket::bind("0.0.0.0:0")?;
    socket.connect(SocketAddr::new(device, 9))?;
    Ok(socket.local_addr()?.ip())
}

struct ThreadWaker(Thread);

impl Wake for ThreadWaker {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

// Runtime-free, so GStreamer streaming threads can wait on the channel.
fn block_on<F: Future>(future: F) -> F::Output {
    let mut future = pin!(future);
    let waker = Waker::from(Arc::new(ThreadWaker(thread::current())));
    let mut cx = Context::from_waker(&waker);
    loop {
        if let Poll::Ready(out) = future.as_mut().poll(&mut cx) {
            return out;
        }
        thread::park();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;
    use std::time::{Duration, Instant};

    fn http() -> reqwest::Client {
        crate::proxy_http::build_client(
            &crate::proxy::ProxyPlan::Direct,
            &crate::proxy::HostCaps::assume_all_present(),
        )
        .unwrap()
    }

    async fn get(port: u16, path: &str, range: Option<&str>) -> reqwest::Response {
        let mut req = http().get(format!("http://127.0.0.1:{port}{path}"));
        if let Some(range) = range {
            req = req.header("Range", range);
        }
        req.send().await.unwrap()
    }

    fn push_then_close(feed: StreamFeed, chunks: Vec<Vec<u8>>) -> StreamFeed {
        std::thread::spawn(move || {
            for chunk in chunks {
                assert!(feed.push(chunk));
            }
            feed.close();
            feed
        })
        .join()
        .unwrap()
    }

    #[tokio::test]
    async fn serves_pushed_bytes_with_headers() {
        let server = StreamServer::start().await.unwrap();
        let (path, feed) = server.open();
        assert!(path.starts_with("/cast/") && path.ends_with(".flac"));
        assert!(!feed.fetched());
        let feed = push_then_close(
            feed,
            vec![b"fLaC".to_vec(), b"abc".to_vec(), b"xyz".to_vec()],
        );

        let resp = get(server.port(), &path, None).await;
        assert_eq!(resp.status(), 200);
        let headers = resp.headers();
        assert_eq!(headers["content-type"], "audio/flac");
        assert_eq!(headers["access-control-allow-origin"], "*");
        assert_eq!(headers["cache-control"], "no-store");
        assert!(headers.get("content-length").is_none());
        assert_eq!(resp.bytes().await.unwrap().as_ref(), b"fLaCabcxyz");
        assert!(feed.fetched());
        let deadline = Instant::now() + Duration::from_secs(5);
        while feed.connected() && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(!feed.connected());
        assert!(!feed.cut(), "a client that read to the end did not cut it");
    }

    #[tokio::test]
    async fn second_request_gets_416() {
        let server = StreamServer::start().await.unwrap();
        let (path, feed) = server.open();
        let _feed = push_then_close(feed, vec![b"one".to_vec()]);

        let first = get(server.port(), &path, Some("bytes=0-")).await;
        assert_eq!(first.status(), 200);
        assert_eq!(first.bytes().await.unwrap().as_ref(), b"one");
        assert_eq!(get(server.port(), &path, None).await.status(), 416);
        assert_eq!(
            get(server.port(), &path, Some("bytes=0-")).await.status(),
            416
        );
    }

    #[tokio::test]
    async fn nonzero_range_gets_416() {
        let server = StreamServer::start().await.unwrap();
        let (path, feed) = server.open();
        let feed = push_then_close(feed, vec![b"data".to_vec()]);

        assert_eq!(
            get(server.port(), &path, Some("bytes=100-")).await.status(),
            416
        );
        assert_eq!(
            get(server.port(), &path, Some("bytes=0-10")).await.status(),
            416
        );
        assert!(!feed.fetched());
        let resp = get(server.port(), &path, Some("bytes=0-")).await;
        assert_eq!(resp.status(), 200);
        assert_eq!(resp.bytes().await.unwrap().as_ref(), b"data");
    }

    #[tokio::test]
    async fn head_does_not_take_feed() {
        let server = StreamServer::start().await.unwrap();
        let (path, feed) = server.open();
        let feed = push_then_close(feed, vec![b"data".to_vec()]);

        let url = format!("http://127.0.0.1:{}{path}", server.port());
        let head = http().head(&url).send().await.unwrap();
        assert_eq!(head.status(), 200);
        assert_eq!(head.headers()["content-type"], "audio/flac");
        assert!(head.headers().get("content-length").is_none());
        assert!(!feed.fetched());
        let resp = get(server.port(), &path, None).await;
        assert_eq!(resp.bytes().await.unwrap().as_ref(), b"data");
        let head = http().head(&url).send().await.unwrap();
        assert_eq!(head.status(), 416);
    }

    #[tokio::test]
    async fn unknown_path_404() {
        let server = StreamServer::start().await.unwrap();
        let (_path, _feed) = server.open();
        assert_eq!(
            get(server.port(), "/cast/missing.flac", None)
                .await
                .status(),
            404
        );
        assert_eq!(get(server.port(), "/", None).await.status(), 404);
    }

    #[tokio::test]
    async fn push_returns_false_after_client_disconnect() {
        let server = StreamServer::start().await.unwrap();
        let (path, feed) = server.open();
        let feed = Arc::new(feed);
        assert!(feed.push(vec![1; 1024]));

        let mut resp = get(server.port(), &path, None).await;
        assert_eq!(resp.status(), 200);
        assert!(resp.chunk().await.unwrap().is_some());
        assert!(feed.connected());
        drop(resp);

        let pusher = Arc::clone(&feed);
        let gave_up = tokio::task::spawn_blocking(move || {
            let deadline = Instant::now() + Duration::from_secs(20);
            while Instant::now() < deadline {
                if !pusher.push(vec![0; 64 * 1024]) {
                    return true;
                }
            }
            false
        });
        let gave_up = tokio::time::timeout(Duration::from_secs(30), gave_up)
            .await
            .expect("push blocked after disconnect")
            .unwrap();
        assert!(gave_up);
        assert!(!feed.connected());
        assert!(feed.cut());
        assert!(!feed.push(vec![0; 16]));
    }

    #[tokio::test]
    async fn close_unblocks_full_feed() {
        let server = StreamServer::start().await.unwrap();
        let (_path, feed) = server.open();
        let feed = Arc::new(feed);
        let pusher = Arc::clone(&feed);
        let (done_tx, done_rx) = crossbeam_channel::bounded(1);
        std::thread::spawn(move || {
            let mut pushed = 0;
            while pusher.push(vec![0; 16]) {
                pushed += 1;
            }
            done_tx.send(pushed).unwrap();
        });
        assert!(done_rx.recv_timeout(Duration::from_millis(300)).is_err());
        feed.close();
        let pushed = done_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(pushed, 64);
    }

    #[test]
    fn local_addr_for_loopback() {
        let local = local_addr_for(IpAddr::V4(Ipv4Addr::LOCALHOST)).unwrap();
        assert_eq!(local, IpAddr::V4(Ipv4Addr::LOCALHOST));
    }
}
