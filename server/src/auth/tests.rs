use super::*;
use crate::limits::{
    ACCOUNT_BACKSTOP_WINDOW, LOGIN_FAILURE_WINDOW, MAX_ACCOUNT_FAILURES, MAX_CLIENT_FAILURES,
    MAX_KEYS,
};
use crate::limits::{
    AccountBackstop, Counter, LoginFailures, SlidingCounter, TrustedProxies, normalize_client_ip,
};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Mutex, RwLock};

#[test]
fn verifier_includes_the_public_id_and_accepts_exactly_one_bearer() {
    let id = uuid::Uuid::new_v4().to_string();
    let secret = URL_SAFE_NO_PAD.encode([7; 32]);
    let token = format!("{id}.{secret}");
    let value = format!("Bearer {token}").parse().unwrap();
    let mut headers = HeaderMap::new();
    headers.insert(AUTHORIZATION, value);
    let (actual, hash) = bearer(&headers).unwrap();
    assert_eq!(actual, id);
    assert_eq!(
        hash.as_ref(),
        digest::digest(&digest::SHA256, token.as_bytes()).as_ref()
    );
    headers.append(AUTHORIZATION, "Bearer other".parse().unwrap());
    assert!(bearer(&headers).is_none());
    for bad in [
        format!("Basic {token}"),
        format!("Bearer {id}.short"),
        format!("Bearer {token}.extra"),
    ] {
        headers.insert(AUTHORIZATION, bad.parse().unwrap());
        assert!(bearer(&headers).is_none());
    }
}

#[test]
fn expiry_revocation_and_member_disable_each_stop_access() {
    let mut row = Account {
        key_id: "K".into(),
        member: "M".into(),
        name: "Mira".into(),
        email: Some("mira@example.com".into()),
        is_server_admin: false,
        must_change_password: false,
        disabled: false,
        revoked: false,
        expires_at: Some(101),
        now: 100,
    };
    assert!(row.active());
    row.revoked = true;
    assert!(!row.active());
    row.revoked = false;
    row.disabled = true;
    assert!(!row.active());
    row.disabled = false;
    row.now = 101;
    assert!(!row.active());

    // Non-expiring keys stay active at any timestamp until revoked or member is disabled.
    row.expires_at = None;
    row.now = i64::MAX - 1;
    assert!(row.active());
    row.revoked = true;
    assert!(!row.active());
    row.revoked = false;
    row.disabled = true;
    assert!(!row.active());
}

#[test]
fn workspace_access_resolves_admin_owner_invited_and_uninvited_members() {
    let admin = |write| {
        resolve_workspace_access(true, "admin", Some("owner"), "viewer", false, None, write)
    };
    assert_eq!(admin(false), Ok(Role::Editor));
    assert_eq!(admin(true), Ok(Role::Editor));

    let owner = |write| {
        resolve_workspace_access(false, "owner", Some("owner"), "viewer", false, None, write)
    };
    assert_eq!(owner(false), Ok(Role::Editor));
    assert_eq!(owner(true), Ok(Role::Editor));

    // Invited with NULL role inherits the collection default.
    assert_eq!(
        resolve_workspace_access(false, "mira", Some("owner"), "viewer", true, None, false),
        Ok(Role::Viewer)
    );
    assert_eq!(
        resolve_workspace_access(false, "mira", Some("owner"), "viewer", true, None, true),
        Err(Error::new(StatusCode::FORBIDDEN))
    );
    assert_eq!(
        resolve_workspace_access(false, "mira", Some("owner"), "editor", true, None, true),
        Ok(Role::Editor)
    );

    // Explicit overrides win in both directions.
    assert_eq!(
        resolve_workspace_access(
            false,
            "mira",
            Some("owner"),
            "editor",
            true,
            Some("viewer"),
            true
        ),
        Err(Error::new(StatusCode::FORBIDDEN))
    );
    assert_eq!(
        resolve_workspace_access(
            false,
            "mira",
            Some("owner"),
            "viewer",
            true,
            Some("editor"),
            true
        ),
        Ok(Role::Editor)
    );

    for write in [false, true] {
        assert_eq!(
            resolve_workspace_access(
                false,
                "mira",
                Some("owner"),
                "editor",
                false,
                Some("editor"),
                write
            ),
            Err(Error::new(StatusCode::NOT_FOUND))
        );
    }
    assert!(
        resolve_workspace_access(
            false,
            "mira",
            Some("owner"),
            "editor",
            true,
            Some("admin"),
            false
        )
        .is_err()
    );
}

#[test]
fn pending_password_change_blocks_workspace_access() {
    assert!(require_password_current(true).is_err());
    assert_eq!(require_password_current(false), Ok(()));
}

#[test]
fn simultaneous_attempts_count_but_success_and_late_replies_do_not_break_the_next_window() {
    let ip: IpAddr = Ipv4Addr::LOCALHOST.into();
    let mut attempts = Counter::new(WINDOW, MAX_FAILURES);
    let start = Instant::now();
    for _ in 0..MAX_FAILURES {
        attempts.reserve(ip, start).unwrap();
    }
    assert!(attempts.reserve(ip, start).is_err());
    assert!(
        attempts
            .reserve(IpAddr::V4(Ipv4Addr::UNSPECIFIED), start)
            .is_ok()
    );
    attempts.refund(&ip, start);
    assert!(attempts.reserve(ip, start).is_ok());
    assert!(attempts.reserve(ip, start + WINDOW).is_ok());
    attempts.refund(&ip, start);
}

#[test]
fn trusted_proxy_forwarded_for_uses_the_rightmost_untrusted_hop() {
    let trusted = TrustedProxies::parse("10.0.0.1, 10.0.0.2, 192.0.2.1, 2001:db8::/32").unwrap();
    assert!(TrustedProxies::parse("10.0.0.0/33").is_err());
    assert!(TrustedProxies::parse("not-an-ip").is_err());
    let headers = |value: &str| {
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-for", value.parse().unwrap());
        headers
    };
    let peer = |text: &str| text.parse::<IpAddr>().unwrap();

    // Untrusted peers cannot influence their client IP.
    assert_eq!(
        trusted.client_ip(peer("203.0.113.5"), &headers("198.51.100.1")),
        peer("203.0.113.5")
    );
    // Trusted proxy: walk from the right, skipping trusted hops.
    assert_eq!(
        trusted.client_ip(peer("10.0.0.1"), &headers("198.51.100.1, 10.0.0.2")),
        peer("198.51.100.1")
    );
    // Spoofed leftmost entries are ignored.
    assert_eq!(
        trusted.client_ip(
            peer("10.0.0.1"),
            &headers("203.0.113.9, 198.51.100.1, 10.0.0.2")
        ),
        peer("198.51.100.1")
    );
    // Junk to the left of the resolved client is ignored.
    assert_eq!(
        trusted.client_ip(peer("10.0.0.1"), &headers("not-an-ip, 198.51.100.1")),
        peer("198.51.100.1")
    );
    assert_eq!(
        trusted.client_ip(peer("10.0.0.1"), &headers("[::1]:80, 10.0.0.7")),
        peer("10.0.0.7")
    );
    // A malformed entry before finding an untrusted address falls back to peer.
    assert_eq!(
        trusted.client_ip(peer("10.0.0.1"), &headers("198.51.100.1,")),
        peer("10.0.0.1")
    );
    assert_eq!(
        trusted.client_ip(
            peer("10.0.0.1"),
            &headers("198.51.100.1, not-an-ip, 10.0.0.2")
        ),
        peer("10.0.0.1")
    );
    assert_eq!(
        trusted.client_ip(peer("10.0.0.1"), &HeaderMap::new()),
        peer("10.0.0.1")
    );
    // A single trusted IP and an IPv6 range also work.
    assert_eq!(
        trusted.client_ip(peer("192.0.2.1"), &headers("198.51.100.9")),
        peer("198.51.100.9")
    );
    assert_eq!(
        trusted.client_ip(peer("2001:db8::1"), &headers("2001:4860:4860::8888")),
        peer("2001:4860:4860::8888")
    );

    // A non-UTF-8 byte to the left of the resolved client does not poison it.
    let single = TrustedProxies::parse("192.0.2.1").unwrap();
    let mut raw = HeaderMap::new();
    raw.insert(
        "x-forwarded-for",
        axum::http::HeaderValue::from_bytes(b"\xff, 10.0.0.1").unwrap(),
    );
    assert_eq!(single.client_ip(peer("192.0.2.1"), &raw), peer("10.0.0.1"));
    let mut malformed = HeaderMap::new();
    malformed.insert(
        "x-forwarded-for",
        axum::http::HeaderValue::from_bytes(b"10.0.0.1, \xff").unwrap(),
    );
    assert_eq!(
        single.client_ip(peer("192.0.2.1"), &malformed),
        peer("192.0.2.1")
    );
}

#[test]
fn ipv6_limiter_keys_use_the_64_prefix_and_mapped_addresses_stay_ipv4() {
    let first: IpAddr = "2001:db8:1:2:aaaa:bbbb:cccc:dddd".parse().unwrap();
    let second: IpAddr = "2001:db8:1:2:1111:2222:3333:4444".parse().unwrap();
    let expected: IpAddr = "2001:db8:1:2::".parse().unwrap();
    assert_eq!(normalize_client_ip(first), expected);
    assert_eq!(normalize_client_ip(second), expected);
    assert_ne!(
        normalize_client_ip("2001:db8:1:3::1".parse().unwrap()),
        expected
    );
    assert_eq!(
        normalize_client_ip("::ffff:192.0.2.1".parse().unwrap()),
        "192.0.2.1".parse::<IpAddr>().unwrap()
    );
    assert_eq!(
        normalize_client_ip("192.0.2.1".parse().unwrap()),
        "192.0.2.1".parse::<IpAddr>().unwrap()
    );
}

#[test]
fn reservation_refund_uses_its_own_window_across_boundary() {
    let start = Instant::now();
    let mut counter = SlidingCounter::new(WINDOW, 2);
    let key = "member".to_owned();
    let first = counter.reserve(key.clone(), start).expect("first allowed");
    let later = start + WINDOW + Duration::from_secs(1);
    let _second = counter.reserve(key.clone(), later).expect("second allowed");
    // Refunding the reservation from the previous window must decrement the
    // previous bucket, not the new window's current reservation.
    counter.refund(&key, first, later);
    assert!(counter.reserve(key.clone(), later).is_some());
    assert!(counter.reserve(key.clone(), later).is_none());
}

#[test]
fn login_failure_limits_scope_lockout_to_client_ip_and_reset_on_success() {
    let email = "mira@example.com";
    let member = "member-mira";
    let ip_a = "198.51.100.1".parse().unwrap();
    let ip_b = "198.51.100.2".parse().unwrap();
    let ip_c = "198.51.100.3".parse().unwrap();
    let start = Instant::now();
    let mut failures = LoginFailures::new();
    for _ in 0..MAX_CLIENT_FAILURES {
        let reservation = failures
            .reserve(email, ip_a, Some(member), start)
            .unwrap()
            .expect("under cap");
        assert!(reservation.backstop.is_some());
        failures.record_failure(email, ip_a, start);
    }
    assert!(
        failures
            .reserve(email, ip_a, Some(member), start)
            .unwrap()
            .is_none()
    );
    // A different client IP is not blocked by the same email's per-client bucket.
    assert!(
        failures
            .reserve(email, ip_b, Some(member), start)
            .unwrap()
            .is_some()
    );
    failures.record_failure(email, ip_b, start);

    // A successful login clears only its per-(identifier, IP) bucket.
    for _ in 0..(MAX_CLIENT_FAILURES - 1) {
        assert!(
            failures
                .reserve(email, ip_c, Some(member), start)
                .unwrap()
                .is_some()
        );
        failures.record_failure(email, ip_c, start);
    }
    let reservation = failures
        .reserve(email, ip_c, Some(member), start)
        .unwrap()
        .expect("tenth attempt allowed");
    failures
        .record_success(email, ip_c, Some(member), reservation.backstop, start)
        .unwrap();
    assert!(
        failures
            .reserve(email, ip_c, Some(member), start)
            .unwrap()
            .is_some()
    );
    // The failed bucket expires after its window.
    assert!(
        failures
            .reserve(email, ip_a, Some(member), start + LOGIN_FAILURE_WINDOW)
            .unwrap()
            .is_some()
    );
}

#[test]
fn login_failure_backstop_triggers_after_many_distributed_failures() {
    let email = "admin@example.com";
    let member = "member-admin";
    let start = Instant::now();
    let mut failures = LoginFailures::new();
    let ip_for = |i: u32| IpAddr::V4(Ipv4Addr::from(0xC6336400u32 + i));

    for i in 0..(MAX_ACCOUNT_FAILURES - 1) {
        let ip = ip_for(i);
        assert!(
            failures
                .reserve(email, ip, Some(member), start)
                .unwrap()
                .is_some()
        );
        failures.record_failure(email, ip, start);
    }
    // A successful login gives back only its own reserved slot, not the other failures.
    let success_ip = ip_for(1000);
    let reservation = failures
        .reserve(email, success_ip, Some(member), start)
        .unwrap()
        .expect("allowed");
    failures
        .record_success(email, success_ip, Some(member), reservation.backstop, start)
        .unwrap();
    let last_ip = ip_for(1001);
    assert!(
        failures
            .reserve(email, last_ip, Some(member), start)
            .unwrap()
            .is_some()
    );
    failures.record_failure(email, last_ip, start);
    let fresh = ip_for(1002);
    assert!(
        failures
            .reserve(email, fresh, Some(member), start)
            .unwrap()
            .is_none()
    );
    assert!(
        failures
            .reserve("other@example.com", fresh, Some("other-member"), start)
            .unwrap()
            .is_some()
    );
}

#[test]
fn two_factor_required_releases_only_reserved_slot() {
    let email = "admin@example.com";
    let member = "member-admin";
    let start = Instant::now();
    let mut failures = LoginFailures::new();
    let ip_for = |i: u32| IpAddr::V4(Ipv4Addr::from(0xC6336400u32 + i));
    let mut last_reservation = None;
    for i in 0..MAX_ACCOUNT_FAILURES {
        let ip = ip_for(i);
        let reservation = failures
            .reserve(email, ip, Some(member), start)
            .unwrap()
            .expect("under cap");
        if i + 1 < MAX_ACCOUNT_FAILURES {
            failures.record_failure(email, ip, start);
        } else {
            last_reservation = reservation.backstop;
        }
    }
    let fresh = ip_for(2000);
    assert!(
        failures
            .reserve(email, fresh, Some(member), start)
            .unwrap()
            .is_none()
    );
    failures
        .release_backstop(Some(member), last_reservation, start)
        .unwrap();
    assert!(
        failures
            .reserve(email, fresh, Some(member), start)
            .unwrap()
            .is_some()
    );
}

#[test]
fn account_backstop_uses_sliding_window_boundary() {
    let backstop = AccountBackstop::new();
    let start = Instant::now();
    for _ in 0..MAX_ACCOUNT_FAILURES {
        assert!(backstop.reserve("member", start).unwrap().is_some());
    }
    assert!(backstop.reserve("member", start).unwrap().is_none());
    let next_window = start + ACCOUNT_BACKSTOP_WINDOW;
    assert!(backstop.reserve("member", next_window).unwrap().is_none());
    let half = next_window + ACCOUNT_BACKSTOP_WINDOW / 2;
    for _ in 0..(MAX_ACCOUNT_FAILURES / 2) {
        assert!(backstop.reserve("member", half).unwrap().is_some());
    }
    assert!(backstop.reserve("member", half).unwrap().is_none());
    let expired = start + ACCOUNT_BACKSTOP_WINDOW * 2 + Duration::from_secs(1);
    assert!(backstop.reserve("member", expired).unwrap().is_some());
}

#[test]
fn eviction_prefers_untripped_lowest_count_entries() {
    let start = Instant::now();
    let mut counter = Counter::new(WINDOW, 2);
    let hot = "hot".to_owned();
    counter.reserve(hot.clone(), start).unwrap();
    counter.reserve(hot.clone(), start).unwrap();
    for i in 0..(MAX_KEYS as u32 - 1) {
        counter.reserve(format!("key-{i}"), start).unwrap();
    }
    assert!(counter.blocked(&hot, start));
    assert!(counter.reserve("new-key".to_owned(), start).is_ok());
    assert!(counter.blocked(&hot, start));

    let backstop = AccountBackstop::new();
    for _ in 0..MAX_ACCOUNT_FAILURES {
        assert!(backstop.reserve("hot-member", start).unwrap().is_some());
    }
    assert!(backstop.reserve("hot-member", start).unwrap().is_none());
    for i in 0..(MAX_KEYS as u32 - 1) {
        assert!(
            backstop
                .reserve(&format!("member-{i}"), start)
                .unwrap()
                .is_some()
        );
    }
    assert!(backstop.reserve("new-member", start).unwrap().is_some());
    assert!(backstop.reserve("hot-member", start).unwrap().is_none());
}

#[test]
fn concurrent_attempts_are_capped_at_the_member_backstop() {
    let failures = Arc::new(Mutex::new(LoginFailures::new()));
    let barrier = Arc::new(Barrier::new(300));
    let passed = Arc::new(AtomicUsize::new(0));
    let mut handles = Vec::new();
    for i in 0..300u32 {
        let failures = Arc::clone(&failures);
        let barrier = Arc::clone(&barrier);
        let passed = Arc::clone(&passed);
        handles.push(std::thread::spawn(move || {
            barrier.wait();
            let ip = IpAddr::V4(Ipv4Addr::from(0xC6336400u32 + i));
            let allowed = failures
                .lock()
                .unwrap()
                .reserve(
                    "admin@example.com",
                    ip,
                    Some("admin-member"),
                    Instant::now(),
                )
                .unwrap()
                .is_some();
            if allowed {
                passed.fetch_add(1, Ordering::Relaxed);
            }
        }));
    }
    for handle in handles {
        handle.join().unwrap();
    }
    assert_eq!(
        passed.load(Ordering::Relaxed),
        MAX_ACCOUNT_FAILURES as usize
    );
    let fresh = IpAddr::V4(Ipv4Addr::from(0xC6336400u32 + 500));
    assert!(
        failures
            .lock()
            .unwrap()
            .reserve(
                "admin@example.com",
                fresh,
                Some("admin-member"),
                Instant::now()
            )
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn full_tables_evict_and_cannot_disable_the_member_backstop() {
    let start = Instant::now();
    let backstop = AccountBackstop::new();
    let mut failures = LoginFailures::with_backstop(backstop.clone());
    let ip_for = |i: u32| IpAddr::V4(Ipv4Addr::from(0xC6336400u32 + i));

    // Fill the per-(identifier, IP) table with junk names. Unknown identifiers
    // must not touch the shared backstop table.
    for i in 0..(MAX_KEYS as u32 + 64) {
        let email = format!("junk-{i}@example.com");
        let ip = ip_for(i);
        assert!(failures.reserve(&email, ip, None, start).unwrap().is_some());
        failures.record_failure(&email, ip, start);
    }
    // Fill the shared backstop with junk member IDs too, forcing eviction.
    for i in 0..(MAX_KEYS as u32 + 64) {
        let member = format!("junk-member-{i}");
        assert!(
            failures
                .reserve("junk@example.com", ip_for(10_000 + i), Some(&member), start)
                .unwrap()
                .is_some()
        );
    }

    let member = "real-member";
    for i in 0..(MAX_ACCOUNT_FAILURES - 1) {
        let ip = ip_for(40_000 + i);
        assert!(
            failures
                .reserve("admin@example.com", ip, Some(member), start)
                .unwrap()
                .is_some()
        );
        failures.record_failure("admin@example.com", ip, start);
    }
    let fresh = ip_for(60_000);
    assert!(
        failures
            .reserve("admin@example.com", fresh, Some(member), start)
            .unwrap()
            .is_some()
    );
    failures.record_failure("admin@example.com", fresh, start);
    let next = ip_for(60_001);
    assert!(
        failures
            .reserve("admin@example.com", next, Some(member), start)
            .unwrap()
            .is_none()
    );

    // The login gate returns 429 before password verification while tripped.
    let pool = PgPoolOptions::new().connect_lazy_with(PgConnectOptions::new_without_pgpass());
    pool.close().await;
    let auth = Auth::new(
        pool,
        Arc::new(RwLock::new(shared::Info {
            instance_id: "474ac806-16de-4b44-b42a-f04e3dec5a61".into(),
            name: "Example".into(),
            versions: vec![shared::API_VERSION],
            setup_required: false,
        })),
        TrustedProxies::default(),
        backstop,
    );
    let limit = PeerLimit {
        auth,
        peer: ip_for(70_000),
        window: Instant::now(),
    };
    for identifier in ["admin@example.com", "Admin Display Name"] {
        let Err(error) = limit.identifier(identifier, Some(member)) else {
            panic!("tripped backstop did not refuse the login");
        };
        assert_eq!(error.status, StatusCode::TOO_MANY_REQUESTS);
    }
}

#[test]
fn desktop_and_admin_share_one_member_backstop() {
    let backstop = AccountBackstop::new();
    let mut desktop = LoginFailures::with_backstop(backstop.clone());
    let mut admin = LoginFailures::with_backstop(backstop);
    let start = Instant::now();
    let member = "admin-member";
    let ip_for = |i: u32| IpAddr::V4(Ipv4Addr::from(0xC6336400u32 + i));
    for i in 0..MAX_ACCOUNT_FAILURES {
        let ip = ip_for(i);
        assert!(
            desktop
                .reserve("admin@example.com", ip, Some(member), start)
                .unwrap()
                .is_some()
        );
        desktop.record_failure("admin@example.com", ip, start);
    }
    assert!(
        admin
            .reserve("Admin Display Name", ip_for(1000), Some(member), start)
            .unwrap()
            .is_none()
    );
}
