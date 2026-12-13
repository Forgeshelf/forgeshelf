//! Login throttling: failed attempts are counted per account and per client
//! address over a sliding window; past the limit, attempts are refused
//! before the (deliberately slow) password check.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Failed attempts allowed per account within `WINDOW`.
pub const PER_ACCOUNT: usize = 5;
/// Failed attempts allowed per client address within `WINDOW`.
pub const PER_ADDRESS: usize = 20;
pub const WINDOW: Duration = Duration::from_secs(15 * 60);
/// Keys tracked at most: old ones are pruned first, then the map is cleared
/// rather than growing without bound under a flood of random user names.
const MAX_KEYS: usize = 100_000;

#[derive(Default)]
pub struct LoginThrottle {
    failures: Mutex<HashMap<String, VecDeque<Instant>>>,
}

impl LoginThrottle {
    /// `Err(wait)` when the account or the address has too many recent
    /// failures.
    pub fn check(&self, account: &str, address: &str) -> Result<(), Duration> {
        self.check_at(account, address, Instant::now())
    }

    pub fn record_failure(&self, account: &str, address: &str) {
        self.record_failure_at(account, address, Instant::now());
    }

    /// `Err(wait)` when the address has too many recent failures: for
    /// credentials tied to no account name (API tokens).
    pub fn check_address(&self, address: &str) -> Result<(), Duration> {
        self.check_keys(&[(address_key(address), PER_ADDRESS)], Instant::now())
    }

    /// A failure counted against the address only: a wrong API token locks
    /// no account.
    pub fn record_address_failure(&self, address: &str) {
        self.record_at(&[address_key(address)], Instant::now());
    }

    /// A successful login clears the account's failures (not the address').
    pub fn record_success(&self, account: &str) {
        self.lock().remove(&account_key(account));
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, VecDeque<Instant>>> {
        self.failures.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn check_at(&self, account: &str, address: &str, now: Instant) -> Result<(), Duration> {
        self.check_keys(
            &[
                (account_key(account), PER_ACCOUNT),
                (address_key(address), PER_ADDRESS),
            ],
            now,
        )
    }

    fn check_keys(&self, keys: &[(String, usize)], now: Instant) -> Result<(), Duration> {
        let mut map = self.lock();
        let mut wait = Duration::ZERO;
        for (key, limit) in keys {
            let limit = *limit;
            if let Some(times) = map.get_mut(key) {
                prune(times, now);
                if times.len() >= limit {
                    let oldest = times[times.len() - limit];
                    wait = wait.max(WINDOW.saturating_sub(now - oldest));
                }
            }
        }
        if wait.is_zero() {
            Ok(())
        } else {
            Err(wait.max(Duration::from_secs(1)))
        }
    }

    fn record_failure_at(&self, account: &str, address: &str, now: Instant) {
        self.record_at(&[account_key(account), address_key(address)], now);
    }

    fn record_at(&self, keys: &[String], now: Instant) {
        let mut map = self.lock();
        if map.len() >= MAX_KEYS {
            map.retain(|_, times| {
                prune(times, now);
                !times.is_empty()
            });
            if map.len() >= MAX_KEYS {
                map.clear();
            }
        }
        for key in keys {
            let times = map.entry(key.clone()).or_default();
            prune(times, now);
            times.push_back(now);
        }
    }
}

fn prune(times: &mut VecDeque<Instant>, now: Instant) {
    while times.front().is_some_and(|t| now - *t >= WINDOW) {
        times.pop_front();
    }
}

fn account_key(account: &str) -> String {
    format!("account:{}", account.trim().to_lowercase())
}

fn address_key(address: &str) -> String {
    format!("address:{address}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accounts_lock_after_repeated_failures_until_the_window_passes() {
        let t = LoginThrottle::default();
        let start = Instant::now();
        for i in 0..PER_ACCOUNT {
            assert!(
                t.check_at("admin", "10.0.0.1", start).is_ok(),
                "attempt {i}"
            );
            t.record_failure_at("admin", "10.0.0.1", start);
        }
        let wait = t.check_at("ADMIN ", "10.0.0.2", start).unwrap_err();
        assert_eq!(wait, WINDOW);
        // Another account from the same address is still allowed.
        assert!(t.check_at("alice", "10.0.0.1", start).is_ok());
        assert!(t.check_at("admin", "10.0.0.1", start + WINDOW).is_ok());
    }

    #[test]
    fn addresses_lock_across_accounts() {
        let t = LoginThrottle::default();
        let now = Instant::now();
        for i in 0..PER_ADDRESS {
            t.record_failure_at(&format!("user{i}"), "10.0.0.1", now);
        }
        assert!(t.check_at("someone", "10.0.0.1", now).is_err());
        assert!(t.check_at("someone", "10.0.0.2", now).is_ok());
    }

    #[test]
    fn success_clears_the_account() {
        let t = LoginThrottle::default();
        let now = Instant::now();
        for _ in 0..PER_ACCOUNT {
            t.record_failure_at("admin", "10.0.0.1", now);
        }
        t.record_success("admin");
        assert!(t.check_at("admin", "10.0.0.9", now).is_ok());
    }

    #[test]
    fn address_failures_lock_the_address_but_no_account() {
        let t = LoginThrottle::default();
        for _ in 0..PER_ADDRESS {
            assert!(t.check_address("10.0.0.1").is_ok());
            t.record_address_failure("10.0.0.1");
        }
        assert!(t.check_address("10.0.0.1").is_err());
        assert!(t.check_address("10.0.0.2").is_ok());
        assert!(t.check("admin", "10.0.0.2").is_ok());
        // Blank-name login failures do not reach token checks.
        for _ in 0..PER_ACCOUNT {
            t.record_failure("", "10.0.0.3");
        }
        assert!(t.check_address("10.0.0.4").is_ok());
    }
}
