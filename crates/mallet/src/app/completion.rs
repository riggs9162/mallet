//! Text fields that suggest what to type: a list under the field of the names that match
//! the text, such as entity classes, targetnames, keys and output names. The list opens
//! once something is typed (or with the Down arrow), the arrow keys move through it, and
//! Enter, Tab or a click takes the highlighted name. Without a highlighted name the field
//! behaves as a plain text field, so values the list does not know, such as wildcards or
//! new names, can still be typed.

use eframe::egui::{self, RichText};

/// Most names the list shows at once; typing more narrows it.
const MAX_SUGGESTIONS: usize = 100;
/// Height of the list before it scrolls.
const LIST_HEIGHT: f32 = 240.0;
/// Narrowest the list gets, so short fields still show whole names.
const MIN_LIST_WIDTH: f32 = 220.0;

/// A name the list can offer, with a note shown beside it in grey, such as a key's display
/// name or an output's help.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Suggestion {
    pub value: String,
    pub note: String,
}

impl Suggestion {
    /// A name with no note.
    pub(super) fn plain(value: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            note: String::new(),
        }
    }

    /// A name with a note beside it.
    pub(super) fn noted(value: impl Into<String>, note: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            note: note.into(),
        }
    }
}

/// Plain suggestions for a list of names.
pub(super) fn plain<S: AsRef<str>>(names: &[S]) -> Vec<Suggestion> {
    names.iter().map(|name| Suggestion::plain(name.as_ref())).collect()
}

/// What a field remembers between frames.
#[derive(Clone, Debug, Default)]
struct ListState {
    /// The list is open: something was typed, or Down was pressed, since the field took
    /// the focus.
    open: bool,
    /// The row the arrow keys are on.
    highlight: Option<usize>,
    /// Where each row was drawn last frame and the name it offers, so a press on a row
    /// can be read before the field loses the focus to it.
    rows: Vec<(egui::Rect, String)>,
    /// Scroll the highlighted row into view on the next frame.
    reveal: bool,
}

/// A single-line text field with suggestions. `id` names the field and must stay the same
/// between frames; `configure` sets the field up (width, hint and so on). `suggestions`
/// is only called while the field has the focus, so fields that are not being typed in
/// cost nothing.
///
/// Pasted text goes in as one line a map file can hold: see [`pasted_line`].
///
/// Returns the field's response and the suggestion taken this frame, if any. A taken
/// suggestion is already written into `text`, and the field gives up the focus, so a
/// caller that applies on lost focus should apply the taken name and not apply again.
pub(super) fn completing_text_edit(
    ui: &mut egui::Ui,
    id: egui::Id,
    text: &mut String,
    suggestions: impl FnOnce() -> Vec<Suggestion>,
    configure: impl FnOnce(egui::TextEdit<'_>) -> egui::TextEdit<'_>,
) -> (egui::Response, Option<String>) {
    let state_id = id.with("completion");
    let mut state: ListState = ui.data(|data| data.get_temp(state_id)).unwrap_or_default();
    let focused = ui.memory(|memory| memory.has_focus(id));
    if focused {
        ui.input_mut(|input| {
            for event in &mut input.events {
                if let egui::Event::Paste(pasted) = event {
                    *pasted = pasted_line(pasted);
                }
            }
        });
    }
    let suggestions = if focused { suggestions() } else { Vec::new() };
    let suggestions = suggestions.as_slice();
    let mut taken = pressed_row(ui, &state);

    if taken.is_none() && focused {
        let matches = matching(suggestions, text);
        let showing = state.open && shows(&matches, text);
        if ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown)) {
            if showing {
                state.highlight = Some(state.highlight.map_or(0, |row| (row + 1).min(matches.len() - 1)));
            } else {
                state.open = true;
                state.highlight = shows(&matches, text).then_some(0);
            }
            state.reveal = true;
        }
        if showing && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp)) {
            state.highlight = state.highlight.and_then(|row| row.checked_sub(1));
            state.reveal = true;
        }
        let accept = state.highlight.filter(|row| showing && *row < matches.len()).is_some()
            && ui.input_mut(|input| {
                input.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
                    || input.key_pressed(egui::Key::Tab)
            });
        if accept {
            taken = state.highlight.and_then(|row| matches.get(row)).map(|found| found.value.clone());
        }
    }

    if let Some(name) = &taken {
        name.clone_into(text);
        state = ListState::default();
        ui.memory_mut(|memory| memory.surrender_focus(id));
    }

    let response = ui.add(configure(egui::TextEdit::singleline(text).id(id)));
    if response.gained_focus() || response.lost_focus() {
        state = ListState::default();
    }
    if response.changed() {
        state.open = true;
        state.highlight = None;
    }

    let matches = matching(suggestions, text);
    let visible = taken.is_none() && response.has_focus() && state.open && shows(&matches, text);
    state.rows.clear();
    if visible {
        if let Some(row) = state.highlight {
            state.highlight = Some(row.min(matches.len() - 1));
        }
        list(ui, id, &response, &matches, &mut state);
    }
    ui.data_mut(|data| data.insert_temp(state_id, state));
    (response, taken)
}

/// Pasted text as a single-line field takes it: without the characters a map file cannot
/// hold, such as the line break that comes along with a copied line, and without
/// whitespace at the end. A field would otherwise keep the line break where nobody sees it.
fn pasted_line(text: &str) -> String {
    mallet_vmf::kv::clean_text(text).trim_end().to_owned()
}

/// The name of the row the pointer was pressed on this frame, read from where the rows
/// were drawn last frame. The press takes the focus from the field before the row could
/// see a click, so it is read here first.
fn pressed_row(ui: &egui::Ui, state: &ListState) -> Option<String> {
    if state.rows.is_empty() {
        return None;
    }
    let position = ui.input(|input| {
        input
            .pointer
            .primary_pressed()
            .then(|| input.pointer.interact_pos())
            .flatten()
    })?;
    state
        .rows
        .iter()
        .find(|(rect, _)| rect.contains(position))
        .map(|(_, name)| name.clone())
}

/// Whether the list is worth showing: something matches, and the text is not already the
/// only match.
fn shows(matches: &[&Suggestion], text: &str) -> bool {
    match matches {
        [] => false,
        [only] => !only.value.eq_ignore_ascii_case(text.trim()),
        _ => true,
    }
}

/// The suggestions that match the text, ignoring case: names that start with it first,
/// then names that hold it, then names whose note holds it. An empty text matches all.
fn matching<'a>(suggestions: &'a [Suggestion], text: &str) -> Vec<&'a Suggestion> {
    let typed = text.trim().to_ascii_lowercase();
    if typed.is_empty() {
        return suggestions.iter().take(MAX_SUGGESTIONS).collect();
    }
    let rank = |suggestion: &Suggestion| {
        let value = suggestion.value.to_ascii_lowercase();
        if value.starts_with(&typed) {
            Some(0)
        } else if value.contains(&typed) {
            Some(1)
        } else if suggestion.note.to_ascii_lowercase().contains(&typed) {
            Some(2)
        } else {
            None
        }
    };
    let mut ranked: Vec<(u8, &Suggestion)> = suggestions
        .iter()
        .filter_map(|suggestion| rank(suggestion).map(|rank| (rank, suggestion)))
        .collect();
    ranked.sort_by_key(|(rank, _)| *rank);
    ranked
        .into_iter()
        .take(MAX_SUGGESTIONS)
        .map(|(_, suggestion)| suggestion)
        .collect()
}

/// Draws the list under the field, above everything else so the window around the field
/// neither clips it nor grows to fit it, and records where each row went.
fn list(ui: &egui::Ui, id: egui::Id, field: &egui::Response, matches: &[&Suggestion], state: &mut ListState) {
    let width = field.rect.width().max(MIN_LIST_WIDTH);
    egui::Area::new(id.with("completion_list"))
        .order(egui::Order::Foreground)
        .fixed_pos(field.rect.left_bottom() + egui::vec2(0.0, 2.0))
        .show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_width(width);
                egui::ScrollArea::vertical()
                    .max_height(LIST_HEIGHT)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.with_layout(egui::Layout::top_down_justified(egui::Align::LEFT), |ui| {
                            for (row, suggestion) in matches.iter().enumerate() {
                                let highlighted = state.highlight == Some(row);
                                let response = suggestion_row(ui, suggestion, highlighted);
                                if highlighted && state.reveal {
                                    response.scroll_to_me(None);
                                }
                                state.rows.push((response.rect, suggestion.value.clone()));
                            }
                        });
                    });
                ui.label(
                    RichText::new("Up and Down to choose, Enter or Tab to take")
                        .small()
                        .weak(),
                );
            });
        });
    state.reveal = false;
}

/// One row of the list: the name, and its note in grey cut short to fit, in full on hover.
fn suggestion_row(ui: &mut egui::Ui, suggestion: &Suggestion, highlighted: bool) -> egui::Response {
    let mut label = egui::text::LayoutJob::default();
    label.append(
        &suggestion.value,
        0.0,
        egui::TextFormat::simple(egui::TextStyle::Body.resolve(ui.style()), ui.visuals().text_color()),
    );
    if !suggestion.note.is_empty() {
        label.append(
            &suggestion.note,
            12.0,
            egui::TextFormat::simple(
                egui::TextStyle::Small.resolve(ui.style()),
                ui.visuals().weak_text_color(),
            ),
        );
    }
    label.wrap = egui::text::TextWrapping::truncate_at_width(ui.available_width());
    let response = ui.add(egui::SelectableLabel::new(highlighted, label));
    if suggestion.note.is_empty() {
        response
    } else {
        response.on_hover_text(&suggestion.note)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One frame of a window with nothing but a completing field in it.
    fn frame(ctx: &egui::Context, text: &mut String, events: Vec<egui::Event>) {
        let input = egui::RawInput {
            events,
            ..egui::RawInput::default()
        };
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let id = egui::Id::new("field");
                completing_text_edit(ui, id, text, Vec::new, |edit| edit);
                ui.memory_mut(|memory| memory.request_focus(id));
            });
        });
    }

    #[test]
    fn pasting_a_copied_line_leaves_its_line_break_out() {
        for (pasted, expected) in [
            ("79 67 57\n", "79 67 57"),
            ("79 67 57 \r\n", "79 67 57"),
            ("79 67 57  ", "79 67 57"),
            ("one\ntwo", "one two"),
            ("one\\ntwo", "one\\ntwo"),
        ] {
            let ctx = egui::Context::default();
            let mut text = String::new();
            frame(&ctx, &mut text, Vec::new());
            frame(&ctx, &mut text, vec![egui::Event::Paste(pasted.to_owned())]);
            assert_eq!(text, expected, "{pasted:?}");
        }
    }
}
