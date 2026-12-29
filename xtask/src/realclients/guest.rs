//! A second player for the "events" step: a headless client of the server's own version that
//! joins the server directly (not through the relay) and stands next to the real client.

use std::net::TcpStream;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use soulshale_protocol::Packet;
use soulshale_protocol::client::{ClientError, ClientResult, TestClient};
use soulshale_protocol::codec::{Decode, Reader};
use soulshale_protocol::packets::handshake::Intent;
use soulshale_protocol::packets::play::clientbound as cb;
use soulshale_protocol::packets::play::serverbound as sb;

use super::sleep_ms;
use crate::Result;

type Net = TestClient<TcpStream>;
type Act = Box<dyn FnOnce(&mut Net) -> ClientResult<()> + Send>;

/// What the server told the guest last.
#[derive(Debug, Default, Clone)]
struct Seen {
    entity: i32,
    pos: [f64; 3],
    error: Option<String>,
}

/// The guest; it leaves when dropped.
#[derive(Debug)]
pub(super) struct Guest {
    acts: Option<Sender<Act>>,
    seen: Arc<Mutex<Seen>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Guest {
    /// Joins as `name`.
    #[allow(
        clippy::disallowed_methods,
        reason = "client thread of a test tool, not a server thread"
    )]
    pub(super) fn join(port: u16, name: &str) -> Result<Self> {
        let stream = TcpStream::connect(("127.0.0.1", port)).map_err(|e| format!("guest: {e}"))?;
        stream
            .set_read_timeout(Some(Duration::from_secs(20)))
            .map_err(|e| format!("guest: {e}"))?;
        let mut net = TestClient::new(stream);
        net.handshake("127.0.0.1", port, Intent::Login)
            .and_then(|()| net.login(name, None))
            .and_then(|_| net.configure())
            .and_then(|()| {
                let tick = Some(Duration::from_millis(20));
                Ok(net.stream_mut().set_read_timeout(tick)?)
            })
            .map_err(|e| format!("guest: {e}"))?;
        let (acts, queue) = channel();
        let seen = Arc::new(Mutex::new(Seen::default()));
        let shared = Arc::clone(&seen);
        let thread = std::thread::spawn(move || {
            if let Err(e) = run(&mut net, &queue, &shared)
                && let Ok(mut s) = shared.lock()
            {
                s.error = Some(e.to_string());
            }
        });
        let guest = Self {
            acts: Some(acts),
            seen,
            thread: Some(thread),
        };
        let start = Instant::now();
        while guest.seen()?.pos == [0.0; 3] {
            if start.elapsed() > Duration::from_secs(20) {
                return Err("guest: not in the world after 20 s".to_owned());
            }
            sleep_ms(50);
        }
        Ok(guest)
    }

    fn seen(&self) -> Result<Seen> {
        let seen = self.seen.lock().map_err(|e| e.to_string())?.clone();
        match seen.error {
            Some(e) => Err(format!("guest: {e}")),
            None => Ok(seen),
        }
    }

    pub(super) fn entity(&self) -> Result<i32> {
        Ok(self.seen()?.entity)
    }

    pub(super) fn send<P: Packet + Send + 'static>(&self, packet: P) -> Result<()> {
        self.seen()?;
        self.acts
            .as_ref()
            .and_then(|a| a.send(Box::new(move |net| net.send(&packet))).ok())
            .ok_or("guest: gone".to_owned())
    }

    /// Moves by `by` from where the server put it last, one step per tick, turning its head.
    pub(super) fn walk(&self, by: [f64; 3], steps: u8) -> Result<()> {
        let from = self.seen()?.pos;
        for i in 1..=steps {
            let part = f64::from(i) / f64::from(steps);
            let [x, y, z] = [0, 1, 2].map(|k: usize| from[k] + by[k] * part);
            let turn = f32::from(i) * 15.0;
            self.send(sb::MovePlayerPosRot {
                x,
                y,
                z,
                y_rot: 180.0 + turn,
                x_rot: turn / 4.0,
                flags: sb::MoveFlags {
                    on_ground: by[1] == 0.0,
                    horizontal_collision: false,
                },
            })?;
            // One position per client tick, else the server kicks.
            self.send(sb::ClientTickEnd)?;
            sleep_ms(50);
        }
        if let Ok(mut s) = self.seen.lock() {
            s.pos = [0, 1, 2].map(|k: usize| from[k] + by[k]);
        }
        Ok(())
    }
}

impl Drop for Guest {
    fn drop(&mut self) {
        self.acts = None;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Answers what a client has to answer and sends what the queue holds, until the queue closes.
fn run(net: &mut Net, queue: &Receiver<Act>, seen: &Mutex<Seen>) -> ClientResult<()> {
    let mut tick = Instant::now();
    loop {
        loop {
            match queue.try_recv() {
                Ok(act) => act(net)?,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return Ok(()),
            }
        }
        if tick.elapsed() >= Duration::from_millis(50) {
            tick = Instant::now();
            net.send(&sb::ClientTickEnd)?;
        }
        match net.recv_raw() {
            Ok(packet) => answer(net, &packet, seen)?,
            Err(ClientError::Io(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(e) => return Err(e),
        }
    }
}

fn answer(net: &mut Net, packet: &[u8], seen: &Mutex<Seen>) -> ClientResult<()> {
    let mut r = Reader::new(packet);
    match r.varint()? {
        cb::KeepAlive::ID => {
            let id = cb::KeepAlive::decode(&mut r)?.id;
            net.send(&sb::KeepAlive { id })
        }
        cb::Ping::ID => {
            let id = cb::Ping::decode(&mut r)?.id;
            net.send(&sb::Pong { id })
        }
        cb::ChunkBatchFinished::ID => net.send(&sb::ChunkBatchReceived {
            desired_chunks_per_tick: 20.0,
        }),
        cb::Login::ID => {
            let entity = r.i32()?;
            if let Ok(mut s) = seen.lock() {
                s.entity = entity;
            }
            net.send(&sb::PlayerLoaded)
        }
        cb::Respawn::ID => net.send(&sb::PlayerLoaded),
        // The server teleports it by absolute positions only (`/tp`, joining, respawning).
        cb::PlayerPosition::ID => {
            let p = cb::PlayerPosition::decode(&mut r)?;
            let pos = p.change.position;
            if let Ok(mut s) = seen.lock() {
                s.pos = [pos.x, pos.y, pos.z];
            }
            net.send(&sb::AcceptTeleportation {
                id: p.teleport_id,
                x: pos.x,
                y: pos.y,
                z: pos.z,
                y_rot: p.change.y_rot,
                x_rot: p.change.x_rot,
            })
        }
        cb::Disconnect::ID => Err(ClientError::Disconnected(
            cb::Disconnect::decode(&mut r)?.reason.plain(),
        )),
        _ => Ok(()),
    }
}
