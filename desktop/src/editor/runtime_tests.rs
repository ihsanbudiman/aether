//! Headless request editing flows using the same Rune view as the desktop.
use super::*;

fn runtime(s: State) -> rune::Runtime<State> {
    let mut rt = rune::Runtime::new(s, crate::view, (1200., 900.), rune::Env::new(true, 1.));
    for &font in rune_theme_opencode::FONTS {
        rt.add_font(font);
    }
    let (sans, mono) = rune_theme_opencode::FAMILIES;
    rt.set_font_families(sans, mono);
    rt.set_system_reduced_motion(true);
    rt.frame(1. / 60.);
    rt
}

#[test]
fn collection_variables_apply_to_nested_requests_after_save() {
    let mut s = State::default();
    s.new_tab();
    s.add_folder("Accounts");
    s.open_config("Accounts");
    let mut rt = runtime(s);
    rt.click_by_role("button", "Variables");
    rt.click_by_role("button", "Add variable");
    for (field, text) in [("cv-name-0", " region name "), ("cv-value-0", "Jakarta")] {
        rt.click(field);
        rt.paste(text);
        rt.frame(1. / 60.);
    }
    rt.update(|s, _| assert!(!s.ws.vars_for("Accounts/Users").contains_key("region name")));
    rt.click_by_role("button", "Save changes");
    rt.update(|s, _| assert_eq!(s.ws.vars_for("Accounts/Users")["region name"], "Jakarta"));
}

#[test]
fn auth_switch_clears_password_and_environment_secret_stays_masked() {
    let mut s = State::default();
    s.new_tab();
    s.tab_mut().section = AUTH;
    s.edit(|r| {
        r.auth = Auth::Basic;
        r.auth_key = "user".into();
        r.auth_value = "synthetic".into();
    });
    s.ws.selected = 1;
    s.ws.environments[1].variables.push(model::Variable {
        name: "test token".into(),
        value: "synthetic".into(),
        secret: false,
        id: model::id(),
    });
    let mut rt = runtime(s);
    rt.click_by_role("combobox", "Auth type");
    rt.click_by_role("option", "API key in query");
    rt.update(|s, _| {
        let r = &s.tab().request;
        assert_eq!(r.auth, Auth::Query);
        assert!(r.auth_key.is_empty() && r.auth_value.is_empty());
    });
    rt.click("set-secret");
    for _ in 0..2 {
        rt.click_by_role("checkbox", "Secret value for test token");
    }
    rt.click_by_role("button", "Save environments");
    rt.update(|s, _| {
        assert_eq!(s.dialog, crate::Dialog::None);
        assert!(s.ws.environments[1].variables.last().unwrap().secret);
        assert_eq!(s.ws.vars_for("")["test token"], "synthetic");
    });
}

#[test]
fn grid_and_bulk_edit_preserve_disabled_query_values() {
    let mut s = State::default();
    s.new_tab();
    s.edit(|r| r.set_url("http://localhost/?limit=2#section".into()));
    let mut rt = runtime(s);
    rt.click("query-check-0");
    rt.click("bulk-edit");
    rt.click("bulk-params");
    rt.paste("\nq: {{café name}}");
    rt.frame(1. / 60.);
    rt.click("dialog-confirm");
    rt.click("query-check-0");
    rt.update(|s, _| {
        assert_eq!(
            s.tab().request.url,
            "http://localhost/?limit=2&q={{café name}}#section"
        );
    });
}

#[test]
fn form_grid_preserves_template_names_when_editing_other_rows() {
    let mut s = State::default();
    s.new_tab();
    s.tab_mut().section = BODY;
    select_body_kind(&mut s, Body::Form);
    s.edit(|r| r.body = "{{ field name }}=a+{{café}}%26b".into());
    let mut rt = runtime(s);
    rt.click("form-1-0");
    rt.paste("extra");
    rt.frame(1. / 60.);
    rt.click("form-1-1");
    rt.paste("a+b");
    rt.frame(1. / 60.);
    rt.click("form-check-1");
    assert!(rt.duplicate_keys().is_empty(), "{:?}", rt.duplicate_keys());
    rt.click("body-form-raw");
    assert!(rt.duplicate_keys().is_empty(), "{:?}", rt.duplicate_keys());
    rt.click("body-form-rows");
    rt.click("form-check-1");
    rt.update(|s, _| {
        let vars = [
            ("field name".into(), "user id".into()),
            ("café".into(), "A&B".into()),
        ]
        .into();
        let body = &s.tab().request.body;
        assert_eq!(body, "{{ field name }}=a+{{café}}%26b&extra=a%2Bb");
        assert_eq!(
            model::expand_form(body, &vars).unwrap(),
            "user+id=a+A%26B%26b&extra=a%2Bb"
        );
    });
}

#[test]
fn graphql_round_trip_keeps_multipart_draft_separate() {
    let mut s = State::default();
    s.new_tab();
    s.tab_mut().section = BODY;
    select_body_kind(&mut s, Body::Multipart);
    edit_part(&mut s, 0, |p| p.name = "attachment".into());
    let mut rt = runtime(s);
    rt.click("body-graphql");
    rt.update(|s, _| {
        assert!(s.tab().graphql);
        assert!(s.tab().request.parts.is_empty());
    });
    rt.click("body-multipart");
    rt.update(|s, _| assert_eq!(s.tab().request.parts[0].name, "attachment"));
}

#[test]
fn request_options_reject_invalid_timeout_without_applying_other_changes() {
    let mut s = State::default();
    s.new_tab();
    let original = s.tab().request.options.clone();
    let mut rt = runtime(s);
    rt.click("request-settings");
    rt.click("switch-Use session cookies");
    rt.click("timeout");
    rt.paste("9999");
    rt.frame(1. / 60.);
    rt.click("dialog-confirm");
    rt.update(|s, _| {
        assert_eq!(s.dialog, crate::Dialog::Options);
        assert_eq!(s.tab().request.options, original);
        assert!(!s.tab().dirty);
    });
    rt.click("dialog-cancel");
    rt.click("request-settings");
    rt.click("switch-Use session cookies");
    rt.click("dialog-confirm");
    rt.update(|s, _| {
        assert_eq!(s.dialog, crate::Dialog::None);
        assert_ne!(s.tab().request.options.cookies, original.cookies);
        assert!(s.tab().dirty);
    });
}
