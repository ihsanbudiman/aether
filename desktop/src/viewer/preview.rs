//! Pure preview, search and JSONPath logic for the response viewer.
//!
//! Nothing here knows about Rune elements. The UI in `viewer.rs` pages over
//! the representations produced here. Generated previews keep only a page
//! and the overlap needed for a search, even for huge bodies.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use roxmltree::{Document, Error as XmlError, Node, ParsingOptions};
use serde_json::Value;

/// Bytes of text rendered at once for a large body.
pub const PAGE_BYTES: usize = 32 * 1024;
/// Lines rendered at once for any representation.
pub const PAGE_LINES: usize = 400;

/// Hard cap on stored search matches. Counting stops shortly after the cap
/// is exceeded, so searching for a common byte in a 10 MiB body stays cheap;
/// the UI reports the truncated total with a trailing `+`.
pub const MAX_MATCHES: usize = 100_000;
/// Cap on JSONPath results kept (and therefore formatted) at once.
pub const MAX_JSONPATH_MATCHES: usize = 1_000;
// The densest ordinary response is an array like [0,0,...]. Allow a full
// traversal plus a segment application per node, even at the preview limit.
const MAX_JSONPATH_NODES: usize = transport::MAX_PREVIEW_BYTES / 2 + 1;
const MAX_JSONPATH_VISITS: usize = 2 * MAX_JSONPATH_NODES;
/// Largest XML body parsed for pretty/XPath preview (mirrors the
/// transport's 1 MiB cap on pre-formatting JSON). Larger XML bodies are
/// shown raw and the XPath filter reports the limit instead of parsing.
pub const MAX_XML_BYTES: usize = 1024 * 1024;
/// Cap on XML nodes handed to the parser, so a body made of tiny elements
/// cannot expand into an unbounded tree.
pub const MAX_XML_NODES: u32 = 100_000;
/// Cap on XPath results kept (and therefore formatted) at once.
pub const MAX_XPATH_MATCHES: usize = 1_000;

pub const HEX_BYTES_PER_LINE: usize = 16;
pub const HEX_PAGE_BYTES: usize = PAGE_LINES * HEX_BYTES_PER_LINE;
/// 76 Base64 characters encode exactly 57 source bytes (a multiple of 3),
/// so interior lines never carry padding and pages can be encoded a slice
/// at a time and still concatenate to the whole-body encoding.
pub const B64_BYTES_PER_LINE: usize = 57;
pub const B64_PAGE_BYTES: usize = PAGE_LINES * B64_BYTES_PER_LINE;

// ---------------------------------------------------------------------------
// Preview modes.
// ---------------------------------------------------------------------------

/// The mode the user picked. `Auto` follows the response content.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Auto,
    Json,
    Xml,
    Text,
    Hex,
    Base64,
}

impl Mode {
    pub fn label(self, compact: bool) -> &'static str {
        match self {
            Mode::Auto => "Auto",
            Mode::Json => "JSON",
            Mode::Xml => "XML",
            Mode::Text => "Text",
            Mode::Hex => "Hex",
            Mode::Base64 => {
                if compact {
                    "B64"
                } else {
                    "Base64"
                }
            }
        }
    }
}

/// What a mode actually resolves to for a given response.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectiveKind {
    Json,
    Xml,
    Text,
    /// Binary bytes the user explicitly asked to see as text: rendered
    /// lossily, one source slice at a time.
    TextLossy,
    Hex,
    Base64,
}

impl EffectiveKind {
    pub fn label(self) -> &'static str {
        match self {
            EffectiveKind::Json => "JSON",
            EffectiveKind::Xml => "XML",
            EffectiveKind::Text => "Text",
            EffectiveKind::TextLossy => "Text (lossy)",
            EffectiveKind::Hex => "Hex",
            EffectiveKind::Base64 => "Base64",
        }
    }
}

/// Resolve a requested mode. `json_hint` means the transport already
/// formatted the body as JSON or the content type says JSON; `xml_hint`
/// means the content type says XML.
///
/// Explicit requests win except where they cannot be honoured: JSON over a
/// binary body shows hex, and JSON over non-JSON shows the raw text (the
/// caller surfaces a note saying so instead of silently pretending).
/// An explicit XML request resolves to XML even without a hint (unlike
/// JSON, there is no transport pre-check to key off): the caller attempts
/// to parse it and falls back to raw text with a visible error on failure.
pub fn resolve_mode(
    requested: Mode,
    binary: bool,
    json_hint: bool,
    xml_hint: bool,
) -> EffectiveKind {
    match requested {
        Mode::Hex => EffectiveKind::Hex,
        Mode::Base64 => EffectiveKind::Base64,
        Mode::Text => {
            if binary {
                EffectiveKind::TextLossy
            } else {
                EffectiveKind::Text
            }
        }
        Mode::Json => {
            if binary {
                EffectiveKind::Hex
            } else if json_hint {
                EffectiveKind::Json
            } else {
                EffectiveKind::Text
            }
        }
        Mode::Xml => {
            if binary {
                EffectiveKind::Hex
            } else {
                EffectiveKind::Xml
            }
        }
        Mode::Auto => {
            if binary {
                EffectiveKind::Hex
            } else if json_hint {
                EffectiveKind::Json
            } else if xml_hint {
                EffectiveKind::Xml
            } else {
                EffectiveKind::Text
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Paging over text.
// ---------------------------------------------------------------------------

/// Prefix of `source` covering at most `max` lines, as a borrow — paging a
/// huge body costs a scan for newlines, not a copy of the body.
pub fn first_lines(source: &str, max: usize) -> &str {
    let mut seen = 0;
    for (i, b) in source.bytes().enumerate() {
        if b == b'\n' {
            seen += 1;
            if seen == max {
                return &source[..=i];
            }
        }
    }
    source
}

/// Use the same boundaries for rendering and search without building a
/// page index proportional to the size of a completed event stream.
pub fn text_page(source: &str, start: usize) -> &str {
    let end = source.floor_char_boundary((start + PAGE_BYTES).min(source.len()));
    first_lines(&source[start..end], PAGE_LINES)
}

pub fn align_down(value: usize, align: usize) -> usize {
    if align == 0 {
        value
    } else {
        value - value % align
    }
}

// ---------------------------------------------------------------------------
// Hex and Base64 representations (generated per page).
// ---------------------------------------------------------------------------

/// One hex dump line: `00000000  61 62 …  |ascii…|`, hex and ASCII fields
/// padded so every line lines up.
pub fn hex_line(bytes: &[u8], offset: usize) -> String {
    let mut hex = String::with_capacity(48);
    for (i, b) in bytes.iter().enumerate() {
        if i == 8 {
            hex.push(' ');
        }
        if i > 0 {
            hex.push(' ');
        }
        hex.push_str(&format!("{b:02x}"));
    }
    while hex.len() < 48 {
        hex.push(' ');
    }
    let mut ascii = String::with_capacity(16);
    for &b in bytes {
        ascii.push(if (0x20..0x7f).contains(&b) {
            b as char
        } else {
            '.'
        });
    }
    while ascii.len() < 16 {
        ascii.push(' ');
    }
    format!("{offset:08x}  {hex}  |{ascii}|")
}

/// Hex dump of `bytes[start..]` for at most `max_lines` lines.
pub fn hex_range(bytes: &[u8], start: usize, max_lines: usize) -> String {
    let mut out = String::new();
    let mut offset = start;
    let mut lines = 0;
    while offset < bytes.len() && lines < max_lines {
        let end = (offset + HEX_BYTES_PER_LINE).min(bytes.len());
        if lines > 0 {
            out.push('\n');
        }
        out.push_str(&hex_line(&bytes[offset..end], offset));
        offset = end;
        lines += 1;
    }
    out
}

pub fn hex_all(bytes: &[u8]) -> String {
    hex_range(bytes, 0, usize::MAX)
}

/// Base64 of `bytes[start..]`, wrapped at 76 characters per line, at most
/// `max_lines` lines. Page starts must be multiples of
/// [`B64_BYTES_PER_LINE`] (every start the viewer produces is), which keeps
/// interior lines padding-free and pages freely concatenable.
pub fn base64_range(bytes: &[u8], start: usize, max_lines: usize) -> String {
    let mut out = String::new();
    let mut offset = start;
    let mut lines = 0;
    while offset < bytes.len() && lines < max_lines {
        let end = (offset + B64_BYTES_PER_LINE).min(bytes.len());
        if lines > 0 {
            out.push('\n');
        }
        out.push_str(&STANDARD.encode(&bytes[offset..end]));
        offset = end;
        lines += 1;
    }
    out
}

pub fn base64_all(bytes: &[u8]) -> String {
    STANDARD.encode(bytes)
}

/// Keep each UTF-8 sequence (including a malformed sequence replaced by
/// a single U+FFFD) on one page. Stray continuation bytes are data too.
pub fn lossy_range(bytes: &[u8], start: usize, max_bytes: usize) -> (String, usize) {
    let from = start.min(bytes.len());
    let mut to = from.saturating_add(max_bytes).min(bytes.len());
    if to < bytes.len() && (0x80..0xc0).contains(&bytes[to]) {
        // Only the last three bytes could start a sequence crossing the cut.
        for lead in (from.max(to.saturating_sub(3))..to).rev() {
            if (0x80..0xc0).contains(&bytes[lead]) {
                continue;
            }
            let tail = &bytes[lead..(lead + 4).min(bytes.len())];
            let chunk = tail.utf8_chunks().next().unwrap();
            let width = chunk
                .valid()
                .chars()
                .next()
                .map_or(chunk.invalid().len(), char::len_utf8);
            if lead + width > to {
                to = if lead > from { lead } else { lead + width };
            }
            break;
        }
    }
    let mut lines = 0;
    for (i, &byte) in bytes[from..to].iter().enumerate() {
        if byte == b'\n' {
            lines += 1;
            if lines == PAGE_LINES {
                to = from + i + 1;
                break;
            }
        }
    }
    (String::from_utf8_lossy(&bytes[from..to]).into_owned(), to)
}

pub fn lossy_all(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

// ---------------------------------------------------------------------------
// Search. Matches are non-overlapping, left to right. Case-insensitive
// matching folds ASCII only (the previous viewer's documented behaviour);
// ASCII bytes never occur inside a multi-byte UTF-8 sequence, so byte
// offsets stay on char boundaries for text haystacks.
// ---------------------------------------------------------------------------

pub fn contains_case(haystack: &str, needle: &str, case_sensitive: bool) -> bool {
    needle.is_empty()
        || if case_sensitive {
            haystack.contains(needle)
        } else {
            haystack
                .as_bytes()
                .windows(needle.len())
                .any(|w| w.eq_ignore_ascii_case(needle.as_bytes()))
        }
}

/// Byte offsets of every non-overlapping match, capped at
/// [`MAX_MATCHES`]; the flag reports that at least one more match exists.
pub fn find_matches(haystack: &str, needle: &str, case_sensitive: bool) -> (Vec<usize>, bool) {
    let mut out = Vec::new();
    if needle.is_empty() || needle.len() > haystack.len() {
        return (out, false);
    }
    // Use the standard substring search even for long, repetitive queries.
    // ASCII folding preserves offsets. Overlap chunks just enough to see a
    // match spanning the cut without duplicating a non-overlapping hit.
    let folded;
    let mut scratch = String::new();
    let needle = if case_sensitive {
        needle
    } else {
        folded = needle.to_ascii_lowercase();
        &folded
    };
    let mut start = 0;
    while start + needle.len() <= haystack.len() {
        let end = if case_sensitive {
            haystack.len()
        } else {
            haystack.ceil_char_boundary(start + PAGE_BYTES.max(needle.len()) + needle.len() - 1)
        };
        let mut chunk = &haystack[start..end];
        if !case_sensitive {
            scratch.clear();
            scratch.push_str(chunk);
            scratch.make_ascii_lowercase();
            chunk = &scratch;
        }
        for (offset, _) in chunk.match_indices(needle) {
            if out.len() == MAX_MATCHES {
                return (out, true);
            }
            out.push(start + offset);
        }
        if end == haystack.len() {
            break;
        }
        start = haystack.ceil_char_boundary(end + 1 - needle.len());
        if let Some(&last) = out.last() {
            start = start.max(last + needle.len());
        }
    }
    (out, false)
}

/// Source byte at which to open the page and UTF-8 byte offset within
/// the rendered page. Generated previews can have very different lengths.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    pub page: usize,
    pub offset: usize,
}

pub fn find_text_page_starts(
    display: &str,
    needle: &str,
    case_sensitive: bool,
) -> (Vec<Hit>, bool) {
    let (offsets, truncated) = find_matches(display, needle, case_sensitive);
    let mut start = 0;
    let mut end = 0;
    let hits = offsets
        .into_iter()
        .map(|offset| {
            while offset >= end {
                start = end;
                end += text_page(display, start).len();
            }
            // Start a page at a straddling match so it is visible in full
            // whenever the query itself fits on a page.
            let page = if offset + needle.len() <= end {
                start
            } else {
                offset
            };
            Hit {
                page,
                offset: offset - page,
            }
        })
        .collect();
    (hits, truncated)
}

/// Hex and Base64 have fixed source page sizes. Search exactly the
/// rendered lines, excluding the artificial breaks between them.
fn find_encoded(
    bytes: &[u8],
    needle: &str,
    case_sensitive: bool,
    page_size: usize,
    render: fn(&[u8], usize, usize) -> String,
) -> (Vec<Hit>, bool) {
    let mut out = Vec::new();
    if needle.is_empty() || needle.contains('\n') {
        return (out, false);
    }
    for page in (0..bytes.len()).step_by(page_size) {
        let text = render(bytes, page, PAGE_LINES);
        for offset in find_matches(&text, needle, case_sensitive).0 {
            if out.len() == MAX_MATCHES {
                return (out, true);
            }
            out.push(Hit { page, offset });
        }
    }
    (out, false)
}

pub fn find_hex_page_starts(bytes: &[u8], needle: &str, case_sensitive: bool) -> (Vec<Hit>, bool) {
    find_encoded(bytes, needle, case_sensitive, HEX_PAGE_BYTES, hex_range)
}

pub fn find_base64_page_starts(
    bytes: &[u8],
    needle: &str,
    case_sensitive: bool,
) -> (Vec<Hit>, bool) {
    find_encoded(bytes, needle, case_sensitive, B64_PAGE_BYTES, base64_range)
}

/// Carry the undecided suffix across cuts. Accumulate at least another
/// needle's worth before rescanning it, even for queries many pages long.
fn lossy_offsets(bytes: &[u8], needle: &str, case_sensitive: bool) -> (Vec<usize>, bool) {
    let mut offsets = Vec::new();
    if needle.is_empty() || needle.len() > bytes.len().saturating_mul(3) {
        return (offsets, false);
    }
    let mut window = String::new();
    let mut base = 0;
    let mut source = 0;
    while source < bytes.len() {
        let (page, end) = lossy_range(bytes, source, PAGE_BYTES);
        source = end;
        window.push_str(&page);
        if source < bytes.len() && window.len() < PAGE_BYTES.max(2 * needle.len()) {
            continue;
        }
        let (hits, truncated) = find_matches(&window, needle, case_sensitive);
        let mut resume = window.ceil_char_boundary((window.len() + 1).saturating_sub(needle.len()));
        for offset in hits {
            if offsets.len() == MAX_MATCHES {
                return (offsets, true);
            }
            offsets.push(base + offset);
            resume = resume.max(offset + needle.len());
        }
        if truncated {
            return (offsets, true);
        }
        window.drain(..resume);
        base += resume;
    }
    (offsets, false)
}

/// Translate a decoded character boundary back to the original bytes.
/// Each invalid chunk contributes one replacement character.
fn source_offset(bytes: &[u8], mut decoded: usize) -> usize {
    let mut source = 0;
    for chunk in bytes.utf8_chunks() {
        let valid = chunk.valid().len();
        if decoded <= valid {
            return source + decoded;
        }
        decoded -= valid + char::REPLACEMENT_CHARACTER.len_utf8();
        source += valid + chunk.invalid().len();
    }
    source
}

pub fn find_lossy_page_starts(
    bytes: &[u8],
    needle: &str,
    case_sensitive: bool,
) -> (Vec<Hit>, bool) {
    let (offsets, truncated) = lossy_offsets(bytes, needle, case_sensitive);
    // Replay only through the last hit instead of indexing every page or
    // retaining a source mapping for every decoded byte.
    let mut page = 0;
    let mut end = 0;
    let mut base = 0;
    let mut limit = 0;
    let hits = offsets
        .into_iter()
        .map(|position| {
            while position >= limit {
                page = end;
                base = limit;
                let (text, next) = lossy_range(bytes, page, PAGE_BYTES);
                end = next;
                limit += text.len();
            }
            let offset = position - base;
            if position + needle.len() <= limit {
                Hit { page, offset }
            } else {
                // Non-overlapping matches cross each cut at most once.
                Hit {
                    page: page + source_offset(&bytes[page..end], offset),
                    offset: 0,
                }
            }
        })
        .collect();
    (hits, truncated)
}

// ---------------------------------------------------------------------------
// XML pretty-printing and bounded XPath.
//
// Supported XPath (anything else is an error naming the offending spot,
// never a silent no-match):
//   * steps joined by `/` (children) or `//` (descendants); the leading
//     `/` may be omitted (relative to the document root)
//   * element steps by local name, `*`, `prefix:local` (the prefix is
//     ignored and the local name matched) or `{namespace-uri}local`
//   * `.` and `..` steps
//   * predicates `[n]` (1-based, per parent), `[last()]`, `[@attr]` and
//     `[@attr='value']` (single or double quotes)
//   * final steps `@attr` / `@*` and `text()`
// Deliberately unsupported: unions (`|`), axes (`child::`), other
// functions (`contains(...)`, `position()=...`) and arithmetic.
// DTDs are rejected by the parser options, and bodies over
// [`MAX_XML_BYTES`] / [`MAX_XML_NODES`] are not parsed at all.
// ---------------------------------------------------------------------------

/// Nesting beyond this depth renders as an ellipsis comment, so a
/// pathological body cannot overflow the stack while pretty-printing.
const MAX_XML_DEPTH: usize = 100;
const MAX_XPATH_STEPS: usize = 64;
const MAX_XPATH_PREDICATES_PER_STEP: usize = 8;

/// Why XML parsing or XPath evaluation failed. The viewer turns
/// `InvalidPath` into an "Invalid path" status and `InvalidXml` into an
/// "Invalid XML" status, each with the message shown in a warning bar.
#[derive(Debug)]
pub enum XPathError {
    InvalidPath(String),
    InvalidXml(String),
}

pub struct XPathMatches {
    pub values: Vec<String>,
    pub truncated: bool,
}

/// Parse an XML body, refusing DTDs and bodies over the size/node limits.
pub fn parse_xml(text: &str) -> Result<Document<'_>, String> {
    if text.len() > MAX_XML_BYTES {
        return Err(format!(
            "XML exceeds the 1 MiB parsing limit ({} bytes).",
            text.len()
        ));
    }
    let options = ParsingOptions {
        allow_dtd: false,
        nodes_limit: MAX_XML_NODES,
        ..Default::default()
    };
    Document::parse_with_options(text, options).map_err(|e| match e {
        XmlError::DtdDetected => "DTD is not allowed in XML responses.".to_owned(),
        XmlError::NodesLimitReached => {
            format!("XML exceeds the {MAX_XML_NODES}-node parsing limit.")
        }
        e => format!("Invalid XML: {e}"),
    })
}

/// Pretty-print a whole XML document: element-only content is indented
/// one level per nesting, while mixed/text content stays inline so its
/// whitespace is preserved exactly.
pub fn format_xml_document(text: &str) -> Result<String, String> {
    let doc = parse_xml(text)?;
    Ok(render_document(&doc, text))
}

fn render_document(doc: &Document<'_>, source: &str) -> String {
    let mut parts = Vec::new();
    if let Some(declaration) = xml_declaration(source) {
        parts.push(declaration.to_owned());
    }
    for child in doc.root().children() {
        if child.is_element() {
            parts.push(render_element(child, 0, false, false));
        } else if child.is_comment() {
            parts.push(format!("<!--{}-->", child.text().unwrap_or_default()));
        } else if child.is_pi() {
            parts.push(render_pi(child));
        }
    }
    parts.join("\n")
}

fn xml_declaration(source: &str) -> Option<&str> {
    let trimmed = source.trim_start();
    if !trimmed.starts_with("<?xml") {
        return None;
    }
    let after = &trimmed[5..];
    if !after.starts_with(|c: char| c.is_whitespace() || c == '?') {
        return None;
    }
    let end = trimmed.find("?>")?;
    Some(&trimmed[..end + 2])
}

fn render_pi(node: Node<'_, '_>) -> String {
    match node.pi() {
        Some(pi) => match pi.value {
            Some(value) if !value.is_empty() => format!("<?{} {}?>", pi.target, value),
            _ => format!("<?{}?>", pi.target),
        },
        None => String::new(),
    }
}

fn render_element(node: Node<'_, '_>, depth: usize, inline: bool, snippet_root: bool) -> String {
    if depth > MAX_XML_DEPTH {
        return "<!-- \u{2026} -->".to_owned();
    }
    let qname = element_qname(node);
    let mut open = String::new();
    open.push('<');
    open.push_str(&qname);
    open.push_str(&namespace_decls(node, snippet_root));
    for attr in node.attributes() {
        open.push(' ');
        open.push_str(&attr_qname(node, attr));
        open.push_str("=\"");
        escape_attr_into(attr.value(), &mut open);
        open.push('"');
    }
    let children: Vec<_> = node.children().collect();
    if children.is_empty() {
        open.push_str("/>");
        return open;
    }
    open.push('>');
    let close = format!("</{qname}>");
    let has_text = children
        .iter()
        .any(|c| c.is_text() && !c.text().unwrap_or_default().trim().is_empty());
    let has_non_text = children.iter().any(|c| !c.is_text());
    if !inline && has_non_text && !has_text {
        let indent = "  ".repeat(depth + 1);
        let mut lines = Vec::new();
        for child in &children {
            if child.is_element() {
                lines.push(format!(
                    "{indent}{}",
                    render_element(*child, depth + 1, false, false)
                ));
            } else if child.is_comment() {
                lines.push(format!(
                    "{indent}<!--{}-->",
                    child.text().unwrap_or_default()
                ));
            } else if child.is_pi() {
                lines.push(format!("{indent}{}", render_pi(*child)));
            }
            // Whitespace-only text between elements is formatting noise.
        }
        if lines.is_empty() {
            return format!("{open}{close}");
        }
        return format!(
            "{open}\n{}\n{}{close}",
            lines.join("\n"),
            "  ".repeat(depth)
        );
    }
    let mut out = open;
    for child in &children {
        render_inline(*child, depth + 1, &mut out);
    }
    out.push_str(&close);
    out
}

fn render_inline(node: Node<'_, '_>, depth: usize, out: &mut String) {
    if node.is_text() {
        escape_text_into(node.text().unwrap_or_default(), out);
    } else if node.is_element() {
        out.push_str(&render_element(node, depth, true, false));
    } else if node.is_comment() {
        out.push_str("<!--");
        out.push_str(node.text().unwrap_or_default());
        out.push_str("-->");
    } else if node.is_pi() {
        out.push_str(&render_pi(node));
    }
}

fn element_qname(node: Node<'_, '_>) -> String {
    let tag = node.tag_name();
    match tag.namespace() {
        Some(uri) => match node.lookup_prefix(uri) {
            Some(prefix) => format!("{prefix}:{}", tag.name()),
            None => tag.name().to_owned(),
        },
        None => tag.name().to_owned(),
    }
}

fn attr_qname(node: Node<'_, '_>, attr: roxmltree::Attribute<'_, '_>) -> String {
    match attr.namespace() {
        Some(uri) => match node.lookup_prefix(uri) {
            Some(prefix) => format!("{prefix}:{}", attr.name()),
            None => attr.name().to_owned(),
        },
        None => attr.name().to_owned(),
    }
}

/// Namespace declarations to print on `node`: its own declarations, or
/// every in-scope binding when rendering a standalone XPath snippet
/// (`snippet_root`), so copied snippets keep their meaning.
fn namespace_decls(node: Node<'_, '_>, include_inherited: bool) -> String {
    let parent_ns: Vec<(Option<String>, String)> = if include_inherited {
        Vec::new()
    } else {
        node.parent()
            .filter(|p| p.is_element())
            .map(|p| {
                p.namespaces()
                    .map(|ns| (ns.name().map(str::to_owned), ns.uri().to_owned()))
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut out = String::new();
    for ns in node.namespaces() {
        let key = (ns.name().map(str::to_owned), ns.uri().to_owned());
        if parent_ns.contains(&key) {
            continue;
        }
        out.push_str(" xmlns");
        if let Some(prefix) = ns.name() {
            out.push(':');
            out.push_str(prefix);
        }
        out.push_str("=\"");
        escape_attr_into(ns.uri(), &mut out);
        out.push('"');
    }
    out
}

fn escape_text_into(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            other => out.push(other),
        }
    }
}

fn escape_attr_into(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '"' => out.push_str("&quot;"),
            '\n' => out.push_str("&#10;"),
            '\t' => out.push_str("&#9;"),
            '\r' => out.push_str("&#13;"),
            other => out.push(other),
        }
    }
}

// -- Bounded XPath -------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Axis {
    Child,
    Descendant,
}

#[derive(Clone, Debug)]
enum Pred {
    Pos(usize),
    Last,
    AttrExists {
        ns: Option<String>,
        local: String,
    },
    AttrEq {
        ns: Option<String>,
        local: String,
        value: String,
    },
}

#[derive(Clone, Debug)]
enum StepKind {
    Element { ns: Option<String>, local: String },
    Attr { ns: Option<String>, local: String },
    Text,
    Current,
    Parent,
}

struct Step {
    axis: Axis,
    kind: StepKind,
    predicates: Vec<Pred>,
}

/// Evaluate the bounded XPath subset documented at the top of this
/// section against an XML body. Element results are formatted snippets
/// (the snippet root carries its in-scope namespaces); `@attr` and
/// `text()` results are the raw values, one per match.
pub fn eval_xpath(text: &str, path: &str) -> Result<XPathMatches, XPathError> {
    let steps = parse_xpath(path).map_err(XPathError::InvalidPath)?;
    let doc = parse_xml(text).map_err(XPathError::InvalidXml)?;
    let mut current: Vec<Node<'_, '_>> = vec![doc.root()];
    for step in &steps {
        match &step.kind {
            StepKind::Attr { ns, local } => {
                let contexts = expand_axis_contexts(&current, step.axis);
                let mut values = Vec::new();
                for node in contexts {
                    if !node.is_element() {
                        continue;
                    }
                    for attr in node.attributes() {
                        if attr_matches(attr, ns, local) {
                            if values.len() >= MAX_XPATH_MATCHES {
                                return Ok(XPathMatches {
                                    values,
                                    truncated: true,
                                });
                            }
                            values.push(attr.value().to_owned());
                        }
                    }
                }
                return Ok(XPathMatches {
                    values,
                    truncated: false,
                });
            }
            StepKind::Text => {
                let contexts = expand_axis_contexts(&current, step.axis);
                let mut values = Vec::new();
                for node in contexts {
                    for child in node.children() {
                        if child.is_text() {
                            if values.len() >= MAX_XPATH_MATCHES {
                                return Ok(XPathMatches {
                                    values,
                                    truncated: true,
                                });
                            }
                            values.push(child.text().unwrap_or_default().to_owned());
                        }
                    }
                }
                return Ok(XPathMatches {
                    values,
                    truncated: false,
                });
            }
            StepKind::Current => {
                current = expand_axis_contexts(&current, step.axis);
            }
            StepKind::Parent => {
                let contexts = expand_axis_contexts(&current, step.axis);
                current = contexts.iter().filter_map(|n| n.parent()).collect();
                dedup_nodes(&mut current);
            }
            StepKind::Element { ns, local } => {
                let mut next = Vec::new();
                for parent in expand_axis_contexts(&current, step.axis) {
                    apply_child_step(parent, ns, local, &step.predicates, &mut next);
                }
                dedup_nodes(&mut next);
                current = next;
            }
        }
    }
    let mut truncated = current.len() > MAX_XPATH_MATCHES;
    let mut values = Vec::new();
    let mut budget = 4 * MAX_XML_BYTES;
    for node in current.iter().take(MAX_XPATH_MATCHES) {
        let value = render_element(*node, 0, false, true);
        if value.len() > budget {
            truncated = true;
            break;
        }
        budget -= value.len();
        values.push(value);
    }
    Ok(XPathMatches { values, truncated })
}

/// Display text for a match set: one value per line.
pub fn format_xpath_matches(values: &[String]) -> String {
    values.join("\n")
}

fn expand_axis_contexts<'a, 'input>(
    nodes: &[Node<'a, 'input>],
    axis: Axis,
) -> Vec<Node<'a, 'input>> {
    if axis == Axis::Child {
        return nodes.to_vec();
    }
    let mut out = Vec::new();
    // Nodes arrive in document order. Each subtree only needs visiting once.
    let mut end = None;
    for node in nodes {
        if end.is_some_and(|id| node.id().get_usize() <= id) {
            continue;
        }
        out.extend(node.descendants());
        end = out.last().map(|n| n.id().get_usize());
    }
    out
}

fn dedup_nodes(nodes: &mut Vec<Node<'_, '_>>) {
    nodes.sort_by_key(|n| n.id().get_usize());
    nodes.dedup_by(|a, b| a.id() == b.id());
}

fn apply_child_step<'a, 'input>(
    parent: Node<'a, 'input>,
    ns: &Option<String>,
    local: &str,
    predicates: &[Pred],
    next: &mut Vec<Node<'a, 'input>>,
) {
    if !parent.is_element() && !parent.is_root() {
        return;
    }
    let mut group: Vec<Node<'a, 'input>> = parent
        .children()
        .filter(|c| c.is_element() && element_matches(*c, ns, local))
        .collect();
    for pred in predicates {
        group = apply_predicate(group, pred);
        if group.is_empty() {
            break;
        }
    }
    next.extend(group);
}

fn apply_predicate<'a, 'input>(group: Vec<Node<'a, 'input>>, pred: &Pred) -> Vec<Node<'a, 'input>> {
    match pred {
        Pred::Pos(n) => group
            .into_iter()
            .nth(n.saturating_sub(1))
            .into_iter()
            .collect(),
        Pred::Last => group.into_iter().last().into_iter().collect(),
        Pred::AttrExists { ns, local } => group
            .into_iter()
            .filter(|n| n.attributes().any(|a| attr_matches(a, ns, local)))
            .collect(),
        Pred::AttrEq { ns, local, value } => group
            .into_iter()
            .filter(|n| {
                n.attributes()
                    .any(|a| attr_matches(a, ns, local) && a.value() == value)
            })
            .collect(),
    }
}

fn element_matches(node: Node<'_, '_>, ns: &Option<String>, local: &str) -> bool {
    if local != "*" && node.tag_name().name() != local {
        return false;
    }
    match ns {
        Some(uri) => node.tag_name().namespace() == Some(uri.as_str()),
        None => true,
    }
}

fn attr_matches(attr: roxmltree::Attribute<'_, '_>, ns: &Option<String>, local: &str) -> bool {
    if local != "*" && attr.name() != local {
        return false;
    }
    match ns {
        Some(uri) => attr.namespace() == Some(uri.as_str()),
        None => true,
    }
}

fn invalid_xpath(chars: &[char], pos: usize) -> String {
    let near: String = chars[pos.min(chars.len())..]
        .iter()
        .take(12)
        .collect::<String>()
        .trim()
        .to_owned();
    if near.is_empty() {
        format!("Invalid XPath at position {pos}")
    } else {
        format!("Invalid XPath near \"{near}\"")
    }
}

fn unsupported_xpath(chars: &[char], pos: usize, what: &str) -> String {
    let near: String = chars[pos.min(chars.len())..]
        .iter()
        .take(12)
        .collect::<String>()
        .trim()
        .to_owned();
    if near.is_empty() {
        format!("Unsupported XPath ({what}) at position {pos}")
    } else {
        format!("Unsupported XPath ({what}) near \"{near}\"")
    }
}

fn is_name_delim(c: char) -> bool {
    c == '/'
        || c == '['
        || c == ']'
        || c == '|'
        || c == '='
        || c == '('
        || c == ')'
        || c.is_whitespace()
}

fn consume_name_token(chars: &[char], pos: &mut usize) -> String {
    let start = *pos;
    while let Some(&c) = chars.get(*pos) {
        if is_name_delim(c) {
            break;
        }
        *pos += 1;
    }
    chars[start..*pos].iter().collect()
}

/// Split a name token into an optional Clark-notation namespace filter
/// and the local name to match. A `prefix:` prefix is accepted and
/// ignored (matching is by local name); `{uri}` filters by namespace.
fn parse_qname_token(
    token: &str,
    chars: &[char],
    pos: usize,
) -> Result<(Option<String>, String), String> {
    if let Some(rest) = token.strip_prefix('{') {
        let Some(end) = rest.find('}') else {
            return Err(invalid_xpath(chars, pos));
        };
        let uri = &rest[..end];
        let local = &rest[end + 1..];
        if uri.is_empty() {
            return Err(invalid_xpath(chars, pos));
        }
        validate_local_name(local, chars, pos)?;
        return Ok((Some(uri.to_owned()), local.to_owned()));
    }
    if token.contains("::") {
        return Err(unsupported_xpath(
            chars,
            pos,
            "axes such as child:: are not supported",
        ));
    }
    let local = match token.split_once(':') {
        Some((_prefix, local)) => {
            if local.contains(':') {
                return Err(invalid_xpath(chars, pos));
            }
            local
        }
        None => token,
    };
    validate_local_name(local, chars, pos)?;
    Ok((None, local.to_owned()))
}

fn validate_local_name(local: &str, chars: &[char], pos: usize) -> Result<(), String> {
    let valid = local == "*"
        || (!local.is_empty()
            && !local.starts_with(|c: char| c.is_ascii_digit())
            && local
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.')));
    if valid {
        Ok(())
    } else {
        Err(invalid_xpath(chars, pos))
    }
}

fn parse_xpath(path: &str) -> Result<Vec<Step>, String> {
    let chars: Vec<char> = path.chars().collect();
    let mut pos = 0;
    skip_ws(&chars, &mut pos);
    if pos >= chars.len() {
        return Err("Invalid XPath: path is empty".to_owned());
    }
    let mut axis = if chars.get(pos) == Some(&'/') {
        if chars.get(pos + 1) == Some(&'/') {
            pos += 2;
            Axis::Descendant
        } else {
            pos += 1;
            Axis::Child
        }
    } else {
        Axis::Child
    };
    let mut steps: Vec<Step> = Vec::new();
    loop {
        skip_ws(&chars, &mut pos);
        if pos >= chars.len() {
            return Err(invalid_xpath(&chars, pos));
        }
        let kind = parse_step_kind(&chars, &mut pos)?;
        let terminal = matches!(kind, StepKind::Attr { .. } | StepKind::Text);
        let mut predicates = Vec::new();
        loop {
            skip_ws(&chars, &mut pos);
            if chars.get(pos) != Some(&'[') {
                break;
            }
            if terminal {
                return Err(unsupported_xpath(
                    &chars,
                    pos,
                    "@attr and text() steps must come last and take no predicates",
                ));
            }
            if matches!(kind, StepKind::Current | StepKind::Parent) {
                return Err(unsupported_xpath(
                    &chars,
                    pos,
                    ". and .. steps take no predicates",
                ));
            }
            predicates.push(parse_predicate(&chars, &mut pos)?);
            if predicates.len() > MAX_XPATH_PREDICATES_PER_STEP {
                return Err(unsupported_xpath(&chars, pos, "too many predicates"));
            }
        }
        steps.push(Step {
            axis,
            kind,
            predicates,
        });
        if steps.len() > MAX_XPATH_STEPS {
            return Err(unsupported_xpath(&chars, pos, "too many steps"));
        }
        skip_ws(&chars, &mut pos);
        if pos >= chars.len() {
            return Ok(steps);
        }
        match chars[pos] {
            '/' => {
                if terminal {
                    return Err(unsupported_xpath(
                        &chars,
                        pos,
                        "@attr and text() steps must come last",
                    ));
                }
                if chars.get(pos + 1) == Some(&'/') {
                    axis = Axis::Descendant;
                    pos += 2;
                } else {
                    axis = Axis::Child;
                    pos += 1;
                }
            }
            '|' => {
                return Err(unsupported_xpath(
                    &chars,
                    pos,
                    "unions (|) are not supported",
                ));
            }
            _ => return Err(invalid_xpath(&chars, pos)),
        }
    }
}

fn parse_step_kind(chars: &[char], pos: &mut usize) -> Result<StepKind, String> {
    let start = *pos;
    match chars.get(*pos) {
        Some('@') => {
            *pos += 1;
            skip_ws(chars, pos);
            let token_start = *pos;
            let token = consume_name_token(chars, pos);
            if token.is_empty() {
                return Err(invalid_xpath(chars, token_start));
            }
            let (ns, local) = parse_qname_token(&token, chars, token_start)?;
            Ok(StepKind::Attr { ns, local })
        }
        Some('.') => {
            if chars.get(*pos + 1) == Some(&'.') {
                *pos += 2;
                Ok(StepKind::Parent)
            } else if matches!(chars.get(*pos + 1), None | Some(&'/') | Some(&'['))
                || chars.get(*pos + 1).is_some_and(|c| c.is_whitespace())
            {
                *pos += 1;
                Ok(StepKind::Current)
            } else {
                Err(invalid_xpath(chars, start))
            }
        }
        _ if is_text_step(chars, *pos) => {
            *pos += 4;
            skip_ws(chars, pos);
            *pos += 1; // '('
            skip_ws(chars, pos);
            if chars.get(*pos) != Some(&')') {
                return Err(invalid_xpath(chars, *pos));
            }
            *pos += 1;
            Ok(StepKind::Text)
        }
        _ => {
            let token_start = *pos;
            let token = consume_name_token(chars, pos);
            if token.is_empty() {
                return Err(invalid_xpath(chars, token_start));
            }
            let (ns, local) = parse_qname_token(&token, chars, token_start)?;
            Ok(StepKind::Element { ns, local })
        }
    }
}

/// True when the `text` at `pos` is a `text()` node test rather than an
/// element named `text`.
fn is_text_step(chars: &[char], pos: usize) -> bool {
    if chars[pos..].iter().take(4).collect::<String>() != "text" {
        return false;
    }
    let mut next = pos + 4;
    while chars.get(next).is_some_and(|c| c.is_whitespace()) {
        next += 1;
    }
    chars.get(next) == Some(&'(')
}

fn parse_predicate(chars: &[char], pos: &mut usize) -> Result<Pred, String> {
    *pos += 1; // '['
    skip_ws(chars, pos);
    let start = *pos;
    let pred = match chars.get(*pos) {
        Some(c) if c.is_ascii_digit() => {
            while chars.get(*pos).is_some_and(|c| c.is_ascii_digit()) {
                *pos += 1;
            }
            let text: String = chars[start..*pos].iter().collect();
            let Ok(n) = text.parse::<usize>() else {
                return Err(invalid_xpath(chars, start));
            };
            if n == 0 {
                return Err(invalid_xpath(chars, start));
            }
            Pred::Pos(n)
        }
        Some('-') => {
            return Err(unsupported_xpath(
                chars,
                start,
                "negative positions are not supported",
            ));
        }
        Some('@') => {
            *pos += 1;
            skip_ws(chars, pos);
            let token_start = *pos;
            let token = consume_name_token(chars, pos);
            if token.is_empty() {
                return Err(invalid_xpath(chars, token_start));
            }
            let (ns, local) = parse_qname_token(&token, chars, token_start)?;
            skip_ws(chars, pos);
            if chars.get(*pos) == Some(&'=') {
                *pos += 1;
                skip_ws(chars, pos);
                let value = parse_xpath_string(chars, pos)?;
                Pred::AttrEq { ns, local, value }
            } else {
                Pred::AttrExists { ns, local }
            }
        }
        Some(c) if c.is_alphabetic() || *c == '_' => {
            let token = consume_name_token(chars, pos);
            if token != "last" {
                return Err(unsupported_xpath(
                    chars,
                    start,
                    "only [last()] and [@attr] predicates are supported",
                ));
            }
            skip_ws(chars, pos);
            if chars.get(*pos) != Some(&'(') {
                return Err(invalid_xpath(chars, *pos));
            }
            *pos += 1;
            skip_ws(chars, pos);
            if chars.get(*pos) != Some(&')') {
                return Err(invalid_xpath(chars, *pos));
            }
            *pos += 1;
            Pred::Last
        }
        _ => return Err(invalid_xpath(chars, *pos)),
    };
    skip_ws(chars, pos);
    if chars.get(*pos) != Some(&']') {
        return Err(invalid_xpath(chars, *pos));
    }
    *pos += 1;
    Ok(pred)
}

fn parse_xpath_string(chars: &[char], pos: &mut usize) -> Result<String, String> {
    let open = *pos;
    let Some(quote) = chars.get(*pos).copied() else {
        return Err(invalid_xpath(chars, open));
    };
    if quote != '\'' && quote != '"' {
        return Err(invalid_xpath(chars, open));
    }
    *pos += 1;
    let mut value = String::new();
    loop {
        let Some(&c) = chars.get(*pos) else {
            return Err(invalid_xpath(chars, open));
        };
        *pos += 1;
        match c {
            '\\' => {
                let Some(&escaped) = chars.get(*pos) else {
                    return Err(invalid_xpath(chars, open));
                };
                *pos += 1;
                value.push(match escaped {
                    'n' => '\n',
                    't' => '\t',
                    'r' => '\r',
                    other => other,
                });
            }
            c if c == quote => break,
            other => value.push(other),
        }
    }
    Ok(value)
}

// ---------------------------------------------------------------------------
// Basic JSONPath: `$`, `.name`, `['name']`, `[index]` (negative counts from
// the end), `[*]`/`.*`, and `..name`/`..*`/`..[seg]` recursive descent.
// Filters and unions are deliberately not supported and report an error at
// the offending position rather than silently matching nothing.
// ---------------------------------------------------------------------------

#[derive(Debug)]
enum Segment {
    Child(String),
    Index(i64),
    Wildcard,
    /// Recursive descent applying the wrapped segment at every depth.
    Descend(Box<Segment>),
}

// Recursive descent can select overlapping subtrees. Borrow them through
// formatting so a large nested object isn't cloned once for each ancestor.
pub struct JsonPathMatches<'a> {
    pub values: Vec<&'a Value>,
    pub truncated: bool,
}

pub fn eval_jsonpath_value<'a>(
    value: &'a Value,
    path: &str,
) -> Result<JsonPathMatches<'a>, String> {
    let segments = parse_jsonpath(path)?;
    let mut current = vec![value];
    // Bound repeated recursive descent as well as the final result count.
    let mut remaining = MAX_JSONPATH_VISITS;
    for segment in &segments {
        let mut next = Vec::new();
        for node in current {
            apply_segment(node, segment, &mut next, &mut remaining)?;
        }
        current = next;
        if current.is_empty() {
            break;
        }
    }
    let truncated = current.len() > MAX_JSONPATH_MATCHES;
    current.truncate(MAX_JSONPATH_MATCHES);
    Ok(JsonPathMatches {
        values: current,
        truncated,
    })
}

/// Stop writing at the same limit used for ordinary pretty JSON. A partial
/// JSON document would be misleading both on screen and on the clipboard.
pub fn format_jsonpath_matches(values: &[&Value]) -> Option<String> {
    struct Output(Vec<u8>);

    impl std::io::Write for Output {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if bytes.len() > transport::MAX_PREVIEW_BYTES - self.0.len() {
                return Err(std::io::ErrorKind::FileTooLarge.into());
            }
            self.0.extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut out = Output(Vec::new());
    if let [one] = values {
        serde_json::to_writer_pretty(&mut out, one).ok()?;
    } else {
        serde_json::to_writer_pretty(&mut out, values).ok()?;
    }
    String::from_utf8(out.0).ok()
}

fn apply_segment<'a>(
    node: &'a Value,
    segment: &Segment,
    out: &mut Vec<&'a Value>,
    remaining: &mut usize,
) -> Result<(), String> {
    if *remaining == 0 {
        return Err("JSONPath exceeds the evaluation limit.".to_owned());
    }
    *remaining -= 1;
    match segment {
        Segment::Child(key) => {
            if let Value::Object(map) = node
                && let Some(child) = map.get(key.as_str())
            {
                out.push(child);
            }
        }
        Segment::Index(index) => {
            if let Value::Array(items) = node {
                let at = if *index < 0 {
                    items.len().checked_sub(index.unsigned_abs() as usize)
                } else {
                    usize::try_from(*index).ok()
                };
                if let Some(i) = at
                    && let Some(child) = items.get(i)
                {
                    out.push(child);
                }
            }
        }
        Segment::Wildcard => match node {
            Value::Array(items) => out.extend(items.iter()),
            Value::Object(map) => out.extend(map.values()),
            _ => {}
        },
        Segment::Descend(inner) => {
            apply_segment(node, inner, out, remaining)?;
            match node {
                Value::Array(items) => {
                    for child in items {
                        apply_segment(child, segment, out, remaining)?;
                    }
                }
                Value::Object(map) => {
                    for child in map.values() {
                        apply_segment(child, segment, out, remaining)?;
                    }
                }
                _ => {}
            }
        }
    }
    if out.len() > MAX_JSONPATH_NODES {
        return Err("JSONPath exceeds the evaluation limit.".to_owned());
    }
    Ok(())
}

fn invalid(chars: &[char], pos: usize) -> String {
    let near: String = chars[pos.min(chars.len())..]
        .iter()
        .take(12)
        .collect::<String>()
        .trim()
        .to_owned();
    if near.is_empty() {
        format!("Invalid JSONPath at position {pos}")
    } else {
        format!("Invalid JSONPath near \"{near}\"")
    }
}

fn parse_jsonpath(path: &str) -> Result<Vec<Segment>, String> {
    let chars: Vec<char> = path.chars().collect();
    let mut pos = 0;
    skip_ws(&chars, &mut pos);
    if chars.get(pos) != Some(&'$') {
        return Err(invalid(&chars, pos));
    }
    pos += 1;
    let mut segments = Vec::new();
    loop {
        skip_ws(&chars, &mut pos);
        if pos >= chars.len() {
            return Ok(segments);
        }
        match chars[pos] {
            '.' => {
                if chars.get(pos + 1) == Some(&'.') {
                    pos += 2;
                    skip_ws(&chars, &mut pos);
                    let inner = if chars.get(pos) == Some(&'[') {
                        parse_bracket(&chars, &mut pos)?
                    } else {
                        parse_dot_name(&chars, &mut pos)?
                    };
                    segments.push(Segment::Descend(Box::new(inner)));
                } else {
                    pos += 1;
                    segments.push(parse_dot_name(&chars, &mut pos)?);
                }
            }
            '[' => {
                segments.push(parse_bracket(&chars, &mut pos)?);
            }
            _ => return Err(invalid(&chars, pos)),
        }
    }
}

fn skip_ws(chars: &[char], pos: &mut usize) {
    while chars.get(*pos).is_some_and(|c| c.is_whitespace()) {
        *pos += 1;
    }
}

/// Parse the name (or `*`) after a dot. `pos` is just past the dot.
fn parse_dot_name(chars: &[char], pos: &mut usize) -> Result<Segment, String> {
    skip_ws(chars, pos);
    if chars.get(*pos) == Some(&'*') {
        *pos += 1;
        return Ok(Segment::Wildcard);
    }
    let start = *pos;
    while let Some(&c) = chars.get(*pos)
        && c != '.'
        && c != '['
        && !c.is_whitespace()
    {
        *pos += 1;
    }
    if *pos == start {
        return Err(invalid(chars, start));
    }
    Ok(Segment::Child(chars[start..*pos].iter().collect()))
}

/// Parse `[...]`: a quoted key, `*`, or an integer index. `pos` is at `[`.
fn parse_bracket(chars: &[char], pos: &mut usize) -> Result<Segment, String> {
    let open = *pos;
    *pos += 1;
    skip_ws(chars, pos);
    let segment = match chars.get(*pos) {
        Some(&'*') => {
            *pos += 1;
            Segment::Wildcard
        }
        Some(&'\'' | &'"') => {
            let quote = chars[*pos];
            *pos += 1;
            let mut key = String::new();
            loop {
                let Some(&c) = chars.get(*pos) else {
                    return Err(invalid(chars, open));
                };
                *pos += 1;
                match c {
                    '\\' => {
                        let Some(&escaped) = chars.get(*pos) else {
                            return Err(invalid(chars, open));
                        };
                        *pos += 1;
                        key.push(match escaped {
                            'n' => '\n',
                            't' => '\t',
                            'r' => '\r',
                            other => other,
                        });
                    }
                    c if c == quote => break,
                    other => key.push(other),
                }
            }
            Segment::Child(key)
        }
        Some(&c) if c == '-' || c.is_ascii_digit() => {
            let start = *pos;
            if chars[*pos] == '-' {
                *pos += 1;
            }
            let digits = *pos;
            while chars.get(*pos).is_some_and(|c| c.is_ascii_digit()) {
                *pos += 1;
            }
            if *pos == digits {
                return Err(invalid(chars, start));
            }
            let text: String = chars[start..*pos].iter().collect();
            let Ok(index) = text.parse::<i64>() else {
                return Err(invalid(chars, start));
            };
            Segment::Index(index)
        }
        _ => return Err(invalid(chars, *pos)),
    };
    skip_ws(chars, pos);
    if chars.get(*pos) != Some(&']') {
        return Err(invalid(chars, *pos));
    }
    *pos += 1;
    Ok(segment)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn mode_resolution_prefers_content_but_honours_explicit_choices() {
        assert_eq!(
            resolve_mode(Mode::Auto, true, true, true),
            EffectiveKind::Hex
        );
        assert_eq!(
            resolve_mode(Mode::Auto, false, true, false),
            EffectiveKind::Json
        );
        assert_eq!(
            resolve_mode(Mode::Auto, false, false, true),
            EffectiveKind::Xml
        );
        assert_eq!(
            resolve_mode(Mode::Auto, false, false, false),
            EffectiveKind::Text
        );
        assert_eq!(
            resolve_mode(Mode::Json, true, true, false),
            EffectiveKind::Hex
        );
        assert_eq!(
            resolve_mode(Mode::Json, false, false, false),
            EffectiveKind::Text
        );
        assert_eq!(
            resolve_mode(Mode::Json, false, true, false),
            EffectiveKind::Json
        );
        // Explicit XML is attempted even without a hint (the caller falls
        // back to raw text with a visible error if it does not parse).
        assert_eq!(
            resolve_mode(Mode::Xml, false, false, false),
            EffectiveKind::Xml
        );
        assert_eq!(
            resolve_mode(Mode::Xml, true, false, true),
            EffectiveKind::Hex
        );
        assert_eq!(
            resolve_mode(Mode::Text, true, false, true),
            EffectiveKind::TextLossy
        );
        assert_eq!(
            resolve_mode(Mode::Text, false, true, true),
            EffectiveKind::Text
        );
        assert_eq!(
            resolve_mode(Mode::Hex, false, true, true),
            EffectiveKind::Hex
        );
        assert_eq!(
            resolve_mode(Mode::Base64, true, false, false),
            EffectiveKind::Base64
        );
    }

    #[test]
    fn hex_lines_pad_and_render_ascii_gutter() {
        let line = hex_line(b"AB\x00\xff", 16);
        assert_eq!(line.len(), 78);
        assert!(line.starts_with("00000010  41 42 00 ff"));
        assert!(line.ends_with("|AB..            |"));
        let all = hex_all(b"hello world, hex dump!");
        let lines: Vec<_> = all.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].starts_with("00000000  68 65 6c 6c 6f 20 77 6f"));
        assert!(lines[1].starts_with("00000010"));
        assert_eq!(hex_range(b"abcdef", 0, 0), "");
        assert_eq!(hex_range(b"abcdef", 99, 4), "");
    }

    #[test]
    fn base64_pages_concatenate_to_the_whole_encoding() {
        let bytes: Vec<u8> = (0..30_000usize).map(|i| (i % 251) as u8).collect();
        let joined: String = base64_range(&bytes, 0, PAGE_LINES)
            .lines()
            .chain(base64_range(&bytes, B64_PAGE_BYTES, PAGE_LINES).lines())
            .collect();
        assert_eq!(joined, base64_all(&bytes));
        // Trailing partial group keeps its padding on the final line only.
        assert!(base64_all(b"f").ends_with("=="));
        assert!(base64_range(b"f", 0, 1).ends_with("=="));
        assert_eq!(base64_range(b"foobar", 0, 1), "Zm9vYmFy");
    }

    #[test]
    fn lossy_pages_split_only_on_utf8_boundaries() {
        // «é» is two bytes; a 3-byte page would split it without care.
        let bytes = "aé bé bé".as_bytes();
        let mut joined = String::new();
        let mut start = 0;
        while start < bytes.len() {
            let (page, end) = lossy_range(bytes, start, 3);
            assert!(end > start);
            joined.push_str(&page);
            start = end;
        }
        assert_eq!(joined, lossy_all(bytes));
        assert_eq!(lossy_range(bytes, 0, 0).1, 0);
    }

    #[test]
    fn malformed_utf8_paging_preserves_every_replacement_and_advances() {
        let mut bytes = vec![0x80; PAGE_BYTES + 1];
        bytes.extend_from_slice(b"\xe2\x82X\xe2\x82\xac\x80\xf0\x9f\x98\x81\xf0\x9f");
        for max in [1, 2, 3, 5, PAGE_BYTES] {
            let mut joined = String::new();
            let mut start = 0;
            while start < bytes.len() {
                let (page, end) = lossy_range(&bytes, start, max);
                assert!(end > start);
                joined.push_str(&page);
                start = end;
            }
            assert_eq!(joined, lossy_all(&bytes));
        }
        let text = "\n".repeat(PAGE_LINES) + "needle";
        assert_eq!(
            find_lossy_page_starts(text.as_bytes(), "needle", false).0,
            [Hit {
                page: PAGE_LINES,
                offset: 0
            }]
        );
    }

    #[test]
    fn lossy_search_maps_replacements_multibyte_text_and_line_cuts() {
        let mut bytes = vec![0xff, 0xe2, 0x82];
        bytes.resize(PAGE_BYTES - 3, b'x');
        bytes.extend_from_slice("é".as_bytes());
        bytes.push(0xff);
        bytes.extend_from_slice("界fooÉ".as_bytes());
        let (hits, truncated) = find_lossy_page_starts(&bytes, "é�界FOO", false);
        assert!(!truncated);
        assert_eq!(
            hits,
            [Hit {
                page: PAGE_BYTES - 3,
                offset: 0
            }]
        );
        assert_eq!(lossy_range(&bytes, hits[0].page, PAGE_BYTES).0, "é�界fooÉ");
        assert!(find_lossy_page_starts(&bytes, "é�界FOO", true).0.is_empty());

        let text = "a\n".repeat(PAGE_LINES) + "界";
        let (hits, _) = find_lossy_page_starts(text.as_bytes(), "a\n界", true);
        assert_eq!(
            hits,
            [Hit {
                page: PAGE_LINES * 2 - 2,
                offset: 0
            }]
        );
    }

    #[test]
    fn lossy_search_preserves_non_overlap_and_bounds_long_queries() {
        let mut bytes = vec![b'a'; PAGE_BYTES * 7];
        bytes.push(b'b');
        for needle in [
            "AAA".into(),
            "A".repeat(PAGE_BYTES * 3) + "b",
            "a".repeat(PAGE_BYTES * 2) + "c",
        ] {
            assert_eq!(
                lossy_offsets(&bytes, &needle, false),
                find_matches(std::str::from_utf8(&bytes).unwrap(), &needle, false)
            );
        }
        let (hits, truncated) = find_lossy_page_starts(&bytes, "A", false);
        assert_eq!(hits.len(), MAX_MATCHES);
        assert!(truncated);
        assert!(!find_lossy_page_starts(&bytes[..MAX_MATCHES], "a", true).1);
    }

    #[test]
    fn folded_search_handles_overlaps_and_utf8_at_page_cuts() {
        let text = "x".repeat(PAGE_BYTES - 2) + "éFOOfooFOO界foo";
        for needle in ["éfoo", "foo", "foofoo", "FOO界", "界foo", "XéF", "x"] {
            let expected: Vec<_> = text
                .to_ascii_lowercase()
                .match_indices(&needle.to_ascii_lowercase())
                .map(|(i, _)| i)
                .collect();
            assert_eq!(find_matches(&text, needle, false).0, expected, "{needle}");
        }
        let display = "x".repeat(PAGE_BYTES - 2) + "Néedle";
        let (pages, _) = find_text_page_starts(&display, "néedle", false);
        assert_eq!(
            pages,
            [Hit {
                page: PAGE_BYTES - 2,
                offset: 0
            }]
        );
        assert_eq!(text_page(&display, pages[0].page), "Néedle");
        let long = "a".repeat(PAGE_BYTES * 3);
        assert!(
            find_matches(&long, &("A".repeat(PAGE_BYTES) + "b"), false)
                .0
                .is_empty()
        );
    }

    #[test]
    fn text_paging_chunks_by_bytes_and_lines() {
        assert_eq!(text_page("one\ntwo\n", 0), "one\ntwo\n");
        let many = "x\n".repeat(PAGE_LINES + 5);
        assert_eq!(text_page(&many, 0).len(), PAGE_LINES * 2);
        let long_line = "a".repeat(PAGE_BYTES + 10);
        assert_eq!(text_page(&long_line, 0).len(), PAGE_BYTES);
        assert_eq!(first_lines("a\nb\nc\n", 2), "a\nb\n");
        assert_eq!(align_down(6401, HEX_PAGE_BYTES), HEX_PAGE_BYTES);
    }

    #[test]
    fn search_matches_are_non_overlapping_and_case_aware() {
        assert_eq!(find_matches("aaaa", "aa", true).0, vec![0, 2]);
        assert_eq!(find_matches("aAaA", "aa", false).0, vec![0, 2]);
        assert_eq!(find_matches("aAaA", "aa", true).0, Vec::<usize>::new());
        assert_eq!(find_matches("héllo", "LL", false).0, vec![3]);
        assert!(find_matches("abc", "", false).0.is_empty());
        assert!(find_matches("ab", "abc", false).0.is_empty());
        assert!(contains_case("Content-Type", "type", false));
        assert!(!contains_case("Content-Type", "type", true));
        assert!(contains_case("anything", "", true));
    }

    #[test]
    fn search_caps_stored_matches_and_reports_truncation() {
        let haystack = "a".repeat(MAX_MATCHES + 5);
        let (hits, truncated) = find_matches(&haystack, "a", true);
        assert_eq!(hits.len(), MAX_MATCHES);
        assert!(truncated);
        let (hits, truncated) = find_matches("short", "o", true);
        assert_eq!(hits.len(), 1);
        assert!(!truncated);
    }

    #[test]
    fn search_maps_matches_to_the_page_that_shows_them() {
        let text = format!("{}needle-tail", "a".repeat(PAGE_BYTES + 20));
        let (pages, _) = find_text_page_starts(&text, "needle", true);
        assert_eq!(
            pages,
            [Hit {
                page: PAGE_BYTES,
                offset: 20
            }]
        );

        let mut bytes = b"hello".to_vec();
        bytes.resize(16, 0);
        bytes.extend_from_slice(b"hello");
        let (pages, _) = find_hex_page_starts(&bytes, "hello", false);
        assert_eq!(pages.len(), 2);
        assert_eq!(
            pages[0],
            Hit {
                page: 0,
                offset: 61
            }
        );
        assert_eq!(
            pages[1],
            Hit {
                page: 0,
                offset: 140
            }
        );

        let (pages, _) = find_base64_page_starts(b"foobarfoobar", "Zm9v", true);
        assert_eq!(
            pages,
            [Hit { page: 0, offset: 0 }, Hit { page: 0, offset: 8 }]
        );
        let (pages, _) = find_base64_page_starts(b"foobar", "zm9v", false);
        assert_eq!(pages, [Hit { page: 0, offset: 0 }]);
        assert!(
            find_base64_page_starts(b"foobar", "zm9v", true)
                .0
                .is_empty()
        );

        let (pages, _) = find_lossy_page_starts("aé needle".as_bytes(), "NEEDLE", false);
        assert_eq!(pages, [Hit { page: 0, offset: 4 }]);
    }

    #[test]
    fn jsonpath_evaluates_the_basic_grammar() {
        let doc = json!({
            "items": [{"id": 1, "tags": ["a"]}, {"id": 2}],
            "weird-key": true,
            "nested": {"items": [{"id": 3}]}
        });
        let run = |path: &str| {
            eval_jsonpath_value(&doc, path)
                .unwrap()
                .values
                .into_iter()
                .cloned()
                .collect::<Vec<_>>()
        };
        assert_eq!(run("$"), vec![doc.clone()]);
        assert_eq!(run("$.weird-key"), vec![json!(true)]);
        assert_eq!(run("$.items[0].id"), vec![json!(1)]);
        assert_eq!(run("$.items[-1].id"), vec![json!(2)]);
        assert_eq!(run("$.items[*].id"), vec![json!(1), json!(2)]);
        assert_eq!(run("$['items'][1]['id']"), vec![json!(2)]);
        assert_eq!(run("$.*"), run("$[*]"));
        assert_eq!(run("$..id"), vec![json!(1), json!(2), json!(3)]);
        assert_eq!(run("$..items[0].id"), vec![json!(1), json!(3)]);
        assert_eq!(run("$.missing.town"), Vec::<Value>::new());
        assert_eq!(run("$.items[9]"), Vec::<Value>::new());
        assert_eq!(run("$.items.id"), Vec::<Value>::new());
        // Whitespace and quoted keys with escapes.
        let doc2 = json!({"a'b": 7});
        assert_eq!(
            eval_jsonpath_value(&doc2, " $ [ 'a\\'b' ] ")
                .unwrap()
                .values,
            vec![&json!(7)]
        );
    }

    #[test]
    fn jsonpath_rejects_malformed_paths_instead_of_matching_nothing() {
        let doc = json!({"a": 1});
        for path in [
            "",
            "a.b",
            "$.",
            "$..",
            "$[",
            "$[]",
            "$[abc]",
            "$x",
            "$.*..[*",
            "$[?(@.a)]",
        ] {
            assert!(
                eval_jsonpath_value(&doc, path).is_err(),
                "expected {path:?} to be rejected"
            );
        }
    }

    #[test]
    fn jsonpath_formats_single_and_multiple_matches() {
        assert_eq!(
            format_jsonpath_matches(&[&json!({"a": 1})]).unwrap(),
            "{\n  \"a\": 1\n}"
        );
        assert_eq!(
            format_jsonpath_matches(&[&json!(1), &json!(2)]).unwrap(),
            "[\n  1,\n  2\n]"
        );
        let doc = json!({"items": [{"id": 1}, {"id": 2}]});
        let matches = eval_jsonpath_value(&doc, "$.items[*].id").unwrap();
        assert_eq!(
            format_jsonpath_matches(&matches.values).unwrap(),
            "[\n  1,\n  2\n]"
        );
    }

    const XML_DOC: &str = r#"<root><user id="1" status="on"><name>Ada</name></user><user id="2" status="off"><name>Bo</name></user><note>hi <b>there</b> you</note></root>"#;

    #[test]
    fn xml_formatting_indents_elements_and_preserves_mixed_text() {
        let formatted = format_xml_document(
            "<root><user id=\"1\"><name>Ada</name><tags><t>a</t></tags></user><note>hi <b>there</b> you</note><empty/></root>",
        )
        .unwrap();
        assert_eq!(
            formatted,
            "<root>\n  <user id=\"1\">\n    <name>Ada</name>\n    <tags>\n      <t>a</t>\n    </tags>\n  </user>\n  <note>hi <b>there</b> you</note>\n  <empty/>\n</root>"
        );
        // The XML declaration survives formatting as its own first line.
        let declared =
            format_xml_document("<?xml version=\"1.0\" encoding=\"UTF-8\"?><root/>").unwrap();
        assert_eq!(
            declared,
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<root/>"
        );
        // Attribute values round-trip through escaping.
        let escaped = format_xml_document("<root a=\"x &amp; &quot;y&quot;\"/>").unwrap();
        assert_eq!(escaped, "<root a=\"x &amp; &quot;y&quot;\"/>");
    }

    #[test]
    fn xml_parsing_rejects_dtd_oversized_and_malformed_bodies() {
        assert!(
            format_xml_document("<!DOCTYPE root><root/>")
                .unwrap_err()
                .contains("DTD")
        );
        assert!(
            format_xml_document("<root>")
                .unwrap_err()
                .contains("Invalid XML")
        );
        let big = format!("<root><!--{}--></root>", "x".repeat(MAX_XML_BYTES));
        assert!(format_xml_document(&big).unwrap_err().contains("1 MiB"));
    }

    #[test]
    fn xpath_evaluates_the_bounded_subset() {
        let run = |path: &str| eval_xpath(XML_DOC, path).unwrap().values;
        assert_eq!(run("/root/user").len(), 2);
        assert!(run("/root/user")[0].contains("<name>Ada</name>"));
        assert_eq!(run("/root/user[2]/name/text()"), vec!["Bo".to_owned()]);
        assert_eq!(run("//user/@id"), vec!["1".to_owned(), "2".to_owned()]);
        assert_eq!(
            run("//user[@status='off']/name/text()"),
            vec!["Bo".to_owned()]
        );
        assert_eq!(
            run("//user[@id]/name/text()"),
            vec!["Ada".to_owned(), "Bo".to_owned()]
        );
        assert_eq!(run("/root/user[last()]/@id"), vec!["2".to_owned()]);
        assert_eq!(run("/root/*").len(), 3);
        assert_eq!(run("root/user[1]/@id"), vec!["1".to_owned()]);
        assert_eq!(run("//name/../@id"), vec!["1".to_owned(), "2".to_owned()]);
        // text() yields each text node, as in XPath.
        assert_eq!(
            run("/root/note/text()"),
            vec!["hi ".to_owned(), " you".to_owned()]
        );
        assert_eq!(format_xpath_matches(&run("//user/@id")), "1\n2");
        assert!(run("//missing").is_empty());
        assert!(!eval_xpath(XML_DOC, "//user").unwrap().truncated);
        // Local-name matching ignores namespaces unless {uri} is given,
        // and snippets carry in-scope namespace declarations.
        let ns_doc = "<root xmlns=\"urn:x\"><user id=\"7\"/></root>";
        assert_eq!(eval_xpath(ns_doc, "//user/@id").unwrap().values, vec!["7"]);
        assert_eq!(
            eval_xpath(ns_doc, "//{urn:x}user/@id").unwrap().values,
            vec!["7"]
        );
        assert_eq!(
            eval_xpath(ns_doc, "//user").unwrap().values,
            vec!["<user xmlns=\"urn:x\" id=\"7\"/>".to_owned()]
        );
        // Nested // contexts must not duplicate a node.
        let nested = "<a><a><b>1</b></a><b>2</b></a>";
        assert_eq!(
            eval_xpath(nested, "//a//b/text()").unwrap().values,
            vec!["1".to_owned(), "2".to_owned()]
        );
    }

    #[test]
    fn xpath_rejects_unsupported_and_malformed_paths() {
        let doc = "<root><user id=\"1\"/></root>";
        for path in [
            "",
            " ",
            "/",
            "//",
            "/root/",
            "/root/user[",
            "/root/user[]",
            "/root/user[0]",
            "/root/user[-1]",
            "/root/user[@id=1]",
            "/root/user[contains(@id,'1')]",
            "/root/user[position()=1]",
            "/root/user|/root/note",
            "/root/child::user",
            "/root/user/@id/name",
            "/root/user/text()/name",
            "$/root",
            "/root/user[2",
            "/root//user//",
        ] {
            assert!(
                matches!(eval_xpath(doc, path), Err(XPathError::InvalidPath(_))),
                "expected {path:?} to be rejected"
            );
        }
        assert!(matches!(
            eval_xpath("<root>", "/root"),
            Err(XPathError::InvalidXml(_))
        ));
        assert!(matches!(
            eval_xpath("<!DOCTYPE root><root/>", "/root"),
            Err(XPathError::InvalidXml(_))
        ));
    }
}
