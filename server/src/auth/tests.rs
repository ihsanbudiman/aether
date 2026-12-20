use super::*;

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
        member: "M".into(),
        name: "Mira".into(),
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
fn a_member_can_edit_one_workspace_without_write_access_to_another() {
    let viewer = Some((42, "viewer".to_owned()));
    assert_eq!(authorize(viewer.clone(), false), Ok(42));
    assert_eq!(authorize(viewer, true), Err(Error(StatusCode::FORBIDDEN)));
    assert_eq!(authorize(Some((1, "editor".into())), true), Ok(1));
    for write in [false, true] {
        assert_eq!(authorize(None, write), Err(Error(StatusCode::NOT_FOUND)));
        assert!(authorize(Some((1, "admin".into())), write).is_err());
    }
}

#[test]
fn simultaneous_attempts_count_but_success_and_late_replies_do_not_break_the_next_window() {
    let ip = Ipv4Addr::LOCALHOST.into();
    let mut attempts = Attempts::default();
    let start = Instant::now();
    for _ in 0..MAX_FAILURES {
        attempts.reserve(ip, start).unwrap();
    }
    assert_eq!(
        attempts.reserve(ip, start),
        Err(Error(StatusCode::TOO_MANY_REQUESTS))
    );
    assert!(
        attempts
            .reserve(Ipv4Addr::UNSPECIFIED.into(), start)
            .is_ok()
    );
    attempts.refund(ip, start);
    assert!(attempts.reserve(ip, start).is_ok());
    assert!(attempts.reserve(ip, start + WINDOW).is_ok());
    attempts.refund(ip, start);
    assert_eq!(attempts.0[&ip].1, 1);
}
