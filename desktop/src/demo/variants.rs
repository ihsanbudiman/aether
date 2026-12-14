use crate::ui::*;

const JSON: &str = r#"{
  "name": "Eli Morgan",
  "email": "eli@example.test",
  "role": "member",
  "active": true,
  "team_id": "team_012"
}"#;

fn json_btn() -> El {
    row()
        .h(25.0)
        .px(8.0)
        .gap(7.0)
        .radius(6.0)
        .fill(rgb(0x242424))
        .border(1.0, rgb(0x393939))
        .center_y()
        .justify_center()
        .child(mono("JSON", 12.0, 0xEAEAEA))
        .child(icon("down", 12.0, 0xEAEAEA))
}

/// POST Create user request body, inside `.form` (parent owns its padding).
/// `.form .tools`: 25px row, 12px gap, 7px below; code gutter 34px.
pub fn request() -> El {
    // Right-hand icons sit 18px apart (`.form .tools` right group is g18).
    let tools = row()
        .h(25.0)
        .gap(12.0)
        .center_y()
        .child(json_btn())
        .child(label("application/json", 12.0, MUT))
        .child(spacer())
        .child(
            row()
                .gap(18.0)
                .center_y()
                .child(icon("search", 15.0, MUT))
                .child(icon("wrap", 15.0, MUT))
                .child(icon("copy", 15.0, MUT)),
        )
        .child(button("Format", None));

    col().gap(7.0).child(tools).child(code(JSON, 34.0))
}

/// POST response: `Response` head (34px, bottom edge) over a centred
/// loader empty-state. Fills the space left by the request pane.
pub fn response() -> El {
    let head = row()
        .h(34.0)
        .px(14.0)
        .gap(18.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], rgb(EDGE))
        .child(bold("Response", 13.0, INK))
        .child(spacer())
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(icon("clock", 14.0, MUT))
                .child(label("1.84 s", 12.0, MUT)),
        );

    // `.loader`: 42px tall, 4px-wide bars, 4px gap, 7px below the group
    // (plus the centre column's 7px gap before the heading).
    const BARS: [(f32, f32); 7] = [
        (8.0, 0.3),
        (14.0, 0.4),
        (24.0, 0.8),
        (31.0, 1.0),
        (18.0, 0.6),
        (11.0, 0.45),
        (7.0, 0.3),
    ];
    let loader = row().h(42.0).gap(4.0).center_y().mb(7.0).children(
        BARS.iter()
            .map(|&(h, o)| el().w(4.0).h(h).radius(1.0).fill(rgb(0xAAAAAA)).opacity(o)),
    );

    // `.center`: centred both axes, 7px gap, nudged up by pb 44.
    let center = col()
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .pb(44.0)
        .gap(7.0)
        .center()
        .child(loader)
        .child(bold("Waiting for a response", 15.0, INK))
        .child(label("POST /users · Local · 30 s timeout", 13.0, MUT));

    col().grow(1.0).min_h(0.0).child(head).child(center)
}
