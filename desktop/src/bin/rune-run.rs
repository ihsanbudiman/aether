#![forbid(unsafe_code)]
//! `rune-run`: a small local Postman Collection runner.
//!
//! The collection is parsed with `model::interchange::parse` and every
//! request is sent through `transport::Client`. Scripts are never run,
//! external commands are never executed, files referenced by a request are
//! never imported, and process environment variables are never consulted:
//! variables come only from the collection itself and an optional JSON
//! iteration dataset. The single JSON report printed to stdout contains no
//! request or response bodies, no headers, and no URLs, so credentials
//! cannot leak through it.

use model::{Body, Request, Workspace};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::mpsc;
use std::time::Duration;

const DEFAULT_TIMEOUT_SECS: u64 = 30;
const MAX_TIMEOUT_SECS: u64 = 86_400;
const MAX_ITERATIONS: u64 = 10_000;
const MAX_EXECUTIONS: u64 = 100_000;
const MAX_INPUT_BYTES: u64 = 16 * 1024 * 1024;
const MAX_DATASET_ROWS: usize = 100_000;

const HELP: &str = "\
rune-run - run a Postman Collection locally and print a JSON report

USAGE:
    rune-run [OPTIONS] <COLLECTION>

ARGUMENTS:
    <COLLECTION>              Path to a Postman Collection v2.1 JSON file.

OPTIONS:
    --data <FILE>             CSV with a header or JSON array of objects,
                              one object per iteration. Scalar values become
                              variables for that iteration and override
                              collection variables of the same name.
    --dataset <FILE>          Alias for --data.
    --iterations <N>          Run the whole collection N times (1..=10000).
                              Without a dataset this repeats the same run;
                              with a dataset, iteration i uses dataset row
                              i mod rows. Without --iterations and with a
                              dataset, the collection runs once per row.
    --timeout <SECONDS>       Per-request timeout in seconds (1..=86400,
                              default 30). Overrides any per-request timeout.
    --bail                    Stop the run after the first failed execution.
    --expect-status <CODE>    Assert the HTTP status code. Accepts a single
                              code such as 200 or an inclusive range such
                              as 200-299. May be given once.
    --expect-body-contains <TEXT>
                              Assert the response text body contains TEXT.
                              May be given multiple times; all must match.
    -h, --help                Print this help and exit.
    -V, --version             Print the version and exit.

NOTES:
    * The report is one JSON object on stdout. It never contains request or
      response bodies, headers, or URLs (resolved or not).
    * Without --expect-status, any received HTTP status is reported but does
      not by itself fail the run. Transport errors, missing variables, and
      failed explicit assertions fail the execution.
    * Body assertions apply to the response text body; a binary response
      cannot satisfy --expect-body-contains.
    * Postman scripts (events) are not executed; their presence is reported
      as a warning. Inherited folder auth and collection variables are
      honored. Process environment variables are never read, no external
      commands are run, and requests that reference local files (binary or
      multipart uploads, proxies, CA bundles, client certificates) fail
      instead of touching the filesystem beyond the input files.

EXIT CODES:
    0   every execution passed
    1   at least one execution failed
    2   usage or input error (details are JSON on stderr)
";

/// An expected HTTP status: one exact code, or an inclusive range.
#[derive(Clone, Debug, PartialEq)]
enum StatusExpectation {
    Exact(u16),
    Range(u16, u16),
}

impl StatusExpectation {
    fn contains(&self, status: u16) -> bool {
        match self {
            Self::Exact(code) => status == *code,
            Self::Range(low, high) => (*low..=*high).contains(&status),
        }
    }

    fn json(&self) -> Value {
        match self {
            Self::Exact(code) => json!(*code),
            Self::Range(low, high) => json!([*low, *high]),
        }
    }
}

#[derive(Clone, Debug)]
struct Cli {
    collection: PathBuf,
    data: Option<PathBuf>,
    iterations: Option<u64>,
    timeout_secs: u64,
    bail: bool,
    expect_status: Option<StatusExpectation>,
    expect_body_contains: Vec<String>,
}

#[derive(Debug)]
enum CliOutcome {
    Help,
    Version,
    Run(Box<Cli>),
}

fn main() -> ExitCode {
    // argv only: process environment variables are deliberately never read.
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    match parse_args(&args) {
        Ok(CliOutcome::Help) => {
            print!("{HELP}");
            ExitCode::SUCCESS
        }
        Ok(CliOutcome::Version) => {
            println!("rune-run {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Ok(CliOutcome::Run(cli)) => match run_report(&cli) {
            Ok(report) => {
                let mut out = BufWriter::new(std::io::stdout().lock());
                if serde_json::to_writer_pretty(&mut out, &report).is_err()
                    || writeln!(out).and_then(|()| out.flush()).is_err()
                {
                    print_error("could not write the JSON report");
                    return ExitCode::from(2);
                }
                if report.passed {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::from(1)
                }
            }
            Err(message) => {
                print_error(&message);
                ExitCode::from(2)
            }
        },
        Err(message) => {
            print_error(&message);
            ExitCode::from(2)
        }
    }
}

fn print_error(message: &str) {
    let payload = json!({
        "tool": "rune-run",
        "passed": false,
        "error": message,
        "hint": "run with --help for usage",
    });
    eprintln!(
        "{}",
        serde_json::to_string_pretty(&payload)
            .unwrap_or_else(|_| "{\"error\":\"run failed\"}".to_string())
    );
}

// ------------------------------------------------------------------ arguments

fn parse_args(args: &[OsString]) -> Result<CliOutcome, String> {
    let mut collection: Option<PathBuf> = None;
    let mut data: Option<PathBuf> = None;
    let mut iterations: Option<u64> = None;
    let mut timeout: Option<u64> = None;
    let mut bail = false;
    let mut expect_status: Option<StatusExpectation> = None;
    let mut expect_body_contains: Vec<String> = Vec::new();
    let mut positional_only = false;

    let mut index = 0usize;
    while index < args.len() {
        let arg_os = &args[index];
        let arg = arg_os.to_str();

        if !positional_only && arg == Some("--") {
            positional_only = true;
            index += 1;
            continue;
        }

        if !positional_only && let Some(text) = arg {
            if text == "-h" {
                return Ok(CliOutcome::Help);
            }
            if text == "-V" {
                return Ok(CliOutcome::Version);
            }
            if let Some(rest) = text.strip_prefix("--") {
                if rest.is_empty() {
                    // Handled above as "--"; unreachable in practice.
                    positional_only = true;
                    index += 1;
                    continue;
                }
                let (name, inline) = match text.split_once('=') {
                    Some((n, v)) => (n, Some(v.to_string())),
                    None => (text, None),
                };
                match name {
                    "--help" => {
                        if inline.is_some() {
                            return Err("--help does not take a value".into());
                        }
                        return Ok(CliOutcome::Help);
                    }
                    "--version" => {
                        if inline.is_some() {
                            return Err("--version does not take a value".into());
                        }
                        return Ok(CliOutcome::Version);
                    }
                    "--bail" => {
                        if inline.is_some() {
                            return Err("--bail does not take a value".into());
                        }
                        bail = true;
                    }
                    "--data" | "--dataset" | "--data-file" => {
                        if data.is_some() {
                            return Err("--data/--dataset may only be given once".into());
                        }
                        let value = flag_value_os(inline, args, &mut index, "--data")?;
                        data = Some(PathBuf::from(value));
                    }
                    "--iterations" => {
                        if iterations.is_some() {
                            return Err("--iterations may only be given once".into());
                        }
                        let raw = flag_value_string(inline, args, &mut index, "--iterations")?;
                        let value = parse_decimal(&raw).ok_or_else(|| {
                            "--iterations must be an integer between 1 and 10000".to_string()
                        })?;
                        if !(1..=MAX_ITERATIONS).contains(&value) {
                            return Err(
                                "--iterations must be an integer between 1 and 10000".into()
                            );
                        }
                        iterations = Some(value);
                    }
                    "--timeout" => {
                        if timeout.is_some() {
                            return Err("--timeout may only be given once".into());
                        }
                        let raw = flag_value_string(inline, args, &mut index, "--timeout")?;
                        let value = parse_decimal(&raw).ok_or_else(|| {
                            "--timeout must be an integer number of seconds between 1 and 86400"
                                .to_string()
                        })?;
                        if !(1..=MAX_TIMEOUT_SECS).contains(&value) {
                            return Err(
                                    "--timeout must be an integer number of seconds between 1 and 86400"
                                        .into(),
                                );
                        }
                        timeout = Some(value);
                    }
                    "--expect-status" => {
                        if expect_status.is_some() {
                            return Err("--expect-status may only be given once".into());
                        }
                        let raw = flag_value_string(inline, args, &mut index, "--expect-status")?;
                        expect_status = Some(parse_status_expectation(&raw)?);
                    }
                    "--expect-body-contains" => {
                        let raw =
                            flag_value_string(inline, args, &mut index, "--expect-body-contains")?;
                        if raw.is_empty() {
                            return Err("--expect-body-contains must not be empty".into());
                        }
                        expect_body_contains.push(raw);
                    }
                    _ => {
                        return Err(format!("unknown option: {}", safe_flag_label(name)));
                    }
                }
                index += 1;
                continue;
            }
            if text.starts_with('-') && text.len() > 1 {
                return Err(format!("unknown option: {}", safe_flag_label(text)));
            }
        }

        // Positional argument: the collection path (may be non-UTF-8).
        if collection.is_some() {
            return Err("expected exactly one collection path".into());
        }
        collection = Some(PathBuf::from(arg_os));
        index += 1;
    }

    let collection = collection
        .ok_or_else(|| "missing collection path; run with --help for usage".to_string())?;
    Ok(CliOutcome::Run(Box::new(Cli {
        collection,
        data,
        iterations,
        timeout_secs: timeout.unwrap_or(DEFAULT_TIMEOUT_SECS),
        bail,
        expect_status,
        expect_body_contains,
    })))
}

fn flag_value_os(
    inline: Option<String>,
    args: &[OsString],
    index: &mut usize,
    flag: &str,
) -> Result<OsString, String> {
    if let Some(value) = inline {
        return Ok(OsString::from(value));
    }
    *index += 1;
    args.get(*index)
        .cloned()
        .ok_or_else(|| format!("{flag} requires a value"))
}

fn flag_value_string(
    inline: Option<String>,
    args: &[OsString],
    index: &mut usize,
    flag: &str,
) -> Result<String, String> {
    flag_value_os(inline, args, index, flag)?
        .into_string()
        .map_err(|_| "option values must be valid UTF-8".to_string())
}

fn parse_decimal(value: &str) -> Option<u64> {
    let trimmed = value.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    trimmed.parse().ok()
}

fn parse_status_expectation(raw: &str) -> Result<StatusExpectation, String> {
    let error =
        || "--expect-status must be a status code (100-599) or a range such as 200-299".to_string();
    let text = raw.trim();
    if let Some((low, high)) = text.split_once('-') {
        let low = parse_decimal(low).ok_or_else(error)?;
        let high = parse_decimal(high).ok_or_else(error)?;
        let in_range = (100..=599).contains(&low) && (100..=599).contains(&high) && low <= high;
        if !in_range {
            return Err(error());
        }
        return Ok(StatusExpectation::Range(low as u16, high as u16));
    }
    let code = parse_decimal(text).ok_or_else(error)?;
    if !(100..=599).contains(&code) {
        return Err(error());
    }
    Ok(StatusExpectation::Exact(code as u16))
}

/// Echo an option name only when it is plainly a flag name; never echo a
/// value the user supplied on the command line.
fn safe_flag_label(flag: &str) -> String {
    let name = flag.split('=').next().unwrap_or(flag);
    let plain = !name.is_empty()
        && name.len() <= 40
        && name.starts_with('-')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if plain {
        name.to_string()
    } else {
        "(unknown)".to_string()
    }
}

// -------------------------------------------------------------------- inputs

fn read_text_limited(path: &Path, limit: u64, label: &str) -> Result<String, String> {
    let unavailable = || format!("cannot read the {label} file");
    let file = std::fs::File::open(path).map_err(|_| unavailable())?;
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| unavailable())?;
    if bytes.len() as u64 > limit {
        return Err(format!("the {label} file exceeds the size limit"));
    }
    String::from_utf8(bytes).map_err(|_| format!("the {label} file is not valid UTF-8 text"))
}

/// Parse a dataset file: a JSON array of objects whose scalar values become
/// per-iteration variables. Error messages never echo row contents.
fn parse_dataset(text: &str) -> Result<Vec<BTreeMap<String, String>>, String> {
    let text = text.trim_start_matches('\u{feff}');
    if !text.trim_start().starts_with(['[', '{']) {
        return model::csv::dataset(text, MAX_INPUT_BYTES as usize, MAX_DATASET_ROWS, 256);
    }
    let rows = model::dataset::json_rows(text, MAX_DATASET_ROWS, false)?;
    if rows.is_empty() {
        return Err("dataset file contains no rows".into());
    }
    let mut out = Vec::with_capacity(rows.len());
    for (index, row) in rows.into_iter().enumerate() {
        let row_index = index + 1;
        let mut vars = BTreeMap::new();
        for (name, value) in row {
            let converted = match value {
                Value::String(s) => s,
                Value::Number(n) => n.to_string(),
                Value::Bool(b) => b.to_string(),
                Value::Null => String::new(),
                Value::Array(_) | Value::Object(_) => {
                    return Err(format!(
                        "dataset row {row_index} must contain only scalar values"
                    ));
                }
            };
            vars.insert(name, converted);
        }
        out.push(vars);
    }
    Ok(out)
}

// The shared importer marks every file part disabled for interactive review.
// Omit uploads already disabled in the source first, so preflight can distinguish
// an active upload from one that the collection author intentionally skipped.
fn omit_disabled_uploads(item: &mut Value) -> bool {
    let mut changed = false;
    if let Some(children) = item.get_mut("item").and_then(Value::as_array_mut) {
        for child in children {
            changed |= omit_disabled_uploads(child);
        }
    }
    if let Some(parts) = item
        .pointer_mut("/request/body/formdata")
        .and_then(Value::as_array_mut)
    {
        let count = parts.len();
        parts.retain(|part| {
            let upload =
                part["type"] == "file" || part.get("src").is_some() || part.get("file").is_some();
            !upload || part["disabled"] != true
        });
        changed |= parts.len() != count;
    }
    changed
}

fn contains_event_key(value: &Value) -> bool {
    match value {
        Value::Object(map) => map
            .iter()
            .any(|(key, nested)| key == "event" || contains_event_key(nested)),
        Value::Array(items) => items.iter().any(contains_event_key),
        _ => false,
    }
}

/// Build the workspace view the model expects from an interchange preview,
/// so inherited folder auth and collection variables resolve exactly as in
/// the desktop app. Requests are iterated from the preview directly.
fn workspace_from_preview(preview: &model::interchange::Preview) -> Workspace {
    Workspace {
        folders: preview.folders.clone(),
        folder_ids: preview.folder_ids.clone(),
        folder_details: preview.folder_details.clone(),
        folder_auth: preview.folder_auth.clone(),
        ..Default::default()
    }
}

fn total_iterations(cli: &Cli, dataset_rows: usize) -> u64 {
    cli.iterations.unwrap_or(if dataset_rows > 0 {
        dataset_rows as u64
    } else {
        1
    })
}

fn dataset_row(
    rows: &[BTreeMap<String, String>],
    iteration: u64,
) -> Option<&BTreeMap<String, String>> {
    if rows.is_empty() {
        None
    } else {
        Some(&rows[(iteration % rows.len() as u64) as usize])
    }
}

/// Sanitize parse warnings for the report and make sure unsupported scripts
/// are called out even if the parser's own warning is absent.
fn collection_warnings(warnings: &[String], scripts_present: bool) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for warning in warnings {
        let cleaned = sanitize_error(warning);
        if !out.contains(&cleaned) {
            out.push(cleaned);
        }
    }
    let mentions_scripts = out
        .iter()
        .any(|w| w.to_ascii_lowercase().contains("script"));
    if scripts_present && !mentions_scripts {
        out.push("unsupported Postman scripts (events) were not executed".into());
    }
    out
}

// ------------------------------------------------------------------- running

/// Refuse (per execution) anything that would read local files beyond the
/// two input files, and report unresolved variables without sending.
/// Messages are static strings; nothing from the request is echoed.
fn preflight_error(request: &Request, vars: &BTreeMap<String, String>) -> Option<String> {
    let options = &request.options;
    if !options.proxy.is_empty() || !options.ca_path.is_empty() || !options.identity_path.is_empty()
    {
        return Some(
            "request options that reference a proxy or local files are not supported by rune-run"
                .into(),
        );
    }
    if request.body_kind == Body::Binary {
        return Some("binary file uploads are not supported by rune-run".into());
    }
    // Desktop import clears paths and disables file parts. Sending the remaining
    // fields here could turn an intended upload into a different request.
    if request.parts.iter().any(|p| p.file) {
        return Some("multipart file uploads are not supported by rune-run".into());
    }
    let missing = request.missing(vars);
    if !missing.is_empty() {
        let names: Vec<String> = missing
            .iter()
            // A reference can contain an entire query assignment. Never
            // include such text in reports, even for syntactically valid names.
            .filter(|name| !name.contains('='))
            .map(|name| safe_text(name, 80))
            .filter(|name| !name.is_empty())
            .collect();
        if names.is_empty() {
            return Some("missing variables".into());
        }
        return Some(format!("missing variables: {}", names.join(", ")));
    }
    None
}

/// Evaluate the explicit CLI assertions. Expected body text is never copied
/// into the result, and no part of the response body is echoed either.
fn evaluate_assertions(cli: &Cli, status: Option<u16>, body: Option<&str>) -> Vec<Value> {
    let mut out = Vec::new();
    if let Some(expected) = &cli.expect_status {
        out.push(json!({
            "type": "status",
            "expected": expected.json(),
            "actual": status,
            "passed": status.is_some_and(|s| expected.contains(s)),
        }));
    }
    for needle in &cli.expect_body_contains {
        out.push(json!({
            "type": "body_contains",
            "passed": body.is_some_and(|text| text.contains(needle.as_str())),
        }));
    }
    out
}

// Keep each result compact even at the 100,000 execution limit. Building a
// JSON object per record would allocate every field name on every iteration.
#[derive(serde::Serialize)]
struct Execution {
    iteration: u64,
    sequence: u64,
    name: String,
    folder: String,
    method: String,
    status: Option<u16>,
    elapsed_ms: u64,
    bytes: usize,
    passed: bool,
    assertions: Vec<Value>,
    error: Option<String>,
}

#[derive(serde::Serialize)]
struct Report {
    passed: bool,
    #[serde(flatten)]
    metadata: Value,
    results: Vec<Execution>,
}

/// Run one request once. Returns the report record and whether it passed.
/// The record deliberately omits the URL, headers and both bodies.
#[allow(clippy::too_many_arguments)]
fn execute_one(
    client: &transport::Client,
    cli: &Cli,
    workspace: &Workspace,
    template: &Request,
    iteration: u64,
    sequence: u64,
    row: Option<&BTreeMap<String, String>>,
) -> Execution {
    // Collection (folder-details) variables first, dataset row on top.
    let mut vars = workspace.vars_for(&template.folder);
    if let Some(row) = row {
        vars.extend(row.clone());
    }

    let mut request = template.clone();
    workspace.resolve_auth(&mut request);

    let mut status: Option<u16> = None;
    let mut elapsed_ms: u64 = 0;
    let mut response_bytes: usize = 0;
    let mut error: Option<String> = None;
    let assertions: Vec<Value>;

    if let Some(message) = preflight_error(&request, &vars) {
        error = Some(message);
        assertions = evaluate_assertions(cli, None, None);
    } else {
        // The CLI timeout is authoritative; the transport treats a
        // per-request timeout of 0 as "use the caller's timeout".
        request.options.timeout = 0;
        let (tx, rx) = mpsc::channel::<Result<transport::Response, String>>();
        let cancel = client.send(request, vars, cli.timeout_secs, move |result| {
            let _ = tx.send(result);
        });
        let wait = Duration::from_secs(cli.timeout_secs.saturating_add(5));
        match rx.recv_timeout(wait) {
            Ok(Ok(response)) => {
                status = Some(response.status);
                elapsed_ms = response.elapsed_ms;
                response_bytes = response.bytes;
                let body: Option<&str> = if response.binary {
                    None
                } else {
                    Some(response.raw.as_str())
                };
                assertions = evaluate_assertions(cli, status, body);
            }
            Ok(Err(message)) => {
                // Transport errors are pre-classified fixed strings; strip
                // control characters and bound the length regardless.
                error = Some(sanitize_error(&message));
                assertions = evaluate_assertions(cli, None, None);
            }
            Err(_) => {
                cancel.cancel();
                error = Some("request timed out".into());
                assertions = evaluate_assertions(cli, None, None);
            }
        }
    }

    let passed = error.is_none()
        && assertions.iter().all(|assertion| {
            assertion
                .get("passed")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        });

    Execution {
        iteration,
        sequence,
        name: safe_label(&template.name),
        folder: safe_folder(&template.folder),
        method: safe_method(&template.method),
        status,
        elapsed_ms,
        bytes: response_bytes,
        passed,
        assertions,
        error,
    }
}

fn run_report(cli: &Cli) -> Result<Report, String> {
    let collection_text = read_text_limited(&cli.collection, MAX_INPUT_BYTES, "collection")?;
    let collection_text = collection_text.trim_start_matches('\u{feff}');

    // Only Postman Collection JSON is accepted here; in particular a bare
    // curl command is rejected instead of being run as a single request.
    let mut parsed_json: Value = serde_json::from_str(collection_text)
        .map_err(|_| "collection file is not valid Postman Collection JSON".to_string())?;
    let has_items = parsed_json
        .get("item")
        .is_some_and(|items| items.is_array());
    if !has_items {
        return Err(
            "collection file is not a Postman Collection JSON object with an item array".into(),
        );
    }
    let scripts_present = contains_event_key(&parsed_json);
    let filtered = omit_disabled_uploads(&mut parsed_json).then(|| parsed_json.to_string());
    drop(parsed_json);

    let preview = model::interchange::parse(filtered.as_deref().unwrap_or(collection_text))
        .map_err(|_| {
            "could not parse the collection file as Postman Collection JSON".to_string()
        })?;
    if preview.requests.is_empty() {
        return Err("collection contains no requests to run".into());
    }
    let warnings = collection_warnings(&preview.warnings, scripts_present);

    let dataset: Vec<BTreeMap<String, String>> = match &cli.data {
        Some(path) => parse_dataset(&read_text_limited(path, MAX_INPUT_BYTES, "dataset")?)?,
        None => Vec::new(),
    };
    let iterations = total_iterations(cli, dataset.len());
    let planned = iterations
        .checked_mul(preview.requests.len() as u64)
        .ok_or_else(|| "run configuration is too large".to_string())?;
    if planned > MAX_EXECUTIONS {
        return Err("run configuration exceeds the maximum number of executions".into());
    }

    let workspace = workspace_from_preview(&preview);
    let client =
        transport::Client::new().map_err(|_| "could not initialize the HTTP client".to_string())?;

    let mut results = Vec::new();
    let mut sequence: u64 = 0;
    let mut passed_count: u64 = 0;

    'iterations: for iteration in 0..iterations {
        let row = dataset_row(&dataset, iteration);
        for template in &preview.requests {
            let record = execute_one(&client, cli, &workspace, template, iteration, sequence, row);
            sequence += 1;
            let passed = record.passed;
            if passed {
                passed_count += 1;
            }
            results.push(record);
            if !passed && cli.bail {
                break 'iterations;
            }
        }
    }

    let executions = results.len() as u64;
    let failed_count = executions.saturating_sub(passed_count);
    let dataset_json = if dataset.is_empty() {
        Value::Null
    } else {
        json!({ "rows": dataset.len() })
    };
    let version = env!("CARGO_PKG_VERSION");

    let metadata = json!({
        "tool": "rune-run",
        "version": version,
        "bail": cli.bail,
        "timeout_seconds": cli.timeout_secs,
        "iterations": iterations,
        "stopped_early": executions < planned,
        "collection": { "requests": preview.requests.len() },
        "dataset": dataset_json,
        "expectations": {
            "status": cli.expect_status.as_ref().map(|s| s.json()),
            "body_contains_count": cli.expect_body_contains.len(),
        },
        "warnings": warnings,
        "summary": {
            "executions": executions,
            "passed": passed_count,
            "failed": failed_count,
        },
    });
    Ok(Report {
        passed: failed_count == 0,
        metadata,
        results,
    })
}

// ------------------------------------------------------------------ text care

fn safe_text(text: &str, max_chars: usize) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(max_chars)
        .collect::<String>()
        .trim()
        .to_string()
}

fn safe_label(text: &str) -> String {
    let cleaned = safe_text(text, 120);
    if cleaned.is_empty() {
        "untitled request".into()
    } else {
        cleaned
    }
}

fn safe_folder(text: &str) -> String {
    safe_text(text, 200)
}

fn safe_method(text: &str) -> String {
    // Match the importer's length limit and the transport's method parser.
    // An invalid label must never echo part of a URL, header or other input.
    if text.len() <= 64 && reqwest::Method::from_bytes(text.as_bytes()).is_ok() {
        text.to_owned()
    } else {
        "invalid".into()
    }
}

fn sanitize_error(text: &str) -> String {
    let cleaned = safe_text(text, 300);
    if cleaned.is_empty() {
        "request failed".into()
    } else {
        cleaned
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap as Map;

    fn os_args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    fn test_cli(expect_status: Option<StatusExpectation>, needles: Vec<String>) -> Cli {
        Cli {
            collection: PathBuf::from("collection.json"),
            data: None,
            iterations: None,
            timeout_secs: 5,
            bail: false,
            expect_status,
            expect_body_contains: needles,
        }
    }

    fn run_cli(args: &[&str]) -> Cli {
        match parse_args(&os_args(args)).expect("args parse") {
            CliOutcome::Run(cli) => *cli,
            other => panic!("expected run outcome, got {other:?}"),
        }
    }

    #[test]
    fn help_and_version_are_recognized() {
        assert!(matches!(
            parse_args(&os_args(&["--help"])).unwrap(),
            CliOutcome::Help
        ));
        assert!(matches!(
            parse_args(&os_args(&["-h"])).unwrap(),
            CliOutcome::Help
        ));
        assert!(matches!(
            parse_args(&os_args(&["--version"])).unwrap(),
            CliOutcome::Version
        ));
        assert!(matches!(
            parse_args(&os_args(&["-V"])).unwrap(),
            CliOutcome::Version
        ));
    }

    #[test]
    fn flags_accept_equals_and_space_forms_and_repeat_body_assertions() {
        let cli = run_cli(&[
            "coll.json",
            "--timeout=7",
            "--bail",
            "--iterations",
            "3",
            "--expect-body-contains=hello",
            "--expect-body-contains",
            "world",
            "--expect-status=200-299",
            "--dataset",
            "rows.json",
        ]);
        assert_eq!(cli.collection, PathBuf::from("coll.json"));
        assert_eq!(cli.data, Some(PathBuf::from("rows.json")));
        assert_eq!(cli.timeout_secs, 7);
        assert!(cli.bail);
        assert_eq!(cli.iterations, Some(3));
        assert_eq!(
            cli.expect_body_contains,
            vec!["hello".to_string(), "world".to_string()]
        );
        assert_eq!(cli.expect_status, Some(StatusExpectation::Range(200, 299)));
    }

    #[test]
    fn usage_errors_reject_unknown_duplicates_and_missing_values() {
        let unknown = parse_args(&os_args(&["--bogus=TOPSECRET", "coll.json"])).unwrap_err();
        assert!(unknown.contains("unknown option"), "{unknown}");
        assert!(!unknown.contains("TOPSECRET"), "{unknown}");

        let duplicate =
            parse_args(&os_args(&["coll.json", "--timeout", "1", "--timeout=2"])).unwrap_err();
        assert!(duplicate.contains("--timeout"), "{duplicate}");

        let missing = parse_args(&os_args(&["coll.json", "--timeout"])).unwrap_err();
        assert!(missing.contains("requires a value"), "{missing}");

        let extra = parse_args(&os_args(&["a.json", "b.json"])).unwrap_err();
        assert!(extra.contains("exactly one"), "{extra}");

        let none = parse_args(&os_args(&["--bail"])).unwrap_err();
        assert!(none.contains("missing collection path"), "{none}");

        let bad_iterations = parse_args(&os_args(&["coll.json", "--iterations", "0"])).unwrap_err();
        assert!(bad_iterations.contains("--iterations"), "{bad_iterations}");
    }

    #[test]
    fn expect_status_parsing_accepts_codes_and_ranges_only() {
        assert_eq!(
            parse_status_expectation("200").unwrap(),
            StatusExpectation::Exact(200)
        );
        assert_eq!(
            parse_status_expectation(" 204 ").unwrap(),
            StatusExpectation::Exact(204)
        );
        assert_eq!(
            parse_status_expectation("200-299").unwrap(),
            StatusExpectation::Range(200, 299)
        );
        for bad in ["", "99", "600", "299-200", "2xx", "200-", "-200", "abc"] {
            assert!(
                parse_status_expectation(bad).is_err(),
                "expected rejection of {bad:?}"
            );
        }
        assert!(StatusExpectation::Range(200, 299).contains(299));
        assert!(!StatusExpectation::Range(200, 299).contains(300));
    }

    #[test]
    fn report_preserves_only_valid_bounded_method_tokens() {
        let token = "MiXeD-v2".repeat(8);
        assert_eq!(safe_method(&token), token);
        for invalid in [
            "",
            "GET\r\nX-Key: private",
            "http://private",
            &"a".repeat(65),
        ] {
            assert_eq!(safe_method(invalid), "invalid");
        }
    }

    #[test]
    fn dataset_rows_become_scalar_variables() {
        let rows =
            parse_dataset(r#"[{"name":"Ada","n":42,"ok":true,"empty":null,"ratio":1.5}]"#).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["name"], "Ada");
        assert_eq!(rows[0]["n"], "42");
        assert_eq!(rows[0]["ok"], "true");
        assert_eq!(rows[0]["empty"], "");
        assert_eq!(rows[0]["ratio"], "1.5");
    }

    #[test]
    fn dataset_rejects_bad_shapes_without_echoing_values() {
        let nested = parse_dataset(r#"[{"token":{"deep":"NESTED_SECRET"}}]"#).unwrap_err();
        assert!(nested.contains("scalar"), "{nested}");
        assert!(!nested.contains("NESTED_SECRET"), "{nested}");

        assert!(parse_dataset(r#"{"name":"Ada"}"#).is_err());
        assert!(parse_dataset(r#"[["Ada"]]"#).is_err());
        assert!(parse_dataset("[]").is_err());
        assert!(parse_dataset(r#"[{"{{bad}}":"x"}]"#).is_err());
        assert!(parse_dataset("not json").is_err());
        assert!(parse_dataset(r#"[{"id":"1"," id ":"2"}]"#).is_err());
        assert!(parse_dataset(r#"[{"id":"1","id":"2"}]"#).is_err());
        assert!(parse_dataset(r#"[{},[]]"#).unwrap_err().contains("row 2"));
    }

    #[test]
    fn assertions_report_pass_fail_without_echoing_expected_body_text() {
        let cli = test_cli(
            Some(StatusExpectation::Range(200, 299)),
            vec!["needle-secret".to_string()],
        );
        let passing = evaluate_assertions(&cli, Some(201), Some("a needle-secret here"));
        assert!(passing.iter().all(|a| a["passed"] == json!(true)));
        let serialized = Value::Array(passing).to_string();
        assert!(!serialized.contains("needle-secret"), "{serialized}");

        let failing = evaluate_assertions(&cli, Some(500), Some("nothing relevant"));
        assert!(failing.iter().all(|a| a["passed"] == json!(false)));
        assert_eq!(failing[0]["actual"], json!(500));

        let absent = evaluate_assertions(&cli, None, None);
        assert!(absent[0]["actual"].is_null());
        assert!(absent.iter().all(|a| a["passed"] == json!(false)));
    }

    #[test]
    fn preflight_rejects_file_and_option_references_and_missing_variables() {
        let vars: Map<String, String> = Map::new();

        let mut binary = Request {
            url: "https://example.test/upload".into(),
            ..Default::default()
        };
        binary.body_kind = Body::Binary;
        binary.file_path = "/home/user/SECRET_PATH.bin".into();
        let err = preflight_error(&binary, &vars).expect("binary rejected");
        assert!(err.contains("binary"), "{err}");
        assert!(!err.contains("SECRET_PATH"), "{err}");

        let mut multipart = Request {
            body_kind: Body::Multipart,
            parts: vec![model::Part {
                name: "doc".into(),
                value: "/home/user/SECRET_PATH.bin".into(),
                file: true,
                enabled: true,
                ..Default::default()
            }],
            ..Default::default()
        };
        multipart.url = "https://example.test/upload".into();
        let err = preflight_error(&multipart, &vars).expect("multipart file rejected");
        assert!(err.contains("multipart"), "{err}");
        assert!(!err.contains("SECRET_PATH"), "{err}");

        let mut proxied = Request {
            url: "https://example.test".into(),
            ..Default::default()
        };
        proxied.options.proxy = "http://user:PROXY_SECRET@127.0.0.1:8080".into();
        let err = preflight_error(&proxied, &vars).expect("proxy rejected");
        assert!(!err.contains("PROXY_SECRET"), "{err}");

        let missing = Request {
            url: "https://{{absent_host}}/ping".into(),
            ..Default::default()
        };
        let err = preflight_error(&missing, &vars).expect("missing rejected");
        assert!(err.contains("absent_host"), "{err}");

        let plain = Request {
            url: "https://example.test/ping".into(),
            ..Default::default()
        };
        assert!(preflight_error(&plain, &vars).is_none());
    }

    #[test]
    fn inherited_folder_auth_and_dataset_override_resolve_together() {
        let collection = r#"{
          "info": {"name": "Api"},
          "variable": [{"key": "base", "value": "https://collection.test"}],
          "auth": {"type": "bearer", "bearer": [{"key": "token", "value": "{{token}}"}]},
          "item": [{
            "name": "Ping",
            "request": {"method": "GET", "url": "{{base}}/ping"}
          }]
        }"#;
        let preview = model::interchange::parse(collection).expect("collection parses");
        assert_eq!(preview.requests.len(), 1);
        let workspace = workspace_from_preview(&preview);

        let mut request = preview.requests[0].clone();
        workspace.resolve_auth(&mut request);
        assert_eq!(request.auth, model::Auth::Bearer);
        assert_eq!(request.auth_value, "{{token}}");

        let mut vars = workspace.vars_for(&request.folder);
        assert_eq!(vars["base"], "https://collection.test");
        vars.extend(Map::from([
            ("base".to_string(), "https://data.test".to_string()),
            ("token".to_string(), "from-dataset".to_string()),
        ]));
        assert!(request.missing(&vars).is_empty());
        assert_eq!(
            model::expand(&request.url, &vars).unwrap(),
            "https://data.test/ping"
        );
    }

    #[test]
    fn iteration_planning_cycles_dataset_rows() {
        let rows = vec![
            Map::from([("n".to_string(), "a".to_string())]),
            Map::from([("n".to_string(), "b".to_string())]),
        ];
        let mut cli = test_cli(None, vec![]);
        assert_eq!(total_iterations(&cli, rows.len()), 2);
        cli.iterations = Some(5);
        assert_eq!(total_iterations(&cli, rows.len()), 5);
        assert_eq!(dataset_row(&rows, 0).unwrap()["n"], "a");
        assert_eq!(dataset_row(&rows, 1).unwrap()["n"], "b");
        assert_eq!(dataset_row(&rows, 2).unwrap()["n"], "a");
        assert_eq!(dataset_row(&rows, 5).unwrap()["n"], "b");
        assert!(dataset_row(&[], 0).is_none());
    }

    #[test]
    fn script_presence_produces_a_warning_exactly_once() {
        let scripted: Value =
            serde_json::from_str(r#"{"item":[{"event":[{"listen":"test"}]}]}"#).unwrap();
        assert!(contains_event_key(&scripted));
        let plain: Value = serde_json::from_str(r#"{"item":[{"name":"Ping"}]}"#).unwrap();
        assert!(!contains_event_key(&plain));

        let added = collection_warnings(&["something unsupported".into()], true);
        assert!(
            added
                .iter()
                .any(|w| w.contains("scripts") && w.contains("not executed"))
        );

        let kept =
            collection_warnings(&["Postman scripts (events) were not imported".into()], true);
        assert_eq!(
            kept.iter()
                .filter(|w| w.to_ascii_lowercase().contains("script"))
                .count(),
            1
        );

        let quiet = collection_warnings(&[], false);
        assert!(quiet.is_empty());
    }

    #[test]
    fn loopback_execution_passes_and_report_omits_secrets() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (tx, rx) = mpsc::channel::<String>();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut wire: Vec<u8> = Vec::new();
            let mut chunk = [0u8; 1024];
            loop {
                match stream.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => {
                        wire.extend_from_slice(&chunk[..n]);
                        if wire.ends_with(b"\r\n\r\n") {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
            let _ = tx.send(String::from_utf8_lossy(&wire).into_owned());
            let body = "hello SECRET_BODY";
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nX-Trace: SECRET_HEADER\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(response.as_bytes());
        });

        let template = r#"{
          "info": {"name": "Loopback"},
          "auth": {"type": "bearer", "bearer": [{"key": "token", "value": "{{token}}"}]},
          "item": [{
            "name": "Ping",
            "request": {"method": "GET", "url": "__ADDR__/ping"}
          }]
        }"#;
        let collection = template.replace("__ADDR__", &format!("http://{address}"));
        let preview = model::interchange::parse(&collection).expect("collection parses");
        let workspace = workspace_from_preview(&preview);
        let client = transport::Client::new().unwrap();
        let cli = test_cli(
            Some(StatusExpectation::Exact(200)),
            vec!["hello".to_string()],
        );
        let row = Map::from([("token".to_string(), "test-token-value".to_string())]);

        let record = execute_one(
            &client,
            &cli,
            &workspace,
            &preview.requests[0],
            0,
            0,
            Some(&row),
        );
        assert!(record.passed);
        let record = serde_json::to_value(record).unwrap();
        assert_eq!(record["status"], json!(200));

        let wire = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("server saw the request");
        assert!(
            wire.to_ascii_lowercase()
                .contains("authorization: bearer test-token-value"),
            "wire lacked inherited bearer auth: {wire}"
        );

        let serialized = record.to_string();
        for secret in [
            "SECRET_BODY",
            "SECRET_HEADER",
            "test-token-value",
            "127.0.0.1",
        ] {
            assert!(
                !serialized.contains(secret),
                "report leaked {secret}: {serialized}"
            );
        }
    }
}
