#![forbid(unsafe_code)]
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
mod appearance;
mod automation;
#[cfg(test)]
mod benchmarks;
mod bulk;
mod config;
mod dialogs;
mod editor;
mod environments;
mod fields;
mod icons;
mod navigation;
mod oauth;
mod options;
mod organize;
mod persistence;
mod protocols;
mod responses;
mod runner;
mod schema;
mod settings;
mod state;
mod transfer;
mod ui;
mod viewer;

use rune::{AppSpec, CloseResponse, Cursor, Cx, Drag, Key, KeyEvent, Phase, Tx};
use state::{Dialog, State};
use ui::*;

const SPLITTER_HEIGHT: f32 = 5.;

fn pane_handle(side: bool, initial: f32, min: f32, max: f32) -> El {
    let handle = if side {
        el().w(5.)
            .ml(-2.)
            .mr(-3.)
            .cursor(Cursor::ResizeColumn)
            .label("Resize sidebar")
    } else {
        row()
            .center()
            .h(SPLITTER_HEIGHT)
            .cursor(Cursor::ResizeRow)
            .label("Resize request editor")
            .child(el().h(1.).grow(1.).fill(rgb(EDGE)))
            .child(el().size(34., 3.).radius(1.5).fill(rgb(DIM)))
            .child(el().h(1.).grow(1.).fill(rgb(EDGE)))
    };
    handle
        .key(if side {
            "sidebar-split"
        } else {
            "editor-split"
        })
        .on_drag(move |s: &mut State, d: &mut Drag, tx: &mut Tx| {
            tx.instant();
            match d.phase {
                Phase::Down => d.data = initial,
                Phase::Move => {
                    if side {
                        s.ws.sidebar = (d.data + d.dx).clamp(min, max);
                    } else {
                        s.ws.split = (d.data + d.dy).clamp(min, max);
                    }
                }
                Phase::Up => {
                    if d.clicks == 2 {
                        if side {
                            s.ws.sidebar = 212.;
                        } else {
                            s.ws.split = 0.;
                        }
                    }
                    s.persist()
                }
            }
        })
}
fn view(s: &State, cx: &mut Cx<State>) -> El {
    let system_dark = cx.system_dark();
    ui::with_appearance(s.appearance.dark(system_dark), || {
        workspace_view(s, cx, system_dark)
    })
}

fn workspace_view(s: &State, cx: &mut Cx<State>, system_dark: bool) -> El {
    cx.keyboard_focus_only();
    cx.press_cursor(Cursor::Pointer);
    if s.team_blocked() {
        let mut locked = col().w_full().h_full().fill(rgb(CANVAS)).center().gap(14.);
        if matches!(s.dialog, Dialog::UnsavedSecrets(_))
            && let Some(panel) = dialogs::panel(s, &mut Vec::new())
        {
            return locked.child(panel);
        }
        let dirty = s.configs.iter().any(|c| c.dirty(&s.ws));
        let action = if dirty {
            "Discard folder edits and return to Personal"
        } else {
            "Return to Personal"
        };
        locked = locked.children([
            bold("Workspace access has ended",16.,INK),
            dialogs::hint("Your request drafts stay on this device. Ask the admin for access, then reconnect from Personal."),
            dialogs::secondary(action,|s|{
                s.configs.clear();
                s.active_config = None;
                s.switch_workspace(storage::DEFAULT_WORKSPACE);
            }),
            dialogs::hint(&s.notice),
        ]);
        if !s.storage_error.is_empty() {
            locked = locked
                .child(dialogs::hint(&s.storage_error))
                .child(dialogs::secondary("Retry", State::retry_storage));
        }
        return locked;
    }
    let (w, h) = cx.window_size();
    let wide = w >= 980.;
    let rail_width = 38.;
    let show_sidebar = s.sidebar_override.unwrap_or(wide);
    s.sidebar_hidden.set(!show_sidebar);
    let mut overlays = Vec::new();
    let mut shell = row()
        .grow(1.)
        .min_h(0.)
        .fill(rgb(CANVAS))
        .border(1., rgb(EDGE))
        .border_layout()
        .radius(10.)
        .clip_rounded(10.)
        .child(navigation::rail(s).w(rail_width).key("rail"));
    let mut workspace_width = w - rail_width - 2.;
    if show_sidebar {
        navigation::menu(s, &mut overlays);
        let max = (workspace_width - 510.).clamp(190., 520.);
        let width = s.ws.sidebar.clamp(190., max);
        workspace_width -= width;
        shell = shell
            .child(navigation::sidebar(s).w(width).key("sidebar"))
            .child(pane_handle(true, width, 190., max));
    }
    let mut workspace = col()
        .grow(1.)
        .min_w(0.)
        .min_h(0.)
        .child(navigation::tabs(s, &mut overlays).key("tabs"));
    if s.runner_view {
        workspace = workspace.child(runner::page(s, &mut overlays));
    } else if let Some(config) = s.config() {
        workspace = workspace.child(config::page(s, config, &mut overlays));
    } else if let Some(socket) = s.tab().grpc.as_deref().filter(|g| g.is_socket()) {
        workspace = workspace.child(protocols::socket_workspace(s, socket));
    } else if let Some(grpc) = &s.tab().grpc {
        workspace = workspace.child(protocols::grpc::workspace(
            s,
            grpc,
            workspace_width,
            h,
            &mut overlays,
        ));
    } else {
        let tab = s.tab();
        let pane_height = h - navigation::TOOLBAR_HEIGHT - navigation::TAB_HEIGHT - 2.;
        let missing = s.missing();
        if tab.pane == state::Pane::Request {
            workspace = workspace.child(editor::editor(
                s,
                &missing,
                &mut overlays,
                pane_height,
                workspace_width,
            ));
        } else if tab.pane == state::Pane::Split {
            let rows = match tab.section {
                0 => tab.request.params.len(),
                2 => tab.request.headers.len(),
                _ => 4,
            };
            let warning = if missing.is_empty() { 0. } else { 28. };
            let room = pane_height - SPLITTER_HEIGHT;
            let cap = (room * 0.56).max(216.);
            let natural = match tab.section {
                0 | 2 => editor::grid_height(rows, cap - warning),
                1 => 244.,
                // Grow with the payload up to the automatic split limit.
                3 if tab.request.body_kind == model::Body::None && !tab.graphql => 230.,
                3 => 148. + 19. * tab.request.body.lines().take(40).count().max(6) as f32,
                _ => 287.,
            } + warning;
            let min = editor::grid_height(0, f32::MAX) + warning;
            // Leave enough space to read the response beneath both toolbars.
            let reserve = if tab.find && tab.viewer.filter {
                216.
            } else {
                170.
            };
            let max = (room - reserve).max(min);
            let split = if s.ws.split > 0. {
                s.ws.split
            } else {
                natural.min(cap)
            }
            .clamp(min, max);
            workspace = workspace
                .child(col().key("editor").h(split).min_h(0.).child(editor::editor(
                    s,
                    &missing,
                    &mut overlays,
                    split,
                    workspace_width,
                )))
                .child(pane_handle(false, split, min, max));
        }
        if tab.pane != state::Pane::Request {
            workspace = workspace.child(
                viewer::result(s, cx, &mut overlays, workspace_width, &missing).key(format!(
                    "result-{}-{}",
                    tab.id,
                    if tab.response.is_none() && matches!(tab.media, Some(viewer::Media::Events(_)))
                    {
                        "events"
                    } else if tab.running.is_some() {
                        "pending"
                    } else if !tab.error.is_empty() {
                        "error"
                    } else if tab.response.is_some() {
                        "completed"
                    } else {
                        "empty"
                    }
                )),
            );
        }
    }
    let mut root = col()
        .w_full()
        .h_full()
        .fill(rgb(CHROME))
        .child(navigation::toolbar(s, &mut overlays, cx, system_dark).key("toolbar"))
        .child(shell.child(workspace.key("workspace")));
    if let Some(panel) = dialogs::panel(s, &mut overlays) {
        root = root.child(
            col()
                .key("modal")
                .absolute(0., 0.)
                .w_full()
                .h_full()
                .center()
                .fill(rgb(SHADOW).alpha(0.62))
                .child(panel)
                .modal_tx(false, |s: &mut State, tx| {
                    if s.workspace_progress().is_none() {
                        tx.instant();
                        s.dismiss()
                    }
                }),
        );
    }
    if s.workspace_progress().is_none() && (!s.notice.is_empty() || !s.storage_error.is_empty()) {
        let err = !s.storage_error.is_empty();
        let msg = if err { &s.storage_error } else { &s.notice };
        let notice_x = if workspace_width < 700. {
            rail_width + 12.
        } else {
            w - workspace_width + 12.
        };
        let mut bar = line(10.)
            .key("notice")
            .pl(12.)
            .pr(5.)
            .h(36.)
            .radius(6.)
            .fill(rgb(if err { WARNING_BG } else { FIELD }))
            .border(1., rgb(if err { WARNING } else { OUTLINE }))
            .shadow(4., 16., rgb(SHADOW).alpha(0.16))
            .absolute(notice_x, h - 48.)
            .child(
                label(msg, 12., if err { WARNING } else { INK })
                    .max_w(w - notice_x - 158.)
                    .truncate()
                    .help(msg),
            );
        if err {
            bar = bar.child(dialogs::secondary("Retry", State::retry_storage));
        }
        if !err && s.notice_undo && organize::can_undo(s) {
            bar = bar.child(dialogs::secondary("Undo", organize::undo));
        }
        let dismiss = row()
            .size(26., 26.)
            .center()
            .radius(5.)
            .key("notice-dismiss")
            .hover_fill(rgb(HOVER))
            .help("Dismiss notification")
            .child(icon("x", 16., MUT));
        root = root.child(bar.child(dialogs::action(
            dismiss,
            "Dismiss notification",
            move |s, _| {
                if err {
                    s.storage_error.clear();
                } else {
                    s.notice.clear();
                }
            },
        )));
    }
    s.fields.finish_frame();
    // Anchored menus must paint and hit-test above the entire split view and dialogs.
    root.children(overlays)
}

fn keys(s: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if s.workspace_progress().is_some() || s.team_blocked() {
        return true;
    }
    if s.dialog == Dialog::Schema && matches!(ev.key, Key::Up | Key::Down | Key::Enter) {
        tx.instant();
        schema::navigate(s, ev.key.clone());
        return true;
    }
    if s.dialog == Dialog::Commands && matches!(ev.key, Key::Up | Key::Down | Key::Enter) {
        return dialogs::navigate(s, ev.key.clone(), tx);
    }
    if s.dialog != Dialog::None {
        return false;
    }
    if s.tree_menu.is_some()
        || s.tree_point.is_some()
        || s.fields.menu.is_some()
        || s.tab_menu.is_some()
    {
        return false;
    }
    if s.rename.is_some() && matches!(ev.key, Key::Escape | Key::Enter) {
        tx.instant();
        if ev.key == Key::Escape {
            s.rename = None;
            s.notice.clear();
        } else {
            s.finish_rename();
        }
        return true;
    }
    match ev.key {
        Key::Command('t') if ev.mods.shift => s.reopen(),
        Key::Command('e') => s.environments(),
        Key::Command('r') => s.run_collection(),
        Key::Command('b') => s.toggle_sidebar(),
        Key::Command('t') => {
            s.new_tab();
            tx.focus("url", true)
        }
        Key::Command('w') if s.runner_view => s.close_runner(),
        Key::Command('w') if s.active_config.is_some() => s.close_config(s.active_config.unwrap()),
        Key::Command('w') => s.close(s.active),
        Key::Command('s') if !s.runner_view => s.save(),
        Key::Command('l') if s.runner_view => return false,
        Key::Command('l') if s.grpc_active() => tx.focus("grpc-endpoint", true),
        Key::Command('l') if s.config().is_none() => {
            if s.tab().pane == state::Pane::Response {
                s.tab_mut().pane = state::Pane::Split;
            }
            tx.focus("url", true)
        }
        Key::Command('k') => {
            s.commands();
            tx.focus("command-query", true)
        }
        Key::Command('f') if s.config().is_none() && !s.grpc_active() && !s.runner_view => {
            s.find_response(tx)
        }
        Key::Command('q') => {
            if s.can_quit() {
                tx.quit()
            }
        }
        Key::Command('i') if ev.mods.shift => s.toggle_timings(),
        Key::Command('i') => s.import(),
        // The runner page has its own Run and Cancel; request keys do nothing there.
        Key::Enter if s.runner_view && (ev.mods.cmd || ev.mods.ctrl) => runner::start_run(s),
        Key::Escape if s.runner_view && s.runner.running => runner::cancel(s),
        _ if s.runner_view => return false,
        _ if s.config().is_some() => return false,
        Key::Command('j') if s.tab().graphql => schema::open(s),
        Key::Enter if ev.mods.cmd || ev.mods.ctrl => s.send(),
        Key::Escape if s.tab().grpc.as_ref().is_some_and(|g| g.running()) => {
            protocols::grpc::cancel(s)
        }
        Key::Escape if s.tab().find => {
            s.tab_mut().find = false;
            s.tab_mut().search.clear();
        }
        Key::Escape if s.tab().pane != state::Pane::Split => s.tab_mut().pane = state::Pane::Split,
        Key::Escape if s.tab().running.is_some() => s.send(),
        _ => return false,
    }
    tx.instant();
    true
}
fn main() {
    #[cfg(windows)]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--finish-update")) {
        state::updates::finish_windows_update();
        return;
    }
    let spec = AppSpec {
        fonts: rune_theme_opencode::FONTS,
        families: rune_theme_opencode::FAMILIES,
        min_size: Some((760., 540.)),
        setup: Some(State::setup),
        poll: Some(State::poll),
        ..AppSpec::without_init("Aether API Client", (1440., 900.), view)
    };
    let (choice, initialize) = storage::data_dir()
        .map(|dir| appearance::Appearance::load(&dir))
        .unwrap_or_default();
    let app = spec.with_init(move || State::start(choice, initialize));
    #[cfg(target_os = "macos")]
    // Keep antialiasing without the extra stroke thickness of macOS font smoothing.
    let app = app
        .titlebar(rune::Titlebar::new(navigation::TOOLBAR_HEIGHT))
        .font_smoothing(rune::FontSmoothing::Off);
    app.color_scheme(choice.native())
        .on_key_capture(keys)
        .on_close_request(|s, _| {
            if s.can_quit() {
                CloseResponse::Close
            } else {
                CloseResponse::Defer
            }
        })
        .on_quit_request(|s, _| {
            if s.can_quit() {
                rune::QuitResponse::Quit
            } else {
                rune::QuitResponse::Defer
            }
        })
        .run()
}
