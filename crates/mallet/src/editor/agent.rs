//! The view an MCP agent works in, apart from the window.
//!
//! While Mallet Options > Automation > "Connected programs work in their own view" is on, MCP tool
//! calls run against an [`AgentView`]: a tab, camera, 2D views, viewport layout, grid,
//! selection, tool and clipboard that belong to the agent. Its layout starts as the four
//! views, camera, top, front and side, whichever viewports the window shows. The maps
//! themselves are shared, so the agent's edits show in the window straight away, but the
//! window's camera, selection, tab and tool stay where the user left them, and the user
//! can keep looking around while the agent works.
//!
//! [`Editor::with_agent_view`] swaps the agent's state into the editor for the length of
//! one tool call and swaps the user's back afterwards, so every editor method works for
//! the agent unchanged.

use std::collections::BTreeSet;
use std::mem::swap;
use std::path::Path;
use std::time::{Duration, Instant};

use glam::DVec3;
use mallet_vmf::geometry::Bounds;

use super::clipboard::{Clipboard, PasteCursor};
use super::{Editor, Tool, ViewportLayout, DEFAULT_BLOCK};
use crate::document::Document;
use crate::clipper::Clipper;
use crate::faces::TextureMode;
use crate::scene::{camera_marker_edges, Overlay, Owner};
use crate::vertex_tool::VertexState;
use crate::view2d::View2D;
use crate::view3d::Camera3D;

/// What the agent sees and has selected in its tab. It starts again whenever the agent
/// moves to another tab.
struct AgentMap {
    views: [View2D; 3],
    camera: Camera3D,
    selection: BTreeSet<Owner>,
    face_selection: BTreeSet<u32>,
    overlay: Overlay,
    last_block: Bounds,
    vertex: VertexState,
}

/// The agent's tool settings, which it keeps from tab to tab.
struct AgentTools {
    layout: ViewportLayout,
    maximized: Option<usize>,
    grid: f64,
    tool: Tool,
    clipper: Clipper,
    texture_mode: TextureMode,
    lifted: Option<mallet_vmf::Side>,
    clipboard: Clipboard,
    paste_cursor: Option<PasteCursor>,
}

/// Where the undo history of a map stood at one moment, to tell afterwards what was
/// added to it since.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HistoryMark {
    /// The map, by its document's serial number.
    pub map: u64,
    /// How many steps could be undone.
    pub steps: usize,
    /// How many edits, undos and redos the map had seen.
    pub changes: u64,
}

/// Everything an agent working in its own view has apart from the window.
pub struct AgentView {
    /// The tab the agent works in, by its id in [`Editor::tab_ids`].
    tab: u64,
    map: AgentMap,
    last_used: Instant,
    tools: AgentTools,
}

/// Keep the session identity outside the view while a tool borrows its camera.
#[derive(Default)]
pub(super) struct AgentSession {
    client: crate::mcp::Client,
    view: Option<AgentView>,
}

impl AgentSession {
    fn name<'a>(&'a self, fallback: &'a str) -> &'a str {
        if !self.client.name.is_empty() {
            &self.client.name
        } else if fallback.trim().is_empty() {
            "MCP"
        } else {
            fallback.trim()
        }
    }
}

impl Editor {
    /// MCP dispatch is serial, so a batch and its history marks always use one session.
    pub(crate) fn select_agent(&mut self, client: &crate::mcp::Client) {
        if self.agent.client.id == client.id {
            return;
        }
        let next = self
            .other_agents
            .iter()
            .position(|a| a.client.id == client.id)
            .map(|index| self.other_agents.remove(index))
            .unwrap_or_else(|| AgentSession {
                client: client.clone(),
                view: None,
            });
        let previous = std::mem::replace(&mut self.agent, next);
        if !previous.client.id.is_empty() {
            self.other_agents.push(previous);
        }
        if self.other_agents.len() >= crate::mcp::MAX_CLIENTS {
            self.other_agents.remove(0);
        }
    }

    pub(crate) fn agent_name(&self) -> &str {
        self.agent.name(&self.config.agents.nickname)
    }

    /// A nickname belongs only to the caller, including when a batch changes it.
    pub(crate) fn set_agent_name(&mut self, name: &str) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty()
            || name.chars().count() > mallet_session::presence::NAME_LIMIT
            || !name.chars().all(|c| c.is_alphanumeric() || " _-.".contains(c))
        {
            return Err("Use 1–24 letters, numbers, spaces, dots, underscores or hyphens.".into());
        }
        self.agent.client.name = name.to_owned();
        Ok(())
    }

    /// Whether a tool call is running in the agent's own view right now.
    pub fn in_agent_view(&self) -> bool {
        self.window_tab.is_some()
    }

    /// Index of the tab the window shows, also while an agent works in another one.
    pub fn window_tab(&self) -> usize {
        self.window_tab.unwrap_or(self.active_tab)
    }

    /// Index of the tab an agent working in its own view uses. Until its first call, or
    /// once its tab is closed, that is the tab the window shows.
    pub fn agent_tab(&self) -> usize {
        if self.in_agent_view() {
            return self.active_tab;
        }
        self.agent
            .view
            .as_ref()
            .and_then(|agent| self.tab_index(agent.tab))
            .unwrap_or(self.active_tab)
    }

    /// Publish independent cameras only on their own shared tab.
    pub(crate) fn active_agent_cameras(&self, tab: u64) -> impl Iterator<Item = (&str, &str, &Camera3D)> {
        let enabled = self.config.agents.own_view
            && self.config.agents.share_camera
            && !self.in_agent_view()
            && self.tab_index(tab).is_some();
        std::iter::once(&self.agent)
            .chain(&self.other_agents)
            .filter_map(move |session| {
                let view = session.view.as_ref()?;
                (enabled && view.tab == tab && view.last_used.elapsed() < Duration::from_secs(60)).then(|| {
                    (
                        session.client.id.as_str(),
                        session.name(&self.config.agents.nickname),
                        &view.map.camera,
                    )
                })
            })
    }

    /// Edges that show where the agent's camera is, for the window's views: only while
    /// agents work in their own view and the agent's tab is the one the window shows.
    pub fn agent_camera_marker(&self) -> Vec<[DVec3; 2]> {
        if self.in_agent_view() || !self.config.agents.own_view {
            return Vec::new();
        }
        let tab = self.active_tab_id();
        if self.agent_overlay_tab == Some(tab) {
            return Vec::new();
        }
        std::iter::once(&self.agent)
            .chain(&self.other_agents)
            .filter_map(|session| session.view.as_ref())
            .filter(|view| view.tab == tab && view.last_used.elapsed() < Duration::from_secs(60))
            .flat_map(|view| {
                let camera = &view.map.camera;
                camera_marker_edges(camera.position, camera.forward(), camera.fov)
            })
            .collect()
    }

    fn tab_index(&self, id: u64) -> Option<usize> {
        self.tab_ids.iter().position(|tab| *tab == id)
    }

    /// The map MCP tools work on: the agent's while agents work in their own view, and
    /// otherwise the one the window shows. It is found without switching to it.
    fn tool_document(&self) -> Option<&Document> {
        let index = if self.config.agents.own_view {
            self.agent_tab()
        } else {
            self.active_tab
        };
        match self.tabs.get(index) {
            Some(Some(parked)) if index != self.active_tab => parked.document.as_ref(),
            _ => self.document.as_ref(),
        }
    }

    fn tool_document_mut(&mut self) -> Option<&mut Document> {
        let index = if self.config.agents.own_view {
            self.agent_tab()
        } else {
            self.active_tab
        };
        if index == self.active_tab {
            return self.document.as_mut();
        }
        self.tabs.get_mut(index)?.as_mut()?.document.as_mut()
    }

    /// Where the undo history of the map MCP tools work on stands now.
    pub fn tool_history_mark(&self) -> Option<HistoryMark> {
        self.tool_document().map(|document| HistoryMark {
            map: document.serial(),
            steps: document.history.undo_steps(),
            changes: document.history.changes(),
        })
    }

    /// Joins the latest `steps` undo steps of the map MCP tools work on into one, when
    /// its history still stands at `mark`. Returns whether they were joined.
    pub fn join_tool_history(&mut self, mark: HistoryMark, steps: usize) -> bool {
        if self.tool_history_mark() != Some(mark) {
            return false;
        }
        if let Some(document) = self.tool_document_mut() {
            document.history.join_latest(steps);
        }
        true
    }

    /// Runs `run` with the agent's tab, camera, views, selection and tools in place of
    /// the user's, then puts the user's back. Selections that lost objects to the
    /// agent's edits are trimmed, and the agent's status line and clipboard text are
    /// kept out of the window.
    pub fn with_agent_view<R>(&mut self, run: impl FnOnce(&mut Self) -> R) -> R {
        let mut agent = self.take_agent();
        let window_tab = self.tab_ids[self.active_tab];
        let message = self.message.clone();
        let system_clipboard = self.system_clipboard.take();
        self.keep_tab_camera_modes();
        self.swap_agent_tools(&mut agent.tools);
        self.window_tab = Some(self.active_tab);
        let index = self.tab_index(agent.tab).unwrap_or(self.active_tab);
        self.bring_to_front(index);
        self.swap_agent_map(&mut agent.map);
        if self.window_tab != Some(self.active_tab) {
            self.show_loaded_models();
        }
        self.sync_selection();

        let result = run(self);
        agent.last_used = Instant::now();

        agent.tab = self.tab_ids[self.active_tab];
        self.swap_agent_map(&mut agent.map);
        self.sync_selection();
        let index = self.tab_index(window_tab).unwrap_or(self.active_tab);
        self.bring_to_front(index);
        self.window_tab = None;
        self.swap_agent_tools(&mut agent.tools);
        self.refresh_clip_preview();
        self.message = message;
        self.system_clipboard = system_clipboard;
        self.agent.view = Some(agent);
        result
    }

    /// Points the agent at another tab, leaving the window on the one it shows.
    pub fn agent_switch_tab(&mut self, index: usize) -> Result<(), String> {
        if index >= self.tabs.len() {
            return Err(format!("there is no tab {index}; {} are open", self.tabs.len()));
        }
        let mut agent = self.take_agent();
        agent.last_used = Instant::now();
        if self.tab_index(agent.tab) != Some(index) {
            agent.tab = self.tab_ids[index];
            agent.map = self.agent_map(index);
        }
        self.agent.view = Some(agent);
        Ok(())
    }

    /// Opens a new tab with an empty map for the agent, behind the tab the window shows.
    pub fn agent_new_tab(&mut self) {
        let _ = self.agent_add_tab(|_| Ok(()));
    }

    /// Opens a map in a new tab for the agent, behind the tab the window shows. A map
    /// that is already open becomes the agent's tab instead.
    pub fn agent_open(&mut self, path: &Path) -> Result<(), String> {
        match self.tab_of_path(path) {
            Some(index) => self.agent_switch_tab(index),
            None => self.agent_add_tab(|editor| editor.open(path)),
        }
    }

    /// Closes a tab for the agent. The tab the window shows is the user's to close.
    pub fn agent_close_tab(&mut self, index: usize) -> Result<(), String> {
        if index >= self.tabs.len() {
            return Err(format!("there is no tab {index}; {} are open", self.tabs.len()));
        }
        if index == self.active_tab {
            return Err(format!(
                "tab {index} is the one the window shows, so only the user can close it"
            ));
        }
        self.close_tab(index)
    }

    /// Adds a tab after the window's, fills it with `fill` and gives it to the agent,
    /// then brings the window's tab back to the front. The tab is closed again if
    /// `fill` fails.
    fn agent_add_tab(&mut self, fill: impl FnOnce(&mut Self) -> Result<(), String>) -> Result<(), String> {
        let mut agent = self.take_agent();
        let message = self.message.clone();
        let window_tab = self.active_tab;
        self.keep_tab_camera_modes();
        self.swap_agent_tools(&mut agent.tools);
        self.add_tab();
        let result = fill(self);
        let added = self.active_tab;
        if result.is_ok() {
            agent.tab = self.tab_ids[added];
            agent.map = self.agent_map(added);
        }
        self.bring_to_front(window_tab);
        if result.is_err() {
            let _ = self.close_tab(added);
        }
        self.swap_agent_tools(&mut agent.tools);
        self.message = message;
        self.agent.view = Some(agent);
        result
    }

    /// The agent's state, starting it on the window's tab when it has none or its tab
    /// was closed.
    fn take_agent(&mut self) -> AgentView {
        match self.agent.view.take() {
            Some(agent) if self.tab_index(agent.tab).is_some() => agent,
            previous => AgentView {
                tab: self.tab_ids[self.active_tab],
                map: self.agent_map(self.active_tab),
                last_used: Instant::now(),
                tools: previous.map_or_else(|| self.agent_tools(), |agent| agent.tools),
            },
        }
    }

    /// A fresh agent view of a tab: looking from where that tab's own camera and 2D views
    /// look, with nothing selected.
    fn agent_map(&self, index: usize) -> AgentMap {
        let (camera, views) = match &self.tabs[index] {
            Some(parked) if index != self.active_tab => (&parked.camera, &parked.views),
            _ => (&self.camera, &self.views),
        };
        AgentMap {
            views: views.clone(),
            camera: Camera3D::looking_like(camera),
            selection: BTreeSet::new(),
            face_selection: BTreeSet::new(),
            overlay: Overlay::default(),
            last_block: DEFAULT_BLOCK,
            vertex: VertexState::default(),
        }
    }

    /// The agent's first tool settings: the four views, the window's grid and texture
    /// mode, the selection tool, and an empty clipboard.
    fn agent_tools(&self) -> AgentTools {
        AgentTools {
            layout: ViewportLayout::default(),
            maximized: None,
            grid: self.grid,
            tool: Tool::Select,
            clipper: Clipper::default(),
            texture_mode: self.texture_mode,
            lifted: None,
            clipboard: Clipboard::default(),
            paste_cursor: None,
        }
    }

    fn swap_agent_map(&mut self, map: &mut AgentMap) {
        swap(&mut self.views, &mut map.views);
        swap(&mut self.camera, &mut map.camera);
        swap(&mut self.selection, &mut map.selection);
        swap(&mut self.face_selection, &mut map.face_selection);
        swap(&mut self.overlay, &mut map.overlay);
        swap(&mut self.last_block, &mut map.last_block);
        swap(&mut self.vertex, &mut map.vertex);
    }

    /// Swaps the agent's tool settings with the window's, and places the viewports of the
    /// layout that came in.
    fn swap_agent_tools(&mut self, tools: &mut AgentTools) {
        swap(&mut self.layout, &mut tools.layout);
        swap(&mut self.maximized, &mut tools.maximized);
        self.place_viewports();
        swap(&mut self.grid, &mut tools.grid);
        swap(&mut self.tool, &mut tools.tool);
        swap(&mut self.clipper, &mut tools.clipper);
        swap(&mut self.texture_mode, &mut tools.texture_mode);
        swap(&mut self.lifted, &mut tools.lifted);
        swap(&mut self.clipboard, &mut tools.clipboard);
        swap(&mut self.paste_cursor, &mut tools.paste_cursor);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::{SelectMode, ViewMode};

    fn editor_with_block() -> (Editor, u32) {
        let mut editor = Editor::default();
        editor.new_map();
        let solid = editor.create_block(DVec3::splat(-64.0), DVec3::splat(64.0)).unwrap();
        editor.clear_selection();
        (editor, solid)
    }

    #[test]
    fn the_agent_selects_and_aims_without_touching_the_window() {
        let (mut editor, solid) = editor_with_block();
        let camera = editor.camera.position;
        let grid = editor.grid;
        editor.with_agent_view(|editor| {
            editor.select([Owner::Solid(solid)], SelectMode::Replace);
            editor.camera.position = DVec3::new(1000.0, 0.0, 0.0);
            editor.grid = 8.0;
            editor.set_tool(Tool::Block);
        });
        assert!(editor.selection.is_empty());
        assert_eq!(editor.camera.position, camera);
        assert_eq!(editor.grid, grid);
        assert_eq!(editor.tool, Tool::Select);
        let agent = editor.with_agent_view(|editor| {
            (
                editor.selection.clone(),
                editor.camera.position,
                editor.grid,
                editor.tool,
            )
        });
        assert_eq!(agent.0, BTreeSet::from([Owner::Solid(solid)]));
        assert_eq!(agent.1, DVec3::new(1000.0, 0.0, 0.0));
        assert_eq!(agent.2, 8.0);
        assert_eq!(agent.3, Tool::Block);
    }

    #[test]
    fn the_window_shows_the_agent_camera_only_in_the_agent_tab() {
        let (mut editor, _) = editor_with_block();
        assert!(editor.display_overlay().agent_camera.is_empty());
        editor.with_agent_view(|editor| {
            editor.camera.position = DVec3::new(500.0, 0.0, 0.0);
            assert!(editor.display_overlay().agent_camera.is_empty());
        });
        let marker = editor.display_overlay().agent_camera;
        assert!(marker.iter().flatten().any(|point| point.x > 500.0));
        editor.agent_new_tab();
        assert!(editor.display_overlay().agent_camera.is_empty());
        editor.config.agents.own_view = false;
        editor.agent_switch_tab(0).unwrap();
        assert!(editor.display_overlay().agent_camera.is_empty());
    }

    #[test]
    fn the_agent_leaves_each_tabs_3d_view_types_alone() {
        let (mut editor, _) = editor_with_block();
        editor.set_slot_mode(0, ViewMode::Lighting);
        editor.new_tab();
        editor.set_slot_mode(0, ViewMode::Textured);
        editor.agent_switch_tab(0).unwrap();
        editor.with_agent_view(|editor| {
            assert_eq!(editor.layout.mode(0), ViewMode::Shaded, "the agent has its own layout");
            editor.layout.set_mode(0, ViewMode::Wireframe);
        });
        editor.agent_new_tab();
        editor.with_agent_view(|editor| assert_eq!(editor.layout.mode(0), ViewMode::Wireframe));
        assert_eq!(editor.layout.mode(0), ViewMode::Textured);
        editor.switch_tab(0).unwrap();
        assert_eq!(editor.layout.mode(0), ViewMode::Lighting);
        editor.switch_tab(1).unwrap();
        assert_eq!(editor.layout.mode(0), ViewMode::Textured);
        editor.switch_tab(2).unwrap();
        assert_eq!(editor.layout.mode(0), ViewMode::Textured, "the agent's tab starts as the tab the window came from");
    }

    #[test]
    fn the_agent_saves_and_opens_maps_with_the_windows_3d_view_types() {
        let folder = std::env::temp_dir().join(format!("mallet-agent-view-types-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let map = folder.join("map.vmf");
        let saved = "\"mallet3DViewTypes\" \"lighting - - -\"";

        let (mut editor, _) = editor_with_block();
        editor.set_slot_mode(0, ViewMode::Lighting);
        editor.with_agent_view(|editor| {
            assert_eq!(editor.layout.mode(0), ViewMode::Shaded, "the agent has its own layout");
            editor.save(Some(map.clone())).unwrap();
        });
        let text = std::fs::read_to_string(&map).unwrap();
        assert!(text.contains(saved), "the map keeps the window's types, not the agent's: {text}");

        let (mut editor, _) = editor_with_block();
        editor.set_slot_mode(0, ViewMode::Wireframe);
        let window = editor.layout.clone();
        editor.agent_open(&map).unwrap();
        assert_eq!(editor.layout, window, "a map the agent opens leaves the window's types alone");
        assert_eq!(editor.config.interface.viewports, window);
        editor.with_agent_view(|editor| {
            assert_eq!(editor.layout.mode(0), ViewMode::Shaded, "and the agent's");
            editor.create_block(DVec3::splat(128.0), DVec3::splat(192.0)).unwrap();
            editor.save(None).unwrap();
        });
        let text = std::fs::read_to_string(&map).unwrap();
        assert!(text.contains(saved), "a map the window has not shown keeps its types: {text}");
        editor.switch_tab(1).unwrap();
        assert_eq!(editor.layout.mode(0), ViewMode::Lighting, "the window shows the map with its types");
        editor.switch_tab(0).unwrap();
        assert_eq!(editor.layout.mode(0), ViewMode::Wireframe);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn agent_edits_reach_the_shared_map() {
        let (mut editor, solid) = editor_with_block();
        editor.select([Owner::Solid(solid)], SelectMode::Replace);
        editor.with_agent_view(|editor| {
            editor.select([Owner::Solid(solid)], SelectMode::Replace);
            editor.delete_selection().unwrap();
        });
        assert!(!editor.scene.contains(Owner::Solid(solid)));
        assert!(
            editor.selection.is_empty(),
            "the window drops objects the agent deleted"
        );
    }

    #[test]
    fn the_agent_works_in_a_background_tab() {
        let (mut editor, _) = editor_with_block();
        editor.agent_new_tab();
        assert_eq!(editor.tabs().len(), 2);
        assert_eq!(editor.active_tab(), 0, "the window stays on its tab");
        assert_eq!(editor.agent_tab(), 1);
        editor.with_agent_view(|editor| {
            assert_eq!(editor.active_tab(), 1);
            editor.create_block(DVec3::ZERO, DVec3::splat(32.0)).unwrap();
        });
        assert_eq!(editor.active_tab(), 0);
        assert_eq!(editor.scene.solid_count, 1);
        editor.switch_tab(1).unwrap();
        assert_eq!(editor.scene.solid_count, 1);
        assert!(editor.tabs()[1].dirty);
    }

    #[test]
    fn the_agent_cannot_close_the_window_tab() {
        let (mut editor, _) = editor_with_block();
        editor.agent_new_tab();
        assert!(editor.agent_close_tab(0).is_err());
        editor.agent_close_tab(1).unwrap();
        assert_eq!(editor.tabs().len(), 1);
        assert_eq!(editor.agent_tab(), 0, "the agent falls back to the window's tab");
    }

    #[test]
    fn the_agent_follows_its_tab_when_tabs_move() {
        let (mut editor, _) = editor_with_block();
        editor.agent_new_tab();
        editor.switch_tab(1).unwrap();
        editor.new_tab();
        editor.switch_tab(0).unwrap();
        editor.close_tab(2).unwrap();
        assert_eq!(editor.agent_tab(), 1);
        editor.new_tab();
        editor.switch_tab(0).unwrap();
        assert_eq!(editor.agent_tab(), 2, "a tab opened in front of it moves it along");
    }
}
