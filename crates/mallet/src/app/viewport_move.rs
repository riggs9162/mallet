//! Moving a viewport by dragging its label onto another viewport.
//!
//! Dropped on the middle of a viewport, the two change places. Dropped near an edge, the
//! dragged viewport is docked against that edge and the other one keeps the rest of its
//! room. While the label is dragged, the place it would take is tinted.

use eframe::egui::{self, Color32, Id, LayerId, Order, Pos2, Rect, Stroke, StrokeKind};

use crate::editor::{Edge, SLOTS};

/// How far from an edge of a viewport, as a share of its size, a drop docks against that
/// edge rather than swapping the two viewports.
const EDGE_SHARE: f32 = 0.25;
/// The tint over the place a dragged viewport would take.
const DROP_FILL: Color32 = Color32::from_rgba_premultiplied(36, 60, 88, 110);
const DROP_STROKE: Color32 = Color32::from_rgb(90, 150, 220);

/// Where a dragged viewport would go if it were dropped now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Drop {
    /// Change places with this viewport.
    Swap(usize),
    /// Dock against an edge of this viewport.
    Dock(usize, Edge),
}

/// What dropping the viewport `slot` at `pointer` does, given where the viewports lie.
/// Nothing when the pointer is over the dragged viewport itself or over none.
pub(super) fn drop_at(rects: &[Option<Rect>; SLOTS], slot: usize, pointer: Pos2) -> Option<Drop> {
    let (target, rect) = rects
        .iter()
        .enumerate()
        .find_map(|(target, rect)| rect.filter(|rect| rect.contains(pointer)).map(|rect| (target, rect)))?;
    if target == slot || rect.width() <= 0.0 || rect.height() <= 0.0 {
        return None;
    }
    let across = (pointer.x - rect.min.x) / rect.width();
    let down = (pointer.y - rect.min.y) / rect.height();
    let nearest = [
        (across, Edge::Left),
        (1.0 - across, Edge::Right),
        (down, Edge::Top),
        (1.0 - down, Edge::Bottom),
    ]
    .into_iter()
    .min_by(|a, b| a.0.total_cmp(&b.0))?;
    Some(if nearest.0 < EDGE_SHARE {
        Drop::Dock(target, nearest.1)
    } else {
        Drop::Swap(target)
    })
}

/// Tints the place `drop` would give the dragged viewport and names the move beside the
/// pointer.
pub(super) fn draw_drop(ctx: &egui::Context, rects: &[Option<Rect>; SLOTS], drop: Drop, pointer: Pos2, label: &str) {
    let (place, hint) = match drop {
        Drop::Swap(target) => (rects[target], format!("Swap with {label}")),
        Drop::Dock(target, edge) => (rects[target].map(|rect| edge.half(rect)), format!("Move {label} here")),
    };
    let Some(place) = place else { return };
    let painter = ctx.layer_painter(LayerId::new(Order::Tooltip, Id::new("viewport_drop")));
    painter.rect_filled(place, 0.0, DROP_FILL);
    painter.rect_stroke(place.shrink(1.0), 0.0, Stroke::new(2.0_f32, DROP_STROKE), StrokeKind::Inside);
    let font = egui::FontId::proportional(13.0);
    let galley = painter.layout_no_wrap(hint, font, Color32::WHITE);
    let at = pointer + egui::vec2(14.0, 16.0);
    let back = Rect::from_min_size(at, galley.size()).expand2(egui::vec2(6.0, 3.0));
    painter.rect_filled(back, 3.0, Color32::from_black_alpha(200));
    painter.galley(at, galley, Color32::WHITE);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drop_swaps_in_the_middle_and_docks_near_an_edge() {
        let rects = [
            Some(Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(400.0, 400.0))),
            Some(Rect::from_min_max(Pos2::new(404.0, 0.0), Pos2::new(804.0, 400.0))),
            None,
            None,
        ];
        assert_eq!(drop_at(&rects, 0, Pos2::new(600.0, 200.0)), Some(Drop::Swap(1)));
        assert_eq!(drop_at(&rects, 0, Pos2::new(420.0, 200.0)), Some(Drop::Dock(1, Edge::Left)));
        assert_eq!(drop_at(&rects, 0, Pos2::new(600.0, 390.0)), Some(Drop::Dock(1, Edge::Bottom)));
        assert_eq!(drop_at(&rects, 0, Pos2::new(200.0, 200.0)), None);
        assert_eq!(drop_at(&rects, 0, Pos2::new(402.0, 200.0)), None);
    }
}
