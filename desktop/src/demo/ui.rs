//! Small, native Rune controls shared by the six workspace states.
use rune::{Color, ColorSpan, TextStyle, text};
pub use rune::{El, col, el, row, spacer};

pub const INK: u32 = 0xf2f2f2;
pub const MUT: u32 = 0xa1a1a1;
pub const DIM: u32 = 0x858585;
pub const GREEN: u32 = 0x6ddd99;
pub const GOLD: u32 = 0xedc768;
pub const SOFT: u32 = 0xc6c6c6;
pub const WARNING: u32 = 0xf4aa94;
pub const EDGE: u32 = 0x323232;

pub fn rgb(hex: u32) -> Color {
    Color::srgb(hex)
}

pub fn line(gap: f32) -> El {
    row().items_center().gap(gap)
}

pub fn label(s: &str, size: f32, color: u32) -> El {
    caption(s, size, 450., color)
}

pub fn bold(s: &str, size: f32, color: u32) -> El {
    caption(s, size, 550., color)
}

pub fn caption(s: &str, size: f32, weight: f32, color: u32) -> El {
    let style = TextStyle {
        size,
        weight,
        tracking: -0.06,
        line_height: (size * 1.4).round(),
        features: "'tnum' 1",
        ..rune_theme_opencode::kit(true).ty.ui
    };
    text(s).font(style).color(rgb(color)).nowrap()
}

pub fn mono(s: &str, size: f32, color: u32) -> El {
    text(s)
        .font(TextStyle::new(size, 400.).mono().lh(19.))
        .color(rgb(color))
        .nowrap()
}

pub fn icon(name: &str, size: f32, color: u32) -> El {
    rune::icon(crate::icons::glyph(name), size).color(rgb(color))
}

pub fn dot(color: u32) -> El {
    el().size(6., 6.).radius(3.).fill(rgb(color))
}

pub fn go(control: El, screen: u8) -> El {
    control
        .role("button")
        .focusable(true)
        .press_on_return()
        .on_press(move |s: &mut crate::State, tx: &mut rune::Tx| {
            // Swapping request views must not leave fading text over the next response.
            tx.instant();
            s.navigate(screen);
        })
}

pub fn button(title: &str, glyph: Option<&str>) -> El {
    line(7.)
        .h(25.)
        .px(9.)
        .radius(6.)
        .fill(rgb(0x242424))
        .border(1., rgb(0x393939))
        .children(glyph.map(|name| icon(name, 14., 0xeaeaea)))
        .child(caption(title, 13., 500., 0xeaeaea))
}

pub fn badge(value: &str) -> El {
    row()
        .center()
        .h(17.)
        .min_w(17.)
        .px(4.)
        .radius(4.)
        .fill(rgb(0x303030))
        .child(caption(value, 11., 500., 0xc4c4c4))
}

pub fn tab(title: &str, selected: bool, extra: Option<El>) -> El {
    let tab = line(6.)
        .h_full()
        .child(caption(title, 13., 500., if selected { INK } else { MUT }))
        .children(extra);
    if selected {
        tab.border_sides([0., 0., 1., 0.], rgb(0xe5e5e5))
    } else {
        tab
    }
}

pub fn divider() -> El {
    el().size(1., 15.).fill(rgb(0x3a3a3a))
}

// Color spans refer to the original bytes, so selection and copying preserve whitespace.
fn syntax(source: &str) -> Vec<ColorSpan> {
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
                    0xb1caff
                } else {
                    0xb5d69b
                }
            }
            b'-' | b'0'..=b'9' => {
                while matches!(
                    bytes.get(pos),
                    Some(b'0'..=b'9' | b'-' | b'.' | b'+' | b'e' | b'E')
                ) {
                    pos += 1;
                }
                0xefc17c
            }
            b't' | b'f' | b'n' => {
                while matches!(bytes.get(pos), Some(b'a'..=b'z')) {
                    pos += 1;
                }
                0xd6acf0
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
    let numbers = (1..=source.lines().count())
        .map(|i| format!("{i:>2}"))
        .collect::<Vec<_>>()
        .join("\n");
    let body = mono(source, 13., 0xc5c5c5)
        .color_spans_shared(syntax(source).into())
        .selectable(true);
    row().children([
        row()
            .w(gutter)
            .justify_end()
            .pr(9.)
            .child(mono(&numbers, 12., 0x737373)),
        el().w(1.).fill(rgb(0x2c2c2c)),
        body.ml(10.),
    ])
}
