//! Live SSE rows. The transport keeps the original body for Find and export.
use super::{Media, preview, tool};
use crate::{State, ui::*};

const BLOCK_LINES: usize = 16;
const BLOCK_BYTES: usize = 2048;

#[derive(Default)]
pub struct Events {
    rows: Vec<Event>,
    has_ids: bool,
}

struct Event {
    name: String,
    id: String,
    data: String,
    pretty: Option<String>,
    breaks: Vec<usize>,
}

impl Events {
    /// Format and index each message once on the network worker.
    pub fn batch(messages: Vec<transport::ServerEvent>) -> Self {
        let has_ids = messages.iter().any(|m| !m.id.is_empty());
        let rows = messages
            .into_iter()
            .map(|m| {
                // Keep large event data intact, but don't build an unbounded JSON tree.
                let pretty = (m.data.len() <= transport::MAX_JSON_BYTES)
                    .then(|| transport::pretty_json(&m.data))
                    .flatten();
                let breaks = text_breaks(pretty.as_deref().unwrap_or(&m.data));
                Event {
                    name: m.name,
                    id: m.id,
                    data: m.data,
                    pretty,
                    breaks,
                }
            })
            .collect();
        Self { rows, has_ids }
    }

    pub fn append(self, tab: &mut crate::state::Tab) {
        let Media::Events(events) = tab
            .media
            .get_or_insert_with(|| Media::Events(Self::default()))
        else {
            return;
        };
        events.has_ids |= self.has_ids;
        events.rows.extend(self.rows);
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub(super) fn view(&self, options: &super::Options, compact: bool, live: bool) -> El {
        let open = options.open_event;
        let offset = options.stream_offset.clone();
        let dark = neutral_kit().dark;
        let name_width = if compact { 148. } else { 200. };
        let show_id = !compact && self.has_ids;
        let mut header = line(12.)
            .h(29.)
            .px(12.)
            .fill(rgb(FIELD))
            .border_sides([0., 0., 1., 0.], rgb(EDGE))
            .child(
                line(6.)
                    .w(name_width)
                    .pl(22.)
                    .children([bold("Event", 12., MUT), badge(&self.rows.len().to_string())]),
            )
            .child(bold("Data", 12., MUT).grow(1.));
        if show_id {
            header = header.child(bold("ID", 12., MUT).w(140.));
        }
        let rows = col()
            .key("event-rows")
            .w_full()
            .growth(Default::default())
            .virtual_rows(
                self.rows.len(),
                35.,
                |_: &State, i| format!("event-{i}").into(),
                move |s: &State, i| {
                    let Some(event) = event_at(s, i) else {
                        return el();
                    };
                    with_appearance(dark, || event.row(i, open == Some(i), name_width, show_id))
                },
            )
            .virtual_rows_version(0)
            .virtual_rows_append_only();
        let list = col()
            .key("events")
            .on_scroll_offset(move |pos| offset.set(pos.offset[1]))
            .grow(1.)
            .min_h(0.)
            .scroll(rune::ScrollSpec {
                stick_bottom: live && open.is_none(),
            })
            .child(rows);
        col()
            .grow(1.)
            .min_h(0.)
            .min_w(0.)
            .fill(rgb(WELL))
            .children([header, list])
    }
}

fn event_at(s: &State, index: usize) -> Option<&Event> {
    let Media::Events(events) = s.tab().media.as_ref()? else {
        return None;
    };
    events.rows.get(index)
}

// Prefer complete lines. A single unbroken value must not force layout of the full message.
fn text_breaks(text: &str) -> Vec<usize> {
    let mut breaks = Vec::new();
    let mut start = 0;
    while start < text.len() {
        let limit = text.floor_char_boundary((start + BLOCK_BYTES).min(text.len()));
        let block = preview::first_lines(&text[start..limit], BLOCK_LINES);
        if start + block.len() == text.len() {
            break;
        }
        start += block.rfind('\n').map_or(block.len(), |i| i + 1);
        breaks.push(start);
    }
    breaks
}

impl Event {
    fn row(&self, i: usize, open: bool, name_width: f32, show_id: bool) -> El {
        let name = &self.name[..self.name.floor_char_boundary(512)];
        let end = self.data.floor_char_boundary(256);
        let mut preview = self.data[..end].replace('\n', " ");
        if end < self.data.len() {
            preview.push('…');
        }
        let mut summary = line(12.)
            .px(12.)
            .h(35.)
            .fill(rgb(if open { ROW_SELECTED } else { WELL }))
            .hover_fill(rgb(HOVER))
            .border_sides([0., 0., 1., 0.], rgb(LINE))
            .role("button")
            .label(format!(
                "{} {}",
                if open { "Collapse" } else { "Expand" },
                name
            ))
            .focusable(true)
            .press_on_return()
            .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                s.tab_mut().viewer.open_event = (!open).then_some(i);
                if !open {
                    tx.scroll_into_view_in("events", format!("event-{i}"));
                }
            })
            .child(
                line(8.).w(name_width).children([
                    icon(if open { "down" } else { "next" }, 14., MUT),
                    bold(name, 13., INK)
                        .min_w(0.)
                        .grow(1.)
                        .truncate()
                        .help(name),
                ]),
            )
            .child(self.payload(&preview).min_w(0.).grow(1.).truncate());
        if show_id {
            summary = summary.child(
                mono(self.id_preview(), 12., DIM)
                    .w(140.)
                    .truncate_middle()
                    .help(self.id_preview()),
            );
        }
        if open {
            col().w_full().children([
                summary.key(format!("event-summary-{i}")),
                self.details(i).key(format!("event-details-{i}")),
            ])
        } else {
            summary.w_full()
        }
    }

    fn id_preview(&self) -> &str {
        &self.id[..self.id.floor_char_boundary(512)]
    }

    fn payload(&self, text: &str) -> El {
        let body = mono(text, 13., SOFT);
        if self.pretty.is_some() {
            body.color_spans_shared(syntax(text).into())
        } else {
            body
        }
    }

    fn block(&self, i: usize) -> El {
        let display = self.pretty.as_deref().unwrap_or(&self.data);
        let start = if i == 0 { 0 } else { self.breaks[i - 1] };
        let end = self.breaks.get(i).copied().unwrap_or(display.len());
        let chunk = &display[start..end];
        let separator = end < display.len() && chunk.ends_with('\n');
        let text = if separator {
            &chunk[..chunk.len() - 1]
        } else {
            chunk
        };
        self.payload(text)
            .w_full()
            .wrap_anywhere()
            .selectable(true)
            .copy_breaks(0, u8::from(separator))
    }

    fn details(&self, index: usize) -> El {
        let mut bar = line(8.)
            .h(32.)
            .child(bold(
                if self.pretty.is_some() {
                    "JSON"
                } else {
                    "Text"
                },
                12.,
                MUT,
            ))
            .child(spacer());
        let copy = |id: bool| {
            let label = if id { "Copy ID" } else { "Copy data" };
            tool("copy", label, false, false)
                .role("button")
                .label(if id {
                    "Copy event ID"
                } else {
                    "Copy event data"
                })
                .focusable(true)
                .press_on_return()
                .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                    if let Some(event) = event_at(s, index) {
                        tx.copy(if id {
                            event.id.clone()
                        } else {
                            event.data.clone()
                        });
                    }
                })
        };
        if !self.id.is_empty() {
            bar = bar.child(copy(true).help(self.id_preview()));
        }
        bar = bar.child(copy(false));
        let dark = neutral_kit().dark;
        let viewport = col()
            .key(format!("event-data-{index}"))
            .max_h(280.)
            .min_h(0.)
            .scroll(Default::default())
            .pb(10.);
        let content = if self.breaks.is_empty() {
            viewport.child(self.block(0))
        } else {
            viewport.h(280.).child(
                col()
                    .key("message-text")
                    .w_full()
                    .selection_group(true)
                    .growth(Default::default())
                    .virtual_rows(
                        self.breaks.len() + 1,
                        BLOCK_LINES as f32 * 19.,
                        |_: &State, i| format!("block-{i}").into(),
                        move |s: &State, i| {
                            let Some(event) = event_at(s, index) else {
                                return el();
                            };
                            with_appearance(dark, || event.block(i))
                        },
                    )
                    .virtual_rows_version(index),
            )
        };
        col()
            .pl(34.)
            .pr(12.)
            .fill(rgb(NAV_SURFACE))
            .border_sides([0., 0., 1., 0.], rgb(EDGE))
            .children([bar, content])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_values_keep_every_byte_and_split_only_between_characters() {
        let data = "界".repeat(transport::MAX_PREVIEW_BYTES / 3) + "end";
        let breaks = text_breaks(&data);
        let mut start = 0;
        for end in breaks.into_iter().chain([data.len()]) {
            assert!(end > start && end - start <= BLOCK_BYTES);
            assert!(data.is_char_boundary(end));
            start = end;
        }
        assert!(text_breaks("short").is_empty());
        assert_eq!(
            text_breaks(&"a\n".repeat(BLOCK_LINES + 1)),
            [BLOCK_LINES * 2]
        );
    }
}
