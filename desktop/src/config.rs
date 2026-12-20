//! Collection and folder workbench tabs, separate from live request drafts.
use crate::{
    State,
    editor::{self, AuthTarget},
    fields,
    state::{Dialog, TreeItem},
    ui::*,
};
use model::{Auth, FolderAuth, FolderDetails, Workspace};
use rune::Tx;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Section {
    Overview,
    Authorization,
    Variables,
    Scripts,
}

pub struct Config {
    pub path: String,
    pub name: String,
    pub section: Section,
    pub auth: FolderAuth,
    pub details: FolderDetails,
}
fn leaf(path: &str) -> &str {
    path.rsplit('/').next().unwrap()
}
fn saved_auth(ws: &Workspace, path: &str) -> FolderAuth {
    ws.folder_auth
        .get(path)
        .cloned()
        .unwrap_or_else(|| FolderAuth {
            scheme: if path.contains('/') {
                Auth::Inherit
            } else {
                Auth::None
            },
            ..Default::default()
        })
}
impl Config {
    fn new(ws: &Workspace, path: &str) -> Self {
        Self {
            path: path.into(),
            name: leaf(path).into(),
            section: Section::Overview,
            auth: saved_auth(ws, path),
            details: ws.folder_details.get(path).cloned().unwrap_or_default(),
        }
    }
    pub fn dirty(&self, ws: &Workspace) -> bool {
        self.name != leaf(&self.path)
            || self.auth != saved_auth(ws, &self.path)
            || ws.folder_details.get(&self.path).map_or_else(
                || self.details != FolderDetails::default(),
                |d| d != &self.details,
            )
    }
}
impl State {
    pub(crate) fn sync_configs(&mut self, next: &Workspace) -> Result<(), String> {
        if self.configs.is_empty() {
            return Ok(());
        }
        let changed = |path: &str| {
            self.ws.folder_ids.get(path) != next.folder_ids.get(path)
                || self.ws.folder_auth.get(path) != next.folder_auth.get(path)
                || self.ws.folder_details.get(path) != next.folder_details.get(path)
        };
        if self
            .configs
            .iter()
            .any(|c| changed(&c.path) && c.dirty(&self.ws))
        {
            return Err("Save or close the edited folder settings to apply team updates.".into());
        }
        let active = self.active_config.take();
        for (index, mut config) in std::mem::take(&mut self.configs).into_iter().enumerate() {
            if changed(&config.path) {
                let id = self.ws.folder_ids.get(&config.path);
                let Some((path, _)) = next.folder_ids.iter().find(|(_, new)| Some(*new) == id)
                else {
                    continue;
                };
                let section = config.section;
                config = Config::new(next, path);
                if section != Section::Variables || !path.contains('/') {
                    config.section = section;
                }
            }
            if active == Some(index) {
                self.active_config = Some(self.configs.len());
            }
            self.configs.push(config);
        }
        Ok(())
    }

    pub fn config(&self) -> Option<&Config> {
        self.active_config.and_then(|i| self.configs.get(i))
    }
    pub fn config_mut(&mut self) -> &mut Config {
        &mut self.configs[self.active_config.unwrap()]
    }
    pub fn open_config(&mut self, path: &str) {
        self.reveal(path);
        self.open_config_tab(path);
    }

    /// A visible tree row can open its workbench without changing expansion.
    pub(crate) fn open_config_tab(&mut self, path: &str) {
        let index = self
            .configs
            .iter()
            .position(|c| c.path == path)
            .unwrap_or_else(|| {
                self.configs.push(Config::new(&self.ws, path));
                self.configs.len() - 1
            });
        self.active_config = Some(index);
        self.runner_view = false;
        self.fields.clear();
        self.notice.clear();
    }
    pub fn close_config(&mut self, i: usize) {
        if self.configs[i].dirty(&self.ws) {
            self.active_config = Some(i);
            self.show(Dialog::Close);
        } else {
            self.remove_config(i)
        }
    }
    pub fn remove_config(&mut self, i: usize) {
        self.configs.remove(i);
        self.active_config = match self.active_config {
            Some(j) if j == i => None,
            Some(j) if j > i => Some(j - 1),
            other => other,
        };
        self.fields.clear();
    }
    pub fn save_config(&mut self) -> bool {
        if !self.can_change_team() {
            return false;
        }
        let Some(c) = self.config() else { return false };
        let name = c.name.trim();
        if name.is_empty()
            || name.contains('/')
            || name.contains(char::is_control)
            || matches!(name, "." | "..")
        {
            self.notify("Enter a name without slashes or path segments.");
            return false;
        }
        if !c.auth.valid() {
            self.config_mut().section = Section::Authorization;
            self.notify(
                "Use {{variable}} for credentials and Basic usernames. API keys also need a name.",
            );
            return false;
        }
        if c.details.scripts.pre.len() > 16384 || c.details.scripts.post.len() > 16384 {
            self.notify("Each local script is limited to 16 KiB.");
            return false;
        }
        let mut names = std::collections::HashSet::new();
        for (name, value) in &c.details.variables {
            let name = name.trim();
            if name.is_empty() && value.is_empty() {
                continue;
            }
            if name.is_empty() || name.contains(['{', '}']) || !names.insert(name) {
                self.config_mut().section = Section::Variables;
                self.notify("Use unique variable names without braces.");
                return false;
            }
            if model::sensitive(name) && !value.is_empty() {
                self.config_mut().section = Section::Variables;
                self.notify("Store credentials as secret variables in Environments.");
                return false;
            }
        }
        let old = c.path.clone();
        let path = old
            .rsplit_once('/')
            .map_or_else(|| name.to_owned(), |(parent, _)| format!("{parent}/{name}"));
        if !self.change_folder(&old, &path) {
            return false;
        }
        let renamed = path != old;
        self.add_folder(&path);
        let c = self.config_mut();
        c.name = leaf(&path).into();
        for (key, _) in &mut c.details.variables {
            *key = key.trim().into();
        }
        c.details.variables.retain(|(k, _)| !k.is_empty());
        let details = c.details.clone();
        let auth = c.auth.clone();
        if details == FolderDetails::default() {
            self.ws.folder_details.remove(&path);
        } else {
            self.ws.folder_details.insert(path.clone(), details);
        }
        if auth.scheme == Auth::Inherit {
            self.ws.folder_auth.remove(&path);
        } else {
            self.ws.folder_auth.insert(path, auth);
        }
        self.persist();
        if renamed {
            self.notify_undo("Folder renamed. Other settings saved.");
        } else {
            self.notice.clear();
        }
        true
    }
}

fn action(el: El, title: &str, f: impl Fn(&mut State) + 'static) -> El {
    el.role("button")
        .label(title)
        .focusable(true)
        .press_on_return()
        .focus_ring(1., -1., rgb(MUT))
        .on_press(move |s: &mut State, tx: &mut Tx| {
            tx.instant();
            f(s)
        })
}
fn field(input: El) -> El {
    line(4.)
        .h(29.)
        .grow(1.)
        .min_w(0.)
        .px(8.)
        .radius(5.)
        .fill(rgb(EDITOR))
        .border(1., rgb(EDGE))
        .focus_within_ring(1., -1., rgb(FOCUS))
        .child(input)
}
pub fn page(s: &State, c: &Config, overlays: &mut Vec<El>) -> El {
    let nested = c.path.contains('/');
    let mut head =
        line(8.)
            .h(43.)
            .child(icon(if nested { "folder" } else { "collection" }, 16., MUT));
    if let Some((parent, _)) = c.path.rsplit_once('/') {
        let path = parent.to_owned();
        head = head
            .child(action(
                label(&parent.replace('/', " / "), 13., MUT)
                    .truncate_middle()
                    .max_w_frac(0.35),
                "Open parent",
                move |s| s.open_config(&path),
            ))
            .child(label("/", 13., DIM))
    }
    let title = fields::input(s, "config-name", &c.name, "Name", |s, v| {
        s.config_mut().name = v
    })
    .select_all_on_focus(true)
    .on_submit(|s: &mut State, tx| {
        tx.instant();
        s.save_config();
    });
    let export_path = c.path.clone();
    head = head
        .child(
            line(0.)
                .grow(1.)
                .min_w(0.)
                .h(28.)
                .px(5.)
                .radius(4.)
                .hover_fill(rgb(HOVER))
                .focus_within_ring(1., -1., rgb(FOCUS))
                .child(title),
        )
        .child(action(
            button("Run", Some("play")),
            "Run collection",
            State::run_collection,
        ))
        .child(action(
            button("Export", Some("code")),
            "Export collection",
            move |s| s.export_collection(&export_path),
        ))
        .child(if s.is_viewer() {
            line(4.)
                .h(26.)
                .px(8.)
                .radius(5.)
                .fill(rgb(WELL))
                .border(1., rgb(EDGE))
                .key("viewer-readonly")
                .child(caption("Read-only", 12., 500., MUT))
                .help("Viewer access — folder settings are read-only.")
        } else {
            action(
                button("Save", Some("save")).help(key_hint!("Save changes  ", "S")),
                "Save changes",
                |s| {
                    s.save_config();
                },
            )
        });
    let mut tabs = line(20.).h(33.).border_sides([0., 0., 1., 0.], rgb(EDGE));
    for (section, title) in [
        (Section::Overview, "Overview"),
        (Section::Authorization, "Authorization"),
        (Section::Variables, "Variables"),
        (Section::Scripts, "Scripts"),
    ] {
        if nested && matches!(section, Section::Variables | Section::Scripts) {
            continue;
        }
        let extra = (section == Section::Variables && !c.details.variables.is_empty())
            .then(|| badge(&c.details.variables.len().to_string()));
        tabs = tabs.child(action(
            tab(title, section == c.section, extra),
            title,
            move |s| s.config_mut().section = section,
        ));
    }
    let body = match c.section {
        Section::Overview => overview(s, c),
        Section::Scripts => {
            let mut body=col().gap(8.).child(label("Saved collection scripts run before and after each request, including subfolders. Use variables for secrets.",12.,MUT).wrap_anywhere());
            for (post, key, title, source) in [
                (
                    false,
                    "collection-pre",
                    "Before request script",
                    &c.details.scripts.pre,
                ),
                (
                    true,
                    "collection-post",
                    "After response script",
                    &c.details.scripts.post,
                ),
            ] {
                body = body.child(bold(title, 12., INK)).child(
                    fields::multiline(s, key, source, "Local script", move |s, value| {
                        let scripts = &mut s.config_mut().details.scripts;
                        if post {
                            scripts.post = value;
                        } else {
                            scripts.pre = value;
                        }
                    })
                    .min_h(92.)
                    .px(8.)
                    .py(6.)
                    .fill(rgb(WELL))
                    .border(1., rgb(EDGE))
                    .radius(5.),
                );
            }
            body
        }
        Section::Variables => variables(s, c),
        Section::Authorization => {
            let help = match c.auth.scheme {
                Auth::Basic => "Use {{username}} and {{password}} from Environments.",
                Auth::Query => "Use a variable reference. Query credentials appear in the URL.",
                Auth::Bearer | Auth::Header => {
                    "Use a variable such as {{api_token}}. Store its secret value in Environments."
                }
                _ => "Requests and subfolders set to inherit will follow this setting.",
            };
            col()
                .gap(13.)
                .child(editor::authorization(s, AuthTarget::Folder, &[], overlays))
                .child(label(help, 12., MUT).wrap_anywhere())
                .child(line(0.).child(action(
                    button("Environments", Some("sliders")),
                    "Environments",
                    State::environments,
                )))
        }
    };
    col()
        .key(format!("config-{}", c.path))
        .px(14.)
        .grow(1.)
        .min_h(0.)
        .min_w(0.)
        .child(head)
        .child(tabs)
        .child(
            col()
                .grow(1.)
                .min_h(0.)
                .pt(14.)
                .pb(20.)
                .scroll(Default::default())
                .child(body.key(format!("config-section-{:?}", c.section))),
        )
}
fn overview(s: &State, c: &Config) -> El {
    let desc = fields::multiline(
        s,
        "config-description",
        &c.details.description,
        "Add a description",
        |s, v| s.config_mut().details.description = v,
    );
    let mut body = col().gap(8.).child(bold("Description", 13., SOFT)).child(
        col()
            .h(96.)
            .padding(8.)
            .radius(6.)
            .fill(rgb(EDITOR))
            .border(1., rgb(EDGE))
            .focus_within_ring(1., -1., rgb(FOCUS))
            .scroll(Default::default())
            .child(desc),
    );
    let path = c.path.clone();
    let parent = c.path.clone();
    let mut rows = Vec::new();
    for child in crate::navigation::all_folders(s)
        .into_iter()
        .filter(|p| p.rsplit_once('/').is_some_and(|(p, _)| p == c.path))
    {
        let row = line(9.)
            .key(format!("folder-item-{child}"))
            .h(30.)
            .px(7.)
            .radius(4.)
            .hover_fill(rgb(HOVER))
            .child(icon("folder", 15., MUT))
            .child(label(leaf(&child), 13., INK).truncate())
            .child(spacer())
            .child(icon("next", 13., DIM));
        rows.push(action(row, "Open folder", move |s| s.open_config(&child)));
    }
    for r in s.ws.requests.iter().filter(|r| r.folder == c.path) {
        let id = r.id.clone();
        let row = line(9.)
            .key(format!("request-item-{id}"))
            .h(30.)
            .px(7.)
            .radius(4.)
            .hover_fill(rgb(HOVER))
            .child(crate::navigation::verb(&r.method))
            .child(label(&r.name, 13., INK).truncate())
            .child(spacer())
            .child(icon("next", 13., DIM));
        rows.push(action(row, "Open request", move |s| s.open(&id)));
    }
    body = body.child(
        line(8.)
            .mt(10.)
            .h(36.)
            .child(bold("Contents", 13., SOFT))
            .child(badge(&rows.len().to_string()))
            .child(spacer())
            .child(action(
                button("New folder", Some("folder")),
                "New folder",
                move |s| {
                    s.show_history(false);
                    s.begin_rename(TreeItem::Folder(parent.clone()), true)
                },
            ))
            .child(action(
                button("New request", Some("plus")),
                "New request",
                move |s| s.new_request_in(&path),
            )),
    );
    body.child(
        col()
            .pt(4.)
            .border_sides([1., 0., 0., 0.], rgb(EDGE))
            .children(
                rows.is_empty()
                    .then(|| label("No folders or requests yet.", 13., MUT).mt(10.)),
            )
            .children(rows),
    )
}
fn variables(s: &State, c: &Config) -> El {
    let mut body=col().gap(6.).child(label("Plain text on this device. Environment values take priority. Store secrets in Environments.",12.,MUT).wrap_anywhere())
        .child(line(8.).mt(6.).child(bold("Variable",12.,SOFT).grow(1.)).child(bold("Value",12.,SOFT).grow(1.)).child(el().w(22.)));
    for (i, (name, value)) in c.details.variables.iter().enumerate() {
        let k = fields::input(s, &format!("cv-name-{i}"), name, "Name", move |s, v| {
            s.config_mut().details.variables[i].0 = v
        });
        let key = format!("cv-value-{i}");
        let change = move |s: &mut State, v| s.config_mut().details.variables[i].1 = v;
        let v = if model::sensitive(name) {
            fields::secret(s, &key, value, "Value", change)
        } else {
            fields::input(s, &key, value, "Value", change)
        };
        body = body.child(
            line(8.)
                .key(format!("cv-row-{i}"))
                .child(field(k))
                .child(field(v))
                .child(action(
                    row().center().size(22., 22.).child(icon("x", 14., MUT)),
                    "Remove variable",
                    move |s| {
                        s.config_mut().details.variables.remove(i);
                        s.fields.clear();
                    },
                )),
        );
    }
    body.child(
        line(8.)
            .mt(5.)
            .child(action(
                button("Add variable", Some("plus")),
                "Add variable",
                |s| s.config_mut().details.variables.push(Default::default()),
            ))
            .child(action(
                button("Environments", Some("sliders")),
                "Environments",
                State::environments,
            )),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credential_variable_is_masked_and_removal_preserves_the_next_row() {
        let mut s = State::default();
        s.new_tab();
        s.open_config("My collection");
        s.config_mut().section = Section::Variables;
        s.config_mut().details.variables = vec![
            ("api_token".into(), String::new()),
            ("region".into(), "east".into()),
        ];
        let mut rt = crate::settings::test_runtime(s, (760., 540.));
        rt.click("cv-value-0");
        rt.paste("synthetic-credential");
        rt.frame(1. / 60.);
        assert!(
            !rt.accessibility_json()
                .to_string()
                .contains("synthetic-credential")
        );
        rt.click_by_role("button", "Save changes");
        assert!(!rt.state.ws.folder_details.contains_key("My collection"));
        let remove = rt.find_all_by_role("button", "Remove variable");
        rt.click(&remove[0].path);
        rt.click("cv-value-0");
        rt.paste("x");
        rt.frame(1. / 60.);
        rt.click_by_role("button", "Save changes");
        let vars = rt.state.ws.vars_for("My collection/sub");
        assert!(!vars.contains_key("api_token"));
        assert_eq!(vars["region"].replace('x', ""), "east");
        assert_eq!(vars["region"].len(), 5);
    }
}
