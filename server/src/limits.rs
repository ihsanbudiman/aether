use std::{
    collections::HashMap,
    hash::Hash,
    net::{IpAddr, Ipv6Addr},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::http::HeaderMap;

pub(crate) const MAX_KEYS: usize = 4096;
pub(crate) const LOGIN_FAILURE_WINDOW: Duration = Duration::from_secs(60);
pub(crate) const MAX_CLIENT_FAILURES: u32 = 10;
pub(crate) const ACCOUNT_BACKSTOP_WINDOW: Duration = Duration::from_secs(15 * 60);
pub(crate) const MAX_ACCOUNT_FAILURES: u32 = 100;

fn canonical(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(ip) => IpAddr::V4(ip),
        IpAddr::V6(ip) => match ip.to_ipv4_mapped() {
            Some(ip) => IpAddr::V4(ip),
            None => IpAddr::V6(ip),
        },
    }
}

/// Per-IP limiter key normalization: IPv4-mapped IPv6 stays IPv4, and IPv6
/// clients are grouped by their /64 prefix so one /64 cannot mint unlimited keys.
pub(crate) fn normalize_client_ip(ip: IpAddr) -> IpAddr {
    match canonical(ip) {
        IpAddr::V4(ip) => IpAddr::V4(ip),
        IpAddr::V6(ip) => IpAddr::V6(Ipv6Addr::from(u128::from(ip) & (u128::MAX << 64))),
    }
}

#[derive(Clone, Debug)]
enum Cidr {
    V4 { network: u32, prefix: u8 },
    V6 { network: u128, prefix: u8 },
}

impl Cidr {
    fn parse(raw: &str) -> Result<Self, ()> {
        let (address, prefix) = match raw.split_once('/') {
            Some((address, prefix)) => (address, Some(prefix)),
            None => (raw, None),
        };
        let ip = address.parse::<IpAddr>().map_err(|_| ())?;
        match canonical(ip) {
            IpAddr::V4(ip) => {
                let prefix = match prefix {
                    Some(prefix) => prefix.parse::<u8>().ok().filter(|p| *p <= 32).ok_or(())?,
                    None => 32,
                };
                let mask = if prefix == 0 {
                    0
                } else {
                    u32::MAX << (32 - u32::from(prefix))
                };
                Ok(Self::V4 {
                    network: u32::from(ip) & mask,
                    prefix,
                })
            }
            IpAddr::V6(ip) => {
                let prefix = match prefix {
                    Some(prefix) => prefix.parse::<u8>().ok().filter(|p| *p <= 128).ok_or(())?,
                    None => 128,
                };
                let mask = if prefix == 0 {
                    0
                } else {
                    u128::MAX << (128 - u32::from(prefix))
                };
                Ok(Self::V6 {
                    network: u128::from(ip) & mask,
                    prefix,
                })
            }
        }
    }

    fn contains(&self, ip: IpAddr) -> bool {
        match (self, canonical(ip)) {
            (Self::V4 { network, prefix }, IpAddr::V4(ip)) => {
                let mask = if *prefix == 0 {
                    0
                } else {
                    u32::MAX << (32 - u32::from(*prefix))
                };
                u32::from(ip) & mask == *network
            }
            (Self::V6 { network, prefix }, IpAddr::V6(ip)) => {
                let mask = if *prefix == 0 {
                    0
                } else {
                    u128::MAX << (128 - u32::from(*prefix))
                };
                u128::from(ip) & mask == *network
            }
            _ => false,
        }
    }
}

/// Socket peers whose `X-Forwarded-For` header is trusted to describe the client.
#[derive(Clone, Debug, Default)]
pub(crate) struct TrustedProxies {
    entries: Vec<Cidr>,
}

impl TrustedProxies {
    pub(crate) fn parse(raw: &str) -> Result<Self, ()> {
        let mut entries = Vec::new();
        for part in raw.split(',') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            entries.push(Cidr::parse(part)?);
        }
        Ok(Self { entries })
    }

    pub(crate) fn contains(&self, ip: IpAddr) -> bool {
        self.entries.iter().any(|entry| entry.contains(ip))
    }

    /// Use the socket peer unless it is a trusted proxy. For trusted proxies,
    /// walk `X-Forwarded-For` from the right, skipping trusted hops. The first
    /// untrusted, well-formed address is the client; junk to its left is ignored.
    /// A malformed entry reached before finding an untrusted address falls back
    /// to the socket peer.
    pub(crate) fn client_ip(&self, peer: IpAddr, headers: &HeaderMap) -> IpAddr {
        let peer = canonical(peer);
        if !self.contains(peer) {
            return peer;
        }
        let values: Vec<_> = headers.get_all("x-forwarded-for").iter().collect();
        for value in values.into_iter().rev() {
            for part in value.as_bytes().split(|byte| *byte == b',').rev() {
                let Ok(part) = std::str::from_utf8(part) else {
                    return peer;
                };
                let Ok(ip) = part.trim().parse::<IpAddr>() else {
                    return peer;
                };
                let ip = canonical(ip);
                if !self.contains(ip) {
                    return ip;
                }
            }
        }
        peer
    }
}

/// Fixed-window counter used for per-IP budgets and per-client failure buckets.
/// When full, expired entries are pruned and then entries below the cap are
/// evicted first (lowest count, then oldest); a tripped entry is only evicted
/// when every entry is tripped.
pub(crate) struct Counter<K> {
    window: Duration,
    max: u32,
    entries: HashMap<K, (Instant, u32)>,
}

impl<K: Eq + Hash + Clone> Counter<K> {
    pub(crate) fn new(window: Duration, max: u32) -> Self {
        Self {
            window,
            max,
            entries: HashMap::new(),
        }
    }

    fn prune(&mut self, now: Instant) {
        let window = self.window;
        self.entries
            .retain(|_, (start, _)| now.saturating_duration_since(*start) < window);
    }

    fn choose_victim(&self) -> Option<K> {
        self.entries
            .iter()
            .filter(|(_, (_, count))| *count < self.max)
            .min_by(|a, b| a.1.1.cmp(&b.1.1).then_with(|| a.1.0.cmp(&b.1.0)))
            .or_else(|| {
                self.entries
                    .iter()
                    .min_by(|a, b| a.1.1.cmp(&b.1.1).then_with(|| a.1.0.cmp(&b.1.0)))
            })
            .map(|(key, _)| key.clone())
    }

    fn make_room(&mut self, key: &K, now: Instant) {
        self.prune(now);
        if self.entries.len() < MAX_KEYS || self.entries.contains_key(key) {
            return;
        }
        if let Some(victim) = self.choose_victim() {
            self.entries.remove(&victim);
        }
    }

    /// Charge before checking the credential so concurrent attempts cannot bypass the cap.
    pub(crate) fn reserve(&mut self, key: K, now: Instant) -> Result<Instant, ()> {
        self.make_room(&key, now);
        let counter = self.entries.entry(key).or_insert((now, 0));
        if now.saturating_duration_since(counter.0) >= self.window {
            *counter = (now, 0);
        }
        if counter.1 >= self.max {
            return Err(());
        }
        counter.1 += 1;
        Ok(counter.0)
    }

    pub(crate) fn refund(&mut self, key: &K, start: Instant) {
        if let Some((window, count)) = self.entries.get_mut(key)
            && *window == start
        {
            *count = count.saturating_sub(1);
            if *count == 0 {
                self.entries.remove(key);
            }
        }
    }

    pub(crate) fn blocked(&mut self, key: &K, now: Instant) -> bool {
        self.prune(now);
        self.entries
            .get(key)
            .is_some_and(|(_, count)| *count >= self.max)
    }

    pub(crate) fn record(&mut self, key: K, now: Instant) {
        self.make_room(&key, now);
        let counter = self.entries.entry(key).or_insert((now, 0));
        if now.saturating_duration_since(counter.0) >= self.window {
            *counter = (now, 0);
        }
        counter.1 = counter.1.saturating_add(1);
    }

    pub(crate) fn clear(&mut self, key: &K) {
        self.entries.remove(key);
    }
}

#[derive(Clone, Copy)]
struct SlidingEntry {
    window_start: Instant,
    current: u32,
    previous: u32,
}

#[derive(Clone, Copy)]
pub(crate) struct SlidingReservation {
    window_start: Instant,
}

#[derive(Clone, Copy)]
pub(crate) struct LoginReservation {
    pub(crate) backstop: Option<SlidingReservation>,
}

fn roll_entry(entry: &mut SlidingEntry, now: Instant, window: Duration) {
    let elapsed = now.saturating_duration_since(entry.window_start);
    let window_ns = window.as_nanos();
    if elapsed.as_nanos() < window_ns {
        return;
    }
    let skipped = elapsed.as_nanos() / window_ns;
    if skipped >= 2 {
        entry.previous = 0;
    } else {
        entry.previous = entry.current;
    }
    entry.current = 0;
    let remainder = (elapsed.as_nanos() % window_ns) as u64;
    entry.window_start = now
        .checked_sub(Duration::from_nanos(remainder))
        .unwrap_or(now);
}

fn weighted_count(entry: &SlidingEntry, now: Instant, window: Duration) -> u128 {
    let elapsed = now
        .saturating_duration_since(entry.window_start)
        .min(window);
    let remaining = window.saturating_sub(elapsed);
    u128::from(entry.previous) * remaining.as_nanos()
        + u128::from(entry.current) * window.as_nanos()
}

/// Two-bucket sliding-window approximation for the shared account backstop.
/// Reserving is atomic: it refuses at the cap, otherwise increments the current
/// bucket before verification so concurrent bursts cannot exceed the cap.
pub(crate) struct SlidingCounter<K> {
    window: Duration,
    max: u32,
    entries: HashMap<K, SlidingEntry>,
}

impl<K: Eq + Hash + Clone> SlidingCounter<K> {
    pub(crate) fn new(window: Duration, max: u32) -> Self {
        Self {
            window,
            max,
            entries: HashMap::new(),
        }
    }

    fn prune(&mut self, now: Instant) {
        let expiry = self.window.saturating_mul(2);
        self.entries.retain(|_, entry| {
            now.saturating_duration_since(entry.window_start) < expiry
                && !(entry.current == 0 && entry.previous == 0)
        });
    }

    fn choose_victim(&self, now: Instant) -> Option<K> {
        let window = self.window;
        let threshold = u128::from(self.max) * window.as_nanos();
        let scored = |entry: &SlidingEntry| {
            let mut rolled = *entry;
            roll_entry(&mut rolled, now, window);
            (weighted_count(&rolled, now, window), rolled.window_start)
        };
        self.entries
            .iter()
            .map(|(key, entry)| (key, scored(entry)))
            .filter(|(_, (count, _))| *count < threshold)
            .min_by(|a, b| a.1.0.cmp(&b.1.0).then_with(|| a.1.1.cmp(&b.1.1)))
            .or_else(|| {
                self.entries
                    .iter()
                    .map(|(key, entry)| (key, scored(entry)))
                    .min_by(|a, b| a.1.0.cmp(&b.1.0).then_with(|| a.1.1.cmp(&b.1.1)))
            })
            .map(|(key, _)| key.clone())
    }

    pub(crate) fn reserve(&mut self, key: K, now: Instant) -> Option<SlidingReservation> {
        self.prune(now);
        if !self.entries.contains_key(&key)
            && self.entries.len() >= MAX_KEYS
            && let Some(victim) = self.choose_victim(now)
        {
            self.entries.remove(&victim);
        }
        let window = self.window;
        let threshold = u128::from(self.max) * window.as_nanos();
        let entry = self.entries.entry(key).or_insert(SlidingEntry {
            window_start: now,
            current: 0,
            previous: 0,
        });
        roll_entry(entry, now, window);
        if weighted_count(entry, now, window) >= threshold {
            return None;
        }
        entry.current = entry.current.saturating_add(1);
        Some(SlidingReservation {
            window_start: entry.window_start,
        })
    }

    pub(crate) fn refund(&mut self, key: &K, reservation: SlidingReservation, now: Instant) {
        let window = self.window;
        let remove = if let Some(entry) = self.entries.get_mut(key) {
            roll_entry(entry, now, window);
            if entry.window_start == reservation.window_start {
                if entry.current > 0 {
                    entry.current -= 1;
                }
            } else if entry.window_start.checked_sub(window) == Some(reservation.window_start)
                && entry.previous > 0
            {
                entry.previous -= 1;
            }
            entry.current == 0 && entry.previous == 0
        } else {
            false
        };
        if remove {
            self.entries.remove(key);
        }
    }
}

/// Shared account-wide backstop keyed by member ID, used by both desktop and
/// admin-console logins so identifier aliases for one account count together.
#[derive(Clone)]
pub(crate) struct AccountBackstop {
    inner: Arc<Mutex<SlidingCounter<String>>>,
}

impl AccountBackstop {
    pub(crate) fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(SlidingCounter::new(
                ACCOUNT_BACKSTOP_WINDOW,
                MAX_ACCOUNT_FAILURES,
            ))),
        }
    }

    pub(crate) fn reserve(
        &self,
        member_id: &str,
        now: Instant,
    ) -> Result<Option<SlidingReservation>, ()> {
        let mut counter = self.inner.lock().map_err(|_| ())?;
        Ok(counter.reserve(member_id.to_owned(), now))
    }

    pub(crate) fn refund(
        &self,
        member_id: &str,
        reservation: SlidingReservation,
        now: Instant,
    ) -> Result<(), ()> {
        let mut counter = self.inner.lock().map_err(|_| ())?;
        counter.refund(&member_id.to_owned(), reservation, now);
        Ok(())
    }
}

/// Failure-only login limits: a low per-(identifier, client IP) bucket and a
/// shared, much higher per-member backstop for distributed brute force.
pub(crate) struct LoginFailures {
    per_client: Counter<(String, IpAddr)>,
    backstop: AccountBackstop,
}

impl LoginFailures {
    #[cfg(test)]
    pub(crate) fn new() -> Self {
        Self::with_backstop(AccountBackstop::new())
    }

    pub(crate) fn with_backstop(backstop: AccountBackstop) -> Self {
        Self {
            per_client: Counter::new(LOGIN_FAILURE_WINDOW, MAX_CLIENT_FAILURES),
            backstop,
        }
    }

    /// Check the per-client failure bucket and atomically reserve one backstop
    /// slot for the member before password verification.
    pub(crate) fn reserve(
        &mut self,
        identifier: &str,
        ip: IpAddr,
        member_id: Option<&str>,
        now: Instant,
    ) -> Result<Option<LoginReservation>, ()> {
        let client_key = (identifier.to_owned(), ip);
        if self.per_client.blocked(&client_key, now) {
            return Ok(None);
        }
        match member_id {
            Some(member_id) => {
                Ok(self
                    .backstop
                    .reserve(member_id, now)?
                    .map(|backstop| LoginReservation {
                        backstop: Some(backstop),
                    }))
            }
            None => Ok(Some(LoginReservation { backstop: None })),
        }
    }

    /// Keep the already-reserved backstop slot; only the per-client failure
    /// bucket is charged here.
    pub(crate) fn record_failure(&mut self, identifier: &str, ip: IpAddr, now: Instant) {
        self.per_client.record((identifier.to_owned(), ip), now);
    }

    pub(crate) fn record_success(
        &mut self,
        identifier: &str,
        ip: IpAddr,
        member_id: Option<&str>,
        reservation: Option<SlidingReservation>,
        now: Instant,
    ) -> Result<(), ()> {
        self.per_client.clear(&(identifier.to_owned(), ip));
        if let (Some(member_id), Some(reservation)) = (member_id, reservation) {
            self.backstop.refund(member_id, reservation, now)?;
        }
        Ok(())
    }

    /// Give back the reserved backstop slot for a non-failure challenge
    /// (`two_factor_required`) without clearing other failures.
    pub(crate) fn release_backstop(
        &mut self,
        member_id: Option<&str>,
        reservation: Option<SlidingReservation>,
        now: Instant,
    ) -> Result<(), ()> {
        if let (Some(member_id), Some(reservation)) = (member_id, reservation) {
            self.backstop.refund(member_id, reservation, now)?;
        }
        Ok(())
    }
}
