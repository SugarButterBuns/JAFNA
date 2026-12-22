//! What a note is. Nothing here knows about Android.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    /// Creation time in milliseconds since 1970. Also the file name.
    pub id: i64,
    /// Last change, in milliseconds since 1970.
    pub modified: i64,
    #[serde(flatten)]
    pub content: Content,
}

/// The part the user typed.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Content {
    pub title: String,
    pub body: Body,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Body {
    Text(String),
    Checklist(Vec<Item>),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Item {
    pub text: String,
    pub done: bool,
}

impl Content {
    pub fn empty(checklist: bool) -> Self {
        let body = if checklist { Body::Checklist(Vec::new()) } else { Body::Text(String::new()) };
        Self { title: String::new(), body }
    }

    pub fn is_empty(&self) -> bool {
        self.title.trim().is_empty()
            && match &self.body {
                Body::Text(text) => text.trim().is_empty(),
                Body::Checklist(items) => items.iter().all(|i| i.text.trim().is_empty()),
            }
    }

    /// The two lines shown in the list of notes.
    pub fn summary(&self) -> (String, String) {
        let title = shorten(&self.title, 80);
        match &self.body {
            Body::Text(text) if title.is_empty() => {
                // No title, so the first line that has something on it stands in for one.
                let (first, rest) = text.trim_start().split_once('\n').unwrap_or((text, ""));
                (or_empty(shorten(first, 80)), shorten(rest, 120))
            }
            Body::Text(text) => (title, shorten(text, 120)),
            Body::Checklist(items) => {
                let done = items.iter().filter(|i| i.done).count();
                let mut preview = format!("{done} of {} done", items.len());
                let open: Vec<&str> = items
                    .iter()
                    .filter(|i| !i.done && !i.text.trim().is_empty())
                    .take(20)
                    .map(|i| i.text.trim())
                    .collect();
                if !open.is_empty() {
                    preview = format!("{preview}: {}", open.join(", "));
                }
                let title = if title.is_empty() { "Checklist".into() } else { title };
                (title, shorten(&preview, 120))
            }
        }
    }
}

const DONE: &str = "[x] ";

impl Body {
    /// Text becomes a checklist, one item per line, and a checklist becomes text.
    /// Ticked items turn into `[x] item`, so switching back and forth keeps the ticks.
    pub fn toggled(&self) -> Self {
        match self {
            Body::Text(text) => Body::Checklist(
                text.lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .map(|line| match line.strip_prefix(DONE) {
                        Some(rest) => Item { text: rest.into(), done: true },
                        None => Item { text: line.into(), done: false },
                    })
                    .collect(),
            ),
            Body::Checklist(items) => Body::Text(
                items
                    .iter()
                    .map(|i| format!("{}{}", if i.done { DONE } else { "" }, i.text))
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
        }
    }
}

/// Joins the text onto one line and cuts it at `max` characters.
fn shorten(text: &str, max: usize) -> String {
    let mut out = String::new();
    // Stopping early keeps this cheap for very long notes.
    for (count, c) in text.trim().chars().enumerate() {
        if count == max {
            out.push('…');
            break;
        }
        out.push(if c.is_control() { ' ' } else { c });
    }
    out
}

fn or_empty(title: String) -> String {
    if title.is_empty() { "Empty note".into() } else { title }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(title: &str, body: &str) -> Content {
        Content { title: title.into(), body: Body::Text(body.into()) }
    }

    #[test]
    fn toggling_keeps_items_and_ticks() {
        let list = Body::Text("milk\n\n  [x] eggs\n".into()).toggled();
        let item = |text: &str, done| Item { text: text.into(), done };
        assert_eq!(list, Body::Checklist(vec![item("milk", false), item("eggs", true)]));
        assert_eq!(list.toggled(), Body::Text("milk\n[x] eggs".into()));
        assert_eq!(list.toggled().toggled(), list);
    }

    #[test]
    fn summaries() {
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(text("T", "a\nb").summary(), pair("T", "a b"));
        assert_eq!(text("", "\n\nfirst\nsecond").summary(), pair("first", "second"));
        assert_eq!(text("", "only").summary(), pair("only", ""));
        assert_eq!(text("", " ").summary(), pair("Empty note", ""));
        let list = Content { title: String::new(), body: Body::Text("[x] a\nb\nc".into()).toggled() };
        assert_eq!(list.summary(), pair("Checklist", "1 of 3 done: b, c"));
    }

    #[test]
    fn long_text_is_cut_on_a_character_boundary() {
        assert_eq!(shorten("ééééé", 3), "ééé…");
        assert_eq!(shorten("ééé", 3), "ééé");
    }

    #[test]
    fn emptiness() {
        assert!(Content::empty(true).is_empty());
        assert!(Content::empty(false).is_empty());
        assert!(!text("x", "").is_empty());
    }
}
