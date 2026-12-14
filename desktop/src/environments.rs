//! Environments modal interior (the parent supplies the veil, centering and Escape).
//!
//! All edits happen on the temporary copy in `State::envs`: Cancel/`dismiss()`
//! discards it, Save delegates validation and persistence to
//! `commit_environments()`, which also switches to `env_index`. Switching,
//! creating or deleting an environment resets the field buffers. Index 0
//! (Workspace defaults) can hold variables but its name is fixed and it
//! cannot be deleted. A variable that is secret can never be flipped back to
//! a plaintext field here; it must be removed and re-added as text.

use crate::ui::*;

/// Modal panel: 700 wide and 480 tall in total, including header and footer.
pub fn dialog(s: &crate::State) -> rune::El {
    if s.envs.is_empty() {
        let body = col().grow(1.0).min_h(0.0).center().child(label(
            "No environments available.",
            13.0,
            MUT,
        ));
        return panel(body, footer(s, false));
    }

    let selected = s
        .env_problem
        .as_ref()
        .map_or(s.env_index, |(index, _)| *index)
        .min(s.envs.len() - 1);
    let env = &s.envs[selected];
    let is_workspace = selected == 0;
    let has_secret = env.variables.iter().any(|var| var.secret);

    // Left: scrollable environment list with a pinned "Add environment".
    let mut rows = Vec::with_capacity(s.envs.len());
    for (index, entry) in s.envs.iter().enumerate() {
        rows.push(env_row(&entry.name, index, index == selected));
    }
    let add = clickable(
        row()
            .w_full()
            .h(28.0)
            .px(11.0)
            .gap(9.0)
            .items_center()
            .child(icon("plus", 14.0, SOFT))
            .child(label("Add environment", 12.0, SOFT)),
        "Add environment",
    )
    .on_press(|state: &mut crate::State, tx: &mut rune::Tx| {
        let mut name = "New environment".to_string();
        let mut next = 2;
        while state.envs.iter().any(|entry| entry.name == name) {
            name = format!("New environment {next}");
            next += 1;
        }
        state.envs.push(model::Environment {
            name,
            variables: vec![model::Variable {
                name: String::new(),
                value: String::new(),
                secret: false,
                id: model::id(),
            }],
        });
        state.env_index = state.envs.len() - 1;
        state.env_problem = None;
        state.delete_env = false;
        state.fields.clear();
        tx.scroll_to_bottom_instant("env-list");
        let key = format!("env{}-name", state.env_index);
        state
            .fields
            .select_name(state.tab().id, &key, &state.envs[state.env_index].name);
        tx.focus(key, true);
    });
    let tree = col()
        .w(190.0)
        .px(10.0)
        .py(12.0)
        .fill(rgb(NAV_SURFACE))
        .border_sides([0.0, 1.0, 0.0, 0.0], rgb(EDGE))
        .border_layout()
        .child(
            col()
                .key("env-list")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .gap(2.0)
                .scroll(Default::default())
                .children(rows),
        )
        .child(el().h(1.0).mx(5.0).my(10.0).fill(rgb(EDGE)))
        .child(add);

    // Right: editable name (fixed for Workspace defaults) over the editor.
    let name_row = if is_workspace {
        let display = if env.name.trim().is_empty() {
            "Workspace defaults".to_string()
        } else {
            env.name.clone()
        };
        line(8.0)
            .h(29.0)
            .child(bold(&display, 13.0, INK))
            .child(icon("lock", 13.0, DIM))
            .child(label("Fixed", 12.0, DIM))
    } else {
        row()
            .gap(8.0)
            .items_center()
            .child(
                boxed(crate::fields::input(
                    s,
                    &format!("env{selected}-name"),
                    &env.name,
                    "Environment name",
                    move |state: &mut crate::State, value: String| {
                        if selected > 0
                            && let Some(entry) = state.envs.get_mut(selected)
                        {
                            entry.name = value;
                        }
                    },
                ))
                .grow(1.0)
                .min_w(0.0),
            )
            .child(
                clickable(danger_button("Delete"), "Delete this environment")
                    .on_press(|state: &mut crate::State| state.delete_env = true),
            )
    };

    let confirm_delete = s.delete_env && !is_workspace;
    let mut right = col()
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .px(16.0)
        .py(14.0)
        .child(name_row.key(format!("env-name-{selected}")));
    if s.session_only && !confirm_delete {
        right = right.child(session_banner());
    }
    let editor = if confirm_delete {
        delete_panel(selected, env).key("env-delete")
    } else {
        variable_editor(s, selected, env).key("env-editor")
    };
    right = right.child(editor);

    let body = row().grow(1.0).min_h(0.0).child(tree).child(right);
    panel(body, footer(s, has_secret))
}

fn panel(body: El, footer: El) -> El {
    col()
        .w(700.0)
        .h(480.0)
        .max_h(480.0)
        .radius(11.0)
        .fill(rgb(EDITOR))
        .border(1.0, rgb(OUTLINE))
        .border_layout()
        .clip_rounded(11.0)
        .shadow(24.0, 80.0, rgb(SHADOW).alpha(0.6))
        .child(header())
        .child(body)
        .child(footer)
}

fn header() -> El {
    row()
        .h(40.0)
        .px(15.0)
        .items_center()
        .border_sides([0.0, 0.0, 1.0, 0.0], rgb(EDGE))
        .child(bold("Environments", 13.0, INK))
        .child(spacer())
        .child(
            clickable(icon("x", 17.0, MUT), "Close environments")
                .on_press(|state: &mut crate::State| state.dismiss()),
        )
}

fn footer(s: &crate::State, has_secret: bool) -> El {
    let note = if let Some((invalid, _)) = &s.env_problem
        && *invalid != s.env_index
        && let Some(env) = s.envs.get(s.env_index)
    {
        label(&format!("Saving keeps {} active.", env.name), 12., MUT)
            .max_w(340.)
            .truncate()
    } else if has_secret && !s.session_only {
        line(7.0).child(icon("lock", 14.0, MUT)).child(label(
            "Secrets use the system keyring when available.",
            12.0,
            MUT,
        ))
    } else {
        row()
    };
    let cancel = clickable(button("Cancel", None), "Cancel environments")
        .on_press(|state: &mut crate::State| state.dismiss());
    let save = clickable(primary_button("Save changes"), "Save environments").on_press(
        |state: &mut crate::State, tx: &mut rune::Tx| {
            state.commit_environments();
            if let Some((index, key)) = &state.env_problem {
                tx.instant();
                tx.scroll_into_view(format!("env-row-{index}"));
                tx.scroll_into_view(key.clone());
                tx.focus(key.clone(), true);
            }
        },
    );
    row()
        .h(48.0)
        .px(16.0)
        .items_center()
        .border_sides([1.0, 0.0, 0.0, 0.0], rgb(EDGE))
        .child(note)
        .child(spacer())
        .child(cancel)
        .child(save.ml(8.0))
}

fn env_row(name: &str, index: usize, selected: bool) -> El {
    let display = if name.trim().is_empty() {
        "(unnamed environment)"
    } else {
        name
    };
    let mut item = row()
        .key(format!("env-row-{index}"))
        .w_full()
        .h(28.0)
        .px(11.0)
        .gap(9.0)
        .items_center();
    if selected {
        item = item.radius(5.0).fill(rgb(ROW_SELECTED));
    }
    let item = item.child(dot(env_color(index))).child(label(
        display,
        13.0,
        if selected { INK } else { SOFT },
    ));
    clickable(item, &format!("Select environment {display}")).on_press(
        move |state: &mut crate::State| {
            state.env_index = index;
            state.env_problem = None;
            state.delete_env = false;
            state.fields.clear();
        },
    )
}

fn env_color(index: usize) -> Tone {
    match index {
        0 => DIM,
        _ => [GREEN, GOLD, INK, WARNING][(index - 1) % 4],
    }
}

fn variable_editor(s: &crate::State, env_idx: usize, env: &model::Environment) -> El {
    let headers = row()
        .mt(12.0)
        .gap(8.0)
        .items_center()
        .w_full()
        .child(label("Variable", 12.0, DIM).w(132.0))
        .child(label("Value", 12.0, DIM))
        .child(spacer())
        .child(label("Secret", 12.0, DIM).w(88.0))
        .child(el().w(26.0));

    let mut rows = Vec::with_capacity(env.variables.len());
    for (index, var) in env.variables.iter().enumerate() {
        rows.push(variable_row(s, env_idx, index, var));
    }
    if rows.is_empty() {
        rows.push(
            col()
                .py(18.0)
                .w_full()
                .items_center()
                .child(label("No variables yet.", 13.0, MUT))
                .child(
                    label(
                        "Add one below, then reference it as {{name}} in requests.",
                        12.0,
                        DIM,
                    )
                    .mt(4.0),
                ),
        );
    }
    let list = col()
        .key("env-variables")
        .mt(6.0)
        .w_full()
        .grow(if env.variables.is_empty() { 0. } else { 1. })
        .min_h(if env.variables.is_empty() { 80. } else { 0. })
        .gap(6.0)
        .scroll(Default::default())
        .children(rows);

    let add = clickable(button("Add variable", Some("plus")), "Add variable").on_press(
        move |state: &mut crate::State, tx: &mut rune::Tx| {
            if let Some(entry) = state.envs.get_mut(env_idx) {
                let id = model::id();
                tx.scroll_to_bottom_instant("env-variables");
                tx.focus(format!("env{env_idx}-{id}-name"), true);
                entry.variables.push(model::Variable {
                    name: String::new(),
                    value: String::new(),
                    secret: false,
                    id,
                });
            }
        },
    );

    col()
        .grow(1.0)
        .min_h(0.0)
        .child(headers)
        .child(list)
        .child(row().mt(8.0).child(add))
}

fn variable_key(var_idx: usize, var: &model::Variable) -> String {
    if var.id.trim().is_empty() {
        format!("row{var_idx}")
    } else {
        var.id.clone()
    }
}

pub(crate) fn variable_name_key(env_idx: usize, var_idx: usize, var: &model::Variable) -> String {
    format!("env{env_idx}-{}-name", variable_key(var_idx, var))
}

fn variable_row(s: &crate::State, env_idx: usize, var_idx: usize, var: &model::Variable) -> El {
    let var_key = variable_key(var_idx, var);
    let name_key = format!("env{env_idx}-{var_key}-name");
    let value_key = format!(
        "env{env_idx}-{var_key}-value{}",
        if var.secret { "-secret" } else { "-text" }
    );

    let name_field = boxed(crate::fields::input(
        s,
        &name_key,
        &var.name,
        "Variable name",
        move |state: &mut crate::State, value: String| {
            if let Some(var) = state
                .envs
                .get_mut(env_idx)
                .and_then(|entry| entry.variables.get_mut(var_idx))
            {
                var.name = value;
            }
        },
    ))
    .w(132.0);

    let value_field = if var.secret {
        boxed(crate::fields::secret(
            s,
            &value_key,
            &var.value,
            "Value",
            move |state: &mut crate::State, value: String| {
                if let Some(var) = state
                    .envs
                    .get_mut(env_idx)
                    .and_then(|entry| entry.variables.get_mut(var_idx))
                {
                    var.value = value;
                }
            },
        ))
    } else {
        boxed(crate::fields::input(
            s,
            &value_key,
            &var.value,
            "Value",
            move |state: &mut crate::State, value: String| {
                if let Some(var) = state
                    .envs
                    .get_mut(env_idx)
                    .and_then(|entry| entry.variables.get_mut(var_idx))
                {
                    var.value = value;
                }
            },
        ))
    }
    .grow(1.0)
    .min_w(0.0);

    // Secret toggle. Turning secret on is fine; turning it back off is not:
    // an existing secret must never be redisplayed as a plaintext field.
    let mut box_el = row().size(14.0, 14.0).center().radius(4.0);
    if var.secret {
        box_el = box_el
            .fill(rgb(CHECKED))
            .child(icon("check", 11.0, ON_PRIMARY));
    } else {
        box_el = box_el.border(1.0, rgb(FIELD_EDGE));
    }
    let secret_label = if var.name.trim().is_empty() {
        "Secret value".to_string()
    } else {
        format!("Secret value for {}", var.name.trim())
    };
    let secret_toggle = row()
        .gap(6.0)
        .items_center()
        .w(88.0)
        .h(29.0)
        .child(box_el)
        .child(label("Secret", 12.0, if var.secret { INK } else { MUT }))
        .role("checkbox")
        .label(secret_label)
        .checked(var.secret)
        .focusable(true)
        .on_press(move |state: &mut crate::State| {
            let blocked = {
                let Some(entry) = state.envs.get_mut(env_idx) else {
                    return;
                };
                let Some(var) = entry.variables.get_mut(var_idx) else {
                    return;
                };
                if var.secret {
                    let name = var.name.trim();
                    Some(if name.is_empty() {
                        "This variable".to_string()
                    } else {
                        name.to_string()
                    })
                } else {
                    var.secret = true;
                    None
                }
            };
            if let Some(name) = blocked {
                state.notify(&format!(
                    "{name} stays secret: a secret cannot be made plaintext. \
                     Remove the variable and add it again as text if needed."
                ));
            }
        });

    let remove_label = if var.name.trim().is_empty() {
        "Remove variable".to_string()
    } else {
        format!("Remove variable {}", var.name.trim())
    };
    let remove = clickable(
        row().size(26.0, 29.0).center().child(icon("x", 14.0, MUT)),
        &remove_label,
    )
    .on_press(move |state: &mut crate::State| {
        if let Some(entry) = state.envs.get_mut(env_idx)
            && var_idx < entry.variables.len()
        {
            entry.variables.remove(var_idx);
        }
    });

    row()
        .key(format!("env{env_idx}-var-{var_key}"))
        .w_full()
        .gap(8.0)
        .items_center()
        .children([name_field, value_field, secret_toggle, remove])
}

fn session_banner() -> El {
    row()
        .mt(10.0)
        .gap(8.0)
        .items_center()
        .px(10.0)
        .py(7.0)
        .radius(6.0)
        .fill(rgb(WARNING_BG))
        .border(1.0, rgb(WARNING_EDGE))
        .border_layout()
        .child(icon("warn", 15.0, WARNING))
        .child(
            col()
                .gap(1.0)
                .child(label(
                    "Keyring unavailable - secrets are session-only.",
                    12.0,
                    WARNING,
                ))
                .child(label(
                    "Secret values will not persist after this session ends.",
                    12.0,
                    MUT,
                )),
        )
}

fn delete_panel(env_idx: usize, env: &model::Environment) -> El {
    let display = if env.name.trim().is_empty() {
        "(unnamed environment)".to_string()
    } else {
        env.name.trim().to_string()
    };
    let count = env.variables.len();
    let secrets = env.variables.iter().filter(|var| var.secret).count();

    let mut lines = vec![
        label(
            &format!(
                "This environment and its {count} variable{} will be removed.",
                if count == 1 { "" } else { "s" }
            ),
            12.0,
            MUT,
        ),
        label(
            "Requests using it will fall back to Workspace defaults.",
            12.0,
            MUT,
        ),
    ];
    if secrets > 0 {
        lines.push(label(
            &format!(
                "Its {secrets} secret{} will also be removed from the keyring.",
                if secrets == 1 { "" } else { "s" }
            ),
            12.0,
            MUT,
        ));
    }
    lines.push(label(
        "Deletion is permanent once you save changes.",
        12.0,
        WARNING,
    ));

    let keep = clickable(button("Keep environment", None), "Keep environment")
        .on_press(|state: &mut crate::State| state.delete_env = false);
    let delete = clickable(
        danger_button("Delete environment"),
        &format!("Delete environment {display}"),
    )
    .on_press(move |state: &mut crate::State| {
        if env_idx == 0 || env_idx >= state.envs.len() {
            state.delete_env = false;
            return;
        }
        state.envs.remove(env_idx);
        // The confirmation promises workspace defaults, regardless of list order.
        state.env_index = 0;
        state.env_problem = None;
        state.delete_env = false;
        state.fields.clear();
        state.notify("Save changes to delete the environment.");
    });

    col().grow(1.0).min_h(0.0).child(
        col()
            .mt(12.0)
            .px(14.0)
            .py(12.0)
            .radius(8.0)
            .fill(rgb(WARNING_BG))
            .border(1.0, rgb(WARNING_EDGE))
            .border_layout()
            .child(line(8.0).child(icon("warn", 16.0, WARNING)).child(bold(
                &format!("Delete '{display}'?"),
                13.0,
                INK,
            )))
            .child(col().mt(8.0).gap(3.0).children(lines))
            .child(
                row()
                    .mt(14.0)
                    .gap(8.0)
                    .justify_end()
                    .child(keep)
                    .child(delete),
            ),
    )
}

fn boxed(field: El) -> El {
    row()
        .h(29.0)
        .px(11.0)
        .items_center()
        .radius(6.0)
        .fill(rgb(WELL))
        .border(1.0, rgb(FIELD_EDGE))
        .border_layout()
        .child(field)
}

fn clickable(control: El, name: &str) -> El {
    control
        .role("button")
        .label(name)
        .focusable(true)
        .press_on_return()
}

fn primary_button(title: &str) -> El {
    line(7.0)
        .h(25.0)
        .px(11.0)
        .radius(6.0)
        .fill(rgb(PRIMARY))
        .child(bold(title, 13.0, ON_PRIMARY))
}

fn danger_button(title: &str) -> El {
    line(7.0)
        .h(25.0)
        .px(9.0)
        .radius(6.0)
        .fill(rgb(DANGER_BG))
        .border(1.0, rgb(DANGER_EDGE))
        .child(caption(title, 13.0, 500.0, ON_DANGER))
}

#[cfg(test)]
mod tests {
    use crate::{Dialog, State};

    #[test]
    fn save_reveals_an_invalid_variable_without_activating_its_environment() {
        let mut s = State::default();
        s.new_tab();
        s.environments();
        let selected = s.env_index;
        let mut production = model::Environment {
            name: "Production".into(),
            ..Default::default()
        };
        for i in 0..30 {
            production.variables.push(model::Variable {
                id: format!("field{i}"),
                name: format!("v{i}"),
                value: "local".into(),
                ..Default::default()
            });
        }
        production.variables[29].name = "v0".into();
        s.envs.push(production);
        let mut rt = crate::settings::test_runtime(s, (760., 540.));
        rt.click_by_role("button", "Save environments");
        rt.frame(1. / 60.);
        assert_eq!(rt.state.dialog, Dialog::Environments);
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.key.as_deref() == Some("env2-field29-name"))
        );
        rt.paste("fixed");
        rt.click_by_role("button", "Save environments");
        assert_eq!(rt.state.dialog, Dialog::None);
        assert_eq!(rt.state.ws.environments[2].variables[29].name, "fixed");
        assert_eq!(rt.state.ws.selected, selected);
    }

    #[test]
    fn deleting_an_environment_never_activates_the_neighboring_production_environment() {
        let mut s = State::default();
        s.new_tab();
        s.ws.environments[1].name = "EU-Prod".into();
        s.ws.environments.push(model::Environment {
            name: "Staging".into(),
            variables: vec![],
        });
        s.ws.selected = 2;
        s.environments();
        let mut rt = crate::settings::test_runtime(s, (760., 540.));
        for action in ["Cancel environments", "Save environments"] {
            rt.click_by_role("button", "Delete this environment");
            rt.click_by_role("button", "Delete environment Staging");
            rt.click_by_role("button", action);
            rt.update(|s, _| {
                assert_eq!(s.dialog, Dialog::None);
                if action == "Cancel environments" {
                    assert_eq!(s.ws.selected, 2);
                    assert_eq!(s.ws.environments.len(), 3);
                    s.environments();
                } else {
                    assert_eq!(s.ws.environments.len(), 2);
                    assert_eq!(s.ws.selected, 0);
                    assert!(!s.production());
                }
            });
            rt.frame(1. / 60.);
        }
    }

    #[test]
    fn removing_a_row_keeps_the_next_secret_masked_through_save_and_production_prompt() {
        let mut s = State::default();
        s.new_tab();
        s.edit(|r| {
            r.method = "POST".into();
            r.set_url("{{origin}}/users".into());
        });
        s.ws.environments[1].name = "EU-Prod".into();
        let id = model::id();
        s.ws.environments[1].variables = vec![
            model::Variable {
                id: model::id(),
                name: "obsolete".into(),
                ..Default::default()
            },
            model::Variable {
                id: id.clone(),
                name: "origin".into(),
                secret: true,
                value: String::new(),
            },
        ];
        s.session_only = true;
        s.environments();
        let mut rt = crate::settings::test_runtime(s, (1440., 900.));
        rt.click_by_role("button", "Remove variable obsolete");
        rt.click(&format!("env1-{id}-value-secret"));
        let local = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let marker = format!("http://{}", local.local_addr().unwrap());
        rt.paste(&marker);
        rt.frame(1. / 60.);
        assert!(!rt.accessibility_json().to_string().contains(&marker));
        rt.click_by_role("button", "Save environments");
        assert_eq!(rt.state.ws.vars()["origin"], marker);
        assert!(!rt.state.ws.vars().contains_key("obsolete"));
        rt.update(|s, _| s.send());
        rt.frame(1. / 60.);
        assert_eq!(rt.state.dialog, Dialog::ProductionSend);
        assert!(!rt.accessibility_json().to_string().contains(&marker));
        rt.click_by_role("button", "Cancel");
        assert_eq!(rt.state.dialog, Dialog::None);
        let dir = tempfile::tempdir().unwrap();
        let mut db = storage::Store::open_dir(dir.path()).unwrap();
        db.save(&rt.state.ws).unwrap();
        assert!(db.load().unwrap().vars()["origin"].is_empty());
    }
}
