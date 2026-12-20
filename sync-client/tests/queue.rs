use std::collections::BTreeMap;

use shared::{
    Action, Receipt, SharedAuth, SharedBody, SharedHeader, SharedItem, SharedKind, Snapshot,
    VersionedItem,
};
use sync_client::{Choice, Operation, Queue};

const ROOT: &str = "123e4567-e89b-12d3-a456-426614174001";
const ITEM: &str = "123e4567-e89b-12d3-a456-426614174002";
const OTHER: &str = "123e4567-e89b-12d3-a456-426614174003";
const SIBLING: &str = "123e4567-e89b-12d3-a456-426614174004";

fn folder(id: &str, name: &str) -> SharedItem {
    SharedItem {
        id: id.into(),
        parent_id: None,
        name: name.into(),
        description: String::new(),
        auth: SharedAuth::default(),
        kind: SharedKind::Folder {},
    }
}

fn header(key: &str, value: &str) -> SharedHeader {
    SharedHeader {
        key: key.into(),
        value: value.into(),
        enabled: true,
        description: String::new(),
    }
}

fn request(limit: u64) -> SharedItem {
    SharedItem {
        parent_id: Some(ROOT.into()),
        kind: SharedKind::Http {
            method: "GET".into(),
            url: "https://team.example/payments".into(),
            params: vec![],
            headers: vec![header("Limit", &limit.to_string())],
            graphql: false,
            timeout: 30,
            http_version: "Auto".into(),
            body: SharedBody::Empty {},
        },
        ..folder(ITEM, "Get payments")
    }
}

fn team(limit: u64) -> SharedItem {
    let mut item = request(limit);
    if let SharedKind::Http { headers, .. } = &mut item.kind {
        headers.push(header("Team", "Jo"));
    }
    item.description = "Remote description".into();
    item
}

fn entry(item: SharedItem, version: u64) -> VersionedItem {
    VersionedItem {
        author: "Ada".into(),
        saved_at: 1,
        id: item.id.clone(),
        version,
        item: Some(item),
    }
}

fn deleted(id: &str, version: u64) -> VersionedItem {
    VersionedItem {
        author: "Ada".into(),
        saved_at: 1,
        id: id.into(),
        version,
        item: None,
    }
}

fn initial() -> Queue {
    Queue::from_snapshot(Snapshot {
        revision: 12,
        items: vec![entry(folder(ROOT, "Payments"), 1), entry(request(40), 4)],
    })
    .unwrap()
}

fn restart(queue: &Queue) -> Queue {
    serde_json::from_slice(&serde_json::to_vec(queue).unwrap()).unwrap()
}

fn save(queue: &mut Queue, item: SharedItem) {
    let mut next = queue.items();
    next.insert(item.id.clone(), item);
    queue.enqueue(&next).unwrap();
}

fn one(queue: &Queue) -> Operation {
    let mut ready = queue.ready();
    assert_eq!(ready.len(), 1);
    ready.pop().unwrap()
}

fn accept(queue: &mut Queue, op: &Operation, revision: u64) {
    queue
        .acknowledge(
            op,
            Receipt {
                revision,
                version: op.version.unwrap_or(0) + 1,
            },
        )
        .unwrap();
}

#[test]
fn unchanged_items_are_not_queued_and_stale_replies_cannot_consume_the_next_save() {
    let mut q = initial();
    save(&mut q, request(40));
    assert_eq!(q.status(ITEM), None);
    save(&mut q, request(60));
    save(&mut q, request(60));
    let first = one(&q);
    save(&mut q, request(75));
    assert_eq!(q.pending(), 2);
    assert_eq!(q.status(ITEM), Some("Pending"));
    assert_eq!(first.version, Some(4));
    assert_eq!(first.mutation.item, Some(request(60)));
    assert!(
        q.acknowledge(
            &first,
            Receipt {
                revision: 12,
                version: 4
            }
        )
        .is_err()
    );
    let mut forged = first.clone();
    forged.mutation.item = Some(request(99));
    assert!(
        q.acknowledge(
            &forged,
            Receipt {
                revision: 13,
                version: 5
            }
        )
        .is_err()
    );
    accept(&mut q, &first, 13);
    let mut q = restart(&q);
    let second = one(&q);
    assert_ne!(first.mutation.operation_id, second.mutation.operation_id);
    assert_eq!(second.version, Some(5));
    assert_eq!(second.mutation.item, Some(request(75)));
    assert!(
        q.acknowledge(
            &first,
            Receipt {
                revision: 13,
                version: 5
            }
        )
        .is_err()
    );
    assert!(q.conflict(&first, entry(team(50), 6)).is_err());
    accept(&mut q, &second, 14);
    assert_eq!(q.pending(), 0);
    assert_eq!(q.status(ITEM), None);
}

#[test]
fn retry_after_lost_reply_preserves_every_condition_and_operation_id() {
    let mut q = Queue::default();
    save(&mut q, folder(ROOT, "First"));
    save(&mut q, folder(ROOT, "Renamed"));
    let mut child = folder(ITEM, "Child");
    child.parent_id = Some(ROOT.into());
    for (index, action) in [
        Action::Create,
        Action::Update,
        Action::Create,
        Action::Update,
        Action::Delete,
        Action::Restore,
    ]
    .into_iter()
    .enumerate()
    {
        match index {
            2 => save(&mut q, child.clone()),
            3 => save(&mut q, folder(ITEM, "Child")),
            4 => {
                let mut copy = q.items();
                copy.remove(ITEM);
                q.enqueue(&copy).unwrap();
            }
            5 => save(&mut q, child.clone()),
            _ => (),
        }
        let sent = one(&q);
        assert_eq!(sent.mutation.action, action);
        q = restart(&q);
        let retry = one(&q);
        assert_eq!(retry.id, sent.id);
        assert_eq!(retry.version, sent.version);
        assert_eq!(
            serde_json::to_vec(&retry.mutation).unwrap(),
            serde_json::to_vec(&sent.mutation).unwrap()
        );
        if action == Action::Restore {
            assert_eq!(retry.version, Some(3));
        }
        accept(&mut q, &retry, index as u64 + 1);
    }
    assert_eq!(q.pending(), 0);
    assert_eq!(q.items()[ITEM], child);
}

#[test]
fn use_server_keeps_the_second_delta_for_review_with_the_new_header() {
    let mut q = initial();
    save(&mut q, request(60));
    save(&mut q, request(75));
    let first = one(&q);
    q.conflict(&first, entry(team(50), 5)).unwrap();
    assert_eq!(q.status(ITEM), Some("Conflict"));
    assert_eq!(q.items()[ITEM], team(75));
    let conflict = &q.conflicts()[0];
    assert_eq!(conflict.remaining, 2);
    assert!(q.same_review(conflict));
    assert_eq!(conflict.author, "Ada");
    assert_eq!(conflict.server_version, Some(5));
    assert_eq!(conflict.saves[0].item, Some(request(60)));
    assert_eq!(conflict.saves[1].base, Some(request(60)));
    assert_eq!(conflict.saves[1].item, Some(request(75)));
    assert_eq!(conflict.base, Some(request(40)));
    assert_eq!(conflict.local, Some(team(60)));
    assert_eq!(conflict.server, Some(team(50)));
    q.resolve(ITEM, Choice::Server).unwrap();
    let mut q = restart(&q);
    assert_eq!(q.pending(), 1);
    assert!(q.ready().is_empty());
    let next = &q.conflicts()[0];
    assert!(!q.same_review(conflict));
    assert_eq!(next.base, Some(request(60)));
    assert_eq!(next.server, Some(team(50)));
    assert_eq!(next.local, Some(team(75)));
    q.resolve(ITEM, Choice::Mine).unwrap();
    let retry = one(&q);
    assert_eq!(retry.version, Some(5));
    assert_eq!(retry.mutation.item, Some(team(75)));
    accept(&mut q, &retry, 14);
    assert_eq!(q.pending(), 0);
}

#[test]
fn later_saves_wait_for_each_approval_even_after_restart_and_a_second_server_edit() {
    let mut q = initial();
    save(&mut q, request(60));
    let original = one(&q);
    save(&mut q, request(75));
    q.conflict(&original, entry(team(50), 5)).unwrap();
    q.resolve(ITEM, Choice::Mine).unwrap();
    let first = one(&q);
    assert_ne!(first.mutation.operation_id, original.mutation.operation_id);
    assert_eq!(first.mutation.item, Some(team(60)));
    save(&mut q, team(80));
    assert!(q.conflicts().is_empty());
    assert!(q.resolve(ITEM, Choice::Server).is_err());
    let mut q = restart(&q);
    accept(&mut q, &first, 14);
    assert!(q.ready().is_empty());
    assert_eq!(q.conflicts()[0].remaining, 2);
    assert!(
        q.resolve(ITEM, Choice::Merge(Box::new(folder(ROOT, "Wrong ID"))))
            .is_err()
    );
    q.resolve(ITEM, Choice::Merge(Box::new(team(70)))).unwrap();
    let second = one(&q);
    assert_eq!(second.version, Some(6));
    q.conflict(&second, entry(team(65), 7)).unwrap();
    assert_eq!(q.status(ITEM), Some("Conflict"));
    q.resolve(ITEM, Choice::Mine).unwrap();
    let updated = one(&q);
    assert_ne!(updated.mutation.operation_id, second.mutation.operation_id);
    assert_eq!(updated.version, Some(7));
    assert_eq!(updated.mutation.item, Some(team(70)));
    accept(&mut q, &updated, 16);
    assert!(q.ready().is_empty());
    assert_eq!(q.conflicts()[0].local, Some(team(80)));
}

#[test]
fn identical_precondition_failure_confirms_just_one_save_including_deletion() {
    let mut q = initial();
    save(&mut q, request(60));
    let op = one(&q);
    let mut next = q.items();
    next.remove(ITEM);
    q.enqueue(&next).unwrap();
    q.conflict(&op, entry(request(60), 9)).unwrap();
    let delete = one(&q);
    assert_eq!(delete.version, Some(9));
    q.conflict(&delete, deleted(ITEM, 10)).unwrap();
    assert_eq!(q.pending(), 0);
    assert!(!q.items().contains_key(ITEM));
}

#[test]
fn folder_dependencies_survive_a_create_then_delete_while_offline() {
    let mut q = Queue::default();
    let desired = [folder(ROOT, "Payments"), request(40)]
        .into_iter()
        .map(|i| (i.id.clone(), i))
        .collect();
    q.enqueue(&desired).unwrap();
    q.enqueue(&BTreeMap::new()).unwrap();
    for (index, id) in [ROOT, ITEM, ITEM, ROOT].into_iter().enumerate() {
        let op = one(&q);
        assert_eq!(op.id, id);
        accept(&mut q, &op, index as u64 + 1);
    }
    assert_eq!(q.pending(), 0);
    assert_eq!(q.items(), BTreeMap::new());
}

#[test]
fn parent_rename_is_independent_and_same_url_different_ids_make_progress() {
    let mut q = initial();
    save(&mut q, request(60));
    q.pull(Snapshot {
        revision: 13,
        items: vec![entry(folder(ROOT, "Renamed"), 2), entry(request(40), 4)],
    })
    .unwrap();
    assert_eq!(one(&q).version, Some(4));
    assert_eq!(q.items()[ROOT].name, "Renamed");
    let mut other = request(60);
    other.id = OTHER.into();
    save(&mut q, other);
    assert_eq!(q.ready().len(), 2);
    q.pull(Snapshot {
        revision: 14,
        items: vec![entry(folder(ROOT, "Renamed"), 2), entry(team(50), 5)],
    })
    .unwrap();
    assert_eq!(q.status(ITEM), Some("Conflict"));
    assert_eq!(one(&q).id, OTHER);
}

#[test]
fn missing_parent_keeps_offline_save_for_review_without_an_orphan_or_automatic_restore() {
    let mut q = initial();
    save(&mut q, request(60));
    let op = one(&q);
    q.conflict(&op, deleted(ITEM, 5)).unwrap();
    assert!(q.ready().is_empty());
    assert_eq!(q.items()[ITEM], request(60));
    q.pull(Snapshot {
        revision: 14,
        items: vec![
            deleted(ROOT, 2),
            deleted(ITEM, 5),
            entry(folder(OTHER, "Away"), 1),
        ],
    })
    .unwrap();
    let mut q = restart(&q);
    assert_eq!(q.items().len(), 1);
    assert_eq!(q.items()[OTHER].name, "Away");
    assert_eq!(q.conflicts()[0].local, Some(request(60)));
    assert!(q.resolve(ITEM, Choice::Mine).is_err());
    assert!(q.ready().is_empty());
    let mut merged = request(60);
    merged.parent_id = Some(OTHER.into());
    q.resolve(ITEM, Choice::Merge(Box::new(merged))).unwrap();
    assert_eq!(one(&q).mutation.action, Action::Restore);
    assert_eq!(one(&q).version, Some(5));
}

#[test]
fn blocked_create_needs_no_server_item_and_cannot_cancel_a_revised_write() {
    let mut q = initial();
    save(&mut q, folder(OTHER, "Reports"));
    let create = one(&q);
    assert_eq!(create.mutation.action, Action::Create);
    save(&mut q, folder(OTHER, "Second"));
    save(&mut q, request(60));
    q.blocked(&create).unwrap();
    let mut q = restart(&q);
    assert_eq!(one(&q).id, ITEM);
    assert_eq!(q.status(OTHER), Some("Conflict"));
    let conflict = &q.conflicts()[0];
    assert_eq!(conflict.remaining, 2);
    assert_eq!(conflict.server, None);
    assert_eq!(conflict.local, Some(folder(OTHER, "Reports")));
    q.resolve(OTHER, Choice::Merge(Box::new(folder(OTHER, "Reports 2"))))
        .unwrap();
    assert!(q.blocked(&create).is_err());
    let retry = q.ready().into_iter().find(|op| op.id == OTHER).unwrap();
    assert_ne!(retry.mutation.operation_id, create.mutation.operation_id);
    assert_eq!(retry.mutation.action, Action::Create);
    accept(&mut q, &retry, 13);
    assert_eq!(q.conflicts()[0].remaining, 1);
    assert_eq!(q.status(OTHER), Some("Conflict"));
}

#[test]
fn a_name_collision_does_not_hide_unrelated_edits_or_lose_the_conflict() {
    let mut q = initial();
    save(&mut q, folder(OTHER, "Reports"));
    save(&mut q, request(60));
    q.pull(Snapshot {
        revision: 13,
        items: vec![
            entry(folder(ROOT, "Payments"), 1),
            entry(request(40), 4),
            entry(folder(SIBLING, "Reports"), 1),
        ],
    })
    .unwrap();
    assert_eq!(q.status(OTHER), Some("Conflict"));
    assert_eq!(q.conflicts()[0].local, Some(folder(OTHER, "Reports")));
    assert!(!q.items().contains_key(OTHER));
    assert_eq!(q.items()[SIBLING].name, "Reports");
    assert_eq!(q.items()[ITEM], request(60));
    assert_eq!(one(&q).id, ITEM);
    q.resolve(OTHER, Choice::Merge(Box::new(folder(OTHER, "Reports 2"))))
        .unwrap();
    assert_eq!(q.items()[OTHER].name, "Reports 2");
    assert_eq!(q.ready().len(), 2);
}

#[test]
fn moving_children_out_waits_for_the_new_parent_then_frees_the_old_parent() {
    let mut q = initial();
    let mut desired = q.items();
    desired.remove(ROOT);
    desired.insert(OTHER.into(), folder(OTHER, "Destination"));
    desired.get_mut(ITEM).unwrap().parent_id = Some(OTHER.into());
    q.enqueue(&desired).unwrap();
    for (revision, id) in [(13, OTHER), (14, ITEM), (15, ROOT)] {
        let next = one(&q);
        assert_eq!(next.id, id);
        accept(&mut q, &next, revision);
    }
    assert_eq!(q.items(), desired);
}

#[test]
fn remote_move_under_a_local_move_never_shows_a_cycle() {
    let mut q = Queue::from_snapshot(Snapshot {
        revision: 2,
        items: vec![
            entry(folder(ROOT, "Root"), 1),
            entry(folder(OTHER, "Other"), 1),
        ],
    })
    .unwrap();
    let mut local = folder(ROOT, "Root");
    local.parent_id = Some(OTHER.into());
    save(&mut q, local.clone());
    let mut remote = folder(OTHER, "Other");
    remote.parent_id = Some(ROOT.into());
    q.pull(Snapshot {
        revision: 3,
        items: vec![entry(folder(ROOT, "Root"), 1), entry(remote.clone(), 2)],
    })
    .unwrap();
    assert!(q.ready().is_empty());
    assert_eq!(q.items()[ROOT].parent_id, None);
    assert_eq!(q.items()[OTHER], remote);
    assert_eq!(q.conflicts()[0].local, Some(local));
    assert!(q.resolve(ROOT, Choice::Mine).is_err());
    q.resolve(ROOT, Choice::Server).unwrap();
    assert_eq!(q.pending(), 0);
}

#[test]
fn pulled_revision_ignores_own_receipts_and_old_queues_load_without_it() {
    let mut q = initial();
    assert_eq!(q.pulled(), Some(12));
    save(&mut q, request(60));
    let op = one(&q);
    accept(&mut q, &op, 20);
    assert_eq!(q.pulled(), Some(12));
    q.pull(Snapshot {
        revision: 21,
        items: vec![entry(folder(ROOT, "Payments"), 1), entry(request(40), 6)],
    })
    .unwrap();
    assert_eq!(q.pulled(), Some(21));
    let old: Queue =
        serde_json::from_str(r#"{"revision":5,"server":{},"order":0,"pending":{}}"#).unwrap();
    assert_eq!(old.pulled(), None);
    assert_eq!(old.pending(), 0);
}

#[test]
fn invalid_changes_and_stale_snapshots_never_partially_modify_the_queue() {
    let mut q = initial();
    let before = serde_json::to_vec(&q).unwrap();
    let mut next = q.items();
    next.insert(OTHER.into(), folder(OTHER, "Other"));
    next.get_mut(ROOT).unwrap().parent_id = Some(OTHER.into());
    next.get_mut(OTHER).unwrap().parent_id = Some(ROOT.into());
    assert!(q.enqueue(&next).is_err());
    next.get_mut(OTHER).unwrap().parent_id = None;
    next.get_mut(OTHER).unwrap().id = ITEM.into();
    assert!(q.enqueue(&next).is_err());
    let mut unsafe_item = request(50);
    if let SharedKind::Http { headers, .. } = &mut unsafe_item.kind {
        headers.push(header("Authorization", "Bearer synthetic"));
    }
    let mut next = q.items();
    next.insert(ITEM.into(), unsafe_item);
    assert!(q.enqueue(&next).is_err());
    for items in [
        vec![entry(folder(ROOT, "Payments"), 1)],
        vec![entry(folder(ROOT, "Payments"), 1), deleted(ITEM, 3)],
        vec![entry(folder(ROOT, "Payments"), 1), entry(request(60), 4)],
        vec![
            entry(folder(ROOT, "Payments"), 1),
            deleted(ITEM, 5),
            entry(request(40), 4),
        ],
    ] {
        assert!(
            q.pull(Snapshot {
                revision: 13,
                items
            })
            .is_err()
        );
    }
    assert_eq!(serde_json::to_vec(&q).unwrap(), before);
}
