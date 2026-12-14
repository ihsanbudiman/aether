use crate::{CREATE, ENVIRONMENTS, LIST, MISSING, State, ui::*};
use rune::TextStyle;

fn keycap(s: &str) -> El {
    row()
        .center()
        .h(18.)
        .px(5.)
        .min_w(17.)
        .radius(4.)
        .border(1., rgb(0x393939))
        .fill(rgb(0x242424))
        .child(caption(s, 11., 500., 0xaaaaaa))
}

pub fn toolbar(narrow: bool) -> El {
    let mut workspace = line(8.).children([
        icon("panel", 16., INK),
        caption("Personal workspace", 13., 500., INK),
        icon("down", 12., INK),
    ]);
    if !narrow {
        workspace = workspace
            .key("sidebar-toggle")
            .role("button")
            .focusable(true)
            .on_press(|s: &mut State| s.sidebar_hidden = !s.sidebar_hidden);
    }
    line(16.).h(34.).pl(11.).pr(13.).children([
        icon("logo", 18., 0xefefef),
        divider(),
        workspace,
        spacer(),
        line(8.).children([
            icon("search", 14., MUT),
            caption("Search", 13., 500., MUT),
            keycap("Ctrl K"),
        ]),
        divider(),
        line(8.).children([
            icon("local", 15., MUT),
            caption("On this device", 13., 500., MUT),
        ]),
        icon("settings", 16., MUT),
    ])
}

pub fn rail() -> El {
    let item = |name: &str| {
        row().center().size(29., 29.).radius(6.).child(icon(
            name,
            if name == "terminal" { 17. } else { 18. },
            if name == "collection" {
                0xefefef
            } else {
                0x959595
            },
        ))
    };
    col()
        .items_center()
        .w(38.)
        .pt(3.)
        .pb(5.)
        .gap(3.)
        .fill(rgb(0x111111))
        .border_sides([0., 1., 0., 0.], rgb(0x2e2e2e))
        .border_layout()
        .children([
            item("collection")
                .fill(rgb(0x2b2b2b))
                .label("Collections")
                .role("button")
                .focusable(true)
                .on_press(|s: &mut State| s.sidebar_hidden = !s.sidebar_hidden),
            go(item("sliders").label("Environments"), ENVIRONMENTS),
            item("history"),
            spacer(),
            item("terminal"),
        ])
}

fn branch(name: &str, root: bool, open: bool) -> El {
    let mut entry = line(6.)
        .h(28.)
        .pl(if root { 5. } else { 20. })
        .pr(9.)
        .child(icon(if open { "down" } else { "next" }, 13., MUT));
    if root {
        entry = entry
            .child(icon("collection", 16., MUT))
            .child(caption(name, 13., 530., 0xdfdfdf));
        if open {
            entry = entry.child(spacer()).child(icon("dots", 14., DIM));
        }
    } else {
        entry = entry
            .child(icon(if open { "folder-open" } else { "folder" }, 15., MUT))
            .child(label(name, 13., 0xc1c1c1));
    }
    entry
}

fn verb(method: &str) -> El {
    let color = match method {
        "GET" => GREEN,
        "POST" => GOLD,
        "PATCH" => 0x9bbdff,
        _ => 0xf18c80,
    };
    mono(method, 11., color).font(TextStyle::new(11., 600.).mono().lh(11.).tracking(0.08))
}

fn entry(s: &State, method: &str, name: &str, screen: Option<u8>) -> El {
    let chosen = name == s.name();
    let mut item = line(8.)
        .h(28.)
        .pl(36.)
        .pr(9.)
        .radius(5.)
        .child(row().w(41.).justify_end().child(verb(method)))
        .child(if chosen {
            caption(name, 13., 500., 0xffffff)
        } else {
            label(name, 13., 0xc1c1c1)
        });
    if chosen {
        item = item
            .fill(rgb(0x2b2b2b))
            .child(spacer())
            .child(icon("dots", 14., MUT));
    }
    if let Some(screen) = screen {
        go(item, screen)
    } else {
        item
    }
}

fn tree(s: &State) -> El {
    let mut tree = col().mx(5.);
    if s.accounts_open {
        let height = if s.users_open { 238. } else { 98. };
        tree = tree.child(el().absolute(11., 28.).size(1., height).fill(rgb(0x2d2d2d)));
        if s.users_open {
            tree = tree.child(el().absolute(26., 56.).size(1., 126.).fill(rgb(0x2d2d2d)));
        }
    }
    tree = tree.child(
        branch("Accounts", true, s.accounts_open)
            .role("button")
            .focusable(true)
            .on_press(|s: &mut State| s.accounts_open = !s.accounts_open),
    );
    if s.accounts_open {
        tree = tree.child(
            branch("Users", false, s.users_open)
                .role("button")
                .focusable(true)
                .on_press(|s: &mut State| s.users_open = !s.users_open),
        );
        if s.users_open {
            tree = tree.children([
                entry(s, "GET", "List users", Some(LIST)),
                entry(s, "GET", "Get user", None),
                entry(s, "POST", "Create user", Some(CREATE)),
                entry(s, "PATCH", "Update user", None),
                entry(s, "DELETE", "Delete user", None),
            ]);
        }
        for name in ["Sessions", "Teams", "Invites"] {
            tree = tree.child(branch(name, false, false));
        }
    }
    tree.child(el().h(5.))
        .children(["Payments", "Notifications", "Webhooks"].map(|name| branch(name, true, false)))
}

pub fn sidebar(s: &State) -> El {
    let (env, color) = s.env();
    let heading = line(13.)
        .h(34.)
        .px(10.)
        .border_sides([0., 0., 1., 0.], rgb(EDGE))
        .children([
            tab("Collections", true, None),
            tab("History", false, None),
            line(12.)
                .grow(1.)
                .justify_end()
                .children([icon("import", 15., MUT), icon("plus", 17., MUT)]),
        ]);
    let filter = line(8.)
        .h(27.)
        .mt(8.)
        .mx(8.)
        .mb(6.)
        .px(10.)
        .radius(6.)
        .border(1., rgb(0x353535))
        .fill(rgb(0x1b1b1b))
        .children([
            icon("search", 14., 0x909090),
            label("Filter requests", 13., 0x909090),
            spacer(),
            keycap("/"),
        ]);
    let footer = line(7.)
        .h(37.)
        .px(10.)
        .pt(1.)
        .border_sides([1., 0., 0., 0.], rgb(0x2d2d2d))
        .children([
            icon("sliders", 15., 0xbababa),
            label("Environments", 13., 0xbababa),
            line(6.)
                .grow(1.)
                .justify_end()
                .children([dot(color), label(env, 12., MUT)]),
        ]);
    col()
        .w(212.)
        .fill(rgb(0x141414))
        .border_sides([0., 1., 0., 0.], rgb(EDGE))
        .border_layout()
        .children([
            heading,
            filter,
            col()
                .key("tree")
                .grow(1.)
                .min_h(0.)
                .scroll(Default::default())
                .child(tree(s)),
            go(footer.key("environments"), ENVIRONMENTS),
        ])
}

fn request_tab(method: &str, title: &str, current: bool, unsaved: bool) -> El {
    let mut item = line(8.)
        .h(34.)
        .px(12.)
        .border_sides([0., 1., 0., 0.], rgb(EDGE))
        .border_layout()
        .children([
            verb(method),
            caption(title, 13., 500., if current { 0xf7f7f7 } else { 0xaaaaaa }),
            if unsaved {
                dot(SOFT).ml(7.)
            } else {
                icon("x", 13., 0xaaaaaa).ml(7.)
            },
        ]);
    if current {
        item = item
            .fill(rgb(0x191919))
            .pt(1.)
            .child(el().absolute(0., 0.).h(1.).w_full().fill(rgb(0xebebeb)));
    }
    item
}

pub fn tabs(s: &State) -> El {
    let (env, color) = s.env();
    let environment = line(10.).h_full().mr(20.).children([
        dot(color),
        label(env, 13., INK),
        icon("down", 13., MUT),
    ]);
    line(0.)
        .h(34.)
        .fill(rgb(0x121212))
        .border_sides([0., 0., 1., 0.], rgb(EDGE))
        .children([
            go(
                request_tab("GET", "List users", s.screen != CREATE, false).key("list-users"),
                LIST,
            ),
            go(
                request_tab("POST", "Create user", s.screen == CREATE, true).key("create-user"),
                CREATE,
            ),
            request_tab("GET", "List teams", false, false),
            icon("plus", 16., DIM).ml(15.),
            spacer(),
            go(
                environment.key("environment-selector"),
                if s.staging() { LIST } else { MISSING },
            ),
        ])
}
