//! The stream turn-rebuild assembler (ADR-111 TRB-003, TRB-006).
//!
//! It applies a wire shape's rebuild rows to each data frame and writes the
//! one-shot body the stream stands for. Values are spliced as the raw JSON
//! text of the frame; nothing is parsed into a value and written again, so
//! the provider's bytes reach the body unchanged (ADR-085). The rules are
//!
//!
//! - rows apply to each frame in order, so keys appear in the order they
//!   were first written;
//! - a missing value or JSON null writes nothing;
//! - set-once writes a value; an identical repeat is accepted, a different
//!   one is `malformed`;
//! - append-string splices the inner text of a JSON string, escapes kept;
//!   `""` writes nothing, and a value that is not a string is `malformed`;
//! - final-body keeps the last value;
//! - a slot opens the first time a row meets an element with its key; an
//!   element with no key uses the keyless slot, keyed by the text `null`;
//! - at the end, a row's default is written when its target was never set;
//! - more than 16 MiB written to the body is `too_large`.

use crate::error::{Error, StreamErrorKind};
use crate::providers::generated::stream::{TurnRebuildMode, TurnRebuildRow};

/// The most bytes a rebuilt turn may hold.
pub(crate) const TURN_LIMIT: usize = 16 * 1024 * 1024;

/// Rebuilds a one-shot body from a stream's data frames.
pub(crate) struct Rebuild {
    rows: &'static [TurnRebuildRow],
    root: Vec<(String, Node)>,
    written: usize,
}

/// One node of the body being rebuilt. Objects and slot arrays keep their
/// members in the order they were first written.
#[derive(PartialEq)]
enum Node {
    Object(Vec<(String, Node)>),
    /// A value's JSON text as the frame held it.
    Raw(String),
    /// The inner text of a JSON string, appended piece by piece.
    Text(String),
    /// An array written through `[0]`: one element.
    List(Vec<Node>),
    /// An array written through `[]`: one object per slot key.
    Slots(Vec<(String, Node)>),
}

impl Rebuild {
    pub(crate) fn new(rows: &'static [TurnRebuildRow]) -> Self {
        Rebuild {
            rows,
            root: Vec::new(),
            written: 0,
        }
    }

    /// Applies every row to one data frame, a JSON object; `event` is the
    /// frame's event name, "" for the default.
    pub(crate) fn frame(&mut self, event: &str, data: &str) -> Result<(), Error> {
        for row in self.rows {
            if !row.frame.is_empty() && row.frame != event {
                continue;
            }
            if row.slot_key.is_empty() {
                match resolve(data, row.source)? {
                    Some(raw) if raw.trim() != "null" => {
                        self.apply(row.mode, row.target, raw.trim(), None)?
                    }
                    _ => {}
                }
                continue;
            }
            let (array_path, key_field) = split_slot(row.slot_key);
            let (_, source_field) = split_slot(row.source);
            let array = match resolve(data, array_path)? {
                Some(array) if array.trim().starts_with('[') => array.trim(),
                _ => continue,
            };
            for element in elements(array)? {
                let key = match resolve(element, key_field)? {
                    Some(key) => key.trim().to_string(),
                    None => "null".to_string(),
                };
                self.open_slot(row.target, &key)?;
                match resolve(element, source_field)? {
                    Some(raw) if raw.trim() != "null" => {
                        self.apply(row.mode, row.target, raw.trim(), Some(&key))?
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    /// Writes the defaults and returns the body's text.
    pub(crate) fn finish(mut self) -> Result<String, Error> {
        for row in self.rows {
            if !row.default.is_empty() && row.slot_key.is_empty() && !self.has(row.target) {
                self.apply(TurnRebuildMode::SetOnce, row.target, row.default, None)?;
            }
        }
        let mut out = String::new();
        write_object(&self.root, &mut out);
        Ok(out)
    }

    fn count(&mut self, n: usize) -> Result<(), Error> {
        self.written += n;
        if self.written > TURN_LIMIT {
            return Err(Error::stream(
                StreamErrorKind::TooLarge,
                format!("the rebuilt turn exceeds {TURN_LIMIT} bytes"),
            ));
        }
        Ok(())
    }

    fn apply(
        &mut self,
        mode: TurnRebuildMode,
        target: &str,
        raw: &str,
        slot: Option<&str>,
    ) -> Result<(), Error> {
        let (parent_path, key) = target.rsplit_once('.').unwrap_or(("", target));
        let parent = parent_mut(&mut self.root, parent_path, slot)?;
        let existing = parent.iter().position(|(k, _)| k == key);
        let added = match mode {
            TurnRebuildMode::SetOnce => match existing {
                Some(i) if parent[i].1 == Node::Raw(raw.to_string()) => 0,
                Some(_) => {
                    return Err(malformed(format!(
                        "{target} was sent twice with two values"
                    )))
                }
                None => {
                    parent.push((key.to_string(), Node::Raw(raw.to_string())));
                    raw.len()
                }
            },
            TurnRebuildMode::AppendString => {
                if !raw.starts_with('"') || raw.len() < 2 {
                    return Err(malformed(format!(
                        "{target} received a value that is not a string"
                    )));
                }
                let inner = &raw[1..raw.len() - 1];
                if inner.is_empty() {
                    return Ok(());
                }
                match existing {
                    Some(i) => match &mut parent[i].1 {
                        Node::Text(text) => text.push_str(inner),
                        _ => return Err(malformed(format!("{target} is not text"))),
                    },
                    None => parent.push((key.to_string(), Node::Text(inner.to_string()))),
                }
                inner.len()
            }
            TurnRebuildMode::FinalBody => {
                let old = match existing {
                    Some(i) => {
                        match std::mem::replace(&mut parent[i].1, Node::Raw(raw.to_string())) {
                            Node::Raw(old) => old.len(),
                            _ => 0,
                        }
                    }
                    None => {
                        parent.push((key.to_string(), Node::Raw(raw.to_string())));
                        0
                    }
                };
                self.written -= old;
                raw.len()
            }
        };
        self.count(added)
    }

    /// Opens the slot keyed `slot` in the slot array `target` names.
    fn open_slot(&mut self, target: &str, slot: &str) -> Result<(), Error> {
        let (head, _) = split_slot(target);
        let (parent_path, name) = head.rsplit_once('.').unwrap_or(("", head));
        let parent = parent_mut(&mut self.root, parent_path, None)?;
        match member(parent, name, || Node::Slots(Vec::new())) {
            Node::Slots(slots) => {
                member(slots, slot, || Node::Object(Vec::new()));
                Ok(())
            }
            _ => Err(conflict(head)),
        }
    }

    /// Whether `target`, a path with no slot segment, was written.
    fn has(&self, target: &str) -> bool {
        let mut node = &self.root;
        let segments: Vec<&str> = target.split('.').collect();
        let (last, parents) = segments.split_last().expect("a path has a segment");
        for segment in parents {
            let (name, index) = segment_parts(segment);
            let Some((_, child)) = node.iter().find(|(k, _)| k == name) else {
                return false;
            };
            node = match (child, index) {
                (Node::Object(members), Segment::Plain) => members,
                (Node::List(items), Segment::Index(0)) => match items.first() {
                    Some(Node::Object(members)) => members,
                    _ => return false,
                },
                _ => return false,
            };
        }
        node.iter().any(|(k, _)| k == last)
    }
}

fn malformed(message: String) -> Error {
    Error::stream(StreamErrorKind::Malformed, message)
}

/// The member `name` of an object, inserted with `make` when absent.
fn member<'a>(
    members: &'a mut Vec<(String, Node)>,
    name: &str,
    make: impl FnOnce() -> Node,
) -> &'a mut Node {
    let i = match members.iter().position(|(k, _)| k == name) {
        Some(i) => i,
        None => {
            members.push((name.to_string(), make()));
            members.len() - 1
        }
    };
    &mut members[i].1
}

/// The object a dot path leads to, created on the way. A `[]` segment
/// enters the slot `slot`; a `[0]` segment enters the list's one element. A
/// path through a written value is `malformed`.
fn parent_mut<'a>(
    root: &'a mut Vec<(String, Node)>,
    path: &str,
    slot: Option<&str>,
) -> Result<&'a mut Vec<(String, Node)>, Error> {
    let mut node = root;
    if path.is_empty() {
        return Ok(node);
    }
    for segment in path.split('.') {
        let (name, index) = segment_parts(segment);
        let child = match index {
            Segment::Plain => member(node, name, || Node::Object(Vec::new())),
            Segment::Index(_) => {
                match member(node, name, || Node::List(vec![Node::Object(Vec::new())])) {
                    Node::List(items) => &mut items[0],
                    _ => return Err(conflict(path)),
                }
            }
            Segment::Slot => match member(node, name, || Node::Slots(Vec::new())) {
                Node::Slots(slots) => {
                    member(slots, slot.unwrap_or("null"), || Node::Object(Vec::new()))
                }
                _ => return Err(conflict(path)),
            },
        };
        node = match child {
            Node::Object(members) => members,
            _ => return Err(conflict(path)),
        };
    }
    Ok(node)
}

fn conflict(path: &str) -> Error {
    malformed(format!("{path} was written as a value and as a container"))
}

fn write_object(members: &[(String, Node)], out: &mut String) {
    out.push('{');
    for (i, (key, node)) in members.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push('"');
        out.push_str(key);
        out.push_str("\":");
        write_node(node, out);
    }
    out.push('}');
}

fn write_node(node: &Node, out: &mut String) {
    match node {
        Node::Object(members) => write_object(members, out),
        Node::Raw(raw) => out.push_str(raw),
        Node::Text(text) => {
            out.push('"');
            out.push_str(text);
            out.push('"');
        }
        Node::List(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_node(item, out);
            }
            out.push(']');
        }
        Node::Slots(slots) => {
            out.push('[');
            for (i, (_, item)) in slots.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_node(item, out);
            }
            out.push(']');
        }
    }
}

// --- raw JSON spans ---------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum Segment {
    Plain,
    Index(usize),
    Slot,
}

/// `a` is plain, `a[0]` an index, `a[]` a slot.
fn segment_parts(segment: &str) -> (&str, Segment) {
    if let Some(name) = segment.strip_suffix("[]") {
        return (name, Segment::Slot);
    }
    if let Some(open) = segment.find('[') {
        if let Some(index) = segment[open + 1..]
            .strip_suffix(']')
            .and_then(|i| i.parse().ok())
        {
            return (&segment[..open], Segment::Index(index));
        }
    }
    (segment, Segment::Plain)
}

/// `a.b[].c.d` splits into (`a.b`, `c.d`).
fn split_slot(path: &str) -> (&str, &str) {
    path.split_once("[].").unwrap_or((path, ""))
}

fn skip_ws(t: &[u8], mut i: usize) -> usize {
    while i < t.len() && matches!(t[i], b' ' | b'\t' | b'\n' | b'\r') {
        i += 1;
    }
    i
}

fn unterminated() -> Error {
    malformed("a data frame holds an unterminated JSON value".into())
}

fn skip_string(t: &[u8], mut i: usize) -> Result<usize, Error> {
    i += 1;
    while i < t.len() {
        match t[i] {
            b'\\' => i += 2,
            b'"' => return Ok(i + 1),
            _ => i += 1,
        }
    }
    Err(unterminated())
}

fn skip_value(t: &[u8], i: usize) -> Result<usize, Error> {
    let mut i = skip_ws(t, i);
    match t.get(i) {
        None => Err(unterminated()),
        Some(b'"') => skip_string(t, i),
        Some(b'{' | b'[') => {
            let mut depth = 0usize;
            while i < t.len() {
                match t[i] {
                    b'"' => {
                        i = skip_string(t, i)?;
                        continue;
                    }
                    b'{' | b'[' => depth += 1,
                    b'}' | b']' => {
                        depth -= 1;
                        if depth == 0 {
                            return Ok(i + 1);
                        }
                    }
                    _ => {}
                }
                i += 1;
            }
            Err(unterminated())
        }
        Some(_) => {
            while i < t.len() && !matches!(t[i], b',' | b'}' | b']' | b' ' | b'\t' | b'\n' | b'\r')
            {
                i += 1;
            }
            Ok(i)
        }
    }
}

/// The value of member `name` in the JSON object text `t`; the last one
/// when the name repeats.
fn member_value<'a>(t: &'a str, name: &str) -> Result<Option<&'a str>, Error> {
    let b = t.as_bytes();
    let mut i = skip_ws(b, 0);
    if b.get(i) != Some(&b'{') {
        return Ok(None);
    }
    i = skip_ws(b, i + 1);
    let mut found = None;
    while b.get(i).is_some_and(|c| *c != b'}') {
        let key_end = skip_string(b, i)?;
        let key: String = serde_json::from_str(&t[i..key_end])?;
        i = skip_ws(b, key_end);
        if b.get(i) != Some(&b':') {
            return Err(unterminated());
        }
        let start = skip_ws(b, i + 1);
        let end = skip_value(b, start)?;
        if key == name {
            found = Some(&t[start..end]);
        }
        i = skip_ws(b, end);
        if b.get(i) == Some(&b',') {
            i = skip_ws(b, i + 1);
        }
    }
    Ok(found)
}

/// The elements of the JSON array text `t`.
fn elements(t: &str) -> Result<Vec<&str>, Error> {
    let b = t.as_bytes();
    let mut i = skip_ws(b, 0);
    let mut out = Vec::new();
    if b.get(i) != Some(&b'[') {
        return Ok(out);
    }
    i = skip_ws(b, i + 1);
    while b.get(i).is_some_and(|c| *c != b']') {
        let end = skip_value(b, i)?;
        out.push(&t[i..end]);
        i = skip_ws(b, end);
        if b.get(i) == Some(&b',') {
            i = skip_ws(b, i + 1);
        }
    }
    Ok(out)
}

/// The raw text at a dot path whose only indexes are `[N]`, or `None`.
fn resolve<'a>(text: &'a str, path: &str) -> Result<Option<&'a str>, Error> {
    if path.is_empty() {
        return Ok(Some(text));
    }
    let mut cur = text;
    for segment in path.split('.') {
        let (name, index) = segment_parts(segment);
        cur = cur.trim();
        let Some(value) = member_value(cur, name)? else {
            return Ok(None);
        };
        cur = value;
        if let Segment::Index(index) = index {
            match elements(cur.trim())?.get(index) {
                Some(item) => cur = item,
                None => return Ok(None),
            }
        }
    }
    Ok(Some(cur))
}
















































































































