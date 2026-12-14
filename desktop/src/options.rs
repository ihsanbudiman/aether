use crate::{State, dialogs::*, fields, state::Dialog, ui::*};

#[derive(Default)]
pub struct Draft {
    settings: model::RequestOptions,
    section: usize,
    timeout: String,
    hops: String,
    description: String,
    cookie: String,
}

impl State {
    pub fn custom_method(&mut self) {
        self.show(Dialog::Method);
        self.input = self.tab().request.method.clone();
    }
    pub fn request_options(&mut self) {
        self.show(Dialog::Options);
        let r = &self.tab().request;
        let opt = &r.options;
        self.options = Draft {
            settings: opt.clone(),
            timeout: if opt.timeout == 0 {
                String::new()
            } else {
                opt.timeout.to_string()
            },
            hops: opt.max_redirects.to_string(),
            description: r.description.clone(),
            ..Default::default()
        };
    }
}
pub fn apply(s: &mut State) {
    if s.dialog == Dialog::Method {
        let method = s.input.trim().to_string();
        if method.is_empty()
            || method.len() > 64
            || !method
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
        {
            return s.notify("Enter an HTTP method of 1–64 token characters.");
        }
        if s.tab().request.method != method {
            s.edit(|r| r.method = method);
        }
    } else {
        let d = &s.options;
        let mut settings = d.settings.clone();
        settings.timeout = match d.timeout.trim() {
            "" => 0,
            value => match value.parse() {
                Ok(v @ 1..=3600) => v,
                _ => {
                    s.options.section = 0;
                    return s.notify("Use 1–3600 seconds or leave timeout blank.");
                }
            },
        };
        settings.max_redirects = match d.hops.trim().parse() {
            Ok(v @ 1..=20) => v,
            _ => {
                s.options.section = 0;
                return s.notify("Use a redirect limit from 1 to 20.");
            }
        };
        settings.proxy = settings.proxy.trim().to_string();
        if !settings.valid_proxy() {
            s.options.section = 2;
            return s
                .notify("Use an HTTP or HTTPS proxy address without credentials, path or query.");
        }
        let description = d.description.clone();
        if s.tab().request.options != settings || s.tab().request.description != description {
            s.edit(|r| {
                r.options = settings;
                r.description = description;
            });
        }
    }
    s.dismiss();
}
fn cookie_url(s: &State) -> Option<String> {
    let r = &s.tab().request;
    // Match Send's destination without committing any local variable assignments.
    let mut vars = s.ws.vars_for(&r.folder);
    s.ws.scripts(&r.folder)
        .before(&r.pre_script, &mut vars)
        .ok()?;
    let url = model::expand_url(r.url.trim(), &vars).ok()?;
    let parsed = url::Url::parse(&url).ok()?;
    (matches!(parsed.scheme(), "http" | "https")
        && parsed.has_host()
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && !url.contains(['\r', '\n', '\0']))
    .then_some(url)
}
fn set_cookie(s: &mut State) {
    let Some(url) = cookie_url(s) else {
        return s.notify("Check the request URL, variables and pre-request scripts first.");
    };
    if s.network.is_none() {
        s.network = transport::Client::new().ok();
    }
    let Some(client) = s.network.as_ref() else {
        return s.notify("Could not initialize the session.");
    };
    if client.set_cookie(&url, s.options.cookie.trim()).is_err() {
        return s.notify("Invalid cookie. Use name=value and a matching domain.");
    }
    s.options.cookie.clear();
    s.fields.clear();
    s.notify("Session cookie stored.");
}
fn cookies(s: &State) -> El {
    let cookies = cookie_url(s)
        .and_then(|url| s.network.as_ref().map(|c| c.cookies_for(&url)))
        .unwrap_or_default();
    let mut list = col().gap(4.).h(116.).scroll(Default::default());
    if cookies.is_empty() {
        list = list.child(hint("No session cookies match this URL."));
    }
    for (name, _) in cookies {
        list = list.child(line(8.).h(23.).children([
            mono(&name, 12., INK).truncate(),
            spacer(),
            label("••••••••", 12., MUT),
        ]));
    }
    col().gap(10.).children([
        line(8.).child(bold("Matching cookies",13.,INK)).child(spacer()).child(secondary("Clear all domains",|s|{if let Some(client)=&s.network {client.clear_cookies();}s.notify("Cleared all session cookies.");})),
        list,
        line(8.).child(field(fields::secret(s,"cookie",&s.options.cookie,"name=value; Path=/",|s,v|s.options.cookie=v)).grow(1.)).child(secondary("Add cookie",set_cookie)),
        hint("Cookie changes take effect immediately for the session. Enable cookies in General to send and receive them.")
    ])
}
pub(crate) fn toggle(name: &str, enabled: bool, change: impl Fn(&mut State) + 'static) -> El {
    line(10.)
        .h(32.)
        .child(label(name, 13., INK))
        .child(spacer())
        .child(switch(name, enabled, change).key(format!("switch-{name}")))
}
fn general(s: &State) -> El {
    let d = &s.options;
    let mut version = line(10.)
        .h(28.)
        .child(label("HTTP version", 13., INK))
        .child(spacer());
    version = version.child(segmented(["Auto", "HTTP/1.1", "HTTP/2"].map(|name| {
        action(
            segment(name, d.settings.http_version == name),
            name,
            move |s, _| s.options.settings.http_version = name.into(),
        )
    })));
    col().gap(9.).children([
        version,
        line(12.).children([
            named_field(
                "Timeout in seconds",
                fields::input(
                    s,
                    "timeout",
                    &d.timeout,
                    &format!("Workspace default · {}", s.ws.timeout),
                    |s, v| s.options.timeout = v,
                ),
            )
            .grow(1.),
            named_field(
                "Redirect limit",
                fields::input(s, "hops", &d.hops, "5", |s, v| s.options.hops = v),
            )
            .grow(1.),
        ]),
        toggle("Follow redirects", d.settings.follow_redirects, |s| {
            s.options.settings.follow_redirects = !s.options.settings.follow_redirects
        }),
        toggle("Use session cookies", d.settings.cookies, |s| {
            s.options.settings.cookies = !s.options.settings.cookies
        }),
        hint("These settings apply to this request. Save the request to keep them after restart."),
    ])
}
fn tls(s: &State) -> El {
    let d = &s.options.settings;
    // Proxy origins cannot include userinfo, queries or fragments. Mask pasted credentials
    // even while the invalid draft is waiting for Apply.
    let change = |s: &mut State, v| s.options.settings.proxy = v;
    let proxy = if d.proxy.contains(['@', '?', '#']) {
        fields::secret(s, "proxy", &d.proxy, "http://localhost:8080", change)
    } else {
        fields::input(s, "proxy", &d.proxy, "http://localhost:8080", change)
    };
    col().gap(11.).children([
        named_field("Proxy",proxy),
        named_field("Trusted CA certificate",fields::input(s,"ca",&d.ca_path,"Path to PEM file",|s,v|s.options.settings.ca_path=v)),
        named_field("Client identity",fields::input(s,"identity",&d.identity_path,"Path to combined certificate and private key PEM",|s,v|s.options.settings.identity_path=v)),
        hint("Certificate verification is always enabled. Only local paths are stored with the request.")])
}
fn console(s: &State) -> El {
    let filter = s.input.to_lowercase();
    let mut logs = col().h(268.).gap(4.).scroll(Default::default());
    if s.console.is_empty() {
        logs = logs.child(hint("Send a request to see its result here."));
    }
    for line in s
        .console
        .iter()
        .filter(|m| m.to_lowercase().contains(&filter))
    {
        logs = logs.child(mono(line, 12., SOFT).selectable(true).wrap_anywhere());
    }
    frame(
        "Console",
        680.,
        col().gap(10.).children([
            field(fields::input(
                s,
                "console-query",
                &s.input,
                "Filter events",
                |s, v| s.input = v,
            )),
            logs,
            line(8.)
                .child(hint("Session only · URLs, headers and bodies excluded"))
                .child(spacer())
                .child(secondary("Clear", |s| s.console.clear()))
                .child(primary("Copy", |s, tx| tx.copy(s.console.join("\n")))),
        ]),
        None,
    )
}
pub fn panel(s: &State) -> El {
    match s.dialog {
        Dialog::Console => return console(s),
        Dialog::Method => {
            return frame(
                "Custom method",
                380.,
                named_field(
                    "HTTP method",
                    fields::input(s, "custom-method", &s.input, "PROPFIND", |s, v| s.input = v)
                        .autofocus()
                        .select_all_on_focus(true),
                ),
                Some(footer("Apply")),
            );
        }
        _ => (),
    }
    let mut tabs = line(18.).h(30.).border_sides([0., 0., 1., 0.], rgb(EDGE));
    for (i, name) in ["General", "Cookies", "TLS & proxy", "Description"]
        .into_iter()
        .enumerate()
    {
        tabs = tabs.child(action(
            tab(name, s.options.section == i, None),
            name,
            move |s, _| s.options.section = i,
        ));
    }
    let content = match s.options.section {
        0 => general(s),
        1 => cookies(s),
        2 => tls(s),
        _ => col()
            .h(215.)
            .scroll(Default::default())
            .child(fields::multiline(
                s,
                "request-description",
                &s.options.description,
                "Describe this request…",
                |s, v| s.options.description = v,
            )),
    };
    frame(
        "Request settings",
        620.,
        col().gap(14.).child(tabs).child(
            content
                .key(format!("options-{}", s.options.section))
                .h(243.),
        ),
        Some(footer("Apply")),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::test_runtime;

    #[test]
    fn invalid_proxy_returns_to_its_editor_without_applying_other_changes() {
        let mut s = State::default();
        s.new_tab();
        s.request_options();
        let mut rt = test_runtime(s, (760., 540.));
        rt.click("switch-Use session cookies");
        rt.click_by_role("button", "TLS & proxy");
        rt.click("proxy");
        rt.paste("http://user:synthetic@127.0.0.1");
        rt.frame(1. / 60.);
        assert!(!rt.accessibility_json().to_string().contains("synthetic"));
        rt.click_by_role("button", "Description");
        rt.click("dialog-confirm");
        assert_eq!(rt.state.dialog, Dialog::Options);
        assert!(!rt.state.tab().dirty);
        assert!(!rt.state.notice.contains("synthetic"));
        assert!(rt.find("proxy").is_some());
    }

    #[test]
    fn session_cookie_and_http_version_reach_the_configured_loopback_proxy() {
        use std::{
            io::{BufRead, BufReader, Write},
            net::TcpListener,
            sync::mpsc,
            time::Duration,
        };
        let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/api/check", origin.local_addr().unwrap());
        let mut s = State::default();
        s.new_tab();
        s.ws.folder_details
            .entry("My collection".into())
            .or_default()
            .scripts
            .pre = format!(
            "pm.variables.set('base', 'http://{}');",
            origin.local_addr().unwrap()
        );
        s.edit(|r| {
            r.pre_script = "pm.variables.set('path', 'api/check');".into();
            r.set_url("{{base}}/{{path}}".into());
        });
        s.request_options();
        let mut rt = test_runtime(s, (1440., 900.));
        rt.click_by_role("button", "HTTP/1.1");
        rt.click("switch-Use session cookies");
        rt.click_by_role("button", "Cookies");
        rt.click("cookie");
        rt.paste("sid=synthetic-cookie; Path=/api");
        rt.frame(1. / 60.);
        assert!(
            !rt.accessibility_json()
                .to_string()
                .contains("synthetic-cookie")
        );
        rt.click_by_role("button", "Add cookie");
        assert!(rt.state.options.cookie.is_empty());
        assert!(
            !rt.accessibility_json()
                .to_string()
                .contains("synthetic-cookie")
        );
        rt.click_by_role("button", "TLS & proxy");
        rt.click("proxy");
        rt.paste(format!("http://{}", proxy.local_addr().unwrap()));
        rt.frame(1. / 60.);
        rt.click("dialog-confirm");
        assert_eq!(rt.state.dialog, Dialog::None);
        let request = rt.state.tab().request.clone();
        assert_eq!(request.options.http_version, "HTTP/1.1");
        assert_eq!(
            request.options.proxy,
            format!("http://{}", proxy.local_addr().unwrap())
        );
        assert!(!rt.state.ws.vars().contains_key("base"));
        assert!(!rt.state.ws.vars().contains_key("path"));
        let client = rt.state.network.as_ref().unwrap();
        let (tx, rx) = mpsc::channel();
        let mut vars = rt.state.ws.vars_for(&request.folder);
        rt.state
            .ws
            .scripts(&request.folder)
            .before(&request.pre_script, &mut vars)
            .unwrap();
        let _cancel = client.send(request, vars, 5, move |result| tx.send(result).unwrap());
        let expected = format!("GET {url} HTTP/1.1");
        let server = std::thread::spawn(move || {
            let (socket, _) = proxy.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let stream = BufReader::new(&socket);
            let headers: Vec<_> = stream
                .lines()
                .map(Result::unwrap)
                .take_while(|line| !line.is_empty())
                .collect();
            assert_eq!(headers[0], expected);
            assert!(
                headers
                    .iter()
                    .any(|h| h.eq_ignore_ascii_case("cookie: sid=synthetic-cookie"))
            );
            (&socket)
                .write_all(b"HTTP/1.1 204 No Content\r\n\r\n")
                .unwrap();
        });
        rx.recv_timeout(Duration::from_secs(6)).unwrap().unwrap();
        server.join().unwrap();
        rt.click("request-settings");
        rt.click_by_role("button", "Cookies");
        rt.click_by_role("button", "Clear all domains");
        rt.click("dialog-cancel");
        assert!(
            rt.state
                .network
                .as_ref()
                .unwrap()
                .cookies_for(&url)
                .is_empty()
        );
    }
}
