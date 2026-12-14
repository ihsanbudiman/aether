//! Native request scripts. Only scripts entered in the local editor are saved.
use crate::{State, dialogs::action, fields, ui::*};

const PRE: &str = r#"pm.variables.set("page", "1");"#;
const POST: &str = r#"pm.test("Status OK", () => pm.response.to.have.status(200));"#;

fn change(s: &mut State, post: bool, text: String) {
    s.edit(move |r| {
        if post {
            r.post_script = text;
        } else {
            r.pre_script = text;
        }
    });
    let tab = s.tab_mut();
    tab.test_results.clear();
    tab.test_error.clear();
}

// Re-evaluate against a local copy of the current variable scope. No send,
// storage update or change to the current request is involved.
fn rerun(s: &mut State) {
    let t = s.tab();
    let Some(response) = t.response.as_ref() else {
        return;
    };
    let r = &t.request;
    let mut vars = s.ws.vars_for(&r.folder);
    let scripts = s.ws.scripts(&r.folder);
    let results = scripts.before(&r.pre_script, &mut vars).and_then(|()| {
        scripts.after(
            &r.post_script,
            response.status,
            response.elapsed_ms,
            (!response.binary && !response.truncated).then_some(response.raw.as_str()),
            &mut vars,
        )
    });
    let tab = s.tab_mut();
    tab.test_results.clear();
    tab.test_error.clear();
    match results {
        Ok(names) => tab.test_results = names,
        Err(message) => tab.test_error = message,
    }
}

pub fn editor(s: &State) -> El {
    let t = s.tab();
    let post = t.script_post;
    let (key, source, sample) = if post {
        ("post-script", &t.request.post_script, POST)
    } else {
        ("pre-script", &t.request.pre_script, PRE)
    };
    let mut top = line(16.).h(29.);
    for (after, title) in [(false, "Pre-request"), (true, "Post-response")] {
        top = top.child(action(
            tab(title, post == after, None),
            title,
            move |s, _| s.tab_mut().script_post = after,
        ));
    }
    let mut body = col().gap(6.);
    if !t.test_error.is_empty() {
        body = body.child(label(&t.test_error, 12., WARNING).wrap_anywhere());
    } else if !t.test_results.is_empty() {
        top = top.child(label(
            &format!("{} passed", t.test_results.len()),
            12.,
            GREEN,
        ));
    }
    let source_field =
        fields::multiline(s, key, source, sample, move |s, text| change(s, post, text))
            .min_h(86.)
            .px(9.)
            .py(6.)
            .fill(rgb(EDITOR))
            .radius(6.)
            .border(1., rgb(EDGE))
            .focus_within_ring(1., -1., rgb(FOCUS));
    top = top.child(spacer());
    if post
        && t.response.is_some()
        && t.running.is_none()
        && (!source.trim().is_empty() || !s.ws.scripts(&t.request.folder).post.is_empty())
    {
        top = top.child(action(
            button("Run tests", None).help("Use the current response without resending"),
            "Run tests without resending",
            |s, _| rerun(s),
        ));
    }
    let top = top.child(action(
        button("Insert example", None),
        "Insert script example",
        move |s, _| {
            let r = &s.tab().request;
            let mut text = if post {
                r.post_script.clone()
            } else {
                r.pre_script.clone()
            };
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(sample);
            change(s, post, text);
            s.fields.clear();
        },
    ));
    let description = if post {
        r#"pm.test("Fast", () => pm.expect(pm.response.responseTime).to.be.below(500));"#
    } else {
        r#"pm.variables.set("copy", pm.variables.get("page"));"#
    };
    let mut view = col()
        .gap(6.)
        .child(top)
        .child(body)
        .child(source_field)
        .child(mono(description, 12., MUT).wrap_anywhere())
        .child(
            label(
                "Local subset only · 16 KiB · 64 operations · Use variables for secrets.",
                12.,
                DIM,
            )
            .wrap_anywhere(),
        );
    if post {
        let help = "Test response code, responseTime, text() or json().field with equal, include, be.above or be.below.";
        view = view.child(label(help, 12., MUT).wrap_anywhere());
        for name in &t.test_results {
            view = view.child(
                line(7.)
                    .child(dot(GREEN))
                    .child(label(name, 12., SOFT).wrap_anywhere()),
            );
        }
    }
    view
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_examples_run_and_edits_clear_results() {
        let mut s = State::default();
        s.new_tab();
        s.tab_mut().test_error = "old".into();
        s.tab_mut().test_results.push("old".into());
        change(&mut s, false, PRE.into());
        change(&mut s, true, POST.into());
        assert!(s.tab().dirty && s.tab().test_error.is_empty() && s.tab().test_results.is_empty());
        let mut vars = Default::default();
        model::automation::before(&s.tab().request.pre_script, &mut vars).unwrap();
        assert_eq!(
            model::automation::after(&s.tab().request.post_script, 200, 1, "", &mut vars).unwrap(),
            ["Status OK"]
        );
    }

    #[test]
    fn root_scripts_wrap_nested_requests_and_missing_checks() {
        let mut s = State::default();
        s.new_tab();
        s.tab_mut().request.folder = "Team/Users".into();
        s.tab_mut().request.url = "http://localhost/{{copy}}".into();
        s.tab_mut().request.pre_script =
            r#"pm.variables.set("copy",pm.variables.get("page"))"#.into();
        s.tab_mut().request.post_script =
            r#"pm.variables.set("done",pm.variables.get("copy"))"#.into();
        let root = &mut s
            .ws
            .folder_details
            .entry("Team".into())
            .or_default()
            .scripts;
        root.pre = PRE.into();
        root.post =
            r#"pm.test("wrapped",()=>pm.expect(pm.variables.get("done")).to.equal("1"))"#.into();
        s.ws.folder_details
            .entry("Team/Users".into())
            .or_default()
            .scripts
            .pre = "invalid nested script".into();
        assert!(s.missing().is_empty());
        let mut vars = s.ws.vars_for("Team/Users");
        let scripts = s.ws.scripts("Team/Users");
        scripts
            .before(&s.tab().request.pre_script, &mut vars)
            .unwrap();
        assert_eq!(
            scripts
                .after(&s.tab().request.post_script, 200, 1, None, &mut vars)
                .unwrap(),
            ["wrapped"]
        );
        assert!(
            scripts
                .before("unsupported private-marker", &mut vars)
                .unwrap_err()
                .find("private-marker")
                .is_none()
        );
        assert!(s.ws.vars().is_empty());
    }

    #[test]
    fn rerun_uses_cached_response_and_never_persists_script_values() {
        let mut s = State::default();
        s.new_tab();
        let tab = s.tab_mut();
        tab.request.pre_script = PRE.to_owned();
        tab.request.post_script=r#"pm.test("page",()=>pm.expect(pm.response.json().page).to.equal(pm.variables.get("page")))"#.into();
        tab.response = Some(transport::Response {
            status: 200,
            redirect: None,
            reason: String::new(),
            elapsed_ms: 20,
            bytes: 12,
            headers: vec![],
            raw: r#"{"page":"1"}"#.into(),
            binary_body: None,
            pretty: None,
            truncated: false,
            binary: false,
            headers_ms: 0,
            hops: vec![],
            redirects: vec![],
            protocol: "HTTP/1.1".into(),
        });
        rerun(&mut s);
        assert_eq!(s.tab().test_results, ["page"]);
        assert!(s.tab().test_error.is_empty() && !s.tab().dirty && s.ws.history.is_empty());
        assert!(!s.ws.vars().contains_key("page"));
        s.tab_mut().response.as_mut().unwrap().truncated = true;
        rerun(&mut s);
        assert!(s.tab().test_results.is_empty());
        assert!(s.tab().test_error.contains("complete text"));
    }
}
