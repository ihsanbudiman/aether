#![forbid(unsafe_code)]

mod auth;
#[path = "../icons.rs"]
mod icons;
mod inspector;
mod request;
mod response;
mod shell;
mod ui;
mod variants;

use rune::{AppSpec, Cursor, Cx, Key};
use ui::*;

const LIST: u8 = 1;
const CREATE: u8 = 2;
const MISSING: u8 = 3;
const ENVIRONMENTS: u8 = 4;
const INSPECTOR: u8 = 5;
const SAVED: u8 = 6;

struct State {
    screen: u8,
    sidebar_hidden: bool,
    accounts_open: bool,
    users_open: bool,
    params: [bool; 3],
    raw: bool,
    headers: bool,
    expanded: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            screen: LIST,
            sidebar_hidden: false,
            accounts_open: true,
            users_open: true,
            params: [true, true, false],
            raw: false,
            headers: false,
            expanded: false,
        }
    }
}

impl State {
    fn navigate(&mut self, screen: u8) {
        if self.screen == screen {
            return;
        }
        if !matches!((self.screen, screen), (LIST, INSPECTOR) | (INSPECTOR, LIST)) {
            self.raw = false;
            self.headers = false;
            self.expanded = false;
        }
        self.screen = screen;
    }

    fn staging(&self) -> bool {
        matches!(self.screen, MISSING | ENVIRONMENTS | SAVED)
    }

    fn env(&self) -> (&'static str, u32) {
        if self.staging() {
            ("Staging", GOLD)
        } else {
            ("Local", GREEN)
        }
    }

    fn name(&self) -> &'static str {
        if self.screen == CREATE {
            "Create user"
        } else {
            "List users"
        }
    }
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    cx.keyboard_focus_only();
    cx.press_cursor(Cursor::Pointer);
    let narrow = cx.window_size().0 < 980.;
    let mut shell = row()
        .grow(1.)
        .min_h(0.)
        .fill(rgb(0x161616))
        .border(1., rgb(0x282828))
        .border_layout()
        .radius(10.)
        .clip_rounded(10.)
        .child(shell::rail());
    if !narrow && !s.sidebar_hidden {
        shell = shell.child(shell::sidebar(s).key("sidebar"));
    }
    let mut workspace = col().grow(1.).min_w(0.).min_h(0.).child(shell::tabs(s));
    if !s.expanded {
        workspace = workspace.child(request::editor(s).key("request-editor"));
    }
    workspace = workspace.child(match s.screen {
        CREATE => variants::response().key("pending-response"),
        MISSING | ENVIRONMENTS => auth::response().key("blocked-response"),
        _ => response::result(s).key("completed-response"),
    });

    let mut root = col()
        .w_full()
        .h_full()
        .fill(rgb(0x090909))
        .child(shell::toolbar(narrow))
        .child(shell.child(workspace.key("workspace")));
    if s.screen == ENVIRONMENTS {
        root = root.child(
            auth::overlay()
                .absolute(0., 0.)
                .key("environments-dialog")
                .modal_tx(false, |state: &mut State, tx| {
                    tx.instant();
                    state.navigate(MISSING);
                }),
        );
    }
    root
}

fn main() {
    let mut state = State::default();
    let mut args = std::env::args().skip(1);
    let mut rune_args = Vec::new();
    while let Some(arg) = args.next() {
        if arg == "--screen" {
            let Some(n @ LIST..=SAVED) = args.next().and_then(|v| v.parse::<u8>().ok()) else {
                eprintln!("Expected --screen 1..6");
                std::process::exit(2);
            };
            state.navigate(n);
        } else {
            rune_args.push(arg);
        }
    }
    let app = AppSpec {
        fonts: rune_theme_opencode::FONTS,
        families: rune_theme_opencode::FAMILIES,
        min_size: Some((760., 540.)),
        on_key: Some(|s: &mut State, ev, tx| {
            if ev.key != Key::Escape {
                return false;
            }
            if s.expanded {
                s.expanded = false;
            } else if s.screen == ENVIRONMENTS {
                s.navigate(MISSING);
            } else if matches!(s.screen, CREATE | INSPECTOR) {
                s.navigate(LIST);
            } else {
                return false;
            }
            tx.instant();
            true
        }),
        ..AppSpec::new("Aether API Client", (1440., 900.), State::default, view)
    };
    app.with_state(state).args(rune_args).run();
}
