//! Live response viewer for the current tab: status and metrics, Body and
//! Headers, preview modes, find/filter, and the timing inspector over
//! `ws.history`. Mirrors design/01 (completed response) and design/05
//! (inspector open).
//!
//! Bound each page by bytes and lines so even single-line JSON stays usable.
//! Hex, Base64 and lossy-text previews are generated a page at a time from
//! the captured bytes. Find reveals the selected match within its page.

mod events;
pub use events::Events;
mod explorer;
mod media;
pub use media::Media;
mod preview;

use crate::{State, fields, ui::*};
use preview::{
    B64_BYTES_PER_LINE, B64_PAGE_BYTES, EffectiveKind, HEX_BYTES_PER_LINE, HEX_PAGE_BYTES, Mode,
    PAGE_BYTES, PAGE_LINES, XPathError, align_down,
};
use std::{borrow::Cow, cell::RefCell, sync::Arc};

/// Bars shown in the timing chart (design/05: "Last 40 requests").
const HISTORY_BARS: usize = 40;

/// View-only state for the response pane, owned by the active tab as
/// `Tab.viewer`. Kept beside the older tab fields (`raw`, `find`, …) which
/// other modules still read; everything new lives here so a tab switch
/// never leaks one response's preview or search position into another.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Options {
    /// Requested preview mode (auto follows the response content).
    pub mode: Mode,
    /// Whether find matches case exactly.
    pub case_sensitive: bool,
    /// Current match (0-based) for next/previous navigation.
    pub match_index: usize,
    /// Fingerprint of query+case+mode+filter+response the match index was
    /// last synced for; a mismatch means "start again at the first match"
    /// without the view having to mutate state while rendering.
    pub match_stamp: u64,
    // Repeated navigation to a lone hit must also reveal it after manual scrolling.
    seek_generation: u64,
    /// Basic JSONPath filter (empty = inactive), applied in JSON previews.
    pub jsonpath: String,
    /// Bounded-subset XPath filter (empty = inactive), applied in XML
    /// previews.
    pub xpath: String,
    /// Whether the JSONPath/XPath filter row is open. An active filter
    /// always shows its row so a hidden query never changes the body.
    pub filter: bool,
    explorer: Option<explorer::Explorer>,
    open_event: Option<usize>,
    pub(crate) stream_offset: std::rc::Rc<std::cell::Cell<f32>>,
    cache: PreviewCache,
}

pub fn result(
    s: &State,
    cx: &rune::Cx<State>,
    overlays: &mut Vec<El>,
    available: f32,
    missing: &[String],
) -> El {
    let t = s.tab();
    if t.response.is_none()
        && let Some(Media::Events(events)) = &t.media
    {
        let mut bar = line(8.).h(32.).px(12.).fill(rgb(FIELD));
        if t.running.is_some() {
            bar = bar.children([
                dot(GREEN),
                bold("Streaming events", 13., GREEN),
                spacer(),
                button("Cancel", None)
                    .role("button")
                    .label("Cancel stream")
                    .focusable(true)
                    .press_on_return()
                    .on_press(|s: &mut State| s.send()),
            ]);
        } else {
            bar = bar.children([
                label(&t.error, 13., WARNING).min_w(0.).grow(1.).truncate(),
                button("Clear", None)
                    .role("button")
                    .label("Clear events")
                    .focusable(true)
                    .press_on_return()
                    .on_press(|s: &mut State| {
                        let tab = s.tab_mut();
                        tab.media = None;
                        tab.error.clear();
                        tab.viewer = Options::default();
                    }),
            ]);
        }
        return col()
            .grow(1.)
            .min_h(0.)
            .child(bar.child(expand_toggle(t.pane == crate::state::Pane::Response)))
            .child(events.view(&t.viewer, available < 670., t.running.is_some()));
    }
    if let Some(run) = &t.running {
        return pending(cx, &t.sent_as, run.started.elapsed());
    }
    if !t.error.is_empty() {
        return failed(s);
    }
    if let Some(response) = &t.response {
        return completed(s, response, overlays, available);
    }
    empty(s, missing)
}

// ---------------------------------------------------------------------------
// Small formatting helpers (all values come from the real response/history).
// ---------------------------------------------------------------------------

fn fmt_bytes(n: usize) -> String {
    if n < 1024 {
        format!("{n} B")
    } else if n < 1024 * 1024 {
        format!("{:.1} KB", n as f64 / 1024.)
    } else {
        format!("{:.1} MB", n as f64 / 1024. / 1024.)
    }
}

fn status_color(status: u16) -> Tone {
    match status {
        200..=299 => GREEN,
        300..=399 => GOLD,
        400..=499 => WARNING,
        _ => RED,
    }
}

fn status_el(r: &transport::Response, compact: bool) -> El {
    let color = status_color(r.status);
    let text = if r.reason.is_empty() {
        format!("{}", r.status)
    } else {
        format!("{} {}", r.status, r.reason)
    };
    let mark = if (200..=299).contains(&r.status) {
        icon("circle", 15., color)
    } else {
        dot(color)
    };
    let status = if compact {
        bold(&r.status.to_string(), 12., color).help(text)
    } else {
        bold(&text, 13., color).max_w(195.).truncate().help(&text)
    };
    line(if compact { 4. } else { 7. })
        .h(22.)
        .px(6.)
        .radius(5.)
        .fill(rgb(color).alpha(0.10))
        .children([mark, status])
}

fn header_value<'a>(r: &'a transport::Response, name: &str) -> Option<&'a str> {
    r.headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

fn content_type(r: &transport::Response) -> String {
    header_value(r, "content-type")
        .map(|v| v.split(';').next().unwrap_or(v).trim().to_owned())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "—".to_owned())
}

fn charset(r: &transport::Response) -> String {
    if let Some(ct) = header_value(r, "content-type") {
        for part in ct.split(';') {
            let lower = part.trim().to_ascii_lowercase();
            if let Some(v) = lower.strip_prefix("charset=") {
                return v.trim_matches('"').trim().to_ascii_uppercase();
            }
        }
    }
    if r.binary {
        "Binary".to_owned()
    } else {
        "UTF-8".to_owned()
    }
}

fn body_source(r: &transport::Response, raw: bool) -> &str {
    if raw {
        &r.raw
    } else {
        r.pretty.as_deref().unwrap_or(&r.raw)
    }
}

/// Whether the response declares a JSON media type (the transport only
/// pre-formats bodies up to 1 MiB, so a hint is needed for larger JSON).
fn is_json_content(r: &transport::Response) -> bool {
    let ct = content_type(r).to_ascii_lowercase();
    ct == "application/json" || ct.ends_with("+json")
}

/// Whether the response declares an XML media type.
fn is_xml_content(r: &transport::Response) -> bool {
    let ct = content_type(r).to_ascii_lowercase();
    ct == "text/xml" || ct == "application/xml" || ct.ends_with("+xml")
}

fn json_hint(r: &transport::Response) -> bool {
    r.pretty.is_some() || is_json_content(r)
}

/// Gutter width for `ui::code`: room for the largest line number, matching
/// the 40px gutter used for two digits in the design.
fn gutter_for(lines: usize) -> f32 {
    let digits = lines.to_string().len().max(2);
    24. + 8. * digits as f32
}

// ---------------------------------------------------------------------------
// Shared controls. Each one mutates the active tab (or, for copy, reads the
// active tab's response at press time so building a frame never clones a
// potentially multi-megabyte body just to be ready to copy it).
// ---------------------------------------------------------------------------

// A tab replaces Options on send/clear. Its response stays immutable for the
// lifetime of this cache. Keep one display and one search, including misses,
// and borrow the transport's raw/pretty text instead of retaining another copy.
#[derive(Default)]
struct PreviewCache(RefCell<Option<CachedDisplay>>);

impl Clone for PreviewCache {
    fn clone(&self) -> Self {
        Self::default()
    }
}

// Rendering must not change logical tab equality or expose a body via Debug.
impl PartialEq for PreviewCache {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl std::fmt::Debug for PreviewCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PreviewCache")
    }
}

struct CachedDisplay {
    mode: Mode,
    raw: bool,
    path: String,
    prepared: Arc<Prepared>,
    search: Option<Arc<Search>>,
}

struct Search {
    query: String,
    stamp: u64,
    case_sensitive: bool,
    hits: Vec<preview::Hit>,
    truncated: bool,
}

enum PrepKind {
    Source,
    Text(String),
    Hex,
    Base64,
    LossyText,
}

enum JOutcome {
    Matches { count: usize, truncated: bool },
    NoMatch,
    Invalid(String),
    NotJson,
    TooLarge,
}

enum XOutcome {
    Matches { count: usize, truncated: bool },
    NoMatch,
    InvalidPath(String),
    InvalidXml(String),
    TooLarge,
}

struct Prepared {
    kind: PrepKind,
    effective: EffectiveKind,
    /// Why the effective kind differs from what was asked for, if it does.
    note: Option<String>,
    jsonpath: Option<JOutcome>,
    xpath: Option<XOutcome>,
}

fn prepare_body(r: &transport::Response, t: &crate::state::Tab) -> Arc<Prepared> {
    let effective = preview::resolve_mode(t.viewer.mode, r.binary, json_hint(r), is_xml_content(r));
    let path = match effective {
        EffectiveKind::Xml => t.viewer.xpath.trim(),
        EffectiveKind::Json => t.viewer.jsonpath.trim(),
        _ => "",
    };
    let mut cache = t.viewer.cache.0.borrow_mut();
    if let Some(entry) = cache.as_ref()
        && entry.mode == t.viewer.mode
        && entry.raw == t.raw
        && entry.path == path
        && entry.prepared.effective == effective
    {
        return entry.prepared.clone();
    }
    let prepared = Arc::new(build_display(r, t, effective));
    *cache = Some(CachedDisplay {
        mode: t.viewer.mode,
        raw: t.raw,
        path: path.to_owned(),
        prepared: prepared.clone(),
        search: None,
    });
    prepared
}

fn build_display(
    r: &transport::Response,
    t: &crate::state::Tab,
    effective: EffectiveKind,
) -> Prepared {
    let requested = t.viewer.mode;

    let mut note = None;
    let mut jsonpath = None;
    let mut xpath = None;
    let kind = match effective {
        EffectiveKind::Hex => {
            if matches!(requested, Mode::Json | Mode::Xml) {
                note = Some("Binary body — showing hex".to_owned());
            }
            PrepKind::Hex
        }
        EffectiveKind::Base64 => PrepKind::Base64,
        EffectiveKind::TextLossy => {
            note = Some("Binary shown as lossy text".to_owned());
            PrepKind::LossyText
        }
        EffectiveKind::Text => {
            if requested == Mode::Json {
                note = Some("Not JSON — showing raw text".to_owned());
            }
            PrepKind::Source
        }
        EffectiveKind::Xml => {
            let path = t.viewer.xpath.trim();
            if path.is_empty() {
                match preview::format_xml_document(&r.raw) {
                    Ok(formatted) => PrepKind::Text(formatted),
                    Err(msg) => {
                        note = Some(if r.raw.len() > preview::MAX_XML_BYTES {
                            "XML too large to parse — showing raw text".to_owned()
                        } else {
                            "Not XML — showing raw text".to_owned()
                        });
                        xpath = Some(XOutcome::InvalidXml(msg));
                        PrepKind::Source
                    }
                }
            } else {
                match preview::eval_xpath(&r.raw, path) {
                    Err(XPathError::InvalidPath(msg)) => {
                        xpath = Some(XOutcome::InvalidPath(msg));
                        PrepKind::Source
                    }
                    Err(XPathError::InvalidXml(msg)) => {
                        note = Some(if r.raw.len() > preview::MAX_XML_BYTES {
                            "XML too large to parse — showing raw text".to_owned()
                        } else {
                            "Not XML — showing raw text".to_owned()
                        });
                        xpath = Some(XOutcome::InvalidXml(msg));
                        PrepKind::Source
                    }
                    Ok(matches) if matches.values.is_empty() => {
                        xpath = Some(if matches.truncated {
                            XOutcome::TooLarge
                        } else {
                            XOutcome::NoMatch
                        });
                        PrepKind::Text(String::new())
                    }
                    Ok(matches) => {
                        xpath = Some(XOutcome::Matches {
                            count: matches.values.len(),
                            truncated: matches.truncated,
                        });
                        PrepKind::Text(preview::format_xpath_matches(&matches.values))
                    }
                }
            }
        }
        EffectiveKind::Json => {
            let path = t.viewer.jsonpath.trim();
            if path.is_empty() {
                PrepKind::Source
            } else {
                match serde_json::from_str::<serde_json::Value>(&r.raw) {
                    Err(_) => {
                        jsonpath = Some(JOutcome::NotJson);
                        PrepKind::Source
                    }
                    Ok(value) => match preview::eval_jsonpath_value(&value, path) {
                        Err(e) => {
                            jsonpath = Some(JOutcome::Invalid(e));
                            PrepKind::Source
                        }
                        Ok(matches) if matches.values.is_empty() => {
                            jsonpath = Some(JOutcome::NoMatch);
                            PrepKind::Text(String::new())
                        }
                        Ok(matches) => match preview::format_jsonpath_matches(&matches.values) {
                            Some(text) => {
                                jsonpath = Some(JOutcome::Matches {
                                    count: matches.values.len(),
                                    truncated: matches.truncated,
                                });
                                PrepKind::Text(text)
                            }
                            None => {
                                jsonpath = Some(JOutcome::TooLarge);
                                PrepKind::Text(String::new())
                            }
                        },
                    },
                }
            }
        }
    };
    Prepared {
        kind,
        effective,
        note,
        jsonpath,
        xpath,
    }
}

impl Prepared {
    fn copy_available(&self, t: &crate::state::Tab) -> bool {
        match self.effective {
            EffectiveKind::Json if !t.viewer.jsonpath.trim().is_empty() => {
                matches!(self.jsonpath, Some(JOutcome::Matches { .. }))
            }
            EffectiveKind::Xml if !t.viewer.xpath.trim().is_empty() => {
                matches!(self.xpath, Some(XOutcome::Matches { .. }))
            }
            _ => true,
        }
    }

    fn text<'a>(&'a self, r: &'a transport::Response, raw: bool) -> &'a str {
        match &self.kind {
            PrepKind::Source => body_source(r, raw || self.effective != EffectiveKind::Json),
            PrepKind::Text(text) => text,
            _ => unreachable!("generated previews use source bytes"),
        }
    }
}

fn search_body(t: &crate::state::Tab, r: &transport::Response) -> Arc<Search> {
    let prep = prepare_body(r, t);
    let mut cache = t.viewer.cache.0.borrow_mut();
    let entry = cache.as_mut().unwrap();
    let query = &t.search;
    let case_sensitive = t.viewer.case_sensitive;
    if let Some(search) = &entry.search
        && search.query == *query
        && search.case_sensitive == case_sensitive
    {
        return search.clone();
    }
    let (hits, truncated) = match prep.kind {
        PrepKind::Source | PrepKind::Text(_) => {
            preview::find_text_page_starts(prep.text(r, t.raw), query, case_sensitive)
        }
        PrepKind::Hex => preview::find_hex_page_starts(r.body_bytes(), query, case_sensitive),
        PrepKind::Base64 => preview::find_base64_page_starts(r.body_bytes(), query, case_sensitive),
        PrepKind::LossyText => {
            preview::find_lossy_page_starts(r.body_bytes(), query, case_sensitive)
        }
    };
    let search = Arc::new(Search {
        query: query.clone(),
        stamp: stamp_for(t, r),
        case_sensitive,
        hits,
        truncated,
    });
    entry.search = Some(search.clone());
    search
}

/// The full text `Copy response` puts on the clipboard for the current
/// preview (filtered JSON, hex dump or Base64 included). Built only at
/// press time, never while building a frame.
fn full_copy_text(t: &crate::state::Tab, r: &transport::Response) -> Option<String> {
    if r.body_bytes().is_empty() {
        return None;
    }
    let prep = prepare_body(r, t);
    if !prep.copy_available(t) {
        return None;
    }
    match prep.kind {
        PrepKind::Source | PrepKind::Text(_) => {
            let text = prep.text(r, t.raw);
            (!text.is_empty()).then(|| text.to_owned())
        }
        PrepKind::Hex => Some(preview::hex_all(r.body_bytes())),
        PrepKind::Base64 => Some(preview::base64_all(r.body_bytes())),
        PrepKind::LossyText => Some(preview::lossy_all(r.body_bytes())),
    }
}

/// Cheap fingerprint of everything that determines the match list, so a
/// stale `match_index` (new response, edited query, another mode) is
/// recognised instead of pointing into the middle of the new matches.
fn stamp_for(t: &crate::state::Tab, r: &transport::Response) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |bytes: &[u8]| {
        for &b in bytes {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    mix(t.search.as_bytes());
    mix(&[
        u8::from(t.viewer.case_sensitive),
        t.viewer.mode as u8,
        u8::from(t.raw),
    ]);
    mix(t.viewer.jsonpath.as_bytes());
    mix(t.viewer.xpath.as_bytes());
    mix(&r.status.to_le_bytes());
    mix(&r.bytes.to_le_bytes());
    let body = r.body_bytes();
    mix(&body.len().to_le_bytes());
    mix(&body[..body.len().min(128)]);
    if body.len() > 128 {
        mix(&body[body.len().saturating_sub(64)..]);
    }
    hash
}

/// The match shown as current: the synced index when it still belongs to
/// this query/response, otherwise the first match.
fn effective_match_index(stored: usize, stamp_ok: bool, total: usize) -> usize {
    if total == 0 {
        0
    } else if stamp_ok {
        stored.min(total - 1)
    } else {
        0
    }
}

impl Search {
    fn current(&self, t: &crate::state::Tab) -> Option<usize> {
        let stored = effective_match_index(
            t.viewer.match_index,
            t.viewer.match_stamp == self.stamp,
            self.hits.len(),
        );
        if self.hits.get(stored).is_some_and(|hit| hit.page == t.page) {
            return Some(stored);
        }
        let first = self.hits.partition_point(|hit| hit.page < t.page);
        (self.hits.get(first).is_some_and(|hit| hit.page == t.page)).then_some(first)
    }
}

enum Seek {
    First,
    Step(i32),
}

/// Move the body page to the first (or next/previous, wrapping) match.
/// Read the match list from the live tab so button closures never
/// capture a stale, potentially large match list.
fn seek_match(s: &mut State, seek: Seek) {
    let t = s.tab();
    let Some(r) = &t.response else { return };
    if t.headers || !t.find || t.search.is_empty() {
        return;
    }
    let search = search_body(t, r);
    let hits = &search.hits;
    if hits.is_empty() {
        s.tab_mut().page = 0;
        return;
    }
    let index = match seek {
        Seek::First => 0,
        Seek::Step(step) => {
            let len = hits.len();
            match search.current(t) {
                Some(current) => (current as i64 + i64::from(step)).rem_euclid(len as i64) as usize,
                None => {
                    // Manually paged to a page with no match. Resume in the
                    // requested direction from that page, wrapping as usual.
                    let next = hits.partition_point(|hit| hit.page < t.page);
                    if step < 0 {
                        (next + len - 1) % len
                    } else {
                        next % len
                    }
                }
            }
        }
    };
    let t = s.tab_mut();
    t.viewer.match_index = index;
    t.viewer.match_stamp = search.stamp;
    t.viewer.seek_generation = t.viewer.seek_generation.wrapping_add(1);
    t.page = hits[index].page;
}

/// Forget any synced match position (the next sync starts at match one).
fn reset_match(t: &mut crate::state::Tab) {
    t.viewer.match_index = 0;
    t.viewer.match_stamp = 0;
}

fn search_toggle(active: bool, compact: bool) -> El {
    let what = if active {
        "Close find"
    } else {
        "Find in response"
    };
    tool("search", "Find", active, compact)
        .role("button")
        .focusable(true)
        .label(what)
        .help(key_hint!("Find in response  ", "F"))
        .on_press(|s: &mut State, tx: &mut rune::Tx| {
            let t = s.tab_mut();
            t.find = !t.find;
            if t.find {
                tx.focus("viewer-find", true);
            } else {
                t.search.clear();
                reset_match(t);
            }
        })
}

fn copy_body(t: &crate::state::Tab, prep: &Prepared, compact: bool) -> El {
    let help = match prep.effective {
        EffectiveKind::Xml if !t.viewer.xpath.trim().is_empty() => "Copy filtered XML",
        EffectiveKind::Json if !t.viewer.jsonpath.trim().is_empty() => "Copy filtered JSON",
        EffectiveKind::Hex => "Copy hex dump",
        EffectiveKind::Base64 => "Copy Base64",
        EffectiveKind::Xml => "Copy XML",
        _ => "Copy response",
    };
    tool("copy", "Copy", false, compact)
        .disabled(!prep.copy_available(t))
        .role("button")
        .focusable(true)
        .label(help)
        .help(help)
        .on_press(|s: &mut State, tx: &mut rune::Tx| {
            let text = {
                let t = s.tab();
                t.response.as_ref().and_then(|r| full_copy_text(t, r))
            };
            if let Some(text) = text {
                tx.copy(text);
            }
        })
}

fn copy_headers() -> El {
    icon("copy", 15., MUT)
        .role("button")
        .focusable(true)
        .label("Copy headers")
        .on_press(|s: &mut State, tx: &mut rune::Tx| {
            let t = s.tab();
            if let Some(r) = &t.response {
                let mut text = String::new();
                for (name, value) in &r.headers {
                    text.push_str(name);
                    text.push_str(": ");
                    text.push_str(value);
                    text.push('\n');
                }
                if text.ends_with('\n') {
                    text.pop();
                }
                if !text.is_empty() {
                    tx.copy(text);
                }
            }
        })
}

/// What find is searching, which decides whether next/previous
/// navigation applies (body) or rows are simply filtered (headers).
enum FindCtx {
    Body {
        current: Option<usize>,
        total: usize,
        truncated: bool,
    },
    Headers {
        total: usize,
    },
}

fn case_toggle(active: bool, is_body: bool) -> El {
    let mut item = row()
        .h(25.)
        .px(7.)
        .center()
        .radius(6.)
        .border(1., rgb(FIELD_EDGE))
        .child(caption("Aa", 12., 600., if active { INK } else { MUT }));
    if active {
        item = item.fill(rgb(SEGMENT));
    }
    item.role("button")
        .focusable(true)
        .press_on_return()
        .label("Match case")
        .help("Match case")
        .on_press(move |s: &mut State| {
            {
                let t = s.tab_mut();
                t.viewer.case_sensitive = !t.viewer.case_sensitive;
                reset_match(t);
            }
            if is_body {
                seek_match(s, Seek::First);
            }
        })
}

fn find_bar(s: &State, ctx: FindCtx) -> El {
    let t = s.tab();
    let is_body = matches!(ctx, FindCtx::Body { .. });
    let mut field_row = row()
        .grow(1.)
        .min_w(0.)
        .h(25.)
        .px(9.)
        .gap(8.)
        .items_center()
        .radius(6.)
        .fill(rgb(FIELD))
        .border(1., rgb(FIELD_EDGE))
        .child(icon("search", 14., MUT))
        .child(fields::input(
            s,
            "viewer-find",
            &t.search,
            "Find in response",
            move |s: &mut State, value: String| {
                {
                    let t = s.tab_mut();
                    t.search = value;
                    t.page = 0;
                    reset_match(t);
                }
                if is_body {
                    seek_match(s, Seek::First);
                }
            },
        ));
    if !t.search.is_empty() {
        let count = match &ctx {
            FindCtx::Body {
                current,
                total,
                truncated,
            } => {
                if *total == 0 {
                    "No matches".to_owned()
                } else {
                    format!(
                        "{}/{}{}",
                        current.map_or_else(|| "–".to_owned(), |n| n.to_string()),
                        total,
                        if *truncated { "+" } else { "" }
                    )
                }
            }
            FindCtx::Headers { total } => match total {
                0 => "No matches".to_owned(),
                1 => "1 match".to_owned(),
                n => format!("{n} matches"),
            },
        };
        field_row = field_row.child(caption(&count, 12., 500., MUT).key("viewer-find-count"));
    }
    field_row = field_row.child(case_toggle(t.viewer.case_sensitive, is_body));
    if matches!(ctx, FindCtx::Body { total: 1.., .. }) {
        let nav = |title: &'static str, step: i32| {
            button(title, None)
                .key(format!("viewer-find-{step}"))
                .role("button")
                .focusable(true)
                .press_on_return()
                .label(if step < 0 {
                    "Previous match"
                } else {
                    "Next match"
                })
                .on_press(move |s: &mut State| seek_match(s, Seek::Step(step)))
        };
        field_row = field_row.child(nav("Prev", -1)).child(nav("Next", 1));
    }
    line(8.)
        .key("response-find-bar")
        .px(14.)
        .h(36.)
        .border_sides([0., 0., 1., 0.], rgb(EDGE))
        .children([
            field_row,
            row()
                .size(25., 25.)
                .center()
                .role("button")
                .focusable(true)
                .press_on_return()
                .label("Close find")
                .child(icon("x", 15., MUT))
                .on_press(|s: &mut State| {
                    let t = s.tab_mut();
                    t.find = false;
                    t.search.clear();
                    reset_match(t);
                }),
        ])
}

fn format_toggle(t: &crate::state::Tab, can_browse: bool) -> El {
    let browsing = can_browse && t.viewer.explorer.is_some();
    let option = |name: &str, value: bool| {
        segment(name, !browsing && value == t.raw)
            .role("button")
            .focusable(true)
            .press_on_return()
            .label(if value { "Raw view" } else { "Pretty view" })
            .on_press(move |s: &mut State| {
                {
                    let t = s.tab_mut();
                    t.viewer.explorer = None;
                    t.raw = value;
                    t.page = 0;
                    reset_match(t);
                }
                seek_match(s, Seek::First);
            })
    };
    let mut items = vec![option("Pretty", false), option("Raw", true)];
    if can_browse {
        items.push(
            segment("Explore", browsing)
                .key("explore-json")
                .role("button")
                .label("Explore JSON")
                .help("Browse objects and arrays, copy values and paths")
                .focusable(true)
                .press_on_return()
                .on_press(|s: &mut State| {
                    let t = s.tab_mut();
                    t.viewer.explorer = t
                        .response
                        .as_ref()
                        .and_then(|r| explorer::Explorer::parse(&r.raw));
                    if t.viewer.explorer.is_none() {
                        s.notify("Explore requires a JSON object or array.");
                    }
                }),
        );
    }
    segmented(items)
}

pub(crate) const MODES: [Mode; 6] = [
    Mode::Auto,
    Mode::Json,
    Mode::Xml,
    Mode::Text,
    Mode::Hex,
    Mode::Base64,
];

/// One dropdown replaces the six-button strip. Auto names what it resolved
/// to, so the separate kind label is no longer needed.
fn mode_picker(s: &State, effective: EffectiveKind, overlays: &mut Vec<El>) -> El {
    const KEY: &str = "viewer-mode";
    let requested = s.tab().viewer.mode;
    let titles: Vec<String> = MODES
        .iter()
        .map(|mode| match mode {
            Mode::Auto => format!(
                "Auto · {}",
                s.tab()
                    .media
                    .as_ref()
                    .filter(|_| !s.tab().find)
                    .and_then(Media::title)
                    .unwrap_or_else(|| effective.label())
            ),
            _ => mode.label(false).to_owned(),
        })
        .collect();
    let options: Vec<&str> = titles.iter().map(String::as_str).collect();
    let current = MODES.iter().position(|m| *m == requested).unwrap_or(0);
    let open = s.fields.menu == Some(KEY);
    rune_kit::Select::new(KEY, &options)
        .current(Some(options[current]))
        .label("Preview format")
        .open(open)
        .placement(rune_kit::Placement::BottomStart)
        .on_toggle(move |s: &mut State| s.fields.menu = (!open).then_some(KEY))
        .on_close(|s: &mut State| s.fields.menu = None)
        .on_choose(|s: &mut State, chosen, tx| {
            tx.instant();
            s.fields.menu = None;
            let mode = MODES
                .into_iter()
                .find(|m| *m != Mode::Auto && chosen == m.label(false))
                .unwrap_or(Mode::Auto);
            {
                let t = s.tab_mut();
                t.viewer.mode = mode;
                t.viewer.explorer = None;
                t.page = 0;
                reset_match(t);
            }
            seek_match(s, Seek::First);
        })
        .build(crate::ui::neutral_kit(), overlays)
}

fn tool(glyph: &str, title: &str, active: bool, compact: bool) -> El {
    let color = if active { PRIMARY } else { SOFT };
    line(5.)
        .h(26.)
        .px(5.)
        .radius(5.)
        .hover_fill(rgb(HOVER))
        .child(icon(glyph, 15., color))
        .children((!compact).then(|| bold(title, 12., color)))
}

/// Closing the filter clears the query so a hidden filter cannot change the body.
fn filter_toggle(open: bool, xml: bool, compact: bool) -> El {
    let (what, field) = if xml {
        ("XPath filter", "viewer-xpath")
    } else {
        ("JSONPath filter", "viewer-jsonpath")
    };
    tool(
        "filter",
        if xml { "XPath" } else { "JSONPath" },
        open,
        compact,
    )
    .key("viewer-filter")
    .role("button")
    .focusable(true)
    .press_on_return()
    .label(what)
    .help(what)
    .on_press(move |s: &mut State, tx: &mut rune::Tx| {
        tx.instant();
        {
            let t = s.tab_mut();
            t.viewer.filter = !open;
            if open {
                t.viewer.jsonpath.clear();
                t.viewer.xpath.clear();
                t.page = 0;
                reset_match(t);
            }
        }
        if open {
            seek_match(s, Seek::First);
        } else {
            tx.focus(field, true);
        }
    })
}

/// Send while idle, cancel while running: `State::send` toggles.
fn cancel_button() -> El {
    line(8.)
        .h(32.)
        .px(9.)
        .radius(6.)
        .hover_fill(rgb(HOVER))
        .role("button")
        .label("Cancel pending request")
        .focusable(true)
        .focus_ring(2., -1., rgb(PRIMARY))
        .press_on_return()
        .on_press(State::send)
        .child(caption("Cancel", 13., 500., SOFT))
        .child(keycap("Esc"))
}

// ---------------------------------------------------------------------------
// Headings.
// ---------------------------------------------------------------------------

fn simple_head(right: El) -> El {
    line(18.)
        .px(12.)
        .h(30.)
        .fill(rgb(FIELD))
        .border_sides([0., 0., 1., 0.], rgb(EDGE))
        .children([bold("Response", 12., INK), spacer(), right])
}

fn inspector_toggle(open: bool, compact: bool) -> El {
    line(5.)
        .px(4.)
        .h(32.)
        .center()
        .key("inspector")
        .role("button")
        .focusable(true)
        .label("Toggle inspector")
        .help(key_hint!("Show or hide response timings  ", "Shift+I"))
        .child(icon("clock", 16., if open { PRIMARY } else { MUT }))
        .children((!compact).then(|| bold("Timings", 12., if open { PRIMARY } else { SOFT })))
        .press_on_return()
        .on_press(State::toggle_timings)
}

fn expand_toggle(expanded: bool) -> El {
    let what = if expanded {
        "Collapse response"
    } else {
        "Expand response"
    };
    row()
        .w(24.)
        .h(32.)
        .center()
        .press_on_return()
        .key("expand")
        .role("button")
        .focusable(true)
        .label(what)
        .help(what)
        .child(icon("expand", 15., if expanded { INK } else { MUT }))
        .on_press(|s: &mut State| {
            let t = s.tab_mut();
            t.pane = if t.pane == crate::state::Pane::Response {
                crate::state::Pane::Split
            } else {
                crate::state::Pane::Response
            };
        })
}

fn heading(s: &State, r: &transport::Response, overlays: &mut Vec<El>, available: f32) -> El {
    let t = s.tab();
    let compact = available < 920.;
    // The request was edited after this response was sent: say so where the
    // status is read, not only in the inspector.
    let stale = t.sent_as.ends_with("earlier draft").then(|| {
        let why =
            "This response is from an earlier version of the request. Send again to refresh it.";
        let chip = line(5.)
            .h(20.)
            .px(if compact { 5. } else { 7. })
            .radius(4.)
            .fill(rgb(VAR_BG))
            .key("response-stale")
            .child(icon("clock", 12., GOLD))
            .help(why)
            .label(why);
        if compact {
            chip
        } else {
            chip.child(caption("Request changed", 11., 500., GOLD))
        }
    });
    let metrics = line(if compact { 7. } else { 10. })
        .children(stale)
        .children([
            status_el(r, compact),
            divider(),
            caption(&fmt_ms(r.elapsed_ms), 12., 500., SOFT),
            divider(),
            caption(&fmt_bytes(r.bytes), 12., 500., SOFT),
        ]);
    line(if compact { 10. } else { 18. })
        .px(if compact { 9. } else { 12. })
        .h(32.)
        .fill(rgb(FIELD))
        .border_sides([0., 0., 1., 0.], rgb(EDGE))
        .children([
            tab("Body", !t.headers, None)
                .key("response-body-tab")
                .role("button")
                .focusable(true)
                .on_press(|s: &mut State| {
                    let t = s.tab_mut();
                    t.headers = false;
                    if t.viewer.match_stamp == 0 {
                        seek_match(s, Seek::First);
                    }
                }),
            tab(
                "Headers",
                t.headers,
                Some(badge(&r.headers.len().to_string())),
            )
            .key("response-headers-tab")
            .role("button")
            .focusable(true)
            .on_press(|s: &mut State| s.tab_mut().headers = true),
            spacer(),
            metrics,
            line(if compact { 7. } else { 10. }).children([
                crate::responses::trigger(s, overlays, compact),
                divider(),
                inspector_toggle(t.inspector, compact),
                expand_toggle(t.pane == crate::state::Pane::Response),
            ]),
        ])
}

// ---------------------------------------------------------------------------
// Completed response: payload plus the optional inspector (design/01 + /05).
// ---------------------------------------------------------------------------

fn completed(s: &State, r: &transport::Response, overlays: &mut Vec<El>, available: f32) -> El {
    let t = s.tab();
    let payload = if t.inspector && available < 765. {
        spacer()
    } else if t.headers {
        headers_view(s, r)
    } else {
        body_view(
            s,
            r,
            available - if t.inspector { 290. } else { 0. },
            overlays,
        )
    };
    let mut content = row().grow(1.).min_h(0.).child(payload);
    if t.inspector {
        content = content.child(
            panel(s, r)
                .w(if available < 765. { available } else { 290. })
                .key("timing-panel"),
        );
    }
    let mut result = col()
        .grow(1.)
        .min_h(0.)
        .child(heading(s, r, overlays, available));
    if let Some(destination) = r.redirect.as_ref() {
        let location = destination.clone();
        result=result.child(line(10.).key("redirect").h(34.).px(14.)
          .child(label("Location",12.,MUT)).child(mono(destination,12.,INK).grow(1.).min_w(0.).truncate_middle())
          .child(button("Open as new GET",Some("arrow")).role("button").focusable(true).press_on_return()
            .on_press(move|s:&mut State|{
                s.new_tab();s.edit(|r|r.set_url(location.clone()));
                s.notify("Review this redirect before sending. Original headers and authorization were excluded.");
            })));
    }
    result.child(content)
}

fn centered_message(glyph: Option<El>, title: &str, detail: &str) -> El {
    let mut center = col().grow(1.).min_h(0.).w_full().gap(7.).center();
    if let Some(g) = glyph {
        center = center.child(g.mb(11.));
    }
    center
        .child(bold(title, 15., INK))
        .child(label(detail, 13., MUT))
}

fn truncated_bar(r: &transport::Response) -> El {
    let msg = format!(
        "Truncated at the preview limit — {} captured.",
        fmt_bytes(r.body_bytes().len())
    );
    line(8.)
        .px(14.)
        .h(28.)
        .children([icon("warn", 14., WARNING), label(&msg, 12., WARNING)])
}

fn page_note(start: usize, end: usize, total: usize, unit: &str) -> El {
    let mut bar = line(10.).h(32.).px(14.).children([
        label(
            &format!("{unit} {}–{} of {}", start + 1, end, total),
            12.,
            MUT,
        ),
        spacer(),
    ]);
    if start > 0 {
        bar = bar.child(
            button("First", None)
                .key("viewer-first-page")
                .role("button")
                .label("First page")
                .on_press(|s: &mut State| s.tab_mut().page = 0),
        );
    }
    if end < total {
        bar = bar.child(
            button("Next", None)
                .key("viewer-next-page")
                .role("button")
                .label("Next page")
                .on_press(move |s: &mut State| s.tab_mut().page = end),
        );
    }
    bar
}

fn jsonpath_field(s: &State, status: Option<String>) -> El {
    let t = s.tab();
    let active = !t.viewer.jsonpath.trim().is_empty();
    let mut field = row()
        .grow(1.)
        .min_w(0.)
        .h(25.)
        .px(9.)
        .gap(8.)
        .items_center()
        .radius(6.)
        .fill(rgb(FIELD))
        .border(1., rgb(FIELD_EDGE))
        .child(caption("$", 12., 600., SOFT))
        .child(fields::input(
            s,
            "viewer-jsonpath",
            &t.viewer.jsonpath,
            "Filter JSONPath, e.g. $.items[*].id",
            |s: &mut State, value: String| {
                {
                    let t = s.tab_mut();
                    t.viewer.jsonpath = value;
                    t.page = 0;
                    reset_match(t);
                }
                seek_match(s, Seek::First);
            },
        ));
    if active {
        field = field.child(
            row()
                .size(25., 25.)
                .center()
                .role("button")
                .focusable(true)
                .press_on_return()
                .label("Clear JSONPath filter")
                .child(icon("x", 14., MUT))
                .on_press(|s: &mut State| {
                    {
                        let t = s.tab_mut();
                        t.viewer.jsonpath.clear();
                        t.page = 0;
                        reset_match(t);
                    }
                    seek_match(s, Seek::First);
                }),
        );
    }
    if let Some(status) = status {
        field = field.child(caption(&status, 12., 500., MUT));
    }
    field
}

fn xpath_field(s: &State, status: Option<String>) -> El {
    let t = s.tab();
    let active = !t.viewer.xpath.trim().is_empty();
    let mut field = row()
        .grow(1.)
        .min_w(0.)
        .h(25.)
        .px(9.)
        .gap(8.)
        .items_center()
        .radius(6.)
        .fill(rgb(FIELD))
        .border(1., rgb(FIELD_EDGE))
        .child(caption("/", 12., 600., SOFT))
        .child(fields::input(
            s,
            "viewer-xpath",
            &t.viewer.xpath,
            "Filter XPath, e.g. /root/user[2]/name/text()",
            |s: &mut State, value: String| {
                {
                    let t = s.tab_mut();
                    t.viewer.xpath = value;
                    t.page = 0;
                    reset_match(t);
                }
                seek_match(s, Seek::First);
            },
        ));
    if active {
        field = field.child(
            row()
                .size(25., 25.)
                .center()
                .role("button")
                .focusable(true)
                .press_on_return()
                .label("Clear XPath filter")
                .child(icon("x", 14., MUT))
                .on_press(|s: &mut State| {
                    {
                        let t = s.tab_mut();
                        t.viewer.xpath.clear();
                        t.page = 0;
                        reset_match(t);
                    }
                    seek_match(s, Seek::First);
                }),
        );
    }
    if let Some(status) = status {
        field = field.child(caption(&status, 12., 500., MUT));
    }
    field
}

fn filter_count(count: usize, truncated: bool) -> String {
    match (count, truncated) {
        (_, true) => format!("{count}+ matches"),
        (1, false) => "1 match".to_owned(),
        _ => format!("{count} matches"),
    }
}

fn body_tools(
    s: &State,
    r: &transport::Response,
    prep: &Prepared,
    compact: bool,
    overlays: &mut Vec<El>,
) -> El {
    let t = s.tab();
    let px = if compact { 9. } else { 14. };
    let json = prep.effective == EffectiveKind::Json;
    let xml = prep.effective == EffectiveKind::Xml;
    let path_active = !t.viewer.jsonpath.trim().is_empty();
    let xpath_active = !t.viewer.xpath.trim().is_empty();
    let filter_open = t.viewer.filter || (json && path_active) || (xml && xpath_active);

    let mut bar = line(10.).px(px).h(32.).fill(rgb(NAV_SURFACE));
    // Pretty only exists when the transport formatted the body; offering
    // the toggle otherwise (or over a filtered result, which is always
    // formatted) would be a button that changes nothing.
    if json && r.pretty.is_some() && !path_active {
        let can_browse = !t.find
            && !filter_open
            && !r.truncated
            && r.raw.len() <= 1024 * 1024
            && r.raw.trim_start().starts_with(['{', '[']);
        bar = bar.child(format_toggle(t, can_browse).key("viewer-format-toggle"));
    }
    bar = bar.child(mode_picker(s, prep.effective, overlays));
    // A fallback (binary shown as hex, for one) explains itself inline.
    bar = bar.child(match &prep.note {
        _ if t.viewer.mode == Mode::Auto
            && !t.find
            && t.media.as_ref().and_then(Media::title).is_some() =>
        {
            spacer()
        }
        Some(note) => label(note, 12., GOLD)
            .grow(1.)
            .min_w(0.)
            .truncate()
            .help(note),
        None => spacer(),
    });
    let mut actions = line(6.);
    if json || xml {
        actions = actions.child(filter_toggle(filter_open, xml, compact));
    }
    let mut tools = col().key("body-tools").child(
        bar.child(actions.children([search_toggle(t.find, compact), copy_body(t, prep, compact)])),
    );
    if json && filter_open {
        let status = prep.jsonpath.as_ref().map(|outcome| match outcome {
            JOutcome::Matches { count, truncated } => filter_count(*count, *truncated),
            JOutcome::NoMatch => "No matches".to_owned(),
            JOutcome::Invalid(_) => "Filter error".to_owned(),
            JOutcome::TooLarge => "Result too large".to_owned(),
            JOutcome::NotJson => "Not JSON".to_owned(),
        });
        tools = tools.child(line(8.).px(px).pb(6.).child(jsonpath_field(s, status)));
    }
    if xml && filter_open {
        let status = prep.xpath.as_ref().map(|outcome| match outcome {
            XOutcome::Matches { count, truncated } => filter_count(*count, *truncated),
            XOutcome::NoMatch => "No matches".to_owned(),
            XOutcome::TooLarge => "Result too large".to_owned(),
            XOutcome::InvalidPath(_) => "Invalid path".to_owned(),
            XOutcome::InvalidXml(_) => "Invalid XML".to_owned(),
        });
        tools = tools.child(line(8.).px(px).pb(6.).child(xpath_field(s, status)));
    }
    tools
}

fn body_view(s: &State, r: &transport::Response, available: f32, overlays: &mut Vec<El>) -> El {
    let t = s.tab();
    let compact = available < 670.;
    let query_active = t.find && !t.search.is_empty();

    let mut view = col().key("response-payload").grow(1.).min_w(0.).min_h(0.);
    if r.body_bytes().is_empty() {
        if t.find {
            view = view.child(find_bar(
                s,
                FindCtx::Body {
                    current: None,
                    total: 0,
                    truncated: false,
                },
            ));
        }
        let protocol = if r.protocol.is_empty() {
            "unknown protocol"
        } else {
            &r.protocol
        };
        let detail = format!("{} · {protocol}", fmt_bytes(r.bytes));
        return view.child(
            col()
                .key("no-body")
                .px(14.)
                .pt(18.)
                .gap(4.)
                .child(bold("No response body", 13., INK))
                .child(label(&detail, 12., MUT)),
        );
    }

    let prep = prepare_body(r, t);
    let search = query_active.then(|| search_body(t, r));
    let total_matches = search.as_ref().map_or(0, |search| search.hits.len());
    let current = search.as_ref().and_then(|search| search.current(t));
    let matches_truncated = search.as_ref().is_some_and(|search| search.truncated);
    if t.find {
        view = view.child(find_bar(
            s,
            FindCtx::Body {
                current: current.map(|i| i + 1),
                total: total_matches,
                truncated: matches_truncated,
            },
        ));
    }
    view = view.child(body_tools(s, r, &prep, compact, overlays));
    if !t.find
        && t.viewer.mode == Mode::Auto
        && let Some(media) = &t.media
    {
        view = view.child(media.view(&t.viewer, compact));
        if media.title().is_some() {
            return view;
        }
    }
    if !t.find
        && !t.viewer.filter
        && t.viewer.jsonpath.trim().is_empty()
        && let Some(explorer) = &t.viewer.explorer
    {
        return view.child(explorer::view(explorer));
    }
    if r.truncated {
        view = view.child(truncated_bar(r));
    }
    match &prep.jsonpath {
        Some(JOutcome::Invalid(msg)) => {
            view = view.child(line(8.).px(14.).h(28.).children([
                icon("warn", 14., WARNING),
                label(msg, 12., WARNING).truncate(),
            ]));
        }
        Some(JOutcome::NotJson) => {
            view = view.child(
                line(8.).px(14.).h(28.).children([
                    icon("warn", 14., WARNING),
                    label(
                        "Response is not JSON — JSONPath filter not applied.",
                        12.,
                        WARNING,
                    )
                    .truncate(),
                ]),
            );
        }
        Some(JOutcome::TooLarge) => {
            return view.child(centered_message(
                Some(icon("warn", 24., WARNING)),
                "JSONPath result exceeds 10 MiB",
                "Use a more specific path to reduce the result.",
            ));
        }
        Some(JOutcome::NoMatch) => {
            let detail = format!(
                "No values match {} in this response.",
                t.viewer.jsonpath.trim()
            );
            return view.child(centered_message(
                Some(icon("search", 24., MUT)),
                "No matching values",
                &detail,
            ));
        }
        _ => {}
    }
    match &prep.xpath {
        Some(XOutcome::InvalidPath(msg) | XOutcome::InvalidXml(msg)) => {
            view = view.child(line(8.).px(14.).h(28.).children([
                icon("warn", 14., WARNING),
                label(msg, 12., WARNING).truncate(),
            ]));
        }
        Some(XOutcome::TooLarge) => {
            return view.child(centered_message(
                Some(icon("warn", 24., WARNING)),
                "XPath result exceeds 4 MiB",
                "Use a more specific path to reduce the result.",
            ));
        }
        Some(XOutcome::NoMatch) => {
            let detail = format!(
                "No values match {} in this response.",
                t.viewer.xpath.trim()
            );
            return view.child(centered_message(
                Some(icon("search", 24., MUT)),
                "No matching values",
                &detail,
            ));
        }
        _ => {}
    }

    let bytes = r.body_bytes();
    let (page_text, start, end, total, unit): (Cow<str>, usize, usize, usize, &str) =
        match &prep.kind {
            PrepKind::Source | PrepKind::Text(_) => {
                let display = prep.text(r, t.raw);
                let start = if t.page < display.len() && display.is_char_boundary(t.page) {
                    t.page
                } else {
                    0
                };
                let page = preview::text_page(display, start);
                (
                    Cow::Borrowed(page),
                    start,
                    start + page.len(),
                    display.len(),
                    "Bytes",
                )
            }
            PrepKind::Hex => {
                let start = align_down(t.page.min(bytes.len() - 1), HEX_BYTES_PER_LINE);
                let end = (start + HEX_PAGE_BYTES).min(bytes.len());
                (
                    Cow::Owned(preview::hex_range(bytes, start, PAGE_LINES)),
                    start,
                    end,
                    bytes.len(),
                    "Bytes",
                )
            }
            PrepKind::Base64 => {
                let start = align_down(t.page.min(bytes.len() - 1), B64_BYTES_PER_LINE);
                let end = (start + B64_PAGE_BYTES).min(bytes.len());
                (
                    Cow::Owned(preview::base64_range(bytes, start, PAGE_LINES)),
                    start,
                    end,
                    bytes.len(),
                    "Source bytes",
                )
            }
            PrepKind::LossyText => {
                let start = t.page.min(bytes.len());
                let (page, end) = preview::lossy_range(bytes, start, PAGE_BYTES);
                (Cow::Owned(page), start, end, bytes.len(), "Bytes")
            }
        };
    let body = col()
        .key(format!("response-body-{start}"))
        .fill(rgb(WELL))
        .pt(7.)
        .grow(1.)
        .min_h(0.);
    let prefs = &s.ws.preferences;
    let text = crate::settings::editor_style(prefs);
    let mut payload = rune::text(page_text.as_ref())
        .key("response-text")
        .font(text)
        .color(rgb(SOFT))
        .color_spans_shared(syntax(&page_text).into())
        .selectable(true)
        .caret_browsing(true)
        .focus_on_press()
        .caret(rgb(PRIMARY), rgb(SELECTION));
    if let (Some(search), Some(index)) = (search, current) {
        let offset = search.hits[index].offset;
        let end = (offset + search.query.len()).min(page_text.len());
        // Mount once per seek. Rune measures the actual glyphs after wrapping
        // and reveals both axes without taking focus from the Find field.
        payload = payload.text_highlight(
            rune::TextHighlight::new(offset..end, rgb(GOLD).alpha(0.32)).key("active-match"),
        );
        // Keep the selectable text mounted so outgoing highlights cannot
        // participate in the next reveal.
        view = view.child(
            el().size(0., 0.)
                .key(format!(
                    "response-seek-{}-{index}-{}",
                    search.stamp, t.viewer.seek_generation
                ))
                .on_mount(move |_: &mut State, tx| {
                    tx.scroll_center_in_instant(format!("response-body-{start}"), "active-match");
                }),
        );
    }
    view = view.child(if prefs.wrap {
        body.scroll(Default::default())
            .px(12.)
            .child(payload.w_full().wrap_anywhere())
    } else {
        body.scroll_xy().child(numbered(
            &page_text,
            gutter_for(page_text.lines().count()),
            payload.nowrap(),
        ))
    });
    if start > 0 || end < total {
        view = view.child(page_note(start, end, total, unit));
    }
    view
}

fn headers_tools(s: &State, r: &transport::Response) -> El {
    let t = s.tab();
    let count = if r.headers.len() == 1 {
        "1 header".to_owned()
    } else {
        format!("{} headers", r.headers.len())
    };
    line(16.).px(14.).h(36.).children([
        label(&count, 12., SOFT),
        spacer(),
        line(18.).children([search_toggle(t.find, false), copy_headers()]),
    ])
}

fn headers_view(s: &State, r: &transport::Response) -> El {
    let t = s.tab();
    let query_active = t.find && !t.search.is_empty();
    let rows: Vec<&(String, String)> = r
        .headers
        .iter()
        .filter(|(name, value)| {
            !query_active
                || preview::contains_case(name, &t.search, t.viewer.case_sensitive)
                || preview::contains_case(value, &t.search, t.viewer.case_sensitive)
        })
        .collect();

    let mut view = col().key("response-headers").grow(1.).min_w(0.).min_h(0.);
    if t.find {
        view = view.child(find_bar(s, FindCtx::Headers { total: rows.len() }));
    }
    view = view.child(headers_tools(s, r));
    if rows.is_empty() {
        let detail = if r.headers.is_empty() {
            "This response carried no headers.".to_owned()
        } else {
            format!("No headers match \"{}\".", t.search)
        };
        let title = if r.headers.is_empty() {
            "No headers"
        } else {
            "No matching headers"
        };
        return view.child(centered_message(
            Some(icon("search", 24., MUT)),
            title,
            &detail,
        ));
    }
    view.child(
        col()
            .grow(1.)
            .min_h(0.)
            .scroll_xy()
            .px(14.)
            .children(rows.into_iter().map(|(name, value)| {
                line(16.)
                    .h(28.)
                    .border_sides([0., 0., 1., 0.], rgb(EDGE))
                    .child(mono(name, 13., PRIMARY).min_w(170.))
                    .child(mono(value, 13., INK).selectable(true))
            })),
    )
}

// ---------------------------------------------------------------------------
// Inspector (design/05): real timings from `ws.history`, last bar green.
// ---------------------------------------------------------------------------

fn meta_row(key: &str, value: &str) -> El {
    row()
        .h(29.)
        .center_y()
        .child(label(key, 12., MUT))
        .child(spacer())
        .child(
            mono(value, 12., SOFT)
                .max_w(158.)
                .truncate_middle()
                .help(value),
        )
}

fn panel(s: &State, r: &transport::Response) -> El {
    let t = s.tab();
    // History is stored newest first; chart the last HISTORY_BARS sends,
    // oldest to newest, so the final (green) bar is the most recent send.
    // With history off there is still this response's own timing to show.
    let mut elapsed: Vec<u64> =
        s.ws.history
            .iter()
            .take(HISTORY_BARS)
            .map(|h| h.elapsed_ms)
            .collect();
    elapsed.reverse();
    if elapsed.is_empty() {
        elapsed.push(r.elapsed_ms);
    }
    let last = elapsed.len() - 1;
    let max = elapsed.iter().copied().max().unwrap_or(0);
    let min = elapsed.iter().copied().min().unwrap_or(0);
    let hist = row()
        .h(48.)
        .mt(15.)
        .pb(2.)
        .gap(4.)
        .items_end()
        .border_sides([0., 0., 1., 0.], rgb(OUTLINE))
        .children(elapsed.iter().enumerate().map(|(n, &ms)| {
            let h = if max == 0 {
                16.
            } else {
                (6. + 34. * ms as f32 / max as f32).min(42.)
            };
            el().grow(1.)
                .h(h)
                .radius(1.)
                .fill(rgb(if n == last { GREEN } else { FIELD_EDGE }))
        }));

    let sent_as = if t.sent_as.is_empty() {
        "—".to_owned()
    } else {
        t.sent_as.clone()
    };
    let status = if r.reason.is_empty() {
        format!("{}", r.status)
    } else {
        format!("{} {}", r.status, r.reason)
    };
    let count = elapsed.len();
    let count_label = if count == 1 {
        "Last 1 request".to_owned()
    } else {
        format!("Last {count} requests")
    };

    col()
        .min_h(0.)
        .scroll(Default::default())
        .w(290.)
        .padding(14.)
        .fill(rgb(WELL))
        .border_sides([0., 0., 0., 1.], rgb(LINE))
        .border_layout()
        .child(
            row()
                .center_y()
                .child(bold("Response time", 13., INK))
                .child(spacer())
                .child(bold(&fmt_ms(r.elapsed_ms), 13., GREEN)),
        )
        .child(label(&count_label, 12., MUT).mt(6.))
        .child(hist)
        .child(
            row()
                .mt(7.)
                .mb(17.)
                .child(label(&format!("Min {}", fmt_ms(min)), 11., DIM))
                .child(spacer())
                .child(label(&format!("Max {}", fmt_ms(max)), 11., DIM)),
        )
        .child(el().h(1.).w_full().fill(rgb(EDGE)))
        .child(row().mt(17.).mb(9.).child(bold("Details", 13., INK)))
        .child(meta_row("Until headers", &fmt_ms(r.headers_ms)))
        .child(meta_row(
            "Read body",
            &fmt_ms(r.elapsed_ms.saturating_sub(r.headers_ms)),
        ))
        .children((!r.redirects.is_empty()).then(|| {
            meta_row(
                "Redirects",
                &r.redirects
                    .iter()
                    .map(u16::to_string)
                    .collect::<Vec<_>>()
                    .join(" → "),
            )
        }))
        .child(meta_row("Sent as", &sent_as))
        .child(meta_row("Status", &status))
        .child(meta_row("Protocol", &r.protocol))
        .child(meta_row("Content type", &content_type(r)))
        .child(meta_row("Encoding", &charset(r)))
        .child(meta_row("Size", &fmt_bytes(r.bytes)))
        .children(r.hops.iter().enumerate().map(|(index, hop)| {
            let duration = |value: Option<std::time::Duration>| {
                value
                    .map(|d| fmt_ms(d.as_millis() as u64))
                    .unwrap_or_else(|| "—".into())
            };
            col()
                .mt(12.)
                .child(bold(
                    &format!("Hop {} · HTTP {}", index + 1, hop.status),
                    13.,
                    INK,
                ))
                .child(meta_row(
                    "Socket",
                    match hop.connection {
                        transport::Connection::Unknown => "Unavailable",
                        transport::Connection::FirstObserved => "First observed",
                        transport::Connection::LikelyReused => "Likely reused",
                    },
                ))
                .child(meta_row("DNS / TCP / TLS", "Unavailable"))
                .child(meta_row("To headers", &duration(Some(hop.headers))))
                .child(meta_row("To first body byte", &duration(hop.first_body)))
                .child(meta_row("Body read", &duration(hop.body)))
        }))
}

// ---------------------------------------------------------------------------
// Pending, error and empty states.
// ---------------------------------------------------------------------------

fn pending(cx: &rune::Cx<State>, sent_as: &str, elapsed: std::time::Duration) -> El {
    // Rune animates the icon independently. Only refresh the clock on whole seconds.
    let seconds = elapsed.as_secs();
    let next = std::time::Duration::from_secs(seconds + 1) - elapsed;
    cx.wake_at_wall_time(cx.wall_time() + next);
    let time = format!("{:02}:{:02}", seconds / 60, seconds % 60);
    let context = label(sent_as, 12., MUT)
        .max_w_frac(0.65)
        .truncate_middle()
        .help(sent_as);
    let loader = icon("logo-trace", 22., PRIMARY)
        .icon_anim_fps(rune::Cycle::DISPLAY_RATE)
        .role("progressbar")
        .label("Waiting for response");
    let center = line(10.)
        .grow(1.)
        .min_h(0.)
        .w_full()
        .justify_center()
        .child(loader)
        .child(bold("Waiting for response", 14., INK))
        .child(label(&time, 13., MUT))
        .child(el().w(1.).h(16.).ml(6.).fill(rgb(EDGE)))
        .child(cancel_button());
    col()
        .grow(1.)
        .min_h(0.)
        .children([simple_head(context), center])
}

fn failed(s: &State) -> El {
    let t = s.tab();
    let cancelled = t.error == "Request cancelled.";
    let right = if cancelled {
        label("Cancelled", 12., MUT)
    } else {
        line(8.).children([icon("warn", 14., WARNING), label("Error", 12., WARNING)])
    };
    let mut center = col()
        .grow(1.)
        .min_h(0.)
        .w_full()
        .gap(7.)
        .center()
        .children((!cancelled).then(|| icon("warn", 21., WARNING)))
        .child(bold(
            if cancelled {
                "Request cancelled"
            } else {
                "Request failed"
            },
            15.,
            INK,
        ))
        .child(
            label(
                if cancelled {
                    "The server may already have received the request."
                } else {
                    &t.error
                },
                13.,
                SOFT,
            )
            .max_w_frac(0.9)
            .truncate()
            .help(&t.error)
            .selectable(true),
        );
    if !t.sent_as.is_empty() {
        center = center.child(
            label(&t.sent_as, 13., MUT)
                .max_w_frac(0.9)
                .truncate_middle()
                .help(&t.sent_as),
        );
    }
    center = center.child(
        button("Send again", Some("arrow"))
            .help(key_hint!("Retry with the current draft  ", "Enter"))
            .role("button")
            .focusable(true)
            .press_on_return()
            .mt(10.)
            .on_press(|s: &mut State| {
                s.send();
            }),
    );
    col()
        .grow(1.)
        .min_h(0.)
        .children([simple_head(right), center])
}

/// Each row is a single target, including its shortcut hint.
fn shortcut(glyph: &str, title: &str, keys: Option<&str>, action: fn(&mut State)) -> El {
    line(10.)
        .h(32.)
        .px(9.)
        .radius(6.)
        .key(title)
        .role("button")
        .label(title)
        .focusable(true)
        .press_on_return()
        .focus_ring(2., -1., rgb(PRIMARY))
        .hover_fill(rgb(HOVER))
        .child(icon(glyph, 17., PRIMARY))
        .child(caption(title, 13., 500., SOFT))
        .child(spacer())
        .child(keys.map_or_else(|| icon("next", 14., MUT), keycap))
        .on_press(action)
}

fn empty(s: &State, missing: &[String]) -> El {
    let center = col().grow(1.).min_h(0.).w_full().gap(7.).center();
    let center = if !missing.is_empty() {
        center
            .key("missing")
            .child(bold("Missing variables", 15., INK))
            .child(label(
                "Set their values before sending this request.",
                13.,
                MUT,
            ))
            .child(
                button("Set variables", Some("sliders"))
                    .key("empty-set-variables")
                    .mt(6.)
                    .role("button")
                    .focusable(true)
                    .press_on_return()
                    .label("Set missing variables")
                    .on_press(|s: &mut State| s.environments()),
            )
    } else if s.tab().request.url.trim().is_empty() {
        center.key("start").child(
            col()
                .w(290.)
                .gap(2.)
                .child(caption("Start a request", 18., 600., INK).ml(9.).mb(6.))
                .child(shortcut(
                    "enter",
                    "Enter a URL",
                    Some(key_hint!("L")),
                    State::focus_url,
                ))
                .child(shortcut(
                    "import",
                    "Import requests",
                    Some(key_hint!("I")),
                    State::import,
                ))
                .child(
                    shortcut("local", "Open local example", None, State::local_example)
                        .help("Open a new GET draft for localhost:3000 without sending it"),
                ),
        )
    } else {
        center
            .key("unsent")
            .child(bold("No response yet", 15., INK))
            .child(line(7.).children([
                label("Send the request with", 13., MUT),
                keycap(key_hint!("Enter")),
            ]))
    };
    col()
        .grow(1.)
        .min_h(0.)
        .children([simple_head(label("Not sent", 12., MUT)), center])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response(raw: &str, pretty: Option<&str>) -> transport::Response {
        transport::Response {
            status: 200,
            redirect: None,
            reason: "OK".into(),
            elapsed_ms: 12,
            bytes: raw.len(),
            headers: vec![("content-type".into(), "application/json".into())],
            raw: raw.into(),
            binary_body: None,
            pretty: pretty.map(str::to_owned),
            truncated: false,
            binary: false,
            headers_ms: 0,
            hops: vec![],
            redirects: vec![],
            protocol: "HTTP/1.1".into(),
        }
    }

    fn xml_response(raw: &str) -> transport::Response {
        let mut r = response(raw, None);
        r.headers = vec![("content-type".into(), "application/xml".into())];
        r
    }

    fn tab_with(mut options: Options) -> crate::state::Tab {
        let mut t = crate::state::Tab::default();
        std::mem::swap(&mut t.viewer, &mut options);
        t
    }

    fn runtime(r: transport::Response) -> rune::Runtime<State> {
        let mut state = State::default();
        state.new_tab();
        state.tab_mut().response = Some(r);
        let mut rt =
            rune::Runtime::new(state, crate::view, (1200., 900.), rune::Env::new(true, 1.));
        for &font in rune_theme_opencode::FONTS {
            rt.add_font(font);
        }
        let (sans, mono) = rune_theme_opencode::FAMILIES;
        rt.set_font_families(sans, mono);
        rt.set_system_reduced_motion(true);
        rt.frame(1. / 60.);
        rt
    }

    fn assert_text(rt: &mut rune::Runtime<State>, text: &str) {
        rt.frame(1. / 60.);
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.text.as_deref() == Some(text)),
            "missing {text:?}"
        );
    }

    fn assert_match_visible(rt: &rune::Runtime<State>) {
        let elements = rt.elements();
        let viewport = format!("response-body-{}", rt.state.tab().page);
        let rect = |key: &str| {
            elements
                .iter()
                .find(|e| e.key.as_deref() == Some(key))
                .unwrap()
                .rect
        };
        let [x, y, width, height] = rect(&viewport);
        let [left, top, w, h] = rect("active-match");
        assert!(
            left >= x - 1.
                && top >= y - 1.
                && left + w <= x + width + 1.
                && top + h <= y + height + 1.,
            "match {:?} outside viewport {:?}",
            rect("active-match"),
            rect(&viewport)
        );
    }

    #[test]
    fn response_click_places_a_read_only_caret_and_copies_only_the_selection() {
        use rune::{Key, KeyEvent, Mods};

        let command = |c| KeyEvent {
            key: Key::Command(c),
            mods: Mods::CMD,
        };
        let raw = r#"{"item":"café-42"}"#;
        let pretty = "{\n  \"item\": \"café-42\"\n}";
        for (wrap, display) in [(false, pretty), (true, raw)] {
            let mut rt = runtime(response(raw, Some(pretty)));
            rt.update(|s, _| s.ws.preferences.wrap = wrap);
            rt.frame(0.);
            if display == raw {
                rt.click_by_role("button", "Raw view");
            }
            let payload = |rt: &rune::Runtime<State>| {
                rt.elements()
                    .into_iter()
                    .find(|e| e.key.as_deref() == Some("response-text"))
                    .unwrap()
            };
            let [x, y, _, h] = payload(&rt).rect;
            rt.pointer_move(x + 1., y + h / 2.);
            assert_eq!(rt.cursor(), rune::Cursor::Text);
            rt.pointer_down(x + 1., y + h / 2.);
            rt.pointer_up(x + 1., y + h / 2.);
            rt.frame(0.);
            assert!(payload(&rt).focused && payload(&rt).caret.is_some());

            let line = display.lines().find(|line| line.contains("café")).unwrap();
            for _ in 0..line.find("café").unwrap() {
                rt.key(KeyEvent {
                    key: Key::Right,
                    mods: Mods::NONE,
                });
            }
            for _ in "café".chars() {
                rt.key(KeyEvent {
                    key: Key::Right,
                    mods: Mods::SHIFT,
                });
            }
            rt.key(command('c'));
            rt.frame(0.);
            assert_eq!(rt.take_copy_request().as_deref(), Some("café"));
            rt.key(command('a'));
            rt.frame(0.);
            assert_eq!(rt.selected_text().as_deref(), Some(display));
            rt.key(KeyEvent {
                key: Key::Backspace,
                mods: Mods::NONE,
            });
            rt.paste("ignored");
            rt.frame(0.);
            assert_eq!(payload(&rt).text.as_deref(), Some(display));
            assert_eq!(rt.state.tab().response.as_ref().unwrap().raw, raw);
        }
    }

    #[test]
    fn double_click_selects_a_response_word_without_quotes() {
        let mut rt = runtime(response(r#""example""#, None));
        rt.click("response-text");
        rt.click("response-text");
        assert_eq!(rt.selected_text().as_deref(), Some("example"));
    }

    #[test]
    fn dragging_across_a_match_copies_the_value_in_a_long_response_line() {
        let raw = format!(
            r#"{{"item":"{}sample-value{}"}}"#,
            "a".repeat(400),
            "b".repeat(400)
        );
        let mut rt = runtime(response(&raw, None));
        rt.click_by_role("button", "Find in response");
        rt.paste("sample-value");
        rt.frame(0.);
        let [x, y, w, h] = rt
            .elements()
            .iter()
            .find(|e| e.key.as_deref() == Some("active-match"))
            .unwrap()
            .rect;
        rt.pointer_down(x + 1., y + h / 2.);
        rt.pointer_move(x + w - 1., y + h / 2.);
        rt.pointer_up(x + w - 1., y + h / 2.);
        rt.frame(0.);
        rt.key(rune::KeyEvent {
            key: rune::Key::Command('c'),
            mods: rune::Mods::CMD,
        });
        rt.frame(0.);
        assert_eq!(rt.take_copy_request().as_deref(), Some("sample-value"));
    }

    #[test]
    fn find_reveals_distant_matches_on_the_same_page() {
        let mut rt = runtime(response(
            &format!("Needle\n{}needle", "row\n".repeat(390)),
            None,
        ));
        rt.click_by_role("button", "Find in response");
        rt.paste("needle");
        assert_text(&mut rt, "1/2");
        for (button, count, bottom) in [
            ("Next match", "2/2", true),
            ("Previous match", "1/2", false),
            ("Match case", "1/1", true),
            ("Match case", "1/2", false),
        ] {
            rt.click_by_role("button", button);
            assert_text(&mut rt, count);
            assert_match_visible(&rt);
            let key = "response-body-0";
            let y = rt.scroll_offset_f64(key).unwrap().1;
            let max = rt.scroll_max_f64(key).unwrap().1;
            assert!(max > 0.);
            assert!(
                (y - if bottom { max } else { 0. }).abs() < 1.,
                "{button}: {y} / {max}"
            );
        }
    }

    #[test]
    fn initial_find_reveals_long_lines_with_and_without_wrapping() {
        for wrap in [false, true] {
            let mut rt = runtime(response(&format!("{}needle", "é".repeat(6500)), None));
            rt.update(|s, _| s.ws.preferences.wrap = wrap);
            rt.frame(1. / 60.);
            rt.click_by_role("button", "Find in response");
            rt.paste("needle");
            assert_text(&mut rt, "1/1");
            let key = "response-body-0";
            assert_match_visible(&rt);
            rt.update(|_, tx| tx.scroll_to_instant(key, 0., 0.));
            rt.frame(1. / 60.);
            assert_eq!(rt.scroll_offset_f64(key), Some((0., 0.)));
            rt.click_by_role("button", "Next match");
            assert_text(&mut rt, "1/1");
            assert_match_visible(&rt);
        }
    }

    #[test]
    fn lossy_find_navigates_across_a_source_page_cut() {
        let mut bytes = vec![0xff];
        bytes.resize(PAGE_BYTES - 2, b'a');
        bytes.extend_from_slice(b"needle and Needle");
        let mut r = response("", None);
        r.binary = true;
        r.bytes = bytes.len();
        r.binary_body = Some(bytes);
        let mut rt = runtime(r);
        rt.update(|s, _| s.tab_mut().viewer.mode = Mode::Text);
        rt.frame(1. / 60.);
        rt.click_by_role("button", "Find in response");
        rt.paste("needle");
        assert_text(&mut rt, "1/2");
        assert_eq!(rt.state.tab().page, PAGE_BYTES - 2);
        assert_text(&mut rt, "needle and Needle");
        assert_match_visible(&rt);
        rt.click_by_role("button", "Next match");
        assert_text(&mut rt, "2/2");
        assert_eq!(rt.state.tab().page, PAGE_BYTES);
        rt.click_by_role("button", "Previous match");
        assert_text(&mut rt, "1/2");
        assert_eq!(rt.state.tab().page, PAGE_BYTES - 2);
    }

    #[test]
    fn find_focus_paging_case_and_header_changes_follow_the_visible_body() {
        let page = "x\n".repeat(PAGE_LINES);
        let raw = format!("{page}Needle\n{}needle", "x\n".repeat(PAGE_LINES * 2 - 1));
        let mut rt = runtime(response(&raw, None));
        rt.click_by_role("button", "Find in response");
        rt.paste("needle");
        assert_text(&mut rt, "1/2");
        assert_eq!(rt.state.tab().page, page.len());
        rt.click_by_role("button", "Next page");
        assert_text(&mut rt, "–/2");
        rt.click_by_role("button", "Next match");
        assert_text(&mut rt, "2/2");
        assert_eq!(rt.state.tab().page, raw.len() - 6);
        rt.click_by_role("button", "Next match");
        assert_text(&mut rt, "1/2");
        rt.click_by_role("button", "Previous match");
        assert_text(&mut rt, "2/2");
        rt.click_by_role("button", "Match case");
        assert_text(&mut rt, "1/1");
        assert_eq!(rt.state.tab().page, raw.len() - 6);
        rt.click("response-headers-tab");
        rt.click_by_role("button", "Match case");
        rt.click("response-body-tab");
        assert_text(&mut rt, "1/2");
        assert_eq!(rt.state.tab().page, page.len());
        rt.click_by_role("button", "First page");
        assert_text(&mut rt, "–/2");
        rt.click_by_role("button", "Previous match");
        assert_text(&mut rt, "2/2");
    }

    #[test]
    fn filter_misses_cannot_search_or_copy_the_underlying_response() {
        for (r, path, copy, clear) in [
            (
                response(r#"{"name":"synthetic"}"#, None),
                "$.missing",
                "Copy filtered JSON",
                "Clear JSONPath filter",
            ),
            (
                xml_response("<root>synthetic</root>"),
                "//missing",
                "Copy filtered XML",
                "Clear XPath filter",
            ),
        ] {
            let mut rt = runtime(r);
            rt.click_by_role("button", "Find in response");
            rt.paste("synthetic");
            assert_text(&mut rt, "1/1");
            rt.click("viewer-filter");
            rt.paste(path);
            assert_text(&mut rt, "No matching values");
            assert_text(&mut rt, "No matches");
            assert!(rt.find_all_by_role("button", "Next match").is_empty());
            rt.click_by_role("button", copy);
            assert!(rt.take_copy_request().is_none());
            let t = rt.state.tab();
            assert!(full_copy_text(t, t.response.as_ref().unwrap()).is_none());
            rt.click_by_role("button", clear);
            assert_text(&mut rt, "1/1");
        }
    }

    #[test]
    fn oversized_recursive_jsonpath_result_never_falls_back_to_copying_the_source() {
        // A small document, but each overlapping subtree contains the large string.
        let raw = format!(
            "{}\"{}\"{}",
            "[".repeat(24),
            "x".repeat(500_000),
            "]".repeat(24)
        );
        let r = response(&raw, None);
        let mut t = tab_with(Options {
            jsonpath: "$..*".into(),
            ..Default::default()
        });
        t.search = "xxx".into();
        let display = prepare_body(&r, &t);
        assert!(matches!(display.jsonpath, Some(JOutcome::TooLarge)));
        assert!(search_body(&t, &r).hits.is_empty());
        assert!(full_copy_text(&t, &r).is_none());
        t.viewer.jsonpath = "$[0]".into();
        let filtered = prepare_body(&r, &t);
        assert!(Arc::ptr_eq(&filtered, &prepare_body(&r, &t)));
        assert!(full_copy_text(&t, &r).unwrap().contains("xxx"));
        t.viewer.jsonpath = "$[".into();
        assert!(full_copy_text(&t, &r).is_none());
    }

    #[test]
    fn raw_and_format_changes_refresh_find_and_copy_actions() {
        let mut rt = runtime(response(r#"{"a":1}"#, Some("{\n  \"a\": 1\n}")));
        rt.click_by_role("button", "Find in response");
        rt.paste(": 1");
        assert_text(&mut rt, "1/1");
        rt.click_by_role("button", "Raw view");
        assert_text(&mut rt, "No matches");
        rt.click_by_role("button", "Pretty view");
        assert_text(&mut rt, "1/1");
        rt.click("viewer-filter");
        rt.paste("$.a");
        assert_text(&mut rt, "No matches");
        rt.click_by_role("button", "Copy filtered JSON");
        assert_eq!(rt.take_copy_request().as_deref(), Some("1"));
        rt.click("viewer-mode-trigger");
        rt.click_by_role("option", "Base64");
        rt.click_by_role("button", "Copy Base64");
        assert_eq!(rt.take_copy_request().as_deref(), Some("eyJhIjoxfQ=="));
        rt.click("viewer-mode-trigger");
        rt.click_by_role("option", "JSON");
        rt.click_by_role("button", "Copy filtered JSON");
        assert_eq!(rt.take_copy_request().as_deref(), Some("1"));
    }

    #[test]
    fn frames_reuse_one_display_and_search_per_response_including_misses() {
        let xml = format!("<root>{}</root>", "<item>value</item>".repeat(28_000));
        let mut rt = runtime(xml_response(&xml));
        rt.click_by_role("button", "Find in response");
        rt.paste("absent");
        assert_text(&mut rt, "No matches");
        let cached = |t: &crate::state::Tab| {
            let cache = t.viewer.cache.0.borrow();
            let entry = cache.as_ref().unwrap();
            (entry.prepared.clone(), entry.search.clone().unwrap())
        };
        let (display, search) = cached(rt.state.tab());
        assert!(matches!(display.kind, PrepKind::Text(_)));
        for i in 0..3 {
            rt.state
                .edit(|r| r.set_url(format!("http://127.0.0.1/items/{i}")));
            rt.invalidate();
            rt.frame(1. / 60.);
            let (same_display, same_search) = cached(rt.state.tab());
            assert!(Arc::ptr_eq(&display, &same_display));
            assert!(Arc::ptr_eq(&search, &same_search));
        }
        rt.click_by_role("button", "Match case");
        let (still_xml, new_search) = cached(rt.state.tab());
        assert!(Arc::ptr_eq(&display, &still_xml));
        assert!(!Arc::ptr_eq(&search, &new_search));
        rt.click("viewer-filter");
        rt.paste("//item/text()");
        assert_text(&mut rt, "1000+ matches");
        let (filtered, filtered_search) = cached(rt.state.tab());
        assert!(!Arc::ptr_eq(&display, &filtered));
        rt.update(|s, _| {
            s.new_tab();
            let t = s.tab_mut();
            t.response = Some(response(&"x".repeat(transport::MAX_PREVIEW_BYTES), None));
            t.find = true;
            t.search = "absent".into();
        });
        assert_text(&mut rt, "No matches");
        let (large, miss) = cached(rt.state.tab());
        assert!(matches!(large.kind, PrepKind::Source));
        assert!(miss.hits.is_empty());
        rt.invalidate();
        rt.frame(1. / 60.);
        assert!(Arc::ptr_eq(&miss, &cached(rt.state.tab()).1));
        rt.update(|s, _| s.select(0));
        assert_text(&mut rt, "1000+ matches");
        let (back, back_search) = cached(rt.state.tab());
        assert!(Arc::ptr_eq(&filtered, &back));
        assert!(Arc::ptr_eq(&filtered_search, &back_search));
        // Resend replaces Options even for a similar-looking response.
        rt.update(|s, _| {
            let t = s.tab_mut();
            t.viewer = Options::default();
            t.response = Some(xml_response("<root>absent</root>"));
            t.search = "absent".into();
            t.find = true;
        });
        assert_text(&mut rt, "1/1");
        rt.click_by_role("button", "Copy XML");
        assert_eq!(
            rt.take_copy_request().as_deref(),
            Some("<root>absent</root>")
        );
    }

    #[test]
    fn long_stream_and_expanded_payload_scroll_to_the_end_without_building_every_row() {
        let mut state = State::default();
        state.new_tab();
        let tab = state.tab_mut();
        let data = "row\n".repeat(39_600) + "last value";
        let mut messages: Vec<_> = (0..4901)
            .map(|_| transport::ServerEvent {
                name: "message".into(),
                data: "value".into(),
                ..Default::default()
            })
            .collect();
        messages.last_mut().unwrap().data = data.clone();
        Events::batch(messages).append(tab);
        tab.response = Some(response("event: message", None));
        let mut rt =
            rune::Runtime::new(state, crate::view, (1000., 800.), rune::Env::new(true, 1.));
        rt.set_system_reduced_motion(true);
        rt.frame(1. / 60.);
        assert!(rt.find_all_by_role("button", "Next page").is_empty());
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.key.as_deref() == Some("event-0"))
        );
        rt.update(|_, tx| tx.scroll_to_bottom_instant("events"));
        rt.click("event-4900");
        rt.update(|_, tx| tx.scroll_to_bottom_instant("event-data-4900"));
        for _ in 0..4 {
            rt.frame(1. / 60.);
        }
        let elements = rt.elements();
        for prefix in ["event-", "block-"] {
            let mounted = elements
                .iter()
                .filter(|e| e.key.as_deref().is_some_and(|k| k.starts_with(prefix)))
                .count();
            assert!((1..100).contains(&mounted), "{prefix}: {mounted} mounted");
        }
        assert!(
            elements
                .iter()
                .any(|e| e.text.as_deref() == Some("last value"))
        );
        rt.click_by_role("button", "Copy event data");
        assert_eq!(rt.take_copy_request().as_deref(), Some(data.as_str()));
    }

    #[test]
    fn event_rows_keep_long_ids_out_of_the_payload_and_copy_original_data() {
        let id = "abc".repeat(120);
        let data = format!(r#"{{"rows":[1,2],"name":"{}"}}"#, "x".repeat(300));
        let rows = serde_json::json!(vec![1; PAGE_LINES]);
        let raw = format!(
            ": keep-alive\n\nid: {id}\nevent: dataset:chunk\ndata: {data}\n\nevent: rows\ndata: {rows}\n\n"
        );
        for width in [760., 1440.] {
            let mut state = State::default();
            state.new_tab();
            state.sidebar_override = Some(true);
            let mut r = response(&raw, None);
            r.headers[0].1 = "Text/Event-Stream; charset=utf-8".into();
            let tab = state.tab_mut();
            Events::batch(vec![
                transport::ServerEvent {
                    name: "dataset:chunk".into(),
                    id: id.clone(),
                    data: data.clone(),
                },
                transport::ServerEvent {
                    name: "rows".into(),
                    data: rows.to_string(),
                    ..Default::default()
                },
            ])
            .append(tab);
            tab.response = Some(r);
            let mut rt =
                rune::Runtime::new(state, crate::view, (width, 900.), rune::Env::new(true, 1.));
            for &font in rune_theme_opencode::FONTS {
                rt.add_font(font);
            }
            let (sans, mono) = rune_theme_opencode::FAMILIES;
            rt.set_font_families(sans, mono);
            rt.set_system_reduced_motion(true);
            rt.click("event-0");
            rt.settle_all();
            let elements = rt.elements();
            let body = elements
                .iter()
                .find(|e| {
                    e.text
                        .as_deref()
                        .is_some_and(|s| s.starts_with("{\n  \"rows\":"))
                })
                .unwrap();
            let [x, _, w, h] = body.rect;
            assert!(x + w <= width && h > 7. * 19., "{:?} at {width}", body.rect);
            rt.click_by_role("button", "Copy event ID");
            assert_eq!(rt.take_copy_request().as_deref(), Some(id.as_str()));
            rt.click_by_role("button", "Copy event data");
            assert_eq!(rt.take_copy_request().as_deref(), Some(data.as_str()));
            rt.click("event-1");
            assert!(rt.find_all_by_role("button", "Next page").is_empty());
            rt.update(|_, tx| tx.scroll_to_bottom_instant("event-data-1"));
            for _ in 0..4 {
                rt.frame(1. / 60.);
            }
            assert!(
                rt.elements()
                    .iter()
                    .any(|e| e.text.as_deref().is_some_and(|s| s.ends_with("  1\n]")))
            );
            rt.click_by_role("button", "Copy event data");
            assert_eq!(
                rt.take_copy_request().as_deref(),
                Some(rows.to_string().as_str())
            );
            rt.click_by_role("button", "Find in response");
            assert!(
                rt.elements()
                    .iter()
                    .any(|e| e.text.as_deref() == Some(&raw))
            );
            rt.click_by_role_in("body-tools", "button", "Close find");
            rt.click_by_role("button", "Copy response");
            assert_eq!(rt.take_copy_request().as_deref(), Some(raw.as_str()));
        }
    }

    #[test]
    fn stale_match_positions_restart_at_the_first_match() {
        assert_eq!(effective_match_index(4, true, 9), 4);
        assert_eq!(effective_match_index(40, true, 9), 8);
        assert_eq!(effective_match_index(4, false, 9), 0);
        assert_eq!(effective_match_index(4, true, 0), 0);
    }

    #[test]
    fn match_stamp_changes_with_query_case_and_response() {
        let r = response("{\"a\":1}", None);
        let mut t = tab_with(Options::default());
        t.search = "a".into();
        let stamp = stamp_for(&t, &r);
        t.viewer.case_sensitive = true;
        assert_ne!(stamp, stamp_for(&t, &r));
        t.viewer.case_sensitive = false;
        t.search = "b".into();
        assert_ne!(stamp, stamp_for(&t, &r));
        let other = response("{\"a\":2}", None);
        t.search = "a".into();
        assert_ne!(stamp, stamp_for(&t, &other));
    }

    #[test]
    fn copy_text_follows_the_preview_mode() {
        let r = response("{\"a\":1}", Some("{\n  \"a\": 1\n}"));
        let t = tab_with(Options::default());
        assert_eq!(full_copy_text(&t, &r).as_deref(), Some("{\n  \"a\": 1\n}"));
        let t = tab_with(Options {
            mode: Mode::Base64,
            ..Default::default()
        });
        assert_eq!(
            full_copy_text(&t, &r).as_deref(),
            Some(preview::base64_all(r.body_bytes()).as_str())
        );
        let t = tab_with(Options {
            mode: Mode::Hex,
            ..Default::default()
        });
        let hex = full_copy_text(&t, &r).unwrap();
        assert!(hex.starts_with("00000000  7b 22 61"));
        let t = tab_with(Options {
            jsonpath: "$.a".into(),
            ..Default::default()
        });
        assert_eq!(full_copy_text(&t, &r).as_deref(), Some("1"));
    }

    #[test]
    fn jsonpath_filter_replaces_the_displayed_body() {
        let r = response("{\"items\":[{\"id\":1},{\"id\":2}]}", None);
        let t = tab_with(Options {
            jsonpath: "$.items[*].id".into(),
            ..Default::default()
        });
        let prep = prepare_body(&r, &t);
        assert_eq!(prep.effective, EffectiveKind::Json);
        match &prep.kind {
            PrepKind::Text(text) => assert_eq!(text, "[\n  1,\n  2\n]"),
            _ => panic!("filtered JSON should render as text"),
        }
        let t = tab_with(Options {
            jsonpath: "$.items[".into(),
            ..Default::default()
        });
        assert!(matches!(
            prepare_body(&r, &t).jsonpath,
            Some(JOutcome::Invalid(_))
        ));
        let mut plain = response("hello", None);
        plain.headers = vec![("content-type".into(), "text/plain".into())];
        let t = tab_with(Options {
            mode: Mode::Json,
            jsonpath: "$.a".into(),
            ..Default::default()
        });
        let prep = prepare_body(&plain, &t);
        // Explicit JSON over a text/plain body falls back to the raw text
        // (with a note); the filter is only offered in the JSON preview.
        assert_eq!(prep.effective, EffectiveKind::Text);
        assert!(prep.note.is_some());
    }

    #[test]
    fn xml_mode_formats_and_xpath_filter_replaces_the_body() {
        let r = xml_response(
            "<root><user id=\"1\"><name>Ada</name></user><user id=\"2\"><name>Bo</name></user></root>",
        );
        // Auto follows the XML content type and pretty-prints.
        let t = tab_with(Options::default());
        let prep = prepare_body(&r, &t);
        assert_eq!(prep.effective, EffectiveKind::Xml);
        match &prep.kind {
            PrepKind::Text(text) => {
                assert!(text.starts_with("<root>\n  <user id=\"1\">"), "{text}")
            }
            _ => panic!("XML should render as text"),
        }
        // XPath filtering mirrors JSONPath: display and copy both
        // show only the matches.
        let t = tab_with(Options {
            xpath: "//user/@id".into(),
            ..Default::default()
        });
        let prep = prepare_body(&r, &t);
        assert!(matches!(
            prep.xpath,
            Some(XOutcome::Matches {
                count: 2,
                truncated: false
            })
        ));
        assert_eq!(full_copy_text(&t, &r).as_deref(), Some("1\n2"));
        let t = tab_with(Options {
            xpath: "/root/user[2]/name/text()".into(),
            ..Default::default()
        });
        assert_eq!(full_copy_text(&t, &r).as_deref(), Some("Bo"));
    }

    #[test]
    fn xml_errors_are_visible_instead_of_silently_showing_matches() {
        let r = xml_response("<root><user id=\"1\"/></root>");
        let t = tab_with(Options {
            xpath: "//user[".into(),
            ..Default::default()
        });
        assert!(matches!(
            prepare_body(&r, &t).xpath,
            Some(XOutcome::InvalidPath(_))
        ));
        assert!(full_copy_text(&t, &r).is_none());
        // DTD bodies are rejected by the parser, with the reason kept.
        let r = xml_response("<!DOCTYPE root><root/>");
        let t = tab_with(Options {
            xpath: "/root".into(),
            ..Default::default()
        });
        match &prepare_body(&r, &t).xpath {
            Some(XOutcome::InvalidXml(msg)) => assert!(msg.contains("DTD"), "{msg}"),
            _ => panic!("expected a visible XML error for a DTD body"),
        }
        // Explicit XML mode over a non-XML body falls back to the raw
        // text as an effective-XML outcome the UI can explain.
        let mut plain = response("hello", None);
        plain.headers = vec![("content-type".into(), "text/plain".into())];
        let t = tab_with(Options {
            mode: Mode::Xml,
            xpath: "/root".into(),
            ..Default::default()
        });
        let prep = prepare_body(&plain, &t);
        assert_eq!(prep.effective, EffectiveKind::Xml);
        assert!(matches!(prep.xpath, Some(XOutcome::InvalidXml(_))));
        match &prep.kind {
            PrepKind::Source => assert_eq!(prep.text(&plain, false), "hello"),
            _ => panic!("unparseable XML should fall back to raw text"),
        }
        assert!(prep.note.is_some());
    }

    #[test]
    fn binary_defaults_to_hex_and_text_mode_is_lossy() {
        let mut r = response("", None);
        r.binary = true;
        r.binary_body = Some(vec![0xff, b'a', 0]);
        r.bytes = 3;
        let t = tab_with(Options::default());
        assert_eq!(prepare_body(&r, &t).effective, EffectiveKind::Hex);
        let t = tab_with(Options {
            mode: Mode::Text,
            ..Default::default()
        });
        let prep = prepare_body(&r, &t);
        assert_eq!(prep.effective, EffectiveKind::TextLossy);
        assert_eq!(full_copy_text(&t, &r).unwrap(), "\u{fffd}a\u{0}");
    }
}
