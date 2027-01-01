//! Bedrock players (`--bedrock`): they join over RakNet like the game client, load chunks and
//! walk, fly or stand. They know fewer movements than the Java bots ([`knows`]) and do not chat.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

use soulshale_bedrock::Version;
use soulshale_bedrock::client::{self, AuthInput, Client, input_flag, packet_id as id};
use tokio::sync::{OwnedSemaphorePermit, watch};

use super::{BotResult, CLIMB_SPEED, FLIGHT_Y, NEAR, PROBE_INTERVAL, Rng, SPREAD_SPEED, TICK};
use super::{WALK_SPEED, turn_deadline};
use crate::{ChunkHasher, Config, Metrics, Movement};

type Chunks = std::collections::HashSet<(i32, i32), std::hash::BuildHasherDefault<ChunkHasher>>;

/// Which bots are Bedrock players.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Players {
    /// The first this many.
    Count(u64),
    /// This share (0 to 1), spread evenly.
    Share(f64),
}

impl Players {
    /// `<n>` or `<n>%`.
    pub fn parse(text: &str) -> Result<Self, String> {
        let bad = || format!("--bedrock {text:?}: expected a number of bots or <n>%");
        match text.strip_suffix('%') {
            Some(percent) => percent
                .parse()
                .ok()
                .filter(|p| (0.0..=100.0).contains(p))
                .map(|p: f64| Self::Share(p / 100.0)),
            None => text.parse().ok().map(Self::Count),
        }
        .ok_or_else(bad)
    }

    /// Whether bot `index` is one.
    pub fn contains(self, index: u64) -> bool {
        match self {
            Self::Count(n) => index < n,
            Self::Share(s) => (s * (index + 1) as f64).floor() > (s * index as f64).floor(),
        }
    }
}

/// Whether Bedrock bots can move like this.
pub fn knows(movement: Movement) -> bool {
    matches!(
        movement,
        Movement::Random | Movement::Still | Movement::Straight { .. } | Movement::Spread { .. }
    )
}

/// Runs one bot until it is disconnected; records the outcome in `metrics`.
pub async fn run(
    index: u64,
    config: Arc<Config>,
    metrics: Arc<Metrics>,
    movement: watch::Receiver<Movement>,
    permit: OwnedSemaphorePermit,
) {
    let mut bot = Bot {
        index,
        config,
        metrics,
        movement,
        permit: Some(permit),
        started: Instant::now(),
        chunks: Chunks::default(),
        full_view: false,
        own: 0,
        pos: [0.0; 3],
        counted: (0, 0),
    };
    let reason = match bot.play().await {
        Ok(()) => "closed".to_owned(),
        Err(e) => e,
    };
    if bot.permit.is_none() {
        bot.metrics.online.fetch_sub(1, Relaxed);
        bot.metrics.disconnected.fetch_add(1, Relaxed);
    } else {
        bot.metrics.failed.fetch_add(1, Relaxed);
    }
    bot.metrics.error(format!("bedrock: {reason}"));
}

/// How a bot moves: the mode, its heading and its destination.
struct Walk {
    movement: Movement,
    /// Radians from +x to +z.
    heading: f64,
    home: [f32; 3],
    goal: Option<(f64, f64)>,
    next_turn: Option<tokio::time::Instant>,
}

struct Bot {
    index: u64,
    config: Arc<Config>,
    metrics: Arc<Metrics>,
    movement: watch::Receiver<Movement>,
    /// Held until the bot is in the world.
    permit: Option<OwnedSemaphorePermit>,
    started: Instant,
    chunks: Chunks,
    full_view: bool,
    own: u64,
    /// Eye position.
    pos: [f32; 3],
    /// Bytes received and sent that the metrics have already.
    counted: (u64, u64),
}

impl Bot {
    async fn connect(&self) -> BotResult<Client> {
        let (host, port) = (self.config.host.as_str(), self.config.port);
        let server = tokio::net::lookup_host((host, port))
            .await
            .map_err(|e| format!("{host}: {e}"))?
            .find(SocketAddr::is_ipv4)
            .ok_or("no IPv4 address")?;
        // The server limits handshakes per /24 network: every source is one of its own.
        let source = if server.ip().is_loopback() && self.config.source_ips > 0 {
            let k = self.index as u32 % self.config.source_ips.min(250);
            Ipv4Addr::new(127, 0, 2 + k as u8, 1)
        } else {
            Ipv4Addr::UNSPECIFIED
        };
        let name = format!("{}B{:05}", self.config.prefix, self.index);
        let xuid = format!("25354{:011}", self.index);
        let local = SocketAddr::from((source, 0));
        Client::connect_from(local, server, &xuid, &name, Version::latest()).await
    }

    async fn play(&mut self) -> BotResult<()> {
        let mut client = self.connect().await?;
        let start = client.recv(id::START_GAME).await?;
        let (own, spawn) = client::read_start_game(&start)?;
        self.own = own as u64;
        self.pos = spawn;
        let radius = self.config.view_distance.unsigned_abs().max(1);
        let request = client::request_chunk_radius(radius);
        client.send(id::REQUEST_CHUNK_RADIUS, &request).await?;
        loop {
            let (packet, body) = client.next(Duration::from_secs(30)).await?;
            self.received(&client, packet, &body);
            if packet == id::PLAY_STATUS {
                break;
            }
        }
        let initialized = client::initialized(self.own);
        client
            .send(id::SET_LOCAL_PLAYER_AS_INITIALIZED, &initialized)
            .await?;
        self.permit = None;
        self.metrics.joined.fetch_add(1, Relaxed);
        self.metrics.online.fetch_add(1, Relaxed);
        self.walk(client).await
    }

    /// Ticks: one input packet each, like the game client, which sends them standing too.
    async fn walk(&mut self, mut client: Client) -> BotResult<()> {
        let mut rng = Rng::new(self.config.seed ^ self.index.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let movement = *self.movement.borrow_and_update();
        let mut walk = self.start(movement, &mut rng);
        let mut next = tokio::time::Instant::now();
        let mut next_probe = Instant::now() + PROBE_INTERVAL;
        for tick in 0u64.. {
            if self.movement.has_changed().unwrap_or(false) {
                let movement = *self.movement.borrow_and_update();
                walk = self.start(movement, &mut rng);
            }
            let delta = self.step(&mut walk, &mut rng);
            let yaw = (walk.heading.to_degrees() - 90.0) as f32;
            let input = AuthInput {
                pitch: 0.0,
                yaw,
                position: self.pos,
                head_yaw: yaw,
                move_vector: [0.0; 2],
                flags: 1 << input_flag::VERTICAL_COLLISION,
                tick,
                delta,
            };
            let input = client::auth_input(&input, client.version());
            client.send(id::PLAYER_AUTH_INPUT, &input).await?;
            self.metrics.packets_out.fetch_add(1, Relaxed);
            if Instant::now() >= next_probe {
                next_probe += PROBE_INTERVAL;
                self.probe(walk.movement.flies());
            }
            next += TICK;
            loop {
                let left = next.saturating_duration_since(tokio::time::Instant::now());
                if left.is_zero() {
                    break;
                }
                match client.next(left).await {
                    Ok((packet, body)) => self.received(&client, packet, &body),
                    Err(e) if e == "timed out" => break,
                    Err(e) => return Err(e),
                }
            }
        }
        Ok(())
    }

    fn start(&self, movement: Movement, rng: &mut Rng) -> Walk {
        let goal = match movement {
            Movement::Spread { radius } => {
                let (angle, r) = (rng.range(0.0, std::f64::consts::TAU), rng.next_f64());
                let r = radius * r.sqrt();
                let at = self.pos.map(f64::from);
                Some((at[0] + r * angle.cos(), at[2] + r * angle.sin()))
            }
            _ => None,
        };
        Walk {
            movement,
            heading: rng.range(0.0, std::f64::consts::TAU),
            home: self.pos,
            goal,
            next_turn: turn_deadline(movement),
        }
    }

    /// Moves one tick and returns the move.
    fn step(&mut self, walk: &mut Walk, rng: &mut Rng) -> [f32; 3] {
        let speed = match walk.movement {
            Movement::Random => {
                let (dx, dz) = (walk.home[0] - self.pos[0], walk.home[2] - self.pos[2]);
                if f64::from(dx.hypot(dz)) > self.config.radius {
                    walk.heading = f64::from(dz).atan2(f64::from(dx));
                } else if rng.next_f64() < 1.0 / 60.0 {
                    walk.heading = rng.range(0.0, std::f64::consts::TAU);
                }
                WALK_SPEED
            }
            Movement::Straight { speed, .. } => {
                if walk
                    .next_turn
                    .is_some_and(|at| tokio::time::Instant::now() >= at)
                {
                    walk.heading = rng.range(0.0, std::f64::consts::TAU);
                    walk.next_turn = turn_deadline(walk.movement);
                }
                speed / 20.0
            }
            Movement::Spread { .. } => {
                let (x, z) = walk.goal.unwrap_or_default();
                let (dx, dz) = (x - f64::from(self.pos[0]), z - f64::from(self.pos[2]));
                let left = dx.hypot(dz);
                if left > 0.01 {
                    walk.heading = dz.atan2(dx);
                }
                left.min(SPREAD_SPEED / 20.0)
            }
            _ => 0.0,
        };
        let mut delta = [
            (walk.heading.cos() * speed) as f32,
            0.0,
            (walk.heading.sin() * speed) as f32,
        ];
        let to = chunk_at([self.pos[0] + delta[0], 0.0, self.pos[2] + delta[2]]);
        // Like the game: nobody moves into a chunk that has not arrived.
        let waits = speed > 0.0 && !self.chunks.contains(&to);
        if waits {
            delta = [0.0; 3];
        }
        if walk.movement.flies() {
            let climb = (FLIGHT_Y as f32 - self.pos[1]).min(CLIMB_SPEED as f32);
            delta[1] = climb.max(0.0);
            if speed > 0.01 {
                let cm = if waits { 0 } else { (speed * 100.0) as u64 };
                self.metrics.flown_cm.fetch_add(cm, Relaxed);
                self.metrics.flight_ticks.fetch_add(1, Relaxed);
                self.metrics
                    .stalled_ticks
                    .fetch_add(u64::from(waits), Relaxed);
            }
        }
        for (pos, d) in self.pos.iter_mut().zip(delta) {
            *pos += d;
        }
        delta
    }

    fn received(&mut self, client: &Client, packet: u32, body: &[u8]) {
        let bytes = client.bytes();
        let m = &self.metrics;
        m.bytes_in.fetch_add(bytes.0 - self.counted.0, Relaxed);
        m.bytes_out.fetch_add(bytes.1 - self.counted.1, Relaxed);
        self.counted = bytes;
        m.packets_in.fetch_add(1, Relaxed);
        match packet {
            id::LEVEL_CHUNK => {
                let Some(chunk) = client::read_level_chunk(body) else {
                    return;
                };
                m.chunks.fetch_add(1, Relaxed);
                if self.chunks.is_empty() && !self.full_view {
                    push_ms(&m.join_ms, self.started);
                }
                self.chunks.insert(chunk);
                if !self.full_view && self.missing().0 == 0 {
                    self.full_view = true;
                    push_ms(&self.metrics.full_view_ms, self.started);
                }
            }
            id::MOVE_PLAYER => {
                if let Some((who, at)) = client::read_move_player(body)
                    && who == self.own
                {
                    m.teleports.fetch_add(1, Relaxed);
                    self.pos = at;
                    // A walker that ran into a block climbs it: the bots do not read the terrain.
                    self.pos[1] += 1.0;
                }
            }
            _ => {}
        }
    }

    /// The chunks missing within the view distance (a circle), and how many belong there.
    fn missing(&self) -> (u64, u64) {
        let (center, view) = (
            chunk_at(self.pos),
            i32::from(self.config.view_distance.max(1)),
        );
        let (mut missing, mut all) = (0, 0);
        for dz in -view..=view {
            for dx in -view..=view {
                if dx * dx + dz * dz <= view * view {
                    let there = self.chunks.contains(&(center.0 + dx, center.1 + dz));
                    missing += u64::from(!there);
                    all += 1;
                }
            }
        }
        (missing, all)
    }

    /// Counts the chunks missing near the bot and in its view, and forgets those far behind it,
    /// which the server sends again.
    fn probe(&mut self, flies: bool) {
        let center = chunk_at(self.pos);
        let view = i32::from(self.config.view_distance.max(1));
        self.chunks
            .retain(|&(x, z)| (x - center.0).abs().max((z - center.1).abs()) <= view + 3);
        let near = |&(x, z): &(i32, i32)| (x - center.0).abs().max((z - center.1).abs()) <= NEAR;
        let all = ((2 * NEAR + 1) * (2 * NEAR + 1)) as u64;
        let there = self.chunks.iter().filter(|c| near(c)).count() as u64;
        let m = &self.metrics;
        m.near_checked.fetch_add(all, Relaxed);
        m.near_missing.fetch_add(all - there, Relaxed);
        let (missing, all) = self.missing();
        m.view_checked.fetch_add(all, Relaxed);
        m.view_missing.fetch_add(missing, Relaxed);
        if flies && let Ok(mut views) = m.view_chunks.lock() {
            let inside =
                |&(x, z): &(i32, i32)| (x - center.0).pow(2) + (z - center.1).pow(2) <= view * view;
            let there = self.chunks.iter().copied().filter(inside).collect();
            views.insert(self.index, (Instant::now(), there));
        }
    }
}

fn chunk_at(pos: [f32; 3]) -> (i32, i32) {
    (pos[0].floor() as i32 >> 4, pos[2].floor() as i32 >> 4)
}

fn push_ms(samples: &std::sync::Mutex<Vec<f64>>, since: Instant) {
    if let Ok(mut v) = samples.lock() {
        v.push(since.elapsed().as_secs_f64() * 1e3);
    }
}

#[test]
fn the_share_of_bedrock_players_is_spread_evenly() {
    let of = |text: &str| {
        let players = Players::parse(text).unwrap();
        (0..8)
            .map(|i| u8::from(players.contains(i)))
            .collect::<Vec<_>>()
    };
    assert_eq!(of("3"), [1, 1, 1, 0, 0, 0, 0, 0]);
    assert_eq!(of("25%"), [0, 0, 0, 1, 0, 0, 0, 1]);
    assert_eq!(of("100%"), [1; 8]);
    assert!(Players::parse("101%").is_err() && Players::parse("x").is_err());
}
