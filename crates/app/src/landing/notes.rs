//! What the user writes on the new tab page: each notes widget's text and each to-do
//! widget's items, by widget id (ADR 0071).
//!
//! Kept in their own file in the profile ([`FILE_NAME`]), never in `settings.json`,
//! which holds preferences and is the source of what sync carries. The file is plain
//! text on disk like an editor's, mode 0600; it is not sealed to the vault, so that a
//! locked keyring does not hide the notes (`docs/privacy.md` says so). It is read as
//! hostile input: a value over its limit is dropped alone with a warning, so one bad
//! entry does not cost the others.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// File name of the notes, inside the profile root.
pub const FILE_NAME: &str = "landing-notes.json";
/// The format of [`FILE_NAME`].
pub const NOTES_FORMAT_VERSION: u32 = 1;
/// Longest note, in characters: a few pages.
pub const MAX_NOTE_CHARS: usize = 20_000;
/// Most items in one to-do list.
pub const MAX_TODOS: usize = 100;
/// Longest to-do item, in characters.
pub const MAX_TODO_CHARS: usize = 300;

/// One item of a to-do list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export, export_to = crate::UI_BINDINGS, rename = "LandingTodo"))]
pub struct Todo {
    pub text: String,
    pub done: bool,
}

/// The notes and to-do lists, by the id of the widget that shows them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Notes {
    pub version: u32,
    pub notes: BTreeMap<u32, String>,
    pub todos: BTreeMap<u32, Vec<Todo>>,
}

/// Why a note or list is not kept, in words for the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    NoteTooLong,
    TooManyTodos,
    TodoTooLong,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refusal::NoteTooLong => write!(f, "a note holds at most {MAX_NOTE_CHARS} characters"),
            Refusal::TooManyTodos => write!(f, "a to-do list holds at most {MAX_TODOS} items"),
            Refusal::TodoTooLong => {
                write!(f, "a to-do item holds at most {MAX_TODO_CHARS} characters")
            }
        }
    }
}

/// `text` with control characters other than line breaks and tabs removed: what a
/// note keeps.
fn clean_note(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect()
}

/// A to-do item's text on one line, trimmed.
fn clean_todo(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_string()
}

impl Notes {
    pub fn new() -> Self {
        Self {
            version: NOTES_FORMAT_VERSION,
            ..Self::default()
        }
    }

    /// The notes in `text`, the file's content, and warnings for the entries dropped.
    /// A file of another version or shape is an error: the caller keeps it aside and
    /// starts empty, never overwriting what it could not read.
    pub fn parse(text: &str) -> Result<(Notes, Vec<String>), String> {
        let mut notes: Notes = serde_json::from_str(text).map_err(|e| e.to_string())?;
        if notes.version != NOTES_FORMAT_VERSION {
            return Err(format!(
                "format {} is not one this version reads ({NOTES_FORMAT_VERSION})",
                notes.version
            ));
        }
        let mut warnings = Vec::new();
        notes.notes.retain(|id, text| {
            let kept = text.chars().count() <= MAX_NOTE_CHARS;
            if !kept {
                warnings.push(format!("note {id} dropped: {}", Refusal::NoteTooLong));
            }
            *text = clean_note(text);
            kept
        });
        notes
            .todos
            .retain(|id, items| match Self::check_todos(items) {
                Ok(clean) => {
                    *items = clean;
                    true
                }
                Err(e) => {
                    warnings.push(format!("to-do list {id} dropped: {e}"));
                    false
                }
            });
        Ok((notes, warnings))
    }

    /// The file's content.
    pub fn to_json(&self) -> String {
        // A map of strings, numbers and booleans always serializes.
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    fn check_todos(items: &[Todo]) -> Result<Vec<Todo>, Refusal> {
        if items.len() > MAX_TODOS {
            return Err(Refusal::TooManyTodos);
        }
        items
            .iter()
            .map(|t| {
                let text = clean_todo(&t.text);
                if text.chars().count() > MAX_TODO_CHARS {
                    Err(Refusal::TodoTooLong)
                } else {
                    Ok(Todo { text, done: t.done })
                }
            })
            // Empty items are not kept.
            .filter(|t| !matches!(t, Ok(t) if t.text.is_empty()))
            .collect()
    }

    /// Sets widget `id`'s note; an empty one is removed.
    pub fn set_note(&mut self, id: u32, text: &str) -> Result<(), Refusal> {
        if text.chars().count() > MAX_NOTE_CHARS {
            return Err(Refusal::NoteTooLong);
        }
        let text = clean_note(text);
        if text.trim().is_empty() {
            self.notes.remove(&id);
        } else {
            self.notes.insert(id, text);
        }
        Ok(())
    }

    /// Sets widget `id`'s to-do list; an empty one is removed.
    pub fn set_todos(&mut self, id: u32, items: &[Todo]) -> Result<(), Refusal> {
        let items = Self::check_todos(items)?;
        if items.is_empty() {
            self.todos.remove(&id);
        } else {
            self.todos.insert(id, items);
        }
        Ok(())
    }

    /// Keeps only what widgets `ids` show: a removed widget takes its text with it.
    /// Returns whether anything was removed.
    pub fn retain(&mut self, ids: &BTreeSet<u32>) -> bool {
        let before = self.notes.len() + self.todos.len();
        self.notes.retain(|id, _| ids.contains(id));
        self.todos.retain(|id, _| ids.contains(id));
        before != self.notes.len() + self.todos.len()
    }

    /// Copies what widget `from` shows to widget `to` (a board copied for a workspace).
    pub fn copy(&mut self, from: u32, to: u32) {
        if let Some(note) = self.notes.get(&from).cloned() {
            self.notes.insert(to, note);
        }
        if let Some(items) = self.todos.get(&from).cloned() {
            self.todos.insert(to, items);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn todo(text: &str, done: bool) -> Todo {
        Todo {
            text: text.to_string(),
            done,
        }
    }

    #[test]
    fn notes_round_trip_through_the_file() {
        let mut notes = Notes::new();
        notes.set_note(3, "Buy milk\n\tand bread").unwrap();
        notes
            .set_todos(4, &[todo("one", false), todo("two", true)])
            .unwrap();
        let (back, warnings) = Notes::parse(&notes.to_json()).unwrap();
        assert_eq!(back, notes);
        assert!(warnings.is_empty());
    }

    #[test]
    fn a_file_of_another_version_or_shape_is_not_read() {
        assert!(Notes::parse(r#"{"version":2,"notes":{},"todos":{}}"#).is_err());
        assert!(Notes::parse(r#"{"version":1,"notes":{},"todos":{},"x":1}"#).is_err());
        assert!(Notes::parse(r#"{"version":1,"notes":{"a":"x"},"todos":{}}"#).is_err());
        assert!(Notes::parse("[]").is_err());
        assert!(Notes::parse(r#"{"version":1,"notes":{},"todos":{"1":[{"text":"a"}]}}"#).is_err());
    }

    #[test]
    fn entries_over_their_limits_are_dropped_alone() {
        let long = "x".repeat(MAX_NOTE_CHARS + 1);
        let many: Vec<_> = (0..=MAX_TODOS)
            .map(|_| serde_json::json!({"text": "a", "done": false}))
            .collect();
        let text = serde_json::json!({
            "version": 1,
            "notes": { "1": long, "2": "kept" },
            "todos": { "3": many, "4": [{"text": "kept", "done": true}],
                       "5": [{"text": "y".repeat(MAX_TODO_CHARS + 1), "done": false}] },
        })
        .to_string();
        let (notes, warnings) = Notes::parse(&text).unwrap();
        assert_eq!(notes.notes.keys().collect::<Vec<_>>(), vec![&2]);
        assert_eq!(notes.todos.keys().collect::<Vec<_>>(), vec![&4]);
        assert_eq!(warnings.len(), 3, "{warnings:?}");
    }

    #[test]
    fn limits_count_characters_not_bytes() {
        let mut notes = Notes::new();
        // Each 'é' is two bytes.
        assert!(notes.set_note(1, &"é".repeat(MAX_NOTE_CHARS)).is_ok());
        assert_eq!(
            notes.set_note(1, &"é".repeat(MAX_NOTE_CHARS + 1)),
            Err(Refusal::NoteTooLong)
        );
        assert!(
            notes
                .set_todos(2, &[todo(&"é".repeat(MAX_TODO_CHARS), false)])
                .is_ok()
        );
        assert_eq!(
            notes.set_todos(2, &[todo(&"é".repeat(MAX_TODO_CHARS + 1), false)]),
            Err(Refusal::TodoTooLong)
        );
        let many = vec![todo("a", false); MAX_TODOS + 1];
        assert_eq!(notes.set_todos(2, &many), Err(Refusal::TooManyTodos));
    }

    #[test]
    fn control_characters_are_removed_and_empty_values_are_not_kept() {
        let mut notes = Notes::new();
        notes.set_note(1, "a\u{0}b\u{1b}[31m\nc").unwrap();
        assert_eq!(notes.notes[&1], "ab[31m\nc");
        notes.set_note(1, "  \n ").unwrap();
        assert!(!notes.notes.contains_key(&1));
        notes
            .set_todos(2, &[todo("  one\nline ", false), todo("   ", true)])
            .unwrap();
        assert_eq!(notes.todos[&2], vec![todo("one line", false)]);
        notes.set_todos(2, &[]).unwrap();
        assert!(!notes.todos.contains_key(&2));
    }

    #[test]
    fn removed_widgets_take_their_text_with_them() {
        let mut notes = Notes::new();
        notes.set_note(1, "a").unwrap();
        notes.set_note(2, "b").unwrap();
        notes.set_todos(3, &[todo("c", false)]).unwrap();
        assert!(notes.retain(&BTreeSet::from([2])));
        assert_eq!(notes.notes.keys().collect::<Vec<_>>(), vec![&2]);
        assert!(notes.todos.is_empty());
        assert!(!notes.retain(&BTreeSet::from([2])));
    }

    #[test]
    fn a_copied_board_takes_a_copy_of_the_text() {
        let mut notes = Notes::new();
        notes.set_note(1, "a").unwrap();
        notes.set_todos(2, &[todo("b", true)]).unwrap();
        notes.copy(1, 11);
        notes.copy(2, 12);
        notes.copy(3, 13);
        assert_eq!(notes.notes[&11], "a");
        assert_eq!(notes.todos[&12], vec![todo("b", true)]);
        assert!(!notes.notes.contains_key(&13));
    }
}
