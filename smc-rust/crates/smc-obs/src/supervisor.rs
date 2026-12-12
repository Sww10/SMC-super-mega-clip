//! Keeps the recorder alive: notices when OBS is gone and starts it again, with growing pauses,
//! and gives up (visibly) instead of crash-looping forever.

use std::time::{Duration, Instant};

/// Pause before the 1st, 2nd, ... restart. One more crash than this within `WINDOW`: give up.
const PAUSES: [Duration; 4] =
    [Duration::from_secs(1), Duration::from_secs(3), Duration::from_secs(10), Duration::from_secs(30)];
/// Crashes older than this are forgiven.
const WINDOW: Duration = Duration::from_secs(600);

/// When to restart. Pure: the caller says what time it is.
#[derive(Default, Debug)]
pub struct RestartPolicy {
    crashes: Vec<Instant>,
}

impl RestartPolicy {
    /// OBS died (or did not start). How long to wait before the next try; `None` = give up.
    pub fn crashed(&mut self, now: Instant) -> Option<Duration> {
        self.crashes.retain(|t| now.saturating_duration_since(*t) < WINDOW);
        self.crashes.push(now);
        PAUSES.get(self.crashes.len() - 1).copied()
    }

    /// The user pressed "try again".
    pub fn reset(&mut self) {
        self.crashes.clear();
    }
}

#[cfg(windows)]
pub use process::{Change, Supervisor};

#[cfg(windows)]
mod process {
    use super::*;
    use crate::client::ObsClient;
    use crate::engine::{Engine, EngineConfig, EngineError};

    /// Something the app must react to.
    #[derive(Debug)]
    pub enum Change {
        /// A new OBS process runs: call `engine().connect(..)` and set the replay length again.
        Started,
        /// OBS closed although nobody asked it to. `retry_in: None` = gave up, tell the user.
        Died { code: u32, retry_in: Option<Duration> },
        /// OBS could not be started.
        StartFailed { error: EngineError, retry_in: Option<Duration> },
    }

    pub struct Supervisor {
        cfg: EngineConfig,
        engine: Option<Engine>,
        policy: RestartPolicy,
        /// When to start OBS; `None` while it runs or after giving up.
        start_at: Option<Instant>,
    }

    impl Supervisor {
        /// Nothing happens until the first `tick`.
        pub fn new(cfg: EngineConfig) -> Supervisor {
            Supervisor { cfg, engine: None, policy: RestartPolicy::default(), start_at: Some(Instant::now()) }
        }

        pub fn engine(&self) -> Option<&Engine> {
            self.engine.as_ref()
        }

        /// Call about once a second, from a worker thread.
        pub fn tick(&mut self) -> Option<Change> {
            let now = Instant::now();
            if let Some(code) = self.engine.as_ref().and_then(Engine::exit_code) {
                self.engine = None;
                return Some(Change::Died { code, retry_in: self.plan_retry(now) });
            }
            if self.start_at.is_none_or(|t| now < t) {
                return None;
            }
            match Engine::start(&self.cfg) {
                Ok(e) => {
                    self.engine = Some(e);
                    self.start_at = None;
                    Some(Change::Started)
                }
                Err(error) => Some(Change::StartFailed { error, retry_in: self.plan_retry(now) }),
            }
        }

        /// Start over after giving up.
        pub fn retry_now(&mut self) {
            if self.engine.is_none() {
                self.policy.reset();
                self.start_at = Some(Instant::now());
            }
        }

        /// Stop OBS and do not bring it back. Returns true if OBS closed by itself. See `Engine::stop`.
        pub fn shut_down(&mut self, client: Option<ObsClient>, patience: Duration) -> bool {
            self.start_at = None;
            self.engine.take().is_none_or(|e| e.exit_code().is_some() || e.stop(client, patience))
        }

        fn plan_retry(&mut self, now: Instant) -> Option<Duration> {
            let pause = self.policy.crashed(now);
            self.start_at = pause.map(|p| now + p);
            pause
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_missing_engine_is_reported_and_retried_later() {
            let mut s = Supervisor::new(EngineConfig { port: 1, ..EngineConfig::new("C:/no/such/engine") });
            let change = s.tick();
            assert!(
                matches!(&change, Some(Change::StartFailed { error: EngineError::Missing(_), retry_in: Some(_) })),
                "{change:?}"
            );
            assert!(s.tick().is_none(), "waiting");
            s.retry_now();
            assert!(matches!(s.tick(), Some(Change::StartFailed { .. })));
            assert!(s.shut_down(None, Duration::ZERO));
            assert!(s.tick().is_none(), "stays down");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pauses_grow_and_then_it_gives_up() {
        let t = Instant::now();
        let mut p = RestartPolicy::default();
        let got: Vec<_> = (0..5).map(|i| p.crashed(t + Duration::from_secs(i)).map(|d| d.as_secs())).collect();
        assert_eq!(got, [Some(1), Some(3), Some(10), Some(30), None]);
        p.reset();
        assert_eq!(p.crashed(t), Some(PAUSES[0]));
    }

    #[test]
    fn rare_crashes_never_add_up() {
        let t = Instant::now();
        let mut p = RestartPolicy::default();
        for i in 0..20 {
            assert_eq!(p.crashed(t + Duration::from_secs(601 * i)), Some(PAUSES[0]));
        }
    }
}
