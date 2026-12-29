pub const NS_CONNECTION: &str = "urn:x-cast:com.google.cast.tp.connection";
pub const NS_HEARTBEAT: &str = "urn:x-cast:com.google.cast.tp.heartbeat";
pub const NS_RECEIVER: &str = "urn:x-cast:com.google.cast.receiver";
pub const NS_MEDIA: &str = "urn:x-cast:com.google.cast.media";
pub const SENDER_ID: &str = "sender-0";
pub const RECEIVER_ID: &str = "receiver-0";
pub const DEFAULT_MEDIA_RECEIVER: &str = "CC1AD845";

pub fn sone_receiver_app_id() -> Option<&'static str> {
    option_env!("SONE_CAST_APP_ID")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CastMessage {
    pub source: String,
    pub destination: String,
    pub namespace: String,
    pub payload: String,
}

#[derive(Debug, thiserror::Error)]
pub enum ProtocolError {
    #[error("message truncated")]
    Truncated,
    #[error("varint too long")]
    VarintOverflow,
    #[error("unsupported wire type {0}")]
    UnsupportedWireType(u8),
    #[error("field {0} is not valid UTF-8")]
    InvalidUtf8(u32),
}

const WIRE_VARINT: u8 = 0;
const WIRE_LEN: u8 = 2;

pub fn encode(msg: &CastMessage) -> Vec<u8> {
    let mut body = Vec::with_capacity(
        16 + msg.source.len() + msg.destination.len() + msg.namespace.len() + msg.payload.len(),
    );
    put_varint_field(&mut body, 1, 0);
    put_str_field(&mut body, 2, &msg.source);
    put_str_field(&mut body, 3, &msg.destination);
    put_str_field(&mut body, 4, &msg.namespace);
    put_varint_field(&mut body, 5, 0);
    put_str_field(&mut body, 6, &msg.payload);

    let mut out = Vec::with_capacity(4 + body.len());
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(&body);
    out
}

pub fn decode(body: &[u8]) -> Result<CastMessage, ProtocolError> {
    let mut msg = CastMessage {
        source: String::new(),
        destination: String::new(),
        namespace: String::new(),
        payload: String::new(),
    };
    let mut pos = 0;
    while pos < body.len() {
        let key = read_varint(body, &mut pos)?;
        let field = (key >> 3) as u32;
        let wire = (key & 0x7) as u8;
        match wire {
            WIRE_VARINT => {
                read_varint(body, &mut pos)?;
            }
            WIRE_LEN => {
                let len = usize::try_from(read_varint(body, &mut pos)?)
                    .map_err(|_| ProtocolError::Truncated)?;
                let end = pos.checked_add(len).ok_or(ProtocolError::Truncated)?;
                let bytes = body.get(pos..end).ok_or(ProtocolError::Truncated)?;
                pos = end;
                let target = match field {
                    2 => &mut msg.source,
                    3 => &mut msg.destination,
                    4 => &mut msg.namespace,
                    6 => &mut msg.payload,
                    _ => continue,
                };
                *target = std::str::from_utf8(bytes)
                    .map_err(|_| ProtocolError::InvalidUtf8(field))?
                    .to_owned();
            }
            other => return Err(ProtocolError::UnsupportedWireType(other)),
        }
    }
    Ok(msg)
}

fn put_varint(buf: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        buf.push((value as u8) | 0x80);
        value >>= 7;
    }
    buf.push(value as u8);
}

fn put_varint_field(buf: &mut Vec<u8>, field: u32, value: u64) {
    put_varint(buf, u64::from(field) << 3 | u64::from(WIRE_VARINT));
    put_varint(buf, value);
}

fn put_str_field(buf: &mut Vec<u8>, field: u32, value: &str) {
    put_varint(buf, u64::from(field) << 3 | u64::from(WIRE_LEN));
    put_varint(buf, value.len() as u64);
    buf.extend_from_slice(value.as_bytes());
}

fn read_varint(buf: &[u8], pos: &mut usize) -> Result<u64, ProtocolError> {
    let mut value = 0u64;
    for shift in (0..64).step_by(7) {
        let byte = *buf.get(*pos).ok_or(ProtocolError::Truncated)?;
        *pos += 1;
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Ok(value);
        }
    }
    Err(ProtocolError::VarintOverflow)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(source: &str, destination: &str, namespace: &str, payload: &str) -> CastMessage {
        CastMessage {
            source: source.into(),
            destination: destination.into(),
            namespace: namespace.into(),
            payload: payload.into(),
        }
    }

    #[test]
    fn roundtrip_preserves_fields() {
        let payload = format!(r#"{{"type":"LOAD","pad":"{}"}}"#, "x".repeat(300 - 24));
        assert_eq!(payload.len(), 300);
        let original = msg(SENDER_ID, RECEIVER_ID, NS_MEDIA, &payload);
        let framed = encode(&original);
        let prefix = u32::from_be_bytes(framed[..4].try_into().unwrap()) as usize;
        let body = &framed[4..];
        assert_eq!(prefix, body.len());
        assert_eq!(decode(body).unwrap(), original);
    }

    #[test]
    fn encodes_known_bytes() {
        let framed = encode(&msg("a", "b", "c", "d"));
        assert_eq!(
            framed,
            vec![
                0, 0, 0, 16, 0x08, 0x00, 0x12, 1, b'a', 0x1a, 1, b'b', 0x22, 1, b'c', 0x28, 0x00,
                0x32, 1, b'd'
            ]
        );
    }

    #[test]
    fn decode_skips_unknown_field() {
        let framed = encode(&msg("a", "b", "c", "d"));
        let mut body = framed[4..].to_vec();
        body.extend_from_slice(&[0x48, 0x96, 0x01]);
        assert_eq!(decode(&body).unwrap(), msg("a", "b", "c", "d"));
    }

    #[test]
    fn decode_rejects_truncated() {
        let framed = encode(&msg("a", "b", "c", "d"));
        let body = &framed[4..framed.len() - 1];
        assert!(decode(body).is_err());
    }
}
