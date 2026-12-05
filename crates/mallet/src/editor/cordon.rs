//! Hammer's cordon: a box kept in the map that limits a compile to what reaches inside
//! it. The Cordon tool edits the box in the 2D views with the same handles the selection
//! has, and Map > Cordon switches it on and off. Changing either is an edit, so it can be
//! undone and marks the map as changed.

use glam::DVec2;
use mallet_vmf::cordon::{self, Cordon};
use mallet_vmf::geometry::Bounds;

use super::{Editor, Tool};
use crate::view2d::Axis2D;

impl Editor {
    /// The open map's cordon, when it has one.
    pub fn cordon(&self) -> Option<Cordon> {
        self.document.as_ref().and_then(|document| cordon::cordon(&document.vmf))
    }

    /// The cordon as the views draw it: the box a Cordon tool drag is making, or the
    /// map's. `None` when the map has none, or it is switched off and not being edited.
    pub fn shown_cordon(&self) -> Option<Cordon> {
        let saved = self.cordon();
        let editing = self.tool == Tool::Cordon;
        let shown = match (editing.then_some(self.cordon_preview).flatten(), saved) {
            (Some(bounds), saved) => Cordon {
                bounds,
                active: saved.is_none_or(|saved| saved.active),
            },
            (None, Some(saved)) => saved,
            (None, None) => return None,
        };
        (editing || shown.active).then_some(shown)
    }

    /// Makes `cordon` the map's cordon, as one undo step.
    pub fn set_cordon(&mut self, cordon: Cordon) -> Result<(), String> {
        if cordon.bounds.size().min_element() <= 0.0 {
            return Err("the cordon needs a size larger than zero along every axis".to_owned());
        }
        if !(cordon.bounds.min.is_finite() && cordon.bounds.max.is_finite()) {
            return Err("the cordon's corners must be finite numbers".to_owned());
        }
        let document = self.document.as_ref().ok_or("no map is open")?;
        let edit = cordon::set_cordon(&document.vmf, &cordon);
        self.apply_edit(&edit)
    }

    /// Hammer's Toggle Cordon State: switches the cordon on or off. A map without a
    /// cordon gets Hammer's first one, a 2048 unit cube around the origin.
    pub fn toggle_cordon(&mut self) -> Result<(), String> {
        let current = self.cordon().unwrap_or_default();
        let active = !current.active;
        self.set_cordon(Cordon { active, ..current })?;
        self.message = if active {
            "Cordon on: compiles take only what reaches inside the box".to_owned()
        } else {
            "Cordon off: compiles take the whole map".to_owned()
        };
        Ok(())
    }

    /// The box a Cordon tool drag between two snapped 2D corners describes. Its depth
    /// along the view's axis comes from the cordon the map has, then from the selection,
    /// then from Hammer's first cordon. `None` when it has no area.
    pub fn cordon_from_drag(&self, axis: Axis2D, a: DVec2, b: DVec2) -> Option<Bounds> {
        let [horizontal, vertical, _] = axis.axes();
        let depth = self
            .cordon()
            .map(|cordon| cordon.bounds)
            .or_else(|| self.selection_block())
            .unwrap_or(Cordon::default().bounds);
        let mut bounds = depth;
        bounds.min[horizontal] = a.x.min(b.x);
        bounds.max[horizontal] = a.x.max(b.x);
        bounds.min[vertical] = a.y.min(b.y);
        bounds.max[vertical] = a.y.max(b.y);
        (bounds.size().min_element() > 0.0).then_some(bounds)
    }

    /// Ends a Cordon tool drag: the box it made becomes the map's cordon. A map's first
    /// cordon is switched on, so drawing one is enough to use it.
    pub fn commit_cordon_preview(&mut self) -> Result<(), String> {
        let Some(bounds) = self.cordon_preview.take() else {
            return Ok(());
        };
        let saved = self.cordon();
        if saved.is_some_and(|saved| saved.bounds == bounds) {
            return Ok(());
        }
        let active = saved.is_none_or(|saved| saved.active);
        self.set_cordon(Cordon { bounds, active })?;
        let size = bounds.size();
        self.message = format!(
            "Cordon {} x {} x {}{}",
            size.x,
            size.y,
            size.z,
            if active { "" } else { " (switched off)" }
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use glam::DVec3;

    use mallet_vmf::edit::Edit;

    use super::*;
    use crate::editor::SelectMode;
    use crate::scene::Owner;

    #[test]
    fn toggling_makes_a_default_cordon_and_undoes() {
        let mut editor = Editor::default();
        editor.new_map();
        assert_eq!(editor.cordon(), None);
        assert_eq!(editor.shown_cordon(), None);
        editor.toggle_cordon().unwrap();
        assert_eq!(
            editor.cordon(),
            Some(Cordon {
                active: true,
                ..Cordon::default()
            })
        );
        editor.toggle_cordon().unwrap();
        assert_eq!(editor.shown_cordon(), None);
        editor.set_tool(Tool::Cordon);
        assert!(editor.shown_cordon().is_some_and(|cordon| !cordon.active));
        editor.step_history(false).unwrap();
        editor.step_history(false).unwrap();
        assert_eq!(editor.cordon(), None);
    }

    fn drawn(editor: &Editor) -> Vec<Owner> {
        let mut owners: Vec<Owner> = editor.scene.meshes.iter().filter_map(|mesh| mesh.owner).collect();
        owners.sort();
        owners.dedup();
        owners
    }

    #[test]
    fn an_active_cordon_hides_what_is_outside_it() {
        let mut editor = Editor::default();
        editor.new_map();
        let inside = Owner::Solid(editor.create_block(DVec3::splat(-16.0), DVec3::splat(16.0)).unwrap());
        let outside = Owner::Solid(editor.create_block(DVec3::splat(512.0), DVec3::splat(544.0)).unwrap());
        let near = Owner::Entity(editor.create_entity("info_target", DVec3::new(32.0, 0.0, 0.0), &[]).unwrap());
        let far = Owner::Entity(editor.create_entity("info_target", DVec3::new(900.0, 0.0, 0.0), &[]).unwrap());
        let everything = drawn(&editor);
        assert_eq!(everything.len(), 4);
        let cordon = Cordon {
            bounds: Bounds {
                min: DVec3::splat(-64.0),
                max: DVec3::splat(64.0),
            },
            active: true,
        };
        editor.set_cordon(cordon).unwrap();
        assert_eq!(drawn(&editor), {
            let mut shown = vec![inside, near];
            shown.sort();
            shown
        });
        assert_eq!((editor.scene.solid_count, editor.scene.entity_count), (2, 2));

        editor.select_picked([inside], SelectMode::Replace);
        editor.move_selection(DVec3::new(0.0, 0.0, 256.0)).unwrap();
        assert!(!drawn(&editor).contains(&inside));
        assert!(!editor.selection.contains(&inside));
        editor.step_history(false).unwrap();
        assert!(drawn(&editor).contains(&inside));
        assert!(editor.scene.meshes.iter().all(|mesh| !mesh.selected));

        editor.set_cordon(Cordon { active: false, ..cordon }).unwrap();
        assert_eq!(drawn(&editor), everything);
        editor.step_history(false).unwrap();
        assert!(!drawn(&editor).contains(&outside) && !drawn(&editor).contains(&far));
    }

    #[test]
    fn a_brush_entity_is_shown_or_hidden_whole() {
        let mut editor = Editor::default();
        editor.new_map();
        let first = editor.create_block(DVec3::splat(-16.0), DVec3::splat(16.0)).unwrap();
        let second = editor
            .create_block(DVec3::new(32.0, -16.0, -16.0), DVec3::new(48.0, 16.0, 16.0))
            .unwrap();
        editor.select_picked([Owner::Solid(first), Owner::Solid(second)], SelectMode::Replace);
        editor.tie_to_new_entity("func_detail").unwrap();
        editor
            .set_cordon(Cordon {
                bounds: Bounds {
                    min: DVec3::splat(-64.0),
                    max: DVec3::splat(64.0),
                },
                active: true,
            })
            .unwrap();
        let brushes = |editor: &Editor| editor.scene.meshes.iter().filter(|mesh| mesh.solid.is_some()).count();
        let away = |solid: u32, distance: f64| Edit::Translate {
            solids: vec![solid],
            offset: DVec3::new(0.0, 0.0, distance),
        };
        assert_eq!(brushes(&editor), 2);
        editor.apply_edit(&away(first, 512.0)).unwrap();
        assert_eq!(brushes(&editor), 2);
        editor.apply_edit(&away(second, 512.0)).unwrap();
        assert_eq!(brushes(&editor), 0);
        editor.apply_edit(&away(first, -512.0)).unwrap();
        assert_eq!(brushes(&editor), 2);
    }

    #[test]
    fn a_drag_keeps_the_depth_of_the_cordon_and_commits_once() {
        let mut editor = Editor::default();
        editor.new_map();
        editor.set_tool(Tool::Cordon);
        let drawn = editor
            .cordon_from_drag(Axis2D::Top, DVec2::new(0.0, 0.0), DVec2::new(256.0, 128.0))
            .unwrap();
        assert_eq!(drawn.min, DVec3::new(0.0, 0.0, -1024.0));
        assert_eq!(drawn.max, DVec3::new(256.0, 128.0, 1024.0));
        assert!(editor.cordon_from_drag(Axis2D::Top, DVec2::ZERO, DVec2::new(64.0, 0.0)).is_none());
        editor.cordon_preview = Some(drawn);
        assert_eq!(editor.shown_cordon().map(|cordon| cordon.bounds), Some(drawn));
        editor.commit_cordon_preview().unwrap();
        assert_eq!(
            editor.cordon(),
            Some(Cordon {
                bounds: drawn,
                active: true
            })
        );
        assert!(editor.cordon_preview.is_none());
    }
}
