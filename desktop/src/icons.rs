//! Original vector paths from the Doop design, sized and tinted by Rune.
use rune::Icon;

macro_rules! outline {
    ($name:literal, $path:literal, $stroke:literal) => {
        &Icon {
            name: concat!("workspace/", $name),
            view: 24.0,
            body: concat!(
                r#"<path fill="none" stroke="currentColor" stroke-width=""#,
                $stroke,
                r#"" stroke-linecap="round" stroke-linejoin="round" d=""#,
                $path,
                r#""/>"#
            ),
        }
    };
}

pub fn glyph(name: &str) -> &'static Icon {
    match name {
        "select" => outline!("select", "M18 13v6H4V5h10 M8 11l4 4 9-11", "1.7"),
        "play" => outline!("play", "M6 4l14 8-14 8Z", "1.75"),
        "socket" => outline!("socket", "M3 8h17l-4-4 M21 16H4l4 4", "1.65"),
        "protocol" => outline!(
            "protocol",
            "M4 5h16v5H4z M4 14h16v5H4z M7 7.5h1 M7 16.5h1",
            "1.65"
        ),
        "logo" => &Icon {
            name: "workspace/logo",
            view: 24.0,
            body: r#"<path fill="currentColor" fill-rule="evenodd" d="M2 2H22V22H18V6H6V18H14V22H2ZM10 10H14V14H10Z"/>"#,
        },
        "logo-trace" => &Icon {
            name: "workspace/logo-trace",
            view: 24.0,
            // One dash spans the open frame. Start with the full outline for reduced motion.
            body: r#"<path d="M2 2H22V22H18V6H6V18H14V22H2Z" fill="currentColor" opacity=".3"/>
                <path d="M14 20H4V4H20V22" fill="none" stroke="currentColor" stroke-width="4"
                      stroke-linejoin="miter" pathLength="1" stroke-dasharray="1">
                    <animate attributeName="stroke-dashoffset" values="0;-1;-2" dur="2s"
                             calcMode="spline" keySplines=".48 .06 .42 .95;.48 .06 .42 .95" repeatCount="indefinite"/>
                </path>
                <path d="M10 10H14V14H10Z" fill="currentColor">
                    <animate attributeName="opacity" values=".32;1;.32" dur="2s"
                             calcMode="spline" keySplines=".42 0 .58 1;.42 0 .58 1" repeatCount="indefinite"/>
                </path>"#,
        },
        "panel" => outline!("panel", "M3 4h18v16H3z M9 4v16", "1.65"),
        "right" => outline!("right", "M3 4h18v16H3z M15 4v16", "1.65"),
        "up" => outline!("up", "m6 15 6-6 6 6", "1.65"),
        "down" => outline!("down", "m6 9 6 6 6-6", "1.65"),
        "previous" => outline!("previous", "m15 6-6 6 6 6", "1.65"),
        "next" => outline!("next", "m9 6 6 6-6 6", "1.65"),
        "plus" => outline!("plus", "M5 12h14M12 5v14", "1.65"),
        "search" => outline!(
            "search",
            "M17 10a7 7 0 1 1-14 0 7 7 0 1 1 14 0Zm-2 5 6 6",
            "1.65"
        ),
        "settings" => outline!(
            "settings",
            "m9 3 1-1h4l.9 3 2.1 1.2 3-.6 2 3.4-2.1 2.3v2L22 15l-2 3.5-3-.6-2.1 1.2L14 22h-4l-1-2.9-2-1.2-3 .6L2 15l2-1.9v-2L2 9l2-3.4 3 .6L9 5Z M15.5 12a3.5 3.5 0 1 1-7 0 3.5 3.5 0 1 1 7 0Z",
            "1.65"
        ),
        "folder" => outline!(
            "folder",
            "M2.5 6a2 2 0 0 1 2-2H10l2 3h7.5a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2h-15a2 2 0 0 1-2-2Z",
            "1.65"
        ),
        "folder-open" => outline!(
            "folder-open",
            "M2 17V6a2 2 0 0 1 2-2h5l3 3h6a2 2 0 0 1 2 2M2 19l3-8h17l-3 9H3Z",
            "1.65"
        ),
        "collection" => outline!(
            "collection",
            "m3 7 9-5 9 5-9 5Z M3 12l9 5 9-5 M3 17l9 5 9-5",
            "1.65"
        ),
        "x" => outline!("x", "m6 6 12 12M18 6 6 18", "1.65"),
        "dots" => outline!("dots", "M4 12h.1M12 12h.1M20 12h.1", "4"),
        "save" => outline!("save", "M4 3h12l5 5v13H3V3ZM8 3v6h8V3M7 21v-8h10v8", "1.65"),
        "code" => outline!("code", "m7 6-6 6 6 6M17 6l6 6-6 6M14 3l-4 18", "1.65"),
        "copy" => outline!("copy", "M9 9h12v12H9ZM5 15H3V3h12v2", "1.65"),
        "enter" => outline!("enter", "M20 5v9H4m6-6-6 6 6 6", "1.65"),
        "check" => outline!("check", "m4 12 5 5 11-11", "2.2"),
        "arrow" => outline!("arrow", "M4 12h16m-7-7 7 7-7 7", "1.65"),
        "wrap" => outline!(
            "wrap",
            "M3 5h18M3 11h14a4 4 0 0 1 0 8h-5m3-3-3 3 3 3M3 17h4",
            "1.65"
        ),
        "expand" => outline!("expand", "M4 9V4h5m6 0h5v5M4 15v5h5m6 0h5v-5", "1.65"),
        "key" => outline!(
            "key",
            "M21 8a6 6 0 1 1-12 0 6 6 0 1 1 12 0Zm-10 5L3 21H1v-5l8-8m7-2h.1",
            "1.65"
        ),
        "import" => outline!("import", "M3 14v6h18v-6M12 3v12m-5-5 5 5 5-5", "1.65"),
        "sliders" => outline!(
            "sliders",
            "M3 6h3m4 0h11M3 12h11m4 0h3M3 18h5m4 0h9M6 4h4v4H6zM14 10h4v4h-4zM8 16h4v4H8z",
            "1.65"
        ),
        "warn" => outline!("warn", "m12 3 10 17H2ZM12 9v4m0 3v.2", "1.65"),
        "lock" => outline!(
            "lock",
            "M5 10h14v11H5ZM8 10V7a4 4 0 1 1 8 0v3M12 15v2",
            "1.65"
        ),
        "clock" => outline!(
            "clock",
            "M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0ZM12 6v6l4 2",
            "1.65"
        ),
        "local" => outline!("local", "M3 4h18v13H3zM12 17v3m-5 0h10", "1.65"),
        "circle" => outline!(
            "circle",
            "M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0ZM7 12l3 3 7-7",
            "1.65"
        ),
        "eye" => outline!(
            "eye",
            "M2 12Q12-3 22 12 12 27 2 12ZM15 12a3 3 0 1 1-6 0 3 3 0 0 1 6 0Z",
            "1.65"
        ),
        "history" => outline!("history", "M3 4v6h6M3 10a9 9 0 1 1 1 7M12 7v5l4 2", "1.65"),
        "refresh" => outline!("refresh", "M21 12a9 9 0 1 1-2.64-6.36M21 4v5h-5", "1.65"),
        "filter" => outline!("filter", "M3 5h18l-7 8v6l-4 1v-7Z", "1.65"),
        "bookmark" => outline!("bookmark", "M6 3h12v18l-6-4-6 4Z", "1.65"),
        "terminal" => outline!("terminal", "M3 4h18v16H3ZM7 9l3 3-3 3m6 0h4", "1.65"),
        _ => panic!("unknown icon {name}"),
    }
}

#[test]
fn logo_trace_sweeps_around_the_frame_and_loops_without_a_jump() {
    use rune::text::{ATLAS_SIZE, Facing, TextSystem};

    let mut text = TextSystem::default();
    let logo = glyph("logo-trace");
    assert_eq!(text.icon_kind(logo), rune::text::IconKind::AnimatedMono);
    let mut sample = |seconds| {
        let quad = text
            .animated_icon_quad(logo, (24, 24.), [0., 0.], Facing::Upright, seconds, 0., 1)
            .unwrap()
            .quad;
        let [x, y] = quad.atlas_uv();
        let row = (y as usize + 12) * ATLAS_SIZE as usize + x as usize;
        let pixels = text.atlas.page_data(quad.atlas_page()).unwrap();
        [pixels[row + 4], pixels[row + 12], pixels[row + 20]]
    };
    let start = sample(0.);
    let [left, _, right] = sample(0.5);
    assert!(left < right, "the left edge fades first");
    let dim = sample(1.);
    assert!(dim[0] > 0 && dim[0] < start[0] && dim[1] > start[1]);
    let [left, _, right] = sample(1.5);
    assert!(left > right, "the left edge lights up first");
    assert_eq!(sample(2.), start);
}
