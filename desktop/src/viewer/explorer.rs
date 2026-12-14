//! One level at a time, bounded independently of array length. The parsed
//! document lives only in the response tab; paths are RFC 6901 JSON Pointers.
use super::*;
use serde_json::Value;
use std::sync::Arc;

const ROWS: usize = 50;

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Explorer {
    root: Arc<Value>,
    pointer: String,
    page: usize,
    parents: Vec<usize>,
}

impl Explorer {
    pub(super) fn parse(text: &str) -> Option<Self> {
        let root: Value = serde_json::from_str(text).ok()?;
        (root.is_array() || root.is_object()).then(|| Self {
            root: Arc::new(root),
            pointer: String::new(),
            page: 0,
            parents: vec![],
        })
    }

    fn enter(&mut self, key: &str) {
        self.parents.push(self.page);
        self.page = 0;
        self.pointer.push('/');
        self.pointer
            .push_str(&key.replace('~', "~0").replace('/', "~1"));
    }

    fn up(&mut self) {
        if let Some(pos) = self.pointer.rfind('/') {
            self.pointer.truncate(pos);
            self.page = self.parents.pop().unwrap_or_default();
        }
    }

    fn current(&self) -> &Value {
        self.root.pointer(&self.pointer).unwrap_or(&self.root)
    }
}

fn action(title: &str, f: impl Fn(&mut Explorer) + 'static) -> El {
    crate::dialogs::secondary(title, move |s| {
        if let Some(browser) = &mut s.tab_mut().viewer.explorer {
            f(browser);
        }
    })
}

fn copy(key: String, path: bool) -> El {
    let title = if path { "Copy path" } else { "Copy value" };
    button(title, None)
        .role("button")
        .label(title)
        .focusable(true)
        .press_on_return()
        .help(if path {
            "Copy JSON Pointer"
        } else {
            "Copy as JSON"
        })
        .on_press(move |s: &mut State, tx: &mut rune::Tx| {
            if let Some(mut browser) = s.tab().viewer.explorer.clone() {
                browser.enter(&key);
                tx.copy(if path {
                    browser.pointer
                } else {
                    browser.current().to_string()
                });
            }
        })
}

fn entry(key: String, value: &Value) -> El {
    let (summary, color) = match value {
        Value::Array(items) => (format!("Array [{}]", items.len()), PRIMARY),
        Value::Object(items) => (format!("Object {{{}}}", items.len()), PRIMARY),
        Value::String(_) => (value.to_string(), GREEN),
        _ => (value.to_string(), GOLD),
    };
    let nested = value.is_array() || value.is_object();
    let name = serde_json::to_string(&key).unwrap_or_default();
    let mut cell = line(8.)
        .grow(1.)
        .min_w(0.)
        .h(28.)
        .child(
            mono(&name, 13., INK)
                .max_w(160.)
                .truncate_middle()
                .help(&name),
        )
        .child(mono(&summary, 13., color).grow(1.).min_w(0.).truncate());
    if nested {
        cell = cell
            .role("button")
            .focusable(true)
            .press_on_return()
            .label(format!("Open {name}"))
            .child(icon("next", 14., PRIMARY))
            .on_press({
                let key = key.clone();
                move |s: &mut State| {
                    if let Some(browser) = &mut s.tab_mut().viewer.explorer {
                        browser.enter(&key);
                    }
                }
            });
    }
    line(8.).px(12.).h(30.).hover_fill(rgb(RAISED)).children([
        cell,
        copy(key.clone(), true),
        copy(key, false),
    ])
}

pub(super) fn view(browser: &Explorer) -> El {
    let start = browser.page * ROWS;
    let mut rows = col().min_h(0.).grow(1.).scroll(Default::default());
    let count = match browser.current() {
        Value::Array(list) => {
            rows = rows.children(
                list.iter()
                    .enumerate()
                    .skip(start)
                    .take(ROWS)
                    .map(|(i, v)| entry(i.to_string(), v)),
            );
            list.len()
        }
        Value::Object(map) => {
            rows = rows.children(
                map.iter()
                    .skip(start)
                    .take(ROWS)
                    .map(|(k, v)| entry(k.clone(), v)),
            );
            map.len()
        }
        _ => 0,
    };
    let path = if browser.pointer.is_empty() {
        "Root"
    } else {
        &browser.pointer
    };
    let mut bar = line(8.)
        .px(12.)
        .h(32.)
        .fill(rgb(FIELD))
        .child(action("Up", Explorer::up).disabled(browser.pointer.is_empty()))
        .child(
            mono(path, 12., PRIMARY)
                .grow(1.)
                .min_w(0.)
                .truncate_middle()
                .help(path),
        );
    if count == 0 {
        rows = rows.child(label("Empty container", 13., MUT).mt(8.).ml(12.));
    } else if count > ROWS {
        bar = bar
            .child(action("Previous", |e| e.page = e.page.saturating_sub(1)).disabled(start == 0))
            .child(label(
                &format!("{}–{} of {count}", start + 1, (start + ROWS).min(count)),
                12.,
                MUT,
            ))
            .child(action("Next", |e| e.page += 1).disabled(start + ROWS >= count));
    }
    col().grow(1.).min_h(0.).children([
        bar,
        rows.key(format!(
            "json-level-{}-{}",
            browser.parents.len(),
            browser.page
        )),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pointers_escape_keys_and_restore_the_parent_page() {
        let mut b = Explorer::parse(r#"{"a/b~":[{"":[]}]}"#).unwrap();
        b.page = 2;
        b.enter("a/b~");
        b.enter("0");
        b.enter("");
        assert_eq!(b.pointer, "/a~1b~0/0/");
        assert_eq!(b.current(), &serde_json::json!([]));
        for _ in 0..3 {
            b.up();
        }
        assert_eq!(b.page, 2);
        assert_eq!(b.pointer, "");
        assert!(Explorer::parse("null").is_none());
    }
}
