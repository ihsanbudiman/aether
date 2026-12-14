//! Frames 03 (missing token), 04 (environments modal) and 06 (saved secret).
use crate::{ENVIRONMENTS, LIST, MISSING, SAVED, ui::*};

fn field(bg: u32, edge: u32) -> El {
    row()
        .h(29.0)
        .px(11.0)
        .gap(8.0)
        .items_center()
        .radius(6.0)
        .fill(rgb(bg))
        .border(1.0, rgb(edge))
}

fn section_label(text: &str) -> El {
    label(text, 12.0, 0xCCCCCC)
}

pub fn request(saved: bool) -> El {
    let auth_type = col().w(178.0).child(section_label("Auth type")).child(
        field(0x1E1E1E, 0x404040)
            .mt(5.0)
            .child(label("Bearer token", 13.0, INK))
            .child(spacer())
            .child(icon("down", 13.0, MUT)),
    );

    let (token, note, action) = if saved {
        let chip = el()
            .px(4.0)
            .py(2.0)
            .radius(4.0)
            .fill(rgb(0x292C38))
            .child(mono("{{api_token}}", 13.0, 0xB8C8FC));
        let token = field(0x1E1E1E, 0x404040)
            .child(chip)
            .child(spacer())
            .child(mono("••••••••", 12.0, MUT));
        let note = row()
            .mt(9.0)
            .gap(6.0)
            .items_center()
            .child(dot(GREEN))
            .child(label("Saved in the system keyring", 12.0, 0xCCCCCC))
            .child(label("·", 12.0, DIM))
            .child(label("Staging", 12.0, MUT));
        let action = go(button("Edit secret", None), ENVIRONMENTS);
        (token, note, action)
    } else {
        let token = field(0x221A19, 0x985C50)
            .child(mono("{{api_token}}", 13.0, WARNING))
            .child(spacer())
            .child(icon("warn", 15.0, WARNING));
        let note = row()
            .mt(5.0)
            .gap(4.0)
            .items_center()
            .child(label("No value for", 12.0, WARNING))
            .child(mono("api_token", 12.0, WARNING))
            .child(label("in Staging.", 12.0, WARNING));
        let action = go(button("Set secret", Some("key")), ENVIRONMENTS);
        (token, note, action)
    };

    let mut right = col()
        .grow(1.0)
        .min_w(0.0)
        .child(section_label("Token"))
        .child(token.mt(5.0))
        .child(note);
    let actions = row().mt(10.0).gap(16.0).items_center().child(action);
    let actions = if saved {
        actions
    } else {
        actions.child(go(label("Switch environment", 13.0, MUT), LIST))
    };
    right = right.child(actions);

    row()
        .gap(if saved { 16.0 } else { 13.0 })
        .child(auth_type)
        .child(right)
}

pub fn response() -> El {
    let head = row()
        .h(34.0)
        .px(14.0)
        .items_center()
        .border_sides([0.0, 0.0, 1.0, 0.0], rgb(EDGE))
        .child(bold("Response", 13.0, INK))
        .child(spacer())
        .child(label("Not sent", 12.0, MUT));
    let center = col()
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .center()
        .gap(7.0)
        .pb(44.0)
        .child(icon("lock", 27.0, WARNING).mb(11.0))
        .child(bold("Set the missing token to send", 15.0, INK))
        .child(label(
            "This request needs a Bearer token for Staging.",
            13.0,
            MUT,
        ));
    col()
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .child(head)
        .child(center)
}

fn env_item(name: &str, color: u32, text: u32, selected: bool) -> El {
    let mut item = row().h(28.0).px(11.0).gap(9.0).items_center();
    if selected {
        item = item.radius(5.0).fill(rgb(0x2B2B2B));
    }
    item.child(dot(color)).child(label(name, 13.0, text))
}

fn edit_field() -> El {
    row()
        .h(29.0)
        .px(11.0)
        .mt(5.0)
        .items_center()
        .radius(6.0)
        .fill(rgb(0x171717))
        .border(1.0, rgb(0x404040))
}

pub fn overlay() -> El {
    let tree = col()
        .w(183.0)
        .px(10.0)
        .py(13.0)
        .fill(rgb(0x181818))
        .border_sides([0.0, 1.0, 0.0, 0.0], rgb(0x343434))
        .border_layout()
        .child(go(env_item("Local", GREEN, 0xBCBCBC, false), LIST))
        .child(env_item("Staging", GOLD, 0xF3F3F3, true))
        .child(el().h(1.0).mx(5.0).my(12.0).fill(rgb(EDGE)))
        .child(
            row()
                .h(28.0)
                .px(11.0)
                .gap(9.0)
                .items_center()
                .child(icon("plus", 14.0, 0xBCBCBC))
                .child(label("Add environment", 12.0, 0xBCBCBC)),
        );

    let secret_field = row()
        .h(29.0)
        .px(11.0)
        .mt(5.0)
        .items_center()
        .radius(6.0)
        .fill(rgb(0x171717))
        .border(1.0, rgb(0xBBBBBB))
        .child(
            label("••••••••••••••••••••••", 13.0, INK)
                .font(rune::TextStyle {
                    tracking: 1.8,
                    ..rune_theme_opencode::kit(true).ty.ui
                })
                .mr(8.),
        )
        .child(el().w(1.0).h(16.0).fill(rgb(0xEEEEEE)))
        .child(spacer())
        .child(icon("eye", 16.0, MUT));

    let save = row()
        .h(25.0)
        .px(9.0)
        .gap(7.0)
        .items_center()
        .justify_center()
        .radius(6.0)
        .fill(rgb(0xF4F4F4))
        .border(1.0, rgb(0xEEEEEE))
        .child(bold("Save changes", 13.0, 0x151515));

    let edit = col()
        .grow(1.0)
        .min_w(0.0)
        .px(16.0)
        .py(14.0)
        .child(
            row()
                .gap(8.0)
                .items_center()
                .child(bold("Staging", 13.0, INK))
                .child(spacer())
                .child(icon("dots", 15.0, DIM)),
        )
        .child(
            row()
                .mt(12.0)
                .items_center()
                .child(section_label("base_url"))
                .child(spacer())
                .child(label("Text", 12.0, DIM)),
        )
        .child(edit_field().child(mono("https://staging.example.test/v1", 13.0, INK)))
        .child(
            row()
                .mt(10.0)
                .items_center()
                .child(section_label("api_token"))
                .child(spacer())
                .child(
                    row()
                        .gap(4.0)
                        .items_center()
                        .child(icon("lock", 13.0, MUT))
                        .child(label("Secret", 12.0, MUT)),
                ),
        )
        .child(secret_field)
        .child(
            row()
                .mt(8.0)
                .gap(8.0)
                .items_center()
                .child(icon("lock", 13.0, MUT))
                .child(label(
                    "Stored in your system keyring. Excluded from exports.",
                    12.0,
                    MUT,
                )),
        )
        .child(
            row()
                .mt(16.0)
                .gap(8.0)
                .items_center()
                .justify_end()
                .child(go(button("Cancel", None), MISSING))
                .child(go(save, SAVED)),
        );

    let modal = col()
        .w(700.0)
        .radius(11.0)
        .fill(rgb(0x1C1C1C))
        .border(1.0, rgb(0x414141))
        .border_layout()
        .clip_rounded(11.0)
        .shadow(24.0, 80.0, rgb(0x000000).alpha(0.6))
        .child(
            row()
                .h(40.0)
                .px(15.0)
                .items_center()
                .border_sides([0.0, 0.0, 1.0, 0.0], rgb(0x363636))
                .child(bold("Environments", 13.0, INK))
                .child(spacer())
                .child(go(icon("x", 17.0, MUT), MISSING)),
        )
        .child(row().child(tree).child(edit));

    row()
        .w_full()
        .h_full()
        .center()
        .fill(rgb(0x000000).alpha(0.62))
        .child(modal)
}
