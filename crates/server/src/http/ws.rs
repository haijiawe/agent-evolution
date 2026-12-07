//! The hand-written RFC 6455 subset the server speaks.
//!
//! Layer L3. This is the frame layer only: one connection per thread, no async
//! runtime and no dependency. The handshake and the route dispatch stay in
//! `server.rs` because they need the `Server` state; this module owns the bytes
//! on the wire and the decisions that are local to one frame.
//!
//! The parser is deliberately strict: a client frame that is not masked, a
//! fragmented control frame, a control frame over 125 bytes, or a frame over
//! `MAX_CLIENT_FRAME` is `Unsupported`. The caller closes with 1002; the frame
//! layer never guesses what the client meant.

use std::io::{self, Read, Write};
use std::net::TcpStream;

use serde::Serialize;

pub(crate) const OP_TEXT: u8 = 0x1;
pub(crate) const OP_CLOSE: u8 = 0x8;
pub(crate) const OP_PING: u8 = 0x9;
pub(crate) const OP_PONG: u8 = 0xA;

/// Larger client frames are refused before allocating the payload. The server
/// only accepts small JSON control messages, so 64 KiB is already generous.
const MAX_CLIENT_FRAME: usize = 64 << 10;

/// The parts of a client frame we act on. Fragmentation is not needed for the
/// tiny JSON control messages clients send, so a fragmented frame is a 1002.
pub(crate) enum ClientFrame {
    Text(Vec<u8>),
    Ping,
    Pong,
    Close,
    Unsupported,
}

fn read_exact(stream: &mut TcpStream, buffer: &mut [u8]) -> io::Result<()> {
    let mut filled = 0;
    while filled < buffer.len() {
        let read = stream.read(&mut buffer[filled..])?;
        if read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "client closed mid-frame",
            ));
        }
        filled += read;
    }
    Ok(())
}

pub(crate) fn read_client_frame(stream: &mut TcpStream) -> io::Result<ClientFrame> {
    let mut head = [0u8; 2];
    read_exact(stream, &mut head)?;
    let fin = head[0] & 0x80 != 0;
    let rsv = head[0] & 0x70;
    let opcode = head[0] & 0x0f;
    let masked = head[1] & 0x80 != 0;
    let mut length = (head[1] & 0x7f) as u64;
    if length == 126 {
        let mut bytes = [0u8; 2];
        read_exact(stream, &mut bytes)?;
        length = u16::from_be_bytes(bytes) as u64;
    } else if length == 127 {
        let mut bytes = [0u8; 8];
        read_exact(stream, &mut bytes)?;
        length = u64::from_be_bytes(bytes);
    }
    if length > MAX_CLIENT_FRAME as u64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "client frame too large",
        ));
    }
    let mut mask = [0u8; 4];
    if masked {
        read_exact(stream, &mut mask)?;
    }
    let mut payload = vec![0u8; length as usize];
    read_exact(stream, &mut payload)?;
    if masked {
        for (index, byte) in payload.iter_mut().enumerate() {
            *byte ^= mask[index & 3];
        }
    }
    let is_control = matches!(opcode, OP_CLOSE | OP_PING | OP_PONG);
    if rsv != 0 || !masked || !fin && is_control || length > 125 && is_control {
        return Ok(ClientFrame::Unsupported);
    }
    match opcode {
        OP_TEXT if fin => Ok(ClientFrame::Text(payload)),
        OP_PING if fin => Ok(ClientFrame::Ping),
        OP_PONG if fin => Ok(ClientFrame::Pong),
        OP_CLOSE if fin => Ok(ClientFrame::Close),
        _ => Ok(ClientFrame::Unsupported),
    }
}

pub(crate) fn write_ws_frame(stream: &mut TcpStream, opcode: u8, payload: &[u8]) -> io::Result<()> {
    let mut head = Vec::with_capacity(10);
    head.push(0x80 | opcode);
    if payload.len() < 126 {
        head.push(payload.len() as u8);
    } else if payload.len() <= u16::MAX as usize {
        head.push(126);
        head.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    } else {
        head.push(127);
        head.extend_from_slice(&(payload.len() as u64).to_be_bytes());
    }
    stream.write_all(&head)?;
    stream.write_all(payload)?;
    stream.flush()
}

pub(crate) fn send_ws_json(stream: &mut TcpStream, value: &impl Serialize) -> io::Result<()> {
    let bytes = serde_json::to_vec(value).map_err(|error| {
        io::Error::new(io::ErrorKind::InvalidData, format!("frame encode: {error}"))
    })?;
    write_ws_frame(stream, OP_TEXT, &bytes)
}

pub(crate) fn close_ws(stream: &mut TcpStream, code: u16, reason: &str) {
    let mut payload = code.to_be_bytes().to_vec();
    let mut bytes = reason.as_bytes();
    if bytes.len() > 123 {
        bytes = &bytes[..123];
    }
    payload.extend_from_slice(bytes);
    let _ = write_ws_frame(stream, OP_CLOSE, &payload);
    let _ = stream.flush();
}
