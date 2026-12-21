use crate::{
    State,
    appearance::Appearance,
    dialogs::{action, footer, frame, hint, named_field, secondary},
    fields,
    options::toggle,
    state::updates::{self, Action},
    ui::*,
};
use model::Preferences;
use rune::TextStyle;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Page {
    #[default]
    General,
    Account,
    Appearance,
    Requests,
    Responses,
    Updates,
}

pub fn editor_style(prefs: &Preferences) -> TextStyle {
    let style = TextStyle::new(f32::from(prefs.editor_size.clamp(11, 16)), 400.).lh(19.);
    if prefs.proportional {
        style
    } else {
        style.mono()
    }
}

pub fn panel(s: &State) -> El {
    let mut nav = col()
        .w(152.)
        .pr(12.)
        .gap(4.)
        .border_sides([0., 1., 0., 0.], rgb(EDGE));
    for (page, name) in [
        (Page::General, "General"),
        (Page::Account, "Account"),
        (Page::Appearance, "Appearance"),
        (Page::Requests, "Requests"),
        (Page::Responses, "Responses"),
        (Page::Updates, "Updates"),
    ] {
        let selected = page == s.settings_page;
        let item = line(8.)
            .h(32.)
            .px(10.)
            .radius(6.)
            .child(caption(name, 13., 510., if selected { INK } else { SOFT }))
            .children((page == Page::Updates && s.updater.available()).then(|| {
                dot(if s.updater.restart.is_some() {
                    GREEN
                } else {
                    GOLD
                })
            }));
        let item = if selected {
            item.fill(rgb(ROW_SELECTED))
        } else {
            item.hover_fill(rgb(HOVER))
        };
        nav = nav.child(
            action(item, name, move |s, _| {
                s.settings_page = page;
                if page == Page::Account {
                    s.refresh_all_account_keys();
                }
            })
            .key(format!("settings-{name}")),
        );
    }
    nav = nav
        .child(spacer())
        .child(label(concat!("Aether ", env!("CARGO_PKG_VERSION")), 12., MUT).pl(10.));
    let content = match s.settings_page {
        Page::General => general(s),
        Page::Account => account(s),
        Page::Appearance => appearance(s),
        Page::Requests => requests(s),
        Page::Responses => responses(s),
        Page::Updates => updates(s),
    };
    frame(
        "Settings",
        680.,
        row().gap(20.).h(302.).children([
            nav,
            content
                .key(format!("settings-content-{:?}", s.settings_page))
                .grow(1.)
                .min_w(0.)
                .scroll(Default::default()),
        ]),
        Some(footer("Save changes")),
    )
}

fn section(title: &str) -> El {
    col().gap(10.).child(bold(title, 15., INK))
}

fn setting(name: &str, control: El) -> El {
    line(8.)
        .h(32.)
        .children([label(name, 13., INK), spacer(), control])
}

fn choices<T: Copy + PartialEq + 'static, const N: usize>(
    options: [(T, &'static str); N],
    selected: T,
    change: fn(&mut Preferences, T),
) -> El {
    segmented(options.map(|(value, name)| {
        action(segment(name, value == selected), name, move |s, _| {
            change(&mut s.preferences, value)
        })
    }))
}

fn general(s: &State) -> El {
    section("General").children([
        toggle("Reopen saved tabs", s.preferences.restore_tabs, |s| {
            s.preferences.restore_tabs = !s.preferences.restore_tabs
        }),
        hint("Turn this off to start with a blank request when you open this workspace. You can still recover unsaved drafts."),
        toggle("Keep request history on this device", s.check, |s| s.check = !s.check),
        if s.check {
            hint("History keeps the method, time, status and size of your last 500 requests in this workspace.")
        } else {
            label("Saving with history off clears the existing history.", 12., WARNING).wrap_anywhere()
        },
    ])
}

fn account(s: &State) -> El {
    let accounts = s.account_rows();
    let mut page = section("Account").child(hint(
        "Connected servers, your own password, and your personal API keys on each server.",
    ));
    if accounts.is_empty() {
        page = page
            .child(hint("No connected servers yet."))
            .child(secondary("Connect server…", State::add_workspace));
    } else {
        for (key, server_name, origin, email) in accounts {
            let display = if server_name.is_empty() {
                origin.clone()
            } else {
                server_name
            };
            let keys = s.account_keys_list(&key);
            let mut card = col()
                .gap(6.)
                .padding(10.)
                .radius(6.)
                .fill(rgb(WELL))
                .border(1., rgb(EDGE))
                .child(
                    line(8.)
                        .child(
                            col()
                                .gap(2.)
                                .grow(1.)
                                .min_w(0.)
                                .child(bold(&display, 13., INK))
                                .child(hint(&format!("{origin} · {email}"))),
                        )
                        .child({
                            let key = key.clone();
                            secondary("Change password…", move |s| s.open_password_dialog(&key))
                        }),
                )
                .child(
                    line(6.)
                        .child({
                            let key = key.clone();
                            secondary("Create API key…", move |s| s.open_create_key_dialog(&key))
                        })
                        .child({
                            let key = key.clone();
                            secondary("Refresh keys", move |s| s.refresh_account_keys(&key))
                        }),
                );
            if keys.is_empty() {
                card = card.child(hint(
                    "No keys loaded yet. Use Refresh keys to list your API keys and desktop sessions.",
                ));
            } else {
                for api_key in keys {
                    let label = api_key.label.clone().unwrap_or_else(|| {
                        let short: String = api_key.id.chars().take(8).collect();
                        format!("{short}…")
                    });
                    let kind = if api_key.kind == "session" {
                        "Desktop session"
                    } else {
                        "API key"
                    };
                    let status = if api_key.revoked {
                        "Revoked".to_owned()
                    } else if let Some(expires) = api_key.expires_at {
                        let date = chrono::DateTime::from_timestamp(expires, 0)
                            .map(|d| d.format("%Y-%m-%d").to_string())
                            .unwrap_or_default();
                        format!("Active · expires {date}")
                    } else {
                        "Active · never expires".to_owned()
                    };
                    let is_this_device = api_key.current;
                    let mut row = line(8.).child(
                        col()
                            .gap(2.)
                            .grow(1.)
                            .min_w(0.)
                            .child(bold(&label, 12., INK))
                            .child(hint(&format!(
                                "{kind}{} · {status} · {}",
                                if is_this_device { " (This device)" } else { "" },
                                api_key.id
                            ))),
                    );
                    if is_this_device {
                        row = row.child(caption("This device", 11., 500., MUT));
                    } else if !api_key.revoked {
                        let account_key = key.clone();
                        let id = api_key.id.clone();
                        row = row.child(secondary("Revoke", move |s| {
                            s.revoke_account_key(&account_key, &id)
                        }));
                    }
                    card = card.child(row);
                }
            }
            page = page.child(card);
        }
        page = page.child(secondary("Connect server…", State::add_workspace));
    }
    page
}

fn appearance(s: &State) -> El {
    let d = &s.preferences;
    section("Appearance").children([
        setting("Theme", segmented(Appearance::CHOICES.map(|(choice, name)| {
            action(segment(name, s.appearance == choice), name, move |s, tx| s.set_appearance(choice, tx))
        }))),
        hint("Theme changes apply immediately to all workspaces."),
        setting("Editor font", choices([(false, "Monospace"), (true, "System")], d.proportional, |d, v| d.proportional = v)),
        setting("Text size", choices([(11, "11"), (13, "13"), (14, "14"), (16, "16")], d.editor_size, |d, v| d.editor_size = v)),
        setting("Collection rows", choices([(false, "Compact"), (true, "Comfortable")], d.roomy, |d,v| d.roomy = v)),
        hint("Save to change multiline editors, response text and collection rows in this workspace."),
    ])
}

fn requests(s: &State) -> El {
    let d = &s.preferences;
    section("Requests").children([
        named_field("Workspace timeout in seconds (1–3600)", fields::input(s, "dialog-input", &s.input, "30", |s,v| s.input = v)),
        hint("The following defaults apply only to new requests. Existing requests keep their own settings."),
        setting("HTTP version", segmented(["Auto", "HTTP/1.1", "HTTP/2"].map(|name| {
            action(segment(name, d.http_version == name), name, move |s,_| s.preferences.http_version = name.into())
        }))),
        toggle("Follow redirects", d.redirects, |s| s.preferences.redirects = !s.preferences.redirects),
        toggle("Use session cookies", d.cookies, |s| s.preferences.cookies = !s.preferences.cookies),
    ])
}

fn responses(s: &State) -> El {
    let d = &s.preferences;
    section("Responses").children([
        label("Default format", 13., INK),
        segmented(crate::viewer::MODES.map(|mode| {
            let name = mode.label(false);
            action(segment(name, d.response_format == name), name, move |s,_| s.preferences.response_format = name.into())
        })),
        toggle("Wrap long lines", d.wrap, |s| s.preferences.wrap = !s.preferences.wrap),
        setting("Preview limit", choices([(1, "1 MiB"), (5, "5 MiB"), (10, "10 MiB")], d.preview_mib, |d,v| d.preview_mib = v)),
        hint("The format and limit apply to the next HTTP response. The limit does not restrict file downloads or live event streams."),
    ])
}

fn updates(s: &State) -> El {
    let status = &s.updater;
    let mut page = section("Updates").child(setting(
        "Installed version",
        bold(env!("CARGO_PKG_VERSION"), 13., INK),
    ));
    if let Some(version) = &status.latest {
        page = page.child(setting(
            "Latest stable release",
            label(&version.to_string(), 13., INK),
        ));
    }
    if status.managed && status.restart.is_none() {
        let enable = !status.automatic;
        if !status.busy {
            page = page.child(toggle("Automatic updates", status.automatic, move |s| {
                s.update_app(Action::Automatic(enable))
            }));
        }
        page = page.child(hint("Changes apply immediately. Aether checks at startup and every 24 hours. Signed updates take effect on restart."));
    } else if !status.busy && !status.managed {
        page = page.child(hint(
            "This build cannot install updates. Use the packaged app for automatic updates.",
        ));
    }
    let mut buttons = line(8.);
    if status.busy {
        page = page.child(hint("Checking for updates…"));
    } else {
        page = page.child(hint(&status.message));
        buttons = buttons.child(if status.restart.is_some() {
            action(
                button("Restart to update", None),
                "Restart to update",
                |s, tx| {
                    if s.preferences != s.ws.preferences
                        || s.check != s.ws.remember
                        || s.input != s.ws.timeout.to_string()
                    {
                        s.notify("Save or cancel your settings before restarting.");
                    } else {
                        s.restart_to_update(tx);
                    }
                },
            )
        } else {
            secondary(
                if status.managed {
                    "Check and update now"
                } else {
                    "Check for updates"
                },
                |s| s.update_app(Action::Install),
            )
        });
    }
    page.child(buttons.child(secondary("Release notes", updates::open_releases)))
}

#[cfg(test)]
pub(crate) fn test_runtime(state: State, size: (f32, f32)) -> rune::Runtime<State> {
    let mut rt = rune::Runtime::new(state, crate::view, size, rune::Env::new(true, 2.));
    for &font in rune_theme_opencode::FONTS {
        rt.add_font(font);
    }
    let (sans, mono) = rune_theme_opencode::FAMILIES;
    rt.set_font_families(sans, mono);
    rt.set_system_reduced_motion(true);
    rt.frame(1. / 60.);
    rt
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_installed_update_marks_settings_ready_to_restart() {
        let mut s = State::default();
        s.new_tab();
        s.updater.latest = Some(semver::Version::new(999, 0, 0));
        let mut rt = test_runtime(s, (760., 540.));
        let visible = |rt: &rune::Runtime<State>, key: &str| {
            rt.elements().iter().any(|e| e.key.as_deref() == Some(key))
        };
        assert!(visible(&rt, "update-available"));
        assert!(!visible(&rt, "update-ready"));
        rt.update(|s, tx| {
            s.updater.restart = Some("fixture".into());
            tx.instant();
        });
        rt.frame(1. / 60.);
        assert!(visible(&rt, "update-ready"));
        assert!(!visible(&rt, "update-available"));
    }

    #[test]
    fn settings_at_minimum_size_apply_only_saved_defaults_to_new_requests() {
        let mut state = State::default();
        state.new_tab();
        state.settings();
        let mut rt = test_runtime(state, (760., 540.));
        rt.click("switch-Reopen saved tabs");
        rt.click("settings-Appearance");
        rt.click_by_role("button", "Comfortable");
        rt.click_by_role("button", "16");
        rt.click("settings-Requests");
        rt.click("switch-Use session cookies");
        rt.click_by_role("button", "HTTP/2");
        rt.click("settings-Responses");
        rt.click_by_role("button", "Hex");
        rt.click_by_role("button", "1 MiB");
        rt.click("settings-Updates");
        assert_eq!(rt.find_all_by_role("button", "Release notes").len(), 1);
        rt.click("dialog-confirm");
        rt.update(|s, _| {
            assert_eq!(s.dialog, crate::Dialog::None);
            assert!(!s.ws.preferences.restore_tabs);
            assert!(s.ws.preferences.roomy);
            assert_eq!(s.ws.preferences.editor_size, 16);
            assert_eq!(s.ws.preferences.response_format, "Hex");
            assert_eq!(s.ws.preferences.preview_mib, 1);
            let dir = tempfile::tempdir().unwrap();
            storage::Store::open_dir(dir.path())
                .unwrap()
                .save(&s.ws)
                .unwrap();
            let restored = storage::Store::open_dir(dir.path())
                .unwrap()
                .load()
                .unwrap();
            assert!(restored.preferences == s.ws.preferences);
            assert!(!s.tab().request.options.cookies);
            s.new_tab();
            assert!(s.tab().request.options.cookies);
            s.new_request_in("Accounts");
            assert_eq!(s.tab().request.options.http_version, "HTTP/2");
            s.settings();
            s.preferences.cookies = false;
            s.dismiss();
            s.new_tab();
            assert!(s.tab().request.options.cookies);
        });
    }
}
