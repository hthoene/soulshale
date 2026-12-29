//! The RCON connection the real client runs set their scenes with.

use std::io::{Read as _, Write as _};
use std::net::TcpStream;
use std::time::Duration;

use crate::Result;

/// A minimal RCON client (Source RCON protocol, as Vanilla).
#[derive(Debug)]
pub(super) struct Rcon {
    stream: TcpStream,
    id: i32,
}

impl Rcon {
    pub(super) fn connect(port: u16, password: &str) -> Result<Self> {
        let stream = TcpStream::connect(("127.0.0.1", port)).map_err(|e| format!("rcon: {e}"))?;
        stream
            .set_read_timeout(Some(Duration::from_secs(30)))
            .map_err(|e| format!("rcon: {e}"))?;
        let mut r = Self { stream, id: 0 };
        let (id, _) = r.request(3, password)?;
        if id == -1 {
            return Err("rcon: wrong password".to_owned());
        }
        Ok(r)
    }

    fn request(&mut self, kind: i32, body: &str) -> Result<(i32, String)> {
        self.id = self.id.wrapping_add(1);
        let len = i32::try_from(body.len() + 10).map_err(|e| e.to_string())?;
        let mut packet = Vec::new();
        packet.extend(len.to_le_bytes());
        packet.extend(self.id.to_le_bytes());
        packet.extend(kind.to_le_bytes());
        packet.extend(body.as_bytes());
        packet.extend([0, 0]);
        self.stream
            .write_all(&packet)
            .map_err(|e| format!("rcon: {e}"))?;
        let mut head = [0u8; 4];
        self.stream
            .read_exact(&mut head)
            .map_err(|e| format!("rcon: {e}"))?;
        let len = usize::try_from(i32::from_le_bytes(head)).map_err(|e| e.to_string())?;
        let mut rest = vec![0u8; len];
        self.stream
            .read_exact(&mut rest)
            .map_err(|e| format!("rcon: {e}"))?;
        let id = rest
            .get(..4)
            .and_then(|b| b.try_into().ok())
            .map_or(-1, i32::from_le_bytes);
        let text = rest.get(8..len.saturating_sub(2)).unwrap_or_default();
        Ok((id, String::from_utf8_lossy(text).into_owned()))
    }

    pub(super) fn cmd(&mut self, command: &str) -> Result<String> {
        self.request(2, command).map(|(_, text)| text)
    }
}
