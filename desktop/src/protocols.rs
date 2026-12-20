//! Ephemeral protocol sessions. Closing a gRPC or WebSocket tab drops its worker.
//! Only the editable template crosses the persistence boundary.
pub mod grpc;
mod output;
use crate::{
    State as App,
    dialogs::{primary, secondary},
    fields,
    ui::*,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use model::{Auth, FolderAuth, Protocol, ProtocolKind};
use protocol_client::{Command, Event, Job, Method, Session};
use rune::Tx;
use std::{
    collections::{BTreeMap, VecDeque},
    time::Duration,
};

#[derive(Clone, Copy, PartialEq, Default)]
enum View {
    #[default]
    Message,
    Headers,
    Methods,
    Auth,
}
#[derive(Default, Clone, Copy, PartialEq)]
enum Output {
    #[default]
    Response,
    Metadata,
    Events,
}
struct Entry {
    id: u64,
    breaks: Vec<usize>,
    kind: Output,
    error: bool,
    text_start: usize,
    event: Box<str>,
}
#[derive(Default)]
pub struct State {
    socket: bool,
    binary: bool,
    inherit: bool,
    pending: VecDeque<String>,
    view: View,
    endpoint: String,
    proto: String,
    seconds: String,
    method_name: String,
    headers: String,
    payload: String,
    catalog: Vec<Method>,
    method: Option<usize>,
    worker: Option<Session>,
    ready: bool,
    status: String,
    invalid: bool,
    output: VecDeque<Entry>,
    sequence: u64,
    output_view: Output,
    filter: String,
    auth: FolderAuth,
    elapsed: Option<Duration>,
    split: f32,
}
pub fn open(app: &mut App) {
    let folder = context(app).to_owned();
    app.dismiss();
    app.new_grpc(folder, State::new(false, app.ws.timeout));
}
/// WebSocket sessions open in their own tab, like gRPC, so a connection can
/// stay up while you work in other requests.
pub fn open_socket(app: &mut App) {
    let folder = context(app).to_owned();
    app.dismiss();
    app.new_grpc(folder, State::new(true, app.ws.timeout));
}

impl State {
    fn new(socket: bool, timeout: u64) -> Self {
        let seconds = timeout.clamp(1, 3600).to_string();
        Self {
            socket,
            seconds,
            payload: if socket { String::new() } else { "{}".into() },
            status: "Idle".into(),
            ..Default::default()
        }
    }
    fn method(&self) -> Option<&Method> {
        self.method.and_then(|i| self.catalog.get(i))
    }
    pub fn running(&self) -> bool {
        self.worker.is_some()
    }
    pub fn restore(p: &Protocol) -> Self {
        let mut state = Self {
            endpoint: p.endpoint.clone(),
            headers: p.headers.clone(),
            seconds: p.timeout.clone(),
            payload: p.message.clone(),
            status: "Idle".into(),
            ..Default::default()
        };
        match &p.kind {
            ProtocolKind::WebSocket { binary } => {
                state.socket = true;
                state.binary = *binary;
            }
            ProtocolKind::Grpc { proto_path, method } => {
                state.proto.clone_from(proto_path);
                state.method_name.clone_from(method);
            }
        }
        if p.auth.scheme == Auth::Inherit {
            state.inherit = true;
        } else {
            state.auth.clone_from(&p.auth);
        }
        state
    }

    pub fn definition(&self) -> Protocol {
        Protocol {
            kind: if self.socket {
                ProtocolKind::WebSocket {
                    binary: self.binary,
                }
            } else {
                ProtocolKind::Grpc {
                    proto_path: self.proto.clone(),
                    method: self.method_name.clone(),
                }
            },
            endpoint: self.endpoint.clone(),
            headers: self.headers.clone(),
            timeout: self.seconds.clone(),
            message: self.payload.clone(),
            auth: if self.inherit {
                FolderAuth {
                    scheme: Auth::Inherit,
                    ..Default::default()
                }
            } else {
                self.auth.clone()
            },
        }
    }

    // Called on every frame: compare without copying large message templates.
    pub fn changed(&self, p: &Protocol) -> bool {
        self.endpoint != p.endpoint
            || self.headers != p.headers
            || self.seconds != p.timeout
            || self.payload != p.message
            || (if self.inherit {
                p.auth.scheme != Auth::Inherit
            } else {
                self.auth != p.auth
            })
            || match &p.kind {
                ProtocolKind::WebSocket { binary } => !self.socket || self.binary != *binary,
                ProtocolKind::Grpc { proto_path, method } => {
                    self.socket || self.proto != *proto_path || self.method_name != *method
                }
            }
    }

    pub fn is_socket(&self) -> bool {
        self.socket
    }
    pub fn title(&self) -> String {
        if self.socket {
            let endpoint = self
                .endpoint
                .trim()
                .split(['?', '#'])
                .next()
                .unwrap_or_default();
            let host = endpoint
                .split_once("://")
                .map_or(endpoint, |(_, rest)| rest);
            let authority = host.split('/').next().unwrap_or_default();
            let title = authority.rfind('@').map_or(host, |i| &host[i + 1..]);
            return if title.is_empty() {
                "WebSocket".into()
            } else {
                title.to_owned()
            };
        }
        self.method()
            .map(|m| m.name().rsplit('/').next().unwrap().to_owned())
            .unwrap_or_else(|| "Untitled".into())
    }
    pub fn detach_auth(&mut self) {
        self.inherit = false;
    }
    fn record(&mut self, kind: Output, text: String) {
        self.push_entry(kind, text, false);
    }
    fn push_entry(&mut self, kind: Output, text: String, error: bool) {
        let time = chrono::Local::now().format("%H:%M:%S%.3f");
        let arrow = if kind == Output::Response && !error {
            "↓  "
        } else {
            ""
        };
        // Response and metadata views borrow the payload from the event log.
        let event = format!("{time}  {arrow}{text}").into_boxed_str();
        self.sequence += 1;
        self.output.push_front(Entry {
            id: self.sequence,
            breaks: output::breaks(&text),
            kind,
            text_start: event.len() - text.len(),
            event,
            error,
        });
        let mut bytes = self.output.iter().map(|e| e.event.len()).sum::<usize>();
        while self.output.len() > 1 && (self.output.len() > 80 || bytes > 256 * 1024) {
            // Keep handshake/response headers and trailers across message bursts.
            // Always retain the newest entry, even if metadata alone fills the budget.
            let oldest = (1..self.output.len())
                .rev()
                .find(|&i| self.output[i].kind != Output::Metadata)
                .unwrap_or(self.output.len() - 1);
            bytes -= self.output.remove(oldest).unwrap().event.len();
        }
    }
    // Keep templates for the event log. Expanded credentials stay in the worker.
    fn enqueue_preview(&mut self) {
        let preview = if self.payload.len() > 4096 {
            format!(
                "{}…",
                &self.payload[..self.payload.floor_char_boundary(4096)]
            )
        } else {
            self.payload.clone()
        };
        self.pending.push_back(preview);
    }
    fn fail(&mut self, err: String) {
        self.status = "Error".into();
        self.invalid = true;
        self.output_view = Output::Response;
        self.push_entry(Output::Response, err, true);
    }
    pub(crate) fn stop(&mut self, status: &str) {
        self.elapsed = self.worker.take().map(|worker| worker.elapsed());
        self.ready = false;
        self.status = status.into();
        self.invalid = false;
    }
    fn clear_output(&mut self) {
        self.output.clear();
        if !self.running() {
            self.status = "Idle".into();
            self.invalid = false;
            self.elapsed = None;
        }
    }
    fn set_proto(&mut self, path: String) {
        self.clear_output();
        self.proto = path;
        self.clear_catalog();
    }
    fn clear_catalog(&mut self) {
        self.filter.clear();
        self.catalog.clear();
        self.method = None;
    }
}

fn rebind(name: &str, mut methods: impl Iterator<Item = String>) -> Option<usize> {
    methods.position(|candidate| candidate == name)
}

pub fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    if !s.running() {
        return false;
    }
    let changed = drain(s, |s| s.worker.as_mut().and_then(Session::poll));
    if s.running() {
        // Even a momentarily empty queue may be refilling after backpressure.
        // Only return to the idle cadence after a poll with no work.
        tx.wake_at(if changed { now } else { now + 0.045 });
    }
    changed
}

// Drain multiple worker queuefuls when possible, yielding to input and paint
// even if the peer produces messages faster than we can consume them.
const POLL_BATCH: usize = 128;
fn drain(s: &mut State, mut next: impl FnMut(&mut State) -> Option<Event>) -> bool {
    let start = std::time::Instant::now();
    let mut changed = false;
    for _ in 0..POLL_BATCH {
        let Some(event) = next(s) else {
            break;
        };
        changed = true;
        match event {
            Event::Catalog(list) => {
                s.catalog = list;
                s.method = rebind(&s.method_name, s.catalog.iter().map(Method::name));
                s.view = View::Methods;
            }
            Event::Info(text) => s.record(Output::Metadata, text),
            Event::Connected => {
                s.ready = true;
                s.status = if s.socket { "Connected" } else { "Streaming" }.into();
            }
            Event::Sent => {
                s.invalid = false;
                if s.ready {
                    s.status = if s.socket { "Connected" } else { "Streaming" }.into();
                }
                let preview = s.pending.pop_front().unwrap_or_default();
                s.record(Output::Events, format!("↑  {preview}"))
            }
            Event::Message(text) => {
                if !s.socket && !s.ready && !s.invalid {
                    s.status = "Receiving…".into();
                }
                s.record(Output::Response, text)
            }
            Event::Invalid(err) => {
                s.pending.pop_front();
                s.fail(err)
            }
            Event::Finished(result) => {
                s.elapsed = s.worker.take().map(|worker| worker.elapsed());
                s.ready = false;
                match result {
                    Ok(text) => {
                        s.invalid = false;
                        s.status = text.clone();
                        s.record(Output::Events, text)
                    }
                    Err(err) => s.fail(err),
                }
                break;
            }
        }
        if start.elapsed() >= Duration::from_millis(2) {
            break;
        }
    }
    changed
}

fn context(app: &App) -> &str {
    app.config().map_or(&app.tab().request.folder, |c| &c.path)
}

fn metadata(
    raw: &str,
    vars: &BTreeMap<String, String>,
    auth: Option<&FolderAuth>,
) -> Result<String, String> {
    let expand = |source: &str| {
        let out = model::expand(source, vars)?;
        if out.contains(['\n', '\r', '\0']) {
            return Err("Header values must fit on a single line.".into());
        }
        Ok(out)
    };
    let mut headers = raw
        .lines()
        .map(expand)
        .collect::<Result<Vec<_>, String>>()?;
    if let Some(auth) = auth {
        let secret = expand(&auth.value)?;
        let (name, value) = match auth.scheme {
            Auth::Bearer => ("authorization".to_owned(), format!("Bearer {secret}")),
            Auth::Basic => {
                let username = expand(&auth.key)?;
                let token = STANDARD.encode(format!("{username}:{secret}"));
                ("authorization".to_owned(), format!("Basic {token}"))
            }
            Auth::Header => (expand(&auth.key)?, secret),
            _ => return Err("Inherited auth must use Bearer, Basic, or an API key header.".into()),
        };
        if name.contains(':')
            || headers.iter().any(|h| {
                h.split_once(':')
                    .is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case(name.trim()))
            })
        {
            return Err("Invalid or duplicate authorization header.".into());
        }
        headers.push(format!("{name}: {value}"));
    }
    Ok(headers.join("\n"))
}

fn session(app: &mut App) -> &mut State {
    grpc::draft(app)
}

fn start(app: &mut App, discover: bool) {
    launch(app, discover, None)
}

pub fn confirm(app: &mut App, discover: bool) {
    let approved = std::mem::take(&mut app.target);
    app.dismiss();
    if app.grpc_active() {
        launch(app, discover, Some(&approved));
    }
}

#[cfg(test)]
pub(crate) fn start_for_test(app: &mut App, discover: bool) {
    start(app, discover);
}

fn launch(app: &mut App, discover: bool, approved: Option<&str>) {
    let target = app.tab().draft();
    if !app.allow_team_send(&[&target]) {
        return;
    }
    let vars = app.ws.vars_for(context(app));
    let s = session(app);
    // Confirm the actual destination, including after edits, moves and variable changes.
    if !(discover && !s.proto.trim().is_empty())
        && (s.inherit
            || s.auth.scheme != Auth::None
            || !s.headers.trim().is_empty()
            || s.endpoint.contains("{{")
            || s.payload.contains("{{"))
    {
        let endpoint = match model::expand(&s.endpoint, &vars) {
            Ok(value) => value,
            Err(err) => return s.fail(err),
        };
        let origin = match protocol_client::origin(&endpoint, s.socket) {
            Ok(value) => value,
            Err(err) => return s.fail(err),
        };
        if approved != Some(&origin) {
            app.show(crate::Dialog::ProtocolConnect(discover));
            app.target = origin;
            return;
        }
    }
    let parent = app.ws.inherited_auth(context(app)).map(|(_, a)| a.clone());
    let s = session(app);
    if s.running() {
        return;
    }
    s.clear_output();
    s.output_view = Output::Response;
    let launch = || -> Result<Session, String> {
        let timeout = s
            .seconds
            .trim()
            .parse::<u64>()
            .ok()
            .filter(|v| (1..=3600).contains(v))
            .ok_or("Enter a timeout of 1–3600 seconds.")?;
        let job = if discover && !s.proto.trim().is_empty() {
            Job::Discover {
                endpoint: String::new(),
                metadata: String::new(),
                proto_path: s.proto.clone(),
            }
        } else {
            let endpoint = model::expand(&s.endpoint, &vars)?;
            let inherited = if s.inherit {
                Some(
                    parent
                        .as_ref()
                        .ok_or("Parent authorization is unavailable.")?,
                )
            } else if s.auth.scheme != Auth::None {
                if s.auth.value.trim().is_empty() {
                    return Err("Enter a credential in Authorization.".into());
                }
                Some(&s.auth)
            } else {
                None
            };
            let headers = metadata(&s.headers, &vars, inherited)?;
            if s.socket {
                Job::WebSocket { endpoint, headers }
            } else if discover {
                Job::Discover {
                    endpoint,
                    metadata: headers,
                    proto_path: String::new(),
                }
            } else {
                let method = s
                    .method()
                    .ok_or("Discover methods and select a method first.")?
                    .clone();
                Job::Invoke {
                    endpoint,
                    metadata: headers,
                    method,
                    json: model::expand(&s.payload, &vars)?,
                }
            }
        };
        Session::start(job, Duration::from_secs(timeout))
    };
    match launch() {
        Ok(worker) => {
            if discover {
                s.clear_catalog();
            }
            s.pending.clear();
            if !discover && !s.socket {
                s.enqueue_preview();
            }
            s.worker = Some(worker);
            s.ready = false;
            s.invalid = false;
            s.status = if discover {
                "Discovering…"
            } else if s.socket {
                "Connecting…"
            } else {
                "Invoking…"
            }
            .into();
            if !discover {
                s.view = View::Message;
            }
        }
        Err(err) => s.fail(err),
    }
}

fn send(app: &mut App) {
    let vars = app.ws.vars_for(context(app));
    let s = session(app);
    let Some(worker) = &s.worker else { return };
    let res = model::expand(&s.payload, &vars).and_then(|text| {
        worker.send(if s.binary {
            Command::BinaryBase64(text)
        } else {
            Command::Text(text)
        })
    });
    match res {
        Ok(()) => s.enqueue_preview(),
        Err(e) => s.fail(e),
    }
}

fn field(input: El) -> El {
    line(0.)
        .h(29.)
        .px(8.)
        .grow(1.)
        .min_w(0.)
        .radius(5.)
        .fill(rgb(WELL))
        .border(1., rgb(FIELD_EDGE))
        .focus_within_ring(1., -1., rgb(PRIMARY))
        .child(input)
}
fn control(el: El, title: &str, action: impl Fn(&mut App) + 'static) -> El {
    el.role("button")
        .label(title)
        .focusable(true)
        .press_on_return()
        .focus_ring(1., -1., rgb(PRIMARY))
        .on_press(move |s: &mut App, tx: &mut Tx| {
            tx.instant();
            action(s)
        })
}
fn top(s: &App, state: &State) -> El {
    let running = state.worker.is_some();
    let mut bar =
        line(10.)
            .h(38.)
            .child(icon("socket", 16., MUT))
            .child(bold("WebSocket", 13., INK));
    bar = bar.child(if s.is_viewer() {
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
    let parent =
        s.ws.inherited_auth(context(s))
            .filter(|(_, auth)| matches!(auth.scheme, Auth::Bearer | Auth::Basic | Auth::Header));
    if state.inherit || parent.is_some() {
        let title = parent.map_or_else(
            || "Inherit (unavailable)".to_owned(),
            |(path, auth)| format!("Inherit {:?} from {path}", auth.scheme),
        );
        let mut mark = row()
            .size(13., 13.)
            .center()
            .radius(3.)
            .border(1., rgb(FIELD_EDGE));
        if state.inherit {
            mark = mark
                .fill(rgb(CHECKED))
                .child(icon("check", 10., ON_PRIMARY));
        }
        let toggle = line(6.)
            .h(24.)
            .child(mark)
            .child(label(&title, 12., SOFT).truncate().max_w(220.))
            .help(&title);
        bar = bar.child(divider()).child(if running {
            toggle
        } else {
            toggle
                .role("checkbox")
                .label(title)
                .checked(state.inherit)
                .focusable(true)
                .press_on_return()
                .on_press(|app: &mut App, tx: &mut Tx| {
                    tx.instant();
                    let s = grpc::draft(app);
                    s.inherit = !s.inherit;
                })
        });
    }
    let seconds = if running {
        mono(&state.seconds, 12., SOFT)
    } else {
        fields::input(s, "protocol-timeout", &state.seconds, "30", |app, value| {
            grpc::draft(app).seconds = value
        })
    };
    bar.child(spacer())
        .child(
            line(6.)
                .key("socket-status")
                .child(dot(if state.invalid {
                    WARNING
                } else if running {
                    GREEN
                } else {
                    DIM
                }))
                .child(
                    label(
                        &state.status,
                        12.,
                        if state.invalid { WARNING } else { SOFT },
                    )
                    .max_w(200.)
                    .truncate(),
                ),
        )
        .child(divider())
        .child(
            line(6.)
                .child(label("Handshake timeout", 12., MUT))
                .child(row().w(58.).child(field(seconds)))
                .child(label("s", 12., MUT)),
        )
}

fn close_stream(st: &mut State) {
    if let Some(worker) = &st.worker {
        if let Err(e) = worker.send(Command::Close) {
            st.fail(e);
            return;
        }
        st.ready = false;
        st.status = if st.socket {
            "Closing…"
        } else {
            "Receiving…"
        }
        .into();
    }
}

fn address(s: &App, st: &State) -> El {
    let host = if st.running() {
        mono(&st.endpoint, 13., SOFT).truncate_middle()
    } else {
        fields::input(
            s,
            "grpc-endpoint",
            &st.endpoint,
            "ws://localhost:8080",
            |s, v| {
                let st = grpc::draft(s);
                st.inherit = false;
                st.endpoint = v;
            },
        )
        .autofocus()
        .on_submit(|s: &mut App, _| grpc::submit(s))
    };
    let bar = line(8.).child(field(host).h(34.));
    // Send is always visible next to the message box; it is disabled until
    // the socket is connected so the flow reads Connect → Send.
    if st.ready {
        bar.child(secondary("Disconnect", |s| close_stream(grpc::draft(s))))
    } else if st.running() {
        bar.child(secondary("Cancel", |s| grpc::draft(s).stop("Cancelled")))
    } else {
        bar.child(primary("Connect", |s, _| start(s, false)).key("socket-connect"))
    }
}

fn box_style() -> El {
    col()
        .grow(1.)
        .min_h(0.)
        .min_w(0.)
        .padding(8.)
        .radius(5.)
        .fill(rgb(WELL))
        .border(1., rgb(EDGE))
        .scroll(Default::default())
}
fn panes(app: &App, s: &State) -> El {
    let mut tabs = line(13.).h(30.);
    for (view, title) in [(View::Message, "Message"), (View::Headers, "Headers")] {
        let t = tab(title, s.view == view, None);
        tabs = tabs.child(control(t, title, move |s| grpc::draft(s).view = view));
    }
    if s.view == View::Message {
        // A labelled segmented choice instead of one button whose text is
        // either the state or the action.
        let kind = |title: &'static str, binary: bool| {
            let selected = s.binary == binary;
            let mut item = row().h(21.).px(8.).center().radius(4.).child(label(
                title,
                12.,
                if selected { INK } else { MUT },
            ));
            if selected {
                item = item.fill(rgb(SEGMENT));
            }
            control(item, title, move |s| grpc::draft(s).binary = binary)
        };
        tabs = tabs.child(spacer()).child(
            line(1.)
                .h(25.)
                .px(2.)
                .radius(6.)
                .border(1., rgb(LINE))
                .fill(rgb(CANVAS))
                .child(kind("Text", false))
                .child(kind("Base64", true)),
        );
    }
    let body = match s.view {
        View::Message | View::Methods | View::Auth => fields::multiline(
            app,
            "protocol-message",
            &s.payload,
            if s.binary {
                "Base64 binary message"
            } else {
                "Text message"
            },
            |s, text| grpc::draft(s).payload = text,
        ),
        View::Headers if s.worker.is_some() => {
            label("Disconnect or cancel before editing headers.", 13., MUT).wrap_anywhere()
        }
        View::Headers => fields::multiline(
            app,
            "protocol-headers",
            &s.headers,
            "Sec-WebSocket-Protocol: chat\nOne header per line",
            |s, text| grpc::draft(s).headers = text,
        ),
    };
    let mut left = col()
        .w_frac(0.42)
        .min_h(0.)
        .gap(6.)
        .child(tabs)
        .child(box_style().child(body));
    if s.view == View::Message {
        let send_button = if s.ready {
            primary("Send", |s, _| send(s)).key("socket-send")
        } else {
            crate::dialogs::primary_disabled("Send", "Connect first").key("socket-send")
        };
        left = left.child(
            line(8.)
                .h(30.)
                .child(label(
                    if s.ready {
                        key_hint!("", "Enter", " sends the message.")
                    } else {
                        "Connect to send messages."
                    },
                    12.,
                    MUT,
                ))
                .child(spacer())
                .child(send_button),
        );
    }
    let mut right = line(7.)
        .h(30.)
        .child(bold("Events", 13., SOFT))
        .child(spacer());
    let mut log = box_style().key("socket-events");
    if s.output.is_empty() {
        log = log.child(label(
            "Connection events and messages appear here.",
            13.,
            DIM,
        ));
    } else {
        right = right
            .child(control(button("Clear", None), "Clear events", |s| {
                grpc::draft(s).output.clear()
            }))
            .child(
                button("Copy", Some("copy"))
                    .role("button")
                    .label("Copy events")
                    .focusable(true)
                    .press_on_return()
                    .on_press(|s: &mut App, tx: &mut Tx| {
                        tx.copy(
                            grpc::draft(s)
                                .output
                                .iter()
                                .map(|e| e.event.as_ref())
                                .collect::<Vec<_>>()
                                .join("\n\n"),
                        )
                    }),
            );
        log = log.child(output::rows(s, Output::Events));
    }
    row().gap(14.).grow(1.).min_h(0.).child(left).child(
        col()
            .grow(1.)
            .min_w(0.)
            .min_h(0.)
            .gap(6.)
            .child(right)
            .child(log),
    )
}

/// A WebSocket tab: heading, address bar, then message and events side by side.
pub fn socket_workspace(app: &App, s: &State) -> El {
    col()
        .key(format!("socket-{}", app.tab().id))
        .grow(1.)
        .min_h(0.)
        .min_w(0.)
        .px(14.)
        .pb(14.)
        .gap(10.)
        .child(top(app, s))
        .child(address(app, s))
        .child(panes(app, s))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Dialog;

    #[test]
    fn socket_titles_omit_credentials_and_query_values() {
        let mut s = State::new(true, 30);
        s.endpoint = "wss://user:secret@localhost:8080/chat?token=private".into();
        assert_eq!(s.title(), "localhost:8080/chat");
    }

    #[test]
    fn event_budget_includes_the_newest_message_and_timestamps() {
        let mut s = State::new(false, 30);
        for _ in 0..4 {
            s.record(Output::Response, "x".repeat(64 * 1024));
        }
        assert!(s.output.iter().map(|e| e.event.len()).sum::<usize>() <= 256 * 1024);
        assert_eq!(s.output.len(), 3);
    }

    #[test]
    fn incoming_messages_after_validation_errors_keep_their_direction() {
        let mut s = State::new(true, 30);
        s.fail("Invalid base64".into());
        s.record(Output::Response, "Hello".into());
        assert!(s.output[0].event.ends_with("↓  Hello"));
        assert!(!s.output[0].error);
        assert!(s.output[1].error);
        assert!(!s.output[1].event.contains('↓'));
    }

    #[test]
    fn rebind_uses_the_qualified_name_not_catalog_order() {
        let methods = || {
            ["other.Echo/Call", "one.Echo/Call"]
                .into_iter()
                .map(String::from)
        };
        assert_eq!(rebind("one.Echo/Call", methods()), Some(1));
        assert_eq!(rebind("missing.Echo/Call", methods()), None);
    }

    #[test]
    fn credentials_require_the_current_origin_and_output_is_not_a_draft() {
        for socket in [false, true] {
            let mut app = App::default();
            app.new_tab();
            app.new_grpc("Example".into(), State::new(socket, 42));
            let st = session(&mut app);
            st.record(Output::Response, "PRIVATE_FRAME".into());
            assert!(!app.tab().edited());
            assert!(
                !serde_json::to_string(&app.tab().draft())
                    .unwrap()
                    .contains("PRIVATE_FRAME")
            );
            let scheme = if socket { "wss" } else { "https" };
            let st = session(&mut app);
            st.endpoint = format!("{scheme}://one.test");
            st.headers = "authorization: Bearer {{token}}".into();
            start(&mut app, !socket);
            assert_eq!(app.dialog, Dialog::ProtocolConnect(!socket));
            session(&mut app).endpoint = format!("{scheme}://two.test");
            confirm(&mut app, !socket);
            assert_eq!(app.target, format!("{scheme}://two.test"));
            assert!(!session(&mut app).running());
            app.dismiss();
            session(&mut app).headers = "authorization: literal".into();
            app.save();
            assert!(app.notice.contains("variable references"));
            assert!(app.ws.requests.is_empty());
        }
    }

    #[test]
    fn running_clean_protocol_blocks_switch_without_dirtying_the_template() {
        let mut app = App::default();
        app.new_tab();
        let mut grpc = State::new(false, 30);
        grpc.proto = "/nonexistent/rune-test-only.proto".into();
        app.new_grpc("Example".into(), grpc);
        start(&mut app, true);
        assert!(!app.tab().edited());
        assert!(app.tab().needs_confirmation());
        assert!(!app.switch_workspace("other"));
        assert!(app.notice.contains("running session"));
        grpc::cancel(&mut app);
        assert!(!app.tab().needs_confirmation());
    }

    #[test]
    fn protocol_drafts_guard_close_bulk_quit_and_switch() {
        for socket in [false, true] {
            let mut app = App::default();
            app.new_tab();
            app.new_grpc("Example".into(), State::new(socket, 42));
            let id = app.tab().id;
            assert!(!app.tab().needs_confirmation());
            session(&mut app).endpoint = "localhost:50051".into();
            app.close(1);
            assert_eq!(app.dialog, Dialog::Close);
            app.cancel_closing();
            assert_eq!(session(&mut app).endpoint, "localhost:50051");

            app.select(0);
            app.close_tabs(vec![id], None);
            assert_eq!(app.dialog, Dialog::Close);
            assert_eq!(app.tab().id, id);
            app.cancel_closing();
            assert!(!app.can_quit());
            assert_eq!(app.dialog, Dialog::Quit);
            app.cancel_closing();
            app.select(0);
            assert!(!app.switch_workspace("other"));
            assert_eq!(app.tab().id, id);
            assert!(app.notice.contains("Save or discard"));
            session(&mut app).endpoint.clear();
            app.close(1);
            assert_eq!(app.tabs.len(), 1);
        }
    }

    #[test]
    fn protocol_edits_before_entering_an_address_are_protected() {
        let mut draft = State::new(false, 42);
        let baseline = draft.definition();
        draft.view = View::Headers;
        assert!(!draft.changed(&baseline));
        draft.headers = "x-sample: demo".into();
        assert!(draft.changed(&baseline));
        draft.headers.clear();
        draft.seconds = "15".into();
        assert!(draft.changed(&baseline));
        draft.seconds = "42".into();
        draft.payload.clear();
        assert!(draft.changed(&baseline));
        let mut socket = State::new(true, 30);
        let baseline = socket.definition();
        socket.binary = true;
        assert!(socket.changed(&baseline));
    }
}
