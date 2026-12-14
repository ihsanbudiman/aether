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
                _ => return s.notify("Use 1–3600 seconds or leave timeout blank."),
            },
        };
        settings.max_redirects = match d.hops.trim().parse() {
            Ok(v @ 1..=20) => v,
            _ => return s.notify("Use a redirect limit from 1 to 20."),
        };
        settings.proxy = settings.proxy.trim().to_string();
        if !settings.valid_proxy() {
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
    let url = model::expand(&r.url, &s.ws.vars_for(&r.folder)).ok()?;
    url::Url::parse(&url)
        .ok()
        .filter(|u| matches!(u.scheme(), "http" | "https") && u.has_host())
        .map(|_| url)
}
fn set_cookie(s: &mut State) {
    let Some(url) = cookie_url(s) else {
        return s.notify("Enter a valid request URL first.");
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
fn toggle(name: &str, enabled: bool, change: impl Fn(&mut State) + 'static) -> El {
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
    col().gap(11.).children([
        named_field("Proxy",fields::input(s,"proxy",&d.proxy,"http://localhost:8080",|s,v|s.options.settings.proxy=v)),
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
        col().gap(14.).child(tabs).child(content.h(243.)),
        Some(footer("Apply")),
    )
}
