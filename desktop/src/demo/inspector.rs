use crate::ui::*;

fn meta(key: &str, value: &str) -> El {
    row()
        .h(29.0)
        .center_y()
        .child(label(key, 12.0, MUT))
        .child(spacer())
        .child(mono(value, 12.0, 0xDBDBDB))
}

/// Timing details for the sample GET response.
pub fn panel() -> El {
    // `.hist`: 48px, bars flex-grow with 4px gaps, bottom-aligned,
    // 1px #454545 baseline; last bar green. Heights from frames.py.
    const BARS: [f32; 40] = [
        18.0, 23.0, 20.0, 24.0, 31.0, 17.0, 18.0, 19.0, 21.0, 27.0, 30.0, 32.0, 26.0, 21.0, 20.0,
        17.0, 18.0, 14.0, 19.0, 26.0, 28.0, 21.0, 24.0, 31.0, 40.0, 28.0, 26.0, 18.0, 16.0, 14.0,
        18.0, 15.0, 24.0, 19.0, 16.0, 14.0, 18.0, 22.0, 24.0, 20.0,
    ];
    let last = BARS.len() - 1;
    let hist = row()
        .h(48.0)
        .mt(15.0)
        .pb(2.0)
        .gap(4.0)
        .items_end()
        .border_sides([0.0, 0.0, 1.0, 0.0], rgb(0x454545))
        .children(BARS.iter().enumerate().map(|(n, &h)| {
            let fill = if n == last { 0x69D798 } else { 0x434343 };
            el().grow(1.0).h(h).radius(1.0).fill(rgb(fill))
        }));

    col()
        .w(290.0)
        .padding(14.0)
        .fill(rgb(0x171717))
        .border_sides([0.0, 0.0, 0.0, 1.0], rgb(0x303030))
        .border_layout()
        .child(
            row()
                .center_y()
                .child(bold("Response time", 13.0, INK))
                .child(spacer())
                .child(bold("128 ms", 13.0, GREEN)),
        )
        .child(label("Last 40 requests", 12.0, 0xAAAAAA).mt(6.0))
        .child(hist)
        .child(
            row()
                .mt(7.0)
                .mb(17.0)
                .child(label("Min 90 ms", 11.0, 0x999999))
                .child(spacer())
                .child(label("Max 256 ms", 11.0, 0x999999)),
        )
        .child(el().h(1.0).w_full().fill(rgb(EDGE)))
        .child(row().mt(17.0).mb(9.0).child(bold("Details", 13.0, INK)))
        .child(meta("Request", "GET /users"))
        .child(meta("Environment", "Local"))
        .child(meta("Protocol", "HTTP/2"))
        .child(meta("Content type", "application/json"))
        .child(meta("Encoding", "UTF-8"))
}
