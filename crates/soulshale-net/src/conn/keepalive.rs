//! The keepalive of a connection: the client's answer, and the kick of one that gives none.

use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::time::Duration;

use soulshale_platform::time::UNIX_EPOCH;
use soulshale_protocol::State;
use soulshale_protocol::packets::{configuration as cfg, play};
use soulshale_protocol::text::Component;
use tokio::time::Instant;

use super::{Conn, End, Result};
use crate::{Cut, KickCause, player::Latency};

/// How long a player whose kick for a missing keepalive answer plugins refused stays until they
/// are asked again.
const ASK_AGAIN: Duration = Duration::from_secs(1);

/// A timer of the read loop that fires this much too late: the server stood still, not the client.
const STALL: Duration = Duration::from_secs(1);

/// What was missing when a connection timed out, for the log.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Late {
    /// The login, the configuration or another state took too long.
    State,
    /// Nothing came from the client for this long.
    Silent(Duration),
    /// The client still sends, but has not answered the keepalive for this long.
    Unanswered(Duration),
    /// The client answered a keepalive the server had not sent.
    WrongAnswer,
}

impl std::fmt::Display for Late {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::State => f.write_str("timed out"),
            Self::Silent(t) => write!(f, "timed out: nothing received for {} s", t.as_secs()),
            Self::Unanswered(t) => write!(
                f,
                "timed out: still sending, but no answer to the keepalive for {} s",
                t.as_secs()
            ),
            Self::WrongAnswer => f.write_str("timed out: wrong answer to the keepalive"),
        }
    }
}

pub(super) struct KeepAlive {
    pub(super) enabled: bool,
    pub(super) next: Instant,
    /// The keepalives without an answer and when they were sent, the oldest first. Its wait
    /// ends the connection, and none is sent after that, so they are few.
    pub(super) pending: VecDeque<(i64, Instant)>,
    /// The wait for the answer began anew after the server stood still ([`Conn::stalled`]).
    pub(super) restarted: bool,
    /// The game was asked about the kick for a missing answer and may ask plugins
    /// ([`crate::KickHook`]): when to ask again if the player is still there.
    pub(super) ask_again: Option<Instant>,
    pub(super) latency: Latency,
    /// In play until the game wrote its first packet: the `SentLog::written` count on
    /// entering play.
    pub(super) login_mark: Option<usize>,
}

impl KeepAlive {
    /// Whether the client still has to answer the keepalive `id`.
    pub(super) fn awaits(&self, id: i64) -> bool {
        self.pending.iter().any(|&(sent, _)| sent == id)
    }

    /// When the read loop has to look again: the next keepalive or the end of the wait for the
    /// oldest answer; only when to ask again once that is over and the game keeps the player.
    pub(super) fn wake(&self, timeout: Duration) -> Instant {
        self.ask_again.unwrap_or_else(|| {
            self.pending
                .front()
                .and_then(|(_, sent)| sent.checked_add(timeout))
                .map_or(self.next, |due| due.min(self.next))
        })
    }
}

impl Conn {
    /// The timer of the read loop: the timeouts, and the next keepalive.
    pub(super) fn tick(&mut self) -> Result<()> {
        let now = Instant::now();
        if self.lost_until.is_some_and(|until| now >= until) {
            return Err(End::Closed(None));
        }
        // A client whose join the world has not taken yet (a slow server) has nothing to send:
        // its read timeout starts when the game writes to it (#601).
        if let Some(mark) = self.keepalive.login_mark
            && self.out.sent_log().written() == mark
        {
            self.last_read = now;
        }
        if self.deadline.is_some_and(|d| now >= d) {
            return Err(End::Timeout(Late::State));
        }
        if self.stalled(now) {
            return Ok(());
        }
        let silent = now.saturating_duration_since(self.last_read);
        if silent >= self.shared.config.read_timeout {
            return Err(self.timed_out(Late::Silent(silent)));
        }
        if !self.keepalive.enabled || self.back_to_configuration() {
            return Ok(());
        }
        if let Some(mark) = self.keepalive.login_mark {
            if self.out.sent_log().written() == mark {
                if now >= self.keepalive.next {
                    self.keepalive.next = now
                        .checked_add(self.shared.config.keepalive_interval)
                        .unwrap_or(now);
                }
                return Ok(());
            }
            self.keepalive.login_mark = None;
        }
        let oldest = self.keepalive.pending.front();
        if oldest.is_some_and(|&(_, sent)| {
            now.saturating_duration_since(sent) >= self.shared.config.keepalive_timeout
        }) {
            return self.keepalive_missed(now);
        }
        if now >= self.keepalive.next {
            self.send_keepalive(now);
        }
        Ok(())
    }

    fn send_keepalive(&mut self, now: Instant) {
        let id = i64::try_from(
            soulshale_platform::time::wall()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis(),
        )
        .unwrap_or_default();
        if self.keepalive.pending.is_empty() {
            self.keepalive.restarted = false;
        }
        self.keepalive.pending.push_back((id, now));
        self.keepalive.next = now
            .checked_add(self.shared.config.keepalive_interval)
            .unwrap_or(now);
        if self.state == State::Play {
            self.out.send(&play::clientbound::KeepAlive { id });
        } else {
            self.out.send(&cfg::clientbound::KeepAlive { id });
        }
    }

    /// Whether the client's time ran out while the server stood still (a machine without CPU
    /// time, a paused container): what the client sent meanwhile is not read yet, and it may not
    /// have got the keepalive. Its time begins anew, once until it answers.
    fn stalled(&mut self, now: Instant) -> bool {
        let config = &self.shared.config;
        let answer = self
            .keepalive
            .pending
            .front()
            .filter(|_| self.keepalive.enabled && !self.back_to_configuration());
        let due = [
            self.last_read.checked_add(config.read_timeout),
            answer.and_then(|(_, sent)| sent.checked_add(config.keepalive_timeout)),
        ];
        let Some(due) = due.into_iter().flatten().min() else {
            return false;
        };
        if self.keepalive.restarted
            || self.keepalive.ask_again.is_some()
            || now.saturating_duration_since(due) < STALL
        {
            return false;
        }
        self.keepalive.restarted = true;
        self.last_read = now;
        for (_, sent) in &mut self.keepalive.pending {
            *sent = now;
        }
        true
    }

    /// The end of a connection that timed out, told to the game before it sees it closed.
    fn timed_out(&self, late: Late) -> End {
        self.out.set_cut(match late {
            Late::Silent(_) => Cut::Silent,
            _ => Cut::Unanswered,
        });
        End::Timeout(late)
    }

    /// The client did not answer the keepalive in time. One that is silent is gone: it is
    /// dropped at once. Over one that still sends the game decides, where a plugin listens.
    pub(super) fn keepalive_missed(&mut self, now: Instant) -> Result<()> {
        if self.keepalive.ask_again.is_some_and(|at| now < at) {
            return Ok(());
        }
        let silent = now.saturating_duration_since(self.last_read);
        if silent >= self.shared.config.keepalive_timeout {
            return Err(self.timed_out(Late::Silent(silent)));
        }
        if !self.game_kicks(&timed_out(), KickCause::Timeout) {
            let waited = self
                .keepalive
                .pending
                .front()
                .map_or(Duration::ZERO, |&(_, sent)| {
                    now.saturating_duration_since(sent)
                });
            return Err(self.timed_out(Late::Unanswered(waited)));
        }
        self.keepalive.ask_again = now.checked_add(ASK_AGAIN);
        Ok(())
    }

    /// Whether the game takes over the kick of the player in play ([`crate::KickHook`]).
    pub(super) fn game_kicks(&self, reason: &Component, cause: KickCause) -> bool {
        let (Some(hook), Some(joined)) = (&self.shared.config.kick_hook, &self.joined_with) else {
            return false;
        };
        self.state == State::Play && hook.ask(joined.0.id, &self.details, reason, cause)
    }

    pub(super) fn keepalive_answer(&mut self, id: i64) -> Result<()> {
        match self.keepalive.pending.front() {
            Some(&(expected, sent)) if expected == id => {
                let rtt = u32::try_from(Instant::now().saturating_duration_since(sent).as_millis())
                    .unwrap_or(u32::MAX);
                let old = self.keepalive.latency.0.load(Ordering::Relaxed);
                let smoothed = (u64::from(old)
                    .saturating_mul(3)
                    .saturating_add(u64::from(rtt)))
                    / 4;
                self.keepalive.latency.0.store(
                    u32::try_from(smoothed).unwrap_or(u32::MAX),
                    Ordering::Relaxed,
                );
                self.keepalive.pending.pop_front();
                self.keepalive.restarted = false;
                self.keepalive.ask_again = None;
                Ok(())
            }
            // Like on Paper: a later one counts as answered, the oldest still wants its answer.
            _ if self.keepalive.awaits(id) => {
                self.keepalive.pending.retain(|&(sent, _)| sent != id);
                Ok(())
            }
            // The challenges that wait, if any, still want their answers.
            _ if self.game_kicks(&timed_out(), KickCause::Timeout) => Ok(()),
            _ => Err(self.timed_out(Late::WrongAnswer)),
        }
    }
}

fn timed_out() -> Component {
    Component::translatable("disconnect.timeout", vec![])
}

#[cfg(test)]
pub(super) mod tests;
