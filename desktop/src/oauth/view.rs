use super::*;
use crate::{
    dialogs::{action, field, frame, hint, primary, secondary},
    fields,
    ui::*,
};

fn input(
    s: &App,
    title: &str,
    placeholder: &str,
    value: &str,
    secret: bool,
    change: impl Fn(&mut App, String) + 'static,
) -> El {
    let editor = if secret {
        fields::secret(s, title, value, placeholder, change)
    } else {
        fields::input(s, title, value, placeholder, change)
    };
    col()
        .gap(4.)
        .grow(1.)
        .min_w(0.)
        .child(caption(title, 12., 510., SOFT))
        .child(field(
            editor.on_submit(|s: &mut App, _: &mut Tx| confirm(s)),
        ))
}

fn form(s: &App) -> El {
    let f = &s.oauth.form;
    let mut grants = line(17.).h(27.).border_sides([0., 0., 1., 0.], rgb(EDGE));
    for (grant, name) in [
        (Grant::Pkce, "Authorization code + PKCE"),
        (Grant::Client, "Client credentials"),
        (Grant::Refresh, "Refresh token"),
    ] {
        grants = grants.child(action(
            tab(name, f.grant == grant, None),
            name,
            move |s, _| {
                s.oauth.form.grant = grant;
                s.oauth.error.clear();
                s.fields.clear();
            },
        ));
    }
    let mut body = col()
        .key(match f.grant {
            Grant::Pkce => "oauth-pkce",
            Grant::Client => "oauth-client",
            Grant::Refresh => "oauth-refresh",
        })
        .gap(10.)
        .child(grants);
    if f.grant == Grant::Pkce {
        body = body.child(input(
            s,
            "Authorization URL",
            "https://provider.example/authorize",
            &f.authorize,
            false,
            |s, v| s.oauth.form.authorize = v,
        ));
    }
    body = body
        .child(input(
            s,
            "Token URL",
            "https://provider.example/token",
            &f.token,
            false,
            |s, v| {
                if s.oauth.form.token != v
                    && (!s.oauth.form.secret.is_empty() || !s.oauth.form.manual_refresh.is_empty())
                {
                    s.oauth.form.secret.clear();
                    s.oauth.form.manual_refresh.clear();
                    s.fields.clear();
                    s.oauth.error =
                        "Endpoint changed. Re-enter credentials for this provider.".into();
                }
                s.oauth.form.token = v;
            },
        ))
        .child(
            line(12.).children([
                input(s, "Client ID", "Required", &f.id, false, |s, v| {
                    s.oauth.form.id = v
                })
                .w(270.),
                input(
                    s,
                    "Client secret",
                    if f.grant == Grant::Client {
                        "Required"
                    } else {
                        "Optional for public clients"
                    },
                    &f.secret,
                    true,
                    |s, v| s.oauth.form.secret = v,
                )
                .w(270.),
            ]),
        );
    if f.grant == Grant::Refresh {
        body = body.child(input(
            s,
            "Refresh token",
            "Paste the refresh token",
            &f.manual_refresh,
            true,
            |s, v| s.oauth.form.manual_refresh = v,
        ));
    } else {
        let mut row = line(12.).child(
            input(
                s,
                "Scope",
                "Space-separated scopes",
                &f.scope,
                false,
                |s, v| s.oauth.form.scope = v,
            )
            .w(270.),
        );
        if f.grant == Grant::Pkce {
            row = row.child(
                input(
                    s,
                    "Callback port",
                    "Automatic · 127.0.0.1",
                    &f.port,
                    false,
                    |s, v| s.oauth.form.port = v,
                )
                .w(270.),
            );
        }
        body = body.child(row);
    }
    body.child(line(9.).child(label("Client authentication",12.,MUT)).child(spacer())
        .child(action(tab("Basic header",!f.body_auth,None),"Basic header",|s,_|s.oauth.form.body_auth=false))
        .child(action(tab("In body",f.body_auth,None),"In body",|s,_|s.oauth.form.body_auth=true)))
        .child(hint("Use trusted HTTPS or loopback endpoints. Client secrets and refresh tokens stay in this app session."))
}

fn open_browser(s: &mut App) {
    if let Some(Pending::Login(login)) = &s.oauth.pending {
        use std::process::{Command, Stdio};
        let opener = if cfg!(target_os = "macos") {
            "/usr/bin/open"
        } else {
            "xdg-open"
        };
        match Command::new(opener)
            .arg(&login.url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(mut child) => {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            }
            Err(_) => {
                s.oauth.error = "Could not open a browser. Copy the sign-in URL instead.".into()
            }
        }
    }
}

pub fn panel(s: &App) -> El {
    let state = &s.oauth;
    let mut footer = line(8.)
        .key(match (&state.pending, &state.ready) {
            (Some(Pending::Login(_)), _) => "oauth-login-actions",
            (Some(Pending::Exchange(..)), _) => "oauth-wait-actions",
            (_, Some(_)) => "oauth-apply-actions",
            _ => "oauth-form-actions",
        })
        .child(secondary("Cancel", |s| s.dismiss()))
        .child(spacer());
    let body = match (&state.pending, &state.ready) {
        (Some(Pending::Login(login)), _) => {
            footer = footer
                .child(action(
                    button("Copy sign-in URL", None),
                    "Copy sign-in URL",
                    |s: &mut App, tx: &mut Tx| {
                        if let Some(Pending::Login(login)) = &s.oauth.pending {
                            tx.copy(login.url.clone());
                        }
                    },
                ))
                .child(primary("Open browser", |s, _| open_browser(s)));
            col().key("oauth-sign-in").gap(12.).child(bold("Sign in with your provider",14.,INK))
                .child(hint("Register this exact redirect URI with your OAuth provider, then open the browser to authorize. The callback expires in five minutes."))
                .child(line(10.).child(mono(&login.redirect,13.,INK).selectable(true)).child(spacer()).child(action(button("Copy URI",None),"Copy URI",|s,tx|{
                    if let Some(Pending::Login(login))=&s.oauth.pending{tx.copy(login.redirect.clone());}
                }))).child(hint("Waiting for an authorization code on this device…"))
        }
        (Some(Pending::Exchange(..)), _) => col()
            .key("oauth-exchange")
            .h(86.)
            .center()
            .child(label("Exchanging credentials for a token…", 13., MUT)),
        (_, Some(tokens)) => {
            let env = &s.ws.environments[s.ws.selected];
            let exists = env
                .variables
                .iter()
                .any(|v| v.name == state.variable.trim() && v.secret);
            footer = footer.child(primary(
                if exists {
                    "Replace secret & use token"
                } else {
                    "Use token"
                },
                |s, _| confirm(s),
            ));
            let mut info = col().key("oauth-ready").gap(12.).child(
                line(9.)
                    .child(dot(GREEN))
                    .child(bold("Bearer token received", 13., INK))
                    .child(spacer())
                    .child(mono("••••••••••••", 13., SOFT)),
            );
            if let Some(seconds) = tokens.expires {
                info = info.child(hint(&format!("Token lifetime · {seconds} seconds")));
            }
            info.child(input(s,"Secret variable","oauth_token",&state.variable,false,|s,v|s.oauth.variable=v))
                .child(hint(&format!("Save the access token as a secret in {} and use its variable in this request. The system keyring is used when available.",env.name)))
                .child(if tokens.refresh.is_empty(){hint("No refresh token was issued.")}else{
                    action(line(8.).h(27.).child(row().size(15.,15.).radius(4.).center().border(1.,rgb(FOCUS)).children(state.remember.then(||icon("check",12.,INK)))).child(label("Remember refresh token and client credentials in the system keyring",12.,SOFT)),"Remember refresh credentials",|s,_|s.oauth.remember = !s.oauth.remember).role("checkbox").checked(state.remember)
                })
                .children((state.remember && !tokens.refresh.is_empty() && tokens.expires_at.is_some()).then(||{
                    action(line(8.).h(27.).child(row().size(15.,15.).radius(4.).center().border(1.,rgb(FOCUS)).children(state.automatic.then(||icon("check",12.,INK)))).child(label("Refresh automatically before HTTP sends and desktop runs",12.,SOFT)),"Automatic refresh",|s,_|s.oauth.automatic = !s.oauth.automatic).role("checkbox").checked(state.automatic)
                }))
        }
        _ => {
            if let Some(saved) = &state.saved {
                footer = footer.child(secondary(
                    if state.remember {
                        "Forget refresh credentials"
                    } else {
                        "Forget session"
                    },
                    forget,
                ));
                if saved.form == state.form
                    && !saved.refresh.is_empty()
                    && state.form.grant != Grant::Refresh
                {
                    footer = footer.child(secondary("Refresh token", |s| {
                        s.oauth.error.clear();
                        if let Err(e) = begin(s, true) {
                            s.oauth.error = e;
                        }
                    }));
                }
            }
            footer = footer.child(primary(
                if state.form.grant == Grant::Pkce {
                    "Authorize"
                } else {
                    "Get token"
                },
                |s, _| confirm(s),
            ));
            form(s)
        }
    };
    let mut content = col().gap(9.).max_h(349.).scroll(Default::default());
    if !state.error.is_empty() {
        content = content.child(
            label(&state.error, 12., WARNING)
                .key("oauth-error")
                .wrap_anywhere(),
        );
    }
    frame("OAuth 2.0", 620., content.child(body), Some(footer))
}
