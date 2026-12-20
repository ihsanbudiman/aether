//! Native collection runner.
//!
//! The panel only ever sends on the explicit Run/Rerun press. A run is a
//! snapshot taken on the UI thread (resolved auth and
//! `vars_for` per request, merged with one dataset row at a time) executed
//! sequentially on a worker thread through `transport::Client::send`.
//! Results flow back over a channel and are applied by [`poll`], which the
//! app calls from its main poll with `Tx::wake_at` while a run is live.
//! Assertions are deliberately plain data: an optional expected status
//! (blank means any 2xx) and an optional body-contains substring. There is
//! no external script execution and no network activity besides the
//! requests the user explicitly runs.

use crate::{
    State,
    dialogs::{primary, secondary},
    fields, navigation,
    ui::*,
};
use model::{Request, Workspace};
use rune::Tx;
use rune_kit::{Placement, Select, SelectAppearance, SelectOption};
use std::{
    collections::{BTreeMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};

const MAX_ITERATIONS: usize = 20;
const MAX_DELAY_MS: u64 = 10_000;
const MAX_DATASET_ROWS: usize = 200;
const MAX_DATASET_KEYS: usize = 100;
const MAX_DATASET_BYTES: usize = 512 * 1024;
const MAX_JOBS: usize = 500;
const POLL_SECONDS: f64 = 0.05;

#[derive(Default)]
pub struct Runner {
    /// Selected collection/folder. Empty means every saved request.
    pub(crate) target: String,
    /// Request ids enabled for the next run.
    pub(crate) enabled: HashSet<String>,
    pub(crate) iterations_text: String,
    pub(crate) delay_text: String,
    pub(crate) expected_text: String,
    pub(crate) body_contains_text: String,
    pub(crate) dataset_text: String,
    load: Option<mpsc::Receiver<Result<Option<String>, String>>>,
    save: Option<mpsc::Receiver<Option<&'static str>>>,
    pub(crate) results: Vec<ResultRow>,
    pub(crate) running: bool,
    pub(crate) total: usize,
    pub(crate) error: String,
    pub(crate) current_label: String,
    generation: u64,
    cancel_flag: Arc<AtomicBool>,
    rx: Option<mpsc::Receiver<Event>>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub(crate) struct ResultRow {
    pub(crate) method: String,
    pub(crate) name: String,
    pub(crate) folder: String,
    pub(crate) status: Option<u16>,
    pub(crate) elapsed_ms: u64,
    pub(crate) bytes: usize,
    pub(crate) pass: bool,
    pub(crate) detail: String,
    pub(crate) iteration: usize,
    pub(crate) iterations: usize,
    pub(crate) dataset: usize,
    pub(crate) datasets: usize,
}

struct Candidate<'a> {
    request: &'a Request,
    /// The active tab's unsaved draft (never written to the workspace).
    unsaved: bool,
    /// A tab with this id has unsaved edits; only the saved copy runs.
    draft_dirty: bool,
}

struct Prepared {
    scripts: model::automation::Collection,
    credential: Option<crate::oauth::Binding>,
    request: Request,
    vars: Arc<BTreeMap<String, String>>,
}

struct Job {
    item: Arc<Prepared>,
    row: Arc<BTreeMap<String, String>>,
    label: String,
    iteration: usize,
    iterations: usize,
    dataset: usize,
    datasets: usize,
}

struct Plan {
    jobs: Vec<Job>,
    expected_status: Option<u16>,
    body_contains: String,
    delay_ms: u64,
    timeout_secs: u64,
}

pub(crate) enum Event {
    Credential {
        generation: u64,
        binding: crate::oauth::Binding,
        reply: mpsc::Sender<Result<String, String>>,
    },
    Started {
        generation: u64,
        label: String,
    },
    Result {
        generation: u64,
        row: ResultRow,
    },
    Done {
        generation: u64,
    },
}

impl Event {
    fn generation(&self) -> u64 {
        match self {
            Event::Credential { generation, .. }
            | Event::Started { generation, .. }
            | Event::Result { generation, .. }
            | Event::Done { generation } => *generation,
        }
    }
}

/// Opens the runner for `path`: a folder path, a request id, or empty for
/// the active tab's folder. A live run keeps its original scope.
pub fn open(s: &mut State, path: &str) {
    s.dismiss();
    s.runner_tab = true;
    s.runner_view = true;
    if s.runner.running {
        return;
    }
    let previous = s.runner.target.clone();
    let (target, only) = resolve_open_target(s, path);
    cancel_live(&mut s.runner);
    let changed = target != previous;
    if changed {
        s.runner.results.clear();
        s.runner.total = 0;
    }
    s.runner.target = target.clone();
    if let Some(id) = only {
        s.runner.enabled = HashSet::from([id]);
    } else if changed || s.runner.enabled.is_empty() {
        s.runner.enabled = candidates_for(s, &target)
            .iter()
            .map(|candidate| candidate.request.id.clone())
            .collect();
    }
    if s.runner.iterations_text.trim().is_empty() {
        s.runner.iterations_text = "1".into();
    }
    if s.runner.delay_text.trim().is_empty() {
        s.runner.delay_text = "0".into();
    }
    s.runner.error.clear();
}

/// Cancels any live run and drops its channel. Settings, selection and
/// finished results are kept so reopening the runner shows the last run.
pub fn dismiss(runner: &mut Runner) {
    cancel_live(runner);
}

/// Escape on the runner page asks the live worker to stop.
pub fn cancel(s: &mut State) {
    s.runner.cancel_flag.store(true, Ordering::SeqCst);
}

fn cancel_live(runner: &mut Runner) {
    // The worker holds a clone of the old flag, so replacing it here means
    // a fresh run can never resurrect a winding-down worker.
    runner.cancel_flag.store(true, Ordering::SeqCst);
    runner.cancel_flag = Arc::new(AtomicBool::new(false));
    runner.generation = runner.generation.wrapping_add(1);
    runner.running = false;
    runner.rx = None;
    runner.load = None;
    runner.current_label.clear();
}

/// Applies worker events. Returns true when anything visible changed.
pub fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let mut changed = drain_events(s);
    if let Some(rx) = &s.runner.load {
        match rx.try_recv() {
            Err(mpsc::TryRecvError::Empty) => (),
            result => {
                s.runner.load = None;
                changed = true;
                match result {
                    Ok(Ok(Some(text))) => {
                        s.runner.dataset_text = text;
                        s.fields.clear();
                    }
                    Ok(Ok(None)) => (),
                    Ok(Err(e)) => s.notify(&e),
                    Err(_) => s.notify("Dataset loader stopped."),
                }
            }
        }
    }
    if let Some(rx) = &s.runner.save {
        match rx.try_recv() {
            Err(mpsc::TryRecvError::Empty) => (),
            result => {
                s.runner.save = None;
                changed = true;
                if let Some(message) = result.unwrap_or(Some("Report writer stopped.")) {
                    s.notify(message);
                }
            }
        }
    }
    if s.runner.running || s.runner.load.is_some() || s.runner.save.is_some() {
        tx.wake_at(now + POLL_SECONDS);
    }
    if changed {
        tx.instant();
    }
    changed
}

pub(crate) fn drain_events(s: &mut State) -> bool {
    let mut changed = false;
    loop {
        let received = match s.runner.rx.as_ref() {
            None => break,
            Some(rx) => rx.try_recv(),
        };
        match received {
            Ok(event) => {
                if event.generation() != s.runner.generation {
                    continue;
                }
                changed = true;
                match event {
                    Event::Credential { binding, reply, .. } => {
                        let waiter =
                            crate::oauth::Waiter::Runner(s.runner.cancel_flag.clone(), reply);
                        crate::oauth::ensure(s, binding, waiter);
                    }
                    Event::Started { label, .. } => s.runner.current_label = label,
                    Event::Result { row, .. } => s.runner.results.push(row),
                    Event::Done { .. } => {
                        s.runner.running = false;
                        s.runner.rx = None;
                        s.runner.current_label.clear();
                    }
                }
            }
            Err(mpsc::TryRecvError::Empty) => break,
            Err(mpsc::TryRecvError::Disconnected) => {
                if s.runner.running {
                    s.runner.running = false;
                    s.runner.rx = None;
                    s.runner.current_label.clear();
                    changed = true;
                }
                break;
            }
        }
    }
    changed
}

fn resolve_open_target(s: &State, path: &str) -> (String, Option<String>) {
    let path = path.trim();
    if let Some(request) = s.ws.requests.iter().find(|request| request.id == path) {
        return (request.folder.clone(), Some(request.id.clone()));
    }
    if let Some(tab) = s.tabs.get(s.active)
        && tab.request.id == path
    {
        return (tab.request.folder.clone(), Some(tab.request.id.clone()));
    }
    if !path.is_empty() {
        return (path.to_owned(), None);
    }
    if let Some(tab) = s.tabs.get(s.active)
        && !tab.request.folder.trim().is_empty()
    {
        return (tab.request.folder.clone(), None);
    }
    if let Some(folder) = navigation::all_folders(s).into_iter().next() {
        return (folder, None);
    }
    match s.ws.requests.first() {
        Some(request) => (request.folder.clone(), None),
        None => (String::new(), None),
    }
}

fn in_scope(folder: &str, target: &str) -> bool {
    target.is_empty()
        || folder == target
        || folder
            .strip_prefix(target)
            .is_some_and(|tail| tail.starts_with('/'))
}

pub(crate) fn requests_in_scope<'a>(ws: &'a Workspace, target: &str) -> Vec<&'a Request> {
    ws.requests
        .iter()
        .filter(|request| request.protocol.is_none() && in_scope(&request.folder, target))
        .collect()
}

fn candidates_for<'a>(s: &'a State, target: &str) -> Vec<Candidate<'a>> {
    let mut out: Vec<Candidate> = requests_in_scope(&s.ws, target)
        .into_iter()
        .map(|request| Candidate {
            request,
            unsaved: false,
            draft_dirty: s
                .tabs
                .iter()
                .any(|tab| tab.request.id == request.id && tab.dirty),
        })
        .collect();
    if let Some(tab) = s.tabs.get(s.active)
        && tab.grpc.is_none()
        && tab.request.revision == 0
        && tab.request.protocol.is_none()
        && !s.ws.requests.iter().any(|saved| saved.id == tab.request.id)
        && in_scope(&tab.request.folder, target)
    {
        out.push(Candidate {
            request: &tab.request,
            unsaved: true,
            draft_dirty: tab.dirty,
        });
    }
    out
}

fn folder_options(s: &State) -> impl Iterator<Item = SelectOption> {
    let mut folders = navigation::all_folders(s);
    if !s.runner.target.is_empty() && !folders.contains(&s.runner.target) {
        folders.push(s.runner.target.clone());
    }
    let options = folders.into_iter().map(|folder| {
        // Keep sibling names visible when a long shared path is truncated.
        let label = match folder.rsplit_once('/') {
            Some((parent, name)) => format!("{name}  ·  {parent}"),
            None => folder.clone(),
        };
        SelectOption::new(folder, label)
    });
    std::iter::once(SelectOption::new("", "All requests")).chain(options)
}

fn select_folder(s: &mut State, target: String) {
    if s.runner.running || target == s.runner.target {
        return;
    }
    let enabled = candidates_for(s, &target)
        .iter()
        .map(|candidate| candidate.request.id.clone())
        .collect();
    s.runner.target = target;
    s.runner.enabled = enabled;
    s.runner.results.clear();
    s.runner.total = 0;
    s.runner.error.clear();
    s.runner.current_label.clear();
}

fn toggle_request(s: &mut State, id: &str) {
    if s.runner.running {
        return;
    }
    if !s.runner.enabled.remove(id) {
        s.runner.enabled.insert(id.to_owned());
    }
}

fn request_name(request: &Request, suffix: &str) -> String {
    let name = request.name.trim();
    let name = if name.is_empty() { "Untitled" } else { name };
    format!("{name}{suffix}")
}

fn method_of(request: &Request) -> String {
    let method = request.method.trim();
    if method.is_empty() {
        "GET".into()
    } else {
        method.to_owned()
    }
}

fn method_label(method: &str) -> El {
    mono(method, 11., method_color(method))
        .max_w(58.)
        .truncate()
        .help_when_truncated(method)
}

pub(crate) fn parse_dataset(text: &str) -> Result<Vec<BTreeMap<String, String>>, String> {
    if text.len() > MAX_DATASET_BYTES {
        return Err("Dataset is larger than 512 KiB.".into());
    }
    let text = text.trim_start_matches('\u{feff}');
    if text.trim().is_empty() {
        return Ok(vec![BTreeMap::new()]);
    }
    if !text.trim_start().starts_with(['[', '{']) {
        return model::csv::dataset(text, MAX_DATASET_BYTES, MAX_DATASET_ROWS, MAX_DATASET_KEYS);
    }
    let rows = model::dataset::json_rows(text, MAX_DATASET_ROWS, true)?;
    if rows.is_empty() {
        return Err("Dataset array is empty. Leave it blank to run once.".into());
    }
    rows.into_iter()
        .enumerate()
        .map(|(index, row)| object_row(row, index + 1))
        .collect()
}

fn object_row(
    object: serde_json::Map<String, serde_json::Value>,
    row: usize,
) -> Result<BTreeMap<String, String>, String> {
    if object.len() > MAX_DATASET_KEYS {
        return Err(format!("Dataset row {row} has too many keys."));
    }
    let mut out = BTreeMap::new();
    for (key, value) in object {
        // Null leaves any environment value in place instead of erasing it.
        if value.is_null() {
            continue;
        }
        let text = match value {
            serde_json::Value::String(text) => text,
            other => serde_json::to_string(&other)
                .map_err(|_| format!("Dataset row {row} could not be encoded."))?,
        };
        if text.len() > 16 * 1024 {
            return Err(format!("Dataset row {row} has a value larger than 16 KiB."));
        }
        out.insert(key, text);
    }
    Ok(out)
}

pub(crate) fn parse_iterations(text: &str) -> Result<usize, String> {
    match text.trim().parse::<usize>() {
        Ok(value @ 1..=MAX_ITERATIONS) => Ok(value),
        _ => Err(format!(
            "Iterations must be a number from 1 to {MAX_ITERATIONS}."
        )),
    }
}

pub(crate) fn parse_delay_ms(text: &str) -> Result<u64, String> {
    match text.trim().parse::<u64>() {
        Ok(value) if value <= MAX_DELAY_MS => Ok(value),
        _ => Err(format!(
            "Delay must be a number from 0 to {MAX_DELAY_MS} milliseconds."
        )),
    }
}

pub(crate) fn parse_expected_status(text: &str) -> Result<Option<u16>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    match text.parse::<u16>() {
        Ok(value @ 100..=599) => Ok(Some(value)),
        _ => Err("Expected status must be blank (any 2xx) or a code from 100 to 599.".into()),
    }
}

// Repeated steps share immutable snapshots. Merge variables only for the
// step being sent, so a large request body is held once across the batch.
fn expand_jobs(
    prepared: Vec<Prepared>,
    rows: Vec<BTreeMap<String, String>>,
    iterations: usize,
) -> Vec<Job> {
    let prepared: Vec<_> = prepared.into_iter().map(Arc::new).collect();
    let rows: Vec<_> = rows.into_iter().map(Arc::new).collect();
    let mut jobs = Vec::new();
    for iteration in 1..=iterations {
        for (index, row) in rows.iter().enumerate() {
            for item in &prepared {
                jobs.push(Job {
                    item: Arc::clone(item),
                    row: Arc::clone(row),
                    label: format!(
                        "{} {} · iter {}/{} · data {}/{}",
                        method_of(&item.request),
                        request_name(&item.request, ""),
                        iteration,
                        iterations,
                        index + 1,
                        rows.len(),
                    ),
                    iteration,
                    iterations,
                    dataset: index + 1,
                    datasets: rows.len(),
                });
            }
        }
    }
    jobs
}

impl Job {
    fn variables(&self) -> BTreeMap<String, String> {
        let mut vars = (*self.item.vars).clone();
        vars.extend((*self.row).clone());
        vars
    }
}

fn short(text: &str) -> String {
    let mut out: String = text.chars().take(240).collect();
    if text.chars().count() > 240 {
        out.push('\u{2026}');
    }
    out
}

fn evaluate(
    job: &Job,
    result: Result<transport::Response, String>,
    expected_status: Option<u16>,
    body_contains: &str,
) -> ResultRow {
    let base = ResultRow {
        method: method_of(&job.item.request),
        name: request_name(&job.item.request, ""),
        folder: job.item.request.folder.clone(),
        status: None,
        elapsed_ms: 0,
        bytes: 0,
        pass: false,
        detail: String::new(),
        iteration: job.iteration,
        iterations: job.iterations,
        dataset: job.dataset,
        datasets: job.datasets,
    };
    match result {
        Ok(response) => {
            let status = response.status;
            let mut failures = Vec::new();
            match expected_status {
                Some(expected) if status != expected => {
                    failures.push(format!("status {status}, expected {expected}"));
                }
                None if !(200..300).contains(&status) => {
                    failures.push(format!("status {status}, expected 2xx"));
                }
                _ => {}
            }
            if !body_contains.is_empty() {
                if response.binary {
                    failures.push("body is binary, expected text".into());
                } else if !response.raw.contains(body_contains) {
                    failures.push(if response.truncated {
                        "expected text not found in the truncated preview".into()
                    } else {
                        "body does not contain the expected text".into()
                    });
                }
            }
            ResultRow {
                status: Some(status),
                elapsed_ms: response.elapsed_ms,
                bytes: response.bytes,
                pass: failures.is_empty(),
                detail: short(&failures.join("; ")),
                ..base
            }
        }
        Err(error) => ResultRow {
            detail: short(&error),
            ..base
        },
    }
}

fn format_elapsed(elapsed_ms: u64) -> String {
    fmt_ms(elapsed_ms)
}

fn format_bytes(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024. * 1024.))
    }
}

pub(crate) fn format_report(
    target: &str,
    total: usize,
    running: bool,
    results: &[ResultRow],
) -> String {
    let passed = results.iter().filter(|row| row.pass).count();
    let failed = results.len() - passed;
    let scope = if target.is_empty() {
        "All requests"
    } else {
        target
    };
    let mut out = format!(
        "Collection run: {scope}\n{passed} passed, {failed} failed, {} of {total} completed{}\n",
        results.len(),
        if running { ", still running" } else { "" },
    );
    if results.is_empty() {
        out.push_str("No results yet.\n");
        return out.trim_end().to_owned();
    }
    for row in results {
        let status = row
            .status
            .map(|status| status.to_string())
            .unwrap_or_else(|| "error".into());
        let mut parts = vec![format!(
            "- {} {} {}",
            if row.pass { "PASS" } else { "FAIL" },
            row.method,
            row.name
        )];
        if !row.folder.is_empty() {
            parts.push(row.folder.clone());
        }
        parts.push(status);
        parts.push(format_elapsed(row.elapsed_ms));
        parts.push(format_bytes(row.bytes));
        parts.push(format!("iter {}/{}", row.iteration, row.iterations));
        parts.push(format!("data {}/{}", row.dataset, row.datasets));
        if !row.detail.is_empty() {
            parts.push(row.detail.clone());
        }
        out.push_str(&parts.join(" · "));
        out.push('\n');
    }
    out.trim_end().to_owned()
}

fn report(runner: &Runner) -> String {
    format_report(
        &runner.target,
        runner.total,
        runner.running,
        &runner.results,
    )
}

fn sleep_ms(ms: u64, cancel: &AtomicBool) -> bool {
    let mut remaining = ms;
    while remaining > 0 {
        if cancel.load(Ordering::SeqCst) {
            return false;
        }
        let slice = remaining.min(10);
        std::thread::sleep(Duration::from_millis(slice));
        remaining -= slice;
    }
    !cancel.load(Ordering::SeqCst)
}

fn run_plan<F>(
    plan: &Plan,
    generation: u64,
    cancel: &AtomicBool,
    mut send_one: F,
    events: &mpsc::Sender<Event>,
) where
    F: FnMut(&Job) -> Result<(transport::Response, Option<String>), String>,
{
    for (index, job) in plan.jobs.iter().enumerate() {
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        if index > 0 && plan.delay_ms > 0 && !sleep_ms(plan.delay_ms, cancel) {
            break;
        }
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        let _ = events.send(Event::Started {
            generation,
            label: job.label.clone(),
        });
        let (result, script_error) = match send_one(job) {
            Ok((response, error)) => (Ok(response), error),
            Err(error) => (Err(error), None),
        };
        let mut row = evaluate(job, result, plan.expected_status, &plan.body_contains);
        if let Some(error) = script_error {
            row.pass = false;
            if !row.detail.is_empty() {
                row.detail.push_str("; ");
            }
            row.detail.push_str(&error);
        }
        let _ = events.send(Event::Result { generation, row });
        if cancel.load(Ordering::SeqCst) {
            break;
        }
    }
    let _ = events.send(Event::Done { generation });
}

fn send_real(
    client: &transport::Client,
    request: &Request,
    vars: &BTreeMap<String, String>,
    timeout_secs: u64,
    cancel: &AtomicBool,
) -> Result<transport::Response, String> {
    if cancel.load(Ordering::SeqCst) {
        return Err("Request cancelled.".into());
    }
    let (done_tx, done_rx) = mpsc::channel();
    let handle = client.send(request.clone(), vars.clone(), timeout_secs, move |result| {
        let _ = done_tx.send(result);
    });
    loop {
        match done_rx.recv_timeout(Duration::from_millis(20)) {
            Ok(result) => return result,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if cancel.load(Ordering::SeqCst) {
                    handle.cancel();
                    return match done_rx.recv_timeout(Duration::from_secs(2)) {
                        Ok(result) => result,
                        Err(_) => Err("Request cancelled.".into()),
                    };
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(if cancel.load(Ordering::SeqCst) {
                    "Request cancelled.".into()
                } else {
                    "HTTP transfer failed.".into()
                });
            }
        }
    }
}

fn run_worker(
    client: transport::Client,
    plan: Plan,
    generation: u64,
    cancel: Arc<AtomicBool>,
    events: mpsc::Sender<Event>,
) {
    let mut scope = (0, 0);
    let mut carry = BTreeMap::<String, String>::new();
    let timeout_secs = plan.timeout_secs;
    let flag = cancel.clone();
    let credentials = events.clone();
    run_plan(
        &plan,
        generation,
        &cancel,
        move |job| {
            if scope != (job.iteration, job.dataset) {
                carry.clear();
                scope = (job.iteration, job.dataset);
            }
            let item = &job.item;
            let mut vars = job.variables();
            let mut baseline = None;
            if let Some(binding) = &item.credential
                && !job.row.contains_key(&binding.name)
                && !carry.contains_key(&binding.name)
            {
                let (reply, rx) = mpsc::channel();
                credentials
                    .send(Event::Credential {
                        generation,
                        binding: binding.clone(),
                        reply,
                    })
                    .map_err(|_| "Run cancelled.")?;
                let access = loop {
                    if flag.load(Ordering::SeqCst) {
                        return Err("Run cancelled.".into());
                    }
                    match rx.recv_timeout(Duration::from_millis(25)) {
                        Ok(result) => break result?,
                        Err(mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(_) => return Err("Run cancelled.".into()),
                    }
                };
                vars.insert(binding.name.clone(), access.clone());
                baseline = Some((&binding.name, access));
            }
            vars.extend(carry.clone());
            item.scripts.before(&item.request.pre_script, &mut vars)?;
            let resp = send_real(&client, &item.request, &vars, timeout_secs, &flag)?;
            if let Err(error) = item.scripts.after(
                &item.request.post_script,
                resp.status,
                resp.elapsed_ms,
                (!resp.binary && !resp.truncated).then_some(resp.raw.as_str()),
                &mut vars,
            ) {
                return Ok((resp, Some(error)));
            }
            for (k, v) in vars {
                let initial = baseline
                    .as_ref()
                    .filter(|(name, _)| **name == k)
                    .map(|(_, value)| value)
                    .or_else(|| job.row.get(&k))
                    .or_else(|| item.vars.get(&k));
                if initial != Some(&v) {
                    carry.insert(k, v);
                } else {
                    carry.remove(&k);
                }
            }
            Ok((resp, None))
        },
        &events,
    );
}

pub(crate) fn start_run(s: &mut State) {
    start_checked(s, false);
}

pub(crate) fn run_confirmed(s: &mut State) {
    start_checked(s, true);
}

fn start_checked(s: &mut State, confirmed: bool) {
    if s.runner.running {
        return;
    }
    if s.runner.load.is_some() {
        return s.notify("Wait for the dataset loader.");
    }
    let rows = match parse_dataset(&s.runner.dataset_text) {
        Ok(rows) => rows,
        Err(error) => {
            s.runner.error = error;
            return;
        }
    };
    let iterations = match parse_iterations(&s.runner.iterations_text) {
        Ok(value) => value,
        Err(error) => {
            s.runner.error = error;
            return;
        }
    };
    let delay_ms = match parse_delay_ms(&s.runner.delay_text) {
        Ok(value) => value,
        Err(error) => {
            s.runner.error = error;
            return;
        }
    };
    let expected_status = match parse_expected_status(&s.runner.expected_text) {
        Ok(value) => value,
        Err(error) => {
            s.runner.error = error;
            return;
        }
    };
    let selected: Vec<(Request, bool)> = candidates_for(s, &s.runner.target)
        .into_iter()
        .filter(|candidate| s.runner.enabled.contains(&candidate.request.id))
        .map(|candidate| (candidate.request.clone(), candidate.unsaved))
        .collect();
    if selected.is_empty() {
        s.runner.error = "Select at least one request to run.".into();
        return;
    }
    let targets: Vec<&Request> = selected.iter().map(|(request, _)| request).collect();
    if !s.allow_team_send(&targets) {
        return;
    }
    if selected.iter().any(|(_, unsaved)| *unsaved) && !crate::editor::valid_graphql(s.tab()) {
        s.runner.error = "Fix GraphQL variables before running.".into();
        return;
    }
    let planned = iterations
        .saturating_mul(rows.len())
        .saturating_mul(selected.len());
    if planned > MAX_JOBS {
        s.runner.error = format!(
            "This run has {planned} requests; the limit is {MAX_JOBS}. Reduce iterations, dataset rows or selection."
        );
        return;
    }
    if !confirmed
        && s.production()
        && selected
            .iter()
            .any(|(request, _)| crate::state::mutating(&method_of(request)))
    {
        s.show(crate::Dialog::ProductionRun(planned));
        return;
    }
    // Workspace defaults and environment are common. Only the root collection
    // changes the variable scope for requests in this snapshot.
    let ws = &s.ws;
    let mut scopes = BTreeMap::new();
    let mut prepared = Vec::with_capacity(selected.len());
    for (saved_request, _) in selected {
        let mut request = saved_request;
        ws.resolve_auth(&mut request);
        request.method = method_of(&request);
        request.url = request.url.trim().to_owned();
        let root = request
            .folder
            .split('/')
            .next()
            .unwrap_or_default()
            .to_owned();
        let vars = scopes
            .entry(root.clone())
            .or_insert_with(|| Arc::new(ws.vars_for(&root)));
        prepared.push(Prepared {
            scripts: ws.scripts(&request.folder),
            credential: crate::oauth::Binding::resolve(s, &request),
            request,
            vars: Arc::clone(vars),
        });
    }
    if s.network.is_none() {
        s.network = transport::Client::new().ok();
    }
    let Some(client) = s.network.clone() else {
        s.runner.error = "Could not initialize the session.".into();
        return;
    };
    let jobs = expand_jobs(prepared, rows, iterations);
    let timeout_secs = if ws.timeout == 0 { 30 } else { ws.timeout };
    let plan = Plan {
        jobs,
        expected_status,
        body_contains: s.runner.body_contains_text.clone(),
        delay_ms,
        timeout_secs,
    };
    let (event_tx, event_rx) = mpsc::channel();
    let flag = Arc::new(AtomicBool::new(false));
    s.runner.generation = s.runner.generation.wrapping_add(1);
    let generation = s.runner.generation;
    s.runner.cancel_flag = flag.clone();
    s.runner.rx = Some(event_rx);
    s.runner.results.clear();
    s.runner.total = plan.jobs.len();
    s.runner.current_label = plan
        .jobs
        .first()
        .map_or_else(String::new, |job| job.label.clone());
    s.runner.error.clear();
    s.runner.running = true;
    let spawned = std::thread::Builder::new()
        .name("collection-runner".into())
        .spawn(move || run_worker(client, plan, generation, flag, event_tx));
    if spawned.is_err() {
        s.runner.running = false;
        s.runner.rx = None;
        s.runner.current_label.clear();
        s.runner.error = "Could not start the collection runner.".into();
    }
}

fn press(control: El, name: &str, f: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    control
        .role("button")
        .label(name)
        .press_on_return()
        .focusable(true)
        .on_press(move |s: &mut State, tx: &mut Tx| {
            tx.instant();
            f(s, tx);
        })
}

fn boxed_scroll(key: &str, height: f32, content: El) -> El {
    col()
        .key(key.to_owned())
        .h(height)
        .w_full()
        .px(6.)
        .py(4.)
        .radius(6.)
        .fill(rgb(WELL))
        .border(1., rgb(EDGE))
        .clip_rounded(6.)
        .scroll(Default::default())
        .child(content)
}

fn text_field(
    s: &State,
    key: &str,
    name: &str,
    value: &str,
    placeholder: &str,
    change: impl Fn(&mut State, String) + 'static,
) -> El {
    let mut input = fields::input(s, key, value, placeholder, change);
    if key == "runner-iterations" {
        input = input.autofocus();
    }
    col()
        .grow(1.)
        .min_w(0.)
        .gap(3.)
        .child(caption(name, 12., 510., SOFT))
        .child(
            row()
                .h(28.)
                .px(9.)
                .radius(6.)
                .fill(rgb(WELL))
                .border(1., rgb(FIELD_EDGE))
                .clip_rounded(6.)
                .child(input),
        )
}

fn request_row(s: &State, candidate: &Candidate) -> El {
    let request = candidate.request;
    let enabled = s.runner.enabled.contains(&request.id);
    let suffix = if candidate.unsaved {
        " (unsaved draft)"
    } else if candidate.draft_dirty {
        " (draft edits not run)"
    } else {
        ""
    };
    let name = request_name(request, suffix);
    let folder = request
        .folder
        .strip_prefix(&s.runner.target)
        .unwrap_or(&request.folder)
        .trim_start_matches('/');
    let mut mark = row()
        .size(14., 14.)
        .center()
        .radius(4.)
        .border(1., rgb(FIELD_EDGE));
    if enabled {
        mark = mark
            .fill(rgb(CHECKED))
            .child(icon("check", 11., ON_PRIMARY));
    }
    let id = request.id.clone();
    let label_text = format!("Run {name}");
    line(8.)
        .h(26.)
        .px(6.)
        .radius(5.)
        .key(format!("runner-request-{}", request.id))
        .role("checkbox")
        .checked(enabled)
        .focusable(true)
        .press_on_return()
        .label(label_text.clone())
        .hover_fill(rgb(HOVER))
        .children([
            mark,
            method_label(&method_of(request)),
            label(&name, 13., if enabled { INK } else { MUT })
                .grow(1.)
                .min_w(0.)
                .truncate()
                .help_when_truncated(&name),
        ])
        .children((!folder.is_empty()).then(|| {
            label(folder, 11., DIM)
                .max_w(110.)
                .truncate_head()
                .help(&request.folder)
        }))
        .on_press(move |s: &mut State, tx: &mut Tx| {
            tx.instant();
            toggle_request(s, &id);
        })
}

fn result_row(index: usize, row: &ResultRow) -> El {
    let status = row
        .status
        .map(|status| status.to_string())
        .unwrap_or_else(|| "error".into());
    let color = if row.pass { GREEN } else { WARNING };
    let details = format!(
        "{} · {} · iter {}/{} · data {}/{} · {}",
        format_elapsed(row.elapsed_ms),
        format_bytes(row.bytes),
        row.iteration,
        row.iterations,
        row.dataset,
        row.datasets,
        row.folder
    );
    col()
        .gap(1.)
        .key(format!("runner-result-{index}"))
        .children([
            line(8.).children([
                caption(if row.pass { "PASS" } else { "FAIL" }, 11., 600., color).w(34.),
                method_label(&row.method),
                label(&row.name, 13., INK)
                    .grow(1.)
                    .min_w(0.)
                    .truncate()
                    .help_when_truncated(&row.name),
                mono(&status, 12., color),
            ]),
            label(&details, 11., MUT)
                .truncate()
                .help_when_truncated(&details),
        ])
        .children((!row.detail.is_empty()).then(|| {
            label(&row.detail, 11., WARNING)
                .truncate()
                .help_when_truncated(&row.detail)
        }))
}

fn folder_picker(s: &State, overlays: &mut Vec<El>) -> El {
    const KEY: &str = "runner-folder";
    let open = s.fields.menu == Some(KEY);
    Select::options(KEY, folder_options(s))
        .label("Collection / folder")
        .current(Some(&s.runner.target))
        .help(&s.runner.target)
        .appearance(SelectAppearance::Field)
        .fill()
        .placement(Placement::BottomStart)
        .match_trigger_width()
        .disabled(s.runner.running)
        .open(open)
        .on_toggle(move |s: &mut State| s.fields.menu = (!open).then_some(KEY))
        .on_close(|s: &mut State| s.fields.menu = None)
        .on_choose(|s: &mut State, folder, tx| {
            tx.instant();
            s.fields.menu = None;
            select_folder(s, folder.to_owned());
        })
        .build(crate::ui::neutral_kit(), overlays)
}

fn load_dataset(s: &mut State) {
    if s.runner.load.is_some() || s.runner.running {
        return;
    }
    let (tx, rx) = mpsc::channel();
    s.runner.load = Some(rx);
    std::thread::spawn(move || {
        let _ = tx.send(read_dataset());
    });
}
fn read_dataset() -> Result<Option<String>, String> {
    use std::io::Read;
    let Some(path) = crate::transfer::choose_path(None)? else {
        return Ok(None);
    };
    let mut text = String::new();
    if !path.is_file()
        || std::fs::File::open(path)
            .and_then(|f| {
                f.take(MAX_DATASET_BYTES as u64 + 1)
                    .read_to_string(&mut text)
            })
            .is_err()
    {
        return Err("Choose a readable UTF-8 JSON or CSV file.".into());
    }
    parse_dataset(&text)?;
    Ok(Some(text))
}

fn save_report(s: &mut State) {
    if s.runner.save.is_some() {
        return;
    }
    let results = s.runner.results.clone();
    let (tx, rx) = mpsc::channel();
    s.runner.save = Some(rx);
    std::thread::spawn(move || {
        let message = match crate::transfer::choose_path(Some("run.json")) {
            Ok(Some(path)) => Some(
                write_report(&path, &results)
                    .err()
                    .unwrap_or("Report saved."),
            ),
            Ok(None) => None,
            Err(error) => Some(error),
        };
        let _ = tx.send(message);
    });
}

fn write_report(path: &std::path::Path, results: &[ResultRow]) -> Result<(), &'static str> {
    use std::io::{BufWriter, Write};
    let file = crate::transfer::create_export(path).map_err(|_| "Choose an unused filename.")?;
    let mut writer = BufWriter::new(file);
    serde_json::to_writer_pretty(&mut writer, results).map_err(|_| "Could not save report.")?;
    writer.flush().map_err(|_| "Could not save report.")
}

fn section_title(title: &str) -> El {
    caption(title, 12., 510., SOFT)
}

/// The runner as a workspace page: setup on the left, results filling the
/// rest, and the run controls in the heading where Send lives elsewhere.
pub fn page(s: &State, overlays: &mut Vec<El>) -> El {
    let runner = &s.runner;
    let candidates = candidates_for(s, &runner.target);
    let enabled_count = candidates
        .iter()
        .filter(|candidate| runner.enabled.contains(&candidate.request.id))
        .count();
    let passed = runner.results.iter().filter(|row| row.pass).count();
    let failed = runner.results.len() - passed;

    let run_controls = if runner.running {
        secondary("Cancel run", cancel).help("Cancel run  Esc")
    } else {
        primary(
            if runner.results.is_empty() {
                "Run"
            } else {
                "Rerun"
            },
            |state, _| start_run(state),
        )
        .key("runner-run")
        .help(key_hint!("Run selected HTTP requests only  ", "Enter"))
    };
    let heading = line(10.).h(44.).children([
        icon("play", 16., MUT),
        bold("Collection runner", 13., INK),
        row()
            .w(260.)
            .shrink()
            .min_w(100.)
            .child(folder_picker(s, overlays)),
        spacer(),
        run_controls,
    ]);

    // Requests: the whole row toggles one request.
    let mut request_rows = col().gap(1.);
    if candidates.is_empty() {
        request_rows =
            request_rows.child(label("No HTTP requests in this folder.", 12., MUT).wrap_anywhere());
    }
    for candidate in &candidates {
        request_rows = request_rows.child(request_row(s, candidate));
    }
    let requests = col().grow(1.).min_h(80.).gap(5.).children([
        line(8.).children([
            section_title("Requests"),
            spacer(),
            label(&format!("{enabled_count} selected"), 11., MUT),
        ]),
        boxed_scroll("runner-requests", 92., request_rows)
            .grow(1.)
            .min_h(0.),
    ]);

    let options = col().gap(8.).children([
        line(8.).children([
            text_field(
                s,
                "runner-iterations",
                "Iterations",
                &runner.iterations_text,
                "1",
                |state, value| state.runner.iterations_text = value,
            ),
            text_field(
                s,
                "runner-delay",
                "Delay (ms)",
                &runner.delay_text,
                "0",
                |state, value| state.runner.delay_text = value,
            ),
        ]),
        line(8.).children([
            text_field(
                s,
                "runner-expected",
                "Expected status",
                &runner.expected_text,
                "2xx",
                |state, value| state.runner.expected_text = value,
            ),
            text_field(
                s,
                "runner-body-contains",
                "Body contains",
                &runner.body_contains_text,
                "text in body",
                |state, value| state.runner.body_contains_text = value,
            ),
        ]),
    ]);

    // The file loader sits on the dataset it fills.
    let dataset = col().gap(5.).children([
        line(8.).h(25.).children([
            section_title("JSON or CSV").help(
                "Use JSON objects or CSV with a header. Each row overrides variables for one pass.",
            ),
            spacer(),
            secondary("Load file…", load_dataset).key("runner-load-data"),
        ]),
        col()
            .key("runner-dataset-scroll")
            .h(100.)
            .px(9.)
            .py(5.)
            .scroll(Default::default())
            .radius(6.)
            .fill(rgb(WELL))
            .border(1., rgb(FIELD_EDGE))
            .clip_rounded(6.)
            .child(
                fields::multiline(
                    s,
                    "runner-dataset",
                    &runner.dataset_text,
                    "[{\"id\":1},{\"id\":2}]",
                    |state, value| {
                        state.runner.load = None;
                        state.runner.dataset_text = value;
                    },
                )
                .min_h(90.),
            ),
    ]);

    let setup = col()
        .grow(1.)
        .max_w(360.)
        .min_w(0.)
        .min_h(0.)
        .gap(10.)
        .children([requests, options, dataset]);

    let progress = if !runner.error.is_empty() {
        line(8.).children([
            icon("warn", 13., WARNING),
            label(&runner.error, 12., WARNING)
                .grow(1.)
                .min_w(0.)
                .truncate()
                .help(&runner.error),
        ])
    } else if runner.running {
        line(8.).children([
            dot(GOLD),
            label(
                if runner.current_label.is_empty() {
                    "Running…"
                } else {
                    &runner.current_label
                },
                12.,
                SOFT,
            )
            .grow(1.)
            .min_w(0.)
            .truncate()
            .help(&runner.current_label),
        ])
    } else if runner.total > 0 {
        line(10.).children([
            label(
                &format!("{} / {}", runner.results.len(), runner.total),
                12.,
                MUT,
            ),
            caption(&format!("{passed} passed"), 12., 500., GREEN),
            caption(
                &format!("{failed} failed"),
                12.,
                500.,
                if failed > 0 { WARNING } else { MUT },
            ),
        ])
    } else {
        line(8.).child(label("Press Run to send selected requests.", 12., MUT).wrap_anywhere())
    };

    let mut result_head = line(6.).h(25.).child(section_title("Results"));
    result_head = result_head.child(spacer());
    if !runner.results.is_empty() {
        result_head = result_head
            .child(press(
                button("Copy", None).help("Copy report"),
                "Copy report",
                |state, tx| {
                    tx.copy(report(&state.runner));
                },
            ))
            .child(
                secondary(
                    if runner.save.is_some() {
                        "Saving…"
                    } else {
                        "Save JSON…"
                    },
                    save_report,
                )
                .key("runner-save")
                .disabled(runner.save.is_some()),
            );
    }
    let mut result_rows = col().gap(6.);
    if runner.results.is_empty() {
        result_rows = result_rows.child(label("No results yet.", 12., MUT));
    }
    const VISIBLE_RESULTS: usize = 150;
    for (index, row) in runner
        .results
        .iter()
        .enumerate()
        .rev()
        .take(VISIBLE_RESULTS)
    {
        result_rows = result_rows.child(result_row(index, row));
    }
    if runner.results.len() > VISIBLE_RESULTS {
        result_rows = result_rows.child(
            label(
                "Showing the latest 150 results. Copy or save the report to see all results.",
                12.,
                MUT,
            )
            .wrap_anywhere(),
        );
    }
    let results = col()
        .grow(1.)
        .min_w(0.)
        .min_h(0.)
        .gap(5.)
        .child(result_head)
        .child(progress.min_w(0.))
        .child(
            boxed_scroll("runner-results", 80., result_rows)
                .grow(1.)
                .min_h(0.),
        );

    col()
        .key("runner-page")
        .grow(1.)
        .min_h(0.)
        .min_w(0.)
        .px(14.)
        .pb(14.)
        .child(heading)
        .child(
            row()
                .grow(1.)
                .min_h(0.)
                .gap(16.)
                .child(setup)
                .child(results),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Dialog;
    use model::Variable;
    use std::time::Instant;

    fn request(name: &str, folder: &str, method: &str, url: &str) -> Request {
        Request {
            id: format!("id-{name}"),
            name: name.into(),
            folder: folder.into(),
            method: method.into(),
            url: url.into(),
            ..Default::default()
        }
    }

    fn response(status: u16, raw: &str) -> transport::Response {
        transport::Response {
            status,
            redirect: None,
            reason: String::new(),
            elapsed_ms: 12,
            bytes: raw.len(),
            headers: vec![],
            raw: raw.into(),
            binary_body: None,
            pretty: None,
            truncated: false,
            binary: false,
            headers_ms: 0,
            hops: vec![],
            redirects: vec![],
            protocol: "HTTP/1.1".into(),
        }
    }

    fn job(name: &str) -> Job {
        expand_jobs(vec![prepared(name, &[])], vec![BTreeMap::new()], 1)
            .pop()
            .unwrap()
    }

    fn prepared(name: &str, vars: &[(&str, &str)]) -> Prepared {
        Prepared {
            scripts: Default::default(),
            credential: None,
            request: request(name, "Team", "GET", "https://example.test/"),
            vars: vars
                .iter()
                .map(|(key, value)| (key.to_string(), value.to_string()))
                .collect::<BTreeMap<_, _>>()
                .into(),
        }
    }

    #[test]
    fn dataset_parsing_covers_blank_object_and_array_rows() {
        assert_eq!(parse_dataset("  ").unwrap(), vec![BTreeMap::new()]);
        let object = parse_dataset(r#"{"id":1,"ok":true,"skip":null,"nested":{"a":1}}"#).unwrap();
        assert_eq!(object.len(), 1);
        assert_eq!(object[0]["id"], "1");
        assert_eq!(object[0]["ok"], "true");
        assert!(!object[0].contains_key("skip"));
        assert_eq!(object[0]["nested"], r#"{"a":1}"#);
        let rows = parse_dataset(r#"[{"id":1},{"id":2,"host":"x"}]"#).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1]["host"], "x");
        assert!(parse_dataset("[1,2]").is_err());
        assert!(parse_dataset("{nope").is_err());
        assert!(parse_dataset("[]").is_err());
        assert!(parse_dataset("\"x\"").is_err());
        for invalid in [
            r#"{"id":null,"id":"other"}"#,
            r#"[{"id":"1"," id ":"2"}]"#,
            r#"[{"id":"1","\u0069d":"2"}]"#,
        ] {
            assert!(parse_dataset(invalid).is_err());
        }
    }

    #[test]
    fn dataset_checks_size_before_blank_and_detects_json_after_bom() {
        assert!(parse_dataset(&" ".repeat(MAX_DATASET_BYTES + 1)).is_err());
        assert_eq!(parse_dataset("\u{feff}[{\"id\":1}]").unwrap()[0]["id"], "1");
    }

    #[test]
    fn settings_are_bounded_and_expected_status_is_optional() {
        assert_eq!(parse_iterations(" 3 ").unwrap(), 3);
        assert!(parse_iterations("0").is_err());
        assert!(parse_iterations("21").is_err());
        assert!(parse_iterations("many").is_err());
        assert_eq!(parse_delay_ms("0").unwrap(), 0);
        assert_eq!(parse_delay_ms("10000").unwrap(), 10_000);
        assert!(parse_delay_ms("10001").is_err());
        assert_eq!(parse_expected_status("").unwrap(), None);
        assert_eq!(parse_expected_status(" 201 ").unwrap(), Some(201));
        assert!(parse_expected_status("99").is_err());
        assert!(parse_expected_status("ok").is_err());
    }

    #[test]
    fn assertions_check_status_and_body_for_real() {
        let job = job("List");
        let pass = evaluate(&job, Ok(response(201, "hello Ada")), Some(201), "Ada");
        assert!(pass.pass && pass.status == Some(201) && pass.detail.is_empty());
        let wrong_status = evaluate(&job, Ok(response(200, "hello Ada")), Some(201), "Ada");
        assert!(!wrong_status.pass);
        assert!(wrong_status.detail.contains("expected 201"));
        let wrong_body = evaluate(&job, Ok(response(200, "hello")), None, "Ada");
        assert!(!wrong_body.pass);
        assert!(wrong_body.detail.contains("body does not contain"));
        let mut binary = response(200, "");
        binary.binary = true;
        binary.binary_body = Some(b"Ada".to_vec());
        assert!(!evaluate(&job, Ok(binary), None, "Ada").pass);
        let mut partial = response(200, "partial");
        partial.truncated = true;
        assert!(
            evaluate(&job, Ok(partial), None, "Ada")
                .detail
                .contains("truncated")
        );
        let non_2xx = evaluate(&job, Ok(response(500, "hello Ada")), None, "");
        assert!(!non_2xx.pass);
        assert!(non_2xx.detail.contains("expected 2xx"));
        let failed = evaluate(&job, Err("Request timed out.".into()), None, "");
        assert!(!failed.pass && failed.status.is_none());
        assert_eq!(failed.detail, "Request timed out.");
    }

    #[test]
    fn jobs_expand_iteration_then_dataset_then_request_with_var_override() {
        let rows = vec![
            BTreeMap::from([("id".to_owned(), "1".into())]),
            BTreeMap::from([
                ("host".to_owned(), "row".into()),
                ("id".to_owned(), "2".into()),
            ]),
        ];
        let jobs = expand_jobs(
            vec![
                prepared("A", &[("host", "env"), ("id", "base")]),
                prepared("B", &[("host", "env")]),
            ],
            rows,
            2,
        );
        assert_eq!(jobs.len(), 8);
        let names: Vec<_> = jobs
            .iter()
            .map(|job| job.item.request.name.as_str())
            .collect();
        assert_eq!(names, ["A", "B", "A", "B", "A", "B", "A", "B"]);
        assert_eq!(jobs[0].variables()["host"], "env");
        assert_eq!(jobs[0].variables()["id"], "1");
        assert_eq!(jobs[2].variables()["host"], "row");
        assert_eq!(jobs[2].dataset, 2);
        assert_eq!(jobs[4].iteration, 2);
        assert!(jobs[4].label.contains("iter 2/2"));
    }

    #[test]
    fn large_batch_shares_request_and_dataset_snapshots() {
        let mut item = prepared("Upload", &[]);
        item.request.body = "x".repeat(1024 * 1024);
        let jobs = expand_jobs(vec![item], vec![BTreeMap::new(); 25], MAX_ITERATIONS);
        assert_eq!(jobs.len(), MAX_JOBS);
        assert!(jobs.iter().all(|job| Arc::ptr_eq(&jobs[0].item, &job.item)));
        assert!(Arc::ptr_eq(&jobs[0].row, &jobs[25].row));
    }

    #[test]
    fn scope_includes_nested_folders_but_not_prefix_siblings() {
        let ws = Workspace {
            requests: vec![
                request("Root", "Team", "GET", "https://example.test/"),
                request("Nested", "Team/Sub", "GET", "https://example.test/"),
                request("Sibling", "TeamOther", "GET", "https://example.test/"),
                request("Other", "Other", "GET", "https://example.test/"),
            ],
            ..Default::default()
        };
        let names: Vec<_> = requests_in_scope(&ws, "Team")
            .iter()
            .map(|request| request.name.as_str())
            .collect();
        assert_eq!(names, ["Root", "Nested"]);
        assert_eq!(requests_in_scope(&ws, "").len(), 4);
    }

    #[test]
    fn report_counts_without_bodies_or_urls() {
        let mut first = evaluate(&job("List"), Ok(response(200, "secret body")), None, "");
        first.folder = "Team".into();
        let second = evaluate(&job("Create"), Err("Request timed out.".into()), None, "");
        let rows = [first, second];
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("run.json");
        write_report(&path, &rows).unwrap();
        assert!(write_report(&path, &[]).is_err());
        let json = std::fs::read_to_string(path).unwrap();
        let decoded: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.as_array().unwrap().len(), 2);
        assert_eq!(decoded[0]["status"], 200);
        assert!(!json.contains("secret body") && !json.contains("example.test"));
        let text = format_report("Team", 2, false, &rows);
        assert!(text.contains("1 passed, 1 failed, 2 of 2 completed"));
        assert!(text.contains("- PASS GET List · Team · 200"));
        assert!(text.contains("Request timed out."));
        assert!(!text.contains("secret body"));
        assert!(!text.contains("example.test"));
    }

    #[test]
    fn run_plan_records_each_outcome_and_stops_when_cancelled() {
        let plan = Plan {
            jobs: vec![job("A"), job("B"), job("C")],
            expected_status: Some(200),
            body_contains: "ok".into(),
            delay_ms: 0,
            timeout_secs: 5,
        };
        let (tx, rx) = mpsc::channel();
        run_plan(
            &plan,
            7,
            &AtomicBool::new(false),
            |job| match job.item.request.name.as_str() {
                "A" => Ok((response(200, "ok"), None)),
                "B" => Ok((response(500, "ok"), None)),
                _ => Err("timed out".into()),
            },
            &tx,
        );
        let events: Vec<_> = rx.try_iter().collect();
        assert!(matches!(events.last(), Some(Event::Done { generation: 7 })));
        let rows: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                Event::Result { row, .. } => Some(row),
                _ => None,
            })
            .collect();
        assert_eq!(rows.len(), 3);
        assert!(rows[0].pass && !rows[1].pass && !rows[2].pass);

        let (tx, rx) = mpsc::channel();
        let cancelled = AtomicBool::new(true);
        run_plan(
            &plan,
            8,
            &cancelled,
            |_| Ok((response(200, "ok"), None)),
            &tx,
        );
        let events: Vec<_> = rx.try_iter().collect();
        assert_eq!(events.len(), 1);
        assert!(matches!(events[0], Event::Done { generation: 8 }));
    }

    #[test]
    fn cancelling_during_a_live_send_stops_the_batch() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut s = State::default();
        s.new_tab();
        let url = format!("http://{}/slow", listener.local_addr().unwrap());
        let method = "Search.v2+Very-Long-Custom-Method";
        s.ws.requests = vec![request("Slow", "Team", method, &url)];
        open(&mut s, "Team");
        s.runner.iterations_text = "2".into();
        start_run(&mut s);
        listener.set_nonblocking(true).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let (stream, _) = loop {
            match listener.accept() {
                Ok(pair) => break pair,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(Instant::now() < deadline, "request did not start");
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(e) => panic!("{e}"),
            }
        };
        use std::io::BufRead;
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut request_line = String::new();
        std::io::BufReader::new(&stream)
            .read_line(&mut request_line)
            .unwrap();
        assert_eq!(request_line, format!("{method} /slow HTTP/1.1\r\n"));
        cancel(&mut s);
        let deadline = Instant::now() + Duration::from_secs(4);
        while s.runner.running {
            drain_events(&mut s);
            assert!(Instant::now() < deadline, "cancellation did not finish");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(s.runner.results.len(), 1);
        assert!(!s.runner.results[0].pass);
        assert_eq!(s.runner.results[0].method, method);
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }

    #[test]
    fn runner_shares_manual_session_cookies_and_chains_local_tests() {
        use std::io::{BufRead, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            for expected in ["/first", "/second", "/first", "/first", "/second", "/first"] {
                let (mut stream, _) = listener.accept().unwrap();
                let lines: Vec<_> = std::io::BufReader::new(&stream)
                    .lines()
                    .map(Result::unwrap)
                    .take_while(|s| !s.is_empty())
                    .collect();
                assert!(lines[0].starts_with(&format!("GET {expected} ")));
                assert!(
                    lines
                        .iter()
                        .any(|l| l.eq_ignore_ascii_case("cookie: sid=test"))
                );
                stream
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\nsecond",
                    )
                    .unwrap();
            }
        });
        let client = transport::Client::new().unwrap();
        client.set_cookie(&base, "sid=test; Path=/").unwrap();
        let mut a = prepared("first", &[("next", "first")]);
        a.request.url = format!("{base}/{{{{path}}}}");
        a.scripts.pre = r#"pm.variables.set("path", pm.variables.get("next"));"#.into();
        a.request.options.cookies = true;
        a.request.post_script = r#"pm.variables.set("next", pm.response.text());"#.into();
        let mut b = prepared("second", &[("next", "first")]);
        b.request.url = format!("{base}/{{{{next}}}}");
        b.request.options.cookies = true;
        b.request.post_script = r#"pm.variables.set("next", "first");"#.into();
        let mut c = prepared("third", &[("next", "first")]);
        c.request.url = base + "/{{next}}";
        c.request.options.cookies = true;
        c.scripts.post = r#"pm.test("expected", () => pm.response.to.have.status(201));"#.into();
        let (tx, rx) = mpsc::channel();
        run_worker(
            client.clone(),
            Plan {
                jobs: expand_jobs(vec![a, b, c], vec![BTreeMap::new()], 2),
                expected_status: Some(200),
                body_contains: String::new(),
                delay_ms: 0,
                timeout_secs: 4,
            },
            0,
            Arc::new(AtomicBool::new(false)),
            tx,
        );
        let rows = rx
            .into_iter()
            .filter_map(|e| {
                if let Event::Result { row, .. } = e {
                    Some(row)
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        assert_eq!(rows.len(), 6);
        for group in rows.as_chunks::<3>().0 {
            assert!(group[0].pass && group[1].pass, "{group:?}");
            assert!(!group[2].pass && group[2].detail.contains("Assertion failed"));
            assert_eq!(group[2].status, Some(200));
            assert_eq!(group[2].bytes, 6);
        }
        server.join().unwrap();
    }
    #[test]
    fn real_transport_rejects_an_invalid_scheme_without_external_calls() {
        // `invalid://` is refused while building the wire request, before
        // any DNS or socket activity can happen.
        let mut failing = prepared("Bad", &[]);
        failing.request.url = "invalid://fixture".into();
        let plan = Plan {
            jobs: expand_jobs(vec![failing], vec![BTreeMap::new()], 1),
            expected_status: None,
            body_contains: String::new(),
            delay_ms: 0,
            timeout_secs: 5,
        };
        let (tx, rx) = mpsc::channel();
        run_worker(
            transport::Client::new().unwrap(),
            plan,
            3,
            Arc::new(AtomicBool::new(false)),
            tx,
        );
        let events: Vec<_> = rx.try_iter().collect();
        assert!(matches!(events.last(), Some(Event::Done { generation: 3 })));
        let rows: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                Event::Result { row, .. } => Some(row),
                _ => None,
            })
            .collect();
        assert_eq!(rows.len(), 1);
        assert!(!rows[0].pass);
        assert!(rows[0].detail.contains("complete HTTP or HTTPS URL"));
    }

    #[test]
    fn runner_controls_fit_at_minimum_size() {
        for sidebar in [false, true] {
            let mut s = State::default();
            s.new_tab();
            s.sidebar_override = Some(sidebar);
            s.ws.requests = vec![request("Ping", "Team", "GET", "invalid://saved")];
            open(&mut s, "Team");
            s.runner.total = 1;
            s.runner
                .results
                .push(evaluate(&job("Ping"), Ok(response(200, "ok")), None, ""));
            let mut rt = rune::Runtime::new(s, crate::view, (760., 540.), rune::Env::new(true, 2.));
            for &font in rune_theme_opencode::FONTS {
                rt.add_font(font);
            }
            let (sans, mono) = rune_theme_opencode::FAMILIES;
            rt.set_font_families(sans, mono);
            rt.set_system_reduced_motion(true);
            rt.frame(1. / 60.);
            let elements = rt.elements();
            for key in [
                "runner-run",
                "runner-request-id-Ping",
                "runner-results",
                "runner-save",
                "runner-dataset-scroll",
            ] {
                let [x, y, w, h] = elements
                    .iter()
                    .find(|e| e.key.as_deref() == Some(key))
                    .unwrap()
                    .rect;
                assert!(
                    x + w <= 760. && y + h <= 540. && w > 0. && h > 0.,
                    "{key} {x} {y} {w} {h} sidebar {sidebar}"
                );
            }
            rt.click("runner-request-id-Ping");
            rt.update(|s, _| assert!(s.runner.enabled.is_empty()));
        }
    }

    #[test]
    fn invalid_graphql_edits_only_block_an_unsaved_candidate() {
        let mut s = State::default();
        s.new_tab();
        let mut saved = request("Saved", "Team", "GET", "invalid://saved");
        saved.revision = 1;
        s.ws.requests = vec![saved.clone()];
        let draft = s.tab_mut();
        draft.request = saved;
        draft.request.name = "Draft".into();
        draft.graphql = true;
        draft.graphql_query = "{ viewer { id } }".into();
        draft.graphql_variables = "{".into();
        draft.dirty = true;
        open(&mut s, "Team");
        let choices = candidates_for(&s, "Team");
        assert!(choices[0].draft_dirty && !choices[0].unsaved);
        assert_eq!(choices[0].request.name, "Saved");
        start_run(&mut s);
        assert!(s.runner.running, "{}", s.runner.error);
        dismiss(&mut s.runner);
        s.ws.requests.clear();
        s.tab_mut().request.revision = 0;
        start_run(&mut s);
        assert!(!s.runner.running && s.runner.error.contains("GraphQL"));
    }

    #[test]
    fn production_run_confirms_the_whole_batch_before_starting() {
        let mut s = State::default();
        s.new_tab();
        s.ws.environments[s.ws.selected].name = "Production US".into();
        s.ws.requests = vec![
            request("One", "Team", "GET", "invalid://one"),
            request("Two", "Team", "POST", "invalid://two"),
        ];
        open(&mut s, "Team");
        s.runner.iterations_text = "2".into();
        start_run(&mut s);
        assert_eq!(s.dialog, Dialog::ProductionRun(4));
        assert!(!s.runner.running && s.runner.rx.is_none());
        s.dismiss();
        start_run(&mut s);
        assert_eq!(s.dialog, Dialog::ProductionRun(4));
        s.confirm_production();
        assert!(s.runner.running);
        assert_eq!(s.runner.total, 4);
        dismiss(&mut s.runner);
    }

    #[test]
    fn open_selects_scope_enables_saved_requests_and_only_run_sends() {
        let mut s = State::default();
        s.new_tab();
        s.ws.environments[1].variables.push(Variable {
            name: "host".into(),
            value: "fixture".into(),
            ..Default::default()
        });
        s.ws.requests = vec![
            request("One", "Team", "GET", "invalid://one/{{host}}"),
            request("Two", "Team/Sub", "GET", "invalid://two"),
            request("Three", "Other", "GET", "invalid://three"),
        ];
        open(&mut s, "Team");
        assert_eq!(s.dialog, Dialog::None);
        assert!(s.runner_tab && s.runner_view);
        assert_eq!(s.runner.target, "Team");
        assert_eq!(s.runner.enabled.len(), 2);
        let mut overlays = Vec::new();
        let _page = page(&s, &mut overlays);
        assert!(overlays.is_empty());
        s.fields.menu = Some("runner-folder");
        let _page = page(&s, &mut overlays);
        assert!(!overlays.is_empty());
        s.fields.menu = None;
        assert!(!s.runner.running && s.runner.rx.is_none());
        toggle_request(&mut s, "id-Two");
        assert_eq!(s.runner.enabled.len(), 1);

        s.runner.dataset_text = r#"[{"host":"a"},{"host":"b"}]"#.into();
        start_run(&mut s);
        assert!(s.runner.running);
        assert_eq!(s.runner.total, 2);
        let deadline = Instant::now() + Duration::from_secs(10);
        while s.runner.running && Instant::now() < deadline {
            drain_events(&mut s);
            std::thread::sleep(Duration::from_millis(5));
        }
        drain_events(&mut s);
        assert!(!s.runner.running);
        assert_eq!(s.runner.results.len(), 2);
        assert!(
            s.runner
                .results
                .iter()
                .all(|row| !row.pass && row.detail.contains("complete HTTP or HTTPS URL"))
        );

        // Dismiss cancels a fresh live run immediately.
        start_run(&mut s);
        assert!(s.runner.running);
        dismiss(&mut s.runner);
        assert!(!s.runner.running && s.runner.rx.is_none());
    }
}
