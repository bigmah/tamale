//! The machine's sleeps: a laptop whose lid was closed, or that was left alone.
//!
//! Work here outlives one. Every session is a process of its own, and they're all there
//! when the machine wakes. What doesn't outlive it is a connection to anywhere else: the
//! other end gave up long ago, and nothing says so on this one, so whoever waits for an
//! answer goes on waiting. Nor do timeouts help soon, since they count only the time the
//! machine is awake. So whatever waits on the network watches for a wake as well
//! ([`Sleeps`]), and gives an answer that was due before it only a little longer
//! ([`timeout`]).
//!
//! After a wake the network can take a while to be there, and a machine with its lid closed
//! also wakes by itself for moments at a time, often without one. Being without a network is
//! therefore waited out ([`Patience`]) rather than counted as an attempt that failed.
//!
//! And a machine isn't let go to sleep under work in the first place, as far as macOS
//! leaves that to a program ([`Awake`]).

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// How often a [`Sleeps`] looks. A timer goes on where it was when the machine wakes, so
/// this is also about how long after a wake it's noticed.
const LOOK: Duration = Duration::from_secs(1);
/// A sleep shorter than this is let pass: connections outlast it.
const SHORTEST: Duration = Duration::from_secs(10);
/// How long an answer that was due when the machine went to sleep is still waited for once
/// it's awake. A connection that did outlast the sleep has said something by then.
pub const AFTER_WAKE: Duration = Duration::from_secs(30);

/// What a request that was lost to a sleep is said to have failed of.
pub const SLEPT: &str = "the connection was lost while this computer was asleep";

/// How long this machine has slept since it started.
fn slept_so_far() -> Duration {
    // Debug builds can be told that it slept: seconds in a file, added to the real ones.
    #[cfg(debug_assertions)]
    if let Some(path) = std::env::var_os("TAMALE_FAKE_SLEEP") {
        let said = std::fs::read_to_string(path).unwrap_or_default();
        return clocks() + Duration::from_secs(said.trim().parse().unwrap_or(0));
    }
    clocks()
}

/// The clock that goes on while the machine sleeps, less the one that stops.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn clocks() -> Duration {
    #[cfg(target_os = "macos")]
    const CLOCKS: (libc::clockid_t, libc::clockid_t) =
        (libc::CLOCK_MONOTONIC_RAW, libc::CLOCK_UPTIME_RAW);
    #[cfg(target_os = "linux")]
    const CLOCKS: (libc::clockid_t, libc::clockid_t) =
        (libc::CLOCK_BOOTTIME, libc::CLOCK_MONOTONIC);
    let read = |clock| {
        let mut at = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: `at` is a valid place for the time, which is all the call writes to.
        let read = unsafe { libc::clock_gettime(clock, &mut at) } == 0;
        read.then(|| Duration::new(at.tv_sec as u64, at.tv_nsec as u32))
    };
    match (read(CLOCKS.0), read(CLOCKS.1)) {
        (Some(all), Some(awake)) => all.saturating_sub(awake),
        _ => Duration::ZERO,
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn clocks() -> Duration {
    Duration::ZERO
}

/// Notices the machine's sleeps, from when it's made.
#[derive(Clone)]
pub struct Sleeps {
    slept: Arc<dyn Fn() -> Duration + Send + Sync>,
    seen: Duration,
    /// One was noticed since [`Sleeps::any`] was last asked.
    noticed: bool,
}

impl Sleeps {
    pub fn new() -> Self {
        Self::told_by(slept_so_far)
    }

    /// One that goes by `slept` for how long the machine has slept.
    pub fn told_by(slept: impl Fn() -> Duration + Send + Sync + 'static) -> Self {
        let seen = slept();
        Self {
            slept: Arc::new(slept),
            seen,
            noticed: false,
        }
    }

    /// Waits until the machine has slept for long enough to lose its connections and is
    /// awake again, and says how long it slept. A sleep since the last call is told of at
    /// once. Nothing is missed if this is dropped before it returns.
    pub async fn woke(&mut self) -> Duration {
        loop {
            if let Some(slept) = self.look() {
                return slept;
            }
            tokio::time::sleep(LOOK).await;
        }
    }

    /// Whether the machine has slept since this was last asked.
    pub fn any(&mut self) -> bool {
        self.look();
        std::mem::take(&mut self.noticed)
    }

    fn look(&mut self) -> Option<Duration> {
        let now = (self.slept)();
        let slept = now.saturating_sub(self.seen);
        (slept >= SHORTEST).then(|| {
            self.seen = now;
            self.noticed = true;
            slept
        })
    }
}

/// Why something waited for with [`timeout`] didn't come.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Late {
    /// The time it had is over.
    Limit,
    /// The machine slept, and it hasn't come since.
    Slept,
}

/// Waits for `future` for up to `limit`, or for [`AFTER_WAKE`] from when the machine wakes
/// if it sleeps meanwhile, whichever is sooner.
pub async fn timeout<F: Future>(
    sleeps: &mut Sleeps,
    limit: Duration,
    future: F,
) -> Result<F::Output, Late> {
    tokio::pin!(future);
    let mut deadline = tokio::time::Instant::now() + limit;
    let mut late = Late::Limit;
    loop {
        tokio::select! {
            biased;
            output = &mut future => return Ok(output),
            () = tokio::time::sleep_until(deadline) => return Err(late),
            _ = sleeps.woke() => {
                let sooner = tokio::time::Instant::now() + AFTER_WAKE;
                if sooner < deadline {
                    deadline = sooner;
                    late = Late::Slept;
                }
            }
        }
    }
}

/// Whether an error (in lower case) reads like there's no network. A refusal doesn't:
/// something is there, and says no.
fn reads_as_offline(error: &str) -> bool {
    const SIGNS: [&str; 13] = [
        // reqwest, for the API backends and Codex.
        "dns error",
        "failed to lookup address",
        "network is unreachable",
        "network is down",
        "no route to host",
        // Claude Code, and Node's names for the same.
        "unable to connect to api",
        "enotfound",
        "eai_again",
        "enetunreach",
        "enetdown",
        "ehostunreach",
        "check your internet connection",
        "could not resolve",
    ];
    !reads_as_answer(error) && SIGNS.iter().any(|sign| error.contains(sign))
}

/// Whether an error (in lower case) reads like a connection that was lost, for whatever
/// reason. After a sleep that's the sleep.
fn reads_as_lost(error: &str) -> bool {
    const SIGNS: [&str; 13] = [
        SLEPT,
        "connection reset",
        "connection closed",
        "connection error",
        "connect error",
        "error sending request",
        "error decoding response body",
        "socket connection was closed",
        "timed out",
        "timeout",
        "fetch failed",
        "econnreset",
        "stream disconnected",
    ];
    !reads_as_answer(error) && SIGNS.iter().any(|sign| error.contains(sign))
}

fn reads_as_answer(error: &str) -> bool {
    const SIGNS: [&str; 9] = [
        "refused",
        "certificate",
        "ssl",
        "proxy",
        "sign in to network",
        "limit",
        "quota",
        "overloaded",
        "unauthorized",
    ];
    SIGNS.iter().any(|sign| error.contains(sign))
}

/// Whether a model has answered since this process started. Until one has, a host that can't
/// be found is likelier to be misspelled than out of reach.
static ANSWERED: AtomicBool = AtomicBool::new(false);

/// This process was started by one whose model answers: a dev, or a dev's worker. It waits
/// for the network from its first request on.
pub fn expect_answers() {
    ANSWERED.store(true, Ordering::Relaxed);
}

/// How long a turn waits for a network that's gone, on top of the attempts it has for
/// everything else.
#[derive(Default)]
pub struct Patience {
    /// Something was lost to a sleep: what the wake finds may be a network that isn't
    /// there yet.
    slept: bool,
    /// Since when nothing has got through, and how often it was tried.
    since: Option<tokio::time::Instant>,
    tries: u32,
}

impl Patience {
    /// How long the network may be gone before the turn is given up, counted while the
    /// machine is awake.
    const LONGEST: Duration = Duration::from_secs(60 * 60);

    /// A request failed with `error`. If that's a connection lost to a sleep or to a
    /// network that's gone, how long to wait before trying again; `None` for any other
    /// failure, and once the network has been gone for too long.
    pub fn lost(&mut self, error: &str) -> Option<Duration> {
        let error = error.to_lowercase();
        self.slept |= error.contains(SLEPT);
        let worked = self.slept || ANSWERED.load(Ordering::Relaxed);
        let lost = worked && reads_as_offline(&error) || self.slept && reads_as_lost(&error);
        lost.then(|| self.wait())?
    }

    /// The machine slept while an answer was due.
    pub fn slept(&mut self) {
        self.slept = true;
    }

    fn wait(&mut self) -> Option<Duration> {
        let since = *self.since.get_or_insert_with(tokio::time::Instant::now);
        if since.elapsed() > Self::LONGEST {
            return None;
        }
        self.tries += 1;
        Some(Duration::from_secs(1 << self.tries.min(5)).min(Duration::from_secs(30)))
    }

    /// How many times it has been tried since something last got through.
    pub fn tries(&self) -> u32 {
        self.tries
    }

    /// The model answered.
    pub fn answered(&mut self) {
        ANSWERED.store(true, Ordering::Relaxed);
        *self = Self::default();
    }
}

/// Keeps the machine awake while there's work (`agent.keep_awake`): a Mac that's left alone
/// doesn't go to sleep then. Closing its lid is another matter. While it's plugged in it's
/// asked not to sleep for that either, which macOS may or may not go along with; on its
/// battery a closed lid is sleep, whatever a program asks for.
#[derive(Default)]
pub struct Awake {
    #[cfg(target_os = "macos")]
    held: Option<std::process::Child>,
    /// It couldn't be asked for: not tried again.
    #[cfg(target_os = "macos")]
    failed: bool,
}

#[cfg(target_os = "macos")]
impl Awake {
    pub fn keep(&mut self, on: bool) {
        if !on {
            if let Some(mut held) = self.held.take() {
                let _ = held.kill();
                let _ = held.wait();
            }
            return;
        }
        if self.held.is_some() || self.failed {
            return;
        }
        // It ends with this process however that goes (`-w`), and lets go then.
        let started = std::process::Command::new("/usr/bin/caffeinate")
            .args(["-i", "-s", "-w", &std::process::id().to_string()])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        self.failed = started.is_err();
        self.held = started.ok();
    }
}

#[cfg(target_os = "macos")]
impl Drop for Awake {
    fn drop(&mut self) {
        self.keep(false);
    }
}

#[cfg(not(target_os = "macos"))]
impl Awake {
    pub fn keep(&mut self, _on: bool) {}
}

#[cfg(test)]
pub mod tests {
    use std::sync::atomic::AtomicU64;

    use super::*;

    /// A machine that has slept for as many seconds as the number says.
    pub fn sleeper() -> (Arc<AtomicU64>, Sleeps) {
        let slept = Arc::new(AtomicU64::new(0));
        let told = slept.clone();
        let sleeps = Sleeps::told_by(move || Duration::from_secs(told.load(Ordering::Relaxed)));
        (slept, sleeps)
    }

    #[tokio::test(start_paused = true)]
    async fn a_wake_is_told_of_once_and_a_nap_isnt() {
        let (slept, mut sleeps) = sleeper();
        let soon = Duration::from_secs(5);
        assert!(tokio::time::timeout(soon, sleeps.woke()).await.is_err());
        slept.store(4, Ordering::Relaxed);
        assert!(tokio::time::timeout(soon, sleeps.woke()).await.is_err());
        slept.store(3600, Ordering::Relaxed);
        assert_eq!(sleeps.woke().await, Duration::from_secs(3600));
        assert!(tokio::time::timeout(soon, sleeps.woke()).await.is_err());
        // The clocks this goes by are there, and agree that nothing slept just now.
        let before = slept_so_far();
        assert!(slept_so_far().saturating_sub(before) < Duration::from_secs(1));
    }

    #[tokio::test(start_paused = true)]
    async fn an_answer_due_before_a_sleep_is_waited_for_only_a_little_after_it() {
        let limit = Duration::from_secs(300);
        let never = || std::future::pending::<()>();
        let (slept, mut sleeps) = sleeper();
        let start = tokio::time::Instant::now();
        assert_eq!(timeout(&mut sleeps, limit, never()).await, Err(Late::Limit));
        assert_eq!(start.elapsed(), limit);

        let start = tokio::time::Instant::now();
        slept.store(7200, Ordering::Relaxed);
        assert_eq!(timeout(&mut sleeps, limit, never()).await, Err(Late::Slept));
        assert!(
            start.elapsed() <= AFTER_WAKE + LOOK,
            "{:?}",
            start.elapsed()
        );

        // One that comes after all is taken.
        slept.store(9000, Ordering::Relaxed);
        let answer = async {
            tokio::time::sleep(Duration::from_secs(12)).await;
            7
        };
        assert_eq!(timeout(&mut sleeps, limit, answer).await, Ok(7));
        // What was to be over sooner still is.
        slept.store(9999, Ordering::Relaxed);
        let start = tokio::time::Instant::now();
        let short = Duration::from_secs(3);
        assert_eq!(timeout(&mut sleeps, short, never()).await, Err(Late::Limit));
        assert_eq!(start.elapsed(), short);
    }

    #[tokio::test(start_paused = true)]
    async fn a_network_thats_gone_is_waited_for_and_given_up_in_the_end() {
        let mut patience = Patience::default();
        let mut waited = Duration::ZERO;
        while let Some(wait) = patience.wait() {
            assert!(wait <= Duration::from_secs(30));
            waited += wait;
            tokio::time::sleep(wait).await;
        }
        assert!(waited > Patience::LONGEST && waited < Patience::LONGEST * 2);
        patience.answered();
        assert_eq!(patience.lost("dns error"), Some(Duration::from_secs(2)));
        assert_eq!(patience.tries(), 1);
        assert_eq!(patience.lost("400 Bad Request"), None);
        // A request that's merely late has the ordinary attempts, unless the machine slept.
        assert_eq!(patience.lost("the request timed out"), None);
        patience.slept();
        assert!(patience.lost("the request timed out").is_some());
    }

    #[test]
    fn a_lost_connection_is_told_from_an_answer() {
        let offline = |e: &str| reads_as_offline(&e.to_lowercase());
        let lost = |e: &str| reads_as_lost(&e.to_lowercase());
        for gone in [
            "API Error: Unable to connect to API (ENOTFOUND)",
            "error sending request: dns error: failed to lookup address information",
            "tcp connect error: Network is unreachable (os error 51)",
        ] {
            assert!(offline(gone), "{gone}");
        }
        for cut in [
            "API Error: Connection error.",
            "The socket connection was closed unexpectedly.",
            "stream disconnected before completion: idle timeout waiting for SSE",
            SLEPT,
        ] {
            assert!(lost(cut) && !offline(cut), "{cut}");
        }
        for answer in [
            "API Error: 529 overloaded_error",
            "tcp connect error: Connection refused (os error 61)",
            "Unable to connect to API (ConnectionRefused)",
            "Unable to connect to API: SSL certificate has expired",
            "Not logged in · Please run /login",
            "You've hit your limit · resets 3pm",
        ] {
            assert!(!offline(answer) && !lost(answer), "{answer}");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_machine_is_kept_awake_only_while_asked() {
        let mut awake = Awake::default();
        awake.keep(true);
        let pid = awake.held.as_ref().expect("caffeinate runs").id() as libc::pid_t;
        // Asked again, it's the same one.
        awake.keep(true);
        assert_eq!(awake.held.as_ref().unwrap().id() as libc::pid_t, pid);
        awake.keep(false);
        assert!(awake.held.is_none());
        // SAFETY: signal 0 only asks whether the process is there.
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
    }
}
