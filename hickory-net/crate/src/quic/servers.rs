//! What is known of the servers asked over QUIC: which don't answer (RFC 9250 section 5.2), and
//! how long they leave an idle connection open (section 4.4).

use core::{
    net::{IpAddr, SocketAddr},
    time::Duration,
};
use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Instant,
};

/// How long a server that didn't answer is left alone, doubled each time it doesn't again.
///
/// Far short of the RFC's hour: where nothing else may be asked, no name is looked up while a
/// server is left alone, though the network may work again. A handshake every two minutes is
/// little to ask of a server that stays silent.
const FIRST_WAIT: Duration = Duration::from_secs(30);
const LONGEST_WAIT: Duration = Duration::from_secs(120);

/// A server that answered this lately supports DoQ: when it can't be reached, the network is why.
const SUPPORTED_FOR: Duration = Duration::from_secs(3600);

/// An attempt given up on before this says nothing of the server.
const FAIR_CHANCE: Duration = Duration::from_secs(2);

/// The idle timeout this side offers, quinn's default. The connection's is the lower of the two
/// sides', which quinn doesn't tell.
const IDLE_TIMEOUT: Duration = Duration::from_secs(30);

/// The least it's taken to be, so that a new connection lasts for a query.
const LEAST_IDLE: Duration = Duration::from_secs(1);

const MAX_SERVERS: usize = 64;

/// A server under the name its certificate is for, asked from one of this computer's addresses:
/// another network may let through what this one doesn't.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Server {
    pub(super) at: SocketAddr,
    pub(super) name: Arc<str>,
    pub(super) from: Option<IpAddr>,
}

struct Known {
    server: Server,
    answered: Option<Instant>,
    /// How long to leave it alone, and since when.
    unanswered: Option<(Instant, Duration)>,
    /// The shortest an idle connection was found to have been closed after.
    idled_out: Duration,
}

impl Known {
    fn is_left_alone(&self, now: Instant) -> bool {
        self.unanswered
            .is_some_and(|(since, wait)| now.saturating_duration_since(since) < wait)
    }

    fn failed(&mut self, now: Instant) {
        let supported = self
            .answered
            .is_some_and(|at| now.saturating_duration_since(at) < SUPPORTED_FOR);
        // Attempts made at once count as one.
        if supported || self.is_left_alone(now) {
            return;
        }
        let wait = self
            .unanswered
            .map_or(FIRST_WAIT, |(_, wait)| (wait * 2).min(LONGEST_WAIT));
        self.unanswered = Some((now, wait));
    }
}

/// The servers known, the one that changed last at the end.
static KNOWN: Mutex<Vec<Known>> = Mutex::new(Vec::new());

fn known() -> MutexGuard<'static, Vec<Known>> {
    KNOWN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Forgets which servers didn't answer over QUIC, so the next query tries them again: for when
/// someone chose one anew.
pub fn forget_servers() {
    known().clear();
}

/// Has the servers that didn't answer over QUIC tried again at once: for a change of network.
/// What else is known of them stays, so one handshake lost just after the change doesn't have a
/// server that answered lately left alone.
pub fn try_silent_servers_again() {
    for server in known().iter_mut() {
        server.unanswered = None;
    }
}

impl Server {
    fn read<T>(&self, read: impl FnOnce(&Known) -> T) -> Option<T> {
        known().iter().find(|k| k.server == *self).map(read)
    }

    fn change(&self, change: impl FnOnce(&mut Known)) {
        let mut all = known();
        let mut this = match all.iter().position(|k| k.server == *self) {
            Some(at) => all.remove(at),
            None => Known {
                server: self.clone(),
                answered: None,
                unanswered: None,
                idled_out: IDLE_TIMEOUT,
            },
        };
        change(&mut this);
        if all.len() >= MAX_SERVERS {
            all.remove(0);
        }
        all.push(this);
    }

    /// Whether it didn't answer lately, and isn't to be tried yet.
    pub(super) fn is_left_alone(&self) -> bool {
        self.read(|k| k.is_left_alone(Instant::now()))
            .unwrap_or_default()
    }

    /// Whether a connection that has idled for `idle` may be over before a query gets there.
    pub(super) fn may_idle_out(&self, idle: Duration) -> bool {
        idle >= self.read(|k| k.idled_out).unwrap_or(IDLE_TIMEOUT) * 3 / 4
    }

    /// A connection was closed for having idled, no more than `idle` after its last answer.
    pub(super) fn idled_out(&self, idle: Duration) {
        self.change(|k| k.idled_out = k.idled_out.min(idle).max(LEAST_IDLE));
    }
}

/// A connection being made. Dropped, it counts as one that failed, if it had a fair chance.
pub(super) struct Attempt {
    server: Server,
    since: Instant,
    over: bool,
}

impl Attempt {
    pub(super) fn new(server: Server) -> Self {
        Self {
            server,
            since: Instant::now(),
            over: false,
        }
    }

    pub(super) fn succeeded(mut self) {
        self.over = true;
        self.server.change(|k| {
            k.answered = Some(Instant::now());
            k.unanswered = None;
        });
    }

    /// The server timed out, refused or failed the handshake.
    pub(super) fn failed(mut self) {
        self.over = true;
        self.count();
    }

    /// Something on this side failed, which says nothing of the server.
    pub(super) fn never_made(mut self) {
        self.over = true;
    }

    fn count(&self) {
        // Without an address of its own, this computer isn't on a network.
        if self.server.from.is_some() {
            self.server.change(|k| k.failed(Instant::now()));
        }
    }
}

impl Drop for Attempt {
    fn drop(&mut self) {
        if !self.over && self.since.elapsed() >= FAIR_CHANCE {
            self.count();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_is_soon_tried_again_after_a_long_outage() {
        let mut now = Instant::now();
        let mut server = Known {
            server: Server {
                at: SocketAddr::from(([192, 0, 2, 1], 853)),
                name: Arc::from("dns.example"),
                from: None,
            },
            answered: None,
            unanswered: None,
            idled_out: IDLE_TIMEOUT,
        };
        // Three hours with a lookup every ten seconds, none answered.
        for _ in 0..1080 {
            if !server.is_left_alone(now) {
                server.failed(now);
            }
            now += Duration::from_secs(10);
        }
        assert!(!server.is_left_alone(now + Duration::from_secs(120)));
    }

    #[test]
    fn a_silent_server_is_left_alone_ever_longer() {
        let mut now = Instant::now();
        let mut server = Known {
            server: Server {
                at: SocketAddr::from(([192, 0, 2, 1], 853)),
                name: Arc::from("dns.example"),
                from: None,
            },
            answered: None,
            unanswered: None,
            idled_out: IDLE_TIMEOUT,
        };
        assert!(!server.is_left_alone(now));
        let mut wait = FIRST_WAIT;
        for _ in 0..10 {
            server.failed(now);
            // Another attempt made at the same time.
            server.failed(now);
            assert!(server.is_left_alone(now + wait - Duration::from_secs(1)));
            now += wait;
            assert!(!server.is_left_alone(now));
            wait = (wait * 2).min(LONGEST_WAIT);
        }
        assert_eq!(wait, LONGEST_WAIT);

        // It answered: failing now is the network's doing, until that's long ago.
        server.answered = Some(now);
        server.unanswered = None;
        server.failed(now + Duration::from_secs(60));
        assert!(server.unanswered.is_none());
        now += SUPPORTED_FOR;
        server.failed(now);
        assert!(server.is_left_alone(now));
    }

    #[test]
    fn a_change_of_network_keeps_what_answered() {
        let server = Server {
            at: SocketAddr::from(([192, 0, 2, 77], 853)),
            name: Arc::from("changed.example"),
            from: None,
        };
        let now = Instant::now();
        server.change(|k| {
            k.answered = Some(now);
            k.unanswered = Some((now, FIRST_WAIT));
        });
        try_silent_servers_again();
        assert!(!server.is_left_alone());
        assert_eq!(server.read(|k| k.answered), Some(Some(now)));
        // A handshake lost now doesn't count against one that answered lately.
        server.change(|k| k.failed(now));
        assert!(!server.is_left_alone());
    }
}
