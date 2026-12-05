//! The building blocks of Mallet Options' pages. A page is a column of cards; a card is a
//! titled group of settings; a setting is a row with its name and a short explanation on
//! the left and its control on the right. A search filters every row by its words, and a
//! card with no row left is not drawn at all.

use eframe::egui::{self, Color32, RichText};

/// Space between a card's edge and its rows.
const CARD_MARGIN: egui::Vec2 = egui::vec2(16.0, 12.0);
/// Space between one card and the next.
const CARD_GAP: f32 = 12.0;
/// Space above and below each row's contents.
const ROW_PADDING: f32 = 7.0;
/// The width of a row's name column in the small popups that share these rows.
const COMPACT_LABEL_WIDTH: f32 = 120.0;

/// The card being drawn: its title, the width its rows share, and whether a row has drawn
/// it yet.
struct Card {
    title: String,
    width: f32,
    drawn: bool,
}

/// Draws the rows of one or more pages, skipping those a search leaves out, and notes
/// whether any setting changed.
pub(super) struct Form {
    /// Lower-case words a row must contain, all of them, to be drawn; none draws every row.
    words: Vec<String>,
    /// The page's name, searched along with each row's own words.
    page: String,
    card: Option<Card>,
    /// Rows drawn on the page, for telling a search that nothing matched.
    pub(super) shown: usize,
    /// Set when any setting changed, so the options are saved.
    pub(super) dirty: bool,
    /// Draws rows as a plain two-column list with explanations as tooltips, for popups.
    compact: bool,
}

impl Form {
    /// A form showing the rows that contain every word of `query`.
    pub(super) fn new(query: &str) -> Self {
        Self {
            words: query.split_whitespace().map(str::to_lowercase).collect(),
            page: String::new(),
            card: None,
            shown: 0,
            dirty: false,
            compact: false,
        }
    }

    /// A form for a small popup: every row, without cards, explanations shown on hover.
    pub(super) fn compact() -> Self {
        Self {
            compact: true,
            ..Self::new("")
        }
    }

    /// Whether a search is filtering the rows.
    pub(super) fn searching(&self) -> bool {
        !self.words.is_empty()
    }

    /// Starts a page named `name`, counting its rows from zero.
    pub(super) fn begin_page(&mut self, name: &str) {
        self.page = name.to_owned();
        self.shown = 0;
    }

    fn matches(&self, texts: &[&str]) -> bool {
        if self.words.is_empty() {
            return true;
        }
        let mut haystack = self.page.to_lowercase();
        if let Some(card) = &self.card {
            haystack.push(' ');
            haystack.push_str(&card.title.to_lowercase());
        }
        for text in texts {
            haystack.push(' ');
            haystack.push_str(&text.to_lowercase());
        }
        self.words.iter().all(|word| haystack.contains(word.as_str()))
    }

    /// Draws a card titled `title` holding the rows `add` draws. While searching, its title
    /// names the page too, and nothing is drawn when none of its rows match.
    pub(super) fn card(&mut self, ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui, &mut Form)) {
        if self.compact {
            add(ui, self);
            return;
        }
        let outer = ui.available_rect_before_wrap();
        let inner = egui::Rect::from_min_max(
            outer.min + CARD_MARGIN,
            egui::pos2(outer.max.x - CARD_MARGIN.x, outer.max.y.max(outer.min.y + CARD_MARGIN.y)),
        );
        let background = ui.painter().add(egui::Shape::Noop);
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(("options_card", &self.page, title))
                .max_rect(inner)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        child.set_width(inner.width());
        self.card = Some(Card {
            title: title.to_owned(),
            width: inner.width(),
            drawn: false,
        });
        add(&mut child, self);
        let drawn = self.card.take().is_some_and(|card| card.drawn);
        if !drawn {
            return;
        }
        let rect = egui::Rect::from_min_max(
            outer.min,
            egui::pos2(outer.max.x, child.min_rect().max.y + CARD_MARGIN.y),
        );
        let visuals = ui.visuals();
        ui.painter().set(
            background,
            egui::epaint::RectShape::new(
                rect,
                8.0,
                card_fill(visuals),
                visuals.widgets.noninteractive.bg_stroke,
                egui::StrokeKind::Inside,
            ),
        );
        ui.advance_cursor_after_rect(rect);
        ui.add_space(CARD_GAP);
    }

    /// Draws the card's title before its first row, or a line between rows after that.
    fn before_row(&mut self, ui: &mut egui::Ui) {
        self.shown += 1;
        if self.compact {
            return;
        }
        let page = self.page.clone();
        let searching = self.searching();
        let Some(card) = &mut self.card else {
            return;
        };
        if card.drawn {
            let y = ui.cursor().min.y;
            let rect = ui.max_rect();
            let stroke = egui::Stroke::new(1.0_f32, ui.visuals().widgets.noninteractive.bg_stroke.color.gamma_multiply(0.6));
            ui.painter().hline(rect.x_range(), y, stroke);
            return;
        }
        card.drawn = true;
        let title = if searching && !page.is_empty() {
            format!("{page}  \u{203a}  {}", card.title)
        } else {
            card.title.clone()
        };
        ui.label(RichText::new(title).strong().size(14.5).color(ui.visuals().strong_text_color()));
        ui.add_space(2.0);
    }

    /// A setting: `name` and its `help` on the left, the control `add` draws on the right.
    /// `add` returns whether the setting changed. Returns the same.
    pub(super) fn row(
        &mut self,
        ui: &mut egui::Ui,
        name: &str,
        help: &str,
        add: impl FnOnce(&mut egui::Ui) -> bool,
    ) -> bool {
        if !self.matches(&[name, help]) {
            return false;
        }
        self.before_row(ui);
        let changed = if self.compact {
            compact_row(ui, name, help, add)
        } else {
            let width = self.card.as_ref().map_or_else(|| ui.available_width(), |card| card.width);
            full_row(ui, width, name, help, add)
        };
        self.dirty |= changed;
        changed
    }

    /// An on/off setting drawn as a switch. Returns whether it changed.
    pub(super) fn toggle(&mut self, ui: &mut egui::Ui, name: &str, help: &str, value: &mut bool) -> bool {
        self.row(ui, name, help, |ui| toggle(ui, value).changed())
    }

    /// Anything else that belongs in the card, across its whole width, found by searching
    /// for `words`. Use `dirty` on the form when it changes a setting.
    pub(super) fn block(&mut self, ui: &mut egui::Ui, words: &str, add: impl FnOnce(&mut egui::Ui)) {
        if !self.matches(&[words]) {
            return;
        }
        self.before_row(ui);
        ui.add_space(ROW_PADDING);
        add(ui);
        ui.add_space(ROW_PADDING);
    }

    /// Muted text explaining the card, across its whole width.
    pub(super) fn note(&mut self, ui: &mut egui::Ui, text: &str) {
        self.block(ui, text, |ui| {
            ui.add(egui::Label::new(RichText::new(text).color(muted(ui))).wrap());
        });
    }
}

/// A row `width` wide. The width comes from the card and not from the space left in `ui`,
/// which grows when an earlier row's control overflows and would make each row wider than
/// the last.
fn full_row(
    ui: &mut egui::Ui,
    width: f32,
    name: &str,
    help: &str,
    add: impl FnOnce(&mut egui::Ui) -> bool,
) -> bool {
    let gap = 16.0;
    let label_width = (width * 0.48).clamp(150.0, 340.0);
    let control_width = (width - label_width - gap).max(120.0);
    let mut changed = false;
    ui.add_space(ROW_PADDING);
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(
            egui::vec2(label_width, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_width(label_width);
                ui.add_space(3.0);
                ui.add(egui::Label::new(RichText::new(name).color(ui.visuals().strong_text_color())).wrap());
                if !help.is_empty() {
                    ui.add(egui::Label::new(RichText::new(help).size(12.5).color(muted(ui))).wrap());
                }
            },
        );
        ui.add_space(gap);
        ui.allocate_ui_with_layout(
            egui::vec2(control_width, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_max_width(control_width);
                ui.spacing_mut().slider_width = (control_width - 90.0).clamp(80.0, 260.0);
                changed = add(ui);
            },
        );
    });
    ui.add_space(ROW_PADDING);
    changed
}

fn compact_row(ui: &mut egui::Ui, name: &str, help: &str, add: impl FnOnce(&mut egui::Ui) -> bool) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        let label = ui.add_sized(
            [COMPACT_LABEL_WIDTH, ui.spacing().interact_size.y],
            egui::Label::new(name).truncate(),
        );
        if !help.is_empty() {
            label.on_hover_text(help);
        }
        changed = add(ui);
    });
    changed
}

/// A card's background: a little lighter than the window in a dark theme, darker in a
/// light one.
fn card_fill(visuals: &egui::Visuals) -> Color32 {
    visuals.window_fill.lerp_to_gamma(visuals.text_color(), 0.035)
}

/// The colour of explanations and other quiet text.
pub(super) fn muted(ui: &egui::Ui) -> Color32 {
    ui.visuals().weak_text_color()
}

/// An on/off switch. Clicking it, or pressing Space or Enter while it has focus, flips it.
pub(super) fn toggle(ui: &mut egui::Ui, on: &mut bool) -> egui::Response {
    let size = ui.spacing().interact_size.y * egui::vec2(1.9, 1.0);
    let (rect, mut response) = ui.allocate_exact_size(size, egui::Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, ui.is_enabled(), *on, ""));
    if ui.is_rect_visible(rect) {
        let t = ui.ctx().animate_bool_responsive(response.id, *on);
        let visuals = ui.style().interact_selectable(&response, *on);
        let rect = rect.expand(visuals.expansion);
        let radius = 0.5 * rect.height();
        let fill = if *on {
            ui.visuals().selection.bg_fill
        } else {
            visuals.bg_fill
        };
        ui.painter()
            .rect(rect, radius, fill, visuals.bg_stroke, egui::StrokeKind::Inside);
        let x = egui::lerp((rect.left() + radius)..=(rect.right() - radius), t);
        let knob = if *on { Color32::WHITE } else { visuals.fg_stroke.color };
        ui.painter()
            .circle_filled(egui::pos2(x, rect.center().y), 0.72 * radius, knob);
    }
    response
}

/// A menu button that asks `question` before going ahead, so a stray click changes
/// nothing. Returns whether `confirm` was clicked.
pub(super) fn confirm_button(ui: &mut egui::Ui, text: &str, question: &str, confirm: &str) -> bool {
    let mut confirmed = false;
    ui.menu_button(text, |ui| {
        ui.set_max_width(260.0);
        ui.label(question);
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if ui.button(confirm).clicked() {
                confirmed = true;
                ui.close_menu();
            }
            if ui.button("Cancel").clicked() {
                ui.close_menu();
            }
        });
    });
    confirmed
}

/// The keys of a shortcut label such as `Ctrl+Shift++`: its modifiers, then its key,
/// which may itself be `+`.
fn chord_keys(chord: &str) -> Vec<&str> {
    let mut keys = Vec::new();
    let mut rest = chord;
    while let Some(modifier) = ["Ctrl+", "Shift+", "Alt+"]
        .into_iter()
        .find(|modifier| rest.starts_with(modifier) && rest.len() > modifier.len())
    {
        keys.push(&modifier[..modifier.len() - 1]);
        rest = &rest[modifier.len()..];
    }
    keys.push(rest);
    keys
}

/// A keyboard shortcut drawn as key caps, such as Ctrl + Shift + S.
pub(super) fn key_caps(ui: &mut egui::Ui, chord: &str) {
    if chord.is_empty() {
        ui.label(RichText::new("Not bound").color(muted(ui)));
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        let fill = ui.visuals().extreme_bg_color;
        let stroke = ui.visuals().widgets.noninteractive.bg_stroke;
        for (index, key) in chord_keys(chord).into_iter().enumerate() {
            if index > 0 {
                ui.label(RichText::new("+").color(muted(ui)));
            }
            egui::Frame::new()
                .fill(fill)
                .stroke(stroke)
                .corner_radius(4.0)
                .inner_margin(egui::Margin::symmetric(6, 1))
                .show(ui, |ui| {
                    ui.label(RichText::new(key).monospace());
                });
        }
    });
}
