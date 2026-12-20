//! Each workspace owns its receivers. Replacing a scan drops its receiver and
//! stops the old directory walk, even when reopening the same workspace.
use super::*;
use std::sync::{Arc, mpsc};

struct Job<T> {
    rx: mpsc::Receiver<io::Result<T>>,
    _alive: Arc<()>,
}

impl<T: Send + 'static> Job<T> {
    fn start(read: impl FnOnce(&dyn Fn() -> bool) -> io::Result<T> + Send + 'static) -> Self {
        let (tx, rx) = mpsc::channel();
        let alive = Arc::new(());
        let owner = Arc::downgrade(&alive);
        // A spawn failure disconnects the receiver and follows the normal error path.
        let _ = std::thread::Builder::new()
            .name("examples".into())
            .spawn(move || {
                let _ = tx.send(read(&|| owner.strong_count() == 0));
            });
        Self { rx, _alive: alive }
    }

    fn ready(&self) -> Option<io::Result<T>> {
        match self.rx.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(io::ErrorKind::BrokenPipe.into())),
        }
    }
}

#[derive(PartialEq)]
pub(super) enum Purpose {
    Index,
    Browse,
    Duplicate(PathBuf),
}

struct Listing {
    entries: Vec<Entry>,
    index: Index,
    skipped: usize,
}

pub(super) struct Scan {
    pub(super) purpose: Purpose,
    job: Job<Listing>,
    removed: HashSet<PathBuf>,
    purged: HashSet<String>,
}

pub(super) struct Opening {
    path: PathBuf,
    job: Job<Capture>,
    purged: HashSet<String>,
}

struct Preview {
    text: String,
    files: Vec<PathBuf>,
    ids: HashSet<String>,
}

#[derive(Default)]
pub(super) struct Export {
    job: Option<Job<Preview>>,
    removed: HashSet<PathBuf>,
    purged: HashSet<String>,
    // Restore the original example-free export if any displayed source disappears.
    base: Option<String>,
    files: Vec<PathBuf>,
    ids: HashSet<String>,
}

impl State {
    pub fn exporting(&self) -> bool {
        self.export.job.is_some()
    }

    pub fn cancel_export(&mut self) {
        self.export = Export::default();
    }

    pub fn entries_removed(&mut self, path: &Path) {
        self.entries.retain(|entry| entry.path != path);
        if let Some(work) = &mut self.scan {
            work.removed.insert(path.to_owned());
        }
        if self.exporting() || self.export.files.iter().any(|file| file == path) {
            self.export.removed.insert(path.to_owned());
        }
        if self.opening.as_ref().is_some_and(|work| work.path == path)
            || self.capture.file.as_deref() == Some(path)
        {
            self.opening = None;
            self.capture = Capture::default();
            self.page = Page::Library;
            self.library_error = Some("This example has been deleted.");
        }
    }

    pub fn purged(&mut self, ids: &[String]) {
        if !self.entries.is_empty() {
            let removed: HashSet<_> = ids.iter().collect();
            self.entries
                .retain(|entry| !removed.contains(&entry.request_id));
        }
        if self.capture.file.is_some() && ids.contains(&self.capture.request_id) {
            self.capture = Capture::default();
            self.page = Page::Library;
            self.library_error = Some("This example has been deleted.");
        }
        if let Some(work) = &mut self.scan {
            work.purged.extend(ids.iter().cloned());
        }
        if let Some(work) = &mut self.opening {
            work.purged.extend(ids.iter().cloned());
        }
        if self.exporting() || !self.export.ids.is_empty() {
            self.export.purged.extend(ids.iter().cloned());
        }
    }
}

pub fn delete_queued(s: &mut App, path: PathBuf) {
    forget_path(s, &path);
    s.responses.pending_deletes.insert(path);
}

pub fn delete_finished(s: &mut App, path: &Path, deleted: bool) {
    s.responses.pending_deletes.remove(path);
    if deleted {
        forget_path(s, path);
    } else {
        // A scan may already have hidden this file while the writer was busy.
        if let Some(dir) = path.parent() {
            if s.dialog == Dialog::Responses && s.responses.page == Page::Library {
                s.responses.library_error = None;
                scan(s, dir.to_owned(), Purpose::Browse);
            } else {
                // Back must reload cached rows. An unrelated duplicate already
                // has a full directory scan that will refresh the sidebar.
                s.responses.entries.clear();
                if let Some(work) = &mut s.responses.scan
                    && matches!(work.purpose, Purpose::Duplicate(_))
                {
                    work.removed.remove(path);
                } else {
                    scan(s, dir.to_owned(), Purpose::Index);
                }
            }
        }
        s.notify("Could not delete this example.");
    }
}

pub fn reindex(s: &mut App) {
    if let Ok(root) = crate::persistence::dir() {
        scan(s, root.join("examples"), Purpose::Index);
    }
}

pub(super) fn scan(s: &mut App, dir: PathBuf, purpose: Purpose) {
    let index_only = purpose == Purpose::Index;
    let job = Job::start(move |cancelled| {
        let (mut entries, skipped) = list_until(&dir, cancelled)?;
        let index = if index_only {
            linked_index(std::mem::take(&mut entries).into_iter())
        } else {
            linked_index(entries.iter().cloned())
        };
        Ok(Listing {
            entries,
            index,
            skipped,
        })
    });
    s.responses.scan = Some(Scan {
        purpose,
        job,
        removed: HashSet::new(),
        purged: HashSet::new(),
    });
}

pub(super) fn open(s: &mut App, path: PathBuf) {
    if s.responses.pending_deletes.contains(&path) {
        s.responses.library_error = Some("This example is being deleted.");
        return;
    }
    let file = path.clone();
    s.responses.opening = Some(Opening {
        path,
        job: Job::start(move |_| read_capture(&file)),
        purged: HashSet::new(),
    });
}

fn finish_scan(s: &mut App, work: Scan, result: io::Result<Listing>) {
    let browse = work.purpose == Purpose::Browse
        && s.dialog == Dialog::Responses
        && s.responses.page == Page::Library;
    let duplicate = matches!(&work.purpose, Purpose::Duplicate(path)
        if s.responses.capture.file.as_ref() == Some(path))
        && s.dialog == Dialog::Responses
        && s.responses.page == Page::Detail;
    let Ok(Listing {
        mut entries,
        mut index,
        skipped,
    }) = result
    else {
        if browse {
            s.responses.library_error = Some(DIRECTORY_ERROR);
        } else if duplicate {
            s.notify("Could not duplicate this example.");
        }
        return;
    };
    // A writer may have completed after the worker read an entry. Purge
    // acknowledgements also remove their IDs from pending_purge.
    let purged: HashSet<_> = work.purged.iter().chain(&s.ws.pending_purge).collect();
    let removed =
        |path: &Path| work.removed.contains(path) || s.responses.pending_deletes.contains(path);
    if !work.removed.is_empty() || !s.responses.pending_deletes.is_empty() || !purged.is_empty() {
        index.retain(|id, rows| {
            rows.retain(|entry| !removed(&entry.path));
            !rows.is_empty() && !purged.contains(id)
        });
        entries.retain(|entry| !removed(&entry.path) && !purged.contains(&entry.request_id));
    }
    s.examples = index;
    if browse {
        // Read current trash at completion. Undo can happen while indexing.
        let hidden: HashSet<_> =
            s.ws.trash
                .iter()
                .flat_map(|item| item.requests.iter().map(|r| &r.id))
                .collect();
        entries.retain(|entry| !hidden.contains(&entry.request_id));
        s.responses.entries = entries;
        if skipped > 0 {
            s.notify(&format!("Skipped {skipped} unreadable examples."));
        }
    } else if duplicate && s.owns_workspace() {
        match duplicate_example(&s.responses.capture, &entries) {
            Ok(path) => {
                s.record_example("Created");
                refresh_after_save(s, &path, "Example duplicated.");
            }
            Err(_) => s.notify("Could not duplicate this example."),
        }
    }
}

pub fn prepare_export(s: &mut App, ws: model::Workspace, root: Option<String>) {
    let dir = crate::persistence::dir().map(|path| path.join("examples"));
    start_export(s, dir, ws, root);
}

fn start_export(
    s: &mut App,
    dir: Result<PathBuf, String>,
    ws: model::Workspace,
    root: Option<String>,
) {
    let excluded = s.responses.pending_deletes.clone();
    let job = Job::start(move |cancelled| {
        let dir = dir.map_err(io::Error::other)?;
        let mut files = Vec::new();
        let linked =
            export_examples_in(&dir, &ws, root.as_deref(), cancelled, &excluded, &mut files)?;
        let text = model::interchange::postman_with_examples(&ws, root.as_deref(), &linked);
        Ok(Preview {
            text,
            files,
            ids: linked.into_keys().collect(),
        })
    });
    if let Some(base) = s.responses.export.base.take() {
        s.detail = base;
    }
    s.responses.export = Export {
        job: Some(job),
        ..Default::default()
    };
}

fn update_export(s: &mut App) -> bool {
    let export = &mut s.responses.export;
    if export.job.is_none() && export.base.is_none() {
        return false;
    }
    let mut text = None;
    if let Some(job) = &export.job {
        let Some(result) = job.ready() else {
            return false;
        };
        export.job = None;
        if s.dialog != Dialog::Export || !s.include_examples {
            s.responses.cancel_export();
            return true;
        }
        let Ok(preview) = result else {
            s.include_examples = false;
            s.responses.cancel_export();
            s.notify("Could not load examples. Export excludes examples.");
            return true;
        };
        export.files = preview.files;
        export.ids = preview.ids;
        text = Some(preview.text);
    }
    if (!export.removed.is_empty() && export.files.iter().any(|p| export.removed.contains(p)))
        || !export.ids.is_disjoint(&export.purged)
        || s.ws.pending_purge.iter().any(|id| export.ids.contains(id))
    {
        if let Some(base) = export.base.take() {
            s.detail = base;
        }
        s.include_examples = false;
        s.responses.cancel_export();
        s.notify("An example was deleted. Include examples again to reload.");
        return true;
    }
    export.removed.clear();
    export.purged.clear();
    if let Some(text) = text {
        export.base = Some(std::mem::replace(&mut s.detail, text));
        return true;
    }
    false
}

fn update(s: &mut App) -> bool {
    let mut changed = update_export(s);
    if let Some(result) = s.responses.scan.as_ref().and_then(|work| work.job.ready()) {
        let work = s.responses.scan.take().unwrap();
        finish_scan(s, work, result);
        changed = true;
    }
    if let Some(result) = s
        .responses
        .opening
        .as_ref()
        .and_then(|work| work.job.ready())
    {
        let work = s.responses.opening.take().unwrap();
        if s.dialog == Dialog::Responses && s.responses.page == Page::Library {
            match result {
                Ok(cap)
                    if !work.purged.contains(&cap.request_id) && !s.ws.hidden(&cap.request_id) =>
                {
                    s.responses.headers = cap.body.is_empty() || cap.binary;
                    s.responses.capture = cap;
                    s.responses.offset = 0;
                    s.responses.page = Page::Detail;
                }
                failed => {
                    s.responses.entries.retain(|entry| entry.path != work.path);
                    if s.responses.entries.is_empty() {
                        s.dismiss();
                    }
                    if failed.is_err()
                        && let Some(dir) = work.path.parent()
                    {
                        scan(s, dir.to_owned(), Purpose::Index);
                    }
                    s.notify("Could not read this saved example.");
                }
            }
        }
        changed = true;
    }
    changed
}

pub fn poll(s: &mut App, now: f64, tx: &mut Tx) -> bool {
    let changed = update(s);
    if s.responses.scan.is_some() || s.responses.opening.is_some() || s.responses.exporting() {
        tx.wake_at(now + 0.016);
    }
    changed
}

#[cfg(test)]
pub(super) fn settle(s: &mut App) {
    let start = std::time::Instant::now();
    while s.responses.scan.is_some() || s.responses.opening.is_some() || s.responses.exporting() {
        update(s);
        assert!(start.elapsed().as_secs() < 10);
        std::thread::yield_now();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn fixture(dir: &Path, id: &str) -> PathBuf {
        let cap = Capture {
            name: id.into(),
            request_id: id.into(),
            status: "200 OK".into(),
            ext: "txt".into(),
            body: format!("sample-{id}").into_bytes(),
            ..Default::default()
        };
        save_example(dir, id, &cap).unwrap()
    }

    fn completed(s: &App) -> Listing {
        s.responses
            .scan
            .as_ref()
            .unwrap()
            .job
            .rx
            .recv_timeout(Duration::from_secs(10))
            .unwrap()
            .unwrap()
    }

    #[test]
    fn completed_scan_cannot_restore_a_deleted_path_or_acknowledged_purge() {
        let dir = tempfile::tempdir().unwrap();
        let deleted = fixture(dir.path(), "deleted");
        fixture(dir.path(), "purged");
        fixture(dir.path(), "keep");
        let mut s = App::default();
        s.show(Dialog::Responses);
        scan(&mut s, dir.path().into(), Purpose::Browse);
        let listing = completed(&s);
        fs::remove_file(&deleted).unwrap();
        s.responses.entries_removed(&deleted);
        s.responses.purged(&["purged".into()]);
        let work = s.responses.scan.take().unwrap();
        finish_scan(&mut s, work, Ok(listing));
        assert_eq!(s.examples.keys().collect::<Vec<_>>(), ["keep"]);
        assert_eq!(s.responses.entries.len(), 1);
        assert_eq!(s.responses.entries[0].name, "keep");
    }

    #[test]
    fn newer_scan_wins_and_cancelled_browse_only_updates_the_sidebar() {
        let old = tempfile::tempdir().unwrap();
        let new = tempfile::tempdir().unwrap();
        fixture(old.path(), "old");
        fixture(new.path(), "new");
        fs::write(new.path().join("bad.rune-example"), "bad").unwrap();
        let mut s = App::default();
        s.show(Dialog::Responses);
        scan(&mut s, old.path().into(), Purpose::Browse);
        scan(&mut s, new.path().into(), Purpose::Browse);
        s.show(Dialog::Settings);
        s.notify("Keep this notice");
        settle(&mut s);
        assert_eq!(s.examples.keys().collect::<Vec<_>>(), ["new"]);
        assert!(s.responses.entries.is_empty());
        assert_eq!(s.dialog, Dialog::Settings);
        assert_eq!(s.notice, "Keep this notice");

        s.show(Dialog::Responses);
        scan(&mut s, new.path().into(), Purpose::Browse);
        settle(&mut s);
        assert_eq!(s.responses.entries.len(), 1);
        assert!(s.notice.contains("Skipped 1"));
    }

    #[test]
    fn opening_is_scoped_to_the_dialog_and_rechecks_visibility() {
        let dir = tempfile::tempdir().unwrap();
        let path = fixture(dir.path(), "one");
        let mut s = App::default();
        open_example(&mut s, &path);
        s.show(Dialog::Settings);
        settle(&mut s);
        assert_eq!(s.dialog, Dialog::Settings);
        assert!(s.responses.capture.file.is_none());

        open_example(&mut s, &path);
        s.ws.pending_purge.push("one".into());
        settle(&mut s);
        assert!(s.responses.capture.file.is_none());
        assert!(!s.examples.contains_key("one"));
        s.ws.pending_purge.clear();
        open_example(&mut s, &path);
        settle(&mut s);
        assert!(s.responses.page == Page::Detail);
        assert_eq!(s.responses.capture.body, b"sample-one");
        open_example(&mut s, &path);
        s.responses.entries_removed(&path);
        settle(&mut s);
        assert!(s.responses.capture.file.is_none());
    }

    #[test]
    fn library_back_reuses_rows_and_delete_clamps_last_page() {
        assert_eq!(page_bounds(0, 0), (0, 0));
        assert_eq!(page_bounds(50, 51), (50, 51));
        assert_eq!(page_bounds(50, 50), (0, 50));
        let dir = tempfile::tempdir().unwrap();
        let path = fixture(dir.path(), "first");
        let other = fixture(dir.path(), "second");
        let mut s = App::with_test_store(storage::Store::open_dir(dir.path()).unwrap());
        s.show(Dialog::Responses);
        scan(&mut s, dir.path().into(), Purpose::Browse);
        settle(&mut s);
        open(&mut s, path.clone());
        settle(&mut s);
        back_to_library(&mut s);
        assert!(s.responses.scan.is_none());
        assert!(s.responses.page == Page::Library);
        open(&mut s, path.clone());
        settle(&mut s);
        s.responses.page = Page::Delete;
        confirm(&mut s);
        assert!(!path.exists());
        assert!(s.responses.page == Page::Library);
        assert!(s.responses.library_error.is_none());
        assert_eq!(s.responses.entries.len(), 1);
        assert_eq!(s.responses.entries[0].path, other);
        assert!(!s.examples.contains_key("first"));
        fs::remove_file(&other).unwrap();
        open(&mut s, other);
        settle(&mut s);
        assert!(s.examples.is_empty());
        assert!(s.notice.contains("Could not read"));
    }

    #[test]
    fn unreadable_directory_preserves_sidebar_and_export_without_examples() {
        let dir = tempfile::tempdir().unwrap();
        let file = fixture(dir.path(), "kept");
        let mut s = App::default();
        s.show(Dialog::Responses);
        scan(&mut s, dir.path().into(), Purpose::Index);
        settle(&mut s);
        scan(&mut s, file.clone(), Purpose::Browse);
        settle(&mut s);
        assert_eq!(s.responses.library_error, Some(DIRECTORY_ERROR));
        assert!(s.examples.contains_key("kept"));

        s.show(Dialog::Export);
        s.include_examples = true;
        s.detail = "original".into();
        start_export(&mut s, Ok(file), model::Workspace::default(), None);
        settle(&mut s);
        assert!(!s.include_examples);
        assert_eq!(s.detail, "original");
        assert!(s.notice.contains("Could not load"));
    }

    #[test]
    fn export_includes_only_selected_subtree_and_cancels_on_close_or_exclusion() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = App::default();
        s.new_tab();
        for (id, folder) in [("included", "API/Sub"), ("other", "API2")] {
            fixture(dir.path(), id);
            s.ws.requests.push(model::Request {
                id: id.into(),
                folder: folder.into(),
                name: id.into(),
                ..Default::default()
            });
        }
        s.export_collection("API");
        let base = s.detail.clone();
        let load = |s: &mut App| {
            s.include_examples = true;
            let ws = s.ws.clone();
            start_export(s, Ok(dir.path().into()), ws, Some("API".into()));
            assert!(s.responses.exporting());
        };
        load(&mut s);
        settle(&mut s);
        assert!(s.detail.contains("sample-included"));
        assert!(!s.detail.contains("sample-other"));
        load(&mut s);
        s.include_examples = false;
        s.refresh_export();
        settle(&mut s);
        assert_eq!(s.detail, base);
        load(&mut s);
        s.responses.purged(&["included".into()]);
        settle(&mut s);
        assert!(!s.include_examples);
        assert_eq!(s.detail, base);
        assert!(s.notice.contains("deleted"));
        load(&mut s);
        s.show(Dialog::Settings);
        s.detail = "unchanged".into();
        settle(&mut s);
        assert_eq!(s.detail, "unchanged");
    }

    fn export_app() -> App {
        let mut s = App::default();
        s.new_tab();
        s.ws.requests.push(model::Request {
            id: "api".into(),
            folder: "API".into(),
            name: "Request".into(),
            ..Default::default()
        });
        s
    }

    fn load_examples(s: &mut App, dir: &Path) {
        s.include_examples = true;
        start_export(s, Ok(dir.into()), s.ws.clone(), Some("API".into()));
    }

    #[test]
    fn queued_delete_survives_dialog_changes_and_excludes_only_its_file_until_ack() {
        use crate::persistence::{Event, Worker};
        let root = tempfile::tempdir().unwrap();
        let store = storage::Store::open_dir(root.path()).unwrap();
        let dir = root.path().join("examples");
        let deleted = fixture(&dir, "api");
        let other = save_example(
            &dir,
            "other",
            &Capture {
                request_id: "api".into(),
                status: "200 OK".into(),
                body: b"keep-this-body".to_vec(),
                ext: "txt".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let mut s = export_app();
        let (resume, blocked) = mpsc::channel();
        let (sent, received) = mpsc::channel();
        let worker = Worker::start_with_writer(
            store,
            "test",
            &s.ws,
            move |event| match event {
                Event::Saved => blocked.recv_timeout(Duration::from_secs(10)).unwrap(),
                Event::ExampleDeleted(path, ok) => sent.send((path, ok)).unwrap(),
                _ => {}
            },
            |_, _| unreachable!(),
        );
        // The save callback holds the worker ahead of the delete in its FIFO.
        worker.save(&s.ws, vec![], None);
        ask_delete_example(&mut s, &deleted, "api");
        assert!(worker.delete_example(deleted.clone()));
        delete_queued(&mut s, deleted.clone());
        s.dismiss();
        open_example(&mut s, &deleted);
        assert!(s.responses.opening.is_none());
        s.show(Dialog::Responses);
        scan(&mut s, dir.clone(), Purpose::Browse);
        settle(&mut s);
        assert_eq!(s.responses.entries.len(), 1);
        assert_eq!(s.examples["api"][0].path, other);
        s.export_collection("API");
        load_examples(&mut s, &dir);
        settle(&mut s);
        assert!(deleted.exists());
        assert!(!s.detail.contains("sample-api"));
        assert!(s.detail.contains("keep-this-body"));
        resume.send(()).unwrap();
        let (path, ok) = received.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(ok);
        delete_finished(&mut s, &path, ok);
        update(&mut s);
        worker.close();
        assert!(s.responses.pending_deletes.is_empty());
        assert!(!deleted.exists() && other.exists());
        assert!(s.include_examples);
        assert!(!s.detail.contains("sample-api"));
        assert!(s.detail.contains("keep-this-body"));
    }

    #[test]
    fn failed_delete_restores_browse_and_allows_explicit_export_retry() {
        let dir = tempfile::tempdir().unwrap();
        let path = fixture(dir.path(), "api");
        let mut s = export_app();
        delete_queued(&mut s, path.clone());
        s.show(Dialog::Responses);
        scan(&mut s, dir.path().into(), Purpose::Browse);
        settle(&mut s);
        assert!(s.responses.entries.is_empty());
        delete_finished(&mut s, &path, false);
        settle(&mut s);
        assert!(s.notice.contains("Could not delete"));
        assert_eq!(s.responses.entries[0].path, path);
        assert_eq!(s.examples["api"][0].path, path);
        s.export_collection("API");
        load_examples(&mut s, dir.path());
        settle(&mut s);
        assert!(s.detail.contains("sample-api"));
    }

    #[test]
    fn deletion_and_purge_invalidate_only_affected_previews_before_or_after_delivery() {
        let dir = tempfile::tempdir().unwrap();
        let file = fixture(dir.path(), "api");
        let unrelated = fixture(dir.path(), "unrelated");
        let mut s = export_app();
        s.export_collection("API");
        let base = s.detail.clone();
        for delivered in [false, true] {
            for purge in [false, true] {
                load_examples(&mut s, dir.path());
                if delivered {
                    settle(&mut s);
                    s.responses.entries_removed(&unrelated);
                    s.responses.purged(&["unrelated".into()]);
                    update(&mut s);
                    assert!(s.include_examples && s.detail.contains("sample-api"));
                }
                if purge {
                    s.responses.purged(&["api".into()]);
                } else {
                    delete_finished(&mut s, &file, true);
                }
                update(&mut s);
                settle(&mut s);
                assert_eq!(s.detail, base);
                assert!(!s.include_examples);
            }
        }
        s.ws.pending_purge.push("api".into());
        load_examples(&mut s, dir.path());
        s.ws.pending_purge.clear();
        settle(&mut s);
        assert!(!s.detail.contains("sample-api"));
    }

    #[test]
    fn delayed_duplicate_cannot_copy_a_different_example_after_back() {
        let dir = tempfile::tempdir().unwrap();
        let a = fixture(dir.path(), "a");
        let b = fixture(dir.path(), "b");
        let mut s = App::with_test_store(storage::Store::open_dir(dir.path()).unwrap());
        s.show(Dialog::Responses);
        scan(&mut s, dir.path().into(), Purpose::Browse);
        settle(&mut s);
        open(&mut s, a.clone());
        settle(&mut s);
        duplicate_current(&mut s);
        let listing = completed(&s);
        let work = s.responses.scan.take().unwrap();
        back_to_library(&mut s);
        open(&mut s, b.clone());
        settle(&mut s);
        finish_scan(&mut s, work, Ok(listing));
        assert_eq!(s.responses.capture.file, Some(b));
        assert_eq!(list(dir.path()).unwrap().0.len(), 2);
        delete_queued(&mut s, a.clone());
        duplicate_current(&mut s);
        delete_finished(&mut s, &a, false);
        settle(&mut s);
        assert_eq!(s.examples["a"].len(), 1);
        assert_eq!(s.examples["b"].len(), 2);
    }

    #[test]
    fn discarding_workspace_drops_receivers_and_cancels_pending_duplicate() {
        let dir = tempfile::tempdir().unwrap();
        let path = fixture(dir.path(), "before");
        let mut s = App::with_test_store(storage::Store::open_dir(dir.path()).unwrap());
        open_example(&mut s, &path);
        settle(&mut s);
        duplicate_current(&mut s);
        s.dismiss();
        settle(&mut s);
        assert_eq!(list(dir.path()).unwrap().0.len(), 1);
        scan(&mut s, dir.path().into(), Purpose::Index);
        let token = Arc::downgrade(&s.responses.scan.as_ref().unwrap().job._alive);
        s = App::default();
        assert!(token.upgrade().is_none());
        assert!(!update(&mut s));
        assert!(s.examples.is_empty());
    }

    #[test]
    #[ignore = "manual timing probe for large local libraries"]
    fn large_library_timing() {
        let dir = tempfile::tempdir().unwrap();
        let meta = b"[2,\"Demo\",\"Req\",\"200 OK\",\"txt\",false,false,0,0,\"demo-id\"]\n";
        for i in 0..3000 {
            fs::write(dir.path().join(format!("{i}.{EXT}")), meta).unwrap();
        }
        let mut s = App::default();
        s.ws.trash.push(model::Trashed {
            requests: (0..5000).map(|_| model::Request::default()).collect(),
            ..Default::default()
        });
        for trash in [5000, 0] {
            s.show(Dialog::Responses);
            let start = Instant::now();
            scan(&mut s, dir.path().into(), Purpose::Browse);
            let dispatch = start.elapsed();
            let listing = completed(&s);
            let worker = start.elapsed() - dispatch;
            let work = s.responses.scan.take().unwrap();
            let start = Instant::now();
            finish_scan(&mut s, work, Ok(listing));
            let apply = start.elapsed();
            assert_eq!(s.responses.entries.len(), 3000);
            eprintln!(
                "3000 files, {trash} trashed: dispatch {dispatch:?}, worker wait {worker:?}, apply {apply:?}"
            );
            s.ws.trash.clear();
        }
    }
}
