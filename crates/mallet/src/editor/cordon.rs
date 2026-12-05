//! Hammer's cordons: boxes kept in the map that limit a compile to what reaches inside
//! them. A map may hold several, each with a name and its own switch, under one switch
//! for all of them. The Cordon tool edits the picked one in the 2D views with the same
//! handles the selection has, Map > Cordon switches them all on and off, and the Cordons
//! window lists them. Every change is an edit, so it can be undone and marks the map as
//! changed.

use glam::DVec2;
use mallet_vmf::cordon::{self, Change, Cordon, Cordons};
use mallet_vmf::geometry::Bounds;

use super::{Editor, Tool};
use crate::scene::CordonOutline;
use crate::view2d::Axis2D;

impl Editor {
    /// The open map's cordons.
    pub fn cordons(&self) -> Cordons {
        self.document
            .as_ref()
            .map(|document| cordon::cordons(&document.vmf))
            .unwrap_or_default()
    }

    /// The cordon the Cordon tool edits and its place in the list: the one that was
    /// picked, or the last when the list has become shorter than that. `None` when the
    /// map has no cordon.
    pub fn picked_cordon(&self) -> Option<(usize, Cordon)> {
        let mut list = self.cordons().list;
        let index = self.cordon_picked.min(list.len().checked_sub(1)?);
        Some((index, list.swap_remove(index)))
    }

    /// Makes the cordon at `index` the one the Cordon tool edits.
    pub fn pick_cordon(&mut self, index: usize) -> Result<(), String> {
        if index >= self.cordons().list.len() {
            return Err(format!("the map has no cordon {index}"));
        }
        self.cordon_picked = index;
        self.cordon_preview = None;
        Ok(())
    }

    /// Picks the cordon whose box a point of a 2D view is inside, when that is not the
    /// picked one already: the smallest, so a cordon inside another can be reached.
    /// Returns whether another cordon was picked.
    pub fn pick_cordon_at(&mut self, axis: Axis2D, point: DVec2) -> bool {
        let [horizontal, vertical, _] = axis.axes();
        let picked = self.picked_cordon().map(|(index, _)| index);
        let holds = |bounds: &Bounds| {
            (bounds.min[horizontal]..=bounds.max[horizontal]).contains(&point.x)
                && (bounds.min[vertical]..=bounds.max[vertical]).contains(&point.y)
        };
        let area = |bounds: &Bounds| bounds.size()[horizontal] * bounds.size()[vertical];
        let found = self
            .cordons()
            .list
            .iter()
            .enumerate()
            .filter(|(index, cordon)| Some(*index) != picked && holds(&cordon.bounds))
            .min_by(|a, b| area(&a.1.bounds).total_cmp(&area(&b.1.bounds)))
            .map(|(index, _)| index);
        match found {
            Some(index) => {
                self.cordon_picked = index;
                self.cordon_preview = None;
                true
            }
            None => false,
        }
    }

    /// The box the Cordon tool's handles sit on: the one a drag is making, or the picked
    /// cordon's.
    pub fn cordon_box(&self) -> Option<Bounds> {
        self.cordon_preview
            .or_else(|| self.picked_cordon().map(|(_, cordon)| cordon.bounds))
    }

    /// The cordon boxes as the views draw them. While the Cordon tool is active that is
    /// every box, with the picked one marked and following a drag. Otherwise it is the
    /// boxes in effect, and none while cordons are switched off.
    pub fn shown_cordons(&self) -> Vec<CordonOutline> {
        let set = self.cordons();
        let editing = self.tool == Tool::Cordon;
        if !editing && !set.enabled {
            return Vec::new();
        }
        let picked = self.picked_cordon().map(|(index, _)| index);
        let preview = editing.then_some(self.cordon_preview).flatten();
        let mut shown = Vec::new();
        for (index, cordon) in set.list.iter().enumerate() {
            if !editing && !cordon.active {
                continue;
            }
            let active = set.enabled && cordon.active;
            let is_picked = editing && picked == Some(index);
            shown.push(CordonOutline {
                bounds: preview.filter(|_| is_picked).unwrap_or(cordon.bounds),
                active,
                picked: is_picked,
            });
            shown.extend(cordon.extra.iter().map(|bounds| CordonOutline {
                bounds: *bounds,
                active,
                picked: false,
            }));
        }
        if let (true, Some(bounds)) = (set.list.is_empty(), preview) {
            shown.push(CordonOutline {
                bounds,
                active: true,
                picked: true,
            });
        }
        shown
    }

    /// Whether a cordon is in effect, so compiles and the views take only part of the map.
    pub fn cordoned(&self) -> bool {
        self.document.as_ref().is_some_and(|document| document.cordoned())
    }

    /// Makes several changes to the map's cordons as one undo step.
    pub fn change_cordons(&mut self, changes: &[Change]) -> Result<(), String> {
        for change in changes {
            if let Change::Add(cordon) | Change::Set(_, cordon) = change {
                check_box(&cordon.bounds)?;
            }
        }
        let document = self.document.as_ref().ok_or("no map is open")?;
        let edit = cordon::change(&document.vmf, changes).ok_or("the map has no such cordon")?;
        self.apply_edit(&edit)
    }

    /// Gives the cordon at `index` this name, box and switch, as one undo step.
    pub fn set_cordon(&mut self, index: usize, cordon: Cordon) -> Result<(), String> {
        self.change_cordons(&[Change::Set(index, cordon)])
    }

    /// Adds a cordon and picks it. Without a box it gets the selection's, or Hammer's
    /// 2048 unit cube around the origin. Without a name it gets Hammer's for the first
    /// cordon and a numbered one after that. A map's first cordon also switches cordons
    /// on, so adding one is enough to use it. Returns the cordon's place in the list.
    pub fn add_cordon(&mut self, name: Option<String>, bounds: Option<Bounds>) -> Result<usize, String> {
        let index = self.cordons().list.len();
        let added = Cordon {
            name: name.unwrap_or_else(|| numbered_name(index)),
            bounds: bounds
                .or_else(|| self.selection_block())
                .unwrap_or(Cordon::default().bounds),
            ..Cordon::default()
        };
        let mut changes = vec![Change::Add(added)];
        if index == 0 {
            changes.push(Change::Enable(true));
        }
        self.change_cordons(&changes)?;
        self.cordon_picked = index;
        self.cordon_preview = None;
        Ok(index)
    }

    /// Removes the cordon at `index`. The cordon after it in the list, or the new last
    /// one, becomes the picked one when the picked one is removed.
    pub fn remove_cordon(&mut self, index: usize) -> Result<(), String> {
        let picked = self.picked_cordon().map_or(0, |(picked, _)| picked);
        self.change_cordons(&[Change::Remove(index)])?;
        self.cordon_picked = if index < picked { picked - 1 } else { picked };
        self.cordon_preview = None;
        Ok(())
    }

    /// Switches all cordons on or off. Switching them on in a map without a cordon adds
    /// Hammer's first one, and in a map whose cordons are all switched off switches the
    /// picked one on, so that turning cordons on always limits the compile.
    pub fn set_cordons_enabled(&mut self, enabled: bool) -> Result<(), String> {
        let set = self.cordons();
        let mut changes = Vec::new();
        if enabled && set.list.is_empty() {
            changes.push(Change::Add(Cordon::default()));
        } else if enabled && !set.list.iter().any(|cordon| cordon.active) {
            if let Some((index, cordon)) = self.picked_cordon() {
                changes.push(Change::Set(index, Cordon { active: true, ..cordon }));
            }
        }
        changes.push(Change::Enable(enabled));
        self.change_cordons(&changes)
    }

    /// Hammer's Toggle Cordon State: switches all cordons on or off.
    pub fn toggle_cordon(&mut self) -> Result<(), String> {
        let enabled = !self.cordons().enabled;
        self.set_cordons_enabled(enabled)?;
        self.message = if enabled {
            "Cordons on: compiles take only what reaches inside a cordon that is switched on".to_owned()
        } else {
            "Cordons off: compiles take the whole map".to_owned()
        };
        Ok(())
    }

    /// The box a Cordon tool drag between two snapped 2D corners describes. Its depth
    /// along the view's axis comes from the picked cordon, then from the selection, then
    /// from Hammer's first cordon. `None` when it has no area.
    pub fn cordon_from_drag(&self, axis: Axis2D, a: DVec2, b: DVec2) -> Option<Bounds> {
        let [horizontal, vertical, _] = axis.axes();
        let depth = self
            .picked_cordon()
            .map(|(_, cordon)| cordon.bounds)
            .or_else(|| self.selection_block())
            .unwrap_or(Cordon::default().bounds);
        let mut bounds = depth;
        bounds.min[horizontal] = a.x.min(b.x);
        bounds.max[horizontal] = a.x.max(b.x);
        bounds.min[vertical] = a.y.min(b.y);
        bounds.max[vertical] = a.y.max(b.y);
        (bounds.size().min_element() > 0.0).then_some(bounds)
    }

    /// Ends a Cordon tool drag: the box it made becomes the picked cordon's, or the
    /// map's first cordon when it has none.
    pub fn commit_cordon_preview(&mut self) -> Result<(), String> {
        let Some(bounds) = self.cordon_preview.take() else {
            return Ok(());
        };
        let enabled = match self.picked_cordon() {
            Some((_, cordon)) if cordon.bounds == bounds => return Ok(()),
            Some((index, cordon)) => {
                let on = self.cordons().enabled && cordon.active;
                self.set_cordon(index, Cordon { bounds, ..cordon })?;
                on
            }
            None => {
                self.add_cordon(None, Some(bounds))?;
                true
            }
        };
        let size = bounds.size();
        self.message = format!(
            "Cordon {} x {} x {}{}",
            size.x,
            size.y,
            size.z,
            if enabled { "" } else { " (switched off)" }
        );
        Ok(())
    }
}

/// The name a cordon added at `index` of the list gets: Hammer's for the first, and a
/// numbered one after that so the list can tell them apart.
fn numbered_name(index: usize) -> String {
    if index == 0 {
        cordon::DEFAULT_NAME.to_owned()
    } else {
        format!("{} {}", cordon::DEFAULT_NAME, index + 1)
    }
}

fn check_box(bounds: &Bounds) -> Result<(), String> {
    if !(bounds.min.is_finite() && bounds.max.is_finite()) {
        return Err("the cordon's corners must be finite numbers".to_owned());
    }
    if (bounds.max - bounds.min).abs().min_element() <= 0.0 {
        return Err("the cordon needs a size larger than zero along every axis".to_owned());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use glam::DVec3;

    use mallet_vmf::edit::Edit;

    use super::*;
    use crate::editor::SelectMode;
    use crate::scene::Owner;

    fn cube(min: f64, max: f64) -> Bounds {
        Bounds {
            min: DVec3::splat(min),
            max: DVec3::splat(max),
        }
    }

    #[test]
    fn toggling_makes_a_default_cordon_and_undoes() {
        let mut editor = Editor::default();
        editor.new_map();
        assert!(editor.cordons().list.is_empty());
        assert!(editor.shown_cordons().is_empty());
        editor.toggle_cordon().unwrap();
        assert_eq!(
            editor.cordons(),
            Cordons {
                enabled: true,
                list: vec![Cordon::default()]
            }
        );
        assert!(editor.cordoned());
        editor.toggle_cordon().unwrap();
        assert!(editor.shown_cordons().is_empty());
        assert!(!editor.cordoned());
        editor.set_tool(Tool::Cordon);
        assert_eq!(
            editor.shown_cordons(),
            [CordonOutline {
                bounds: Cordon::default().bounds,
                active: false,
                picked: true
            }]
        );
        editor.step_history(false).unwrap();
        editor.step_history(false).unwrap();
        assert!(editor.cordons().list.is_empty());
    }

    #[test]
    fn switching_cordons_on_always_leaves_one_in_effect() {
        let mut editor = Editor::default();
        editor.new_map();
        editor.add_cordon(None, Some(cube(-64.0, 64.0))).unwrap();
        editor.add_cordon(None, Some(cube(256.0, 512.0))).unwrap();
        let names: Vec<String> = editor.cordons().list.into_iter().map(|cordon| cordon.name).collect();
        assert_eq!(names, ["cordon", "cordon 2"]);
        for index in 0..2 {
            let cordon = editor.cordons().list[index].clone();
            editor.set_cordon(index, Cordon { active: false, ..cordon }).unwrap();
        }
        assert!(editor.cordons().enabled && !editor.cordoned());
        editor.toggle_cordon().unwrap();
        editor.toggle_cordon().unwrap();
        let active: Vec<bool> = editor.cordons().list.iter().map(|cordon| cordon.active).collect();
        assert_eq!(active, [false, true]);
        assert!(editor.cordoned());
    }

    #[test]
    fn the_picked_cordon_follows_removals_and_clicks() {
        let mut editor = Editor::default();
        editor.new_map();
        editor.add_cordon(None, Some(cube(-64.0, 64.0))).unwrap();
        editor.add_cordon(None, Some(cube(256.0, 512.0))).unwrap();
        editor.add_cordon(None, Some(cube(-16.0, 16.0))).unwrap();
        assert_eq!(editor.picked_cordon().map(|(index, _)| index), Some(2));
        editor.pick_cordon(1).unwrap();
        assert!(editor.pick_cordon(3).is_err());
        assert!(editor.pick_cordon_at(Axis2D::Top, DVec2::ZERO));
        assert_eq!(editor.picked_cordon().map(|(index, _)| index), Some(2));
        assert!(!editor.pick_cordon_at(Axis2D::Top, DVec2::splat(2000.0)));
        editor.remove_cordon(0).unwrap();
        assert_eq!(editor.picked_cordon().map(|(_, cordon)| cordon.bounds), Some(cube(-16.0, 16.0)));
        editor.remove_cordon(1).unwrap();
        assert_eq!(editor.picked_cordon().map(|(_, cordon)| cordon.bounds), Some(cube(256.0, 512.0)));
        editor.step_history(false).unwrap();
        editor.step_history(false).unwrap();
        assert_eq!(editor.cordons().list.len(), 3);
        editor.remove_cordon(0).unwrap();
        editor.remove_cordon(0).unwrap();
        editor.remove_cordon(0).unwrap();
        assert_eq!(editor.picked_cordon(), None);
        assert!(editor.remove_cordon(0).is_err());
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
        editor.selection.clear();
        editor.add_cordon(None, Some(cube(-64.0, 64.0))).unwrap();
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

        editor.add_cordon(None, Some(cube(480.0, 560.0))).unwrap();
        assert!(drawn(&editor).contains(&outside) && !drawn(&editor).contains(&far));
        let second = editor.cordons().list[1].clone();
        editor.set_cordon(1, Cordon { active: false, ..second }).unwrap();
        assert!(!drawn(&editor).contains(&outside));

        editor.toggle_cordon().unwrap();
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
        editor.add_cordon(None, Some(cube(-64.0, 64.0))).unwrap();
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
        assert_eq!(editor.cordon_box(), Some(drawn));
        assert_eq!(editor.shown_cordons().len(), 1);
        editor.commit_cordon_preview().unwrap();
        assert_eq!(
            editor.cordons(),
            Cordons {
                enabled: true,
                list: vec![Cordon {
                    bounds: drawn,
                    ..Cordon::default()
                }]
            }
        );
        assert!(editor.cordon_preview.is_none());
        editor.add_cordon(None, Some(cube(2048.0, 2304.0))).unwrap();
        editor.cordon_preview = Some(cube(2048.0, 2560.0));
        editor.commit_cordon_preview().unwrap();
        let list = editor.cordons().list;
        assert_eq!((list[0].bounds, list[1].bounds), (drawn, cube(2048.0, 2560.0)));
    }
}
