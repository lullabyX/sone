use std::io::{Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex};

use crossbeam_channel::Receiver;
use serde_json::Value;

use super::protocol::{decode, encode, CastMessage, RECEIVER_ID, SENDER_ID};

pub struct FakeDevice {
    writer: Arc<Mutex<UnixStream>>,
    pub received: Receiver<CastMessage>,
}

impl FakeDevice {
    pub fn send(&self, namespace: &str, payload: Value) {
        self.send_from(RECEIVER_ID, namespace, payload);
    }

    /// Sends from a virtual connection other than the receiver's, e.g. an app's.
    pub fn send_from(&self, source: &str, namespace: &str, payload: Value) {
        let msg = CastMessage {
            source: source.into(),
            destination: SENDER_ID.into(),
            namespace: namespace.into(),
            payload: payload.to_string(),
        };
        write_frame(&self.writer, &msg);
    }

    /// Drops the connection from the device side.
    pub fn hang_up(&self) {
        let _ = self.writer.lock().unwrap().shutdown(Shutdown::Both);
    }
}

pub fn payload_of(msg: &CastMessage) -> Value {
    serde_json::from_str(&msg.payload).unwrap_or(Value::Null)
}

pub fn reply(to: &CastMessage, payload: Value) -> CastMessage {
    CastMessage {
        source: to.destination.clone(),
        destination: to.source.clone(),
        namespace: to.namespace.clone(),
        payload: payload.to_string(),
    }
}

fn write_frame(writer: &Mutex<UnixStream>, msg: &CastMessage) {
    let _ = writer.lock().unwrap().write_all(&encode(msg));
}

/// A device on the other end of `stream`: each message it reads is answered
/// with `script`'s replies, then handed to `received`.
pub fn fake_device<F>(stream: UnixStream, mut script: F) -> FakeDevice
where
    F: FnMut(&CastMessage) -> Vec<CastMessage> + Send + 'static,
{
    let writer = Arc::new(Mutex::new(stream.try_clone().unwrap()));
    let (tx, received) = crossbeam_channel::unbounded();
    let thread_writer = writer.clone();
    std::thread::spawn(move || {
        let mut reader = stream;
        loop {
            let mut len = [0u8; 4];
            if reader.read_exact(&mut len).is_err() {
                return;
            }
            let mut body = vec![0u8; u32::from_be_bytes(len) as usize];
            if reader.read_exact(&mut body).is_err() {
                return;
            }
            let msg = decode(&body).unwrap();
            for out in script(&msg) {
                write_frame(&thread_writer, &out);
            }
            let _ = tx.send(msg);
        }
    });
    FakeDevice { writer, received }
}
