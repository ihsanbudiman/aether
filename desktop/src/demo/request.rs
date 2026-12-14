use crate::{CREATE, LIST, MISSING, SAVED, State, auth, ui::*, variants};
use rune::TextStyle;

const PARAMS: [(&str, &str, &str); 3] = [
    ("limit", "10", "Results per page"),
    ("role", "member", "Filter by role"),
    ("cursor", "usr_0042", "Start after this user"),
];

fn breadcrumb(s: &State) -> El {
    let slash = || label("/", 13., 0x626262).mx(2.);
    line(7.).h(38.).children([
        icon("collection", 16., MUT),
        label("Accounts", 13., MUT),
        slash(),
        label("Users", 13., MUT),
        slash(),
        bold(s.name(), 13., INK),
        spacer(),
        line(16.).children([
            button("Save", Some("save")),
            icon("code", 16., MUT),
            icon("dots", 16., MUT),
        ]),
    ])
}

fn action(s: &State) -> El {
    let control = line(10.)
        .size(96., 34.)
        .radius(7.)
        .justify_center()
        .key("send");
    if s.screen == CREATE {
        return go(
            control
                .fill(rgb(0x292929))
                .border(1., rgb(0x4b4b4b))
                .child(el().size(10., 10.).radius(2.).fill(rgb(0xeaeaea)))
                .child(caption("Cancel", 13., 600., 0xf4f4f4)),
            LIST,
        );
    }
    let disabled = s.staging() && s.screen != SAVED;
    let (bg, fg) = if disabled {
        (0x303030, 0x8b8b8b)
    } else {
        (0xf4f4f4, 0x141414)
    };
    control
        .fill(rgb(bg))
        .child(caption("Send", 13., 600., fg))
        .child(icon("arrow", 16., fg))
}

fn url(s: &State) -> El {
    let post = s.screen == CREATE;
    let method = line(11.)
        .h_full()
        .pl(12.)
        .pr(11.)
        .border_sides([0., 1., 0., 0.], rgb(0x393939))
        .child(
            mono(
                if post { "POST" } else { "GET" },
                13.,
                if post { GOLD } else { GREEN },
            )
            .font(TextStyle::new(13., 600.).mono().lh(19.)),
        )
        .child(icon("down", 13., 0xaaaaaa));
    let variable = row()
        .px(4.)
        .h(21.)
        .center()
        .fill(rgb(0x292c38))
        .radius(4.)
        .child(mono("{{base_url}}", 13., 0xb8c8fc));
    let mut path = String::from("/users");
    if !post {
        let mut first = true;
        for ((k, v, _), enabled) in PARAMS.iter().zip(s.params) {
            if enabled {
                path.push(if first { '?' } else { '&' });
                path.push_str(k);
                path.push('=');
                path.push_str(v);
                first = false;
            }
        }
    }
    let punctuation = path
        .match_indices(['?', '=', '&'])
        .map(|(pos, _)| rune::ColorSpan::new(pos as u32, pos as u32 + 1, rgb(MUT)))
        .collect::<Vec<_>>();
    let field = line(10.)
        .grow(1.)
        .min_w(0.)
        .h(34.)
        .radius(7.)
        .fill(rgb(0x1d1d1d))
        .border(1., rgb(0x404040))
        .border_layout()
        .clip_rounded(7.)
        .child(method)
        .child(
            line(0.).child(variable).child(
                mono(&path, 13., 0xdddddd)
                    .color_spans_shared(punctuation.into())
                    .selectable(true),
            ),
        );
    line(10.).child(field).child(action(s))
}

fn sections(s: &State) -> El {
    let post = s.screen == CREATE;
    let count = s.params.iter().filter(|&&enabled| enabled).count();
    let params = tab(
        "Params",
        !post && !s.staging(),
        (!post).then(|| badge(&count.to_string())),
    );
    let alert = if s.staging() && s.screen != SAVED {
        icon("warn", 14., WARNING)
    } else {
        dot(GREEN)
    };
    let auth = tab("Authorization", s.staging(), Some(alert));
    line(19.)
        .h(35.)
        .pt(1.)
        .border_sides([0., 0., 1., 0.], rgb(EDGE))
        .children([
            go(params.key("params"), LIST),
            go(
                auth.key("authorization"),
                if s.screen == SAVED { SAVED } else { MISSING },
            ),
            tab("Headers", false, Some(badge("3"))),
            tab("Body", post, post.then(|| dot(GREEN))),
            spacer(),
            line(6.).children([
                icon("sliders", 14., MUT),
                caption("Settings", 12., 500., MUT),
            ]),
        ])
}

fn checkbox(s: &State, index: usize) -> El {
    let checked = match index {
        0 => s.params.iter().all(|&v| v),
        1..=3 => s.params[index - 1],
        _ => false,
    };
    let mut control = row().size(14., 14.).center().radius(4.);
    if checked {
        control = control
            .fill(rgb(0xe1e1e1))
            .child(icon("check", 11., 0x171717));
    } else {
        control = control.border(1., rgb(0x515151));
        if index == 0 && s.params.iter().any(|&v| v) {
            control = control.child(el().size(7., 1.).fill(rgb(0xcccccc)));
        }
    }
    let cell = row().w(34.).center().child(control);
    if index > PARAMS.len() {
        return cell;
    }
    let name = if index == 0 {
        "All parameters"
    } else {
        PARAMS[index - 1].0
    };
    cell.key(format!("parameter-{index}"))
        .role("checkbox")
        .label(name)
        .checked(checked)
        .focusable(true)
        .on_press(move |s: &mut State| {
            if index == 0 {
                s.params.fill(!checked);
            } else {
                s.params[index - 1] = !checked;
            }
        })
}

fn grid(s: &State) -> El {
    let names = ("Key", "Value", "Description");
    let rows = [names, PARAMS[0], PARAMS[1], PARAMS[2], names];
    let mut grid = col()
        .border(1., rgb(0x353535))
        .border_layout()
        .radius(6.)
        .clip_rounded(6.);
    for (i, (k, v, d)) in rows.into_iter().enumerate() {
        let cell = |value: &str, desc: bool| {
            let content = match i {
                0 => caption(value, 12., 500., 0xaaaaaa),
                4 => label(value, 13., DIM),
                _ if desc => label(value, 13., if s.params[i - 1] { MUT } else { DIM }),
                _ => mono(value, 13., if s.params[i - 1] { INK } else { DIM }),
            };
            line(0.)
                .pl(11.)
                .border_sides([0., 0., 0., 1.], rgb(0x303030))
                .child(content)
        };
        let row = if i == 0 {
            row().h(26.).fill(rgb(0x202020))
        } else {
            row()
                .h(28.)
                .border_sides([1., 0., 0., 0.], rgb(0x303030))
                .pt(1.)
        };
        grid = grid.child(row.children([
            checkbox(s, i),
            cell(k, false).w_frac(0.28),
            cell(v, false).w_frac(0.29),
            cell(d, true).grow(1.),
            row_menu(i),
        ]));
    }
    grid
}

fn row_menu(index: usize) -> El {
    row()
        .w(34.)
        .center()
        .children((1..=3).contains(&index).then(|| icon("dots", 14., DIM)))
}

pub fn editor(s: &State) -> El {
    let form = match s.screen {
        CREATE => variants::request().key("json-editor"),
        SAVED => auth::request(true).key("saved-auth"),
        _ if s.staging() => auth::request(false).key("missing-auth"),
        _ => grid(s).key("parameters"),
    };
    col().children([
        col()
            .px(14.)
            .children([breadcrumb(s), url(s), sections(s), form.mt(8.).mb(9.)]),
        row()
            .center()
            .h(1.)
            .fill(rgb(0x3b3b3b))
            .child(el().size(34., 3.).fill(rgb(0x666666)).radius(1.5)),
    ])
}
