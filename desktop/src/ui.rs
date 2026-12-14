//! Small, native Rune controls shared by the six workspace states.
use rune::{Color, ColorSpan, TextStyle, text};
pub use rune::{El, col, el, row, spacer};

use std::{cell::Cell, sync::OnceLock};

/// Keep visible shortcut badges, accessibility labels and help in sync.
macro_rules! key_hint {
    ($keys:literal) => { $crate::ui::key_hint!("", $keys) };
    ($before:literal, $keys:literal $(, $after:literal)? $(,)?) => {{
        if cfg!(target_os = "macos") {
            concat!($before, "Cmd+", $keys $(, $after)?)
        } else {
            concat!($before, "Ctrl+", $keys $(, $after)?)
        }
    }};
}
pub(crate) use key_hint;

/// Semantic tokens carry both sRGB values until a Rune element is painted.
/// A raw RGB integer cannot accidentally bypass appearance selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tone(u32, u32);

pub const INK: Tone = Tone(0xf4f4f5, 0x151e32);
pub const SOFT: Tone = Tone(0xdedee2, 0x2b3952);
pub const MUT: Tone = Tone(0xbcbcc4, 0x42506a);
pub const DIM: Tone = Tone(0xa7a7b1, 0x4e5c74);
pub const GREEN: Tone = Tone(0x98c5ab, 0x006345);
pub const GOLD: Tone = Tone(0xd9bd8b, 0x794d00);
pub const FOLDER: Tone = Tone(MUT.0, GOLD.1);
pub const WARNING: Tone = Tone(0xe6b291, 0x933816);
pub const WARNING_HOVER: Tone = Tone(0xf5c9ad, 0x762807);
pub const RED: Tone = Tone(0xe59a9f, 0xa3242d);
pub const VAR: Tone = Tone(0xdcc7a3, 0x674800);

pub const CANVAS: Tone = Tone(0x0e0e10, 0xfafbfd);
pub const EDITOR: Tone = Tone(0x18181b, 0xffffff);
pub const CHROME: Tone = Tone(0x09090b, 0xf0f3f9);
pub const NAV_SURFACE: Tone = Tone(0x131315, 0xf6f8fc);
pub const WELL: Tone = Tone(0x101012, 0xf9fbfe);
pub const FIELD: Tone = Tone(0x18181b, 0xffffff);
pub const RAISED: Tone = Tone(0x222225, 0xf0f4fa);
pub const HOVER: Tone = Tone(0x2e2e33, 0xe6ecf6);
pub const ROW_SELECTED: Tone = Tone(0x303034, 0xdfeaff);
pub const SEGMENT: Tone = Tone(0x393942, 0xdce7fa);
pub const LINE: Tone = Tone(0x28282c, 0xe5eaf1);
pub const EDGE: Tone = Tone(0x333338, 0xd6deeb);
pub const OUTLINE: Tone = Tone(0x424249, 0xc2cdde);
pub const FIELD_EDGE: Tone = Tone(0x75757f, 0x8593aa);
pub const FOCUS: Tone = Tone(0xcdcdd2, 0x3455b4);
pub const SELECTION: Tone = Tone(0x505056, 0xc9ddff);
pub const PRIMARY: Tone = Tone(0xe4e4e7, 0x234dbe);
pub const PRIMARY_HOVER: Tone = Tone(0xffffff, 0x193ea4);
pub const ON_PRIMARY: Tone = Tone(0x141416, 0xffffff);
pub const CHECKED: Tone = PRIMARY;
pub const SHADOW: Tone = Tone(0x000000, 0x323945);

pub const SUCCESS_BG: Tone = Tone(0x23302b, 0xdff4e9);
pub const WARNING_BG: Tone = Tone(0x342924, 0xffede6);
pub const WARNING_EDGE: Tone = Tone(0x956c54, 0xbc6954);
pub const VAR_BG: Tone = Tone(0x302c26, 0xfff3d6);
pub const DANGER_BG: Tone = Tone(0x79373f, 0xa32627);
pub const DANGER_EDGE: Tone = Tone(0xaa6068, 0x811c21);
pub const ON_DANGER: Tone = Tone(0xfff1f2, 0xffffff);

const PUT: Tone = Tone(0xdba68e, 0x873e08);
const PATCH: Tone = Tone(0xc2acd9, 0x8d2958);
const HEAD: Tone = Tone(0xb4c69e, 0x405e1c);
const OPTIONS: Tone = Tone(0x9ebed4, 0x913d09);
const JSON_KEY: Tone = Tone(0xbdc6da, 0x214796);
const JSON_STRING: Tone = Tone(0xa7cdb6, 0x006345);
const JSON_NUMBER: Tone = Tone(0xd9bd8b, 0x804300);
const JSON_LITERAL: Tone = Tone(0xc2acd9, 0x912250);

thread_local! {
    static DARK: Cell<bool> = const { Cell::new(true) };
}

/// Scope the palette to one view, including nested views and unwinding.
pub fn with_appearance<R>(dark: bool, f: impl FnOnce() -> R) -> R {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            DARK.set(self.0);
        }
    }
    let _restore = Restore(DARK.replace(dark));
    f()
}

impl Tone {
    fn hex(self, dark: bool) -> u32 {
        if dark { self.0 } else { self.1 }
    }
}

pub fn rgb(token: Tone) -> Color {
    Color::srgb(token.hex(DARK.get()))
}

fn make_kit(dark: bool) -> rune_kit::Kit {
    let mut kit = rune_theme_opencode::kit(dark).clone();
    let paint = |token: Tone| Color::srgb(token.hex(dark));
    let c = &mut kit.c;
    c.bg_accent = paint(PRIMARY);
    c.layer_01 = paint(FIELD);
    c.layer_04 = paint(OUTLINE);
    c.knob = paint(INK);
    c.knob_on = paint(ON_PRIMARY);
    c.hover = paint(HOVER);
    c.pressed = paint(ROW_SELECTED);
    c.text_base = paint(INK);
    c.text_muted = paint(MUT);
    c.text_faint = paint(DIM);
    c.text_accent = paint(PRIMARY);
    c.icon_accent = paint(PRIMARY);
    c.border_focus = paint(PRIMARY);
    kit
}

pub fn neutral_kit() -> &'static rune_kit::Kit {
    // Rune resolves translucent tokens differently for linear and sRGB windows.
    static KITS: [[OnceLock<rune_kit::Kit>; 2]; 2] = [const { [const { OnceLock::new() }; 2] }; 2];
    let dark = DARK.get();
    KITS[dark as usize][rune::theme::blends_srgb() as usize].get_or_init(|| make_kit(dark))
}

/// Elapsed time for status lines. Loopback requests often finish inside a
/// millisecond; "0 ms" reads as a broken timer, so say "<1 ms" instead.
pub fn fmt_ms(ms: u64) -> String {
    match ms {
        0 => "<1 ms".to_owned(),
        1..=999 => format!("{ms} ms"),
        _ => format!("{:.2} s", ms as f64 / 1000.),
    }
}

/// A switch for boolean settings: the state is drawn, not written as text.
pub fn switch<S: 'static>(name: &str, on: bool, change: impl Fn(&mut S) + 'static) -> El {
    rune_kit::Switch::new(on)
        .label(name)
        .hide_label()
        .on_toggle(change)
        .build(neutral_kit())
}

pub fn method_color(method: &str) -> Tone {
    match method {
        "GET" => GREEN,
        "POST" => GOLD,
        "PUT" => PUT,
        "PATCH" => PATCH,
        "DELETE" => RED,
        "HEAD" => HEAD,
        "OPTIONS" => OPTIONS,
        _ => SOFT,
    }
}

pub fn line(gap: f32) -> El {
    row().items_center().gap(gap)
}

pub fn label(s: &str, size: f32, color: Tone) -> El {
    caption(s, size, 450., color)
}

pub fn bold(s: &str, size: f32, color: Tone) -> El {
    caption(s, size, 550., color)
}

pub fn caption(s: &str, size: f32, weight: f32, color: Tone) -> El {
    let style = TextStyle {
        size,
        weight,
        tracking: -0.06,
        line_height: (size * 1.4).round(),
        features: "'tnum' 1",
        ..neutral_kit().ty.ui
    };
    text(s).font(style).color(rgb(color)).nowrap()
}

pub fn mono(s: &str, size: f32, color: Tone) -> El {
    text(s)
        .font(TextStyle::new(size, 400.).mono().lh(19.))
        .color(rgb(color))
        .nowrap()
}

pub fn icon(name: &str, size: f32, color: Tone) -> El {
    rune::icon(crate::icons::glyph(name), size).color(rgb(color))
}

pub fn dot(color: Tone) -> El {
    el().size(6., 6.).radius(3.).fill(rgb(color))
}

pub fn button(title: &str, glyph: Option<&str>) -> El {
    line(7.)
        .h(25.)
        .px(9.)
        .radius(6.)
        .fill(rgb(RAISED))
        .hover_fill(rgb(HOVER))
        .border(1., rgb(OUTLINE))
        .children(glyph.map(|name| icon(name, 14., INK)))
        .child(caption(title, 13., 500., INK))
}

pub fn badge(value: &str) -> El {
    row()
        .center()
        .h(17.)
        .min_w(17.)
        .px(4.)
        .radius(4.)
        .fill(rgb(ROW_SELECTED))
        .child(caption(value, 11., 500., PRIMARY))
}

pub fn tab(title: &str, selected: bool, extra: Option<El>) -> El {
    let tab = line(6.)
        .h_full()
        .child(caption(
            title,
            13.,
            if selected { 600. } else { 500. },
            if selected { PRIMARY } else { MUT },
        ))
        .children(extra);
    if selected {
        tab.border_sides([0., 0., 2., 0.], rgb(PRIMARY))
    } else {
        tab.hover_fill(rgb(HOVER))
    }
}

/// One option in a segmented control. Every single-choice strip uses this
/// look (filled pill), never the underline reserved for section tabs.
pub fn segment(title: &str, selected: bool) -> El {
    let item = row().h(21.).px(8.).center().radius(4.).child(caption(
        title,
        12.,
        500.,
        if selected { INK } else { MUT },
    ));
    if selected {
        item.fill(rgb(SEGMENT))
    } else {
        item.hover_fill(rgb(HOVER))
    }
}

/// The track that holds `segment`s.
pub fn segmented(options: impl IntoIterator<Item = El>) -> El {
    line(1.)
        .h(25.)
        .px(2.)
        .radius(6.)
        .border(1., rgb(OUTLINE))
        .fill(rgb(WELL))
        .children(options)
}

pub fn divider() -> El {
    el().size(1., 15.).fill(rgb(OUTLINE))
}

// Color spans refer to the original bytes, so selection and copying preserve whitespace.
pub(crate) fn syntax(source: &str) -> Vec<ColorSpan> {
    let bytes = source.as_bytes();
    let mut spans = Vec::new();
    let mut pos = 0;
    while pos < bytes.len() {
        let start = pos;
        let color = match bytes[pos] {
            b'"' => {
                pos += 1;
                while pos < bytes.len() {
                    let ch = bytes[pos];
                    pos += 1;
                    if ch == b'\\' {
                        pos = (pos + 1).min(bytes.len());
                    }
                    if ch == b'"' {
                        break;
                    }
                }
                if source[pos..].trim_start().starts_with(':') {
                    JSON_KEY
                } else {
                    JSON_STRING
                }
            }
            b'-' | b'0'..=b'9' => {
                while matches!(
                    bytes.get(pos),
                    Some(b'0'..=b'9' | b'-' | b'.' | b'+' | b'e' | b'E')
                ) {
                    pos += 1;
                }
                JSON_NUMBER
            }
            b't' | b'f' | b'n' => {
                while matches!(bytes.get(pos), Some(b'a'..=b'z')) {
                    pos += 1;
                }
                JSON_LITERAL
            }
            _ => {
                pos += 1;
                continue;
            }
        };
        spans.push(ColorSpan::new(start as u32, pos as u32, rgb(color)));
    }
    spans
}

pub fn code(source: &str, gutter: f32) -> El {
    let body = mono(source, 13., SOFT)
        .color_spans_shared(syntax(source).into())
        .selectable(true);
    numbered(source, gutter, body)
}

pub fn numbered(source: &str, gutter: f32, body: El) -> El {
    let numbers = (1..=source.lines().count())
        .map(|i| format!("{i:>2}"))
        .collect::<Vec<_>>()
        .join("\n");
    row().children([
        row()
            .w(gutter)
            .justify_end()
            .pr(9.)
            .child(mono(&numbers, 12., DIM)),
        el().w(1.).fill(rgb(EDGE)),
        body.ml(10.),
    ])
}

pub fn keycap(s: &str) -> El {
    row()
        .center()
        .h(18.)
        .px(5.)
        .min_w(17.)
        .radius(4.)
        .border(1., rgb(OUTLINE))
        .fill(rgb(RAISED))
        .child(caption(s, 11., 500., MUT))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appearance_scopes_kit_and_syntax_without_changing_byte_ranges() {
        let source = r#"{"é":"ok","n":2,"b":true}"#;
        let night = with_appearance(true, || syntax(source));
        with_appearance(false, || {
            let day = neutral_kit();
            assert!(!day.dark);
            let other = rune::theme::with_blend(!rune::theme::blends_srgb(), neutral_kit);
            assert!(!std::ptr::eq(day, other));
            assert!(std::ptr::eq(day, neutral_kit()));
            assert_eq!(day.c.layer_01, rgb(FIELD));
            assert_eq!(day.c.knob_on, rgb(ON_PRIMARY));
            let spans = syntax(source);
            assert_eq!(spans.len(), 6);
            for (a, b) in spans.iter().zip(&night) {
                assert_eq!((a.start, a.end), (b.start, b.end));
                assert_ne!(a.color, b.color);
            }
            with_appearance(true, || {
                assert!(neutral_kit().dark);
                assert_eq!(neutral_kit().c.bg_accent, rgb(PRIMARY));
                assert_ne!(day.c.text_base, rgb(INK));
            });
            assert_eq!(day.c.text_base, rgb(INK));
        });
    }

    #[test]
    fn text_contrast_on_workspace_surfaces() {
        fn luminance(hex: u32) -> f64 {
            let linear = |shift: u32| {
                let v = f64::from((hex >> shift) & 255) / 255.;
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * linear(16) + 0.7152 * linear(8) + 0.0722 * linear(0)
        }
        for dark in [true, false] {
            let check = |fg: Tone, bg: Tone| {
                let a = luminance(fg.hex(dark));
                let b = luminance(bg.hex(dark));
                let ratio = (a.max(b) + 0.05) / (a.min(b) + 0.05);
                assert!(ratio >= 4.5, "{fg:?} on {bg:?} dark={dark}: {ratio}");
            };
            for fg in [
                INK,
                PRIMARY,
                SOFT,
                MUT,
                DIM,
                GREEN,
                GOLD,
                WARNING,
                RED,
                VAR,
                PUT,
                PATCH,
                HEAD,
                OPTIONS,
                JSON_KEY,
                JSON_STRING,
                JSON_NUMBER,
                JSON_LITERAL,
            ] {
                for bg in [
                    CANVAS,
                    EDITOR,
                    WELL,
                    FIELD,
                    NAV_SURFACE,
                    CHROME,
                    RAISED,
                    ROW_SELECTED,
                    HOVER,
                ] {
                    check(fg, bg);
                }
            }
            for bg in [PRIMARY, PRIMARY_HOVER, CHECKED, WARNING, WARNING_HOVER] {
                check(ON_PRIMARY, bg);
            }
            check(ON_DANGER, DANGER_BG);
            check(GREEN, SUCCESS_BG);
            check(WARNING, WARNING_BG);
            check(DIM, WARNING_BG);
            check(VAR, VAR_BG);
            check(INK, SELECTION);
            check(INK, SEGMENT);
        }
    }
}
