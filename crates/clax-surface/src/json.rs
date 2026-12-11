//! A strict reader of JSON text: what a manifest is read with, and any
//! other format of ClaxBot's whose JSON must mean one thing.
//!
//! [`read`] reads the text into a [`Node`], which keeps every object's
//! members in the order written, tells a member whose value is `null`
//! from one left out, and keeps each number as `serde_json` read it, so
//! a whole number is exact. It refuses an object that gives a key twice,
//! which `serde_json` alone takes (keeping the last), since which of two
//! values a reader took would be its own choice. It bounds how deep
//! arrays and objects nest and how many values the text holds, and
//! recurses no deeper than that bound (`serde_json` reads the text with
//! no bound of its own; the bound is this reader's), so it cannot be made
//! to exhaust the stack. Every refusal names the line at which the text
//! stops being what it reads.

use crate::check::shown;
use crate::error::{Error, Place};
use serde::de::{DeserializeSeed, Deserializer, Error as _, MapAccess, SeqAccess, Visitor};
use std::cell::Cell;
use std::collections::BTreeSet;
use std::fmt;

/// A JSON value as the text has it: an object's members in the order
/// written, each key once.
#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Null,
    Bool(bool),
    /// A number, as `serde_json` reads it: exact when it is a whole
    /// number within `u64` or `i64`, else the nearest `f64`.
    Num(serde_json::Number),
    Str(String),
    Arr(Vec<Node>),
    Obj(Vec<(String, Node)>),
}

impl Node {
    /// The value of the member `key`, when the node is an object that
    /// has it.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&Node> {
        match self {
            Node::Obj(pairs) => pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// The node as a `serde_json` value, every member and number kept.
    /// It recurses as deep as the node nests, which [`read`] bounds.
    #[must_use]
    pub fn to_value(&self) -> serde_json::Value {
        match self {
            Node::Null => serde_json::Value::Null,
            Node::Bool(b) => serde_json::Value::Bool(*b),
            Node::Num(n) => serde_json::Value::Number(n.clone()),
            Node::Str(s) => serde_json::Value::String(s.clone()),
            Node::Arr(items) => {
                serde_json::Value::Array(items.iter().map(Node::to_value).collect())
            }
            Node::Obj(pairs) => serde_json::Value::Object(
                pairs
                    .iter()
                    .map(|(k, v)| (k.clone(), v.to_value()))
                    .collect(),
            ),
        }
    }

    /// What the node is, as a message names it: `null`, a boolean, a
    /// number, a string, an array or an object.
    #[must_use]
    pub fn what(&self) -> &'static str {
        match self {
            Node::Null => "null",
            Node::Bool(_) => "a boolean",
            Node::Num(_) => "a number",
            Node::Str(_) => "a string",
            Node::Arr(_) => "an array",
            Node::Obj(_) => "an object",
        }
    }
}

/// One reference token of a JSON Pointer (RFC 6901) for the key `key`,
/// as a message shows it: `~` written `~0` and `/` written `~1`, and the
/// key cut short and escaped as every name a message quotes is.
#[must_use]
pub fn pointer_token(key: &str) -> String {
    shown(key).replace('~', "~0").replace('/', "~1")
}

/// Text from outside as a message shows it: at most 64 characters, then
/// `…`; a character that would not show, or would break the message,
/// written as its code.
#[must_use]
pub fn quoted(s: &str) -> String {
    shown(s)
}

/// Reads one JSON value that has `depth` arrays and objects around it,
/// in a text that may nest them `max` deep and hold `values` values, of
/// which `left` are still to come.
#[derive(Clone, Copy)]
struct Tree<'a> {
    depth: usize,
    max: usize,
    values: usize,
    left: &'a Cell<usize>,
    what: &'a str,
}

impl Tree<'_> {
    /// What reads a value an array or object here holds.
    fn inside<E: serde::de::Error>(self) -> Result<Self, E> {
        if self.depth == self.max {
            return Err(E::custom(format_args!(
                "arrays and objects nested more than {} deep, the limit for a {}",
                self.max, self.what
            )));
        }
        Ok(Tree {
            depth: self.depth + 1,
            ..self
        })
    }

    /// Counts the value being read: a number, a string, `true`,
    /// `false`, `null`, an array or an object.
    fn counted<E: serde::de::Error>(self, node: Node) -> Result<Node, E> {
        match self.left.get().checked_sub(1) {
            Some(left) => {
                self.left.set(left);
                Ok(node)
            }
            None => Err(E::custom(format_args!(
                "more than {} values, the limit for a {}",
                self.values, self.what
            ))),
        }
    }
}

impl<'de> DeserializeSeed<'de> for Tree<'_> {
    type Value = Node;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Node, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Tree<'_> {
    type Value = Node;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON value")
    }
    fn visit_unit<E: serde::de::Error>(self) -> Result<Node, E> {
        self.counted(Node::Null)
    }
    fn visit_bool<E: serde::de::Error>(self, v: bool) -> Result<Node, E> {
        self.counted(Node::Bool(v))
    }
    fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Node, E> {
        self.counted(Node::Num(v.into()))
    }
    fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<Node, E> {
        self.counted(Node::Num(v.into()))
    }
    fn visit_f64<E: serde::de::Error>(self, v: f64) -> Result<Node, E> {
        // The text is JSON, whose numbers are finite: one that is not
        // (`1e999`) is refused by `serde_json` before it gets here.
        match serde_json::Number::from_f64(v) {
            Some(n) => self.counted(Node::Num(n)),
            None => Err(E::custom("number out of range")),
        }
    }
    fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Node, E> {
        self.counted(Node::Str(v.to_string()))
    }
    fn visit_string<E: serde::de::Error>(self, v: String) -> Result<Node, E> {
        self.counted(Node::Str(v))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Node, A::Error> {
        let inside = self.inside()?;
        self.counted(Node::Null)?;
        let mut items = Vec::new();
        while let Some(item) = seq.next_element_seed(inside)? {
            items.push(item);
        }
        Ok(Node::Arr(items))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Node, A::Error> {
        let inside = self.inside()?;
        self.counted(Node::Null)?;
        let mut pairs = Vec::new();
        let mut keys = BTreeSet::new();
        while let Some(key) = map.next_key::<String>()? {
            if !keys.insert(key.clone()) {
                return Err(A::Error::custom(format_args!(
                    "the key `{}` is given twice in one object",
                    shown(&key)
                )));
            }
            pairs.push((key, map.next_value_seed(inside)?));
        }
        Ok(Node::Obj(pairs))
    }
}

/// Why the text is not the JSON it should be, as `serde_json` or
/// [`Tree`] said it, with its line.
fn not_json(e: &serde_json::Error, what: &str) -> Error {
    let text = e.to_string();
    // `serde_json` ends what it says with where: ` at line 3 column 7`.
    let said = text
        .rsplit_once(" at line ")
        .map_or(text.as_str(), |(said, _)| said);
    let message = if e.is_data() {
        format!("{said} (column {})", e.column())
    } else {
        format!("the {what} is not JSON: {said} (column {})", e.column())
    };
    Error {
        at: Place::Line(e.line().max(1)),
        message,
    }
}

/// The text as a [`Node`], when it is one JSON value, gives no object a
/// key twice, nests its arrays and objects no more than `nesting` deep
/// and holds no more than `values` values. `what` names the text in a
/// refusal: `the <what> is not JSON: …`, `…, the limit for a <what>`.
/// A byte-order mark is not skipped: it is not JSON.
///
/// # Errors
/// The first place the text stops being such JSON, at its line
/// ([`Place::Line`]), with what `serde_json` or this reader says and the
/// column.
pub fn read(src: &str, what: &str, nesting: usize, values: usize) -> Result<Node, Error> {
    let mut de = serde_json::Deserializer::from_str(src);
    de.disable_recursion_limit();
    let left = Cell::new(values);
    let tree = Tree {
        depth: 0,
        max: nesting,
        values,
        left: &left,
        what,
    };
    let node = tree.deserialize(&mut de).map_err(|e| not_json(&e, what))?;
    de.end().map_err(|e| not_json(&e, what))?;
    Ok(node)
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    fn refused(src: &str) -> Error {
        read(src, "file", 4, 100).expect_err(src)
    }

    #[test]
    fn a_text_reads_in_the_order_written_with_null_and_numbers_kept() {
        let node = read(
            r#"{"b": null, "a": [1, -2, 1.5, 18446744073709551615]}"#,
            "file",
            4,
            100,
        )
        .unwrap();
        let Node::Obj(pairs) = &node else {
            panic!("an object")
        };
        assert_eq!(pairs[0], ("b".to_string(), Node::Null));
        assert_eq!(pairs[1].0, "a");
        assert_eq!(node.get("b"), Some(&Node::Null));
        assert_eq!(node.get("c"), None);
        let Some(Node::Arr(nums)) = node.get("a") else {
            panic!("an array")
        };
        assert_eq!(nums[0], Node::Num(1u64.into()));
        assert_eq!(nums[1], Node::Num((-2i64).into()));
        assert_eq!(
            nums[2],
            Node::Num(serde_json::Number::from_f64(1.5).unwrap())
        );
        assert_eq!(nums[3], Node::Num(u64::MAX.into()));
        assert_eq!(
            node.to_value(),
            serde_json::json!({"b": null, "a": [1, -2, 1.5, u64::MAX]})
        );
    }

    #[test]
    fn what_is_not_strict_json_is_refused_with_its_line() {
        for (src, line, needle) in [
            ("", 1, "the file is not JSON: EOF while parsing a value"),
            ("{\n\"a\": 1,\n}", 3, "the file is not JSON: trailing comma"),
            (
                "{\"a\": 1,\n \"a\": 2}",
                2,
                "the key `a` is given twice in one object",
            ),
            ("\u{feff}{}", 1, "the file is not JSON: expected value"),
            (
                "[[[[[1]]]]]",
                1,
                "nested more than 4 deep, the limit for a file",
            ),
            (
                &format!("[{}0]", "0,".repeat(100)),
                1,
                "more than 100 values, the limit for a file",
            ),
            ("{\"a\": 1e999}", 1, "number out of range"),
        ] {
            let e = refused(src);
            assert_eq!(e.at, Place::Line(line), "{src}: {e}");
            assert!(e.message.contains(needle), "{src}: {}", e.message);
        }
    }

    #[test]
    fn a_pointer_token_escapes_what_rfc_6901_escapes() {
        assert_eq!(pointer_token("a/b~c"), "a~1b~0c");
        assert_eq!(pointer_token("\u{202e}"), "\\u{202e}");
    }
}
