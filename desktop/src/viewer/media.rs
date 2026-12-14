//! Passive previews only. Decode once on the completion worker, not while drawing.
use super::events::Events;
use crate::ui::*;
use rune::{Pixels, SurfaceFit};

pub enum Media {
    Events(Events),
    Image(Pixels),
    Table(Vec<Vec<String>>),
    Fallback(&'static str),
}
impl Media {
    pub fn prepare(r: &transport::Response) -> Option<Self> {
        decode(
            &super::content_type(r).to_ascii_lowercase(),
            r.body_bytes(),
            r.truncated,
        )
    }
    pub fn title(&self) -> Option<&'static str> {
        match self {
            Self::Events(_) => Some("Events"),
            Self::Image(_) => Some("PNG"),
            Self::Table(_) => Some("CSV"),
            Self::Fallback(_) => None,
        }
    }
    pub(super) fn view(&self, options: &super::Options, compact: bool) -> El {
        match self {
            Self::Events(events) => events.view(options, compact, false),
            Self::Image(pixels) => el()
                .grow(1.)
                .min_h(0.)
                .w_full()
                .pixels_fit(pixels, SurfaceFit::Fit),
            Self::Table(rows) => col().grow(1.).min_h(0.).min_w(0.).scroll_xy().children(
                rows.iter().enumerate().map(|(index, record)| {
                    row().h(25.).children(record.iter().map(|value| {
                        let text = value.replace(['\r', '\n'], " ↵ ");
                        row()
                            .size(158., 25.)
                            .px(7.)
                            .center_y()
                            .border(1., rgb(EDGE))
                            .fill(rgb(if index == 0 { RAISED } else { WELL }))
                            .child(
                                mono(&text, 12., if index == 0 { INK } else { SOFT })
                                    .truncate()
                                    .help(&text),
                            )
                    }))
                }),
            ),
            Self::Fallback(reason) => line(5.)
                .px(12.)
                .h(25.)
                .child(label(reason, 12., GOLD).truncate().help(*reason)),
        }
    }
}
fn decode(mime: &str, bytes: &[u8], truncated: bool) -> Option<Media> {
    match mime {
        "image/png" => Some(
            (!truncated)
                .then(|| png(bytes))
                .flatten()
                .map(Media::Image)
                .unwrap_or(Media::Fallback(
                    "PNG incomplete, unsupported or too large. Showing bytes.",
                )),
        ),
        "text/csv" | "application/csv" => {
            let rows = (!truncated && !bytes.contains(&0))
                .then(|| std::str::from_utf8(bytes).ok())
                .flatten()
                .and_then(|s| {
                    model::csv::table(
                        s,
                        model::csv::Limits {
                            bytes: 256 * 1024,
                            rows: 100,
                            columns: 32,
                            cells: 1000,
                            field: 4096,
                        },
                    )
                    .ok()
                });
            Some(rows.map(Media::Table).unwrap_or(Media::Fallback(
                "CSV malformed, incomplete or too large. Showing source.",
            )))
        }
        _ => None,
    }
}
fn word(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_be_bytes(
        bytes.get(offset..offset + 4)?.try_into().ok()?,
    ))
}
fn png(bytes: &[u8]) -> Option<Pixels> {
    if bytes.len() > 4 * 1024 * 1024 || !bytes.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR") {
        return None;
    }
    let (w, h) = (word(bytes, 16)?, word(bytes, 20)?);
    if w == 0 || h == 0 || w > 4096 || h > 4096 || w * h > 2_097_152 {
        return None;
    }
    // Reject animation and compressed metadata before invoking Rune's PNG decoder.
    let mut at = 33;
    loop {
        let len = word(bytes, at)? as usize;
        let kind = bytes.get(at + 4..at + 8)?;
        at += len + 12;
        match kind {
            b"IEND" if len == 0 && at == bytes.len() && bytes.ends_with(b"IEND\xaeB`\x82") => break,
            b"IHDR" | b"IEND" | b"acTL" | b"fcTL" | b"fdAT" | b"iCCP" | b"zTXt" | b"iTXt" => {
                return None;
            }
            _ => (),
        }
    }
    let (width, height, rgba) = rune::image::png_rgba_bytes(bytes)?;
    (width == w && height == h).then(|| Pixels::from_rgba(w, h, rgba))
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine, engine::general_purpose::STANDARD};
    #[test]
    fn static_png_checks_limits_and_structure_before_decode() {
        let mut bytes=STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==").unwrap();
        assert!(matches!(
            decode("image/png", &bytes, false),
            Some(Media::Image(_))
        ));
        assert!(matches!(
            decode("image/png", &bytes, true),
            Some(Media::Fallback(_))
        ));
        for n in 0..bytes.len() {
            assert!(png(&bytes[..n]).is_none());
        }
        bytes[16..20].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(png(&bytes).is_none());
        assert!(decode("image/svg+xml", b"<svg/>", false).is_none());
    }
    #[test]
    fn csv_preview_is_bounded_and_passive() {
        assert!(matches!(
            decode("text/csv", b"a,b\n=1,\"x,y\"", false),
            Some(Media::Table(_))
        ));
        for text in [
            "x,y\na".into(),
            "a,".repeat(33),
            "a\n".repeat(101),
            "x".repeat(4097),
            "a,".repeat(15).repeat(100),
        ] {
            assert!(matches!(
                decode("text/csv", text.as_bytes(), false),
                Some(Media::Fallback(_))
            ));
        }
        assert!(matches!(
            decode("text/csv", b"x", true),
            Some(Media::Fallback(_))
        ));
    }
}
