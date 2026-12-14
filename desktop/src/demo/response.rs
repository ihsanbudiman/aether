use crate::{INSPECTOR, LIST, State, inspector, ui::*};

const BODY: &str = r#"{
  "data": [
    {
      "id": "usr_0001",
      "name": "Mira Lee",
      "email": "mira.lee@example.test",
      "role": "member",
      "active": true,
      "teams": ["Design systems", "Developer experience"],
      "created_at": "2026-04-16T09:12:34Z"
    },
    {
      "id": "usr_0002",
      "name": "Noah Park",
      "email": "noah.park@example.test",
      "role": "member",
      "active": true,
      "teams": ["Infrastructure", "Developer experience"],
      "created_at": "2026-05-03T12:18:20Z"
    }
  ],
  "total": 2,
  "next_cursor": null
}"#;

const HEADERS: [(&str, &str); 7] = [
    ("content-type", "application/json"),
    ("content-length", "409"),
    ("cache-control", "no-store"),
    ("content-language", "en"),
    ("vary", "Accept-Encoding"),
    ("x-request-id", "req_local_042"),
    ("x-content-type-options", "nosniff"),
];

fn heading(s: &State) -> El {
    let open = s.screen == INSPECTOR;
    let status = line(7.).children([icon("circle", 15., GREEN), bold("200 OK", 12., GREEN)]);
    let toggle = row()
        .w(16.)
        .h(32.)
        .center()
        .key("inspector")
        .label("Toggle inspector")
        .child(icon("right", 16., if open { INK } else { 0xb4b4b4 }));
    let expand = row()
        .w(15.)
        .h(32.)
        .center()
        .key("expand")
        .role("button")
        .label("Expand response")
        .focusable(true)
        .child(icon("expand", 15., MUT))
        .on_press(|s: &mut State| s.expanded = !s.expanded);
    let metrics = line(12.).children([
        status,
        divider(),
        caption("128 ms", 12., 500., SOFT),
        divider(),
        caption("409 B", 12., 500., SOFT),
        divider(),
        go(toggle, if open { LIST } else { INSPECTOR }),
        expand,
    ]);
    line(18.)
        .px(14.)
        .h(34.)
        .border_sides([0., 0., 1., 0.], rgb(EDGE))
        .children([
            tab("Body", !s.headers, None)
                .role("button")
                .focusable(true)
                .on_press(|s: &mut State| s.headers = false),
            tab("Headers", s.headers, Some(badge("7")))
                .role("button")
                .focusable(true)
                .on_press(|s: &mut State| s.headers = true),
            spacer(),
            metrics,
        ])
}

fn format_toggle(raw: bool) -> El {
    let option = |name: &str, value: bool| {
        let selected = value == raw;
        let mut item = row().h(19.).px(8.).center().radius(4.).child(label(
            name,
            12.,
            if selected { 0xf4f4f4 } else { 0x949494 },
        ));
        if selected {
            item = item.fill(rgb(0x313131));
        }
        item.role("button")
            .focusable(true)
            .on_press(move |s: &mut State| s.raw = value)
    };
    line(1.)
        .h(25.)
        .px(3.)
        .radius(6.)
        .border(1., rgb(0x313131))
        .fill(rgb(0x121212))
        .children([option("Pretty", false), option("Raw", true)])
}

fn payload(s: &State) -> El {
    if s.headers {
        return col()
            .grow(1.)
            .min_h(0.)
            .scroll(Default::default())
            .px(14.)
            .children(HEADERS.map(|(name, value)| {
                line(16.)
                    .h(28.)
                    .border_sides([0., 0., 1., 0.], rgb(EDGE))
                    .child(mono(name, 13., MUT).w(198.))
                    .child(mono(value, 13., INK).selectable(true))
            }));
    }
    let source = if s.raw {
        serde_json::from_str::<serde_json::Value>(BODY)
            .expect("valid fixture")
            .to_string()
    } else {
        BODY.to_owned()
    };
    let body = code(&source, 40.);
    let copy = icon("copy", 15., MUT)
        .role("button")
        .focusable(true)
        .label("Copy response")
        .on_press(move |_: &mut State, tx: &mut rune::Tx| tx.copy(source.clone()));
    let tools = line(16.).px(14.).h(36.).children([
        format_toggle(s.raw),
        line(6.).children([label("JSON", 12., SOFT), icon("down", 12., SOFT)]),
        spacer(),
        line(18.).children([icon("search", 15., MUT), icon("wrap", 15., MUT), copy]),
    ]);
    col().grow(1.).min_w(0.).min_h(0.).children([
        tools,
        col()
            .key("response-body")
            .grow(1.)
            .min_h(0.)
            .scroll_xy()
            .child(body),
    ])
}

pub fn result(s: &State) -> El {
    let content = row()
        .grow(1.)
        .min_h(0.)
        .child(payload(s).key(if s.headers {
            "response-headers"
        } else {
            "response-payload"
        }))
        .children((s.screen == INSPECTOR).then(|| inspector::panel().key("timing-panel")));
    col().grow(1.).min_h(0.).children([heading(s), content])
}
