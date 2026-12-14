//! Live response viewer for the current tab: status and metrics, Body and
//! Headers, preview modes, find/filter, and the timing inspector over
//! `ws.history`. Mirrors design/01 (completed response) and design/05
//! (inspector open).
//!
//! Bound each page by bytes and lines so even single-line JSON stays usable.
//! Hex, Base64 and lossy-text previews are generated a page at a time from
//! the captured bytes; searching jumps between the pages that contain
//! matches instead of filtering lines away (see `preview.rs`).

mod explorer;
mod media;
pub use media::Media;
mod preview;

use crate::{State, fields, ui::*};
use preview::{
    B64_BYTES_PER_LINE, B64_PAGE_BYTES, EffectiveKind, HEX_BYTES_PER_LINE, HEX_PAGE_BYTES, Mode,
    PAGE_BYTES, PAGE_LINES, XPathError, align_down, first_lines,
};
use std::borrow::Cow;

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
    /// Basic JSONPath filter (empty = inactive), applied in JSON previews.
    pub jsonpath: String,
    /// Bounded-subset XPath filter (empty = inactive), applied in XML
    /// previews.
    pub xpath: String,
    /// Whether the JSONPath/XPath filter row is open. An active filter
    /// always shows its row so a hidden query never changes the body.
    pub filter: bool,
    explorer: Option<explorer::Explorer>,
}

pub fn result(s: &crate::State, overlays: &mut Vec<El>, available: f32, missing: &[String]) -> El {
    let t = s.tab();
    if t.running.is_some() {
        return pending(s);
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

/// What the Body pane is showing, resolved from the requested mode, the
/// pretty/raw toggle and any JSONPath filter.
enum PrepKind<'a> {
    Text(Cow<'a, str>),
    Hex,
    Base64,
    LossyText,
}

enum JOutcome {
    Matches { count: usize, truncated: bool },
    NoMatch,
    Invalid(String),
    NotJson,
}

enum XOutcome {
    Matches { count: usize, truncated: bool },
    NoMatch,
    InvalidPath(String),
    InvalidXml(String),
}

struct Prepared<'a> {
    kind: PrepKind<'a>,
    effective: EffectiveKind,
    /// Why the effective kind differs from what was asked for, if it does.
    note: Option<String>,
    jsonpath: Option<JOutcome>,
    xpath: Option<XOutcome>,
}

fn prepare_body<'a>(r: &'a transport::Response, t: &crate::state::Tab) -> Prepared<'a> {
    let requested = t.viewer.mode;
    let xml_hint = is_xml_content(r);
    let effective = preview::resolve_mode(requested, r.binary, json_hint(r), xml_hint);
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
            PrepKind::Text(Cow::Borrowed(&r.raw))
        }
        EffectiveKind::Xml => {
            let path = t.viewer.xpath.trim();
            if path.is_empty() {
                match preview::format_xml_document(&r.raw) {
                    Ok(formatted) => PrepKind::Text(Cow::Owned(formatted)),
                    Err(msg) => {
                        if requested == Mode::Xml || xml_hint {
                            note = Some(if r.raw.len() > preview::MAX_XML_BYTES {
                                "XML too large to parse \u{2014} showing raw text".to_owned()
                            } else {
                                "Not XML \u{2014} showing raw text".to_owned()
                            });
                        }
                        xpath = Some(XOutcome::InvalidXml(msg));
                        PrepKind::Text(Cow::Borrowed(&r.raw))
                    }
                }
            } else {
                match preview::eval_xpath(&r.raw, path) {
                    Err(XPathError::InvalidPath(msg)) => {
                        xpath = Some(XOutcome::InvalidPath(msg));
                        PrepKind::Text(Cow::Borrowed(&r.raw))
                    }
                    Err(XPathError::InvalidXml(msg)) => {
                        if requested == Mode::Xml || xml_hint {
                            note = Some(if r.raw.len() > preview::MAX_XML_BYTES {
                                "XML too large to parse \u{2014} showing raw text".to_owned()
                            } else {
                                "Not XML \u{2014} showing raw text".to_owned()
                            });
                        }
                        xpath = Some(XOutcome::InvalidXml(msg));
                        PrepKind::Text(Cow::Borrowed(&r.raw))
                    }
                    Ok(matches) if matches.values.is_empty() => {
                        xpath = Some(XOutcome::NoMatch);
                        PrepKind::Text(Cow::Borrowed(&r.raw))
                    }
                    Ok(matches) => {
                        xpath = Some(XOutcome::Matches {
                            count: matches.values.len(),
                            truncated: matches.truncated,
                        });
                        PrepKind::Text(Cow::Owned(preview::format_xpath_matches(&matches.values)))
                    }
                }
            }
        }
        EffectiveKind::Json => {
            let path = t.viewer.jsonpath.trim();
            if path.is_empty() {
                PrepKind::Text(Cow::Borrowed(body_source(r, t.raw)))
            } else {
                match serde_json::from_str::<serde_json::Value>(&r.raw) {
                    Err(_) => {
                        jsonpath = Some(JOutcome::NotJson);
                        PrepKind::Text(Cow::Borrowed(body_source(r, t.raw)))
                    }
                    Ok(value) => match preview::eval_jsonpath_value(&value, path) {
                        Err(e) => {
                            jsonpath = Some(JOutcome::Invalid(e));
                            PrepKind::Text(Cow::Borrowed(body_source(r, t.raw)))
                        }
                        Ok(matches) if matches.values.is_empty() => {
                            jsonpath = Some(JOutcome::NoMatch);
                            PrepKind::Text(Cow::Borrowed(body_source(r, t.raw)))
                        }
                        Ok(matches) => {
                            jsonpath = Some(JOutcome::Matches {
                                count: matches.values.len(),
                                truncated: matches.truncated,
                            });
                            PrepKind::Text(Cow::Owned(preview::format_jsonpath_matches(
                                &matches.values,
                            )))
                        }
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

/// Page starts (one per match) of `query` in the prepared body.
fn match_page_starts(
    prep: &Prepared,
    r: &transport::Response,
    query: &str,
    case_sensitive: bool,
) -> (Vec<usize>, bool) {
    match &prep.kind {
        PrepKind::Text(display) => preview::find_text_page_starts(display, query, case_sensitive),
        PrepKind::Hex => preview::find_hex_page_starts(r.body_bytes(), query, case_sensitive),
        PrepKind::Base64 => preview::find_base64_page_starts(r.body_bytes(), query, case_sensitive),
        PrepKind::LossyText => {
            preview::find_lossy_page_starts(r.body_bytes(), query, case_sensitive)
        }
    }
}

/// The full text `Copy response` puts on the clipboard for the current
/// preview (filtered JSON, hex dump or Base64 included). Built only at
/// press time, never while building a frame.
fn full_copy_text(t: &crate::state::Tab, r: &transport::Response) -> Option<String> {
    if r.body_bytes().is_empty() {
        return None;
    }
    match prepare_body(r, t).kind {
        PrepKind::Text(display) => {
            let text = display.into_owned();
            (!text.is_empty()).then_some(text)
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
    mix(&[u8::from(t.viewer.case_sensitive), t.viewer.mode as u8]);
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

enum Seek {
    First,
    Step(i32),
}

/// Move the body page to the first (or next/previous, wrapping) match.
/// Recomputes the match list from the live tab so button closures never
/// capture a stale, potentially large match list.
fn seek_match(s: &mut State, seek: Seek) {
    let (page_starts, stamp, current) = {
        let t = s.tab();
        let Some(r) = &t.response else { return };
        if t.headers || !t.find || t.search.is_empty() {
            return;
        }
        let prep = prepare_body(r, t);
        let (starts, _) = match_page_starts(&prep, r, &t.search, t.viewer.case_sensitive);
        let stamp = stamp_for(t, r);
        let current = effective_match_index(
            t.viewer.match_index,
            t.viewer.match_stamp == stamp,
            starts.len(),
        );
        (starts, stamp, current)
    };
    if page_starts.is_empty() {
        return;
    }
    let index = match seek {
        Seek::First => 0,
        Seek::Step(step) => {
            let len = page_starts.len() as i64;
            (current as i64 + i64::from(step)).rem_euclid(len) as usize
        }
    };
    let t = s.tab_mut();
    t.viewer.match_index = index;
    t.viewer.match_stamp = stamp;
    t.page = page_starts[index];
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
        .help("Find in response  Ctrl+F")
        .on_press(|s: &mut State| {
            let t = s.tab_mut();
            t.find = !t.find;
            if !t.find {
                t.search.clear();
                reset_match(t);
            }
        })
}

fn copy_body(s: &State, compact: bool) -> El {
    let t = s.tab();
    let help = match &t.response {
        Some(r)
            if !t.viewer.xpath.trim().is_empty()
                && preview::resolve_mode(
                    t.viewer.mode,
                    r.binary,
                    json_hint(r),
                    is_xml_content(r),
                ) == EffectiveKind::Xml =>
        {
            "Copy filtered XML"
        }
        Some(r) if !t.viewer.jsonpath.trim().is_empty() => "Copy filtered JSON",
        Some(r) => {
            match preview::resolve_mode(t.viewer.mode, r.binary, json_hint(r), is_xml_content(r)) {
                EffectiveKind::Hex => "Copy hex dump",
                EffectiveKind::Base64 => "Copy Base64",
                EffectiveKind::Xml => "Copy XML",
                _ => "Copy response",
            }
        }
        None => "Copy response",
    };
    tool("copy", "Copy", false, compact)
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
                        current.unwrap_or(1),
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
        field_row = field_row.child(caption(&count, 12., 500., MUT));
    }
    field_row = field_row.child(case_toggle(t.viewer.case_sensitive, is_body));
    if is_body && !t.search.is_empty() {
        let nav = |title: &'static str, step: i32| {
            button(title, None)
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

const MODES: [Mode; 6] = [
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
        .key("viewer-mode")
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
    line(10.)
        .size(96., 34.)
        .radius(7.)
        .justify_center()
        .border(1., rgb(OUTLINE))
        .border_layout()
        .fill(rgb(RAISED))
        .role("button")
        .focusable(true)
        .press_on_return()
        .on_press(|s: &mut State| {
            s.send();
        })
        .child(el().size(10., 10.).radius(2.).fill(rgb(INK)))
        .child(caption("Cancel", 13., 600., INK))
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
        .help("Show or hide response timings  Ctrl+Shift+I")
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
                .role("button")
                .focusable(true)
                .on_press(|s: &mut State| s.tab_mut().headers = false),
            tab(
                "Headers",
                t.headers,
                Some(badge(&r.headers.len().to_string())),
            )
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
        "Truncated at the {} preview limit — {} captured.",
        fmt_bytes(transport::MAX_PREVIEW_BYTES),
        fmt_bytes(r.bytes)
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
        bar = bar.child(button("First", None).on_press(|s: &mut State| s.tab_mut().page = 0));
    }
    if end < total {
        bar = bar.child(button("Next", None).on_press(move |s: &mut State| s.tab_mut().page = end));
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
        bar = bar.child(format_toggle(t, can_browse));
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
        bar.child(actions.children([search_toggle(t.find, compact), copy_body(s, compact)])),
    );
    if json && filter_open {
        let status = prep.jsonpath.as_ref().map(|outcome| match outcome {
            JOutcome::Matches { count, truncated } => {
                if *count == 1 {
                    "1 match".to_owned()
                } else {
                    format!("{count} matches{}", if *truncated { "+" } else { "" })
                }
            }
            JOutcome::NoMatch => "No matches".to_owned(),
            JOutcome::Invalid(_) => "Invalid path".to_owned(),
            JOutcome::NotJson => "Not JSON".to_owned(),
        });
        tools = tools.child(line(8.).px(px).pb(6.).child(jsonpath_field(s, status)));
    }
    if xml && filter_open {
        let status = prep.xpath.as_ref().map(|outcome| match outcome {
            XOutcome::Matches { count, truncated } => {
                if *count == 1 {
                    "1 match".to_owned()
                } else {
                    format!("{count} matches{}", if *truncated { "+" } else { "" })
                }
            }
            XOutcome::NoMatch => "No matches".to_owned(),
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
    let (page_starts, matches_truncated) = if query_active {
        match_page_starts(&prep, r, &t.search, t.viewer.case_sensitive)
    } else {
        (Vec::new(), false)
    };
    let total_matches = page_starts.len();
    let current = if query_active && total_matches > 0 {
        Some(
            effective_match_index(
                t.viewer.match_index,
                t.viewer.match_stamp == stamp_for(t, r),
                total_matches,
            ) + 1,
        )
    } else {
        None
    };
    if t.find {
        view = view.child(find_bar(
            s,
            FindCtx::Body {
                current,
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
        view = view.child(media.view());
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
    let (page_text, start, end, total, unit): (Cow<str>, usize, usize, usize, &str) = match &prep
        .kind
    {
        PrepKind::Text(display) => {
            let start = if t.page < display.len() && display.is_char_boundary(t.page) {
                t.page
            } else {
                0
            };
            let chunk_end = display.floor_char_boundary((start + PAGE_BYTES).min(display.len()));
            let page = first_lines(&display[start..chunk_end], PAGE_LINES);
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
    view = view.child(
        col()
            .key(format!("response-body-{start}"))
            .fill(rgb(WELL))
            .pt(7.)
            .grow(1.)
            .min_h(0.)
            .scroll_xy()
            .child(code(&page_text, gutter_for(page_text.lines().count()))),
    );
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

fn pending(s: &State) -> El {
    let t = s.tab();
    const BARS: [(f32, f32); 7] = [
        (8.0, 0.3),
        (14.0, 0.4),
        (24.0, 0.8),
        (31.0, 1.0),
        (18.0, 0.6),
        (11.0, 0.45),
        (7.0, 0.3),
    ];
    let loader = row().h(32.).gap(4.).center_y().children(
        BARS.iter()
            .map(|&(h, o)| el().w(4.).h(h).radius(1.).fill(rgb(PRIMARY)).opacity(o)),
    );
    let right = line(8.).children([icon("clock", 14., MUT), label("Sending", 12., MUT)]);
    let mut center = col()
        .grow(1.)
        .min_h(0.)
        .w_full()
        .gap(7.)
        .center()
        .child(loader)
        .child(bold("Waiting for a response", 15., INK));
    if !t.sent_as.is_empty() {
        center = center.child(
            label(&t.sent_as, 13., MUT)
                .max_w_frac(0.9)
                .truncate_middle()
                .help(&t.sent_as),
        );
    }
    // While running, send() cancels (see State::send).
    center = center.child(cancel_button());
    col()
        .grow(1.)
        .min_h(0.)
        .children([simple_head(right), center])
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
            .help("Retry with the current draft  Ctrl+Enter")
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
                    Some("Ctrl+L"),
                    State::focus_url,
                ))
                .child(shortcut(
                    "import",
                    "Import requests",
                    Some("Ctrl+I"),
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
                keycap("Ctrl+Enter"),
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
            PrepKind::Text(text) => assert_eq!(text.as_ref(), "[\n  1,\n  2\n]"),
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
            PrepKind::Text(text) => assert_eq!(text.as_ref(), "hello"),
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
