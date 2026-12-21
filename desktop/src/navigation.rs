//! Live navigation chrome: toolbar, rail, request tabs and the
//! collections/history sidebar. Fixture screens from the demo shell are
//! replaced by controls bound to `crate::State`.

use std::collections::BTreeSet;

use crate::state::collaboration::TeamFlags;
use crate::state::{SyncBadge, SyncTone, TreeItem, TreeMenu, display_name as name_of};
use rune::{TextStyle, Tx};
use rune_kit::{Menu, MenuItem, Placement, ScrollBar, ScrollBarStyle};

use crate::{State, ui::*};

pub const TOOLBAR_HEIGHT: f32 = 40.;
pub const TAB_HEIGHT: f32 = 36.;

/// Marks an element as a keyboard-focusable button with an accessible name.
fn pressable(control: El, label: impl Into<String>) -> El {
    control
        .role("button")
        .focus_ring(1., -1., rgb(PRIMARY))
        .focusable(true)
        .press_on_return()
        .label(label)
}

/// A small square icon-only button used inside rows and headings.
fn icon_button(
    glyph: &str,
    size: f32,
    color: Tone,
    label: impl Into<String>,
    key: impl Into<String>,
    action: impl Fn(&mut State) + 'static,
) -> El {
    pressable(
        row()
            .center()
            .size(24., 24.)
            .radius(5.)
            .hover_fill(rgb(HOVER))
            .key(key.into())
            .child(icon(glyph, size, color)),
        label,
    )
    .on_press(action)
}

pub(crate) fn verb(method: &str) -> El {
    let method = method.trim();
    let method = if method.is_empty() { "GET" } else { method };
    let color = method_color(method);
    mono(method, 11., color).font(
        TextStyle::new(11., ui_weight(600.))
            .mono()
            .lh(13.)
            .tracking(0.08),
    )
}

/// Width of the left-aligned method column in the tree and history lists, so
/// request names line up whatever the method.
const METHOD_WIDTH: f32 = 40.;

/// The tree's short form of a method, as Postman shows it; the full name
/// stays in the tooltip.
fn short_method(method: &str) -> &str {
    match method {
        "DELETE" => "DEL",
        "OPTIONS" => "OPT",
        other => other,
    }
}

fn method_of(request: &model::Request) -> String {
    let method = request.method.trim();
    if method.is_empty() {
        "GET".to_string()
    } else {
        method.to_owned()
    }
}

/// A named environment overrides the local workspace defaults.
fn environment(s: &State) -> (String, Tone) {
    match s.ws.environments.get(s.ws.selected) {
        Some(env) => {
            let name = env.name.trim();
            let display = if name.is_empty() {
                if s.ws.selected == 0 {
                    "Local"
                } else {
                    "Environment"
                }
            } else {
                name
            };
            let color = if s.production() {
                RED
            } else if s.ws.selected == 0 || display.eq_ignore_ascii_case("local") {
                GREEN
            } else {
                GOLD
            };
            (display.to_string(), color)
        }
        None => ("Local".to_string(), GREEN),
    }
}

fn sync_chip(badge: &SyncBadge, available: f32) -> El {
    let color = match badge.tone {
        SyncTone::Ok => GREEN,
        SyncTone::Busy => GOLD,
        SyncTone::Warn => WARNING,
    };
    pressable(
        line(5.)
            .h(24.)
            .px(6.)
            .radius(5.)
            .hover_fill(rgb(HOVER))
            .key("sync-status")
            .child(dot(color))
            .children((available >= 880.).then(|| caption(&badge.label, 12., 500., SOFT))),
        format!("Sync status: {}", badge.detail),
    )
    .help(&badge.detail)
    .on_press(|state: &mut State| state.show_connections())
}

pub fn toolbar(s: &State, overlays: &mut Vec<El>, cx: &rune::Cx<State>, system_dark: bool) -> El {
    let inset = cx.titlebar_inset();
    let available = cx.window_size().0 - inset;
    let wide = available >= 1120.;
    let toggle = pressable(
        row()
            .center()
            .size(24., 24.)
            .radius(5.)
            .key("sidebar-toggle")
            .hover_fill(rgb(HOVER))
            .child(icon(
                if s.sidebar_hidden.get() {
                    "right"
                } else {
                    "panel"
                },
                16.,
                INK,
            )),
        "Toggle sidebar",
    )
    .help(key_hint!("Toggle sidebar  ", "B"))
    .on_press(|state: &mut State| state.toggle_sidebar());

    let search_label = if wide {
        "Search requests and commands"
    } else {
        "Search"
    };
    let search = pressable(
        line(8.)
            .key("command-search")
            .h(28.)
            .px(8.)
            .fill(rgb(NAV_SURFACE))
            .border(1., rgb(EDGE))
            .radius(5.)
            .hover_fill(rgb(HOVER))
            .child(icon("search", 14., MUT))
            .children((available >= 720.).then(|| caption(search_label, 13., 500., SOFT)))
            .children((available >= 760.).then(|| keycap(key_hint!("K")))),
        "Search commands",
    )
    .help(key_hint!("Search requests and commands  ", "K"))
    .on_press(|state: &mut State| state.commands());

    let settings = icon_button(
        "settings",
        16.,
        MUT,
        "Settings",
        "settings",
        |state: &mut State| state.settings(),
    );

    let transfer = |name: &str, glyph: &str, help: &str, f: fn(&mut State)| {
        pressable(
            line(6.)
                .h(28.)
                .px(6.)
                .radius(5.)
                .hover_fill(rgb(HOVER))
                .child(icon(glyph, 15., MUT))
                .child(bold(name, 13., SOFT)),
            name,
        )
        .help(help)
        .on_press(f)
    };
    let bar = line(if wide { 9. } else { 6. });
    #[cfg(target_os = "macos")]
    let bar = bar.window_drag();
    let mut bar = bar
        .h(TOOLBAR_HEIGHT)
        .pl(inset + 10.)
        .pr(10.)
        .child(icon("logo", 21., PRIMARY).key("toolbar-logo"))
        .child(divider())
        .child(toggle)
        .child(workspace_menu(s, overlays, wide, system_dark));
    if let Some(badge) = s.sync_badge() {
        bar = bar.child(sync_chip(&badge, available));
        if badge.viewer && available >= 880. {
            bar = bar.child(
                line(4.)
                    .h(22.)
                    .px(7.)
                    .radius(5.)
                    .fill(rgb(WELL))
                    .border(1., rgb(EDGE))
                    .child(caption("Viewer", 11., 500., MUT))
                    .help("Read-only access — edit locally and send requests freely"),
            );
        }
        bar = bar.child(
            icon_button("refresh", 14., MUT, "Sync workspace", "sync-now", |s| {
                s.sync_active_now()
            })
            .help("Sync workspace now"),
        );
    }
    bar.child(spacer())
        .child(transfer(
            "Import",
            "import",
            key_hint!("Import cURL, OpenAPI or Postman data  ", "I"),
            State::import,
        ))
        .child(transfer(
            "Export",
            "code",
            "Export requests, collections or environments",
            |s| s.show(crate::Dialog::ExportPicker),
        ))
        .child(search)
        .child(divider())
        .child(environment_menu(s, overlays, wide))
        .child(if s.updater.restart.is_some() {
            settings
                .child(dot(GREEN).key("update-ready").absolute(17., 1.))
                .help("Restart to update")
        } else if s.updater.available() {
            settings
                .child(dot(GOLD).key("update-available").absolute(17., 1.))
                .help("New version available")
        } else {
            settings.help("Settings")
        })
}

fn rail_item(
    glyph: &str,
    active: bool,
    label: &str,
    key: &str,
    action: impl Fn(&mut State) + 'static,
) -> El {
    let color = if active { PRIMARY } else { MUT };
    let mut item = pressable(
        col()
            .center()
            .size(30., 32.)
            .radius(6.)
            .hover_fill(rgb(HOVER))
            .key(key)
            .child(icon(glyph, 18., color)),
        label,
    )
    .help(label)
    .on_press(action);
    if active {
        item = item.fill(rgb(ROW_SELECTED));
    }
    item
}

pub fn rail(s: &State) -> El {
    let hidden = s.sidebar_hidden.get();
    // Collections and History are the sidebar's two views; pressing the one
    // already shown hides the sidebar, as an activity bar does.
    let view = move |history: bool| {
        move |state: &mut State| {
            if state.history == history && !state.sidebar_hidden.get() {
                state.toggle_sidebar();
            } else {
                state.show_history(history);
            }
        }
    };
    col()
        .items_center()
        .pt(5.)
        .pb(5.)
        .gap(3.)
        .fill(rgb(CHROME))
        .border_sides([0., 1., 0., 0.], rgb(EDGE))
        .border_layout()
        .children([
            rail_item(
                "collection",
                !s.history && !hidden,
                "Collections",
                "rail-collections",
                view(false),
            ),
            rail_item(
                "history",
                s.history && !hidden,
                "History",
                "rail-history",
                view(true),
            ),
            rail_item(
                "sliders",
                false,
                key_hint!("Environments  ", "E"),
                "rail-environments",
                |state: &mut State| state.environments(),
            ),
            el().size(18., 1.).my(4.).fill(rgb(EDGE)),
            rail_item(
                "play",
                s.runner_view,
                key_hint!("Collection runner  ", "R"),
                "rail-runner",
                State::run_collection,
            ),
            rail_item(
                "bookmark",
                false,
                "Saved examples",
                "rail-examples",
                crate::responses::browse,
            ),
            spacer(),
            rail_item(
                "terminal",
                false,
                "Console",
                "rail-terminal",
                |state: &mut State| state.show(crate::Dialog::Console),
            ),
        ])
}

fn request_tab(
    s: &State,
    index: usize,
    tab: &crate::state::Tab,
    current: bool,
    reviewed: bool,
) -> El {
    let (name, method, running) = if let Some(grpc) = &tab.grpc {
        let kind = if grpc.is_socket() { "WS" } else { "gRPC" };
        (
            if tab.request.revision > 0 || tab.request.name != "Untitled" {
                tab.request.name.clone()
            } else {
                grpc.title()
            },
            kind.to_owned(),
            grpc.running(),
        )
    } else {
        (
            name_of(&tab.request),
            method_of(&tab.request),
            tab.running.is_some(),
        )
    };
    let mut children = vec![if tab.grpc.is_some() {
        mono(&method, 12., SOFT)
    } else {
        verb(&method)
            .max_w(80.)
            .truncate()
            .help_when_truncated(&method)
    }];
    if running {
        children.push(dot(GOLD));
    }
    let title = caption(&name, 12., 500., if current { INK } else { MUT });
    children.push(title.max_w(180.).truncate_middle().help(&name));
    if reviewed {
        children.push(label("Review", 11., WARNING));
    }
    if tab.outdated {
        children.push(label("Updated", 11., WARNING));
    }
    if !reviewed
        && !tab.outdated
        && let Some(status) = s.link().and_then(|l| l.queue.status(&tab.request.id))
    {
        children.push(label(status, 11., WARNING));
    }
    if tab.edited() {
        children.push(dot(GOLD).help("Unsaved changes"));
    }
    let close_label = format!("Close {name}");
    children.push(icon_button(
        "x",
        13.,
        MUT,
        close_label,
        format!("close-tab-{index}"),
        move |state: &mut State| state.close(index),
    ));

    let mut item = pressable(
        line(5.)
            .h_full()
            .pl(9.)
            .pr(5.)
            .key(format!("request-tab-{index}"))
            .border_sides([0., 1., 0., 0.], rgb(EDGE))
            .border_layout()
            .children(children),
        format!("{method} {name}"),
    )
    .on_press(move |state: &mut State| state.select(index))
    .on_middle_press(move |state: &mut State| state.close(index))
    .on_secondary_press({
        let id = tab.id;
        move |state: &mut State, point: rune::PointerPress, tx: &mut Tx| {
            tx.instant();
            state.tab_menu = Some((id, point));
        }
    });
    if current {
        item = item
            .fill(rgb(EDITOR))
            .pt(1.)
            .child(el().absolute(0., 0.).h(2.).w_full().fill(rgb(PRIMARY)));
    }
    crate::organize::tab(item, index)
}

pub fn tabs(s: &State, overlays: &mut Vec<El>) -> El {
    let flags = s.team_flags();
    let mut strip: Vec<El> = s
        .tabs
        .iter()
        .enumerate()
        .map(|(index, tab)| {
            request_tab(
                s,
                index,
                tab,
                s.config().is_none() && !s.runner_view && index == s.active,
                flags.request_flagged(&s.ws, &tab.request),
            )
        })
        .collect();
    for (index, config) in s.configs.iter().enumerate() {
        let current = !s.runner_view && s.active_config == Some(index);
        let name = last_segment(&config.path);
        let path = config.path.clone();
        let mut tab = line(5.)
            .h_full()
            .pl(9.)
            .pr(5.)
            .key(format!("config-tab-{index}"))
            .border_sides([0., 1., 0., 0.], rgb(EDGE))
            .border_layout()
            .child(icon(
                if config.path.contains('/') {
                    "folder"
                } else {
                    "collection"
                },
                15.,
                MUT,
            ))
            .child(
                bold(name, 13., if current { INK } else { MUT })
                    .max_w(160.)
                    .truncate()
                    .help(&path),
            )
            .children(
                config
                    .dirty(&s.ws)
                    .then(|| dot(GOLD).help("Unsaved changes")),
            )
            .child(icon_button(
                "x",
                13.,
                MUT,
                format!("Close {name}"),
                format!("close-config-{index}"),
                move |s| s.close_config(index),
            ));
        if current {
            tab = tab
                .fill(rgb(EDITOR))
                .child(el().absolute(0., 0.).h(2.).w_full().fill(rgb(PRIMARY)));
        }
        strip.push(
            pressable(tab, format!("Open {name}"))
                .on_press(move |s: &mut State| s.open_config_tab(&path))
                .on_middle_press(move |s: &mut State| s.close_config(index)),
        );
    }
    if s.runner_tab {
        let mut tab = line(5.)
            .h_full()
            .pl(9.)
            .pr(5.)
            .key("runner-tab")
            .border_sides([0., 1., 0., 0.], rgb(EDGE))
            .border_layout()
            .child(icon("play", 14., if s.runner.running { GOLD } else { MUT }))
            .child(bold("Runner", 13., if s.runner_view { INK } else { MUT }))
            .child(icon_button(
                "x",
                13.,
                MUT,
                "Close runner",
                "close-runner",
                State::close_runner,
            ));
        if s.runner_view {
            tab = tab
                .fill(rgb(EDITOR))
                .child(el().absolute(0., 0.).h(2.).w_full().fill(rgb(PRIMARY)));
        }
        strip.push(
            pressable(tab, "Open collection runner")
                .on_press(|s: &mut State| s.runner_view = true)
                .on_middle_press(State::close_runner),
        );
    }
    tab_menu(s, overlays);

    // Keep the protocol menu reachable even when tabs overflow.
    const NEW_WIDTH: f32 = 92.;
    let offset = s.tab_offset.clone();
    let scroller = row()
        .key("request-tabs")
        .on_scroll_offset(move |pos| offset.set(pos.offset[0]))
        .grow(1.)
        .min_w(0.)
        .h_full()
        .scroll_x()
        .scroll_x_wheel(true)
        .child(
            line(0.)
                .h_full()
                .on_layout_tx(|s: &mut State, rect, tx| {
                    if s.tab_content_width == rect[2] {
                        // Horizontal scrolling changes position, not overflow.
                        tx.live_only();
                    } else {
                        s.tab_content_width = rect[2];
                        let active = if s.runner_view {
                            "runner-tab".to_owned()
                        } else if let Some(index) = s.active_config {
                            format!("config-tab-{index}")
                        } else {
                            format!("request-tab-{}", s.active)
                        };
                        tx.scroll_into_view(active);
                    }
                })
                .children(strip),
        )
        // Tabs cut by the strip's edges fade out instead of leaving a stray
        // close button against the arrows, and the thin bar only shows while
        // scrolling or hovering so it never sits over the tab labels.
        .scroll_edge_fade(24.)
        .scroll_margin(24.)
        .scroll_bar_styled(
            ScrollBarStyle::native(rgb(FOCUS), rgb(MUT))
                .horizontal()
                .inside()
                .width(3.)
                .hover_width(5.),
        );

    let overflow = s.tab_bar_width > 0. && s.tab_content_width > s.tab_bar_width - NEW_WIDTH;
    let arrow = |glyph, label, direction: f32| {
        pressable(
            row()
                .center()
                .size(26., TAB_HEIGHT - 1.)
                .key(glyph)
                // Divide the arrows from the scrolling tabs beside them.
                .border_sides(
                    if direction < 0. {
                        [0., 1., 0., 0.]
                    } else {
                        [0., 0., 0., 1.]
                    },
                    rgb(EDGE),
                )
                .border_layout()
                .hover_fill(rgb(HOVER))
                .child(icon(glyph, 16., INK)),
            label,
        )
        .on_press(move |s: &mut State, tx: &mut Tx| {
            let step = ((s.tab_bar_width - NEW_WIDTH - 52.) * 0.75).max(1.);
            tx.scroll_to_x(
                "request-tabs",
                (s.tab_offset.get() + direction * step).max(0.),
            );
        })
    };
    line(0.)
        .on_layout(|s: &mut State, rect| s.tab_bar_width = rect[2])
        .h(TAB_HEIGHT)
        .fill(rgb(NAV_SURFACE))
        .border_sides([0., 0., 1., 0.], rgb(EDGE))
        .children(overflow.then(|| arrow("previous", "Scroll tabs left", -1.)))
        .child(scroller)
        .children(overflow.then(|| arrow("next", "Scroll tabs right", 1.)))
        .child(new_menu(s, overlays).w(NEW_WIDTH))
}

/// Right-click actions for a request tab: close it, the others, those to its
/// right, or all of them. Unsaved tabs are still asked about one by one.
fn tab_menu(s: &State, overlays: &mut Vec<El>) {
    let Some((id, point)) = s.tab_menu else {
        return;
    };
    let Some(index) = s.tabs.iter().position(|t| t.id == id) else {
        return;
    };
    let ids = |keep: &dyn Fn(usize) -> bool| -> Vec<u64> {
        s.tabs
            .iter()
            .enumerate()
            .filter(|(i, _)| keep(*i))
            .map(|(_, t)| t.id)
            .collect()
    };
    let others = ids(&|i| i != index);
    let right = ids(&|i| i > index);
    let all = ids(&|_| true);
    let close = |s: &mut State, tx: &mut Tx| {
        tx.instant();
        s.tab_menu = None;
    };
    let mut menu = Menu::new("tab-actions")
        .open(true)
        .at(point.x, point.y)
        .min_width(178.)
        .padding(4.)
        .placement(Placement::BottomEnd)
        .gutter(3.)
        .modal_secondary_repost(true)
        .modal_wheel_outside(true)
        .on_close_tx(close)
        .item(
            MenuItem::new("Close tab").on_select_tx(move |s: &mut State, tx| {
                close(s, tx);
                if let Some(i) = s.tabs.iter().position(|t| t.id == id) {
                    s.close(i);
                }
            }),
        );
    if !others.is_empty() {
        menu = menu.item(MenuItem::new("Close other tabs").on_select_tx(
            move |s: &mut State, tx| {
                close(s, tx);
                s.close_tabs(others.clone(), Some(id));
            },
        ));
    }
    if !right.is_empty() {
        menu = menu.item(MenuItem::new("Close tabs to the right").on_select_tx(
            move |s: &mut State, tx| {
                close(s, tx);
                s.close_tabs(right.clone(), Some(id));
            },
        ));
    }
    menu.separator()
        .item(
            MenuItem::new("Close all tabs").on_select_tx(move |s: &mut State, tx| {
                close(s, tx);
                s.close_tabs(all.clone(), None);
            }),
        )
        .build_overlay(crate::ui::neutral_kit(), overlays);
}

/// "+" opens an HTTP tab at once; the chevron beside it offers the other
/// protocols, which used to crowd the title bar.
fn new_menu(s: &State, overlays: &mut Vec<El>) -> El {
    let open = s.fields.menu == Some("new-tab-menu");
    let plus = pressable(
        line(4.)
            .h(26.)
            .px(6.)
            .radius(5.)
            .hover_fill(rgb(HOVER))
            .key("new-tab")
            .child(icon("plus", 16., PRIMARY))
            .child(bold("New", 13., PRIMARY)),
        "New request",
    )
    .help(key_hint!("New HTTP request  ", "T"))
    .on_press(|state: &mut State| state.new_tab());
    let chevron = pressable(
        row()
            .center()
            .size(18., 26.)
            .radius(6.)
            .hover_fill(rgb(HOVER))
            .key("new-tab-kind")
            .child(icon("down", 12., DIM)),
        "New request of another kind",
    )
    .help("New HTTP, GraphQL, gRPC or WebSocket request")
    .on_press(move |s: &mut State, tx: &mut Tx| {
        tx.instant();
        s.fields.menu = (!open).then_some("new-tab-menu");
    });
    let item = |title: &str, perform: fn(&mut State)| {
        MenuItem::new(title).on_select_tx(move |s: &mut State, tx| {
            tx.instant();
            s.fields.menu = None;
            perform(s);
        })
    };
    let chevron = Menu::new("new-tab-menu")
        .trigger(chevron)
        .open(open)
        .placement(Placement::BottomStart)
        .min_width(200.)
        .gutter(4.)
        .padding(4.)
        .on_close_tx(|s: &mut State, tx| {
            tx.instant();
            s.fields.menu = None;
        })
        .item(item("HTTP request", State::new_tab))
        .item(item("GraphQL request", crate::editor::new_graphql))
        .item(item("gRPC request", crate::protocols::open))
        .item(item("WebSocket", crate::protocols::open_socket))
        .separator()
        .item(item("Local example", State::local_example))
        .build(crate::ui::neutral_kit(), overlays);
    line(0.).justify_center().child(plus).child(chevron)
}

/// The open workspace's name; the menu switches, creates, renames and
/// deletes workspaces.
fn workspace_menu(s: &State, overlays: &mut Vec<El>, wide: bool, system_dark: bool) -> El {
    use crate::appearance::Appearance;
    let name = s
        .team_label(s.workspace_id())
        .unwrap_or_else(|| s.workspace_name().to_owned());
    let open = s.fields.menu == Some("workspaces");
    let selector = pressable(
        line(6.)
            .h(24.)
            .px(6.)
            .ml(-4.)
            .radius(5.)
            .key("workspace-menu")
            .hover_fill(rgb(HOVER))
            .children([
                caption(&name, 13., 500., INK)
                    .max_w(if wide { 185. } else { 126. })
                    .truncate()
                    .help(&name),
                icon("down", 13., MUT),
            ]),
        format!("Workspace: {name}"),
    )
    .help("Switch workspace or change appearance")
    .on_press(move |s: &mut State, tx: &mut Tx| {
        tx.instant();
        s.fields.menu = (!open).then_some("workspaces");
    });
    let mut menu = Menu::new("workspaces")
        .trigger(selector)
        .open(open)
        .placement(Placement::BottomStart)
        .min_width(220.)
        .gutter(4.)
        .padding(4.)
        .on_close_tx(|s: &mut State, tx| {
            tx.instant();
            s.fields.menu = None;
        });
    let mut group = String::new();
    for (origin, mut title, id) in s.workspace_rows() {
        if group != origin {
            let label = origin
                .strip_prefix("https://")
                .or_else(|| origin.strip_prefix("http://"))
                .unwrap_or(&origin);
            menu = menu.separator().group_label(label);
            group = origin;
        }
        if id == s.workspace_id() {
            title.insert_str(0, "✓  ");
        }
        menu = menu.item(MenuItem::new(title).on_select_tx(move |s: &mut State, tx| {
            tx.instant();
            if id == s.workspace_id() && s.link().is_some_and(|l| l.queue.conflict_count() > 0) {
                s.show_connections();
            } else {
                s.open_workspace_row(&id);
            }
        }));
    }
    menu =
        menu.separator().item(
            MenuItem::new("New workspace…").on_select_tx(|s: &mut State, tx| {
                tx.instant();
                s.new_workspace();
            }),
        );
    if !s.is_linked() {
        menu = menu.item(
            MenuItem::new("Rename workspace…").on_select_tx(|s: &mut State, tx| {
                tx.instant();
                s.rename_workspace();
            }),
        );
        if s.workspace_id() != storage::DEFAULT_WORKSPACE {
            menu = menu.item(MenuItem::new("Delete workspace…").on_select_tx(
                |s: &mut State, tx| {
                    tx.instant();
                    s.delete_workspace();
                },
            ));
        }
    }
    menu = menu
        .item(
            MenuItem::new("Connect server…").on_select_tx(|s: &mut State, tx| {
                tx.instant();
                s.add_workspace();
            }),
        )
        .item(
            MenuItem::new("Connections…").on_select_tx(|s: &mut State, tx| {
                tx.instant();
                s.show_connections();
            }),
        );
    if !s.account_rows().is_empty() {
        menu = menu
            .item(
                MenuItem::new("New shared collection…").on_select_tx(|s: &mut State, tx| {
                    tx.instant();
                    s.open_create_collection_dialog(None);
                }),
            )
            .item(
                MenuItem::new("Change server password…").on_select_tx(|s: &mut State, tx| {
                    tx.instant();
                    s.change_server_password();
                }),
            );
    }
    if s.link().is_some_and(|link| link.is_admin) {
        menu = menu.item(
            MenuItem::new("Collection access…").on_select_tx(|s: &mut State, tx| {
                tx.instant();
                s.open_access_for_active();
            }),
        );
    }
    menu = menu.item(
        MenuItem::new("Change history…").on_select_tx(|s: &mut State, tx| {
            tx.instant();
            s.show_changes();
        }),
    );
    menu = menu.separator().group_label("Appearance");
    for (choice, title) in Appearance::CHOICES {
        let title = match choice {
            Appearance::System if system_dark => "System (Dark)",
            Appearance::System => "System (Light)",
            _ => title,
        };
        menu = menu.item(
            MenuItem::new(title)
                .checked(choice == s.appearance)
                .on_select_tx(move |s: &mut State, tx| s.set_appearance(choice, tx)),
        );
    }
    menu.build(crate::ui::neutral_kit(), overlays)
}

fn environment_menu(s: &State, overlays: &mut Vec<El>, wide: bool) -> El {
    let (env, color) = environment(s);
    let open = s.fields.menu == Some("quick-env");
    let selector = pressable(
        line(8.)
            .h(28.)
            .px(8.)
            .radius(5.)
            .fill(rgb(color).alpha(0.08))
            .border(1., rgb(color).alpha(0.32))
            .key("environment-menu")
            .children(wide.then(|| label("Environment", 12., MUT)))
            .hover_fill(rgb(HOVER))
            .children([
                dot(color),
                bold(&env, 13., color)
                    .max_w(if wide { 120. } else { 106. })
                    .truncate(),
                icon("down", 13., MUT),
            ]),
        format!("Environment: {env}"),
    )
    .help(format!(
        "Active environment: {env} · Manage with {}",
        key_hint!("E")
    ))
    .on_press(move |s: &mut State, tx: &mut Tx| {
        tx.instant();
        s.fields.menu = (!open).then_some("quick-env");
    });
    let mut menu = Menu::new("quick-env")
        .trigger(selector)
        .open(open)
        .placement(Placement::BottomEnd)
        .min_width(192.)
        .gutter(4.)
        .padding(4.)
        .on_close_tx(|s: &mut State, tx| {
            tx.instant();
            s.fields.menu = None;
        });
    for (i, env) in s.ws.environments.iter().enumerate() {
        let title = if i == s.ws.selected {
            format!("✓  {}", env.name)
        } else {
            env.name.clone()
        };
        menu = menu.item(MenuItem::new(title).on_select_tx(move |s: &mut State, tx| {
            tx.instant();
            s.fields.menu = None;
            s.ws.selected = i;
            s.persist();
        }));
    }
    menu.separator()
        .item(
            MenuItem::new("Export Postman environment…").on_select_tx(|s: &mut State, tx| {
                tx.instant();
                s.export_environment();
            }),
        )
        .item(
            MenuItem::new("Manage environments…").on_select_tx(|s: &mut State, tx| {
                tx.instant();
                s.environments();
            }),
        )
        .build(crate::ui::neutral_kit(), overlays)
}

fn matches_filter(request: &model::Request, needle: &str) -> bool {
    needle.is_empty()
        || request.name.to_lowercase().contains(needle)
        || request.search_endpoint().to_lowercase().contains(needle)
        || request.folder.to_lowercase().contains(needle)
        || request.method.to_lowercase().contains(needle)
}

/// Every folder path in the workspace, including slash prefixes implied by
/// saved requests, sorted for a stable tree.
pub(crate) fn all_folders(s: &State) -> Vec<String> {
    fn add_with_prefixes(set: &mut BTreeSet<String>, path: &str) {
        let path = path.trim_matches('/');
        if path.is_empty() || set.contains(path) {
            return;
        }
        let mut prefix = String::new();
        for segment in path.split('/') {
            if segment.is_empty() {
                continue;
            }
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(segment);
            set.insert(prefix.clone());
        }
    }

    let mut set = BTreeSet::new();
    for folder in &s.ws.folders {
        add_with_prefixes(&mut set, folder);
    }
    for request in &s.ws.requests {
        add_with_prefixes(&mut set, &request.folder);
    }
    set.into_iter().collect()
}

fn parent_of(path: &str) -> &str {
    match path.rfind('/') {
        Some(pos) => &path[..pos],
        None => "",
    }
}

fn last_segment(path: &str) -> &str {
    match path.rfind('/') {
        Some(pos) => &path[pos + 1..],
        None => path,
    }
}

fn menu_key(item: &TreeItem) -> String {
    match item {
        TreeItem::Request(id) => format!("actions-request-{id}"),
        TreeItem::Folder(path) => format!("actions-folder-{path}"),
    }
}

// Rune supplies window coordinates even when a row is inside the scrolled tree.
// Only the tree background has no target. Leave inline editors to text handling.
fn tree_context(target: Option<TreeMenu>) -> impl Fn(&mut State, rune::PointerPress, &mut Tx) {
    move |s, point, tx| {
        if target.is_none() && s.rename.is_some() {
            return;
        }
        tx.instant();
        s.tree_menu = target.clone();
        s.tree_point = Some(point);
    }
}

fn close_tree_menu(s: &mut State, tx: &mut Tx) {
    tx.instant();
    s.tree_menu = None;
    s.tree_point = None;
}

/// Keep row menus visible, with stronger contrast on hover and selection.
fn dots(s: &State, item: TreeItem, name: &str, shown: bool) -> El {
    let open = matches!(&s.tree_menu, Some(TreeMenu::Item(target)) if target == &item);
    let mut button = row()
        .center()
        .size(24., 24.)
        .radius(5.)
        .hover_fill(rgb(HOVER))
        .child(icon("dots", 14., if open { INK } else { MUT }));
    if !open && !shown {
        button = button.group_opacity(0.72, 1.);
    }
    let trigger =
        pressable(button, format!("Actions for {name}")).help(format!("Actions for {name}"));
    Menu::new(menu_key(&item))
        .open(open)
        .trigger(trigger.on_press(move |s: &mut State, tx: &mut Tx| {
            tx.instant();
            s.tree_point = None;
            s.tree_menu = (!open).then(|| TreeMenu::Item(item.clone()));
        }))
        .build_trigger(crate::ui::neutral_kit())
}

pub fn menu(s: &State, overlays: &mut Vec<El>) {
    let key = match &s.tree_menu {
        Some(TreeMenu::Item(target)) => menu_key(target),
        Some(TreeMenu::Example { .. }) => "actions-example".to_owned(),
        None if s.tree_point.is_some() => "actions-tree".to_owned(),
        None => return,
    };
    let mut menu = Menu::new(key)
        .open(true)
        .min_width(166.)
        .padding(4.)
        .placement(Placement::BottomEnd)
        .gutter(3.)
        .modal_secondary_repost(true)
        .modal_wheel_outside(true)
        .on_close_tx(close_tree_menu);
    if let Some(point) = s.tree_point {
        menu = menu.at(point.x, point.y);
    }
    let Some(target) = &s.tree_menu else {
        menu.focus_return("sidebar-collections")
            .item(
                MenuItem::new("New collection").on_select_tx(|s: &mut State, tx| {
                    close_tree_menu(s, tx);
                    s.folder("");
                }),
            )
            .item(MenuItem::new("Import…").on_select_tx(|s: &mut State, tx| {
                close_tree_menu(s, tx);
                s.import();
            }))
            .build_overlay(crate::ui::neutral_kit(), overlays);
        return;
    };
    let target = match target {
        TreeMenu::Item(item) => item,
        TreeMenu::Example { path, name } => {
            let path = path.clone();
            let name = name.clone();
            menu.item(MenuItem::new("Delete example…").danger(true).on_select_tx(
                move |s: &mut State, tx| {
                    close_tree_menu(s, tx);
                    crate::responses::ask_delete_example(s, &path, &name);
                },
            ))
            .build_overlay(crate::ui::neutral_kit(), overlays);
            return;
        }
    };
    let action = |name: &str, perform: fn(&mut State, &TreeItem)| {
        let item = target.clone();
        MenuItem::new(name).on_select_tx(move |s: &mut State, tx| {
            close_tree_menu(s, tx);
            perform(s, &item);
        })
    };
    if matches!(target, TreeItem::Folder(_)) {
        menu = menu
            .item(action("New request", |s, target| {
                if let TreeItem::Folder(path) = target {
                    s.new_request_in(path)
                }
            }))
            .item(action("New folder", |s, target| {
                s.begin_rename(target.clone(), true)
            }))
            .item(action("Authorization", |s, target| {
                if let TreeItem::Folder(path) = target {
                    s.edit_folder_auth(path)
                }
            }))
            .separator();
    }
    menu = menu
        .item(action("Export…", |s, target| match target {
            TreeItem::Folder(path) => s.export_collection(path),
            TreeItem::Request(id) => {
                s.open(id);
                if s.tab().request.id == *id {
                    s.export_postman_request();
                }
            }
        }))
        .item(action("Rename", |s, target| {
            s.begin_rename(target.clone(), false)
        }))
        .item(action("Duplicate", State::duplicate))
        .item(action("Move…", |s, target| match target {
            TreeItem::Folder(path) => s.folder(path),
            TreeItem::Request(id) => s.manage(id),
        }));
    if matches!(target, TreeItem::Request(_)) {
        menu = menu.item(action("Versions…", |s, target| {
            if let TreeItem::Request(id) = target {
                s.show_versions(id);
            }
        }));
    }
    menu.separator()
        .item(
            action("Move to Trash…", |s, target| {
                match target {
                    TreeItem::Folder(path) => s.folder(path),
                    TreeItem::Request(id) => s.manage(id),
                }
                s.ask_delete();
            })
            .danger(true),
        )
        .build_overlay(crate::ui::neutral_kit(), overlays);
}

fn rename_field(s: &State, item: &TreeItem, creating: bool) -> Option<El> {
    let edit = s
        .rename
        .as_ref()
        .filter(|r| !r.in_title && r.item == *item && r.creating == creating)?;
    Some(rename_input(s, &edit.name))
}

pub(crate) fn rename_input(s: &State, name: &str) -> El {
    let input = crate::fields::input(s, "tree-rename", name, "Name", |s, name| {
        if let Some(r) = &mut s.rename {
            r.name = name;
        }
    })
    .select_all_on_focus(true)
    .on_focus_change(|s: &mut State, focused: bool, tx: &mut Tx| {
        if !focused {
            tx.instant();
            s.finish_rename();
        }
    });
    line(0.)
        .h(24.)
        .grow(1.)
        .min_w(0.)
        .px(5.)
        .fill(rgb(EDITOR))
        .radius(4.)
        .border(1., rgb(PRIMARY))
        .child(input)
}

// The disclosure control belongs to the row's depth, independent of the
// method length or whether its siblings have examples.
const TREE_STEP: f32 = 12.;
const TOGGLE_WIDTH: f32 = 20.;

fn tree_indent(depth: usize) -> f32 {
    1. + TREE_STEP * depth as f32
}

fn tree_toggle(open: bool, label: String) -> El {
    pressable(
        row()
            .center()
            .size(TOGGLE_WIDTH, 24.)
            .radius(4.)
            .hover_fill(rgb(HOVER))
            .child(icon(if open { "down" } else { "next" }, 13., MUT)),
        label,
    )
}

fn tree_height(s: &State) -> f32 {
    if s.ws.preferences.roomy { 30. } else { 24. }
}

fn saved_row(
    s: &State,
    request: &model::Request,
    depth: usize,
    active_id: &str,
    reviewed: bool,
) -> El {
    let name = name_of(request);
    let chosen = !active_id.is_empty() && active_id == request.id;
    let id = request.id.clone();
    let target = TreeItem::Request(id.clone());
    let mut item = line(5.)
        .h(tree_height(s))
        .pl(tree_indent(depth))
        .pr(2.)
        .radius(5.)
        .key(format!("saved-request-{id}"));
    let disclosure = if s.examples.get(&id).is_some_and(|e| !e.is_empty()) {
        let open = s.examples_open.contains(&id);
        let toggle = id.clone();
        tree_toggle(
            open,
            format!("{} examples for {name}", if open { "Hide" } else { "Show" }),
        )
        .key(format!("examples-toggle-{id}"))
        .on_press(move |s: &mut State, tx: &mut Tx| {
            tx.instant();
            if !s.examples_open.insert(toggle.clone()) {
                s.examples_open.remove(&toggle);
            }
        })
    } else {
        el().w(TOGGLE_WIDTH)
    };
    let method = method_of(request);
    item = item.child(disclosure).child(
        row().w(METHOD_WIDTH).child(
            verb(short_method(&method))
                .max_w(METHOD_WIDTH)
                .truncate()
                .help(&method),
        ),
    );
    if let Some(field) = rename_field(s, &target, false) {
        return item.child(field);
    }
    let title = if chosen {
        caption(&name, 12., 600., INK)
    } else {
        label(&name, 12., SOFT)
    };
    item = item
        .child(title.grow(1.).min_w(0.).truncate().help(&name))
        .children(reviewed.then(|| label("Review", 11., WARNING)))
        .children(
            s.link()
                .and_then(|l| l.queue.status(&id))
                .map(|status| label(status, 11., WARNING)),
        )
        .child(dots(s, target.clone(), &name, chosen))
        .hover_group();
    if chosen {
        item = item.fill(rgb(ROW_SELECTED));
    } else {
        item = item.hover_fill(rgb(HOVER));
    }
    if s.selection.active && s.selection.ids.contains(&id) {
        item = item.fill(rgb(SUCCESS_BG)).child(icon("check", 14., GREEN));
    }
    pressable(item, format!("Open {name}"))
        .drag_payload(target.clone())
        .on_secondary_press(tree_context(Some(TreeMenu::Item(target))))
        .on_press(move |state: &mut State| {
            if state.selection.active {
                crate::organize::toggle_item(state, &id)
            } else {
                state.open(&id)
            }
        })
}

fn example_row(s: &State, entry: &crate::responses::Entry, depth: usize) -> El {
    let path = entry.path.clone();
    let code = entry.status.split_whitespace().next().unwrap_or_default();
    let item = line(8.)
        .h(tree_height(s))
        .pl(tree_indent(depth) + TOGGLE_WIDTH)
        .pr(8.)
        .radius(5.)
        .key(format!("example-row-{}", path.display()))
        .hover_fill(rgb(HOVER))
        .child(row().w(38.).justify_end().child(icon("bookmark", 13., MUT)))
        .child(
            label(&entry.name, 12., DIM)
                .grow(1.)
                .min_w(0.)
                .truncate()
                .help(&entry.name),
        )
        .children((!code.is_empty()).then(|| mono(code, 11., status_color(code))));
    pressable(item, format!("Open example {}", entry.name))
        .on_secondary_press(tree_context(Some(TreeMenu::Example {
            path: path.clone(),
            name: entry.name.clone(),
        })))
        .on_press(move |s: &mut State, tx: &mut Tx| {
            tx.instant();
            crate::responses::open_example(s, &path);
        })
}

fn folder_row(s: &State, path: &str, depth: usize, open: bool, reviewed: bool) -> El {
    let name = last_segment(path);
    let root = depth == 0;
    let glyph = if root {
        "collection"
    } else if open {
        "folder-open"
    } else {
        "folder"
    };
    let title = if root {
        caption(name, 12., 530., INK)
    } else {
        label(name, 12., SOFT)
    };
    let target = TreeItem::Folder(path.to_string());
    let toggle_path = path.to_string();
    let row_el = line(6.)
        .h(tree_height(s))
        .pl(tree_indent(depth))
        .pr(4.)
        .key(format!("folder-{path}"))
        .child(
            tree_toggle(
                open,
                format!("{} {name}", if open { "Collapse" } else { "Expand" }),
            )
            .mr(-3.)
            .on_press(move |s: &mut State, tx: &mut Tx| {
                tx.instant();
                if !s.collapsed.insert(toggle_path.clone()) {
                    s.collapsed.remove(&toggle_path);
                }
            }),
        )
        .child(icon(
            glyph,
            if root { 16. } else { 15. },
            if root { PRIMARY } else { FOLDER },
        ));
    if let Some(field) = rename_field(s, &target, false) {
        return row_el.child(field);
    }
    let row_el = row_el
        .child(
            title
                .grow(1.)
                .min_w(0.)
                .truncate()
                .help(format!("{path}  ·  Click to open settings")),
        )
        .children(reviewed.then(|| label("Review", 11., WARNING)))
        .child(dots(
            s,
            target.clone(),
            name,
            s.config().is_some_and(|c| c.path == path),
        ))
        .hover_group();
    let path = path.to_owned();
    let row_el = if s.config().is_some_and(|c| c.path == path) {
        row_el.fill(rgb(ROW_SELECTED))
    } else {
        row_el.hover_fill(rgb(HOVER))
    };
    crate::organize::folder(
        s,
        pressable(row_el.radius(5.), format!("Open settings for {name}")),
        &path,
    )
    .on_secondary_press(tree_context(Some(TreeMenu::Item(target))))
    .on_press(move |s: &mut State, tx: &mut Tx| {
        tx.instant();
        s.open_config_tab(&path);
        tx.scroll_into_view(format!("config-tab-{}", s.active_config.unwrap()));
    })
}

// Keep the ordering index small. The display names, controls and handlers are
// built only for rows near the viewport. Handlers still capture persistent IDs.
enum TreeRow {
    Folder {
        path: String,
        open: bool,
    },
    Creating {
        depth: usize,
    },
    Request {
        index: usize,
        depth: usize,
    },
    Example {
        request: usize,
        index: usize,
        depth: usize,
    },
}

impl TreeRow {
    fn key(&self, s: &State) -> String {
        match self {
            Self::Folder { path, .. } => format!("folder-{path}"),
            Self::Creating { .. } => "creating-folder".into(),
            Self::Request { index, .. } => format!("saved-request-{}", s.ws.requests[*index].id),
            Self::Example { request, index, .. } => {
                let entry = &s.examples[&s.ws.requests[*request].id][*index];
                format!("example-row-{}", entry.path.display())
            }
        }
    }

    fn build(&self, s: &State, team: &TeamFlags) -> El {
        match self {
            Self::Folder { path, open } => {
                let reviewed = team.folder_flagged(&s.ws, path);
                folder_row(s, path, path.matches('/').count().min(3), *open, reviewed)
            }
            Self::Creating { depth } => {
                let Some(edit) = s.rename.as_ref() else {
                    return el();
                };
                line(6.)
                    .h(28.)
                    .pl(39. + TREE_STEP * *depth as f32)
                    .pr(4.)
                    .child(icon("folder", 15., MUT))
                    .child(rename_input(s, &edit.name))
            }
            Self::Request { index, depth } => {
                let active_id = if s.config().is_none() && !s.runner_view {
                    s.tab().request.id.as_str()
                } else {
                    ""
                };
                let request = &s.ws.requests[*index];
                let reviewed = team.request_flagged(&s.ws, request);
                saved_row(s, request, *depth, active_id, reviewed)
            }
            Self::Example {
                request,
                index,
                depth,
            } => {
                let entry = &s.examples[&s.ws.requests[*request].id][*index];
                example_row(s, entry, *depth)
            }
        }
    }
}

fn tree_rows(s: &State, needle: &str) -> Vec<TreeRow> {
    #[derive(Default)]
    struct Group<'a> {
        children: Vec<&'a str>,
        requests: Vec<usize>,
    }
    let folders = all_folders(s);
    let mut groups = std::collections::HashMap::<&str, Group>::new();
    for (index, request) in s.ws.requests.iter().enumerate() {
        if matches_filter(request, needle) {
            groups
                .entry(&request.folder)
                .or_default()
                .requests
                .push(index);
        }
    }
    // Descendants precede parents here. One matching request or empty folder
    // reveals its entire ancestry without searching all requests at each level.
    for path in folders.iter().rev() {
        if needle.is_empty()
            || groups.contains_key(path.as_str())
            || path.to_lowercase().contains(needle)
        {
            groups
                .entry(parent_of(path))
                .or_default()
                .children
                .push(path);
        }
    }
    let mut rows = Vec::new();
    enum Visit<'a> {
        Folder(&'a str),
        Requests(&'a str, usize),
    }
    let mut stack = Vec::new();
    if let Some(root) = groups.get("") {
        stack.extend(root.children.iter().copied().map(Visit::Folder));
        stack.push(Visit::Requests("", 0));
    }
    while let Some(visit) = stack.pop() {
        match visit {
            Visit::Folder(path) => {
                let open = !needle.is_empty() || !s.collapsed.contains(path);
                rows.push(TreeRow::Folder {
                    path: path.into(),
                    open,
                });
                if !open {
                    continue;
                }
                let depth = path.matches('/').count().min(3);
                if s.rename.as_ref().is_some_and(|r| {
                    r.creating && matches!(&r.item, TreeItem::Folder(p) if p == path)
                }) {
                    rows.push(TreeRow::Creating { depth });
                }
                if let Some(group) = groups.get(path) {
                    stack.push(Visit::Requests(path, depth + 1));
                    stack.extend(group.children.iter().copied().map(Visit::Folder));
                }
            }
            Visit::Requests(path, depth) => {
                for &index in &groups[path].requests {
                    rows.push(TreeRow::Request { index, depth });
                    let id = &s.ws.requests[index].id;
                    if s.examples_open.contains(id)
                        && let Some(entries) = s.examples.get(id)
                    {
                        rows.extend((0..entries.len()).map(|i| TreeRow::Example {
                            request: index,
                            index: i,
                            depth: depth + 1,
                        }));
                    }
                }
            }
        }
    }
    rows
}

fn collections_tree(s: &State) -> El {
    let needle = s.filter.trim().to_lowercase();
    let items = tree_rows(s, &needle);
    let mut rows = Vec::new();
    if !items.is_empty() {
        let dark = neutral_kit().dark;
        let team = s.team_flags();
        let items = std::rc::Rc::new(items);
        let keys = items.clone();
        rows.push(
            col()
                .key("collection-rows")
                .w_full()
                .growth(Default::default())
                .virtual_rows(
                    items.len(),
                    tree_height(s),
                    move |s: &State, i| keys[i].key(s).into(),
                    move |s: &State, i| with_appearance(dark, || items[i].build(s, &team)),
                )
                // Fixed-height rows need only one extra screen on each side.
                .virtual_overscan(1., 0.65),
        );
    }
    if rows.is_empty() {
        rows.push(if !needle.is_empty() {
            col()
                .key("no-matching-requests")
                .px(14.)
                .pt(22.)
                .gap(6.)
                .children([
                    caption("No requests match", 13., 550., INK),
                    label(&s.filter, 12., MUT),
                    pressable(button("Clear filter", Some("x")), "Clear filter")
                        .on_press(|state: &mut State| state.filter.clear())
                        .mt(6.),
                ])
        } else {
            pressable(
                button("New collection", Some("collection")),
                "New collection",
            )
            .key("empty-collection-action")
            .mt(8.)
            .mx(5.)
            .on_press(|state: &mut State| state.folder(""))
        });
    }
    if s.ws.requests.is_empty()
        && needle.is_empty()
        && s.rename.is_none()
        && s.config().is_none()
        && !s.runner_view
    {
        rows.push(
            col()
                .key("no-saved-requests")
                .mx(7.)
                .mt(14.)
                .pt(14.)
                .gap(6.)
                .border_sides([1., 0., 0., 0.], rgb(EDGE))
                .child(bold("No saved requests", 13., SOFT))
                .child(label("Save a request to keep it here.", 12., MUT).wrap_anywhere())
                .child(
                    pressable(
                        line(6.)
                            .h(30.)
                            .px(7.)
                            .radius(5.)
                            .hover_fill(rgb(HOVER))
                            .child(icon("save", 14., PRIMARY))
                            .child(bold("Save request", 12., PRIMARY))
                            .child(spacer())
                            .child(keycap(key_hint!("S"))),
                        "Save request",
                    )
                    .on_press(State::save),
                ),
        );
    }

    // Leave room under the last row so it clears the window's rounded corner.
    col().mx(5.).children(rows).child(el().h(16.))
}

fn status_color(status: &str) -> Tone {
    let status = status.trim();
    if let Some(first) = status.chars().next()
        && first.is_ascii_digit()
    {
        return match first {
            '2' => GREEN,
            '4' | '5' => RED,
            _ => MUT,
        };
    }
    let lower = status.to_lowercase();
    if lower.contains("fail")
        || lower.contains("error")
        || lower.contains("timed")
        || lower.contains("cancel")
    {
        RED
    } else {
        MUT
    }
}

fn format_elapsed(elapsed_ms: u64) -> String {
    fmt_ms(elapsed_ms)
}

fn format_bytes(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024. * 1024.))
    }
}

/// History timestamps are epoch seconds (or milliseconds); anything else is
/// a monotonic reading and is left unlabelled rather than misreported.
fn format_clock(time: u64) -> Option<String> {
    chrono::DateTime::from_timestamp(time.try_into().ok()?, 0).map(|instant| {
        instant
            .with_timezone(&chrono::Local)
            .format("%H:%M")
            .to_string()
    })
}

fn history_list(s: &State) -> El {
    if s.ws.history.is_empty() {
        return col().items_center().px(14.).pt(24.).gap(6.).children([
            icon("history", 22., DIM),
            caption("No history yet", 13., 550., INK),
            label("Requests you send will appear here.", 12., MUT),
        ]);
    }

    let dark = neutral_kit().dark;
    col()
        .mx(5.)
        .pt(4.)
        .child(
            col()
                .key("history-rows")
                .w_full()
                .growth(Default::default())
                .virtual_rows(
                    s.ws.history.len(),
                    36.,
                    |_: &State, i| format!("history-{i}").into(),
                    move |s: &State, i| with_appearance(dark, || history_row(s, i)),
                )
                .virtual_overscan(1., 0.65),
        )
        // Match the tree: leave room under the last row for the window corner.
        .child(el().h(16.))
}

fn history_row(s: &State, index: usize) -> El {
    let Some(entry) = s.ws.history.get(index) else {
        return el();
    };
    let name = s.history_name(index);

    let mut meta = match format_clock(entry.time) {
        Some(clock) => format!("{clock} · "),
        None => String::new(),
    };
    meta.push_str(&format!(
        "{} · {}",
        format_elapsed(entry.elapsed_ms),
        format_bytes(entry.bytes)
    ));

    let color = status_color(&entry.status);
    let status = entry.status.clone();
    let label_text = format!("{name}, {status}");
    pressable(
        line(8.)
            .h(36.)
            .pl(10.)
            .pr(9.)
            .radius(5.)
            .key(format!("history-{index}"))
            .child(
                row().w(METHOD_WIDTH).child(
                    verb(short_method(entry.method.trim()))
                        .max_w(METHOD_WIDTH)
                        .truncate()
                        .help(&entry.method),
                ),
            )
            .child(
                col()
                    .grow(1.)
                    .min_w(0.)
                    .justify_center()
                    .gap(1.)
                    .child(label(&name, 13., SOFT))
                    .child(caption(&meta, 11., 450., DIM)),
            )
            .child(caption(&status, 12., 500., color)),
        label_text,
    )
    .on_press(move |state: &mut State| state.open_history(index))
}

fn filter_row(s: &State) -> El {
    let trailing = if s.filter.is_empty() {
        icon_button(
            "select",
            15.,
            if s.selection.active { GREEN } else { MUT },
            "Select requests",
            "multi-select",
            crate::organize::toggle,
        )
        .help("Select multiple requests to move")
    } else {
        icon_button(
            "x",
            12.,
            MUT,
            "Clear filter",
            "clear-filter",
            |state: &mut State| state.filter.clear(),
        )
    };
    line(8.)
        .h(27.)
        .mt(8.)
        .mx(8.)
        .mb(6.)
        .px(10.)
        .radius(6.)
        .border(1., rgb(OUTLINE))
        .fill(rgb(WELL))
        .children([
            icon("search", 14., DIM),
            row().grow(1.).min_w(0.).child(crate::fields::input(
                s,
                "filter",
                &s.filter,
                "Filter requests",
                |state: &mut State, value: String| {
                    state.filter = value;
                },
            )),
            trailing,
        ])
}

pub fn sidebar(s: &State) -> El {
    let width = if s.ws.sidebar >= 120. {
        s.ws.sidebar
    } else {
        212.
    };
    // The rail switches between Collections and History, so the sidebar
    // shows one title with that view's actions instead of a second set of tabs.
    let title = bold(if s.history { "History" } else { "Collections" }, 14., INK)
        .key(if s.history {
            "sidebar-history"
        } else {
            "sidebar-collections"
        })
        .focusable(true);

    let heading_actions = if s.history {
        if s.ws.history.is_empty() {
            line(12.).grow(1.)
        } else {
            line(12.).grow(1.).justify_end().child(
                pressable(
                    row()
                        .center()
                        .h(22.)
                        .px(7.)
                        .radius(5.)
                        .hover_fill(rgb(HOVER))
                        .key("clear-history")
                        .child(caption("Clear", 12., 500., MUT)),
                    "Clear history",
                )
                .on_press(|state: &mut State| state.clear_history()),
            )
        }
    } else {
        line(2.).grow(1.).justify_end().children([icon_button(
            "plus",
            17.,
            MUT,
            "New collection",
            "new-collection",
            |state: &mut State| state.folder(""),
        )
        .help("New collection")])
    };

    let heading = line(8.)
        .h(TAB_HEIGHT)
        .pl(12.)
        .pr(7.)
        .border_sides([0., 0., 1., 0.], rgb(EDGE))
        .children([title, heading_actions]);

    // Rebuild the lightweight row index even during a resize. Background
    // completions can replace the example list or insert history at any time.
    // Rows fade at the top and bottom instead of being cut hard against the
    // window edge, and revealed rows stop clear of the fade.
    let viewport = col()
        .grow(1.)
        .min_h(0.)
        .scroll(Default::default())
        .scroll_edge_fade(20.)
        .scroll_margin(20.);
    let body = if s.history {
        viewport.key("history-list").child(history_list(s))
    } else {
        viewport
            .key("tree")
            .on_secondary_press(tree_context(None))
            .child(collections_tree(s))
    };

    let mut sidebar = col()
        .w(width)
        .fill(rgb(NAV_SURFACE))
        .border_sides([0., 1., 0., 0.], rgb(EDGE))
        .border_layout()
        .child(heading);
    if !s.history {
        sidebar = sidebar.child(filter_row(s));
        if s.selection.active {
            sidebar = sidebar.child(
                line(6.)
                    .px(8.)
                    .h(30.)
                    .child(
                        label(
                            &format!("{} selected · Drag to move", s.selection.ids.len()),
                            12.,
                            SOFT,
                        )
                        .truncate(),
                    )
                    .child(spacer())
                    .child(icon_button(
                        "x",
                        14.,
                        MUT,
                        "Stop selecting",
                        "end-multi",
                        crate::organize::toggle,
                    )),
            );
        }
    }
    sidebar.child(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_labels_use_the_platform_modifier_and_tabs_keep_method_case() {
        let mut state = State::default();
        state.new_tab();
        state.tab_mut().request.method = "Custom-Method".into();
        let mut rt = rune::Runtime::new(state, crate::view, (1440., 900.), rune::Env::default());
        rt.frame(1. / 60.);
        let search = if cfg!(target_os = "macos") {
            "Cmd+K"
        } else {
            "Ctrl+K"
        };
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.text.as_deref() == Some(search))
        );
        assert_eq!(
            rt.find_all_by_role("button", "Custom-Method Untitled")
                .len(),
            1
        );
    }

    #[test]
    fn large_tree_mounts_a_window_and_keeps_row_actions_bound_to_the_right_request() {
        let mut state = State::default();
        state.new_tab();
        state.ws.folders = vec!["API".into(), "Empty".into()];
        state.ws.requests = (0..1000)
            .map(|i| model::Request {
                id: format!("item-{i}"),
                name: format!("List {i:03}"),
                revision: 1,
                folder: format!("API/Group {:02}", i / 10),
                ..Default::default()
            })
            .collect();
        let mut rt =
            rune::Runtime::new(state, crate::view, (1100., 640.), rune::Env::new(true, 1.));
        rt.set_system_reduced_motion(true);
        rt.frame(1. / 60.);
        let mounted = rt
            .elements()
            .iter()
            .filter(|e| {
                e.key
                    .as_deref()
                    .is_some_and(|k| k.starts_with("saved-request-"))
            })
            .count();
        assert!((1..60).contains(&mounted), "{mounted} requests mounted");
        for i in [500, 990, 45, 160] {
            let key = format!("saved-request-item-{i}");
            rt.update(|_, tx| tx.scroll_center_in_instant("tree", &key));
            rt.frame(1. / 60.);
            assert!(
                rt.elements().iter().any(|e| {
                    e.key.as_deref() == Some(key.as_str()) && (80.0..616.0).contains(&e.rect[1])
                }),
                "Row {i} is outside the viewport"
            );
        }
        rt.update(|_, tx| tx.scroll_to_bottom_instant("tree"));
        rt.click("saved-request-item-999");
        assert_eq!(rt.state.tab().request.id, "item-999");
        rt.update(|s, _| {
            s.filter = "LiSt 001".into();
            s.collapsed.insert("API".into());
            s.ws.preferences.roomy = true;
        });
        rt.frame(1. / 60.);
        assert_eq!(
            rt.find_all_by_role("button", "Open settings for API").len(),
            1
        );
        assert!(
            rt.find_all_by_role("button", "Open settings for Empty")
                .is_empty()
        );
        rt.click("saved-request-item-1");
        assert_eq!(rt.state.tab().request.id, "item-1");
        rt.update(|s, _| s.filter.clear());
        rt.frame(1. / 60.);
        assert!(rt.find_all_by_role("button", "Open List 001").is_empty());
        rt.click_by_role("button", "Expand API");
        rt.click("multi-select");
        rt.click("saved-request-item-3");
        assert!(rt.state.selection.ids.contains("item-3"));
        assert_eq!(rt.state.tab().request.id, "item-1");
    }

    #[test]
    fn creating_a_child_from_filtered_results_keeps_the_editor_in_view() {
        let mut state = State::default();
        state.new_tab();
        state.ws.folders = (0..1000).map(|i| format!("Work{i:04}")).collect();
        state.filter = "Work0999".into();
        let mut rt = rune::Runtime::new(state, crate::view, (1100., 640.), rune::Env::default());
        rt.set_system_reduced_motion(true);
        rt.frame(1. / 60.);
        rt.update(|s, tx| {
            s.begin_rename(TreeItem::Folder("Work0999".into()), true);
            s.poll(0., tx);
        });
        rt.frame(1. / 60.);
        assert!(rt.elements().iter().any(|e| {
            e.key.as_deref() == Some("tree-rename")
                && e.focused
                && (80.0..620.0).contains(&e.rect[1])
        }));
        rt.paste("Nested");
        rt.frame(1. / 60.);
        assert_eq!(rt.state.rename.as_ref().unwrap().name, "Nested");
        rt.update(|s, _| s.finish_rename());
        assert!(
            rt.state
                .ws
                .folders
                .iter()
                .any(|path| path == "Work0999/Nested")
        );
    }

    #[test]
    fn toolbar_clears_window_controls_and_reclaims_full_screen_space() {
        for width in [760., 800., 840., 1440.] {
            let mut state = State::default();
            state.new_tab();
            state.ws.environments[1].name = "Long environment name".into();
            let mut rt =
                rune::Runtime::new(state, crate::view, (width, 540.), rune::Env::new(true, 2.));
            for &font in rune_theme_opencode::FONTS {
                rt.add_font(font);
            }
            let (sans, mono) = rune_theme_opencode::FAMILIES;
            rt.set_font_families(sans, mono);
            rt.set_system_reduced_motion(true);
            for inset in [rune::Chrome::DEFAULT.titlebar_inset(), 0., 80.] {
                rt.set_titlebar_inset(inset);
                rt.frame(1. / 60.);
                let elements = rt.elements();
                let rect = |key: &str| {
                    elements
                        .iter()
                        .find(|e| e.key.as_deref() == Some(key))
                        .unwrap()
                        .rect
                };
                let [logo, _, size, _] = rect("toolbar-logo");
                assert_eq!(logo, inset + 10.);
                assert!(rect("sidebar-toggle")[0] >= logo + size);
                let [settings, _, size, _] = rect("settings");
                assert!(
                    settings + size <= width - 10.,
                    "{settings} + {size} at {width}"
                );
            }
        }
    }
}
