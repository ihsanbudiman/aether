//! Compact modal views. State owns the drafts and executes all workspace mutations.
use crate::{State, fields, state::Dialog, ui::*};
use rune::Tx;

pub fn panel(s: &State, overlays: &mut Vec<El>) -> Option<El> {
    if let Some(progress) = s.workspace_progress() {
        return Some(
            col()
                .key("workspace-progress")
                .radius(11.)
                .fill(rgb(EDITOR))
                .border(1., rgb(OUTLINE))
                .px(28.)
                .py(20.)
                .child(bold(progress, 14., INK)),
        );
    }
    Some(match s.dialog {
        Dialog::None => return None,
        Dialog::Save | Dialog::Manage => request(s, overlays),
        Dialog::Folder => folder(s),
        Dialog::Options | Dialog::Method | Dialog::Console => crate::options::panel(s),
        Dialog::Bulk => crate::bulk::panel(s),
        Dialog::OAuth => crate::oauth::panel(s),
        Dialog::Responses => crate::responses::panel(s),
        Dialog::Delete => deletion(s),
        Dialog::Close | Dialog::Quit => unsaved(s),
        Dialog::UnsavedSecrets(action) => unsaved_secrets(s, action),
        Dialog::CredentialCleanup => frame(
            "Some credentials remain in the keyring",
            510.,
            hint("The workspace was deleted. Unlock the system keyring and retry to remove its remaining credentials."),
            Some(line(8.).children([
                secondary("Leave in keyring", State::leave_credentials).key("leave-credentials"),
                spacer(),
                primary("Retry removal", |s, _| s.retry_credential_cleanup()).key("retry-removal").autofocus(),
            ])),
        ),
        Dialog::Settings => crate::settings::panel(s),
        Dialog::Commands => commands(s),
        Dialog::Import => import(s),
        Dialog::Preview => preview(s),
        Dialog::ExportPicker => export_picker(s),
        Dialog::Export | Dialog::ExportEnvironment => export(s),
        Dialog::Environments => crate::environments::dialog(s),
        Dialog::NewWorkspace | Dialog::RenameWorkspace => workspace(s),
        Dialog::DeleteWorkspace => workspace_deletion(s),
        Dialog::Versions => s.version_panel(),
        Dialog::ChangeHistory => s.changes_panel(),
        Dialog::AddWorkspace
        | Dialog::Connections
        | Dialog::TeamReview
        | Dialog::TeamTrust
        | Dialog::TeamDisconnect(_)
        | Dialog::TeamPassword
        | Dialog::TeamCreateCollection
        | Dialog::TeamAccess
        | Dialog::TeamCreateKey => s.team_panel(),
        Dialog::OutdatedSave(deleted) => outdated_save(s, deleted),
        Dialog::Trash | Dialog::Purge => s.trash_panel(),
        Dialog::Recovery => {
            let row = s.recoveries.last()?;
            let r = &row.request;
            let original = if r.revision == 0 { "Untitled draft".into() }
                else if s.ws.requests.iter().any(|saved| saved.id == r.id) { format!("Based on saved revision {}", r.revision) }
                else { "Original no longer available".into() };
            let mut content = col().gap(8.).children([
                bold(&format!("{} · {}", r.method, r.name), 14., INK).truncate_middle(),
                hint(&format!("{} · {original}", r.folder)),
                hint(key_hint!("Restore opens a separate unsaved copy without sending. Close to decide later with ", "K", " → Recover drafts.")),
            ]);
            if row.omitted { content = content.child(label("Unsafe or inactive fields were omitted. Review before sending.", 12., WARNING).wrap_anywhere()); }
            frame("Recover unsaved request?", 500., content, Some(line(8.).children([
                secondary("Discard draft", |s| s.recover(false)), spacer(),
                primary("Restore as draft", |s, _| s.recover(true)).autofocus(),
            ])))
        }
        Dialog::ProtocolConnect(discover) => frame(
            "Confirm protocol destination", 480.,
            col().gap(8.).children([
                bold(&s.target, 14., WARNING).wrap_anywhere(),
                hint("Check this destination before sending headers, credentials or expanded variables."),
            ]),
            Some(line(8.).children([secondary("Cancel", State::dismiss).autofocus(), spacer(),
                primary("Continue", move |s, _| crate::protocols::confirm(s, discover))])),
        ),
        Dialog::Schema=>crate::schema::panel(s),
        Dialog::ProductionSchema | Dialog::ProductionSend | Dialog::ProductionRun(_) => production(s),
    })
}

pub(crate) fn action(control: El, name: &str, f: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    control
        .role("button")
        .label(name)
        .press_on_return()
        .focusable(true)
        .focus_ring(2., -1., rgb(PRIMARY))
        .on_press(move |s: &mut State, tx: &mut Tx| {
            tx.instant();
            f(s, tx);
        })
}

pub(crate) fn secondary(name: &str, f: impl Fn(&mut State) + 'static) -> El {
    action(button(name, None), name, move |s, _| f(s))
}

pub(crate) fn primary(name: &str, f: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    let control = line(6.)
        .h(25.)
        .px(9.)
        .radius(6.)
        .fill(rgb(PRIMARY))
        .hover_fill(rgb(PRIMARY_HOVER))
        .child(caption(name, 13., 550., ON_PRIMARY));
    action(control, name, f)
        .key("dialog-confirm")
        .focus_ring(2., -3., rgb(ON_PRIMARY))
}

/// A primary action that is not available yet: same shape, muted, inert.
pub(crate) fn primary_disabled(name: &str, why: &str) -> El {
    line(6.)
        .h(25.)
        .px(9.)
        .radius(6.)
        .fill(rgb(RAISED))
        .child(caption(name, 13., 550., DIM))
        .role("button")
        .label(name)
        .help(why)
        .disabled(true)
}

fn confirm(s: &mut State, tx: &mut Tx) {
    tx.instant();
    s.confirm(tx);
}

fn cancel() -> El {
    secondary("Cancel", |s| s.dismiss()).key("dialog-cancel")
}

pub(crate) fn footer(name: &str) -> El {
    line(8.)
        .justify_end()
        .children([cancel(), primary(name, confirm)])
}

pub(crate) fn frame(title: &str, width: f32, content: El, actions: Option<El>) -> El {
    let close = row()
        .size(24., 24.)
        .center()
        .radius(5.)
        .hover_fill(rgb(HOVER))
        .child(icon("x", 17., MUT));
    let head = line(10.)
        .h(40.)
        .pl(16.)
        .pr(11.)
        .border_sides([0., 0., 1., 0.], rgb(EDGE))
        .children([
            bold(title, 13., INK),
            spacer(),
            action(close, "Close dialog", |s, _| s.dismiss()),
        ]);
    col()
        .key(format!("panel-{title}"))
        .label(title)
        .w(width)
        .max_h(480.)
        .radius(11.)
        .fill(rgb(EDITOR))
        .border(1., rgb(OUTLINE))
        .border_layout()
        .shadow(24., 80., rgb(SHADOW).alpha(0.6))
        .clip_rounded(11.)
        .child(head)
        .child(
            col()
                .px(16.)
                .py(14.)
                .gap(16.)
                .child(content)
                .children(actions),
        )
}

pub(crate) fn hint(text: &str) -> El {
    label(text, 12., MUT).wrap_anywhere()
}

pub(crate) fn field(editor: El) -> El {
    line(8.)
        .h(30.)
        .px(10.)
        .radius(6.)
        .fill(rgb(WELL))
        .border(1., rgb(FIELD_EDGE))
        .focus_within_ring(2., -1., rgb(PRIMARY))
        .clip_rounded(6.)
        .child(editor)
}

pub(crate) fn named_field(name: &str, editor: El) -> El {
    col()
        .gap(5.)
        .child(caption(name, 12., 510., SOFT))
        .child(field(editor.on_submit(confirm)))
}

fn input(s: &State, name: &str, placeholder: &str) -> El {
    named_field(
        name,
        fields::input(s, "dialog-input", &s.input, placeholder, |s, v| s.input = v)
            .autofocus()
            .select_all_on_focus(s.dialog == Dialog::Save),
    )
}

fn checkbox(s: &State, name: &str) -> El {
    let mut mark = row()
        .size(14., 14.)
        .center()
        .radius(4.)
        .border(1., rgb(FIELD_EDGE));
    if s.check {
        mark = mark
            .fill(rgb(CHECKED))
            .child(icon("check", 11., ON_PRIMARY));
    }
    line(8.)
        .h(23.)
        .key("dialog-check")
        .label(name)
        .role("checkbox")
        .checked(s.check)
        .focusable(true)
        .press_on_return()
        .children([mark, label(name, 13., INK)])
        .on_press(|s: &mut State, tx: &mut Tx| {
            tx.instant();
            s.check = !s.check;
        })
}

/// Existing collections and folders to pick from; typing a new path in the
/// field next to it still creates folders on save.
fn folder_picker(s: &State, overlays: &mut Vec<El>) -> El {
    const KEY: &str = "dialog-folder-picker";
    let folders = crate::navigation::all_folders(s);
    let open = s.fields.menu == Some(KEY);
    let mut menu = rune_kit::Menu::new(KEY)
        .open(open)
        .placement(rune_kit::Placement::BottomEnd)
        .min_width(260.)
        .gutter(4.)
        .padding(4.)
        .trigger(action(
            line(6.)
                .h(29.)
                .px(10.)
                .radius(6.)
                .border(1., rgb(FIELD_EDGE))
                .hover_fill(rgb(HOVER))
                .key("dialog-folder-browse")
                .child(icon("folder", 14., MUT))
                .child(icon("down", 12., MUT)),
            "Choose a collection or folder",
            move |s, tx| {
                tx.instant();
                s.fields.menu = (!open).then_some(KEY);
            },
        ))
        .on_close_tx(|s: &mut State, tx| {
            tx.instant();
            s.fields.menu = None;
        });
    for path in folders {
        let depth = path.matches('/').count();
        let title = format!(
            "{}{}",
            "    ".repeat(depth),
            path.rsplit('/').next().unwrap_or(&path)
        );
        menu = menu.item(
            rune_kit::MenuItem::new(title).on_select_tx(move |s: &mut State, tx| {
                tx.instant();
                s.fields.menu = None;
                s.detail = path.clone();
                s.fields.clear();
            }),
        );
    }
    menu.build(crate::ui::neutral_kit(), overlays)
}

fn request(s: &State, overlays: &mut Vec<El>) -> El {
    let manage = s.dialog == Dialog::Manage;
    let folder = fields::input(
        s,
        "dialog-folder",
        &s.detail,
        "Collection / Folder",
        |s, v| s.detail = v,
    )
    .font(neutral_kit().ty.ui.lh(fields::LINE_HEIGHT));
    let mut content = col().gap(12.);
    let folder = if manage {
        content = content.child(bold(&s.input, 13., INK).truncate_middle());
        folder.autofocus().select_all_on_focus(true)
    } else {
        content = content.child(input(s, "Request name", "Request name"));
        folder
    };
    let folder = named_field("Collection and folder", folder);
    content = content.children([
        line(8.)
            .items_end()
            .child(folder.grow(1.).min_w(0.))
            .child(folder_picker(s, overlays)),
        hint("Pick a folder or type a path. Use / between folder names; missing folders are created."),
    ]);
    if !manage {
        let unsafe_fields = s.tab().draft().unsafe_fields();
        if !unsafe_fields.is_empty() {
            let names = col()
                .h((unsafe_fields.len().min(3) * 19) as f32)
                .scroll(Default::default())
                .children(
                    unsafe_fields
                        .iter()
                        .map(|name| mono(name, 12., WARNING).truncate()),
                );
            content = content.child(col().gap(5.).children([
                bold(
                    "Replace credentials with variable references or omit these fields",
                    12.,
                    WARNING,
                ),
                names,
                checkbox(s, "Omit these fields from the saved copy"),
            ]));
        }
        content = if let Some(link) = s.link() {
            content.child(hint(&format!(
                "Share this template with {}. Check the URL, headers and body for private values.",
                link.label()
            )))
        } else {
            content.child(hint(
                "Other values, including the URL and body, are saved as plain text on this device.",
            ))
        };
    }
    frame(
        if manage {
            "Move request"
        } else {
            "Save request"
        },
        510.,
        content,
        Some(footer(if manage { "Move" } else { s.team_save_label() })),
    )
}

fn outdated_save(s: &State, deleted: bool) -> El {
    let content = col().gap(9.).children([
        bold(&s.tab().request.name, 13., INK).truncate_middle(),
        hint(if deleted {
            "A teammate deleted this request."
        } else {
            "A teammate changed this request since you opened it."
        }),
    ]);
    let actions = if deleted {
        line(8.).children([
            secondary("Cancel", State::dismiss),
            spacer(),
            primary("Restore mine", |s, tx| s.overwrite_outdated(tx)),
        ])
    } else {
        line(8.).children([
            secondary("Cancel", State::dismiss),
            spacer(),
            secondary("Reload latest", |s| s.reload_outdated()),
            primary("Overwrite with mine", |s, tx| s.overwrite_outdated(tx)),
        ])
    };
    frame(
        if deleted {
            "Save deleted request?"
        } else {
            "Save outdated request?"
        },
        540.,
        content,
        Some(actions),
    )
}

fn folder(s: &State) -> El {
    let new = s.target.is_empty();
    let title = if new { "New collection" } else { "Move folder" };
    let content = col().gap(8.).children([
        input(
            s,
            if new {
                "Collection name"
            } else {
                "Destination path"
            },
            "Accounts/Users",
        ),
        hint(if new {
            "Use / to create nested folders."
        } else {
            "Include the folder name at the end of the destination path."
        }),
    ]);
    frame(
        title,
        470.,
        content,
        Some(footer(if new { "Create" } else { "Move" })),
    )
}

fn workspace(s: &State) -> El {
    let new = s.dialog == Dialog::NewWorkspace;
    let content = col().gap(8.).children([
        named_field(
            "Workspace name",
            fields::input(s, "dialog-input", &s.input, "Team API", |s, v| s.input = v)
                .autofocus()
                .select_all_on_focus(!new),
        ),
        hint(if new {
            "A workspace has its own collections, environments, history and saved examples."
        } else {
            "Only the name changes. Collections and environments stay as they are."
        }),
    ]);
    frame(
        if new {
            "New workspace"
        } else {
            "Rename workspace"
        },
        440.,
        content,
        Some(footer(if new { "Create" } else { "Rename" })),
    )
}

fn workspace_deletion(s: &State) -> El {
    let content = col().gap(9.).children([
        bold(&s.target, 13., INK).truncate_middle(),
        hint(
            "This permanently deletes the workspace's collections, environments, history, \
             saved examples and keyring secrets. This cannot be undone.",
        ),
    ]);
    let actions = line(8.).justify_end().children([
        cancel().autofocus(),
        primary("Delete workspace", confirm)
            .fill(rgb(WARNING))
            .hover_fill(rgb(WARNING_HOVER)),
    ]);
    frame("Delete workspace?", 460., content, Some(actions))
}

fn deletion(s: &State) -> El {
    let content = col().gap(9.).children([
        bold(&s.target, 13., INK).truncate_middle().help(&s.target),
        hint(if s.detail.is_empty() {
            "This moves the folder, its requests, versions and linked examples to Trash."
        } else {
            "This moves the request, its versions and linked examples to Trash."
        }),
        hint(key_hint!(
            "Use Undo right away or open Trash with ",
            "K",
            " to restore later."
        )),
    ]);
    let actions = line(8.).justify_end().children([
        cancel().autofocus(),
        primary("Move to Trash", confirm)
            .fill(rgb(WARNING))
            .hover_fill(rgb(WARNING_HOVER)),
    ]);
    frame("Move to Trash?", 460., content, Some(actions))
}

/// Only inspect the literal authority. Expanding a template could put secret
/// values in the dialog, even when the variable is part of a hostname.
fn literal_origin(template: &str) -> Option<String> {
    let (scheme, rest) = template.trim().split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.is_empty()
        || authority.contains(['{', '}', '\\'])
        || authority.contains(char::is_whitespace)
    {
        return None;
    }
    let url = url::Url::parse(&format!("{scheme}://{authority}")).ok()?;
    matches!(url.scheme(), "http" | "https").then(|| url.origin().ascii_serialization())
}

fn production(s: &State) -> El {
    let env = &s.ws.environments[s.ws.selected].name;
    let (message, proceed) = match s.dialog {
        Dialog::ProductionSchema => (
            "Fetching the GraphQL schema sends a POST with the current HTTP credentials.".into(),
            "Fetch schema",
        ),
        Dialog::ProductionRun(count) => (
            format!(
                "This run includes writes and will send up to {count} requests. Review the selected requests before running."
            ),
            "Run collection",
        ),
        _ => (
            format!("{} may change data on this server.", s.tab().request.method),
            "Send request",
        ),
    };
    let mut content = col().gap(10.).child(
        line(8.).child(icon("warn", 17., WARNING)).child(
            bold(env, 14., WARNING)
                .min_w(0.)
                .truncate_middle()
                .help(env),
        ),
    );
    if !matches!(s.dialog, Dialog::ProductionRun(_)) {
        content = content.child(match literal_origin(&s.tab().request.url) {
            Some(origin) => mono(&origin, 13., INK).wrap_anywhere(),
            None => hint("The destination is hidden. Check the URL and environment variables before continuing."),
        });
    }
    let actions = line(8.).children([
        primary("Cancel", |s, _| s.dismiss()).autofocus(),
        spacer(),
        secondary(proceed, |s| s.confirm_production()),
    ]);
    frame(
        "Confirm production request",
        480.,
        content.child(hint(&message)),
        Some(actions),
    )
}

fn unsaved_secrets(s: &State, leave: crate::state::Leave) -> El {
    use crate::state::Leave;
    let discard = match leave {
        Leave::Quit => "Quit without saving",
        Leave::Create | Leave::Switch => "Switch without saving",
        Leave::Delete => "Continue deletion",
        Leave::Restart => "Restart without saving",
    };
    let mut actions = line(8.).children([
        secondary("Keep editing", State::dismiss).autofocus(),
        spacer(),
        action(button(discard, None), discard, State::leave_without_secrets).key("discard-secrets"),
    ]);
    let content = if s.owns_workspace() {
        actions = actions.child(primary("Retry", |s, _| s.retry_secrets()).key("retry-secrets"));
        col().gap(8.).children([
            hint("The system keyring is unavailable. Leaving this workspace discards unsaved secrets and may leave old credentials in the keyring."),
            hint("Unlock the keyring and retry to save your changes."),
        ])
    } else {
        col().child(hint("This session is read-only. Leaving or reopening this workspace discards the secrets you entered."))
    };
    frame(
        "Secret changes couldn’t be saved",
        550.,
        content,
        Some(actions),
    )
}

fn unsaved(s: &State) -> El {
    let quit = s.dialog == Dialog::Quit;
    let viewer = s.is_viewer();
    if s.grpc_active() {
        let kind = if s.tab().grpc.as_ref().unwrap().is_socket() {
            "WebSocket"
        } else {
            "gRPC"
        };
        let (title, text, discard) = if viewer {
            (
                if quit {
                    "Quit with local changes?"
                } else {
                    "Discard local changes?"
                },
                "You have Viewer access to this workspace. Closing will discard your local tweaks.",
                if quit { "Discard and quit" } else { "Discard" },
            )
        } else if quit {
            (
                "Quit with unsaved changes?",
                "Quitting discards all unsaved changes, including drafts and session messages.",
                "Discard and quit",
            )
        } else {
            (
                "Close this session?",
                "Closing ends the session and discards its draft and messages. This cannot be undone.",
                "Discard and close",
            )
        };
        let mut actions = line(8.).children([
            primary("Keep editing", |s, _| s.cancel_closing()).autofocus(),
            spacer(),
            action(button(discard, None), discard, confirm).key("dialog-discard"),
        ]);
        if !viewer && s.tab().edited() {
            actions = actions.child(primary(s.team_save_label(), |s, tx| {
                s.save_before_close(tx)
            }));
        }
        let content = col().gap(7.).children([
            bold(
                &format!("{kind} · Messages and connections are temporary"),
                13.,
                INK,
            ),
            hint(text),
        ]);
        return frame(title, 480., content, Some(actions));
    }
    let title = if viewer {
        if quit {
            "Quit with local changes?"
        } else {
            "Discard local changes?"
        }
    } else if quit {
        "Quit with unsaved changes?"
    } else {
        "Save changes before closing?"
    };
    let text = if viewer {
        "You have Viewer access to this workspace. Closing will discard your local tweaks."
    } else if quit {
        "There are unsaved changes in this workspace."
    } else if s.config().is_some() {
        "Closing without saving will discard these settings."
    } else {
        "Closing without saving will discard your changes to this request."
    };
    let discard = if quit { "Discard and quit" } else { "Discard" };
    let actions = line(8.).children([
        secondary("Keep editing", |s| s.cancel_closing()).autofocus(),
        spacer(),
        action(button(discard, None), discard, confirm).key("dialog-discard"),
    ]);
    let actions = if viewer {
        actions
    } else {
        actions.child(primary(s.team_save_label(), |s, tx| {
            s.save_before_close(tx)
        }))
    };
    let content = col().gap(7.).children([
        bold(
            s.config().map_or(&s.tab().request.name, |c| &c.path),
            13.,
            INK,
        )
        .truncate_middle(),
        hint(text),
    ]);
    frame(title, 480., content, Some(actions))
}

const COMMANDS: [(&str, &str, &str); 45] = [
    ("New request", "plus", key_hint!("T")),
    ("Save", "save", key_hint!("S")),
    ("Send or cancel", "arrow", key_hint!("Enter")),
    ("Run collection", "play", key_hint!("Enter")),
    ("Cancel run", "x", "Esc"),
    ("Import", "import", key_hint!("I")),
    ("Environments", "sliders", key_hint!("E")),
    ("Collection runner", "play", key_hint!("R")),
    ("Find response", "search", key_hint!("F")),
    ("History", "history", ""),
    ("Reopen closed request", "history", key_hint!("Shift+T")),
    ("Open local example", "local", ""),
    ("New GraphQL request", "code", ""),
    ("New gRPC request", "protocol", ""),
    ("New WebSocket request", "socket", ""),
    ("New collection", "collection", ""),
    ("New workspace", "plus", ""),
    ("Connect server", "plus", ""),
    ("Connections", "collection", ""),
    ("New shared collection", "collection", ""),
    ("Collection access", "collection", ""),
    ("Change server password", "lock", ""),
    ("Change history", "history", ""),
    ("Settings", "settings", ""),
    ("Recover drafts", "history", ""),
    ("Request versions", "history", ""),
    ("Trash", "history", ""),
    ("Move request to Trash", "history", ""),
    ("Saved examples", "bookmark", ""),
    ("Export", "code", ""),
    ("Export Postman environment", "sliders", ""),
    ("OAuth 2.0", "lock", ""),
    ("Bulk edit", "code", ""),
    ("Select requests", "select", ""),
    ("Undo organization change", "history", ""),
    ("Send and download", "arrow", ""),
    ("Appearance: System", "settings", ""),
    ("Appearance: Light", "settings", ""),
    ("Appearance: Dark", "settings", ""),
    ("Request settings", "sliders", ""),
    ("Console", "terminal", ""),
    ("Protocols", "protocol", ""),
    ("Toggle sidebar", "panel", key_hint!("B")),
    ("Response timings", "clock", key_hint!("Shift+I")),
    ("GraphQL schema", "code", key_hint!("J")),
];

#[derive(Clone)]
enum Destination {
    Command(&'static str),
    Request(String),
    Folder(String),
    Environment(usize),
    Workspace(String),
}
impl Destination {
    fn open(&self, s: &mut State, tx: &mut Tx) {
        tx.instant();
        s.dismiss();
        match self {
            Self::Command(name) => s.command(name, tx),
            Self::Request(id) => s.open(id),
            Self::Folder(path) => s.open_config(path),
            Self::Environment(i) => {
                s.ws.selected = *i;
                s.persist();
                s.notify("Environment switched.");
            }
            Self::Workspace(id) => {
                s.switch_workspace(id);
            }
        }
    }
}
fn results(s: &State) -> Vec<(String, &'static str, String, Destination)> {
    let needle = s.input.trim().to_lowercase();
    let mut rows: Vec<_> = COMMANDS
        .into_iter()
        .filter(|(name, _, _)| s.offers_command(name))
        .filter(|(name, _, _)| name.to_lowercase().contains(&needle))
        .map(|(name, glyph, key)| (name.into(), glyph, key.into(), Destination::Command(name)))
        .collect();
    if !needle.is_empty() {
        for r in
            s.ws.requests
                .iter()
                .filter(|r| {
                    [r.name.as_str(), r.search_endpoint(), &r.folder, &r.method]
                        .iter()
                        .any(|v| v.to_lowercase().contains(&needle))
                })
                .take(100)
        {
            rows.push((
                format!("{}  {}", r.method, r.name),
                "arrow",
                r.folder.clone(),
                Destination::Request(r.id.clone()),
            ));
        }
        for path in crate::navigation::all_folders(s)
            .into_iter()
            .filter(|p| p.to_lowercase().contains(&needle))
            .take(80)
        {
            rows.push((
                path.clone(),
                "folder",
                "Open settings".into(),
                Destination::Folder(path),
            ));
        }
        for (i, env) in
            s.ws.environments
                .iter()
                .enumerate()
                .filter(|(_, e)| e.name.to_lowercase().contains(&needle))
        {
            rows.push((
                env.name.clone(),
                "sliders",
                "Switch environment".into(),
                Destination::Environment(i),
            ));
        }
        for w in s
            .workspaces
            .iter()
            .filter(|w| w.id != s.workspace_id() && w.name.to_lowercase().contains(&needle))
        {
            rows.push((
                s.team_label(&w.id).unwrap_or_else(|| w.name.clone()),
                "collection",
                "Switch workspace".into(),
                Destination::Workspace(w.id.clone()),
            ));
        }
    }
    rows
}
pub fn navigate(s: &mut State, key: rune::Key, tx: &mut Tx) -> bool {
    let rows = results(s);
    let n = rows.len();
    if n == 0 {
        return false;
    }
    match key {
        rune::Key::Up => s.command_index = (s.command_index + n - 1) % n,
        rune::Key::Down => s.command_index = (s.command_index + 1) % n,
        rune::Key::Enter => {
            rows[s.command_index.min(n - 1)].3.open(s, tx);
            return true;
        }
        _ => return false,
    }
    tx.instant();
    tx.scroll_into_view(format!("command-{}", s.command_index));
    true
}
fn commands(s: &State) -> El {
    let query = fields::input_tx(
        s,
        "command-query",
        &s.input,
        "Search requests, folders, environments and commands",
        |s, v, tx| {
            s.input = v;
            s.command_index = 0;
            tx.scroll_to_instant("command-list", 0., 0.);
        },
    )
    .autofocus();
    let mut items = col()
        .gap(2.)
        .key("command-list")
        .h(308.)
        .scroll(Default::default());
    let rows = results(s);
    if rows.is_empty() {
        items = items.child(
            col()
                .center()
                .h_full()
                .gap(6.)
                .child(bold("No matches", 15., INK))
                .child(hint("Try a request name, method or folder."))
                .child(action(
                    button("Clear search", Some("x")).mt(6.),
                    "Clear search",
                    |s, tx| {
                        s.input.clear();
                        s.command_index = 0;
                        tx.focus("command-query", true);
                    },
                )),
        );
    }
    for (i, (name, glyph, detail, dest)) in rows.into_iter().enumerate() {
        let mut control = line(9.)
            .h(29.)
            .px(9.)
            .radius(5.)
            .key(format!("command-{i}"))
            .hover_fill(rgb(HOVER))
            .children([
                icon(glyph, 15., if i == s.command_index { PRIMARY } else { MUT }),
                label(&name, 13., INK)
                    .grow(1.)
                    .min_w(0.)
                    .truncate()
                    .help(&name),
                if matches!(dest, Destination::Command(_)) && !detail.is_empty() {
                    keycap(&detail)
                } else {
                    label(&detail, 12., MUT)
                        .max_w(175.)
                        .truncate_middle()
                        .help(&detail)
                },
            ]);
        if i == s.command_index {
            control = control.fill(rgb(ROW_SELECTED));
        }
        items = items.child(action(control, &name, move |s, tx| dest.open(s, tx)));
    }
    frame(
        "Quick search",
        540.,
        col().gap(9.).children([
            field(query),
            items,
            line(6.)
                .pt(9.)
                .border_sides([1., 0., 0., 0.], rgb(EDGE))
                .child(icon("up", 14., MUT))
                .child(icon("down", 14., MUT))
                .child(label("Navigate", 12., MUT))
                .child(spacer())
                .child(keycap("Enter"))
                .child(label("Select", 12., MUT))
                .child(keycap("Esc").ml(10.))
                .child(label("Close", 12., MUT)),
        ]),
        None,
    )
}
fn text_box(content: El) -> El {
    col()
        .h(218.)
        .padding(10.)
        .radius(6.)
        .fill(rgb(WELL))
        .border(1., rgb(OUTLINE))
        .child(
            col()
                .grow(1.)
                .min_h(0.)
                .scroll(Default::default())
                .child(content),
        )
}

fn import(s: &State) -> El {
    let area = fields::multiline(
        s,
        "import-text",
        &s.input,
        "Paste cURL, OpenAPI 3.x JSON, Postman Collection v2.1 or environment JSON",
        |s, v| s.input = v,
    )
    .autofocus();
    let content = col().gap(10.).children([
        line(12.)
            .child(secondary("Choose file…", crate::transfer::choose_import))
            .child(hint("Review changes before importing. Scripts never run.")),
        text_box(area),
        hint("Use variable references instead of pasting credentials."),
    ]);
    frame("Import", 650., content, Some(footer("Preview")))
}

fn preview(s: &State) -> El {
    let Some(data) = &s.preview else {
        return frame(
            "Review import",
            480.,
            hint("No requests to preview."),
            Some(line(0.).justify_end().child(cancel())),
        );
    };
    const PAGE: usize = 50;
    let count = data.requests.len();
    let warnings = data.warnings.len();
    let folders = data.folders.len();
    let variables = data
        .environment
        .as_ref()
        .map_or(0, |env| env.variables.len());
    let total = warnings + count + folders + variables;
    let pages = total.div_ceil(PAGE).max(1);
    let page = s.import_page.min(pages - 1);
    let start = page * PAGE;
    let end = (start + PAGE).min(total);
    // Slice before building elements. Folder rows include parents and empty folders.
    let visible = |offset: usize, len: usize| {
        start.saturating_sub(offset).min(len)..end.saturating_sub(offset).min(len)
    };
    let mut items = col().gap(6.);
    for i in visible(0, warnings) {
        items = items.child(
            label(&data.warnings[i], 12., WARNING)
                .wrap_anywhere()
                .key(format!("warning-{i}")),
        );
    }
    let (title, summary, note, action) = if let Some(env) = &data.environment {
        for i in visible(warnings, variables) {
            let v = &env.variables[i];
            items = items.child(
                line(8.)
                    .key(format!("import-var-{i}"))
                    .child(mono(&v.name, 12., INK).truncate())
                    .child(spacer())
                    .child(label(
                        if v.secret {
                            "Secret · cleared"
                        } else {
                            "Plain text"
                        },
                        12.,
                        MUT,
                    )),
            );
        }
        (
            "Review environment",
            format!(
                "{variables} variables   ·   {warnings} warnings   ·   {}",
                env.name
            ),
            "Import creates a new environment. Plain text values are saved locally.",
            "Import",
        )
    } else {
        for i in visible(warnings, count) {
            let r = &data.requests[i];
            items = items.child(
                line(8.)
                    .key(format!("import-item-{i}"))
                    .h(23.)
                    .child(mono(&r.method, 12., method_color(&r.method)).w(58.))
                    .child(label(&r.name, 13., INK).truncate())
                    .child(spacer())
                    .child(label(&r.folder, 12., MUT).max_w(250.).truncate_middle()),
            );
        }
        for i in visible(warnings + count, folders) {
            items = items.child(
                line(8.)
                    .key(format!("preview-folder-{i}"))
                    .h(24.)
                    .child(icon("folder", 14., MUT))
                    .child(label(&data.folders[i], 13., SOFT).truncate_middle()),
            );
        }
        let examples: usize = data.examples.values().map(Vec::len).sum();
        let (note, action) = if folders > 0 {
            (
                "Import saves all requests and folders. Unmarked values are stored as plain text.",
                "Import",
            )
        } else if count > 1 {
            (
                "All requests open as unsaved drafts. Review them before sending.",
                "Open drafts",
            )
        } else {
            (
                "The request opens as an unsaved draft. Review it before sending.",
                "Open draft",
            )
        };
        (
            "Review import",
            format!(
                "{count} request{}   ·   {folders} folder{}   ·   {examples} examples   ·   {warnings} warning{}",
                if count == 1 { "" } else { "s" },
                if folders == 1 { "" } else { "s" },
                if warnings == 1 { "" } else { "s" }
            ),
            note,
            action,
        )
    };
    let content = col().gap(10.).children([
        bold(&summary, 13., INK).truncate(),
        text_box(items).key(format!("import-page-{page}")),
        hint(note),
    ]);
    let mut buttons = line(8.);
    if pages > 1 {
        let jump = |name: &str, key: &str, target: usize| {
            secondary(name, move |s| s.import_page = target)
                .key(key)
                .disabled(page == target)
        };
        if pages > 2 {
            buttons = buttons.child(jump("First", "import-first", 0));
        }
        buttons = buttons
            .child(jump("Previous", "import-previous", page.saturating_sub(1)))
            .child(label(&format!("Page {} of {pages}", page + 1), 12., MUT))
            .child(jump("Next", "import-next", (page + 1).min(pages - 1)));
        if pages > 2 {
            buttons = buttons.child(jump("Last", "import-last", pages - 1));
        }
        let requests_page = warnings / PAGE;
        if count > 0 && requests_page > 1 && requests_page < pages - 1 {
            buttons = buttons.child(jump("Requests", "import-requests", requests_page));
        }
    }
    buttons = buttons.child(spacer()).child(cancel());
    if data.environment.is_some() || count > 0 || folders > 0 {
        buttons = buttons.child(primary(action, confirm));
    }
    frame(title, 650., content, Some(buttons))
}

fn export_picker(s: &State) -> El {
    let mut items = col().gap(4.);
    if !s.grpc_active() && s.config().is_none() {
        items = items.child(secondary("Current request", State::export_postman_request));
    }
    items = items.child(secondary("Selected environment", State::export_environment));
    let mut collections = col().gap(4.);
    for path in crate::navigation::all_folders(s)
        .into_iter()
        .filter(|p| !p.contains('/'))
    {
        let row = line(8.)
            .h(28.)
            .px(6.)
            .radius(5.)
            .hover_fill(rgb(HOVER))
            .child(icon("collection", 15., MUT))
            .child(label(&path, 13., INK).truncate());
        let name = format!("Export {path}");
        collections = collections.child(action(row, &name, move |s, _| s.export_collection(&path)));
    }
    let content = col().gap(10.).children([
        bold("Saved collections", 13., INK),
        text_box(collections),
        items,
    ]);
    frame("Export to Postman", 420., content, None)
}

fn selected_export(s: &State) -> &str {
    if s.check { &s.detail } else { &s.input }
}

fn export(s: &State) -> El {
    let option = |name: &str, postman: bool| {
        action(tab(name, s.check == postman, None), name, move |s, _| {
            s.check = postman
        })
    };
    let environment = s.dialog == Dialog::ExportEnvironment;
    let mut options = line(19.)
        .h(30.)
        .border_sides([0., 0., 1., 0.], rgb(EDGE))
        .children((s.target.is_empty() && !environment).then(|| option("cURL", false)))
        .child(option(
            if environment {
                "Postman environment"
            } else {
                "Postman Collection v2.1"
            },
            true,
        ));
    if s.check && !environment {
        options = options.child(spacer()).child(secondary(
            if s.include_examples {
                "Exclude examples"
            } else {
                "Include examples"
            },
            |s| {
                s.include_examples = !s.include_examples;
                s.refresh_export();
            },
        ));
    }
    if s.check && s.responses.exporting() {
        return frame(
            "Export",
            650.,
            col()
                .gap(10.)
                .child(options)
                .child(text_box(label("Loading examples…", 13., MUT))),
            Some(
                line(8.)
                    .justify_end()
                    .child(secondary("Close", |s| s.dismiss())),
            ),
        );
    }
    let text = mono(selected_export(s), 12., SOFT)
        .wrap_anywhere()
        .selectable(true);
    let content = col().gap(10.).children([
        options,
        text_box(text).key(if s.check {
            "postman-export"
        } else {
            "curl-export"
        }),
        hint(if environment {
            "Secret values are blank. Review plain text values before sharing."
        } else {
            "Known credentials are redacted. Review URLs and bodies before sharing."
        }),
        hint(if environment {
            "Only the selected environment is included."
        } else if s.include_examples && s.check {
            "Review example bodies for personal data before sharing."
        } else if !s.target.is_empty() {
            "Only saved items in the selected collection or folder are included."
        } else if s.check {
            "Only the active request and its parent settings are included."
        } else {
            "This command exports the active request. Replace placeholders before running it."
        }),
    ]);
    let actions = line(8.).justify_end().children([
        secondary("Close", |s| s.dismiss()),
        secondary("Save to file…", crate::transfer::save_file),
        primary("Copy", |s, tx| {
            tx.copy(selected_export(s).to_owned());
            s.notify("Export copied to clipboard");
        }),
    ]);
    frame("Export", 650., content, Some(actions))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirmation_only_shows_literal_http_origins() {
        assert_eq!(
            literal_origin("https://user:pass@api.test:8443/private/{{id}}?token=secret#fragment")
                .as_deref(),
            Some("https://api.test:8443")
        );
        assert_eq!(
            literal_origin("http://[::1]:3000/path").as_deref(),
            Some("http://[::1]:3000")
        );
        for url in [
            "{{base_url}}/users",
            "https://{{secret}}.test/",
            "https:///private",
            "file:///tmp/private",
            "https://user\\@host",
        ] {
            assert_eq!(literal_origin(url), None);
        }
    }
}
