//! What the user has in the window, for agents that work in their own view: the tab the
//! window shows, what is selected there, and where its camera and 2D views look.
//!
//! These calls run before [`Editor::with_agent_view`] swaps the agent's state in, so the
//! editor's tab, selection, camera, views and tool are still the user's while they read.

use serde_json::{json, Value};

use super::{camera_json, layout_json, objects, optional_flag, optional_string, tool, tool_label, views_2d_json};
use crate::editor::Editor;
use crate::scene::Owner;

/// The `tools/list` entries of the tools this module adds.
pub fn definitions() -> Vec<Value> {
    vec![tool(
        "get_user_view",
        "Show what the user has in the Mallet window: the tab and map it shows, what is selected there \
         (objects and faces), the editing tool, grid, camera and 2D views, what each viewport slot shows \
         and which slots are on show (the user can close viewports). The ids belong to the window's \
         map, so same_tab says whether you work in that tab too; select with user_selection takes the \
         user's selection over, and screenshot with view user shows what they see.",
        json!({}),
        &[],
    )]
}

/// The `get_user_view` tool.
pub(super) fn get(editor: &mut Editor) -> Value {
    let mut selection = objects::selection_json(editor);
    if selection.get("ids_left_out").is_some() {
        selection["ids_left_out"] = json!(
            "Too many ids to list; select with user_selection to take them over, then page through them with list_entities or list_solids and selected_only."
        );
    }
    json!({
        "tab": editor.window_tab(),
        "map": editor.document.as_ref().map(|document| document.display_path()),
        "same_tab": same_tab(editor),
        "selection": selection,
        "faces": editor.face_selection,
        "tool": tool_label(editor.tool),
        "grid": editor.grid,
        "viewports": layout_json(editor),
        "viewports_on_show": (0..crate::editor::SLOTS).filter(|slot| editor.slot_rect(*slot).is_some()).collect::<Vec<_>>(),
        "camera": camera_json(editor),
        "views_2d": views_2d_json(editor),
        "properties_open": editor.properties_open,
    })
}

/// Whether the agent works in the tab the window shows. Without an own view it always
/// does.
fn same_tab(editor: &Editor) -> bool {
    !editor.config.agents.own_view || editor.agent_tab() == editor.window_tab()
}

/// The arguments of a `select` call with `user_selection` turned into the ids the user
/// has selected, added to any ids the call gives, so it then runs like any other
/// `select`. `None` when the call does not ask for the user's selection.
pub(super) fn select_args(editor: &Editor, args: &Value) -> Result<Option<Value>, String> {
    if optional_flag(args, "user_selection")? != Some(true) {
        return Ok(None);
    }
    if !same_tab(editor) {
        return Err(format!(
            "the user's selection is in tab {}, which shows {}, and you work in tab {}; switch_tab to {} first",
            editor.window_tab(),
            editor
                .document
                .as_ref()
                .map_or_else(|| "no map".to_owned(), |document| document.display_path()),
            editor.agent_tab(),
            editor.window_tab()
        ));
    }
    let mut resolved = args.clone();
    let Value::Object(fields) = &mut resolved else {
        return Err("the arguments must be an object".to_owned());
    };
    fields.remove("user_selection");
    for owner in &editor.selection {
        let (key, id) = match *owner {
            Owner::Solid(id) => ("solids", id),
            Owner::Entity(id) => ("entities", id),
        };
        match fields.entry(key).or_insert_with(|| json!([])) {
            Value::Array(ids) => ids.push(json!(id)),
            _ => return Err(format!("\"{key}\" must be a list of ids")),
        }
    }
    Ok(Some(resolved))
}

/// Whether a `screenshot` call asks for the user's view rather than the agent's.
pub(super) fn of_user(args: &Value) -> Result<bool, String> {
    match optional_string(args, "view")? {
        None | Some("own") => Ok(false),
        Some("user") => Ok(true),
        Some(other) => Err(format!("\"view\" must be own or user, not \"{other}\"")),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use glam::DVec3;
    use serde_json::json;

    use super::super::{batch, call, run};
    use super::super::test_game::{error_of, json_of};
    use crate::editor::{Editor, SelectMode};
    use crate::scene::Owner;

    fn editor_with_blocks() -> (Editor, u32, u32) {
        let mut editor = Editor::default();
        editor.config.agents.own_view = true;
        editor.new_map();
        let first = editor.create_block(DVec3::splat(-64.0), DVec3::splat(0.0)).unwrap();
        let second = editor.create_block(DVec3::splat(64.0), DVec3::splat(128.0)).unwrap();
        editor.clear_selection();
        (editor, first, second)
    }

    #[test]
    fn the_agent_reads_the_user_selection_apart_from_its_own() {
        let (mut editor, first, second) = editor_with_blocks();
        editor.select([Owner::Solid(first)], SelectMode::Replace);
        run(&mut editor, "select", &json!({ "solids": [second] }));
        let user = json_of(&run(&mut editor, "get_user_view", &json!({})));
        assert_eq!(user["selection"]["solids"], json!([first]));
        assert_eq!(user["same_tab"], json!(true));
        let own = json_of(&run(&mut editor, "get_selection", &json!({})));
        assert_eq!(own["solids"], json!([second]));
    }

    #[test]
    fn the_agent_takes_the_user_selection_over() {
        let (mut editor, first, second) = editor_with_blocks();
        editor.select([Owner::Solid(first)], SelectMode::Replace);
        let taken = json_of(&run(
            &mut editor,
            "select",
            &json!({ "user_selection": true, "solids": [second] }),
        ));
        assert_eq!(taken["solids"], json!([first, second]));
        assert_eq!(
            editor.selection,
            [Owner::Solid(first)].into(),
            "the window keeps its own selection"
        );
    }

    #[test]
    fn the_user_selection_needs_the_window_tab() {
        let (mut editor, first, _) = editor_with_blocks();
        editor.select([Owner::Solid(first)], SelectMode::Replace);
        editor.agent_new_tab();
        let user = json_of(&run(&mut editor, "get_user_view", &json!({})));
        assert_eq!(user["same_tab"], json!(false));
        assert_eq!(user["tab"], json!(0));
        let refused = run(&mut editor, "select", &json!({ "user_selection": true }));
        assert!(error_of(&refused).contains("switch_tab to 0"));
    }

    #[test]
    fn a_batch_reads_the_user_view_too() {
        let (mut editor, first, second) = editor_with_blocks();
        editor.select([Owner::Solid(first)], SelectMode::Replace);
        let shared = Mutex::new(editor);
        let args = json!({ "calls": [
            { "tool": "select", "arguments": { "solids": [second] } },
            { "tool": "get_user_view" }
        ] });
        let answer = json_of(&batch(&shared, &args, &mut |name, arguments| call(&shared, name, arguments)));
        assert_eq!(answer["results"][1]["result"]["selection"]["solids"], json!([first]));
    }

    #[test]
    fn a_screenshot_names_whose_view_it_shows() {
        let (mut editor, _, _) = editor_with_blocks();
        let wrong = run(&mut editor, "screenshot", &json!({ "view": "theirs" }));
        assert!(error_of(&wrong).contains("own or user"));
    }
}
