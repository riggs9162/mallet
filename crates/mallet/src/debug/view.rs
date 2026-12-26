//! A view an overlay draws over, 3D or 2D alike.

use eframe::egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Stroke, Vec2};
use glam::DVec3;

use crate::render3d::CameraStyle;
use crate::view2d::View2D;
use crate::view3d::Camera3D;

/// How a view looks at the map.
#[derive(Clone, Copy)]
pub enum Kind<'a> {
    Camera(&'a Camera3D, CameraStyle),
    Flat(&'a View2D),
}

/// One viewport that was just drawn, to draw more over.
pub struct View<'a> {
    pub painter: &'a Painter,
    /// The viewport's place in the window.
    pub rect: Rect,
    /// Which viewport it is; the renderer keeps what it knows by this.
    pub slot: usize,
    pub kind: Kind<'a>,
}

impl View<'_> {
    /// Where a point of the map is in the window; `None` behind the camera. It can be
    /// outside [`Self::rect`], where the painter shows nothing.
    pub fn project(&self, point: DVec3) -> Option<Pos2> {
        match self.kind {
            Kind::Camera(camera, _) => camera.project(self.rect, point),
            Kind::Flat(view) => Some(view.to_screen(self.rect, view.axis.project(point))),
        }
    }

    /// Draws a straight line, cut where it passes behind the camera.
    pub fn line(&self, a: DVec3, b: DVec3, stroke: Stroke) {
        let ends = match self.kind {
            Kind::Camera(camera, _) => camera.project_segment(self.rect, a, b),
            Kind::Flat(_) => self.project(a).zip(self.project(b)).map(|(a, b)| [a, b]),
        };
        if let Some(ends) = ends {
            if self.rect.intersects(Rect::from_two_pos(ends[0], ends[1])) {
                self.painter.line_segment(ends, stroke);
            }
        }
    }

    /// Writes small text beside a point, with a shadow so it reads over any texture.
    pub fn label(&self, point: DVec3, text: &str, color: Color32) {
        let Some(at) = self.project(point).filter(|at| self.rect.contains(*at)) else {
            return;
        };
        let font = FontId::monospace(11.0);
        let shadow = Color32::from_black_alpha(200);
        self.painter
            .text(at + Vec2::splat(1.0), Align2::LEFT_TOP, text, font.clone(), shadow);
        self.painter.text(at, Align2::LEFT_TOP, text, font, color);
    }
}
