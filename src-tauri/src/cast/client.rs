use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, TryRecvError};
use serde_json::{json, Value};

use super::protocol::{
    decode, encode, CastMessage, NS_CONNECTION, NS_HEARTBEAT, RECEIVER_ID, SENDER_ID,
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_FRAME_LEN: usize = 64 * 1024;
const REFUSED_TYPES: [&str; 5] = [
    "LOAD_FAILED",
    "LOAD_CANCELLED",
    "INVALID_REQUEST",
    "LAUNCH_ERROR",
    "INVALID_PLAYER_STATE",
];

pub trait Duplex: Read + Write + Send + 'static {
    fn set_read_timeout(&self, d: Option<Duration>) -> io::Result<()>;
}

impl Duplex for native_tls::TlsStream<TcpStream> {
    fn set_read_timeout(&self, d: Option<Duration>) -> io::Result<()> {
        self.get_ref().set_read_timeout(d)
    }
}

#[cfg(test)]
impl Duplex for std::os::unix::net::UnixStream {
    fn set_read_timeout(&self, d: Option<Duration>) -> io::Result<()> {
        std::os::unix::net::UnixStream::set_read_timeout(self, d)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CastError {
    #[error("cast I/O error: {0}")]
    Io(String),
    #[error("cast request timed out")]
    Timeout,
    #[error("cast connection closed")]
    Closed,
    #[error("cast device refused the request: {0}")]
    Refused(String),
    #[error("cast protocol error: {0}")]
    Protocol(String),
}

impl From<io::Error> for CastError {
    fn from(e: io::Error) -> Self {
        CastError::Io(e.to_string())
    }
}

#[derive(Debug, Clone)]
pub enum CastEvent {
    ReceiverStatus(Value),
    MediaStatus(Value),
    /// The device closed the virtual connection from this source.
    ConnectionClosed(String),
    /// Where among the events the answer to this `request_in_order` came.
    Answered(u64),
    Closed,
}

#[derive(Debug, Clone, Copy)]
pub struct Timing {
    pub ping_interval: Duration,
    pub lost_after: Duration,
    pub read_timeout: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            ping_interval: Duration::from_secs(5),
            lost_after: Duration::from_secs(15),
            read_timeout: Duration::from_millis(100),
        }
    }
}

pub fn connect_tls(host: IpAddr, port: u16) -> Result<CastConnection, CastError> {
    let tcp = TcpStream::connect_timeout(&SocketAddr::new(host, port), CONNECT_TIMEOUT)?;
    tcp.set_read_timeout(Some(CONNECT_TIMEOUT))?;
    tcp.set_write_timeout(Some(CONNECT_TIMEOUT))?;
    let connector = native_tls::TlsConnector::builder()
        .danger_accept_invalid_certs(true)
        .danger_accept_invalid_hostnames(true)
        .build()
        .map_err(|e| CastError::Io(e.to_string()))?;
    let tls = connector
        .connect(&host.to_string(), tcp)
        .map_err(|e| CastError::Io(e.to_string()))?;
    Ok(CastConnection::start(Box::new(tls)))
}

enum Outgoing {
    Message(CastMessage),
    Close,
}

struct Shared {
    closed: AtomicBool,
    /// Waiters for answers, and whether each is marked among the events.
    pending: Mutex<HashMap<u64, (Sender<Value>, bool)>>,
}

pub struct CastConnection {
    outgoing: Sender<Outgoing>,
    events: Receiver<CastEvent>,
    shared: Arc<Shared>,
    next_request_id: AtomicU64,
}

impl CastConnection {
    pub fn start(stream: Box<dyn Duplex>) -> CastConnection {
        Self::start_with(stream, Timing::default())
    }

    pub fn start_with(stream: Box<dyn Duplex>, timing: Timing) -> CastConnection {
        let (outgoing, outgoing_rx) = crossbeam_channel::unbounded();
        let (events_tx, events) = crossbeam_channel::unbounded();
        let shared = Arc::new(Shared {
            closed: AtomicBool::new(false),
            pending: Mutex::new(HashMap::new()),
        });
        let conn = CastConnection {
            outgoing,
            events,
            shared: shared.clone(),
            next_request_id: AtomicU64::new(1),
        };
        let _ = conn.connect_virtual(RECEIVER_ID);
        let io = IoLoop {
            stream,
            timing,
            outgoing: outgoing_rx,
            events: events_tx,
            shared,
            inbox: Vec::new(),
        };
        std::thread::Builder::new()
            .name("cast-io".into())
            .spawn(move || io.run())
            .expect("spawn cast I/O thread");
        conn
    }

    pub fn request(
        &self,
        namespace: &str,
        destination: &str,
        payload: Value,
        timeout: Duration,
    ) -> Result<Value, CastError> {
        let id = self.next_request_id.fetch_add(1, Ordering::Relaxed);
        self.send_and_wait(id, namespace, destination, payload, timeout, false)
    }

    /// A request whose answer is also marked among the events, as
    /// `CastEvent::Answered` with the returned id: the events before it came
    /// before the answer.
    pub fn request_in_order(
        &self,
        namespace: &str,
        destination: &str,
        payload: Value,
        timeout: Duration,
    ) -> (u64, Result<Value, CastError>) {
        let id = self.next_request_id.fetch_add(1, Ordering::Relaxed);
        let answer = self.send_and_wait(id, namespace, destination, payload, timeout, true);
        (id, answer)
    }

    fn send_and_wait(
        &self,
        id: u64,
        namespace: &str,
        destination: &str,
        mut payload: Value,
        timeout: Duration,
        marked: bool,
    ) -> Result<Value, CastError> {
        payload
            .as_object_mut()
            .ok_or_else(|| CastError::Protocol("request payload must be an object".into()))?
            .insert("requestId".into(), id.into());
        let (tx, rx) = crossbeam_channel::bounded(1);
        {
            let mut pending = self.shared.pending.lock().unwrap();
            if self.is_closed() {
                return Err(CastError::Closed);
            }
            pending.insert(id, (tx, marked));
        }
        if let Err(e) = self.send(namespace, destination, payload) {
            self.shared.pending.lock().unwrap().remove(&id);
            return Err(e);
        }
        match rx.recv_timeout(timeout) {
            Ok(reply) => match reply["type"].as_str() {
                Some(t) if REFUSED_TYPES.contains(&t) => Err(CastError::Refused(t.to_owned())),
                _ => Ok(reply),
            },
            Err(RecvTimeoutError::Timeout) => {
                self.shared.pending.lock().unwrap().remove(&id);
                Err(CastError::Timeout)
            }
            Err(RecvTimeoutError::Disconnected) => Err(CastError::Closed),
        }
    }

    pub fn send(
        &self,
        namespace: &str,
        destination: &str,
        payload: Value,
    ) -> Result<(), CastError> {
        if self.is_closed() {
            return Err(CastError::Closed);
        }
        self.outgoing
            .send(Outgoing::Message(message(namespace, destination, &payload)))
            .map_err(|_| CastError::Closed)
    }

    pub fn connect_virtual(&self, destination: &str) -> Result<(), CastError> {
        self.send(NS_CONNECTION, destination, json!({"type": "CONNECT"}))
    }

    pub fn events(&self) -> Receiver<CastEvent> {
        self.events.clone()
    }

    pub fn is_closed(&self) -> bool {
        self.shared.closed.load(Ordering::SeqCst)
    }

    pub fn close(&self) {
        if !self.shared.closed.swap(true, Ordering::SeqCst) {
            let _ = self.outgoing.send(Outgoing::Close);
        }
    }
}

impl Drop for CastConnection {
    fn drop(&mut self) {
        self.close();
    }
}

fn message(namespace: &str, destination: &str, payload: &Value) -> CastMessage {
    CastMessage {
        source: SENDER_ID.into(),
        destination: destination.into(),
        namespace: namespace.into(),
        payload: payload.to_string(),
    }
}

struct IoLoop {
    stream: Box<dyn Duplex>,
    timing: Timing,
    outgoing: Receiver<Outgoing>,
    events: Sender<CastEvent>,
    shared: Arc<Shared>,
    inbox: Vec<u8>,
}

impl IoLoop {
    fn run(mut self) {
        if let Err(e) = self.serve() {
            log::warn!("[cast] connection ended: {e}");
        }
        {
            let mut pending = self.shared.pending.lock().unwrap();
            self.shared.closed.store(true, Ordering::SeqCst);
            pending.clear();
        }
        let _ = self.events.send(CastEvent::Closed);
    }

    fn serve(&mut self) -> Result<(), CastError> {
        self.stream
            .set_read_timeout(Some(self.timing.read_timeout))?;
        let mut last_inbound = Instant::now();
        let mut last_ping = Instant::now();
        let mut buf = [0u8; 4096];
        loop {
            loop {
                match self.outgoing.try_recv() {
                    Ok(Outgoing::Message(msg)) => self.write(&msg)?,
                    Ok(Outgoing::Close) | Err(TryRecvError::Disconnected) => return Ok(()),
                    Err(TryRecvError::Empty) => break,
                }
            }
            if last_inbound.elapsed() >= self.timing.lost_after {
                return Err(CastError::Timeout);
            }
            if last_ping.elapsed() >= self.timing.ping_interval {
                self.write(&message(
                    NS_HEARTBEAT,
                    RECEIVER_ID,
                    &json!({"type": "PING"}),
                ))?;
                last_ping = Instant::now();
            }
            match self.stream.read(&mut buf) {
                Ok(0) => return Err(CastError::Io("device closed the connection".into())),
                Ok(n) => self.inbox.extend_from_slice(&buf[..n]),
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock
                            | io::ErrorKind::TimedOut
                            | io::ErrorKind::Interrupted
                    ) =>
                {
                    continue
                }
                Err(e) => return Err(e.into()),
            }
            while let Some(msg) = self.next_frame()? {
                last_inbound = Instant::now();
                self.dispatch(msg)?;
            }
        }
    }

    fn next_frame(&mut self) -> Result<Option<CastMessage>, CastError> {
        let Some(prefix) = self.inbox.get(..4) else {
            return Ok(None);
        };
        let len = u32::from_be_bytes(prefix.try_into().unwrap()) as usize;
        if len > MAX_FRAME_LEN {
            return Err(CastError::Protocol(format!("frame of {len} bytes")));
        }
        if self.inbox.len() < 4 + len {
            return Ok(None);
        }
        let decoded = decode(&self.inbox[4..4 + len]);
        self.inbox.drain(..4 + len);
        decoded
            .map(Some)
            .map_err(|e| CastError::Protocol(e.to_string()))
    }

    fn dispatch(&mut self, msg: CastMessage) -> Result<(), CastError> {
        let payload: Value = match serde_json::from_str(&msg.payload) {
            Ok(v) => v,
            Err(e) => {
                log::warn!("[cast] ignoring non-JSON payload on {}: {e}", msg.namespace);
                return Ok(());
            }
        };
        if msg.namespace == NS_HEARTBEAT && payload["type"] == "PING" {
            return self.write(&message(
                NS_HEARTBEAT,
                &msg.source,
                &json!({"type": "PONG"}),
            ));
        }
        if msg.namespace == NS_CONNECTION && payload["type"] == "CLOSE" {
            let _ = self.events.send(CastEvent::ConnectionClosed(msg.source));
            return Ok(());
        }
        let request_id = payload["requestId"].as_u64().unwrap_or(0);
        let waiter = match request_id {
            0 => None,
            id => self.shared.pending.lock().unwrap().remove(&id),
        };
        if let Some((waiter, marked)) = waiter {
            if marked {
                let _ = self.events.send(CastEvent::Answered(request_id));
            }
            let _ = waiter.send(payload);
            return Ok(());
        }
        // A status after the answer, or after its request gave up, is still news.
        let event = match payload["type"].as_str() {
            Some("RECEIVER_STATUS") => CastEvent::ReceiverStatus(payload),
            Some("MEDIA_STATUS") => CastEvent::MediaStatus(payload),
            _ => return Ok(()),
        };
        let _ = self.events.send(event);
        Ok(())
    }

    fn write(&mut self, msg: &CastMessage) -> Result<(), CastError> {
        self.stream.write_all(&encode(msg))?;
        self.stream.flush()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cast::protocol::{NS_HEARTBEAT, NS_MEDIA, NS_RECEIVER};
    use crate::cast::test_util::{fake_device, payload_of, reply, FakeDevice};
    use serde_json::json;
    use std::os::unix::net::UnixStream;
    use std::time::{Duration, Instant};

    const WAIT: Duration = Duration::from_secs(5);

    fn fast_timing() -> Timing {
        Timing {
            ping_interval: Duration::from_secs(60),
            lost_after: Duration::from_secs(60),
            read_timeout: Duration::from_millis(20),
        }
    }

    fn connect<F>(timing: Timing, script: F) -> (CastConnection, FakeDevice)
    where
        F: FnMut(&CastMessage) -> Vec<CastMessage> + Send + 'static,
    {
        let (client, device) = UnixStream::pair().unwrap();
        let fake = fake_device(device, script);
        let conn = CastConnection::start_with(Box::new(client), timing);
        let first = fake.received.recv_timeout(WAIT).unwrap();
        assert_eq!(first.namespace, NS_CONNECTION);
        assert_eq!(first.destination, RECEIVER_ID);
        assert_eq!(payload_of(&first)["type"], "CONNECT");
        (conn, fake)
    }

    #[test]
    fn an_answer_in_order_is_marked_where_it_came_among_events() {
        let (conn, _fake) = connect(fast_timing(), move |msg| {
            let p = payload_of(msg);
            if p["type"] != "LOAD" {
                return vec![];
            }
            let status = |tag: &str| {
                reply(
                    msg,
                    json!({"type": "MEDIA_STATUS", "requestId": 0, "tag": tag}),
                )
            };
            vec![
                status("before"),
                reply(
                    msg,
                    json!({"type": "MEDIA_STATUS", "requestId": p["requestId"]}),
                ),
                status("after"),
            ]
        });
        let events = conn.events();
        let (id, answer) =
            conn.request_in_order(NS_MEDIA, RECEIVER_ID, json!({"type": "LOAD"}), WAIT);
        assert_eq!(answer.unwrap()["requestId"], json!(id));
        let mut order = Vec::new();
        while order.len() < 3 {
            match events.recv_timeout(WAIT).unwrap() {
                CastEvent::MediaStatus(p) => order.push(p["tag"].as_str().unwrap().to_owned()),
                CastEvent::Answered(answered) => {
                    assert_eq!(answered, id);
                    order.push("answer".into());
                }
                _ => {}
            }
        }
        assert_eq!(order, ["before", "answer", "after"]);
    }

    #[test]
    fn a_second_status_answering_a_request_is_an_event() {
        let (conn, _fake) = connect(fast_timing(), move |msg| {
            let p = payload_of(msg);
            if p["type"] != "LOAD" {
                return vec![];
            }
            ["IDLE", "PLAYING"]
                .into_iter()
                .map(|state| {
                    reply(
                        msg,
                        json!({"type": "MEDIA_STATUS", "requestId": p["requestId"], "state": state}),
                    )
                })
                .chain([reply(msg, json!({"type": "LOAD_FAILED", "requestId": p["requestId"]}))])
                .collect()
        });
        let events = conn.events();
        let answer = conn.request(NS_MEDIA, RECEIVER_ID, json!({"type": "LOAD"}), WAIT);
        assert_eq!(answer.unwrap()["state"], "IDLE");
        match events.recv_timeout(WAIT).unwrap() {
            CastEvent::MediaStatus(p) => assert_eq!(p["state"], "PLAYING"),
            other => panic!("{other:?}"),
        }
        assert!(
            events.recv_timeout(Duration::from_millis(200)).is_err(),
            "only statuses become events"
        );
    }

    #[test]
    fn request_matches_reply_by_request_id() {
        let mut held: Option<CastMessage> = None;
        let (conn, _fake) = connect(fast_timing(), move |msg| {
            if payload_of(msg)["type"] != "GET" {
                return vec![];
            }
            let Some(first) = held.take() else {
                held = Some(msg.clone());
                return vec![];
            };
            [msg, &first]
                .into_iter()
                .map(|m| {
                    let p = payload_of(m);
                    reply(
                        m,
                        json!({"type": "R", "requestId": p["requestId"], "tag": p["tag"]}),
                    )
                })
                .collect()
        });

        std::thread::scope(|s| {
            let a = s.spawn(|| {
                conn.request(
                    NS_RECEIVER,
                    RECEIVER_ID,
                    json!({"type": "GET", "tag": "a"}),
                    WAIT,
                )
            });
            let b = s.spawn(|| {
                conn.request(
                    NS_RECEIVER,
                    RECEIVER_ID,
                    json!({"type": "GET", "tag": "b"}),
                    WAIT,
                )
            });
            assert_eq!(a.join().unwrap().unwrap()["tag"], "a");
            assert_eq!(b.join().unwrap().unwrap()["tag"], "b");
        });
    }

    #[test]
    fn answers_ping_with_pong() {
        let (_conn, fake) = connect(fast_timing(), |_| vec![]);
        fake.send(NS_HEARTBEAT, json!({"type": "PING"}));
        let next = fake.received.recv_timeout(WAIT).unwrap();
        assert_eq!(next.namespace, NS_HEARTBEAT);
        assert_eq!(next.destination, RECEIVER_ID);
        assert_eq!(payload_of(&next), json!({"type": "PONG"}));
    }

    #[test]
    fn unsolicited_media_status_goes_to_events() {
        let (conn, fake) = connect(fast_timing(), |_| vec![]);
        fake.send(
            NS_MEDIA,
            json!({"type": "MEDIA_STATUS", "requestId": 0, "status": []}),
        );
        match conn.events().recv_timeout(WAIT).unwrap() {
            CastEvent::MediaStatus(v) => assert_eq!(v["type"], "MEDIA_STATUS"),
            other => panic!("unexpected event {other:?}"),
        }
    }

    #[test]
    fn close_from_a_virtual_connection_goes_to_events() {
        let (conn, fake) = connect(fast_timing(), |_| vec![]);
        fake.send_from("web-13", NS_CONNECTION, json!({"type": "CLOSE"}));
        match conn.events().recv_timeout(WAIT).unwrap() {
            CastEvent::ConnectionClosed(source) => assert_eq!(source, "web-13"),
            other => panic!("unexpected event {other:?}"),
        }
    }

    #[test]
    fn load_failed_is_refused() {
        let (conn, _fake) = connect(fast_timing(), |msg| {
            let p = payload_of(msg);
            if p["type"] == "LOAD" {
                vec![reply(
                    msg,
                    json!({"type": "LOAD_FAILED", "requestId": p["requestId"]}),
                )]
            } else {
                vec![]
            }
        });
        let result = conn.request(NS_MEDIA, "transport-1", json!({"type": "LOAD"}), WAIT);
        assert_eq!(result, Err(CastError::Refused("LOAD_FAILED".into())));
    }

    #[test]
    fn silent_device_closes_connection() {
        let timing = Timing {
            ping_interval: Duration::from_millis(100),
            lost_after: Duration::from_millis(300),
            read_timeout: Duration::from_millis(20),
        };
        let (conn, _fake) = connect(timing, |_| vec![]);
        std::thread::scope(|s| {
            let pending = s.spawn(|| {
                conn.request(
                    NS_RECEIVER,
                    RECEIVER_ID,
                    json!({"type": "GET_STATUS"}),
                    WAIT,
                )
            });
            match conn.events().recv_timeout(WAIT).unwrap() {
                CastEvent::Closed => {}
                other => panic!("unexpected event {other:?}"),
            }
            assert!(conn.is_closed());
            assert_eq!(pending.join().unwrap(), Err(CastError::Closed));
        });
        assert_eq!(
            conn.send(NS_RECEIVER, RECEIVER_ID, json!({"type": "GET_STATUS"})),
            Err(CastError::Closed)
        );
    }

    #[test]
    fn request_times_out() {
        let (conn, _fake) = connect(fast_timing(), |_| vec![]);
        let started = Instant::now();
        let result = conn.request(
            NS_RECEIVER,
            RECEIVER_ID,
            json!({"type": "GET_STATUS"}),
            Duration::from_millis(200),
        );
        assert_eq!(result, Err(CastError::Timeout));
        assert!(started.elapsed() >= Duration::from_millis(200));
    }
}
