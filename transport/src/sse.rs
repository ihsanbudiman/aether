//! Decode SSE lines against the growing response buffer. Only a blank line
//! ends a record; HTTP chunk and UTF-8 boundaries need not coincide.

#[derive(Default)]
pub struct ServerEvent {
    pub name: String,
    pub id: String,
    pub data: String,
}

#[derive(Default)]
pub(super) struct Decoder {
    pub active: bool,
    rejected: bool,
    line: usize,
    scanned: usize,
    current: ServerEvent,
    has_data: bool,
}

impl Decoder {
    /// The first named record can straddle a preview boundary in either
    /// field order. The current line need not end at an HTTP chunk boundary.
    pub fn candidate(&self, bytes: &[u8]) -> bool {
        if self.rejected {
            return false;
        }
        let mut line = &bytes[self.line..];
        if self.line == 0 {
            line = line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line);
        }
        const FIELDS: [&[u8]; 5] = [b"event:", b"data:", b"id:", b"retry:", b":"];
        FIELDS.iter().any(|key| {
            line.starts_with(key) || (self.line != 0 || !line.is_empty()) && key.starts_with(line)
        })
    }

    pub fn new(mime: &str) -> Option<Self> {
        matches!(mime, "text/event-stream" | "text/plain" | "").then(|| Self {
            active: mime == "text/event-stream",
            ..Self::default()
        })
    }

    pub fn feed(&mut self, bytes: &[u8], eof: bool) -> Vec<ServerEvent> {
        let mut ready = Vec::new();
        if self.rejected {
            return ready;
        }
        for i in self.scanned..bytes.len() {
            match bytes[i] {
                b'\n' if i > 0 && bytes[i - 1] == b'\r' => (),
                b'\r' | b'\n' => {
                    self.field(&bytes[self.line..i], &mut ready);
                    if self.rejected {
                        return ready;
                    }
                }
                _ => continue,
            }
            self.line = i + 1;
        }
        self.scanned = bytes.len();
        // A named stream can start with one data line larger than the HTTP preview.
        if !self.active && !self.current.name.is_empty() && bytes[self.line..].starts_with(b"data:")
        {
            self.active = true;
        }
        // Also display a final captured record from servers that omit the last separator.
        if eof {
            self.field(&bytes[self.line..], &mut ready);
            self.finish(&mut ready);
        }
        ready
    }

    fn field(&mut self, line: &[u8], ready: &mut Vec<ServerEvent>) {
        let line = if self.line == 0 {
            line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line)
        } else {
            line
        };
        if line.is_empty() {
            self.finish(ready);
            return;
        }
        let line = String::from_utf8_lossy(line);
        let (key, value) = line.split_once(':').unwrap_or((&line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        match key {
            "" | "retry" => (),
            "event" => value.clone_into(&mut self.current.name),
            "id" => {
                if !value.contains('\0') {
                    value.clone_into(&mut self.current.id);
                }
            }
            "data" => {
                // Add separators only between fields. A trailing newline would
                // double the allocation for a large single-line message.
                if self.has_data {
                    self.current.data.push('\n');
                }
                self.current.data.push_str(value);
                self.has_data = true;
            }
            _ if !self.active => self.rejected = true,
            _ => (),
        }
        // Promote as soon as both fields are known, even if the next field
        // arrives in this same HTTP chunk.
        if self.has_data && !self.current.name.is_empty() {
            self.active = true;
        }
    }

    fn finish(&mut self, ready: &mut Vec<ServerEvent>) {
        let mut event = std::mem::take(&mut self.current);
        if !std::mem::take(&mut self.has_data) || self.rejected {
            return;
        }
        // Only a named message can promote an unlabelled text response to a stream.
        if !self.active {
            self.rejected = true;
            return;
        }
        if event.name.is_empty() {
            event.name = "message".into();
        }
        ready.push(event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_utf8_crlf_and_comments_do_not_split_or_duplicate_messages() {
        let bytes = "\u{feff}: alive\r\n\r\nretry: 3000\r\rid: abc\revent: update\rdata: café\r\ndata:  two\r\n\r\ndata:\n\ndata: end".as_bytes();
        let mut decoder = Decoder::new("text/event-stream").unwrap();
        let mut rows = Vec::new();
        for end in 1..=bytes.len() {
            rows.extend(decoder.feed(&bytes[..end], false));
        }
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].name, "update");
        assert_eq!(rows[0].id, "abc");
        assert_eq!(rows[0].data, "café\n two");
        assert_eq!(rows[1].name, "message");
        assert_eq!(rows[1].data, "");
        assert_eq!(decoder.feed(bytes, true)[0].data, "end");
    }

    #[test]
    fn named_stream_detection_is_independent_of_chunk_boundaries() {
        for body in [
            "event: update\ndata: ok\nextension: ignored\n\n",
            "data: ok\nevent: update\nextension: ignored\n\n",
            "id: kept\nid: bad\0id\nevent: update\ndata: ok\n\n",
        ] {
            for split in 0..=body.len() {
                let mut decoder = Decoder::new("text/plain").unwrap();
                let mut rows = decoder.feed(&body.as_bytes()[..split], false);
                rows.extend(decoder.feed(body.as_bytes(), true));
                assert_eq!(rows.len(), 1, "split at {split} in {body:?}");
                assert_eq!(rows[0].name, "update");
                assert_eq!(rows[0].data, "ok");
                if body.starts_with("id:") {
                    assert_eq!(rows[0].id, "kept");
                }
            }
        }
    }

    #[test]
    fn incomplete_named_records_remain_candidates_across_every_byte_boundary() {
        for text in [
            "event: a\r\nid: 4\r\ndata: ok\r\n\r\n",
            "data: ok\nevent: a\n\n",
            ": alive\nretry: 200\nevent: a\ndata: ok\n\n",
        ] {
            let mut decoder = Decoder::new("text/plain").unwrap();
            for end in 1..=text.len() {
                let bytes = &text.as_bytes()[..end];
                decoder.feed(bytes, false);
                assert!(decoder.active || decoder.candidate(bytes), "{bytes:?}");
            }
            assert!(decoder.active);
        }
        for text in ["ordinary text", "eventually", "event: a\nother: 1"] {
            let mut decoder = Decoder::new("text/plain").unwrap();
            decoder.feed(text.as_bytes(), false);
            assert!(!decoder.candidate(text.as_bytes()));
        }
    }

    #[test]
    fn empty_data_lines_preserve_only_the_separators_between_fields() {
        let mut decoder = Decoder::new("text/event-stream").unwrap();
        let rows = decoder.feed(
            b"data\ndata: value\ndata:\n\ndata:\n\n: heartbeat\n\n",
            false,
        );
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].data, "\nvalue\n");
        assert_eq!(rows[1].data, "");
    }

    #[test]
    fn only_named_records_promote_plain_text() {
        for text in ["data: event: notes", "intro\nevent: done\ndata: ok"] {
            let mut decoder = Decoder::new("text/plain").unwrap();
            assert!(decoder.feed(text.as_bytes(), true).is_empty());
            assert!(!decoder.active);
        }
        let mut decoder = Decoder::new("").unwrap();
        assert!(decoder.feed(b"event: done\ndata: ", false).is_empty());
        assert!(decoder.active);
        let rows = decoder.feed(b"event: done\ndata: ok\n\ndata: two\n\n", false);
        assert_eq!(rows.len(), 2);
        assert!(decoder.active);
    }
}
