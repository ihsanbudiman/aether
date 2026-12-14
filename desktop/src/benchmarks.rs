//! Optional release-mode measurements of actual Rune view updates.
//! Use synthetic data only. No transport, display or persistent workspace.
use crate::State;
use std::time::Instant;

fn measure(name: &str, state: State) {
    let mut rt = rune::Runtime::new(state, crate::view, (1440., 900.), rune::Env::new(true, 1.));
    for &font in rune_theme_opencode::FONTS {
        rt.add_font(font);
    }
    let (sans, mono) = rune_theme_opencode::FAMILIES;
    rt.set_font_families(sans, mono);
    rt.set_system_reduced_motion(true);
    let start = Instant::now();
    rt.frame(1. / 60.);
    let initial = start.elapsed();
    let mut samples = vec![];
    for i in 0..13 {
        rt.state
            .edit(|r| r.set_url(format!("http://127.0.0.1/item/{i}")));
        rt.invalidate();
        let start = Instant::now();
        rt.frame(1. / 60.);
        if i >= 2 {
            samples.push(start.elapsed());
        }
    }
    samples.sort();
    let mounted = rt
        .elements()
        .iter()
        .filter(|e| {
            e.key
                .as_deref()
                .is_some_and(|k| k.starts_with("saved-request-"))
        })
        .count();
    println!(
        "{name:<32} first={initial:>10.2?} median={:>10.2?} max={:>10.2?} requests mounted={mounted}",
        samples[5], samples[10]
    );
}

#[test]
#[ignore = "manual release-mode performance check"]
fn desktop_frame_times() {
    for (n, query) in [(100, ""), (2_000, ""), (2_000, "missing"), (2_000, "items")] {
        let mut state = State::default();
        state.new_tab();
        state.ws.requests = (0..n)
            .map(|i| model::Request {
                id: format!("item-{i}"),
                revision: 1,
                name: format!("Items {i:04}"),
                folder: format!("API/Group {:03}", i / 10),
                url: format!("http://127.0.0.1/items/{i}"),
                ..Default::default()
            })
            .collect();
        state.ws.folders = crate::navigation::all_folders(&state);
        state.filter = query.into();
        measure(&format!("sidebar {n} filter '{query}'"), state);
    }
    for (label, mime, raw, query) in [
        (
            "10 MiB text",
            "text/plain",
            "x".repeat(10 * 1024 * 1024),
            "",
        ),
        (
            "10 MiB text, no search hits",
            "text/plain",
            "x".repeat(10 * 1024 * 1024),
            "absent",
        ),
        (
            "~500 KiB XML",
            "application/xml",
            format!("<root>{}</root>", "<item>value</item>".repeat(28_000)),
            "",
        ),
    ] {
        let mut state = State::default();
        state.new_tab();
        let t = state.tab_mut();
        t.find = !query.is_empty();
        t.search = query.into();
        t.response = Some(transport::Response {
            status: 200,
            redirect: None,
            reason: "OK".into(),
            elapsed_ms: 12,
            bytes: raw.len(),
            headers: vec![("content-type".into(), mime.into())],
            raw,
            binary_body: None,
            pretty: None,
            truncated: false,
            binary: false,
            headers_ms: 0,
            hops: vec![],
            redirects: vec![],
            protocol: "HTTP/1.1".into(),
        });
        measure(label, state);
    }
}
