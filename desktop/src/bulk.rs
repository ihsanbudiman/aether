//! Transactional query, header and URL path editing.
mod draft;
use crate::{
    Dialog,
    dialogs::{action, field, frame, hint, primary, secondary},
    fields,
    ui::*,
};
use model::{Auth, Body, Request, Row};

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
enum Page {
    #[default]
    Params,
    Headers,
    Paths,
    Generated,
}

#[derive(Default)]
pub struct State {
    page: Page,
    params: String,
    headers: String,
    paths: Vec<(String, String)>,
    hidden_params: usize,
    hidden_headers: usize,
    error: String,
}

pub fn open(s: &mut crate::State) {
    s.show(Dialog::Bulk);
    let r = &s.tab().request;
    let (params, hidden_params) = draft::render(&r.params);
    let (headers, hidden_headers) = draft::render(&r.headers);
    let paths = draft::variables(&r.url);
    let page = if s.tab().section == 2 {
        Page::Headers
    } else if !paths.is_empty() {
        Page::Paths
    } else {
        Page::Params
    };
    s.bulk = State {
        params,
        headers,
        paths,
        page,
        hidden_params,
        hidden_headers,
        error: String::new(),
    };
}

pub fn apply(s: &mut crate::State) {
    match s.bulk.update(&s.tab().request) {
        Ok(updated) => {
            if updated != s.tab().request {
                s.edit(move |r| *r = updated);
            }
            s.dismiss();
        }
        Err((page, message)) => {
            s.bulk.page = page;
            s.bulk.error = message;
        }
    }
}

fn text(s: &crate::State, headers: bool) -> El {
    let (key, content, example, hidden) = if headers {
        (
            "bulk-headers",
            &s.bulk.headers,
            "Accept: application/json\nX-Request-ID: {{request_id}}",
            s.bulk.hidden_headers,
        )
    } else {
        (
            "bulk-params",
            &s.bulk.params,
            "page: 1\n// limit: 20",
            s.bulk.hidden_params,
        )
    };
    let area = fields::multiline(s, key, content, example, move |s, v| {
        if headers {
            s.bulk.headers = v;
        } else {
            s.bulk.params = v;
        }
        s.bulk.error.clear();
    })
    .autofocus();
    let description = if hidden > 0 {
        "Masked credentials stay in the grid. Start a line with // to disable it."
    } else {
        "One key: value per line. Start a line with // to disable it. Duplicate keys are allowed."
    };
    col().gap(9.).child(hint(description)).child(
        col()
            .h(242.)
            .padding(10.)
            .radius(6.)
            .fill(rgb(WELL))
            .border(1., rgb(OUTLINE))
            .child(
                col()
                    .grow(1.)
                    .min_h(0.)
                    .scroll(Default::default())
                    .child(area),
            ),
    )
}

fn paths(s: &crate::State) -> El {
    if s.bulk.paths.is_empty() {
        return col()
            .h(267.)
            .center()
            .gap(8.)
            .child(bold("No path variables", 13., INK))
            .child(hint("Add a segment such as /users/:id to the request URL."));
    }
    let mut values = col().h(242.).gap(7.).scroll(Default::default());
    for (i, (name, value)) in s.bulk.paths.iter().enumerate() {
        let input = fields::input(
            s,
            &format!("bulk-path-{i}"),
            value,
            "Leave blank to keep this variable",
            move |s, text| {
                if let Some((_, value)) = s.bulk.paths.get_mut(i) {
                    *value = text;
                }
                s.bulk.error.clear();
            },
        )
        .label(format!("Path variable {name}"))
        .on_submit(|s: &mut crate::State, _: &mut rune::Tx| apply(s));
        let input = if i == 0 { input.autofocus() } else { input };
        values = values.child(
            line(8.)
                .child(mono(&format!(":{name}"), 12., SOFT).w(166.).truncate())
                .child(field(input).grow(1.).min_w(0.)),
        );
    }
    col().gap(9.).child(hint("Apply replaces matching URL segments with encoded values. Repeated names share a value.")).child(values)
}

// Preview the transport's managed fields. Never expand secrets into the UI,
// read files or run a request to obtain a length or a multipart boundary.
fn managed(r: &Request, headers: &[Row], cookies: bool) -> Vec<(String, String)> {
    let mut rows = Vec::new();
    let has = |name: &str| {
        headers
            .iter()
            .any(|r| r.enabled && r.key.trim().eq_ignore_ascii_case(name))
    };
    let mut push = |name: &str, value: &str| rows.push((name.to_owned(), value.to_owned()));
    if !has("Accept") {
        push("Accept", "*/*");
    }
    if !has("Host")
        && let Ok(url) = url::Url::parse(&r.url)
        && let Some(host) = url.host_str().filter(|h| !h.contains("{{"))
    {
        let authority = match url.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_owned(),
        };
        push(
            if r.options.http_version == "HTTP/2" {
                ":authority"
            } else {
                "Host"
            },
            &authority,
        );
    }
    match r.auth {
        Auth::Bearer => push("Authorization", "Bearer ••••••••"),
        Auth::Basic => push("Authorization", "Basic ••••••••"),
        Auth::Header if !r.auth_key.is_empty() => push(&r.auth_key, "••••••••"),
        _ => {}
    }
    if cookies && !has("Cookie") {
        push("Cookie", "••••••••");
    }
    if !has("Content-Type") || r.body_kind == Body::Multipart {
        match r.body_kind {
            Body::Json => push("Content-Type", "application/json"),
            Body::Raw => push("Content-Type", "text/plain; charset=utf-8"),
            Body::Form => push("Content-Type", "application/x-www-form-urlencoded"),
            Body::Multipart => push("Content-Type", "multipart/form-data · boundary set on send"),
            Body::Binary => push("Content-Type", "application/octet-stream"),
            Body::None => {}
        }
    }
    if matches!(r.body_kind, Body::Form | Body::Json | Body::Raw)
        && !r.body.contains("{{")
        && !r.body.is_empty()
    {
        push("Content-Length", &r.body.len().to_string());
    }
    rows
}

fn generated(s: &crate::State) -> El {
    let mut r = match s.bulk.update(&s.tab().request) {
        Ok(r) => r,
        Err((_, err)) => return col().h(267.).child(hint(&err)),
    };
    s.ws.resolve_auth(&mut r);
    let cookies = r.options.cookies
        && s.network
            .as_ref()
            .is_some_and(|n| !n.cookies_for(&r.url).is_empty());
    let mut list = col().h(242.).scroll(Default::default());
    for (key, value) in managed(&r, &r.headers, cookies) {
        list = list.child(
            line(10.)
                .h(29.)
                .border_sides([0., 0., 1., 0.], rgb(EDGE))
                .child(mono(&key, 12., SOFT).w(180.).truncate())
                .child(mono(&value, 12., INK).grow(1.).min_w(0.).truncate()),
        );
    }
    col().gap(9.).child(hint("Read-only preview. Protocol, variables and cookies can change the final headers on send.")).child(list)
}

pub fn panel(s: &crate::State) -> El {
    let mut tabs = line(20.).h(31.).border_sides([0., 0., 1., 0.], rgb(EDGE));
    for (page, title) in [
        (Page::Params, "Params"),
        (Page::Headers, "Headers"),
        (Page::Paths, "Path variables"),
        (Page::Generated, "Generated headers"),
    ] {
        let count = (page == Page::Paths && !s.bulk.paths.is_empty())
            .then(|| badge(&s.bulk.paths.len().to_string()));
        tabs = tabs.child(action(
            tab(title, s.bulk.page == page, count),
            title,
            move |s, _| {
                s.bulk.page = page;
                s.bulk.error.clear();
            },
        ));
    }
    let body = match s.bulk.page {
        Page::Params => text(s, false),
        Page::Headers => text(s, true),
        Page::Paths => paths(s),
        Page::Generated => generated(s),
    };
    let content = col().gap(10.).children([tabs, body]);
    let footer = line(8.)
        .child(
            label(&s.bulk.error, 12., WARNING)
                .grow(1.)
                .min_w(0.)
                .truncate(),
        )
        .child(secondary("Cancel", |s| s.dismiss()).key("dialog-cancel"))
        .child(primary("Apply", |s, _| apply(s)));
    frame("Bulk edit", 650., content, Some(footer))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(url: &str) -> crate::State {
        let mut s = crate::State::default();
        s.new_tab();
        s.tab_mut().request.set_url(url.into());
        s
    }

    #[test]
    fn path_segments_are_encoded_once_and_leave_query_and_fragment_untouched() {
        let mut s = state("https://example.test:7777/users/:id/:slug/:id?raw=/:id#/:id");
        open(&mut s);
        assert_eq!(s.bulk.page, Page::Paths);
        assert_eq!(s.bulk.paths.len(), 2);
        s.bulk.paths[0].1 = "α /?%#".into();
        apply(&mut s);
        assert_eq!(
            s.tab().request.url,
            "https://example.test:7777/users/%CE%B1%20%2F%3F%25%23/:slug/%CE%B1%20%2F%3F%25%23?raw=/:id#/:id"
        );
        assert!(s.tab().dirty);
        assert_eq!(s.dialog, Dialog::None);
    }

    #[test]
    fn invalid_inputs_leave_edits_open_and_request_untouched() {
        let mut s = state("{{host}}/:project?x=1");
        let before = s.tab().request.clone();
        open(&mut s);
        s.bulk.params = "x: 2".into();
        s.bulk.headers = "X-Trace: one\nNo colon".into();
        s.bulk.paths[0].1 = "..".into();
        apply(&mut s);
        assert_eq!(s.dialog, Dialog::Bulk);
        assert_eq!(s.bulk.page, Page::Headers);
        assert!(s.bulk.error.contains("2"));
        s.bulk.headers = "X-Trace: a:b:c".into();
        apply(&mut s);
        assert_eq!(s.bulk.page, Page::Paths);
        assert_eq!(&s.tab().request, &before);
        assert!(!s.tab().dirty);
        s.bulk.paths[0].1 = "app".into();
        apply(&mut s);
        assert_eq!(s.tab().request.url, "{{host}}/app?x=2");
        assert_eq!(s.tab().request.headers[0].value, "a:b:c");
    }

    #[test]
    fn edited_query_retains_disabled_rows_and_duplicate_metadata() {
        let mut s = state("https://example.test/?q=first&q=two%20words&bare#frag");
        s.tab_mut().request.params[0].description = "one".into();
        s.tab_mut().request.params[1].description = "two".into();
        open(&mut s);
        s.bulk.params = "q: new\nq: two words\n// q: hidden\nbare: ".into();
        apply(&mut s);
        let r = &s.tab().request;
        assert_eq!(r.params[0].description, "one");
        assert_eq!(r.params[1].description, "two");
        assert!(!r.params[2].enabled);
        assert_eq!(r.url, "https://example.test/?q=new&q=two%20words&bare#frag");
    }

    #[test]
    fn no_op_and_cancel_leave_tab_clean_and_never_echo_credentials() {
        let mut s = state("https://example.test/?token=private");
        s.tab_mut().request.headers.push(Row {
            key: "Authorization".into(),
            value: "Bearer private".into(),
            enabled: true,
            ..Default::default()
        });
        s.tab_mut().section = 2;
        open(&mut s);
        assert_eq!(s.bulk.page, Page::Headers);
        assert!(!s.bulk.params.contains("private"));
        assert!(!s.bulk.headers.contains("private"));
        apply(&mut s);
        assert!(!s.tab().dirty);
        open(&mut s);
        s.bulk.headers = "X-Draft: discard".into();
        s.dismiss();
        assert!(!s.tab().dirty);
        open(&mut s);
        s.bulk.headers = "X-Test: check".into();
        s.bulk.params = "page: 1".into();
        apply(&mut s);
        assert_eq!(s.tab().request.headers[0].value, "Bearer private");
        assert_eq!(s.tab().request.headers[1].value, "check");
        assert_eq!(
            s.tab().request.url,
            "https://example.test/?token=private&page=1"
        );
    }

    #[test]
    fn templated_header_names_do_not_expose_literal_credentials_in_bulk() {
        let mut s = state("http://localhost/");
        s.tab_mut().request.headers.push(Row {
            key: "{{header_name}}".into(),
            value: "synthetic".into(),
            enabled: true,
            ..Default::default()
        });
        open(&mut s);
        assert!(s.bulk.headers.is_empty());
        s.bulk.headers = "X-Other: value".into();
        apply(&mut s);
        assert_eq!(s.tab().request.headers[0].value, "synthetic");
        assert_eq!(s.tab().request.headers[1].value, "value");
    }

    #[test]
    fn generated_headers_mask_auth_and_respect_manual_overrides() {
        let r = Request {
            auth: Auth::Bearer,
            auth_value: "private".into(),
            body_kind: Body::Json,
            body: "\"é\"".into(),
            url: "http://example.test:3412/users".into(),
            ..Default::default()
        };
        let rows = managed(&r, &[], true);
        assert!(!format!("{rows:?}").contains("private"));
        assert!(rows.contains(&("Content-Length".into(), "4".into())));
        assert!(rows.contains(&("Content-Type".into(), "application/json".into())));
        assert!(rows.contains(&("Host".into(), "example.test:3412".into())));
        assert!(rows.iter().any(|(name, _)| name == "Cookie"));
        let manual = ["content-type", "accept", "Cookie"].map(|key| Row {
            key: key.into(),
            enabled: true,
            ..Default::default()
        });
        let rows = managed(&r, &manual, true);
        assert!(
            !rows
                .iter()
                .any(|(name, _)| matches!(name.as_str(), "Accept" | "Content-Type" | "Cookie"))
        );
    }
}
