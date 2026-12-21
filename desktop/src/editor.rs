//! Request editor and shared authorization controls for request and folder drafts.
use crate::{State, fields, ui::*};
use model::{Auth, Body, METHODS, Part, Request, Row};
use rune::{TextHighlight, TextStyle};
use rune_kit::{Placement, Select, SelectAppearance};

mod json;
mod variables;

const PARAMS: usize = 0;
const AUTH: usize = 1;
const HEADERS: usize = 2;
const BODY: usize = 3;

fn click(control: El, label: &str, action: impl Fn(&mut State) + 'static) -> El {
    control
        .focus_ring(1., -1., rgb(PRIMARY))
        .role("button")
        .label(label)
        .focusable(true)
        .press_on_return()
        .on_press(move |s: &mut State, tx: &mut rune::Tx| {
            tx.instant();
            action(s);
        })
}

fn breadcrumb(s: &State, narrow: bool, overlays: &mut Vec<El>) -> El {
    let request = &s.tab().request;
    let mut path = line(8.)
        .grow(1.)
        .min_w(0.)
        .clip_soft(0.)
        .child(icon("collection", 16., MUT));
    if !narrow && !request.folder.is_empty() {
        path = path
            .child({
                let folder = request.folder.clone();
                let crumb = label(&folder.replace('/', "  /  "), 13., MUT)
                    .max_w_frac(0.55)
                    .truncate_middle();
                if s.ws.folders.iter().any(|p| p == &folder)
                    || s.ws.requests.iter().any(|r| r.folder == folder)
                {
                    click(crumb, "Open folder settings", move |s| {
                        s.open_config(&folder)
                    })
                } else {
                    crumb
                }
            })
            .child(label("/", 13., DIM));
    }
    let title = match &s.rename {
        Some(edit)
            if edit.in_title
                && matches!(&edit.item, crate::state::TreeItem::Request(id) if id == &request.id) =>
        {
            crate::navigation::rename_input(s, &edit.name).key("request-title-editor")
        }
        _ => bold(&crate::state::display_name(request), 13., INK)
            .truncate()
            .key("request-title")
            .help("Double-click to rename")
            .on_double_press(State::rename_title),
    };
    path = path.child(title);
    if request.revision == 0 && s.tab().dirty {
        // The crumb above is only where Save will put it by default.
        path = path.child(
            caption("Unsaved", 12., 500., GOLD)
                .key("request-unsaved")
                .help(key_hint!(
                    "This request has not been saved yet. Press ",
                    "S",
                    " to choose a name and collection."
                )),
        );
    } else if s.tab().dirty {
        path = path.child(dot(GOLD).key("request-dirty").help("Unsaved changes"));
    }
    let open = s.fields.menu == Some("request-actions");
    let more = rune_kit::Menu::new("request-actions")
        .placement(Placement::BottomEnd)
        .open(open)
        .trigger(click(
            row()
                .center()
                .size(26., 26.)
                .radius(5.)
                .hover_fill(rgb(HOVER))
                .key("request-more")
                .help("Rename, export or download")
                .child(icon("dots", 16., MUT)),
            "More request actions",
            move |s| s.fields.menu = (!open).then_some("request-actions"),
        ))
        .on_close_tx(|s: &mut State, tx| {
            tx.instant();
            s.fields.menu = None;
        })
        .item(
            rune_kit::MenuItem::new("Rename").on_select_tx(|s: &mut State, tx| {
                tx.instant();
                s.fields.menu = None;
                s.rename_title();
            }),
        )
        .item(
            rune_kit::MenuItem::new("Export request…").on_select_tx(|s: &mut State, tx| {
                tx.instant();
                s.fields.menu = None;
                s.export_postman_request();
            }),
        )
        .item(
            rune_kit::MenuItem::new("Send and download…").on_select_tx(|s: &mut State, tx| {
                tx.instant();
                s.fields.menu = None;
                s.download();
            }),
        )
        .separator()
        .item(
            rune_kit::MenuItem::new("Import cURL or collection…").on_select_tx(
                |s: &mut State, tx| {
                    tx.instant();
                    s.fields.menu = None;
                    s.import();
                },
            ),
        )
        .build(crate::ui::neutral_kit(), overlays);
    let export = click(
        line(5.)
            .px(5.)
            .h(26.)
            .radius(5.)
            .hover_fill(rgb(HOVER))
            .key("export-request")
            .child(icon("code", 16., MUT))
            .children((!narrow).then(|| bold("Export", 13., SOFT)))
            .help("Export as cURL or Postman"),
        "Export request",
        |s| s.export_postman_request(),
    );
    let save = if s.is_viewer() {
        line(4.)
            .h(26.)
            .px(8.)
            .radius(5.)
            .fill(rgb(WELL))
            .border(1., rgb(EDGE))
            .key("viewer-readonly")
            .child(caption("Read-only", 12., 500., MUT))
            .help("Viewer access — edit locally and send requests freely")
    } else {
        click(
            button("Save", (!narrow).then_some("save"))
                .key("save")
                .help(if s.is_linked() {
                    key_hint!("Save and sync  ", "S")
                } else {
                    key_hint!("Save request  ", "S")
                })
                .hover_fill(rgb(RAISED)),
            "Save request",
            |s| s.save(),
        )
    };
    let maximized = s.tab().pane == crate::state::Pane::Request;
    let expand_label = if maximized {
        "Restore split view  Esc"
    } else {
        "Expand request editor"
    };
    let expand = click(
        line(5.)
            .h(26.)
            .px(6.)
            .radius(5.)
            .hover_fill(rgb(HOVER))
            .key("expand-request")
            .help(expand_label)
            .child(icon("expand", 15., MUT))
            .children(
                (!narrow || maximized)
                    .then(|| bold(if maximized { "Restore" } else { "Expand" }, 13., SOFT)),
            ),
        expand_label,
        move |s| {
            s.tab_mut().pane = if maximized {
                crate::state::Pane::Split
            } else {
                crate::state::Pane::Request
            };
        },
    );
    let reload = s.tab().outdated.then(|| {
        click(
            line(4.)
                .h(26.)
                .px(8.)
                .radius(5.)
                .fill(rgb(WELL))
                .border(1., rgb(WARNING))
                .key("reload-latest")
                .child(label("Reload latest", 12., WARNING))
                .help("Pull the latest version from the server"),
            "Reload latest",
            |s| s.reload_latest(),
        )
    });
    let mut controls = vec![path, expand];
    if let Some(reload) = reload {
        controls.push(reload);
    }
    controls.extend([save, export, more]);
    line(if narrow { 6. } else { 10. })
        .h(34.)
        .children(controls)
}

fn action(s: &State, blocked: bool, overlays: &mut Vec<El>) -> El {
    const ACTION_HEIGHT: f32 = URL_HEIGHT - 2.;
    let running = s.tab().running.is_some();
    let control = line(10.)
        .size(95., ACTION_HEIGHT)
        .radius(7.)
        .justify_center()
        .key("send");
    if running {
        let cancel = control
            .fill(rgb(RAISED))
            .border(1., rgb(OUTLINE))
            .hover_fill(rgb(HOVER))
            .child(el().size(10., 10.).radius(2.).fill(rgb(RED)))
            .child(caption("Cancel", 13., 600., INK));
        return click(cancel, "Cancel request", |s| s.send());
    }
    let (bg, fg) = if blocked {
        (RAISED, DIM)
    } else {
        (PRIMARY, ON_PRIMARY)
    };
    let send = line(6.)
        .w(68.)
        .h_full()
        .justify_center()
        .child(icon("arrow", 16., fg))
        .child(caption("Send", 13., 600., fg));
    let more = row()
        .size(26., ACTION_HEIGHT)
        .help("Send options and collection runner")
        .center()
        .child(icon("down", 14., fg));
    let split = line(0.)
        .h(ACTION_HEIGHT)
        .radius(5.)
        .clip_rounded(5.)
        .fill(rgb(bg));
    let divider = el().size(1., 16.).fill(rgb(fg).alpha(0.45));
    if blocked {
        return split
            .child(send)
            .child(divider)
            .child(more)
            .disabled(true)
            .help("Set missing variables first");
    }
    let open = s.fields.menu == Some("send-actions");
    let more = rune_kit::Menu::new("send-actions")
        .placement(Placement::BottomEnd)
        .open(open)
        .trigger(click(more, "Send options", move |s| {
            s.fields.menu = (!open).then_some("send-actions")
        }))
        .on_close_tx(|s: &mut State, tx| {
            tx.instant();
            s.fields.menu = None;
        })
        .item(
            rune_kit::MenuItem::new("Send and download…").on_select_tx(|s: &mut State, tx| {
                tx.instant();
                s.fields.menu = None;
                s.download();
            }),
        )
        .item(
            rune_kit::MenuItem::new("Open collection runner").on_select_tx(|s: &mut State, tx| {
                tx.instant();
                s.fields.menu = None;
                s.run_collection();
            }),
        )
        .build(crate::ui::neutral_kit(), overlays);
    split
        .hover_fill(rgb(PRIMARY_HOVER))
        .child(
            click(
                send.help(key_hint!("Send request  ", "Enter")),
                "Send request",
                State::send,
            )
            .focus_ring(2., -2., rgb(ON_PRIMARY)),
        )
        .child(divider)
        .child(more)
}

fn picker(s: &State, key: &'static str, options: &[&str], current: &str) -> Select {
    let open = s.fields.menu == Some(key);
    Select::new(key, options)
        .current(Some(current))
        .open(open)
        .placement(Placement::BottomStart)
        .on_toggle(move |s: &mut State| s.fields.menu = (!open).then_some(key))
        .on_close(|s: &mut State| s.fields.menu = None)
}

fn method(s: &State, overlays: &mut Vec<El>) -> El {
    let method = &s.tab().request.method;
    let mut kit = crate::ui::neutral_kit().clone();
    kit.ty.ui_medium = TextStyle::new(12., ui_weight(600.));
    kit.c.text_base = rgb(method_color(method));
    // Keep a custom verb in the list so the closed trigger can show it.
    let mut options: Vec<&str> = METHODS.to_vec();
    if !METHODS.contains(&method.as_str()) {
        options.push(method.as_str());
    }
    options.push("Custom…");
    // The stock Select shares one text color across all rows.
    if s.fields.menu == Some("method") {
        let hover = kit.c.hover;
        let surface = col().w(143.).max_h(300.).radius(7.).fill(kit.c.layer_01);
        rune_kit::headless::Select::new("method")
            .options(options.iter().map(|&v| rune_kit::SelectOption::new(v, v)))
            .key_options_by_index(true)
            .current(Some(method))
            .label("HTTP method")
            .open(true)
            .placement(Placement::BottomStart)
            .gap(2.)
            .surface(kit.elevate(surface, &kit.elevation.floating))
            .rows_container(col().key("rows").padding(4.).gap(2.).items_stretch())
            .render_option(move |opt| {
                let item = line(8.)
                    .h(28.)
                    .pl(12.)
                    .pr(6.)
                    .radius(5.)
                    .child(
                        label(opt.label, 13., method_color(opt.label))
                            .shrink()
                            .truncate()
                            .a11y_hidden(),
                    )
                    .child(spacer())
                    .children(opt.selected.then(|| icon("check", 14., MUT).a11y_hidden()));
                if opt.highlighted {
                    item.fill(hover)
                } else {
                    item.focus_highlight(hover)
                }
            })
            .on_close(|s: &mut State| s.fields.menu = None)
            .on_choose(|s: &mut State, value, _| {
                s.fields.menu = None;
                if value == "Custom…" {
                    s.custom_method();
                } else if s.tab().request.method != value {
                    s.edit(|r| r.method = value.to_owned());
                }
            })
            .build_overlay_with(overlays, |rows| {
                col()
                    .key("scroll")
                    .w_full()
                    .shrink()
                    .min_h(0.)
                    .scroll(rune::ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(rows)
            });
    }
    picker(s, "method", &options, method)
        .label("HTTP method")
        .build_trigger(&kit)
        .h(URL_HEIGHT - 2.)
        .pl(9.)
        .pr(8.)
        .gap(8.)
        .border_sides([0., 1., 0., 0.], rgb(OUTLINE))
}

fn references(value: &str) -> impl Iterator<Item = (std::ops::Range<usize>, &str)> {
    let mut tail = value;
    std::iter::from_fn(move || {
        let (_, start) = tail.split_once("{{")?;
        let (name, rest) = start.split_once("}}")?;
        let range = value.len() - start.len() - 2..value.len() - rest.len();
        tail = rest;
        Some((range, name.trim()))
    })
}

fn has_missing_reference(value: &str, missing: &[String]) -> bool {
    !missing.is_empty() && references(value).any(|(_, name)| missing.iter().any(|m| m == name))
}

fn highlights(value: &str, missing: &[String]) -> Vec<TextHighlight> {
    reference_highlights([(0, value)], missing)
}

fn reference_highlights<'a>(
    parts: impl IntoIterator<Item = (usize, &'a str)>,
    missing: &[String],
) -> Vec<TextHighlight> {
    parts
        .into_iter()
        .flat_map(|(start, part)| {
            references(part).map(move |(r, name)| (start + r.start..start + r.end, name))
        })
        .map(|(range, name)| {
            let (bg, fg) = if missing.iter().any(|m| m == name) {
                (WARNING_BG, WARNING)
            } else {
                (VAR_BG, VAR)
            };
            TextHighlight::new(range, rgb(bg)).color(rgb(fg)).pad(2.)
        })
        .collect()
}

fn url(s: &State, missing: &[String], overlays: &mut Vec<El>, compact: bool) -> El {
    let value = &s.tab().request.url;
    let required = s.tab().url_required && value.trim().is_empty();
    let url = fields::input(
        s,
        "url",
        value,
        if required {
            "Enter an HTTP or HTTPS URL"
        } else if compact {
            "URL or cURL"
        } else {
            "Enter a URL or paste a cURL command"
        },
        |s, v| {
            s.edit(|r| update_url(r, v));
            s.fields.url_choice = Some(0);
        },
    )
    .font(TextStyle::new(13., ui_weight(450.)).lh(fields::LINE_HEIGHT))
    .autofocus()
    .select_all_on_focus(true)
    .text_highlights(highlights(value, missing))
    .on_focus_change(|s: &mut State, focused: bool, _: &mut rune::Tx| {
        if !focused {
            s.fields.url_choice = None;
        }
    })
    .on_input_paste(|s: &mut State, content, _| {
        let text = content.text().trim();
        if matches!(text.split_whitespace().next(), Some("curl" | "curl.exe")) {
            s.import_text(text.to_owned());
            return true;
        }
        let tab = s.tab().id;
        if (text.starts_with("http://") || text.starts_with("https://") || text.starts_with("{{"))
            && !text.contains(['\r', '\n'])
            && s.fields.replace_selection(tab, "url", text)
        {
            s.edit(|r| r.set_url(text.to_owned()));
            return true;
        }
        false
    })
    .on_submit(|s: &mut State, _| s.send());
    variables::dropdown(s, overlays);
    let field = line(10.)
        .on_key_preview(variables::key)
        .grow(1.)
        .min_w(0.)
        .h(URL_HEIGHT)
        .pr(8.)
        .radius(5.)
        .fill(rgb(if required { WARNING_BG } else { FIELD }))
        .border(1., rgb(if required { WARNING_EDGE } else { FIELD_EDGE }))
        .border_layout()
        .focus_within_ring(2., -1., rgb(if required { WARNING } else { PRIMARY }))
        .child(method(s, overlays))
        .children(required.then(|| {
            icon("warn", 16., WARNING)
                .key("url-warning")
                .help("Enter an HTTP or HTTPS URL")
        }))
        .child(url);
    line(10.)
        .child(field)
        .child(action(s, !missing.is_empty(), overlays))
}

fn sections(s: &State, missing: &[String], compact: bool) -> El {
    let t = s.tab();
    let r = &t.request;
    let count = |rows: &[Row]| {
        let n = rows.iter().filter(|r| r.enabled).count();
        (n > 0).then(|| badge(&n.to_string()))
    };
    let (scheme, key, value) = if r.auth == Auth::Inherit {
        s.ws.inherited_auth(&r.folder)
            .map_or((Auth::None, "", ""), |(_, a)| {
                (a.scheme, a.key.as_str(), a.value.as_str())
            })
    } else {
        (r.auth, r.auth_key.as_str(), r.auth_value.as_str())
    };
    // Counts for row tables; one neutral dot for "configured" elsewhere.
    // Colour is kept for outcomes: a warning, or passing tests.
    let auth = if scheme == Auth::None {
        None
    } else if has_missing_reference(value, missing)
        || (scheme != Auth::Bearer && has_missing_reference(key, missing))
    {
        Some(icon("warn", 14., WARNING))
    } else {
        Some(dot(SOFT))
    };
    let mut tabs = line(if compact { 9. } else { 16. })
        .h(32.)
        .pt(1.)
        .border_sides([0., 0., 1., 0.], rgb(EDGE));
    for (index, title, key, extra) in [
        (PARAMS, "Params", "params", count(&r.params)),
        (
            AUTH,
            if compact { "Auth" } else { "Authorization" },
            "authorization",
            auth,
        ),
        (HEADERS, "Headers", "headers", count(&r.headers)),
        (
            BODY,
            "Body",
            "body",
            (r.body_kind != Body::None || t.graphql).then(|| dot(SOFT)),
        ),
        (
            4,
            "Scripts",
            "scripts",
            if !t.test_error.is_empty() {
                Some(dot(WARNING))
            } else if !t.test_results.is_empty() {
                Some(dot(GREEN))
            } else if !r.pre_script.is_empty() || !r.post_script.is_empty() {
                Some(dot(SOFT))
            } else {
                None
            },
        ),
    ] {
        tabs = tabs.child(click(
            tab(title, t.section == index, extra).key(key),
            title,
            move |s| s.tab_mut().section = index,
        ));
    }
    let settings = line(6.)
        .h(28.)
        .key("request-settings")
        .child(icon("sliders", 14., MUT))
        .children((!compact).then(|| caption("Settings", 13., 500., SOFT)))
        .help("Request settings");
    // Bulk edit only applies to the two row tables.
    let mut tabs = tabs.child(spacer());
    if matches!(t.section, PARAMS | HEADERS) {
        tabs = tabs.child(click(
            line(6.)
                .h(26.)
                .key("bulk-edit")
                .child(caption("Bulk edit", 13., 500., SOFT))
                .help("Edit rows as text, path variables and managed headers"),
            "Bulk edit",
            crate::bulk::open,
        ));
    }
    tabs.child(click(settings, "Request settings", |s| s.request_options()))
}

// Preserve metadata for rows still present when typing into the URL. A disabled
// row is intentionally absent from the query, so it has no URL representation.
fn update_url(r: &mut Request, value: String) {
    let old = std::mem::take(&mut r.params);
    r.set_url(value);
    let mut descriptions: std::collections::HashMap<_, std::collections::VecDeque<_>> =
        Default::default();
    for row in old.iter().filter(|v| v.enabled) {
        descriptions
            .entry(&row.key)
            .or_default()
            .push_back(&row.description);
    }
    for row in &mut r.params {
        if let Some(description) = descriptions.get_mut(&row.key).and_then(|v| v.pop_front()) {
            row.description.clone_from(description);
        }
    }
    for (i, row) in old.into_iter().enumerate().filter(|(_, v)| !v.enabled) {
        r.params.insert(i.min(r.params.len()), row);
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Table {
    Params,
    Headers,
}

impl Table {
    fn rows(self, r: &Request) -> &[Row] {
        match self {
            Self::Params => &r.params,
            Self::Headers => &r.headers,
        }
    }
    fn edit(self, s: &mut State, change: impl FnOnce(&mut Vec<Row>)) {
        s.edit(|r| match self {
            Self::Params => {
                change(&mut r.params);
                r.sync_url();
            }
            Self::Headers => change(&mut r.headers),
        });
    }
    fn prefix(self) -> &'static str {
        match self {
            Self::Params => "query",
            Self::Headers => "header",
        }
    }
}

fn checkbox(table: Table, index: Option<usize>, checked: bool, mixed: bool) -> El {
    let mut control = row().size(14., 14.).center().radius(4.);
    if checked {
        control = control
            .fill(rgb(CHECKED))
            .child(icon("check", 11., ON_PRIMARY));
    } else {
        control = control.border(1., rgb(FIELD_EDGE));
        if mixed {
            control = control.child(el().size(7., 1.).fill(rgb(SOFT)));
        }
    }
    let name = index
        .map(|i| format!("Toggle row {}", i + 1))
        .unwrap_or_else(|| "Toggle all rows".to_owned());
    row()
        .w(34.)
        .center()
        .child(control)
        .key(format!(
            "{}-check-{}",
            table.prefix(),
            index.map_or("all".into(), |i| i.to_string())
        ))
        .role("checkbox")
        .label(name)
        .checked(checked)
        .focusable(true)
        .on_press(move |s: &mut State| {
            table.edit(s, |rows| {
                if let Some(i) = index {
                    if let Some(row) = rows.get_mut(i) {
                        row.enabled = !checked;
                    }
                } else {
                    for row in rows {
                        row.enabled = !checked;
                    }
                }
            })
        })
}

fn row_field(
    s: &State,
    table: Table,
    index: usize,
    column: usize,
    data: &Row,
    missing: &[String],
) -> El {
    let (title, value) = match column {
        0 => ("Key", &data.key),
        1 => ("Value", &data.value),
        _ => ("", &data.description),
    };
    let id = format!("{}-{index}-{column}", table.prefix());
    let change = move |s: &mut State, text: String| {
        table.edit(s, |rows| {
            if index == rows.len() {
                rows.push(Row {
                    enabled: true,
                    ..Row::default()
                });
            }
            if let Some(row) = rows.get_mut(index) {
                match column {
                    0 => row.key = text,
                    1 => row.value = text,
                    _ => row.description = text,
                }
            }
        })
    };
    let conceal = column == 1 && sensitive_key(&data.key);
    let mut field = if conceal {
        fields::secret(s, &id, value, title, change).revealed(is_reference(value))
    } else {
        fields::input(s, &id, value, title, change).text_highlights(highlights(value, missing))
    };
    if column == 2 {
        field = field
            .label("Description")
            .font(neutral_kit().ty.ui_compact.lh(fields::LINE_HEIGHT));
    }
    field.color(rgb(if !data.enabled {
        DIM
    } else if column == 2 {
        MUT
    } else {
        INK
    }))
}

fn cell(content: El, column: usize) -> El {
    let cell = line(0.)
        .px(10.)
        .min_w(0.)
        .border_sides([0., 0., 0., 1.], rgb(LINE))
        .child(content);
    // Description is optional and rarely filled: keep it the narrowest.
    match column {
        0 => cell.w_frac(0.29),
        1 => cell.w_frac(0.36),
        _ => cell.grow(1.),
    }
}

const GRID_ROW: f32 = 30.;
// Breadcrumb, URL, sections, form padding, borders and pinned headings.
const URL_HEIGHT: f32 = 32.;
const EDITOR_CHROME: f32 = 34. + URL_HEIGHT + 32. + 8.;
const GRID_CHROME: f32 = EDITOR_CHROME + 2. + 28.;

pub fn grid_height(rows: usize, cap: f32) -> f32 {
    let visible = ((cap - GRID_CHROME) / GRID_ROW).floor().max(1.);
    GRID_CHROME + GRID_ROW * visible.min((rows + 1) as f32)
}

const GRID_RADIUS: f32 = 6.;
const GRID_BORDER: f32 = 1.;

fn grid_frame() -> El {
    col()
        .border(GRID_BORDER, rgb(OUTLINE))
        .border_layout()
        .radius(GRID_RADIUS)
        .clip_rounded(GRID_RADIUS)
}

fn grid_header(height: f32) -> El {
    // Keep the header fill inside the curved border, not just the outer clip.
    let inner = GRID_RADIUS - GRID_BORDER;
    row()
        .h(height)
        .corners([inner, inner, 0., 0.])
        .fill(rgb(RAISED))
}

fn grid(s: &State, table: Table, missing: &[String], height: f32) -> El {
    let data = table.rows(&s.tab().request);
    // Close the border below the add row, even in an expanded editor.
    let natural = grid_height(data.len(), f32::MAX);
    let grid = grid_frame()
        .grow(1.)
        .max_h(natural - EDITOR_CHROME)
        .min_h(0.)
        .fill(rgb(CANVAS));
    let all = !data.is_empty() && data.iter().all(|r| r.enabled);
    let some = !all && data.iter().any(|r| r.enabled);
    let mut head =
        grid_header(28.).child(checkbox(table, None, all, some).disabled(data.is_empty()));
    for (i, title) in ["Key", "Value", "Description"].iter().enumerate() {
        head = head.child(cell(caption(title, 12., 550., SOFT), i));
    }
    let key = format!("{}-rows-{}", table.prefix(), s.tab().id);
    let overflow = natural > height;
    let paging = if overflow {
        let page = |name, glyph, direction| {
            let key = key.clone();
            crate::dialogs::action(
                row()
                    .size(17., 26.)
                    .center()
                    .hover_fill(rgb(HOVER))
                    .help(name)
                    .child(icon(glyph, 14., PRIMARY)),
                name,
                move |_, tx| tx.scroll_page(&key, direction),
            )
        };
        line(0.)
            .child(page("Previous rows", "up", -1))
            .child(page("Next rows", "down", 1))
    } else {
        el().w(34.)
    };
    let mut rows = col().key(key).grow(1.).min_h(0.).scroll(Default::default());
    let empty = Row::default();
    for (i, r) in data.iter().chain([&empty]).enumerate() {
        let append = i == data.len();
        let toggle = if append {
            el().w(34.)
        } else {
            checkbox(table, Some(i), r.enabled, false)
        };
        let mut entry = row()
            .h(GRID_ROW)
            .pt(1.)
            .border_sides([1., 0., 0., 0.], rgb(LINE))
            .child(toggle);
        for col in 0..3 {
            entry = entry.child(cell(row_field(s, table, i, col, r, missing), col));
        }
        let button = row()
            .w(34.)
            .center()
            .radius(4.)
            .hover_fill(rgb(HOVER))
            .key(format!(
                "{}-{}-{i}",
                table.prefix(),
                if append { "add" } else { "remove" }
            ));
        let action = if append {
            button
                .role("button")
                .label("Add row")
                .focusable(true)
                .child(icon("plus", 15., MUT))
                .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                    table.edit(s, |rows| {
                        rows.push(Row {
                            enabled: true,
                            ..Row::default()
                        })
                    });
                    tx.focus(format!("{}-{i}-0", table.prefix()), false);
                })
        } else {
            click(
                button.child(icon("x", 14., MUT)).help("Remove row"),
                "Remove row",
                move |s| {
                    table.edit(s, |rows| {
                        if i < rows.len() {
                            rows.remove(i);
                        }
                    });
                },
            )
        };
        rows = rows.child(entry.child(action));
    }
    grid.child(head.child(paging)).child(rows)
}

// A templated name may resolve to a credential field at send time.
pub(crate) fn sensitive_key(name: &str) -> bool {
    model::sensitive(name) || name.contains("{{")
}

// Only a single variable name can be shown unmasked. Literal API keys,
// passwords and composite values always stay in Rune's secure input mode.
fn is_reference(text: &str) -> bool {
    text.trim()
        .strip_prefix("{{")
        .and_then(|x| x.strip_suffix("}}"))
        .is_some_and(|name| {
            !name.trim().is_empty()
                && name
                    .trim()
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | ' '))
        })
}

fn labeled(title: &str, field: El) -> El {
    col()
        .gap(5.)
        .child(caption(title, 12., 510., SOFT))
        .child(field)
}

fn framed(input: El, invalid: bool) -> El {
    line(7.)
        .h(29.)
        .px(11.)
        .radius(6.)
        .fill(rgb(if invalid { WARNING_BG } else { FIELD }))
        .border(1., rgb(if invalid { WARNING_EDGE } else { FIELD_EDGE }))
        .focus_within_ring(1., -1., rgb(PRIMARY))
        .child(input)
        .children(invalid.then(|| icon("warn", 15., WARNING)))
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum AuthTarget {
    Request,
    Folder,
}

impl AuthTarget {
    fn edit(self, s: &mut State, change: impl FnOnce(&mut Auth, &mut String, &mut String)) {
        match self {
            Self::Request => s.edit(|r| change(&mut r.auth, &mut r.auth_key, &mut r.auth_value)),
            Self::Folder => {
                let draft = &mut s.config_mut().auth;
                change(&mut draft.scheme, &mut draft.key, &mut draft.value);
            }
        }
    }
}

const OAUTH: &str = "OAuth 2.0…";

const AUTH_TYPES: [(Auth, &str); 6] = [
    (Auth::Inherit, "Inherit from parent"),
    (Auth::None, "No auth"),
    (Auth::Bearer, "Bearer token"),
    (Auth::Basic, "Basic auth"),
    (Auth::Header, "API key in header"),
    (Auth::Query, "API key in query"),
];

fn scheme_title(auth: Auth) -> &'static str {
    AUTH_TYPES
        .iter()
        .find(|(scheme, _)| *scheme == auth)
        .unwrap()
        .1
}

fn inheritance(s: &State, parent: &str) -> El {
    let (source, scheme) =
        s.ws.inherited_auth(parent)
            .map_or((parent, Auth::None), |(path, a)| (path, a.scheme));
    let text = if source.is_empty() {
        "No parent collection".to_owned()
    } else {
        format!("{} · {}", scheme_title(scheme), source.replace('/', " / "))
    };
    let mut details = line(10.)
        .mt(21.)
        .h(29.)
        .grow(1.)
        .min_w(0.)
        .child(label(&text, 13., SOFT).truncate_middle().help(text));
    if !source.is_empty() {
        let source = source.to_owned();
        details = details.child(click(
            button("Edit in parent", None).key("edit-parent"),
            "Edit in parent",
            move |s| s.edit_folder_auth(&source),
        ));
    }
    details
}

pub(crate) fn authorization(
    s: &State,
    target: AuthTarget,
    missing: &[String],
    overlays: &mut Vec<El>,
) -> El {
    // Keep both sets of editor buffers distinct when the dialog is over the auth tab.
    let folder = target == AuthTarget::Folder;
    let (scheme, key, value, parent) = if folder {
        let config = s.config().unwrap();
        let draft = &config.auth;
        (
            draft.scheme,
            &draft.key,
            &draft.value,
            config.path.rsplit_once('/').map_or("", |(p, _)| p),
        )
    } else {
        let r = &s.tab().request;
        (r.auth, &r.auth_key, &r.auth_value, r.folder.as_str())
    };
    let names = AUTH_TYPES.map(|(_, title)| title);
    let mut choices: Vec<&str> = if folder && parent.is_empty() {
        names[1..].to_vec()
    } else {
        names.to_vec()
    };
    // OAuth 2.0 obtains a token and stores it as a Bearer reference, so it
    // is offered here as a way to fill in auth rather than a separate tool.
    if !folder {
        choices.push(OAUTH);
    }
    let menu_key = if folder {
        "folder-auth-type"
    } else {
        "auth-type"
    };
    let select = picker(s, menu_key, &choices, scheme_title(scheme))
        .label("Auth type")
        .appearance(SelectAppearance::Field)
        .width(178.)
        .menu_width(190.)
        // Room for every scheme plus OAuth without a scroll stop mid-row.
        .max_height(260.)
        .on_choose(move |s: &mut State, selected, tx| {
            tx.instant();
            s.fields.menu = None;
            if selected == OAUTH {
                return crate::oauth::open(s);
            }
            if let Some(&(auth, _)) = AUTH_TYPES.iter().find(|(_, title)| *title == selected)
                && auth != scheme
            {
                target.edit(s, |kind, key, value| {
                    // Never reuse a password as a query parameter when switching schemes.
                    *kind = auth;
                    key.clear();
                    value.clear();
                });
            }
        })
        .build(crate::ui::neutral_kit(), overlays);
    let options = row().gap(13.).child(labeled("Auth type", select));
    if scheme == Auth::Inherit {
        return options.child(inheritance(s, parent));
    }
    if scheme == Auth::None {
        let hint = if folder {
            "Requests inheriting from here use no auth."
        } else {
            "This request sends no managed authorization."
        };
        return options.child(label(hint, 13., MUT).mt(26.).truncate());
    }
    let submit = |field: El| {
        if folder {
            field.on_submit(|s: &mut State, tx| {
                tx.instant();
                s.save_config();
            })
        } else {
            field
        }
    };
    let mut values = line(13.).min_w(0.);
    if scheme != Auth::Bearer {
        let basic = scheme == Auth::Basic;
        let title = if basic { "Username" } else { "Key name" };
        let field_key = if folder {
            "folder-auth-key"
        } else {
            "auth-key"
        };
        let placeholder = if folder && basic {
            "{{username}}"
        } else {
            title
        };
        let field = fields::input(s, field_key, key, placeholder, move |s, v| {
            target.edit(s, |_, key, _| *key = v)
        })
        .text_highlights(highlights(key, missing));
        values = values.child(
            labeled(
                title,
                framed(submit(field), has_missing_reference(key, missing)),
            )
            .grow(1.)
            .min_w(0.),
        );
    }
    let title = match scheme {
        Auth::Basic => "Password",
        Auth::Bearer => "Token",
        _ => "Key value",
    };
    let invalid = has_missing_reference(value, missing);
    let field_key = if folder {
        "folder-auth-value"
    } else {
        "auth-value"
    };
    let placeholder = match scheme {
        Auth::Basic => "{{password}}",
        Auth::Bearer => "{{api_token}}",
        _ => "{{api_key}}",
    };
    let field = fields::secret(s, field_key, value, placeholder, move |s, v| {
        target.edit(s, |_, _, value| *value = v)
    })
    .revealed(is_reference(value))
    .color(rgb(if invalid { WARNING } else { VAR }));
    values = values.child(
        labeled(title, framed(submit(field), invalid))
            .grow(1.)
            .min_w(0.),
    );
    if folder {
        return options.child(values.grow(1.));
    }
    let mut manage = line(8.).child(click(
        button("Set secret", Some("key")).key("set-secret"),
        "Set secret",
        |s| s.environments(),
    ));
    if scheme == Auth::Bearer {
        manage = manage.child(click(
            button("Get token…", Some("lock")).key("oauth-token"),
            "Get a token with OAuth 2.0",
            crate::oauth::open,
        ));
    }
    let help = if scheme == Auth::Query {
        "Query keys are included in the URL. Use a secret reference."
    } else {
        "Use {{name}} to reference an environment variable."
    };
    options.child(
        col().grow(1.).min_w(0.).gap(10.).child(values).child(
            line(12.)
                .child(manage)
                .child(label(help, 12., MUT).truncate()),
        ),
    )
}

// URL-encoded form rows are stored as parts (name/value/enabled, like
// multipart fields); Request::body holds the encoded enabled rows and is
// what gets sent. Every row edit re-syncs the encoded body, so disabling a
// row drops it from the wire without losing it. If the body was edited as
// raw text, the body wins over stale part metadata (matching collection
// export) and the rows are re-derived from it on the next row edit.
fn form_rows(body: &str) -> Vec<(String, String)> {
    model::form_fields(body).collect()
}

fn encode_form_rows(parts: &[Part]) -> String {
    let mut body = String::new();
    for part in parts.iter().filter(|part| part.enabled) {
        if !body.is_empty() {
            body.push('&');
        }
        body.push_str(&model::encode_form_component(&part.name));
        body.push('=');
        body.push_str(&model::encode_form_component(&part.value));
    }
    body
}

fn sync_form_body(r: &mut Request) {
    r.body = encode_form_rows(&r.parts);
}

// An edit to the raw body invalidates row metadata. Borrow synchronized rows
// so moving the caret doesn't clone every name, value and disabled field.
fn effective_form_parts(r: &Request) -> std::borrow::Cow<'_, [Part]> {
    if !r.parts.is_empty() && encode_form_rows(&r.parts) == r.body {
        return std::borrow::Cow::Borrowed(&r.parts);
    }
    std::borrow::Cow::Owned(
        form_rows(&r.body)
            .into_iter()
            .map(|(name, value)| Part {
                name,
                value,
                enabled: true,
                ..Default::default()
            })
            .collect(),
    )
}

fn form_parts_mut(r: &mut Request) -> &mut Vec<Part> {
    if let std::borrow::Cow::Owned(rows) = effective_form_parts(r) {
        r.parts = rows;
    }
    &mut r.parts
}

fn edit_form_part(s: &mut State, index: usize, change: impl FnOnce(&mut Part)) {
    s.edit(|r| {
        let rows = form_parts_mut(r);
        if index == rows.len() {
            rows.push(Part {
                enabled: true,
                ..Default::default()
            });
        }
        if let Some(part) = rows.get_mut(index) {
            change(part);
        }
        sync_form_body(r);
    });
}

fn remove_form_part(s: &mut State, index: usize) {
    s.edit(|r| {
        let rows = form_parts_mut(r);
        if index < rows.len() {
            rows.remove(index);
        }
        sync_form_body(r);
    });
}

fn edit_part(s: &mut State, index: usize, change: impl FnOnce(&mut Part)) {
    s.edit(|r| {
        if index == r.parts.len() {
            r.parts.push(Part {
                enabled: true,
                ..Default::default()
            });
        }
        if let Some(part) = r.parts.get_mut(index) {
            change(part);
        }
    });
}

// Optional native chooser. The path can always be typed, so a missing or
// cancelled dialog leaves the draft untouched. Arguments are passed directly
// to exec; no shell interprets the path.
enum FilePick {
    Chosen(String),
    Cancelled,
    Unavailable,
}

#[cfg(target_os = "macos")]
fn pick_file(_: &str) -> FilePick {
    match crate::transfer::choose_path(None) {
        Ok(Some(path)) => FilePick::Chosen(path.to_string_lossy().into_owned()),
        Ok(None) => FilePick::Cancelled,
        Err(_) => FilePick::Unavailable,
    }
}

#[cfg(not(target_os = "macos"))]
fn pick_file(current: &str) -> FilePick {
    let mut chooser = std::process::Command::new("zenity");
    chooser.args(["--file-selection", "--title=Select a file"]);
    if !current.trim().is_empty() {
        chooser.arg(format!("--filename={}", current.trim()));
    }
    match chooser.output() {
        Ok(output) if output.status.success() => {
            let path = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            if path.is_empty() {
                FilePick::Cancelled
            } else {
                FilePick::Chosen(path)
            }
        }
        Ok(_) => FilePick::Cancelled,
        Err(_) => FilePick::Unavailable,
    }
}

pub(crate) fn choose_into(s: &mut State, current: &str, assign: impl FnOnce(&mut State, String)) {
    match pick_file(current) {
        FilePick::Chosen(path) => assign(s, path),
        FilePick::Unavailable => s.notify("File chooser unavailable. Type the path instead."),
        FilePick::Cancelled => {}
    }
}

fn parse_graphql_variables(variables: &str) -> Result<Option<serde_json::Value>, String> {
    let variables = variables.trim();
    if variables.is_empty() {
        return Ok(None);
    }
    let parsed: serde_json::Value = serde_json::from_str(variables).map_err(|e| {
        format!(
            "Variables are not valid JSON at line {}, column {}.",
            e.line(),
            e.column()
        )
    })?;
    if !parsed.is_object() {
        return Err("GraphQL variables must be a JSON object.".into());
    }
    Ok(Some(parsed))
}

/// Split an existing JSON body envelope back into query and variables fields.
pub(crate) fn graphql_parts(body: &str) -> Option<(String, String)> {
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    let object = value.as_object()?;
    let query = object.get("query")?.as_str()?.to_owned();
    let variables = match object.get("variables") {
        None | Some(serde_json::Value::Null) => String::new(),
        Some(serde_json::Value::String(text)) => text.clone(),
        Some(other) => serde_json::to_string_pretty(other).ok()?,
    };
    Some((query, variables))
}

pub fn valid_graphql(t: &crate::state::Tab) -> bool {
    !t.graphql || parse_graphql_variables(&t.graphql_variables).is_ok()
}
pub(crate) fn sync_graphql(s: &mut State) {
    let tab = s.tab();
    let Ok(variables) = parse_graphql_variables(&tab.graphql_variables) else {
        s.tab_mut().dirty = true;
        return;
    };
    let mut envelope = match serde_json::from_str(&tab.request.body) {
        Ok(serde_json::Value::Object(old)) if old.contains_key("query") => old,
        _ => serde_json::Map::new(),
    };
    envelope.insert(
        "query".into(),
        serde_json::Value::String(tab.graphql_query.clone()),
    );
    if let Some(value) = variables {
        envelope.insert("variables".into(), value);
    } else {
        envelope.remove("variables");
    }
    s.edit(|r| {
        r.body_kind = Body::Json;
        r.body = serde_json::Value::Object(envelope).to_string();
    });
}

pub(crate) fn new_graphql(s: &mut State) {
    s.new_tab();
    s.tab_mut().section = BODY;
    s.edit(|r| r.method = "POST".into());
    enter_graphql(s);
}

fn enter_graphql(s: &mut State) {
    if s.tab().graphql {
        return;
    }
    select_body_kind(s, Body::Json);
    let loaded = graphql_parts(&s.tab().request.body);
    let has_draft =
        !s.tab().graphql_query.trim().is_empty() || !s.tab().graphql_variables.trim().is_empty();
    {
        let tab = s.tab_mut();
        tab.graphql = true;
        if let Some((query, variables)) = &loaded {
            tab.graphql_query.clone_from(query);
            tab.graphql_variables.clone_from(variables);
        }
    }
    // A body loaded from an existing envelope is left byte-for-byte intact
    // until its query or variables are edited.
    if !s.tab().request.graphql {
        s.edit(|r| r.graphql = true);
    }
    if loaded.is_none() && has_draft {
        sync_graphql(s);
    }
}

fn select_body_kind(s: &mut State, kind: Body) {
    if !valid_graphql(s.tab()) {
        return s.notify("Fix GraphQL variables before switching body type.");
    }
    s.tab_mut().graphql = false;
    if s.tab().request.graphql {
        s.edit(|r| r.graphql = false);
    }
    if s.tab().request.body_kind != kind {
        let tab = s.tab_mut();
        match tab.request.body_kind {
            Body::Multipart => tab.multipart_draft = std::mem::take(&mut tab.request.parts),
            Body::Form => tab.form_draft = std::mem::take(&mut tab.request.parts),
            _ => {}
        }
        tab.request.parts = match kind {
            Body::Form => std::mem::take(&mut tab.form_draft),
            Body::Multipart => std::mem::take(&mut tab.multipart_draft),
            _ => Vec::new(),
        };
        s.edit(|r| r.body_kind = kind);
    }
}

fn format_graphql_variables(s: &mut State) {
    let text = s.tab().graphql_variables.trim().to_owned();
    if text.is_empty() {
        return;
    }
    match serde_json::from_str::<serde_json::Value>(&text)
        .and_then(|json| serde_json::to_string_pretty(&json))
    {
        Ok(pretty) => {
            s.tab_mut().graphql_variables = pretty;
            sync_graphql(s);
        }
        Err(err) => s.notify(&format!(
            "Invalid JSON at line {}, column {}.",
            err.line(),
            err.column()
        )),
    }
}

fn body_text(
    s: &State,
    key: &str,
    placeholder: &str,
    is_json: bool,
    missing: &[String],
    room: f32,
) -> El {
    let value = &s.tab().request.body;
    // Fill the editor pane instead of leaving a short box above empty space.
    let mut input = fields::multiline(s, key, value, placeholder, |s, v| s.edit(|r| r.body = v))
        .min_h(room.max(118.))
        .px(9.)
        .py(6.)
        .fill(rgb(WELL))
        .radius(6.)
        .border(1., rgb(EDGE))
        .focus_within_ring(1., -1., rgb(PRIMARY));
    if is_json {
        input = input.color(rgb(JSON_INPUT)).on_input_key(json::key);
    }
    // Keep large pastes editable without rebuilding thousands of decorations
    // on every caret movement. Formatting and template resolution still work.
    if value.len() <= 32 * 1024 {
        if is_json {
            input = input.color_spans_shared(syntax(value).into());
            if value.contains("{{") {
                input = input.text_highlights(reference_highlights(
                    model::json_body::active_parts(value),
                    missing,
                ));
            }
        } else {
            input = input.text_highlights(highlights(value, missing));
        }
    }
    input
}

fn form_cell(content: El, column: usize) -> El {
    let cell = line(0.)
        .px(10.)
        .min_w(0.)
        .border_sides([0., 0., 0., 1.], rgb(LINE))
        .child(content);
    if column == 0 {
        cell.w_frac(0.38)
    } else {
        cell.grow(1.)
    }
}

fn form_grid(s: &State, missing: &[String]) -> El {
    let rows = effective_form_parts(&s.tab().request);
    let empty = Part {
        enabled: true,
        ..Default::default()
    };
    let mut grid = grid_frame();
    let mut head = grid_header(26.).child(el().w(34.));
    for (i, title) in ["Key", "Value"].iter().enumerate() {
        head = head.child(form_cell(caption(title, 12., 500., SOFT), i));
    }
    grid = grid.child(head.child(el().w(34.)));
    for (i, part) in rows.iter().chain([&empty]).enumerate() {
        let sentinel = i == rows.len();
        let mut entry = row()
            .h(28.)
            .pt(1.)
            .border_sides([1., 0., 0., 0.], rgb(LINE))
            .child(if sentinel {
                el().w(34.)
            } else {
                form_checkbox(i, part.enabled)
            });
        for column in 0..2 {
            let (text, title) = if column == 0 {
                (&part.name, "Key")
            } else {
                (&part.value, "Value")
            };
            let change = move |s: &mut State, v: String| match column {
                0 => edit_form_part(s, i, |part| part.name = v),
                _ => edit_form_part(s, i, |part| part.value = v),
            };
            let field = if column == 1 && sensitive_key(&part.name) {
                fields::secret(s, &format!("form-{i}-{column}"), text, title, change)
                    .revealed(is_reference(text))
            } else {
                fields::input(s, &format!("form-{i}-{column}"), text, title, change)
            }
            .text_highlights(highlights(text, missing))
            .color(rgb(if part.enabled { INK } else { DIM }));
            entry = entry.child(form_cell(field, column));
        }
        let button = row()
            .w(34.)
            .center()
            .radius(4.)
            .hover_fill(rgb(HOVER))
            .key(format!(
                "form-{}-{i}",
                if sentinel { "add" } else { "remove" }
            ));
        let action = if sentinel {
            button
                .role("button")
                .label("Add row")
                .focusable(true)
                .child(icon("plus", 15., MUT))
                .on_press(move |_s: &mut State, tx: &mut rune::Tx| {
                    tx.focus(format!("form-{i}-0"), false);
                })
        } else {
            click(
                button.child(icon("x", 14., MUT)).help("Remove row"),
                "Remove row",
                move |s| remove_form_part(s, i),
            )
        };
        grid = grid.child(entry.child(action));
    }
    grid
}

fn choose_part_type(s: &mut State, index: usize, file: bool) {
    if s.tab()
        .request
        .parts
        .get(index)
        .is_some_and(|part| part.file)
        != file
    {
        edit_part(s, index, |part| part.file = file);
    }
}

fn multipart_cell(content: El, column: usize) -> El {
    let cell = line(0.)
        .px(if column == 1 { 0. } else { 10. })
        .min_w(0.)
        .border_sides([0., 0., 0., 1.], rgb(LINE))
        .child(content);
    match column {
        0 => cell.w_frac(0.2),
        1 => cell.w(64.),
        2 => cell.grow(1.),
        _ => cell.w(118.),
    }
}

fn checkbox_control(checked: bool) -> El {
    let mut control = row().size(14., 14.).center().radius(4.);
    if checked {
        control = control
            .fill(rgb(CHECKED))
            .child(icon("check", 11., ON_PRIMARY));
    } else {
        control = control.border(1., rgb(FIELD_EDGE));
    }
    control
}

fn part_checkbox(index: usize, checked: bool) -> El {
    row()
        .w(34.)
        .center()
        .child(checkbox_control(checked))
        .key(format!("part-check-{index}"))
        .role("checkbox")
        .label(format!("Toggle part {}", index + 1))
        .checked(checked)
        .focusable(true)
        .on_press(move |s: &mut State| {
            edit_part(s, index, |part| part.enabled = !checked);
        })
}

fn form_checkbox(index: usize, checked: bool) -> El {
    row()
        .w(34.)
        .center()
        .child(checkbox_control(checked))
        .key(format!("form-check-{index}"))
        .role("checkbox")
        .label(format!("Toggle form row {}", index + 1))
        .checked(checked)
        .focusable(true)
        .on_press(move |s: &mut State| {
            edit_form_part(s, index, |part| part.enabled = !checked);
        })
}

fn multipart_grid(s: &State, missing: &[String], overlays: &mut Vec<El>) -> El {
    let parts = &s.tab().request.parts;
    let mut grid = grid_frame();
    let mut head = grid_header(30.).child(el().w(34.));
    for (i, title) in ["Name", "Type", "Value", "Content-Type"].iter().enumerate() {
        head = head.child(multipart_cell(caption(title, 12., 500., SOFT), i));
    }
    grid = grid.child(head.child(el().w(34.)));
    let empty = Part {
        enabled: true,
        ..Default::default()
    };
    for (i, part) in parts.iter().chain([&empty]).enumerate() {
        let sentinel = i == parts.len();
        let mut entry = row()
            .h(30.)
            .pt(1.)
            .border_sides([1., 0., 0., 0.], rgb(LINE))
            .child(if sentinel {
                el().w(34.)
            } else {
                part_checkbox(i, part.enabled)
            });
        let name = fields::input(
            s,
            &format!("part-{i}-name"),
            &part.name,
            "Name",
            move |s, v| edit_part(s, i, |part| part.name = v),
        )
        .text_highlights(highlights(&part.name, missing))
        .color(rgb(if part.enabled { INK } else { DIM }));
        entry = entry.child(multipart_cell(name, 0));
        let open = s.fields.menu == Some("part-kind") && s.fields.part_row == i;
        let kind = Select::new(format!("part-{i}-kind"), &["Text", "File"])
            .label(format!("Part {} type", i + 1))
            .current(Some(if part.file { "File" } else { "Text" }))
            .appearance(SelectAppearance::Inline)
            .control_size(rune_kit::ControlSize::Regular)
            .menu_width(88.)
            .placement(Placement::BottomStart)
            .open(open)
            .on_toggle(move |s: &mut State| {
                s.fields.part_row = i;
                s.fields.menu = (!open).then_some("part-kind");
            })
            .on_close(|s: &mut State| s.fields.menu = None)
            .on_choose(move |s: &mut State, selected, tx| {
                tx.instant();
                s.fields.menu = None;
                choose_part_type(s, i, selected == "File");
            })
            .build(crate::ui::neutral_kit(), overlays)
            .w_full()
            .h(29.)
            .px(7.)
            .justify_between()
            .radius(0.)
            .fill(rune::Color::TRANSPARENT)
            .hover_fill(rune::Color::TRANSPARENT)
            .press_fill(rune::Color::TRANSPARENT);
        entry = entry.child(multipart_cell(kind, 1));
        let mut value = line(10.).min_w(0.).grow(1.);
        let field = if !part.file && sensitive_key(&part.name) {
            fields::secret(
                s,
                &format!("part-{i}-value"),
                &part.value,
                "Value",
                move |s, v| edit_part(s, i, |part| part.value = v),
            )
            .revealed(is_reference(&part.value))
        } else {
            fields::input(
                s,
                &format!("part-{i}-value"),
                &part.value,
                if part.file { "File path" } else { "Value" },
                move |s, v| edit_part(s, i, |part| part.value = v),
            )
        }
        .color(rgb(if part.enabled { INK } else { DIM }));
        let field = if part.file {
            field
        } else {
            field.text_highlights(highlights(&part.value, missing))
        };
        value = value.child(field);
        if part.file && !sentinel {
            let current = part.value.clone();
            value = value.child(click(
                button("Choose…", None).key(format!("part-{i}-choose")),
                "Choose file for part",
                move |s| {
                    choose_into(s, &current, |s, path| {
                        edit_part(s, i, |part| part.value = path)
                    });
                },
            ));
        }
        entry = entry.child(multipart_cell(value, 2));
        let content_type = fields::input(
            s,
            &format!("part-{i}-type"),
            &part.content_type,
            "Content type",
            move |s, v| edit_part(s, i, |part| part.content_type = v),
        )
        .color(rgb(if part.enabled { INK } else { DIM }));
        entry = entry.child(multipart_cell(content_type, 3));
        let button = row()
            .w(34.)
            .center()
            .radius(4.)
            .hover_fill(rgb(HOVER))
            .key(format!(
                "part-{}-{i}",
                if sentinel { "add" } else { "remove" }
            ));
        let action = if sentinel {
            button
                .role("button")
                .label("Add part")
                .focusable(true)
                .child(icon("plus", 15., MUT))
                .on_press(move |_s: &mut State, tx: &mut rune::Tx| {
                    tx.focus(format!("part-{i}-name"), false);
                })
        } else {
            click(
                button.child(icon("x", 14., MUT)).help("Remove part"),
                "Remove part",
                move |s| {
                    s.edit(|r| {
                        if i < r.parts.len() {
                            r.parts.remove(i);
                        }
                    });
                },
            )
        };
        grid = grid.child(entry.child(action));
    }
    col()
        .gap(7.)
        .child(label(
            "File parts send the local file named in Value when the request is sent.",
            12.,
            MUT,
        ))
        .child(grid)
}

fn binary_body(s: &State) -> El {
    let path = &s.tab().request.file_path;
    let current = path.clone();
    let field = fields::input(s, "body-file-path", path, "/path/to/file.bin", |s, v| {
        s.edit(|r| r.file_path = v)
    });
    let mut picker = line(8.)
        .child(framed(field, false).grow(1.).min_w(0.))
        .child(click(
            button("Choose…", None).key("body-file-choose"),
            "Choose binary file",
            move |s| {
                choose_into(s, &current, |s, path| s.edit(|r| r.file_path = path));
            },
        ));
    if !path.is_empty() {
        picker = picker.child(click(
            button("Clear", None).key("body-file-clear"),
            "Clear file path",
            |s| s.edit(|r| r.file_path.clear()),
        ));
    }
    col().gap(7.).child(labeled("File", picker)).child(label(
        "The file contents are sent as the request body.",
        12.,
        MUT,
    ))
}

fn graphql_body(s: &State, missing: &[String]) -> El {
    let tab = s.tab();
    let variables_error = parse_graphql_variables(&tab.graphql_variables).err();
    let mut query = fields::multiline(
        s,
        "graphql-query",
        &tab.graphql_query,
        "query { ... }",
        |s, v| {
            s.tab_mut().graphql_query = v;
            sync_graphql(s);
        },
    )
    .min_h(118.)
    .px(9.)
    .py(6.)
    .fill(rgb(WELL))
    .radius(6.)
    .border(1., rgb(EDGE))
    .focus_within_ring(1., -1., rgb(PRIMARY));
    if tab.graphql_query.len() <= 32 * 1024 {
        query = query.text_highlights(highlights(&tab.graphql_query, missing));
    }
    let mut variables = fields::multiline(
        s,
        "graphql-variables",
        &tab.graphql_variables,
        "{\"id\": 1}",
        |s, v| {
            s.tab_mut().graphql_variables = v;
            sync_graphql(s);
        },
    )
    .min_h(72.)
    .px(9.)
    .py(6.)
    .fill(rgb(WELL))
    .color(rgb(JSON_INPUT))
    .radius(6.)
    .border(1., rgb(EDGE))
    .focus_within_ring(1., -1., rgb(PRIMARY));
    if tab.graphql_variables.len() <= 32 * 1024 {
        variables = variables
            .color_spans_shared(syntax(&tab.graphql_variables).into())
            .text_highlights(highlights(&tab.graphql_variables, missing));
    }
    col()
        .gap(7.)
        .child(
            line(6.)
                .child(caption("Query", 12., 510., SOFT))
                .child(spacer())
                .child(click(
                    button(key_hint!("Schema · ", "J"), None).key("graphql-schema"),
                    "Explore schema and complete field",
                    crate::schema::open,
                )),
        )
        .child(query)
        .child(
            line(6.)
                .child(caption("Variables", 12., 510., SOFT))
                .child(spacer())
                .child(click(
                    button("Format", None).key("format-graphql-variables"),
                    "Format GraphQL variables",
                    format_graphql_variables,
                )),
        )
        .child(variables)
        .children(variables_error.map(|error| {
            line(6.)
                .child(icon("warn", 13., WARNING))
                .child(label(&error, 12., WARNING).truncate())
        }))
}

fn body(s: &State, missing: &[String], room: f32, width: f32, overlays: &mut Vec<El>) -> El {
    let kind = s.tab().request.body_kind;
    let graphql = s.tab().graphql;
    let form_raw = s.tab().form_raw;
    // Preserve all seven modes. Stack the form switch and omit redundant media
    // information when the pane is narrow.
    let mut tools = line(4.).h(26.);
    let mut kinds = Vec::new();
    for (key, title, option, selected) in [
        (
            "body-none",
            "None",
            Some(Body::None),
            kind == Body::None && !graphql,
        ),
        (
            "body-json",
            "JSON",
            Some(Body::Json),
            kind == Body::Json && !graphql,
        ),
        (
            "body-raw",
            "Raw",
            Some(Body::Raw),
            kind == Body::Raw && !graphql,
        ),
        (
            "body-form",
            "Form",
            Some(Body::Form),
            kind == Body::Form && !graphql,
        ),
        (
            "body-multipart",
            "Multipart",
            Some(Body::Multipart),
            kind == Body::Multipart && !graphql,
        ),
        (
            "body-binary",
            "Binary",
            Some(Body::Binary),
            kind == Body::Binary && !graphql,
        ),
        ("body-graphql", "GraphQL", None, graphql),
    ] {
        kinds.push(click(
            segment(title, selected).key(key),
            title,
            move |s| match option {
                Some(kind) => select_body_kind(s, kind),
                None => enter_graphql(s),
            },
        ));
    }
    let modes = segmented(kinds);
    let stacked = width < 560. && !graphql && kind == Body::Form;
    let stacked_modes = if stacked {
        Some(modes)
    } else {
        tools = tools.child(modes);
        None
    };
    let media_type = if graphql {
        "application/json"
    } else {
        match kind {
            Body::None | Body::Binary => "",
            Body::Json => "application/json",
            Body::Raw => "text/plain",
            Body::Form => "application/x-www-form-urlencoded",
            Body::Multipart => "multipart/form-data",
        }
    };
    if !media_type.is_empty() && width >= 820. {
        // Read-only information, so it must not look like another option.
        tools = tools.child(divider().ml(6.).mr(4.)).child(
            line(5.)
                .min_w(0.)
                .key("body-media-type")
                .help("Content-Type sent unless you set the header yourself")
                .child(label("Content-Type", 11., DIM))
                .child(mono(media_type, 11., MUT).min_w(0.).truncate()),
        );
    }
    tools = tools.child(spacer());
    if !graphql && kind == Body::Json {
        tools = tools.child(crate::dialogs::action(
            button("//", None)
                .key("comment-json")
                .help(key_hint!("Toggle line comment  ", "/"))
                .preserve_focus_on_press(true),
            "Toggle line comment",
            |s, tx| {
                json::toggle(s);
                tx.focus("body-text", false);
            },
        ));
        tools = tools.child(click(
            button("Format", None).key("format-json"),
            "Format JSON",
            json::format,
        ));
    }
    if !graphql && kind == Body::Form {
        let mut form_modes = Vec::new();
        for (raw, title, key) in [
            (false, "Rows", "body-form-rows"),
            (true, "Raw", "body-form-raw"),
        ] {
            form_modes.push(click(
                segment(title, form_raw == raw).key(key),
                title,
                move |s| {
                    s.tab_mut().form_raw = raw;
                },
            ));
        }
        tools = tools.child(segmented(form_modes));
    }
    let content = if graphql {
        graphql_body(s, missing)
    } else {
        match kind {
            Body::None => label("No body will be sent with this request.", 13., MUT),
            Body::Json => body_text(s, "body-text", r#"{"key": "value"}"#, true, missing, room),
            Body::Raw => body_text(s, "body-text", "Enter raw text", false, missing, room),
            Body::Form => {
                if form_raw {
                    body_text(
                        s,
                        "body-form-text",
                        "name=Sam&role=member",
                        false,
                        missing,
                        room,
                    )
                } else {
                    form_grid(s, missing)
                }
            }
            Body::Multipart => multipart_grid(s, missing, overlays),
            Body::Binary => binary_body(s),
        }
    };
    col()
        .gap(7.)
        .children(stacked_modes)
        .child(tools)
        .child(content)
}

pub fn editor(
    s: &State,
    missing: &[String],
    overlays: &mut Vec<El>,
    height: f32,
    width: f32,
) -> El {
    let mut editor = col()
        .grow(1.)
        .min_h(0.)
        .min_w(0.)
        .fill(rgb(EDITOR))
        .px(if width < 655. { 8. } else { 12. })
        .child(breadcrumb(s, width < 655., overlays))
        .child(url(s, missing, overlays, width < 655.))
        .child(sections(s, missing, width < 655.));
    if !missing.is_empty() {
        let warning = format!("Missing variables: {}", missing.join(", "));
        let strip = line(7.)
            .key("missing-variables")
            .h(28.)
            .child(icon("warn", 14., WARNING))
            .child(
                label(&warning, 12., WARNING)
                    .min_w(0.)
                    .truncate()
                    .help(&warning),
            )
            .child(spacer())
            .child(bold("Set variables", 12., INK))
            .child(icon("next", 13., MUT));
        editor = editor.child(click(strip, "Set missing variables", |s| s.environments()));
    }
    let height = height - if missing.is_empty() { 0. } else { 28. };
    let form = col()
        .key(format!("form-{}-{}", s.tab().id, s.tab().section))
        .grow(1.)
        .min_h(0.)
        .min_w(0.)
        .pt(5.)
        .pb(3.);
    let content = match s.tab().section {
        AUTH => authorization(s, AuthTarget::Request, missing, overlays),
        BODY => body(s, missing, height - EDITOR_CHROME - 33., width, overlays),
        4 => crate::automation::editor(s),
        section => {
            let table = if section == HEADERS {
                Table::Headers
            } else {
                Table::Params
            };
            return editor.child(form.child(grid(s, table, missing, height)));
        }
    };
    editor.child(form.scroll(Default::default()).child(content))
}

#[cfg(test)]
mod runtime_tests;

#[cfg(test)]
mod tests {
    #[test]
    fn grid_reserves_a_blank_row_and_caps_at_complete_rows() {
        assert_eq!(super::grid_height(0, 255.), 166.);
        assert_eq!(super::grid_height(2, 255.), 226.);
        assert_eq!(super::grid_height(40, 255.), 226.);
        assert_eq!(super::grid_height(40, 255. - 28.), 226.);
    }
    #[test]
    fn multipart_type_choice_targets_only_the_selected_row() {
        let mut s = State::default();
        s.new_tab();
        select_body_kind(&mut s, Body::Multipart);
        choose_part_type(&mut s, 0, false);
        assert!(s.tab().request.parts.is_empty());
        choose_part_type(&mut s, 0, true);
        choose_part_type(&mut s, 1, true);
        choose_part_type(&mut s, 1, false);
        let parts = &s.tab().request.parts;
        assert_eq!(parts.len(), 2);
        assert!(parts[0].file && parts[0].enabled);
        assert!(!parts[1].file);
    }

    use super::*;

    #[test]
    fn typing_in_url_keeps_disabled_rows_and_descriptions_for_duplicate_keys() {
        let mut r = Request::default();
        r.set_url("https://example.test/?q=first&limit=3&q=second".into());
        r.params[1].enabled = false;
        r.params[2].description = "Second term".into();
        r.sync_url();
        update_url(&mut r, "https://example.test/?q=f%20oo&q=bar#result".into());
        assert_eq!(r.params[0].value, "f oo");
        assert!(!r.params[1].enabled);
        assert_eq!(r.params[2].description, "Second term");
        r.params[1].enabled = true;
        r.sync_url();
        assert_eq!(r.url, "https://example.test/?q=f%20oo&limit=3&q=bar#result");
    }

    #[test]
    fn auth_warning_matches_whole_variable_names_only() {
        let missing = ["id".into()];
        assert!(!has_missing_reference("{{client_id}}", &missing));
        assert!(!has_missing_reference("literal-id", &missing));
        assert!(has_missing_reference("{{client_id}}:{{ id }}", &missing));
    }

    #[test]
    fn reentering_graphql_leaves_an_existing_envelope_intact() {
        let mut s = State::default();
        new_graphql(&mut s);
        s.tab_mut().graphql_query = "query { id }".into();
        sync_graphql(&mut s);
        select_body_kind(&mut s, Body::Json);
        let body = r#"{ "query": "query { name }", "variables": null, "extensions": {} }"#;
        s.edit(|r| r.body = body.into());
        enter_graphql(&mut s);
        assert_eq!(s.tab().request.body, body);
        assert_eq!(s.tab().graphql_query, "query { name }");
    }

    #[test]
    fn form_rows_round_trip_through_url_encoding() {
        let rows = vec![
            ("a b".to_owned(), "x&y=z".to_owned()),
            ("token".to_owned(), "{{api_token}}".to_owned()),
            ("empty".to_owned(), String::new()),
        ];
        let parts = rows
            .iter()
            .map(|(name, value)| Part {
                name: name.clone(),
                value: value.clone(),
                enabled: true,
                ..Default::default()
            })
            .collect::<Vec<_>>();
        let encoded = encode_form_rows(&parts);
        assert_eq!(encoded, "a+b=x%26y%3Dz&token={{api_token}}&empty=");
        assert_eq!(form_rows(&encoded), rows);
        assert!(form_rows("").is_empty());
        assert_eq!(form_rows("flag&x=1")[0], ("flag".to_owned(), String::new()));
    }

    #[test]
    fn form_parts_keep_disabled_rows_out_of_the_encoded_body() {
        let mut r = Request {
            parts: vec![
                Part {
                    name: "a".into(),
                    value: "1".into(),
                    enabled: true,
                    ..Default::default()
                },
                Part {
                    name: "b".into(),
                    value: "x y".into(),
                    enabled: false,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        sync_form_body(&mut r);
        assert_eq!(r.body, "a=1");
        // Synced parts are the rows, disabled metadata included.
        assert_eq!(effective_form_parts(&r).len(), 2);
        r.parts[1].enabled = true;
        sync_form_body(&mut r);
        assert_eq!(r.body, "a=1&b=x+y");
        // A raw-text edit invalidates part metadata; the body wins.
        r.body = "c=3".into();
        let rows = effective_form_parts(&r);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "c");
        assert!(rows[0].enabled);
    }

    #[test]
    fn form_parts_stay_in_their_own_editor() {
        let mut s = State::default();
        s.new_tab();
        select_body_kind(&mut s, Body::Form);
        s.tab_mut().request.parts.push(Part {
            name: "private".into(),
            ..Default::default()
        });
        select_body_kind(&mut s, Body::Multipart);
        assert!(s.tab().request.parts.is_empty());
        select_body_kind(&mut s, Body::Form);
        assert_eq!(s.tab().request.parts[0].name, "private");
    }
    #[test]
    fn invalid_variables_keep_the_envelope_and_block_save() {
        let mut s = State::default();
        s.new_tab();
        s.tab_mut().request.body =
            r#"{"operationName":"Test","query":"query Test { id }","variables":{"id":4}}"#.into();
        enter_graphql(&mut s);
        s.tab_mut().graphql_variables = "[]".into();
        sync_graphql(&mut s);
        s.save();
        assert_eq!(s.dialog, crate::Dialog::None);
        assert!(s.tab().request.body.contains("operationName"));
        assert!(s.tab().request.body.contains("id\":4"));
        s.tab_mut().graphql_variables = r#"{"id":5}"#.into();
        sync_graphql(&mut s);
        let json: serde_json::Value = serde_json::from_str(&s.tab().request.body).unwrap();
        assert_eq!(json["operationName"], "Test");
        assert_eq!(json["variables"]["id"], 5);
    }
    #[test]
    fn graphql_envelope_loads_and_syncs_query_and_variables() {
        let body = r#"{"query":"query { me }","variables":{"id":1}}"#;
        assert_eq!(
            graphql_parts(body),
            Some(("query { me }".to_owned(), "{\n  \"id\": 1\n}".to_owned()))
        );
        let string_vars = r#"{"query":"q","variables":"{\"id\":2}"}"#;
        assert_eq!(graphql_parts(string_vars).unwrap().1, "{\"id\":2}");
        assert_eq!(graphql_parts(r#"{"query":"q"}"#).unwrap().1, "");
        assert_eq!(graphql_parts(r#"{"id":1}"#), None);
        assert_eq!(graphql_parts("not json"), None);
        let mut s = State::default();
        new_graphql(&mut s);
        s.tab_mut().graphql_query = "q".into();
        s.tab_mut().graphql_variables = r#"{"id":1}"#.into();
        sync_graphql(&mut s);
        assert_eq!(
            s.tab().request.body,
            r#"{"query":"q","variables":{"id":1}}"#
        );
        s.tab_mut().graphql_variables = "  ".into();
        sync_graphql(&mut s);
        assert_eq!(s.tab().request.body, r#"{"query":"q"}"#);
        assert!(parse_graphql_variables("{oops").is_err());
    }

    #[test]
    fn reveal_a_variable_name_but_never_a_composite_secret() {
        assert!(is_reference("{{ api_token }}"));
        assert!(is_reference("{{café name}}"));
        assert!(!is_reference("{{name}}literal{{part}}"));
        assert!(!is_reference("{{name}} tail"));
        assert!(!is_reference("raw"));
    }
}
