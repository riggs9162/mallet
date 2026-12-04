//! The building blocks the Face Edit Sheet is laid out with, in the look of the Options
//! window: titled cards, rows of a muted label and its controls, segmented buttons and
//! quiet hints.

use eframe::egui::{self, Color32, RichText};

/// The space around a card's contents, in points.
const CARD_MARGIN: i8 = 8;
/// How round a card's corners are, in points.
const CARD_ROUNDING: f32 = 6.0;
/// The narrowest a button of a segmented control is, so a single digit is easy to hit.
const SEGMENT_WIDTH: f32 = 26.0;
/// The width of the label column of a card's rows, in points.
pub(super) const LABEL_WIDTH: f32 = 84.0;

/// A card's background: a little lighter than the window in a dark theme, darker in a
/// light one, as the Options window's cards are.
fn card_fill(visuals: &egui::Visuals) -> Color32 {
    visuals.window_fill.lerp_to_gamma(visuals.text_color(), 0.035)
}

/// The colour of labels, explanations and other quiet text: the text colour softened
/// towards the background, but not as far as egui's weak text, so it stays easy to read.
pub(super) fn muted(ui: &egui::Ui) -> Color32 {
    let visuals = ui.visuals();
    visuals.text_color().lerp_to_gamma(visuals.window_fill, 0.35)
}

/// A card as wide as the space it is in, titled `title` with an icon, holding what `add`
/// draws. Returns what `add` returns.
pub(super) fn card<R>(ui: &mut egui::Ui, glyph: &str, title: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let visuals = ui.visuals().clone();
    egui::Frame::new()
        .fill(card_fill(&visuals))
        .stroke(visuals.widgets.noninteractive.bg_stroke)
        .corner_radius(CARD_ROUNDING)
        .inner_margin(egui::Margin::same(CARD_MARGIN))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(glyph).color(muted(ui)));
                ui.label(RichText::new(title).strong());
            });
            ui.add_space(2.0);
            add(ui)
        })
        .inner
}

/// A row of a card: a muted label in the label column, then what `add` draws.
pub(super) fn row<R>(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(LABEL_WIDTH, ui.spacing().interact_size.y), egui::Sense::hover());
        ui.painter().text(
            rect.left_center(),
            egui::Align2::LEFT_CENTER,
            label,
            egui::TextStyle::Body.resolve(ui.style()),
            muted(ui),
        );
        add(ui)
    })
    .inner
}

/// Buttons joined into one control, one of which is chosen: each option is a value, its
/// text and its hover text. Returns the option clicked, even when it was already chosen.
pub(super) fn segmented<T: PartialEq + Copy>(
    ui: &mut egui::Ui,
    chosen: Option<T>,
    options: &[(T, &str, &str)],
) -> Option<T> {
    let mut clicked = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 1.0;
        for (value, text, hint) in options {
            let button = egui::Button::new(*text)
                .selected(chosen == Some(*value))
                .corner_radius(3.0)
                .min_size(egui::vec2(SEGMENT_WIDTH, 0.0));
            if ui.add(button).on_hover_text(*hint).clicked() {
                clicked = Some(*value);
            }
        }
    });
    clicked
}

/// A quiet line of explanation, a little smaller than the text around it, that wraps to
/// the card's width.
pub(super) fn hint(ui: &mut egui::Ui, text: &str) {
    let color = muted(ui);
    let size = egui::TextStyle::Body.resolve(ui.style()).size * 0.88;
    ui.add(egui::Label::new(RichText::new(text).size(size).color(color)).wrap());
}

/// A card whose title folds it open and shut, closed at first.
pub(super) fn folding_card(ui: &mut egui::Ui, glyph: &str, title: &str, add: impl FnOnce(&mut egui::Ui)) {
    let visuals = ui.visuals().clone();
    egui::Frame::new()
        .fill(card_fill(&visuals))
        .stroke(visuals.widgets.noninteractive.bg_stroke)
        .corner_radius(CARD_ROUNDING)
        .inner_margin(egui::Margin::same(CARD_MARGIN))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::CollapsingHeader::new(RichText::new(format!("{glyph}  {title}")).strong())
                .id_salt(("folding_card", title))
                .default_open(false)
                .show(ui, add);
        });
}

/// A button with an icon before its text and a hover text.
pub(super) fn icon_button(ui: &mut egui::Ui, glyph: &str, text: &str, hint: &str) -> bool {
    ui.button(format!("{glyph} {text}")).on_hover_text(hint).clicked()
}
