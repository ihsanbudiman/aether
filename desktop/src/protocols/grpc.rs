//! Saved gRPC definitions with transient sessions. The HTTP editor and WebSocket tabs keep their
//! own request state, even when an RPC is running in the background.
use super::*;
use rune::{Cursor, Drag, Phase};
use rune_kit::{Placement, Popover};

pub(super) fn draft(app: &mut App) -> &mut State {
    app.tab_mut().grpc.as_deref_mut().expect("gRPC tab")
}

pub fn submit(app: &mut App) {
    let s = draft(app);
    if s.ready {
        send(app);
    } else if s.running() {
        cancel(app);
    } else if s.socket {
        start(app, false);
    } else if s.catalog.is_empty() {
        start(app, true);
    } else if s.method().is_none() {
        s.view = View::Methods;
    } else {
        start(app, false);
    }
}

pub fn cancel(app: &mut App) {
    let s = draft(app);
    s.stop("Cancelled");
    s.record(Output::Events, "Cancelled".into());
}

fn choose_proto(app: &mut App) {
    let current = draft(app).proto.clone();
    crate::editor::choose_into(app, &current, |app, path| {
        let s = draft(app);
        s.set_proto(path);
        s.view = View::Methods;
        start(app, true);
    });
}

fn heading(app: &App, s: &State, narrow: bool) -> El {
    let name = if app.tab().request.revision > 0 {
        app.tab().request.name.clone()
    } else if s.method.is_some() {
        s.title()
    } else {
        "New gRPC request".into()
    };
    let mut bar = line(8.).h(38.).child(icon("protocol", 16., MUT)).child(
        bold(&name, 13., INK)
            .min_w(0.)
            .truncate_middle()
            .help(&name),
    );
    if let Some(method) = s.method() {
        bar = bar.child(
            badge(method.mode())
                .key("grpc-mode")
                .help(method.signature()),
        );
    }
    bar = bar.child(spacer());
    bar = bar.child(if app.is_viewer() {
        line(4.)
            .h(26.)
            .px(8.)
            .radius(5.)
            .fill(rgb(WELL))
            .border(1., rgb(EDGE))
            .key("viewer-readonly")
            .child(caption("Read-only", 12., 500., MUT))
            .help("Viewer access — edit locally and send requests freely")
    } else {
        secondary("Save", App::save).help(key_hint!("Save definition  ", "S"))
    });
    if !narrow {
        bar = bar.child(divider());
    }
    if !s.running() {
        bar = bar.child(
            control(
                line(6.)
                    .h(26.)
                    .px(5.)
                    .radius(5.)
                    .hover_fill(rgb(HOVER))
                    .child(icon("import", 15., MUT))
                    .child(label("Import .proto", 13., SOFT)),
                "Import .proto",
                choose_proto,
            )
            .key("grpc-import"),
        );
    }
    let timeout = if s.running() {
        mono(&s.seconds, 12., SOFT)
    } else {
        fields::input(app, "grpc-timeout", &s.seconds, "30", |app, v| {
            draft(app).seconds = v
        })
    };
    bar.child(divider())
        .child(icon("clock", 14., MUT))
        .child(label("Deadline", 12., MUT))
        .child(row().w(58.).child(field(timeout)))
        .child(label("s", 12., MUT))
}

fn set_endpoint(s: &mut State, value: String) {
    if s.proto.trim().is_empty() {
        s.clear_catalog();
    }
    s.clear_output();
    s.inherit = false;
    s.endpoint = value;
}

fn endpoint(app: &App, s: &State) -> El {
    let host = if s.running() {
        mono(&s.endpoint, 13., SOFT).min_w(0.).truncate_middle()
    } else {
        fields::input(
            app,
            "grpc-endpoint",
            &s.endpoint,
            "Enter server URL, e.g. localhost:50051",
            |app, v| set_endpoint(draft(app), v),
        )
    };
    let scheme = s
        .endpoint
        .trim()
        .split_once("://")
        .map(|(k, _)| k.to_ascii_lowercase());
    let tls = matches!(scheme.as_deref(), Some("https" | "grpcs"));
    let variable = scheme.is_none() && s.endpoint.trim().starts_with("{{");
    let title = if variable {
        "URL"
    } else if tls {
        "TLS on"
    } else {
        "TLS off"
    };
    let switch = line(6.)
        .h_full()
        .px(10.)
        .child(icon("lock", 14., if tls { GREEN } else { MUT }))
        .child(label(title, 12., if tls { GREEN } else { SOFT }));
    let switch = if s.running() || variable {
        switch
    } else {
        control(switch.hover_fill(rgb(HOVER)), "Toggle TLS", move |app| {
            let st = draft(app);
            let current = st.endpoint.trim();
            let host = current.split_once("://").map_or(current, |(_, host)| host);
            set_endpoint(
                st,
                format!("{}://{host}", if tls { "http" } else { "https" }),
            );
        })
        .help("Use HTTPS for TLS. A bare host:port uses plaintext.")
    };
    line(0.)
        .grow(1.)
        .min_w(0.)
        .h(34.)
        .radius(6.)
        .fill(rgb(FIELD))
        .border(1., rgb(FIELD_EDGE))
        .focus_within_ring(1., -1., rgb(PRIMARY))
        .child(switch)
        .child(divider())
        .child(line(0.).grow(1.).min_w(0.).px(10.).child(host))
}

fn method_selector(s: &State) -> El {
    let name = s.method().map_or_else(
        || {
            if s.method_name.is_empty() {
                "Select method".to_owned()
            } else {
                format!("{} · rediscover", s.method_name)
            }
        },
        Method::name,
    );
    let selector = line(8.)
        .h(34.)
        .px(10.)
        .radius(6.)
        .border(1., rgb(FIELD_EDGE))
        .fill(rgb(FIELD))
        .child(
            label(&name, 13., if s.method.is_some() { INK } else { SOFT })
                .grow(1.)
                .min_w(0.)
                .truncate_middle(),
        )
        .child(icon("down", 14., MUT))
        .help(&name);
    if s.running() {
        return selector.key("grpc-selector");
    }
    crate::dialogs::action(
        selector.key("grpc-selector").hover_fill(rgb(HOVER)),
        "Select method",
        |app, tx| {
            let st = draft(app);
            st.filter.clear();
            if !st.catalog.is_empty() {
                app.fields.menu = Some("grpc-picker");
                tx.focus("grpc-picker-filter", true);
            } else {
                st.view = View::Methods;
                if !st.endpoint.trim().is_empty() || !st.proto.trim().is_empty() {
                    start(app, true);
                }
            }
        },
    )
}

fn action(s: &State) -> El {
    let name = if s.ready {
        "Send"
    } else if s.running() {
        "Cancel"
    } else if s.catalog.is_empty() {
        if s.proto.trim().is_empty() {
            "Discover"
        } else {
            "Load proto"
        }
    } else if s.method().is_none() {
        return line(0.)
            .size(96., 34.)
            .justify_center()
            .radius(6.)
            .fill(rgb(ROW_SELECTED))
            .child(bold("Invoke", 13., MUT))
            .disabled(true)
            .help("Select a method to invoke");
    } else {
        "Invoke"
    };
    let primary = control(
        line(6.)
            .h(34.)
            .min_w(96.)
            .px(12.)
            .justify_center()
            .radius(6.)
            .fill(rgb(PRIMARY))
            .hover_fill(rgb(PRIMARY_HOVER))
            .child(caption(name, 13., 600., ON_PRIMARY)),
        name,
        submit,
    )
    .help(format!("{name}  {}", key_hint!("Enter")));
    if s.ready {
        line(8.)
            .child(secondary("Cancel", cancel))
            .child(secondary("End stream", |app| close_stream(draft(app))))
            .child(primary)
    } else {
        primary
    }
}

fn request_bar(app: &App, s: &State, width: f32) -> El {
    let host = endpoint(app, s).key("grpc-address");
    let selector = method_selector(s);
    if width < 660. || (s.ready && width < 900.) {
        col()
            .gap(8.)
            .child(host)
            .child(line(8.).child(selector.grow(1.).min_w(0.)).child(action(s)))
    } else {
        line(8.)
            .child(host)
            .child(selector.w((width * 0.33).min(420.)))
            .child(action(s))
    }
}

fn methods(app: &App, s: &State, narrow: bool) -> El {
    let mut list = col().gap(6.);
    if s.running() {
        return list.child(label(
            "Wait for the operation to finish or choose Cancel.",
            13.,
            MUT,
        ));
    }
    let path = fields::input(
        app,
        "grpc-file",
        &s.proto,
        "Absolute .proto path or leave blank for server reflection",
        |app, v| draft(app).set_proto(v),
    );
    let mut source = line(8.).child(field(path));
    if !s.proto.trim().is_empty() {
        source = source.child(secondary("Use reflection", |app| {
            draft(app).set_proto(String::new())
        }));
    }
    if !s.catalog.is_empty() {
        source = source.child(secondary("Refresh", |app| start(app, true)));
    }
    list = list.child(source);
    if s.catalog.is_empty() {
        return list.child(
            label(
                "Discover methods from the server or import a local .proto file.",
                13.,
                MUT,
            )
            .wrap_anywhere(),
        );
    }
    list.child(method_list(app, s, narrow, false))
}

fn method_list(app: &App, s: &State, narrow: bool, popup: bool) -> El {
    let search = fields::input(
        app,
        if popup {
            "grpc-picker-filter"
        } else {
            "grpc-filter"
        },
        &s.filter,
        "Filter by service or method",
        |app, v| draft(app).filter = v,
    );
    let search = if popup { search.autofocus() } else { search };
    let mut list = col().gap(4.);
    let query = s.filter.to_lowercase();
    let mut matched = false;
    for (i, m) in s.catalog.iter().enumerate() {
        let name = m.name();
        if !name.to_lowercase().contains(&query) {
            continue;
        }
        matched = true;
        let item = line(10.)
            .h(32.)
            .px(8.)
            .radius(4.)
            .key(format!("grpc-method-{i}"))
            .fill(rgb(if s.method == Some(i) {
                ROW_SELECTED
            } else {
                WELL
            }))
            .hover_fill(rgb(HOVER))
            .child(mono(&name, 13., INK).grow(1.).min_w(0.).truncate_middle())
            .children((!narrow).then(|| {
                label(&m.signature(), 12., MUT)
                    .max_w_frac(0.42)
                    .truncate_middle()
            }))
            .child(badge(m.mode()))
            .help(format!("{name}  {}", m.signature()));
        list = list.child(control(item, &name, move |app| {
            let st = draft(app);
            if st.method != Some(i) {
                st.clear_output();
            }
            st.method = Some(i);
            st.method_name = st.catalog[i].name();
            st.view = View::Message;
            app.fields.menu = None;
        }));
    }
    if !matched {
        list = list.child(label("No matching methods.", 13., MUT));
    }
    if popup {
        list = list.max_h(230.).min_h(0.).scroll(Default::default());
    }
    col()
        .gap(6.)
        .child(line(8.).child(field(search)))
        .child(list)
}

fn authorization(app: &App, s: &State) -> El {
    let inherited = app
        .ws
        .inherited_auth(context(app))
        .filter(|(_, a)| matches!(a.scheme, Auth::Basic | Auth::Header | Auth::Bearer));
    let mut choices = line(8.).h(30.);
    for (scheme, name) in [
        (Auth::None, "No auth"),
        (Auth::Bearer, "Bearer token"),
        (Auth::Basic, "Basic auth"),
        (Auth::Header, "API key"),
        (Auth::Inherit, "Inherit"),
    ] {
        if scheme == Auth::Inherit && inherited.is_none() && !s.inherit {
            continue;
        }
        let selected = if s.inherit {
            scheme == Auth::Inherit
        } else {
            scheme == s.auth.scheme
        };
        choices = choices.child(control(tab(name, selected, None), name, move |app| {
            let st = draft(app);
            if selected {
                return;
            }
            st.inherit = scheme == Auth::Inherit;
            st.auth = FolderAuth::default();
            if !st.inherit {
                st.auth.scheme = scheme;
            }
        }));
    }
    let mut form = col().gap(12.).child(choices);
    if s.inherit {
        let source = inherited.map_or("Unavailable", |(path, _)| path);
        return form
            .child(label(&format!("Authorization from {source}"), 13., MUT).wrap_anywhere());
    }
    let (key, value) = match s.auth.scheme {
        Auth::Header => (Some("Header name"), "API key"),
        Auth::Basic => (Some("Username"), "Password"),
        Auth::Bearer => (None, "Token"),
        _ => {
            return form.child(label(
                "No authorization credentials will be added.",
                13.,
                MUT,
            ));
        }
    };
    if let Some(key) = key {
        form = form.child(line(8.).child(label(key, 13., SOFT).w(98.)).child(field(
            fields::input(app, "grpc-auth-key", &s.auth.key, key, |app, v| {
                draft(app).auth.key = v
            }),
        )));
    }
    form.child(
        line(8.)
            .child(label(value, 13., SOFT).w(98.))
            .child(field(fields::secret(
                app,
                "grpc-secret",
                &s.auth.value,
                "Enter a value or {{variable}}",
                |app, v| draft(app).auth.value = v,
            ))),
    )
}

fn message(app: &App, s: &State, editor_height: f32) -> El {
    let mut editor = fields::multiline(
        app,
        "grpc-message",
        &s.payload,
        "Enter a JSON message",
        |app, text| draft(app).payload = text,
    );
    editor = editor
        .min_h(editor_height.max(80.))
        .color(rgb(JSON_INPUT))
        .px(8.)
        .py(6.)
        .fill(rgb(WELL))
        .radius(5.)
        .border(1., rgb(EDGE))
        .focus_within_ring(1., -1., rgb(PRIMARY));
    if s.payload.len() <= 32 * 1024 {
        editor = editor.color_spans_shared(syntax(&s.payload).into());
    }
    let mut tools = line(10.).h(26.).child(label("JSON", 12., SOFT));
    if let Some(m) = s.method() {
        tools = tools
            .child(divider())
            .child(label(&m.signature(), 12., MUT).min_w(0.).truncate_middle());
    }
    tools = tools.child(spacer());
    if s.method.is_some() && matches!(s.payload.trim(), "" | "{}") {
        tools = tools.child(secondary("Generate example", |app| {
            let s = draft(app);
            if let Some(m) = s.method() {
                match m.example_json() {
                    Ok(text) => s.payload = text,
                    Err(err) => app.notify(&err),
                }
            }
        }));
    }
    tools = tools.child(secondary("Beautify", |app| {
        let st = draft(app);
        match serde_json::from_str::<serde_json::Value>(&st.payload)
            .and_then(|v| serde_json::to_string_pretty(&v))
        {
            Ok(text) => st.payload = text,
            Err(e) => app.notify(&format!(
                "Check JSON at line {}, column {}.",
                e.line(),
                e.column()
            )),
        }
    }));
    col().gap(8.).child(tools).child(editor)
}

fn request(app: &App, s: &State, width: f32, editor_height: f32) -> El {
    let narrow = width < 660.;
    let mut tabs = line(if narrow { 12. } else { 20. })
        .h(36.)
        .border_sides([0., 0., 1., 0.], rgb(EDGE));
    for (view, name, extra) in [
        (View::Message, "Message", None),
        (
            View::Headers,
            "Metadata",
            (!s.headers.trim().is_empty()).then(|| dot(GREEN)),
        ),
        (
            View::Auth,
            "Authorization",
            (s.inherit || s.auth.scheme != Auth::None).then(|| dot(GREEN)),
        ),
        (
            View::Methods,
            if narrow {
                "Methods"
            } else {
                "Service definition"
            },
            (!s.catalog.is_empty()).then(|| badge(&s.catalog.len().to_string())),
        ),
    ] {
        tabs = tabs.child(control(
            tab(name, view == s.view, extra),
            name,
            move |app| draft(app).view = view,
        ));
    }
    let body = match s.view {
        View::Message => message(app, s, editor_height),
        View::Headers | View::Auth if s.running() => label(
            "Cancel or finish the call before editing credentials and metadata.",
            13.,
            MUT,
        )
        .wrap_anywhere(),
        View::Auth => authorization(app, s),
        View::Headers => col()
            .gap(8.)
            .child(
                label(
                    "One key: value per line. Repeat a key to send multiple values.",
                    13.,
                    MUT,
                )
                .wrap_anywhere(),
            )
            .child(fields::multiline(
                app,
                "grpc-metadata",
                &s.headers,
                "x-request-id: {{request_id}}",
                |app, text| draft(app).headers = text,
            )),
        View::Methods => methods(app, s, narrow),
    };
    col()
        .px(14.)
        .child(heading(app, s, narrow))
        .child(request_bar(app, s, width))
        .child(tabs)
        .child(
            col()
                .key(format!("grpc-form-{}-{}", app.tab().id, s.view as u8))
                .grow(1.)
                .min_h(0.)
                .py(8.)
                .scroll(Default::default())
                .child(body),
        )
}

fn visible(s: &State) -> impl Iterator<Item = (&str, bool)> {
    s.output
        .iter()
        .filter_map(|entry| entry.text(s.output_view).map(|text| (text, entry.error)))
}

fn response(s: &State, width: f32) -> El {
    let narrow = width < 660.;
    let mut tabs = line(if narrow { 10. } else { 18. })
        .key("grpc-result-tabs")
        .h(36.);
    for (kind, name) in [
        (Output::Response, "Response"),
        (Output::Metadata, "Metadata"),
        (Output::Events, "Events"),
    ] {
        tabs = tabs.child(control(
            tab(name, s.output_view == kind, None).key(format!("grpc-result-{name}")),
            name,
            move |app| draft(app).output_view = kind,
        ));
    }
    let mut tools = line(10.).key("grpc-result-tools").h(32.);
    let color = if s.invalid {
        WARNING
    } else if s.status.starts_with("OK") || s.ready {
        GREEN
    } else {
        MUT
    };
    if s.status != "Idle" {
        tools = tools
            .child(dot(color))
            .child(label(&s.status, 12., color).truncate().max_w(160.));
        if let Some(elapsed) = s.elapsed {
            tools = tools.child(line(10.).key("grpc-elapsed").child(divider()).child(label(
                &format!("{} ms", elapsed.as_millis()),
                12.,
                MUT,
            )));
        }
    }
    if !s.output.is_empty() {
        tools = tools.child(
            secondary("Clear", |app| {
                draft(app).clear_output();
            })
            .key("grpc-clear"),
        );
        if visible(s).next().is_some() {
            tools = tools.child(
                crate::dialogs::action(
                    button("Copy", Some("copy")),
                    "Copy displayed data",
                    |app, tx| {
                        tx.copy(
                            visible(draft(app))
                                .map(|(text, _)| text)
                                .collect::<Vec<_>>()
                                .join("\n\n"),
                        );
                    },
                )
                .key("grpc-copy"),
            );
        }
    }
    let header = if narrow && s.status != "Idle" {
        col().child(tabs).child(tools)
    } else {
        tabs.child(spacer()).child(tools)
    };
    let result = col()
        .px(14.)
        .grow(1.)
        .min_h(0.)
        .child(header.border_sides([0., 0., 1., 0.], rgb(EDGE)));
    if visible(s).next().is_none() {
        let hint = match s.output_view {
            Output::Metadata => "Response headers and trailers will appear here.",
            Output::Events => "Connection and message events will appear here.",
            Output::Response if s.running() => "Waiting for the server…",
            Output::Response if s.catalog.is_empty() => {
                "Enter a server address and choose Discover, or import a .proto file."
            }
            Output::Response if s.method.is_none() => {
                "Select a method from the service definition."
            }
            _ => key_hint!("Choose Invoke or press ", "Enter", " to send the message."),
        };
        return result.child(
            col()
                .center()
                .grow(1.)
                .gap(10.)
                .child(icon("protocol", 24., DIM))
                .child(label(hint, 13., MUT).wrap_anywhere()),
        );
    }
    let body = col()
        .key(format!("grpc-output-{}", s.output_view as u8))
        .grow(1.)
        .min_h(0.)
        .py(10.)
        .scroll(Default::default())
        .child(output::rows(s, s.output_view));
    result.child(body)
}

pub fn workspace(app: &App, s: &State, width: f32, height: f32, overlays: &mut Vec<El>) -> El {
    if app.fields.menu == Some("grpc-picker") {
        Popover::new("grpc-picker")
            .anchor_key("grpc-selector")
            .open(true)
            .label("Select gRPC method")
            .placement(Placement::BottomEnd)
            .width(440.)
            .padding(8.)
            .child(method_list(app, s, true, true))
            .on_close(|app: &mut App| app.fields.menu = None)
            .build_overlay(crate::ui::neutral_kit(), overlays);
    }
    // Header, endpoint bar, request tabs, JSON tools and vertical insets.
    let fixed = 38.
        + 34.
        + 36.
        + 34.
        + 16.
        + if width < 660. || (s.ready && width < 900.) {
            42.
        } else {
            0.
        };
    let min = fixed + 32.;
    let max = (height - 220.).max(min);
    let split = if s.split > 0. {
        s.split
    } else {
        (height - 70.) * 0.51
    }
    .clamp(min, max);
    let divider = row()
        .center()
        .h(7.)
        .cursor(Cursor::ResizeRow)
        .label("Resize gRPC editor")
        .child(el().h(1.).grow(1.).fill(rgb(EDGE)))
        .child(el().size(34., 3.).radius(1.5).fill(rgb(DIM)))
        .child(el().h(1.).grow(1.).fill(rgb(EDGE)))
        .on_drag(move |app: &mut App, d: &mut Drag, tx: &mut Tx| {
            tx.instant();
            match d.phase {
                Phase::Down => d.data = split,
                Phase::Move => draft(app).split = (d.data + d.dy).clamp(min, max),
                Phase::Up if d.clicks == 2 => draft(app).split = 0.,
                _ => (),
            }
        });
    col()
        .key(format!("grpc-{}", app.tab().id))
        .grow(1.)
        .min_h(0.)
        .min_w(0.)
        .child(request(app, s, width, split - fixed).h(split).min_h(0.))
        .child(divider)
        .child(response(s, width))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Dialog;

    #[test]
    fn websocket_opens_as_its_own_session_tab() {
        let mut app = App::default();
        app.new_tab();
        open_socket(&mut app);
        assert_eq!(app.dialog, Dialog::None);
        assert_eq!(app.tabs.len(), 2);
        assert!(app.tab().grpc.as_ref().is_some_and(|g| g.is_socket()));
        assert_eq!(app.tab().grpc.as_ref().unwrap().title(), "WebSocket");
        draft(&mut app).endpoint = "ws://localhost:8080/chat".into();
        assert_eq!(
            app.tab().grpc.as_ref().unwrap().title(),
            "localhost:8080/chat"
        );
        // Submitting a socket tab connects; it never starts gRPC discovery.
        draft(&mut app).endpoint = "not a url".into();
        submit(&mut app);
        assert!(draft(&mut app).catalog.is_empty());
        assert_ne!(draft(&mut app).status, "Discovering…");
        app.persist();
        assert!(app.ws.tabs.is_empty());
    }

    #[test]
    fn grpc_tabs_keep_independent_drafts_out_of_http_storage() {
        let mut app = App::default();
        app.new_tab();
        app.edit(|r| r.url = "https://example.test".into());
        open(&mut app);
        draft(&mut app).payload = "private draft".into();
        draft(&mut app).headers = "authorization: secret".into();
        open(&mut app);
        assert_eq!(draft(&mut app).payload, "{}");
        app.select(1);
        assert_eq!(draft(&mut app).payload, "private draft");
        app.save();
        assert_eq!(app.dialog, Dialog::None);
        let saved = model::Request {
            revision: 1,
            ..Default::default()
        };
        app.ws.requests.push(saved.clone());
        app.open(&saved.id);
        assert_eq!(app.tabs.len(), 4);
        app.select(1);
        assert!(app.grpc_active());
        app.persist();
        assert_eq!(app.ws.tabs, vec![saved.id]);
        assert!(
            !serde_json::to_string(&app.ws)
                .unwrap()
                .contains("private draft")
        );
        app.close(1);
        app.select(0);
        assert_eq!(app.tab().request.url, "https://example.test");
    }

    #[test]
    fn response_and_metadata_can_be_copied_separately_from_events() {
        let mut s = State::new(false, 30);
        s.record(Output::Events, "Sent".into());
        s.record(Output::Metadata, "Headers".into());
        s.record(Output::Response, "{}".into());
        assert_eq!(visible(&s).collect::<Vec<_>>(), [("{}", false)]);
        s.output_view = Output::Metadata;
        assert_eq!(visible(&s).collect::<Vec<_>>(), [("Headers", false)]);
        s.output_view = Output::Events;
        assert_eq!(visible(&s).count(), 3);
        s.fail("Server unavailable".into());
        assert_eq!(visible(&s).next(), Some(("Server unavailable", true)));
        set_endpoint(&mut s, "localhost:50051".into());
        assert!(s.output.is_empty() && !s.invalid);
    }

    #[test]
    fn auth_expands_variables_and_rejects_duplicate_metadata() {
        let vars = BTreeMap::from([("key".into(), "value".into())]);
        let auth = FolderAuth {
            scheme: Auth::Bearer,
            value: "{{key}}".into(),
            ..Default::default()
        };
        assert_eq!(
            metadata("x-test: hello", &vars, Some(&auth)).unwrap(),
            "x-test: hello\nauthorization: Bearer value"
        );
        assert!(metadata("Authorization: another", &vars, Some(&auth)).is_err());
    }
}
