//! Live navigation chrome: toolbar, rail, request tabs and the
//! collections/history sidebar. Fixture screens from the demo shell are
//! replaced by controls bound to `crate::State`.

use std::collections::BTreeSet;

use crate::state::{TreeItem, TreeMenu, display_name as name_of};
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
    let method = method.trim().to_ascii_uppercase();
    let method = if method.is_empty() {
        "GET"
    } else {
        method.as_str()
    };
    let color = method_color(method);
    mono(method, 11., color).font(TextStyle::new(11., 600.).mono().lh(13.).tracking(0.08))
}

fn method_of(request: &model::Request) -> String {
    let method = request.method.trim().to_ascii_uppercase();
    if method.is_empty() {
        "GET".to_string()
    } else {
        method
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

pub fn toolbar(s: &State, overlays: &mut Vec<El>, wide: bool, system_dark: bool) -> El {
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
    .help("Toggle sidebar  Ctrl+B")
    .on_press(|state: &mut State| state.toggle_sidebar());

    let search = pressable(
        line(8.)
            .key("command-search")
            .h(28.)
            .px(8.)
            .fill(rgb(NAV_SURFACE))
            .border(1., rgb(EDGE))
            .radius(5.)
            .hover_fill(rgb(HOVER))
            .children([
                icon("search", 14., MUT),
                caption(
                    if wide {
                        "Search requests and commands"
                    } else {
                        "Search"
                    },
                    13.,
                    500.,
                    SOFT,
                ),
                keycap("Ctrl+K"),
            ]),
        "Search commands",
    )
    .help("Search requests and commands  Ctrl+K")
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
    line(if wide { 9. } else { 6. })
        .h(TOOLBAR_HEIGHT)
        .px(10.)
        .child(icon("logo", 21., PRIMARY))
        .child(divider())
        .child(toggle)
        .child(workspace_menu(s, overlays, wide, system_dark))
        .child(spacer())
        .child(transfer(
            "Import",
            "import",
            "Import cURL, OpenAPI or Postman data  Ctrl+I",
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
        .child(settings.help("Settings"))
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
                "Environments  Ctrl+E",
                "rail-environments",
                |state: &mut State| state.environments(),
            ),
            el().size(18., 1.).my(4.).fill(rgb(EDGE)),
            rail_item(
                "play",
                s.runner_view,
                "Collection runner  Ctrl+R",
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

fn request_tab(index: usize, tab: &crate::state::Tab, current: bool) -> El {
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
    }];
    if running {
        children.push(dot(GOLD));
    }
    let title = caption(&name, 12., 500., if current { INK } else { MUT });
    children.push(title.max_w(180.).truncate_middle().help(&name));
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
    let mut strip: Vec<El> = s
        .tabs
        .iter()
        .enumerate()
        .map(|(index, tab)| {
            request_tab(
                index,
                tab,
                s.config().is_none() && !s.runner_view && index == s.active,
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
                    if s.tab_content_width != rect[2] {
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
        .scroll_bar_styled(
            ScrollBarStyle::native(rgb(FOCUS), rgb(MUT))
                .horizontal()
                .inside()
                .width(3.)
                .hover_width(5.)
                .always_visible(),
        );

    let overflow = s.tab_bar_width > 0. && s.tab_content_width > s.tab_bar_width - NEW_WIDTH;
    let arrow = |glyph, label, direction: f32| {
        pressable(
            row()
                .center()
                .size(26., 32.)
                .key(glyph)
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
    .help("New HTTP request  Ctrl+T")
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
    let name = s.workspace_name().to_owned();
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
    for w in &s.workspaces {
        let current = w.id == s.workspace_id();
        let title = if current {
            format!("✓  {}", w.name)
        } else {
            w.name.clone()
        };
        let id = w.id.clone();
        menu = menu.item(MenuItem::new(title).on_select_tx(move |s: &mut State, tx| {
            tx.instant();
            s.switch_workspace(&id);
        }));
    }
    menu = menu
        .separator()
        .item(
            MenuItem::new("New workspace…").on_select_tx(|s: &mut State, tx| {
                tx.instant();
                s.new_workspace();
            }),
        )
        .item(
            MenuItem::new("Rename workspace…").on_select_tx(|s: &mut State, tx| {
                tx.instant();
                s.rename_workspace();
            }),
        );
    if s.workspace_id() != storage::DEFAULT_WORKSPACE {
        menu = menu.item(
            MenuItem::new("Delete workspace…").on_select_tx(|s: &mut State, tx| {
                tx.instant();
                s.delete_workspace();
            }),
        );
    }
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
    .help(format!("Active environment: {env} · Manage with Ctrl+E"))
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
        if path.is_empty() {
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

fn folder_visible(s: &State, path: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    let prefix = format!("{path}/");
    if s.ws
        .folders
        .iter()
        .any(|p| (p == path || p.starts_with(&prefix)) && p.to_lowercase().contains(needle))
    {
        return true;
    }
    s.ws.requests.iter().any(|request| {
        matches_filter(request, needle)
            && (request.folder == path || request.folder.starts_with(&prefix))
    })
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

fn saved_row(s: &State, request: &model::Request, depth: usize, active_id: &str) -> El {
    let name = name_of(request);
    let chosen = !active_id.is_empty() && active_id == request.id;
    let id = request.id.clone();
    let target = TreeItem::Request(id.clone());
    let mut item = line(5.)
        .h(24.)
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
        row()
            .min_w(28.)
            .justify_end()
            .child(verb(&method).max_w(48.).truncate().help(&method)),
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

fn example_row(entry: &crate::responses::Entry, depth: usize) -> El {
    let path = entry.path.clone();
    let code = entry.status.split_whitespace().next().unwrap_or_default();
    let item = line(8.)
        .h(24.)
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

/// A saved request followed by its examples when they are expanded.
fn push_request(
    s: &State,
    request: &model::Request,
    depth: usize,
    active_id: &str,
    rows: &mut Vec<El>,
) {
    rows.push(saved_row(s, request, depth, active_id));
    if !s.examples_open.contains(&request.id) {
        return;
    }
    for entry in s.examples.get(&request.id).into_iter().flatten() {
        rows.push(example_row(entry, depth + 1));
    }
}

fn folder_row(s: &State, path: &str, depth: usize, open: bool) -> El {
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
        .h(24.)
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

fn append_folder(
    s: &State,
    folders: &[String],
    parent: &str,
    needle: &str,
    active_id: &str,
    rows: &mut Vec<El>,
) {
    for path in folders
        .iter()
        .filter(|path| parent_of(path) == parent && folder_visible(s, path, needle))
    {
        // Leave room for the verb, inline editor and actions even at the minimum width.
        let depth = path.matches('/').count().min(3);
        let open = !needle.is_empty() || !s.collapsed.contains(path);
        rows.push(folder_row(s, path, depth, open));
        if open {
            if let Some(field) = rename_field(s, &TreeItem::Folder(path.clone()), true) {
                rows.push(
                    line(6.)
                        .h(28.)
                        .pl(39. + TREE_STEP * depth as f32)
                        .pr(4.)
                        .key("creating-folder")
                        .child(icon("folder", 15., MUT))
                        .child(field),
                );
            }
            append_folder(s, folders, path, needle, active_id, rows);
            for request in &s.ws.requests {
                if request.folder == *path && matches_filter(request, needle) {
                    push_request(s, request, depth + 1, active_id, rows);
                }
            }
        }
    }
}

fn collections_tree(s: &State) -> El {
    let needle = s.filter.trim().to_lowercase();
    let folders = all_folders(s);
    let active_id: String = s
        .tabs
        .get(s.active)
        .filter(|_| s.config().is_none())
        .map_or_else(String::new, |tab| tab.request.id.clone());

    let mut rows: Vec<El> = Vec::new();
    for request in &s.ws.requests {
        if request.folder.is_empty() && matches_filter(request, &needle) {
            push_request(s, request, 0, &active_id, &mut rows);
        }
    }
    append_folder(s, &folders, "", &needle, &active_id, &mut rows);

    if rows.is_empty() {
        rows.push(if !needle.is_empty() {
            col().px(14.).pt(22.).gap(6.).children([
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
                            .child(keycap("Ctrl+S")),
                        "Save request",
                    )
                    .on_press(State::save),
                ),
        );
    }

    col().mx(5.).children(rows).child(el().h(5.))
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

    let mut rows: Vec<El> = Vec::new();
    for (index, entry) in s.ws.history.iter().enumerate() {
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
        rows.push(
            pressable(
                line(8.)
                    .h(36.)
                    .pl(10.)
                    .pr(9.)
                    .radius(5.)
                    .key(format!("history-{index}"))
                    .child(row().w(41.).justify_end().child(verb(&entry.method)))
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
            .on_press(move |state: &mut State| state.open_history(index)),
        );
    }

    col().mx(5.).pt(4.).children(rows).child(el().h(5.))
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

    // Memoize only the scrolling list while the divider moves. Keep its key
    // stable (memo supplies the root key), and keep building mounted text
    // fields so Fields::finish_frame doesn't drop their selection or undo.
    let key = if s.history { "history-list" } else { "tree" };
    let list = || {
        let viewport = col().grow(1.).min_h(0.).scroll(Default::default());
        if s.history {
            viewport.child(history_list(s))
        } else {
            viewport
                .on_secondary_press(tree_context(None))
                .child(collections_tree(s))
        }
    };
    let body = if s.resizing_editor && s.rename.is_none() {
        rune::memo(key, (width.to_bits(), &s.filter), list)
    } else {
        list().key(key)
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
