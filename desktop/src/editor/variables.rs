//! URL completions use the same scope and precedence as a send, but never render values.
use super::*;
use rune::{Align, Key, KeyEvent, Side, Tx};
use rune_kit::ScrollBar;
use std::ops::Range;

fn token(url: &str, caret: usize) -> Option<(Range<usize>, &str)> {
    let before = url.get(..caret)?;
    let start = before.rfind("{{")?;
    let query = &before[start + 2..];
    if query.contains(['{', '}', '/', '?', '&', '=', '#']) {
        return None;
    }
    // Reuse closing braces when editing an existing reference, without
    // swallowing the next path segment or query parameter.
    let tail = &url[caret..];
    let end = tail
        .find(['{', '}', '/', '?', '&', '=', '#'])
        .unwrap_or(tail.len());
    let extra = if tail[end..].starts_with("}}") {
        end + 2
    } else {
        usize::from(tail.starts_with('}'))
    };
    Some((start..caret + extra, query.trim()))
}

fn matches(s: &State) -> Option<(Range<usize>, Vec<String>)> {
    let tab = s.tab();
    let caret = s.fields.caret(tab.id, "url")?;
    let (range, query) = token(&tab.request.url, caret)?;
    let query = query.to_lowercase();
    let names: Vec<_> =
        s.ws.vars_for(&tab.request.folder)
            .into_keys()
            .filter(|name| !name.is_empty() && name.to_lowercase().contains(&query))
            .collect();
    (!names.is_empty()).then_some((range, names))
}

fn accept(s: &mut State, name: &str) {
    s.fields.url_choice = None;
    let Some((range, _)) = matches(s) else { return };
    let tab = s.tab().id;
    if let Some(url) = s
        .fields
        .replace_range(tab, "url", range, &format!("{{{{{name}}}}}"))
    {
        s.edit(|r| update_url(r, url));
    }
}

pub(super) fn key(s: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(index) = s.fields.url_choice else {
        return false;
    };
    if ev.mods.ctrl
        || ev.mods.cmd
        || ev.mods.shift
        || !matches!(
            ev.key,
            Key::Up | Key::Down | Key::Tab | Key::Enter | Key::Escape
        )
    {
        return false;
    }
    let Some((_, names)) = matches(s) else {
        return false;
    };
    tx.instant();
    match ev.key {
        Key::Escape => s.fields.url_choice = None,
        Key::Enter | Key::Tab => accept(s, &names[index.min(names.len() - 1)]),
        _ => {
            let next = if ev.key == Key::Down {
                index + 1
            } else {
                index + names.len() - 1
            } % names.len();
            s.fields.url_choice = Some(next);
            tx.scroll_into_view(format!("url-variable-{next}"));
        }
    }
    true
}

pub(super) fn dropdown(s: &State, overlays: &mut Vec<El>) {
    let Some(index) = s.fields.url_choice else {
        return;
    };
    let Some((_, names)) = matches(s) else { return };
    let selected = index.min(names.len() - 1);
    let kit = neutral_kit();
    let rows = col()
        .key("url-variable-list")
        .h(28. * names.len().min(7) as f32)
        .scroll(Default::default())
        .children(names.into_iter().enumerate().map(|(i, name)| {
            let row = line(8.)
                .key(format!("url-variable-{i}"))
                .h(28.)
                .px(8.)
                .radius(4.)
                .fill(rgb(if selected == i { HOVER } else { WELL }))
                .hover_fill(rgb(HOVER))
                .child(mono("{{}}", 11., VAR))
                .child(label(&name, 13., INK).truncate().grow(1.).min_w(0.));
            row.role("button")
                .label(format!("Insert variable {name}"))
                .preserve_focus_on_press(true)
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    tx.instant();
                    accept(s, &name);
                })
        }))
        .scroll_bar(kit);
    let menu = col()
        .key("url-variables")
        .w(300.)
        .padding(4.)
        .radius(6.)
        .fill(rgb(WELL))
        .border(1., rgb(FIELD_EDGE))
        .child(rows)
        .anchored("url", Side::Bottom, Align::Start, 8.);
    overlays.push(kit.elevate(menu, &kit.elevation.floating));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_only_matching_in_scope_names_and_inserts_a_reference() {
        let mut s = State::default();
        s.new_tab();
        s.ws.selected = 1;
        for (env, name) in [
            (0, "analytics"),
            (1, "analytics"),
            (1, "analytics_url"),
            (1, "other"),
        ] {
            s.ws.environments[env].variables.push(model::Variable {
                name: name.into(),
                value: "synthetic-secret".into(),
                secret: true,
                id: model::id(),
            });
        }
        let url = "{{ANA/v1";
        s.edit(|r| update_url(r, url.into()));
        s.fields.restore_caret(s.tab().id, "url", url, 5);
        assert_eq!(matches(&s).unwrap().1, ["analytics", "analytics_url"]);
        accept(&mut s, "analytics_url");
        assert_eq!(s.tab().request.url, "{{analytics_url}}/v1");
        assert_eq!(s.fields.caret(s.tab().id, "url"), Some(17));
    }

    #[test]
    fn completes_at_caret_without_changing_url_suffix() {
        for (before, after, expected) in [
            ("{{ana", "v1/data", "{{analytics}}v1/data"),
            ("{{ana", "/v1/data", "{{analytics}}/v1/data"),
            (
                "https://é/?q={{an",
                "other}}&b=2",
                "https://é/?q={{analytics}}&b=2",
            ),
            ("{{a}}/{{", "}}", "{{a}}/{{analytics}}"),
        ] {
            let mut url = format!("{before}{after}");
            let (range, _) = token(&url, before.len()).unwrap();
            url.replace_range(range, "{{analytics}}");
            assert_eq!(url, expected);
        }
        assert!(token("{{a}}/foo", 9).is_none());
        assert!(token("{{a/path", 8).is_none());
    }
}
