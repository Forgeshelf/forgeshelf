//! Login throttling over a sliding window, checked before the (deliberately
//! slow) password check.
//!
//! An address is refused after too many failures, on any account or on one
//! account. Failures on an account from all addresses only narrow who may
//! still try it: past `PER_ACCOUNT`, addresses that have not failed on it;
//! past `PER_ACCOUNT_MAX`, only addresses that signed in to it lately.
//! Others cannot lock the owner out of an address they signed in from, and
//! a distributed attack gets at most `PER_ACCOUNT_MAX` guesses per window;
//! the price is that it can keep the owner from signing in from a new
//! address meanwhile.

use std::collections::{HashMap, VecDeque};
use std::net::Ipv6Addr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Failed attempts on one account from one address within `WINDOW`.
pub const PER_ACCOUNT_ADDRESS: usize = 5;
/// Failed attempts from one address (an IPv6 /64), on any account, within
/// `WINDOW`.
pub const PER_ADDRESS: usize = 20;
/// Failed attempts from one IPv6 /48, on any account, within `WINDOW`.
pub const PER_NETWORK: usize = 50;
/// Failed attempts on one account, from any address, within `WINDOW`, past
/// which an address that failed on it is refused.
pub const PER_ACCOUNT: usize = 5;
/// Failed attempts on one account, from any address, within `WINDOW`, past
/// which only addresses that signed in to it lately may try.
pub const PER_ACCOUNT_MAX: usize = 20;
pub const WINDOW: Duration = Duration::from_secs(15 * 60);
/// How long a successful sign-in vouches for its address on that account.
pub const KNOWN_ADDRESS_TTL: Duration = Duration::from_secs(30 * 24 * 3600);
/// Keys tracked at most. Past it, expired ones go first, then those furthest
/// from their limit: a flood of new keys cannot wipe out the counters that
/// matter, such as an attacked account's.
const MAX_KEYS: usize = 100_000;
/// Addresses vouched for per account: one account signing in from many
/// places only pushes out its own oldest.
const MAX_KNOWN_PER_ACCOUNT: usize = 8;
/// Accounts with vouched addresses; only real sign-ins add one, so this is
/// far above any instance's accounts.
const MAX_KNOWN_ACCOUNTS: usize = 50_000;
/// Names remembered per directory entry, for an unlock to clear them too.
const MAX_ALIASES_PER_ENTRY: usize = 8;
/// Directory entries with remembered names; the least recently used goes.
const MAX_ALIAS_ENTRIES: usize = 10_000;

pub struct LoginThrottle {
    state: Mutex<State>,
    max_keys: usize,
    max_known_accounts: usize,
    max_alias_entries: usize,
}

impl Default for LoginThrottle {
    fn default() -> Self {
        Self {
            state: Mutex::default(),
            max_keys: MAX_KEYS,
            max_known_accounts: MAX_KNOWN_ACCOUNTS,
            max_alias_entries: MAX_ALIAS_ENTRIES,
        }
    }
}

#[derive(Default)]
struct State {
    failures: HashMap<String, Counter>,
    /// Per account key, the addresses that signed in to it and when, oldest
    /// first.
    known: HashMap<String, Vec<(String, Instant)>>,
    /// Per directory subject, the names lately typed to reach it, oldest
    /// first, and when one last was.
    aliases: HashMap<String, (Instant, Vec<String>)>,
}

/// The failures counted on one key, and the limit it is first checked
/// against, which eviction weighs them by.
struct Counter {
    limit: usize,
    times: VecDeque<Instant>,
}

/// Whom failures count against: the name typed at sign-in, or the
/// directory entry it designates, whichever name reached it.
#[derive(Clone, Copy)]
enum Who<'a> {
    Name(&'a str),
    Directory(&'a str),
}

impl Who<'_> {
    fn key(self) -> String {
        match self {
            Who::Name(name) => format!("account:{}", normalize(name)),
            Who::Directory(subject) => format!("directory:{subject}"),
        }
    }

    /// The network has no space: the first one ends it.
    fn pair(self, network: &str) -> String {
        match self {
            Who::Name(name) => format!("account-address:{network} {}", normalize(name)),
            Who::Directory(subject) => format!("directory-address:{network} {subject}"),
        }
    }

    /// The prefix of this account's pair keys, and the id that ends them.
    fn pair_owner(self) -> (&'static str, String) {
        match self {
            Who::Name(name) => ("account-address:", normalize(name)),
            Who::Directory(subject) => ("directory-address:", subject.to_owned()),
        }
    }

    /// What one attempt counts against. The address itself only for the
    /// name: a directory check follows the name's, already counted.
    fn attempt_keys(self, address: &str) -> Vec<(String, usize)> {
        let mut keys = vec![(self.key(), PER_ACCOUNT)];
        for (i, net) in networks(address).iter().enumerate() {
            keys.push((self.pair(net), PER_ACCOUNT_ADDRESS));
            if let Who::Name(_) = self {
                let limit = if i == 0 { PER_ADDRESS } else { PER_NETWORK };
                keys.push((address_key(net), limit));
            }
        }
        keys
    }
}

impl LoginThrottle {
    /// `Err(wait)` when this address may not try this account now.
    /// Otherwise the attempt counts as a failure until `record_success` or
    /// `release`.
    pub fn check(&self, account: &str, address: &str) -> Result<(), Duration> {
        self.check_at(Who::Name(account), address, Instant::now())
    }

    /// Takes back an attempt that ended neither in success nor in wrong
    /// credentials (an unreachable directory, a database error).
    pub fn release(&self, account: &str, address: &str) {
        self.release_who(Who::Name(account), address);
    }

    /// Takes back the attempt from the typed name only: the address keeps
    /// it. For a sign-in its directory entry refused, which says nothing
    /// about the name, yet must cost the address.
    pub fn release_name(&self, account: &str, address: &str) {
        let addresses: Vec<String> = networks(address).iter().map(|n| address_key(n)).collect();
        let mut state = self.lock();
        for (key, _) in Who::Name(account).attempt_keys(address) {
            if !addresses.contains(&key) {
                state.unrecord(&key);
            }
        }
    }

    /// Takes back the attempt, clears the failures of this address on the
    /// account, and vouches for it should the account come under attack.
    /// Failures from other addresses stay: signing in does not reopen the
    /// account to them.
    pub fn record_success(&self, account: &str, address: &str) {
        self.succeed(Who::Name(account), address, Instant::now());
    }

    /// `check` for the directory entry with this subject, once the typed
    /// name has passed its own: names that reach the same entry (`uid`,
    /// `mail`…) share its limits.
    pub fn check_directory(
        &self,
        subject: &str,
        name: &str,
        address: &str,
    ) -> Result<(), Duration> {
        self.check_directory_at(subject, name, address, Instant::now())
    }

    fn check_directory_at(
        &self,
        subject: &str,
        name: &str,
        address: &str,
        now: Instant,
    ) -> Result<(), Duration> {
        if let Err(wait) = self.check_at(Who::Directory(subject), address, now) {
            // A locked entry is in use: its names must outlive quieter ones.
            if let Some((used, _)) = self.lock().aliases.get_mut(subject) {
                *used = now;
            }
            return Err(wait);
        }
        self.lock()
            .alias(subject, name, now, self.max_alias_entries);
        Ok(())
    }

    pub fn release_directory(&self, subject: &str, address: &str) {
        self.release_who(Who::Directory(subject), address);
    }

    pub fn record_directory_success(&self, subject: &str, address: &str) {
        self.succeed(Who::Directory(subject), address, Instant::now());
    }

    /// Forgets the failures on the account, and on its directory entry if
    /// it has one along with the other names lately typed to reach it, from
    /// every address: an administrator lets the owner back in. The
    /// addresses keep their own failures.
    pub fn unlock(&self, account: &str, directory_subject: Option<&str>) {
        let mut state = self.lock();
        let aliases = directory_subject
            .and_then(|s| state.aliases.get(s))
            .map(|(_, names)| names.clone())
            .unwrap_or_default();
        let mut whos = vec![Who::Name(account)];
        whos.extend(directory_subject.map(Who::Directory));
        whos.extend(aliases.iter().map(|name| Who::Name(name)));
        let owners: Vec<_> = whos
            .into_iter()
            .map(|who| {
                let (prefix, id) = who.pair_owner();
                (who.key(), prefix, id)
            })
            .collect();
        state.failures.retain(|k, _| {
            !owners.iter().any(|(key, prefix, id)| {
                k == key
                    || k.strip_prefix(prefix)
                        .and_then(|rest| rest.split_once(' '))
                        .is_some_and(|(_, owner)| owner == id)
            })
        });
    }

    /// `Err(wait)` when the address sent too many wrong API tokens lately.
    /// Kept apart from sign-in failures: a CI job looping on a revoked
    /// token does not lock people out of signing in, nor the reverse.
    pub fn check_api_token(&self, address: &str) -> Result<(), Duration> {
        let mut state = self.lock();
        let wait = state.wait(&api_token_key(address), PER_ADDRESS, Instant::now());
        refused_for(wait)
    }

    /// A wrong API token, counted against the address only: it locks no
    /// account.
    pub fn record_api_token_failure(&self, address: &str) {
        self.lock().record(
            &[(api_token_key(address), PER_ADDRESS)],
            Instant::now(),
            self.max_keys,
        );
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn check_at(&self, who: Who<'_>, address: &str, now: Instant) -> Result<(), Duration> {
        let mut state = self.lock();
        Self::allowed(&mut state, who, address, now)?;
        state.record(&who.attempt_keys(address), now, self.max_keys);
        Ok(())
    }

    fn release_who(&self, who: Who<'_>, address: &str) {
        let mut state = self.lock();
        for (key, _) in who.attempt_keys(address) {
            state.unrecord(&key);
        }
    }

    fn allowed(
        state: &mut State,
        who: Who<'_>,
        address: &str,
        now: Instant,
    ) -> Result<(), Duration> {
        let account = who.key();
        let known = state.is_known(&account, address, now);
        let mut wait = Duration::ZERO;
        let mut failed_here = Duration::ZERO;
        for (i, net) in networks(address).iter().enumerate() {
            // The /48 only weighs on addresses the account does not know:
            // its neighbours cannot lock the owner out of their own /64.
            let around = i > 0;
            if known && around {
                continue;
            }
            let pair = who.pair(net);
            wait = wait.max(state.wait(&pair, PER_ACCOUNT_ADDRESS, now));
            if let Who::Name(_) = who {
                let limit = if around { PER_NETWORK } else { PER_ADDRESS };
                wait = wait.max(state.wait(&address_key(net), limit, now));
            }
            failed_here = failed_here.max(state.wait(&pair, 1, now));
        }
        if !known {
            let hard = state.wait(&account, PER_ACCOUNT_MAX, now);
            let soft = state.wait(&account, PER_ACCOUNT, now).min(failed_here);
            wait = wait.max(hard).max(soft);
        }
        refused_for(wait)
    }

    #[cfg(test)]
    fn peek_at(&self, account: &str, address: &str, now: Instant) -> Result<(), Duration> {
        Self::allowed(&mut self.lock(), Who::Name(account), address, now)
    }

    #[cfg(test)]
    fn record_failure_at(&self, account: &str, address: &str, now: Instant) {
        self.lock().record(
            &Who::Name(account).attempt_keys(address),
            now,
            self.max_keys,
        );
    }

    #[cfg(test)]
    fn record_success_at(&self, account: &str, address: &str, now: Instant) {
        self.succeed(Who::Name(account), address, now);
    }

    fn succeed(&self, who: Who<'_>, address: &str, now: Instant) {
        let mut state = self.lock();
        let exact = who.pair(address);
        for (key, _) in who.attempt_keys(address) {
            if key != exact {
                state.unrecord(&key);
            }
        }
        state.failures.remove(&exact);
        state.vouch(who.key(), address, now, self.max_known_accounts);
    }
}

impl State {
    fn alias(&mut self, subject: &str, name: &str, now: Instant, max_entries: usize) {
        let name = normalize(name);
        if !self.aliases.contains_key(subject)
            && self.aliases.len() >= max_entries
            && let Some(stalest) = self
                .aliases
                .iter()
                .min_by_key(|(_, (used, _))| *used)
                .map(|(k, _)| k.clone())
        {
            self.aliases.remove(&stalest);
        }
        let (used, names) = self
            .aliases
            .entry(subject.to_owned())
            .or_insert_with(|| (now, Vec::new()));
        *used = now;
        names.retain(|n| *n != name);
        if names.len() >= MAX_ALIASES_PER_ENTRY {
            names.remove(0);
        }
        names.push(name);
    }

    fn is_known(&self, account: &str, address: &str, now: Instant) -> bool {
        self.known.get(account).is_some_and(|list| {
            list.iter()
                .any(|(a, at)| a == address && now.duration_since(*at) < KNOWN_ADDRESS_TTL)
        })
    }

    fn vouch(&mut self, account: String, address: &str, now: Instant, max_accounts: usize) {
        let fresh = |at: &Instant| now.duration_since(*at) < KNOWN_ADDRESS_TTL;
        if !self.known.contains_key(&account) && self.known.len() >= max_accounts {
            self.known.retain(|_, list| {
                list.retain(|(_, at)| fresh(at));
                !list.is_empty()
            });
            if self.known.len() >= max_accounts
                && let Some(stalest) = self
                    .known
                    .iter()
                    .min_by_key(|(_, list)| list.last().map(|(_, at)| *at))
                    .map(|(k, _)| k.clone())
            {
                self.known.remove(&stalest);
            }
        }
        let list = self.known.entry(account).or_default();
        list.retain(|(a, at)| a != address && fresh(at));
        if list.len() >= MAX_KNOWN_PER_ACCOUNT {
            list.remove(0);
        }
        list.push((address.to_owned(), now));
    }

    fn unrecord(&mut self, key: &str) {
        if let Some(counter) = self.failures.get_mut(key) {
            counter.times.pop_back();
            if counter.times.is_empty() {
                self.failures.remove(key);
            }
        }
    }

    /// How long until `key` drops below `limit` failures; zero if it is.
    fn wait(&mut self, key: &str, limit: usize, now: Instant) -> Duration {
        let Some(Counter { times, .. }) = self.failures.get_mut(key) else {
            return Duration::ZERO;
        };
        prune(times, now);
        if times.len() < limit {
            return Duration::ZERO;
        }
        WINDOW.saturating_sub(now - times[times.len() - limit])
    }

    fn record(&mut self, keys: &[(String, usize)], now: Instant, max_keys: usize) {
        if self.failures.len() + keys.len() > max_keys {
            self.failures.retain(|_, counter| {
                prune(&mut counter.times, now);
                !counter.times.is_empty()
            });
            // Down to 90%, not to the limit: the sort is not paid on every
            // failure.
            let excess = (self.failures.len() + keys.len()).saturating_sub(max_keys * 9 / 10);
            self.evict(excess, keys);
        }
        for (key, limit) in keys {
            let counter = self.failures.entry(key.clone()).or_insert_with(|| Counter {
                limit: *limit,
                times: VecDeque::new(),
            });
            prune(&mut counter.times, now);
            counter.times.push_back(now);
        }
    }

    /// Drops the `count` least telling keys but `keep`: furthest from their
    /// limit, then the stalest.
    fn evict(&mut self, count: usize, keep: &[(String, usize)]) {
        if count == 0 {
            return;
        }
        let mut ranked: Vec<(usize, Option<Instant>, &String)> = self
            .failures
            .iter()
            .filter(|(key, _)| !keep.iter().any(|(k, _)| k == *key))
            .map(|(key, counter)| {
                let weight = counter.times.len() * 1000 / counter.limit;
                (weight, counter.times.back().copied(), key)
            })
            .collect();
        if count < ranked.len() {
            ranked.select_nth_unstable(count);
            ranked.truncate(count);
        }
        let doomed: Vec<String> = ranked.into_iter().map(|(_, _, k)| k.clone()).collect();
        for key in doomed {
            self.failures.remove(&key);
        }
    }
}

fn refused_for(wait: Duration) -> Result<(), Duration> {
    if wait.is_zero() {
        Ok(())
    } else {
        let secs = wait.as_secs() + u64::from(wait.subsec_nanos() > 0);
        Err(Duration::from_secs(secs.max(1)))
    }
}

fn prune(times: &mut VecDeque<Instant>, now: Instant) {
    while times.front().is_some_and(|t| now - *t >= WINDOW) {
        times.pop_front();
    }
}

fn normalize(account: &str) -> String {
    account.trim().to_lowercase()
}

/// The address, and for an IPv6 /64 the /48 around it, which whoever holds
/// the /64 often holds too.
fn networks(address: &str) -> Vec<String> {
    let mut networks = vec![address.to_owned()];
    if let Some(v6) = address
        .strip_suffix("/64")
        .and_then(|a| a.parse::<Ipv6Addr>().ok())
    {
        let prefix = Ipv6Addr::from(u128::from(v6) & !(u128::MAX >> 48));
        networks.push(format!("{prefix}/48"));
    }
    networks
}

fn api_token_key(address: &str) -> String {
    format!("api-token:{address}")
}

fn address_key(address: &str) -> String {
    format!("address:{address}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fail_from_many(t: &LoginThrottle, account: &str, count: usize, now: Instant) {
        for i in 0..count {
            let address = format!("198.51.{}.{}", i / 250, i % 250);
            assert!(t.peek_at(account, &address, now).is_ok(), "attempt {i}");
            t.record_failure_at(account, &address, now);
        }
    }

    #[test]
    fn an_address_is_locked_out_of_an_account_until_the_window_passes() {
        let t = LoginThrottle::default();
        let start = Instant::now();
        for i in 0..PER_ACCOUNT_ADDRESS {
            assert!(t.peek_at("admin", "10.0.0.1", start).is_ok(), "attempt {i}");
            t.record_failure_at("admin", "10.0.0.1", start);
        }
        let wait = t.peek_at("ADMIN ", "10.0.0.1", start).unwrap_err();
        assert_eq!(wait, WINDOW);
        // Another account from the same address is still allowed.
        assert!(t.peek_at("alice", "10.0.0.1", start).is_ok());
        assert!(t.peek_at("admin", "10.0.0.1", start + WINDOW).is_ok());
    }

    #[test]
    fn failures_elsewhere_leave_a_fresh_address_one_try() {
        let t = LoginThrottle::default();
        let now = Instant::now();
        for _ in 0..PER_ACCOUNT_ADDRESS {
            t.record_failure_at("admin", "10.0.0.1", now);
        }
        assert!(t.peek_at("admin", "10.0.0.2", now).is_ok());
        t.record_failure_at("admin", "10.0.0.2", now);
        // The account is past PER_ACCOUNT: one failure is enough.
        assert!(t.peek_at("admin", "10.0.0.2", now).is_err());
        assert!(t.peek_at("admin", "10.0.0.3", now).is_ok());
    }

    #[test]
    fn past_the_account_maximum_only_known_addresses_may_try() {
        let t = LoginThrottle::default();
        let now = Instant::now();
        t.record_success_at("admin", "10.0.0.1", now);
        fail_from_many(&t, "admin", PER_ACCOUNT_MAX, now);
        assert_eq!(t.peek_at("admin", "10.0.0.2", now), Err(WINDOW));
        assert!(t.peek_at("admin", "10.0.0.1", now).is_ok());
        assert!(t.peek_at("admin", "10.0.0.2", now + WINDOW).is_ok());
        // Other accounts are unaffected.
        assert!(t.peek_at("alice", "10.0.0.2", now).is_ok());
    }

    #[test]
    fn a_known_address_is_vouched_for_a_while_only() {
        let t = LoginThrottle::default();
        let start = Instant::now();
        t.record_success_at("admin", "10.0.0.1", start);
        let later = start + KNOWN_ADDRESS_TTL;
        fail_from_many(&t, "admin", PER_ACCOUNT_MAX, later);
        assert!(t.peek_at("admin", "10.0.0.1", later).is_err());
    }

    #[test]
    fn each_account_keeps_its_own_few_known_addresses() {
        let t = LoginThrottle {
            max_known_accounts: 2,
            ..LoginThrottle::default()
        };
        let start = Instant::now();
        let now = start + Duration::from_secs(2);
        t.record_success_at("admin", "10.0.0.1", start);
        for i in 0..1_000 {
            let at = start + Duration::from_secs(1);
            t.record_success_at("bob", &format!("10.1.{}.{}", i / 250, i % 250), at);
        }
        for i in 0..=MAX_KNOWN_PER_ACCOUNT {
            t.record_success_at("alice", &format!("10.2.0.{i}"), now);
        }
        let state = t.lock();
        assert!(!state.is_known("account:admin", "10.0.0.1", now));
        assert_eq!(state.known["account:bob"].len(), MAX_KNOWN_PER_ACCOUNT);
        assert!(!state.is_known("account:alice", "10.2.0.0", now));
        assert!(state.is_known("account:alice", "10.2.0.1", now));
        assert_eq!(state.known.len(), 2);
    }

    #[test]
    fn bob_signing_in_everywhere_does_not_push_admin_out() {
        let t = LoginThrottle::default();
        let now = Instant::now();
        t.record_success_at("admin", "10.0.0.1", now);
        for i in 0..1_000 {
            t.record_success_at("bob", &format!("10.1.{}.{}", i / 250, i % 250), now);
        }
        assert!(t.lock().is_known("account:admin", "10.0.0.1", now));
    }

    #[test]
    fn a_known_address_still_has_its_own_limits() {
        let t = LoginThrottle::default();
        let now = Instant::now();
        t.record_success_at("admin", "10.0.0.1", now);
        for _ in 0..PER_ACCOUNT_ADDRESS {
            t.record_failure_at("admin", "10.0.0.1", now);
        }
        assert!(t.peek_at("admin", "10.0.0.1", now).is_err());
    }

    #[test]
    fn ipv6_clients_also_count_per_48() {
        let t = LoginThrottle::default();
        let now = Instant::now();
        for i in 0..PER_NETWORK {
            t.record_failure_at(&format!("user{i}"), &format!("2001:db8:1:{i:x}::/64"), now);
        }
        assert!(t.peek_at("someone", "2001:db8:1:ffff::/64", now).is_err());
        assert!(t.peek_at("someone", "2001:db8:2:1::/64", now).is_ok());
    }

    #[test]
    fn a_fresh_64_waits_when_its_48_failed_on_a_busy_account() {
        let t = LoginThrottle::default();
        let now = Instant::now();
        fail_from_many(&t, "admin", PER_ACCOUNT, now);
        t.record_failure_at("admin", "2001:db8:1:1::/64", now);
        assert!(t.peek_at("admin", "2001:db8:1:2::/64", now).is_err());
        assert!(t.peek_at("admin", "2001:db8:2:1::/64", now).is_ok());
    }

    #[test]
    fn success_takes_back_the_attempt_on_every_network() {
        let t = LoginThrottle::default();
        let now = Instant::now();
        assert!(
            t.check_at(Who::Name("admin"), "2001:db8:1:1::/64", now)
                .is_ok()
        );
        t.record_success_at("admin", "2001:db8:1:1::/64", now);
        assert!(t.lock().failures.is_empty());
    }

    #[test]
    fn neighbours_in_the_48_do_not_lock_a_known_64_out() {
        let t = LoginThrottle::default();
        let now = Instant::now();
        t.record_success_at("admin", "2001:db8:1:1::/64", now);
        for _ in 0..PER_ACCOUNT_ADDRESS {
            t.record_failure_at("admin", "2001:db8:1:2::/64", now);
        }
        for i in 0..PER_NETWORK {
            t.record_failure_at(
                &format!("user{i}"),
                &format!("2001:db8:1:{:x}::/64", 0x100 + i),
                now,
            );
        }
        assert!(t.peek_at("admin", "2001:db8:1:1::/64", now).is_ok());
        // Not for an address it does not know, nor for another account.
        assert!(t.peek_at("admin", "2001:db8:1:3::/64", now).is_err());
        assert!(t.peek_at("bob", "2001:db8:1:1::/64", now).is_err());
    }

    #[test]
    fn addresses_lock_across_accounts() {
        let t = LoginThrottle::default();
        let now = Instant::now();
        for i in 0..PER_ADDRESS {
            t.record_failure_at(&format!("user{i}"), "10.0.0.1", now);
        }
        assert!(t.peek_at("someone", "10.0.0.1", now).is_err());
        assert!(t.peek_at("someone", "10.0.0.2", now).is_ok());
    }

    #[test]
    fn success_clears_the_address_but_not_the_others() {
        let t = LoginThrottle::default();
        let now = Instant::now();
        for _ in 0..PER_ACCOUNT_ADDRESS {
            t.record_failure_at("admin", "10.0.0.1", now);
            t.record_failure_at("admin", "10.0.0.2", now);
        }
        t.record_success_at("admin", "10.0.0.1", now);
        assert!(t.peek_at("admin", "10.0.0.1", now).is_ok());
        assert!(t.peek_at("admin", "10.0.0.2", now).is_err());
    }

    #[test]
    fn a_flood_of_new_keys_evicts_them_before_an_attacked_account() {
        let t = LoginThrottle {
            max_keys: 30,
            ..LoginThrottle::default()
        };
        let now = Instant::now();
        for _ in 0..PER_ACCOUNT_ADDRESS {
            t.record_failure_at("admin", "10.0.0.1", now);
        }
        for i in 0..1_000 {
            t.record_failure_at(
                &format!("user{i}"),
                &format!("10.1.{}.{}", i / 250, i % 250),
                now,
            );
            assert!(t.lock().failures.len() <= 30);
        }
        assert_eq!(t.peek_at("admin", "10.0.0.1", now), Err(WINDOW));
        assert_eq!(
            t.lock()
                .failures
                .get("account:admin")
                .map(|c| c.times.len()),
            Some(PER_ACCOUNT_ADDRESS)
        );
    }

    #[test]
    fn an_attempt_counts_until_it_succeeds_or_is_released() {
        let t = LoginThrottle::default();
        let now = Instant::now();
        for _ in 0..PER_ACCOUNT_ADDRESS {
            assert!(t.check_at(Who::Name("admin"), "10.0.0.1", now).is_ok());
        }
        // Concurrent attempts: none is decided yet, the limit holds.
        assert!(t.check_at(Who::Name("admin"), "10.0.0.1", now).is_err());
        t.release("admin", "10.0.0.1");
        assert!(t.check_at(Who::Name("admin"), "10.0.0.1", now).is_ok());
        t.record_success_at("admin", "10.0.0.1", now);
        assert_eq!(
            t.lock()
                .failures
                .get("account:admin")
                .map(|c| c.times.len()),
            Some(PER_ACCOUNT_ADDRESS - 1)
        );
        assert!(t.peek_at("admin", "10.0.0.1", now).is_ok());
    }

    #[test]
    fn retry_after_is_rounded_up() {
        assert_eq!(
            refused_for(Duration::from_millis(1500)),
            Err(Duration::from_secs(2))
        );
        assert_eq!(
            refused_for(Duration::from_millis(1)),
            Err(Duration::from_secs(1))
        );
    }

    #[test]
    fn names_that_reach_one_directory_entry_share_its_limits() {
        let t = LoginThrottle::default();
        let now = Instant::now();
        for i in 0..PER_ACCOUNT_MAX {
            let address = format!("198.51.100.{i}");
            assert!(
                t.check_at(Who::Name(&format!("alice{i}")), &address, now)
                    .is_ok()
            );
            assert!(t.check_at(Who::Directory("s-1"), &address, now).is_ok());
        }
        assert!(
            t.check_at(Who::Name("alice-new"), "203.0.113.1", now)
                .is_ok()
        );
        assert_eq!(
            t.check_at(Who::Directory("s-1"), "203.0.113.1", now),
            Err(WINDOW)
        );
    }

    #[test]
    fn a_directory_check_does_not_count_the_address_twice() {
        let t = LoginThrottle::default();
        let now = Instant::now();
        assert!(t.check_at(Who::Name("alice"), "10.0.0.1", now).is_ok());
        assert!(t.check_at(Who::Directory("s-1"), "10.0.0.1", now).is_ok());
        assert_eq!(t.lock().failures["address:10.0.0.1"].times.len(), 1);
        t.succeed(Who::Directory("s-1"), "10.0.0.1", now);
        t.succeed(Who::Name("alice"), "10.0.0.1", now);
        assert!(t.lock().failures.is_empty());
    }

    #[test]
    fn unlocking_lets_every_address_try_again() {
        let t = LoginThrottle::default();
        let now = Instant::now();
        fail_from_many(&t, "admin", PER_ACCOUNT_MAX, now);
        for _ in 0..PER_ACCOUNT_ADDRESS {
            t.record_failure_at("admin", "10.0.0.1", now);
            t.record_failure_at("admin x", "10.0.0.1", now);
        }
        assert!(t.check_at(Who::Directory("s-1"), "10.0.0.1", now).is_ok());
        t.unlock("ADMIN", Some("s-1"));
        assert!(t.peek_at("admin", "10.0.0.1", now).is_ok());
        assert!(t.peek_at("admin", "10.0.0.2", now).is_ok());
        let state = t.lock();
        assert!(!state.failures.contains_key("directory:s-1"));
        assert!(
            state
                .failures
                .contains_key("account-address:10.0.0.1 admin x")
        );
        assert_eq!(
            state.failures["address:10.0.0.1"].times.len(),
            2 * PER_ACCOUNT_ADDRESS
        );
    }

    #[test]
    fn eviction_weighs_failures_by_their_limit() {
        let t = LoginThrottle {
            max_keys: 30,
            ..LoginThrottle::default()
        };
        let now = Instant::now();
        for i in 0..3 {
            t.record_failure_at("admin", &format!("10.0.0.{i}"), now);
        }
        for i in 0..100 {
            for _ in 0..4 {
                t.lock().record(
                    &[(api_token_key(&format!("10.1.0.{i}")), PER_ADDRESS)],
                    now,
                    30,
                );
            }
        }
        assert_eq!(
            t.lock()
                .failures
                .get("account:admin")
                .map(|c| c.times.len()),
            Some(3)
        );
    }

    #[test]
    fn unlocking_a_directory_entry_clears_the_names_that_reached_it() {
        let t = LoginThrottle::default();
        for _ in 0..PER_ACCOUNT_ADDRESS {
            assert!(t.check("carol@example.org", "10.0.0.1").is_ok());
            assert!(
                t.check_directory("s-1", "Carol@example.org", "10.0.0.1")
                    .is_ok()
            );
        }
        assert!(t.check("carol@example.org", "10.0.0.1").is_err());
        t.unlock("carol", Some("s-1"));
        assert!(t.check("carol@example.org", "10.0.0.1").is_ok());
    }

    #[test]
    fn a_directory_entry_keeps_the_names_typed_last() {
        let t = LoginThrottle::default();
        assert!(
            t.check_directory("s-1", "carol@example.org", "10.0.0.1")
                .is_ok()
        );
        for i in 0..MAX_ALIASES_PER_ENTRY - 1 {
            let address = format!("10.0.1.{i}");
            assert!(t.check_directory("s-1", &format!("v{i}"), &address).is_ok());
        }
        // Typed again, the email goes last: the next name pushes v0 out.
        assert!(
            t.check_directory("s-1", "carol@example.org", "10.0.2.1")
                .is_ok()
        );
        assert!(t.check_directory("s-1", "v-new", "10.0.2.2").is_ok());
        let state = t.lock();
        let names = &state.aliases["s-1"].1;
        assert_eq!(names.len(), MAX_ALIASES_PER_ENTRY);
        assert!(names.contains(&"carol@example.org".to_owned()));
        assert!(!names.contains(&"v0".to_owned()));
    }

    #[test]
    fn a_name_refused_at_the_directory_entry_is_not_remembered() {
        let t = LoginThrottle::default();
        for _ in 0..PER_ACCOUNT_ADDRESS {
            assert!(t.check_directory("s-1", "carol", "10.0.0.1").is_ok());
        }
        assert!(t.check_directory("s-1", "mallory", "10.0.0.1").is_err());
        assert_eq!(t.lock().aliases["s-1"].1, vec!["carol".to_owned()]);
    }

    #[test]
    fn unlocking_without_a_directory_entry_leaves_its_names() {
        let t = LoginThrottle::default();
        for _ in 0..PER_ACCOUNT_ADDRESS {
            assert!(t.check("carol@example.org", "10.0.0.1").is_ok());
            assert!(
                t.check_directory("s-1", "carol@example.org", "10.0.0.1")
                    .is_ok()
            );
        }
        t.unlock("carol", None);
        assert!(t.check("carol@example.org", "10.0.0.1").is_err());
    }

    #[test]
    fn directory_entries_with_names_are_bounded_least_recent_first() {
        let t = LoginThrottle {
            max_alias_entries: 2,
            ..LoginThrottle::default()
        };
        let start = Instant::now();
        let at = |secs| start + Duration::from_secs(secs);
        for _ in 0..PER_ACCOUNT_ADDRESS {
            assert!(
                t.check_directory_at("s-1", "carol", "10.0.0.1", at(0))
                    .is_ok()
            );
        }
        assert!(
            t.check_directory_at("s-2", "dave", "10.0.0.2", at(1))
                .is_ok()
        );
        // Refused, the locked entry still counts as used.
        assert!(
            t.check_directory_at("s-1", "carol", "10.0.0.1", at(2))
                .is_err()
        );
        assert!(
            t.check_directory_at("s-3", "erin", "10.0.0.3", at(3))
                .is_ok()
        );
        let state = t.lock();
        assert_eq!(state.aliases.len(), 2);
        assert!(state.aliases.contains_key("s-1"));
        assert!(!state.aliases.contains_key("s-2"));
    }

    #[test]
    fn releasing_the_name_keeps_the_address_counted() {
        let t = LoginThrottle::default();
        assert!(t.check("carol@example.org", "2001:db8:1:1::/64").is_ok());
        t.release_name("carol@example.org", "2001:db8:1:1::/64");
        let state = t.lock();
        let mut keys: Vec<&String> = state.failures.keys().collect();
        keys.sort();
        assert_eq!(
            keys,
            ["address:2001:db8:1:1::/64", "address:2001:db8:1::/48"]
        );
    }

    #[test]
    fn wrong_api_tokens_lock_their_address_apart_from_sign_in() {
        let t = LoginThrottle::default();
        for _ in 0..PER_ADDRESS {
            assert!(t.check_api_token("10.0.0.1").is_ok());
            t.record_api_token_failure("10.0.0.1");
        }
        assert!(t.check_api_token("10.0.0.1").is_err());
        assert!(t.check_api_token("10.0.0.2").is_ok());
        // Neither accounts nor sign-in from that address are locked.
        assert!(t.peek_at("admin", "10.0.0.1", Instant::now()).is_ok());
        // And sign-in failures do not block tokens from their address.
        for i in 0..PER_ADDRESS {
            t.record_failure_at(&format!("user{i}"), "10.0.0.3", Instant::now());
        }
        assert!(t.peek_at("someone", "10.0.0.3", Instant::now()).is_err());
        assert!(t.check_api_token("10.0.0.3").is_ok());
    }
}
