//! Native editors retain the selection, composition and undo state while mounted.
//! Request and dialog models still own the underlying strings.
use crate::{State, ui::*};
use rune::{TextEdit, TextStyle, text_input};
use std::{cell::RefCell, collections::HashMap};

type FieldId = (u64, String);

struct Buffer {
    edit: TextEdit,
    mounted: bool,
}

#[derive(Default)]
pub struct Fields {
    buffers: RefCell<HashMap<FieldId, Buffer>>,
    pub(crate) menu: Option<&'static str>,
    pub(crate) part_row: usize,
    pub(crate) url_choice: Option<usize>,
}

impl Fields {
    pub(crate) fn edit_mut(&mut self, tab: u64, key: &str) -> Option<&mut TextEdit> {
        self.buffers
            .get_mut()
            .get_mut(&(tab, key.into()))
            .map(|buffer| &mut buffer.edit)
    }

    /// Call once after building the view. Dropping an unmounted TextEdit also
    /// wipes its secret buffer, including on modal dismissal or a tab switch.
    pub fn finish_frame(&self) {
        self.buffers
            .borrow_mut()
            .retain(|_, field| std::mem::take(&mut field.mounted));
    }

    /// An entire URL paste replaces the previous query (including disabled
    /// rows). Let Rune handle partial selections and ordinary text insertion.
    pub(crate) fn replace_selection(&mut self, tab: u64, key: &str, value: &str) -> bool {
        let Some(edit) = self.edit_mut(tab, key) else {
            return false;
        };
        if edit.anchor.abs_diff(edit.focus) != edit.text.len() {
            return false;
        }
        edit.insert(value);
        true
    }

    pub fn replace_range(
        &mut self,
        tab: u64,
        key: &str,
        range: std::ops::Range<usize>,
        value: &str,
    ) -> Option<String> {
        let edit = self.edit_mut(tab, key)?;
        edit.text.get(range.clone())?;
        edit.set_selection(range.start, range.end);
        edit.insert(value);
        Some(edit.text.clone())
    }

    pub fn caret(&self, tab: u64, key: &str) -> Option<usize> {
        self.buffers
            .borrow()
            .get(&(tab, key.into()))
            .map(|b| b.edit.focus)
    }

    pub fn restore_caret(&mut self, tab: u64, key: &str, text: &str, at: usize) {
        let mut edit = TextEdit::new(text);
        if text.is_char_boundary(at) {
            edit.set_caret(at);
        }
        self.buffers.get_mut().insert(
            (tab, key.into()),
            Buffer {
                edit,
                mounted: true,
            },
        );
    }

    pub fn select_name(&mut self, tab: u64, key: &str, text: &str) {
        let buffer = self
            .buffers
            .get_mut()
            .entry((tab, key.into()))
            .or_insert_with(|| Buffer {
                edit: TextEdit::new(text),
                mounted: true,
            });
        if buffer.edit.text != text {
            buffer.edit = TextEdit::new(text);
        }
        buffer.edit.set_selection(0, text.len());
    }

    pub fn clear(&mut self) {
        self.buffers.get_mut().clear();
        self.menu = None;
        self.url_choice = None;
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Line,
    Secret,
    Paragraph,
}

// Rune lays out input text from the top of its box. Keep the single-line
// line height equal to the hit area, including for custom field fonts.
pub const LINE_HEIGHT: f32 = 22.;

fn field(
    s: &State,
    key: &str,
    value: &str,
    placeholder: &str,
    kind: Kind,
    change: impl Fn(&mut State, String, &mut rune::Tx) + 'static,
) -> El {
    let id = (s.tab().id, key.to_owned());
    let secure = kind == Kind::Secret;
    let mut buffers = s.fields.buffers.borrow_mut();
    let new_edit = || {
        let edit = TextEdit::new(value);
        if secure { edit.secure() } else { edit }
    };
    let buffer = buffers.entry(id.clone()).or_insert_with(|| Buffer {
        edit: new_edit(),
        mounted: true,
    });
    // Programmatic changes (format, import, query edits) replace this editor's
    // document. Ordinary keystrokes keep the original editor and its undo ring.
    if buffer.edit.text != value || buffer.edit.is_secure() != secure {
        buffer.edit = new_edit();
    }
    buffer.mounted = true;
    let style = if matches!(kind, Kind::Paragraph) {
        crate::settings::editor_style(&s.ws.preferences)
    } else {
        TextStyle::new(13., 400.).mono().lh(LINE_HEIGHT)
    };
    let access = id.clone();
    let input = text_input(&buffer.edit, style)
        .key(key.to_owned())
        .label(placeholder)
        .placeholder(placeholder, rgb(DIM))
        .color(rgb(INK))
        .caret(rgb(PRIMARY), rgb(SELECTION))
        .min_w(0.)
        .reveal_caret_on_focus(true)
        .on_edit_opt(move |s: &mut State| {
            s.fields
                .buffers
                .get_mut()
                .get_mut(&access)
                .map(|b| &mut b.edit)
        })
        .on_input_change(move |s: &mut State, tx| {
            if s.tab().id == id.0
                && let Some(b) = s.fields.buffers.get_mut().get(&id)
            {
                let text = b.edit.text.clone();
                tx.instant();
                change(s, text, tx);
            }
        });
    match kind {
        Kind::Line => input.single_line().grow(1.).h(LINE_HEIGHT),
        Kind::Secret => input.single_line().secure().grow(1.).h(LINE_HEIGHT),
        Kind::Paragraph => input
            .w_full()
            .min_h(80.)
            .wrap_anywhere()
            .line_home_end(true)
            .return_inserts_newline(true),
    }
}

pub fn input_tx(
    s: &State,
    key: &str,
    value: &str,
    placeholder: &str,
    change: impl Fn(&mut State, String, &mut rune::Tx) + 'static,
) -> El {
    field(s, key, value, placeholder, Kind::Line, change)
}

pub fn input(
    s: &State,
    key: &str,
    value: &str,
    placeholder: &str,
    change: impl Fn(&mut State, String) + 'static,
) -> El {
    field(s, key, value, placeholder, Kind::Line, move |s, v, _| {
        change(s, v)
    })
}

pub fn secret(
    s: &State,
    key: &str,
    value: &str,
    placeholder: &str,
    change: impl Fn(&mut State, String) + 'static,
) -> El {
    field(s, key, value, placeholder, Kind::Secret, move |s, v, _| {
        change(s, v)
    })
}

pub fn multiline(
    s: &State,
    key: &str,
    value: &str,
    placeholder: &str,
    change: impl Fn(&mut State, String) + 'static,
) -> El {
    field(
        s,
        key,
        value,
        placeholder,
        Kind::Paragraph,
        move |s, v, _| change(s, v),
    )
}
