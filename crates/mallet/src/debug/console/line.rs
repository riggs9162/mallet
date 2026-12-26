//! What helps with typing a command: the lines typed before, and completion.

use std::sync::LazyLock;

use super::super::{launch, Debug, COMMANDS};
use super::commands;

/// How many lines are remembered.
const REMEMBERED: usize = 200;

/// The names that can be typed.
struct Names {
    commands: Vec<&'static str>,
    overlays: Vec<&'static str>,
    windows: Vec<&'static str>,
}

/// The names every area has, asked of a set of areas made for that alone, as an area does
/// not see the others.
static NAMES: LazyLock<Names> = LazyLock::new(|| {
    let debug = Debug::new(&launch::Launch::default());
    let areas = debug.areas.iter().flat_map(|area| area.commands());
    let names = |windows| debug.items(windows).map(|item| item.name).collect();
    Names {
        commands: COMMANDS.iter().chain(areas).map(|command| command.name).collect(),
        overlays: names(false),
        windows: names(true),
    }
});

/// The words that can follow the words `before`.
pub fn options(before: &[&str]) -> Vec<&'static str> {
    match before {
        [] => NAMES.commands.clone(),
        ["overlay"] => NAMES.overlays.clone(),
        ["window"] => NAMES.windows.clone(),
        ["overlay" | "window", _] | ["snap"] => vec!["on", "off"],
        ["overlays"] => vec!["off"],
        ["tool"] => commands::TOOLS.iter().map(|(name, _)| *name).collect(),
        ["pick"] => commands::PICKS.iter().map(|(name, _)| *name).collect(),
        _ => Vec::new(),
    }
}

/// What Tab makes of a line.
#[derive(Debug, PartialEq, Eq)]
pub struct Completion {
    pub line: String,
    /// What the last word can still become, when that is more than one thing.
    pub choices: Vec<&'static str>,
}

/// Completes the last word of `line` as far as it is certain, from what `options` says can
/// follow the words before it.
pub fn complete(line: &str, options: impl Fn(&[&str]) -> Vec<&'static str>) -> Completion {
    let start = line.rfind(char::is_whitespace).map_or(0, |at| {
        at + line[at..].chars().next().map_or(0, char::len_utf8)
    });
    let (before, typed) = line.split_at(start);
    let words: Vec<&str> = before.split_whitespace().collect();
    let typed = typed.to_lowercase();
    let mut choices = options(&words);
    choices.retain(|option| option.starts_with(&typed));
    choices.sort_unstable();
    let word = match choices.as_slice() {
        [] => return Completion { line: line.to_owned(), choices },
        [only] => format!("{only} "),
        [first, .., last] => {
            let shared = first.bytes().zip(last.bytes()).take_while(|(a, b)| a == b).count();
            first.get(..shared).unwrap_or(&typed).to_owned()
        }
    };
    if choices.len() == 1 {
        choices.clear();
    }
    Completion {
        line: format!("{before}{word}"),
        choices,
    }
}

/// The lines typed before, oldest first, and which of them is on the command line.
#[derive(Default)]
pub struct History {
    lines: Vec<String>,
    /// The recalled line; none while a new one is typed.
    at: Option<usize>,
    /// The new line that was being typed when an earlier one was recalled.
    draft: String,
}

impl History {
    /// Remembers a line that was run. The same line twice in a row is kept once.
    pub fn add(&mut self, line: &str) {
        self.at = None;
        self.draft.clear();
        if self.lines.last().is_some_and(|last| last == line) {
            return;
        }
        if self.lines.len() == REMEMBERED {
            self.lines.remove(0);
        }
        self.lines.push(line.to_owned());
    }

    /// The line before the one on show; `current` is kept to come back to.
    pub fn older(&mut self, current: &str) -> Option<String> {
        let at = match self.at {
            Some(at) => at.checked_sub(1)?,
            None => {
                let last = self.lines.len().checked_sub(1)?;
                current.clone_into(&mut self.draft);
                last
            }
        };
        self.at = Some(at);
        self.lines.get(at).cloned()
    }

    /// The line after the one on show, and after the last one what was being typed.
    pub fn newer(&mut self) -> Option<String> {
        let at = self.at? + 1;
        if at < self.lines.len() {
            self.at = Some(at);
            return self.lines.get(at).cloned();
        }
        self.at = None;
        Some(std::mem::take(&mut self.draft))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_goes_back_and_returns_to_the_new_line() {
        let mut history = History::default();
        assert_eq!(history.older("x"), None);
        assert_eq!(history.newer(), None);
        for line in ["one", "two", "two"] {
            history.add(line);
        }
        assert_eq!(history.older("new").as_deref(), Some("two"));
        assert_eq!(history.older("two").as_deref(), Some("one"));
        assert_eq!(history.older("one"), None);
        assert_eq!(history.newer().as_deref(), Some("two"));
        assert_eq!(history.newer().as_deref(), Some("new"));
        assert_eq!(history.newer(), None);
    }

    #[test]
    fn history_forgets_the_oldest_lines() {
        let mut history = History::default();
        for number in 0..REMEMBERED + 5 {
            history.add(&number.to_string());
        }
        assert_eq!(history.lines.len(), REMEMBERED);
        assert_eq!(history.lines[0], "5");
    }

    #[test]
    fn completes_as_far_as_it_is_certain() {
        let words = |before: &[&str]| match before {
            [] => vec!["overlay", "overlays", "open"],
            ["overlay"] => vec!["events"],
            _ => vec![],
        };
        let line = |typed: &str| complete(typed, words);
        assert_eq!(line("ov").line, "overlay");
        assert_eq!(line("ov").choices, ["overlay", "overlays"]);
        assert_eq!(line("OP").line, "open ");
        assert!(line("op").choices.is_empty());
        assert_eq!(line("overlay ").line, "overlay events ");
        assert_eq!(line("overlay x").line, "overlay x");
        assert_eq!(line("open a b").line, "open a b");
        assert_eq!(line("").choices.len(), 3);
    }

    #[test]
    fn knows_the_names_of_every_area() {
        assert!(options(&[]).contains(&"help"));
        assert!(options(&[]).contains(&"camera"));
        assert!(options(&["overlay"]).contains(&"events"));
        assert!(options(&["window"]).contains(&"timings"));
    }
}
