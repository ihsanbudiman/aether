//! One virtual list per pane, including for a single long, unbroken message.
//! Copy uses the original entries, independent of the mounted window.
use super::*;
use std::rc::Rc;

const BLOCK_BYTES: usize = 512;

// Offsets within the payload. Only the first block needs the event prefix.
pub(super) fn breaks(text: &str) -> Vec<usize> {
    let mut ends = Vec::new();
    let mut start = 0;
    while text.len() - start > BLOCK_BYTES {
        let limit = text.floor_char_boundary(start + BLOCK_BYTES);
        start = text[start..limit]
            .rfind('\n')
            .map_or(limit, |i| start + i + 1);
        ends.push(start);
    }
    ends
}

impl Entry {
    pub(super) fn text(&self, view: Output) -> Option<&str> {
        if view == Output::Events {
            Some(&self.event)
        } else if self.kind == view {
            Some(&self.event[self.text_start..])
        } else {
            None
        }
    }

    fn block(&self, view: Output, index: usize, socket: bool) -> El {
        let start = if index > 0 {
            self.text_start + self.breaks[index - 1]
        } else if view == Output::Events {
            0
        } else {
            self.text_start
        };
        let end = self
            .breaks
            .get(index)
            .map_or(self.event.len(), |n| self.text_start + n);
        let chunk = &self.event[start..end];
        let last = end == self.event.len();
        let separator = !last && chunk.ends_with('\n');
        let text = if separator {
            &chunk[..chunk.len() - 1]
        } else {
            chunk
        };
        let mut item = mono(
            text,
            if socket { 12. } else { 13. },
            if self.error { WARNING } else { SOFT },
        )
        .w_full()
        .wrap_anywhere()
        .selectable(true)
        .copy_breaks(0, if last { 2 } else { u8::from(separator) });
        if !self.error && view == Output::Response {
            item = item.color_spans_shared(syntax(text).into());
        }
        if last {
            item = item.pb(if socket { 7. } else { 12. });
        }
        item
    }
}

pub(super) fn rows(s: &State, view: Output) -> El {
    let mut blocks = Vec::new();
    for (index, entry) in s.output.iter().enumerate() {
        if entry.text(view).is_some() {
            blocks.extend((0..=entry.breaks.len()).map(|block| (entry.id, index, block)));
        }
    }
    // Prepending messages and evicting old ones both shift indices. Stable
    // keys keep measured heights and selections attached to the same text.
    let blocks = Rc::new(blocks);
    let keys = blocks.clone();
    let dark = neutral_kit().dark;
    col()
        .key("protocol-rows")
        .w_full()
        .selection_group(true)
        .growth(Default::default())
        .virtual_rows(
            blocks.len(),
            90.,
            move |_: &App, i| {
                let (id, _, block) = keys[i];
                format!("protocol-{id}-{block}").into()
            },
            move |app: &App, i| {
                let (id, index, block) = blocks[i];
                let Some(s) = app.tab().grpc.as_deref() else {
                    return el();
                };
                let Some(entry) = s.output.get(index).filter(|e| e.id == id) else {
                    return el();
                };
                with_appearance(dark, || entry.block(view, block, s.socket))
            },
        )
        .virtual_rows_version((s.sequence, view as u8))
        .virtual_overscan(0.25, 0.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runtime(socket: bool) -> rune::Runtime<App> {
        let mut app = App::default();
        app.new_tab();
        app.new_grpc(String::new(), State::new(socket, 30));
        let mut rt = rune::Runtime::new(app, crate::view, (1200., 900.), rune::Env::new(true, 1.));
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
    fn large_protocol_bursts_mount_only_the_viewport_and_copy_full_previews() {
        for socket in [true, false] {
            let mut rt = runtime(socket);
            let start = std::time::Instant::now();
            rt.update(|app, _| {
                let s = session(app);
                s.record(Output::Metadata, "Headers\nx-test: yes".into());
                for i in 0..16 {
                    s.record(
                        Output::Response,
                        format!("start-{i}-{}-end-{i}", "x".repeat(64512)),
                    );
                }
            });
            rt.frame(1. / 60.);
            eprintln!("socket {socket}, 16 × 63 KiB frame {:?}", start.elapsed());
            let elements = rt.elements();
            assert!(
                elements
                    .iter()
                    .any(|e| e.text.as_deref().is_some_and(|t| t.contains("start-15-")))
            );
            assert!(elements.iter().all(|e| {
                e.text
                    .as_deref()
                    .is_none_or(|t| t.len() < 600 && !t.contains("-end-"))
            }));
            assert_eq!(session(&mut rt.state).output.len(), 5);
            let expected = (12..16)
                .rev()
                .map(|i| format!("start-{i}-{}-end-{i}", "x".repeat(64512)))
                .collect::<Vec<_>>()
                .join("\n\n");
            if socket {
                rt.click_by_role("button", "Copy events");
                let copy = rt.take_copy_request().unwrap();
                let bodies = copy
                    .split("\n\n")
                    .take(4)
                    .map(|text| text.split_once("↓  ").unwrap().1)
                    .collect::<Vec<_>>()
                    .join("\n\n");
                assert_eq!(bodies, expected);
                assert!(copy.ends_with("Headers\nx-test: yes"));
            } else {
                rt.click("grpc-copy");
                assert_eq!(rt.take_copy_request().as_deref(), Some(expected.as_str()));
            }
            let pane = if socket {
                "socket-events"
            } else {
                "grpc-output-0"
            };
            rt.update(|_, tx| tx.scroll_to_bottom_instant(pane));
            for _ in 0..4 {
                rt.frame(1. / 60.);
            }
            assert!(
                rt.elements()
                    .iter()
                    .any(|e| e.text.as_deref().is_some_and(|t| t.ends_with("-end-12")))
            );
            if !socket {
                rt.click("grpc-result-Metadata");
                rt.frame(1. / 60.);
                rt.click("grpc-copy");
                assert_eq!(
                    rt.take_copy_request().as_deref(),
                    Some("Headers\nx-test: yes")
                );
            }
        }
    }

    #[test]
    fn block_boundaries_prefer_lines_and_keep_utf8_intact() {
        let text = format!("header\n{}🧪end", "x".repeat(BLOCK_BYTES - 1));
        assert_eq!(breaks(&text), [7, 7 + BLOCK_BYTES - 1]);
    }

    #[test]
    fn burst_yields_between_batches_and_keeps_metadata_and_newest_replies() {
        let mut s = State::new(false, 1);
        let mut events = std::iter::once(Event::Info("Headers".into()))
            .chain((1..=640).map(|id| Event::Message(id.to_string())))
            .chain([
                Event::Info("Trailers".into()),
                Event::Finished(Ok("OK · 640 received".into())),
            ]);
        loop {
            let before = s.sequence;
            if !drain(&mut s, |_| events.next()) {
                break;
            }
            assert!((1..=POLL_BATCH as u64).contains(&(s.sequence - before)));
        }
        assert_eq!(s.sequence, 643);
        assert_eq!(s.status, "OK · 640 received");
        assert_eq!(s.output.len(), 80);
        assert!(s.output[0].event.ends_with(&s.status));
        assert_eq!(s.output[1].text(Output::Metadata), Some("Trailers"));
        assert_eq!(s.output[2].text(Output::Response), Some("640"));
        assert_eq!(s.output[79].text(Output::Metadata), Some("Headers"));
    }
}
