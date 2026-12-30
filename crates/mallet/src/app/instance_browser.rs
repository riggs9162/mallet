//! The instance browser: every map an instance can place, found where VBSP looks for a
//! `func_instance`'s `file`, drawn by the 3D views' own renderer with its textures, models
//! and lights to turn around, what each map holds, and the `$variables` it takes. Picking one sets the `file` of the selected instances or
//! gives it to the entity tool, which then places `func_instance`s of it.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc;

use eframe::egui::{self, Color32, RichText};
use eframe::egui_wgpu::RenderState;
use egui_phosphor::regular as icon;
use glam::{DMat4, Vec2, Vec3};
use mallet_vmf::geometry::{solid_faces, Bounds};
use mallet_vmf::instance::{self, candidate_paths, maps_folder, FixupStyle, Placement, INSTANCE_CLASS};
use mallet_vmf::Vmf;

use super::asset_browser::{accent, muted, thousands, warning, Search, SearchBox};
use super::model_browser::Pick;
use super::soundscape_browser::list_steps;
use super::MalletApp;
use crate::dock_layout::DockPane;
use crate::editor::{Editor, Tool};
use crate::render3d::{CameraStyle, LightingInput, Renderer3D, ViewFilter};
use crate::scene::{Overlay, Scene};
use crate::view3d::Camera3D;

const LIST_WIDTH: f32 = 300.0;
const ROW_HEIGHT: f32 = 20.0;
/// How many folders deep the search for instance maps goes below each folder it starts in.
const SCAN_DEPTH: usize = 6;
/// The most maps the list holds, so a folder full of maps cannot stall the browser.
const SCAN_LIMIT: usize = 20_000;
/// The most brush edges the preview draws.
const MAX_EDGES: usize = 200_000;
/// How many previewed maps are kept, so stepping back to one shows it at once.
const CACHED_PREVIEWS: usize = 6;
/// Degrees the preview turns each second while it turns by itself.
const SPIN_SPEED: f32 = 12.0;
/// The 3D preview's horizontal field of view, in degrees: narrow enough that a map seen
/// whole is not stretched at its edges.
const PREVIEW_FOV: f64 = 50.0;
/// How many folders up out of the map's own an instance name may climb with `../`.
const CLIMB_LIMIT: usize = 4;
/// Folders never searched for instance maps.
const SKIPPED_FOLDERS: [&str; 5] = [".git", ".svn", "target", "node_modules", "autosave"];

/// One map the list offers.
struct Entry {
    /// Where the map is on disk.
    path: PathBuf,
    /// What an instance's `file` key says to place it, the shortest name VBSP finds it by.
    key: String,
    /// The folder the list groups it under, from its key, or empty for none.
    folder: String,
}

/// The list of instance maps for one map folder.
struct Listing {
    /// The map the list was made for.
    map: PathBuf,
    /// The game's instance folders when the list was made.
    instance_folders: Vec<PathBuf>,
    entries: Vec<Entry>,
    /// The folders searched, for the empty list's message.
    searched: Vec<PathBuf>,
    /// Whether the search stopped at the most maps it lists.
    truncated: bool,
}

/// A row of the list: a folder's heading or one map, by its place in the listing.
enum Line<'a> {
    Folder(&'a str),
    Map(usize),
}

/// One `$variable` a map's `func_instance_parms` declares.
struct Parameter {
    name: String,
    kind: String,
    default: String,
}

/// What a read instance map holds, ready to draw.
struct Preview {
    /// Brush edges in the map's own space, and whether each belongs to a brush entity.
    edges: Vec<([Vec3; 2], bool)>,
    /// Point entities: where each is and whether it places an instance of its own.
    points: Vec<(Vec3, bool)>,
    bounds: Bounds,
    brushes: usize,
    entities: usize,
    /// How many entities of each class, most first.
    classes: Vec<(String, usize)>,
    /// The maps its own instances place.
    nested: Vec<String>,
    parameters: Vec<Parameter>,
    /// Whether the map has a `func_instance_origin`, which moves where it is placed from.
    custom_origin: bool,
    truncated: bool,
    /// The map itself, which the 3D preview builds its scene from.
    vmf: Option<Vmf>,
}

/// How the 3D preview draws the map, as the camera view can.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Look {
    #[default]
    Textured,
    Lit,
    Wireframe,
}

impl Look {
    fn style(self) -> CameraStyle {
        match self {
            Self::Textured => CameraStyle::Shaded,
            Self::Lit => CameraStyle::Lit,
            Self::Wireframe => CameraStyle::Wireframe,
        }
    }
}

/// The scene the 3D preview draws, and what it was built from.
struct PreviewScene {
    path: PathBuf,
    /// The instance library's generation when it was built, so a changed instance map
    /// builds it again.
    generation: u64,
    /// What each `$variable` was filled with.
    replacements: Vec<(String, String)>,
    scene: Scene,
}

/// What the browser asks for once it is drawn.
enum Command {
    Use(String),
    Open(PathBuf),
    Copy(String),
    Reveal(PathBuf),
    BrowseFile,
    Rescan,
}

/// The angle and distance the preview looks from.
#[derive(Clone, Copy)]
struct Orbit {
    yaw: f32,
    pitch: f32,
    zoom: f32,
}

impl Default for Orbit {
    fn default() -> Self {
        Self {
            yaw: 35.0,
            pitch: 30.0,
            zoom: 1.0,
        }
    }
}

/// What the instance browser remembers between frames.
#[derive(Default)]
pub(super) struct InstanceBrowserState {
    was_open: bool,
    pick: Pick,
    filter: String,
    filter_history: Vec<String>,
    focus_search: bool,
    listing: Option<Listing>,
    listing_load: Option<mpsc::Receiver<Listing>>,
    selected: Option<PathBuf>,
    /// Previews read so far, oldest first, or why one could not be read.
    cache: Vec<(PathBuf, Result<Preview, String>)>,
    loading: Option<(PathBuf, mpsc::Receiver<Result<Preview, String>>)>,
    orbit: Orbit,
    spin: bool,
    look: Look,
    /// The 3D preview's own renderer, so drawing another map never disturbs what the
    /// viewports have cached of the open one; dropped when the window closes.
    gpu: Option<Renderer3D>,
    texture: Option<egui::TextureId>,
    scene: Option<PreviewScene>,
    reveal: bool,
    window: Option<egui::Rect>,
}

impl MalletApp {
    /// Opens the instance browser to pick a map for `pick`, on the map it already names.
    pub(super) fn open_instance_browser(&mut self, editor: &mut Editor, pick: Pick) {
        editor.instance_browser_open = true;
        let state = &mut self.instance_browser;
        state.was_open = true;
        state.focus_search = true;
        state.pick = pick;
        let lookup = Lookup::of(editor);
        let current = current_file(editor, &state.pick);
        if let (Some(lookup), Some(current)) = (lookup, current) {
            if let Some(path) = lookup.resolve(&current) {
                state.selected = Some(path);
                state.reveal = true;
            }
        }
    }

    pub(super) fn instance_browser_window(&mut self, ctx: &egui::Context, frame: &eframe::Frame, editor: &mut Editor) {
        if let Some(filter) = editor.instance_browser_filter.take() {
            self.instance_browser.filter = filter;
        }
        let render_state = frame.wgpu_render_state();
        if !editor.instance_browser_open {
            let state = &mut self.instance_browser;
            state.was_open = false;
            state.gpu = None;
            state.scene = None;
            if let (Some(texture), Some(render_state)) = (state.texture.take(), render_state) {
                render_state.renderer.write().free_texture(&texture);
            }
            return;
        }
        if !self.instance_browser.was_open {
            let pick = if editor.instance_targets().is_empty() {
                Pick::NewEntity
            } else {
                Pick::Keys {
                    ids: editor.instance_targets(),
                    key: "file".to_owned(),
                }
            };
            self.open_instance_browser(editor, pick);
        }
        let lookup = Lookup::of(editor);
        let state = &mut self.instance_browser;
        if let Some(map) = editor.document.as_ref().and_then(|document| document.path.as_deref()) {
            state.list(map, editor.instances.instance_folders());
        }
        state.load_selected();
        let current = current_file(editor, &state.pick)
            .zip(lookup.as_ref())
            .and_then(|(file, lookup)| lookup.resolve(&file));
        let over_window = ctx
            .pointer_hover_pos()
            .zip(state.window)
            .is_some_and(|(pointer, window)| window.contains(pointer));
        let steps = if over_window && !ctx.wants_keyboard_input() {
            list_steps(ctx)
        } else {
            0
        };
        let title = match &state.pick {
            Pick::NewEntity => format!("{} Instances: pick the map for new instances", icon::PUZZLE_PIECE),
            Pick::Keys { ids, .. } if ids.len() == 1 => {
                format!("{} Instances: pick the instance's map", icon::PUZZLE_PIECE)
            }
            Pick::Keys { ids, .. } => format!(
                "{} Instances: pick the map of {} instances",
                icon::PUZZLE_PIECE,
                ids.len()
            ),
        };
        let mut open = true;
        let mut commands = Vec::new();
        let shown = super::dialogs::show(
            ctx,
            DockPane::Instances,
            title,
            Some(&mut open),
            |window| {
                window
                    .id(egui::Id::new("instance_browser"))
                    .default_size([1000.0, 620.0])
                    .max_height(ctx.screen_rect().height() - 60.0)
                    .min_width(640.0)
                    .min_height(340.0)
                    .resizable(true)
                    .collapsible(false)
            },
            |ui| {
                let Some(folder) = lookup.as_ref().map(|lookup| lookup.folder.as_path()) else {
                    unsaved_state(ui, &mut commands);
                    return;
                };
                egui::TopBottomPanel::bottom("instance_browser_bar")
                    .show_inside(ui, |ui| state.bottom_bar(ui, folder, &mut commands));
                egui::SidePanel::left("instance_browser_list")
                    .resizable(true)
                    .default_width(LIST_WIDTH)
                    .width_range(200.0..=480.0)
                    .show_inside(ui, |ui| state.list_pane(ui, current.as_deref(), steps, &mut commands));
                egui::CentralPanel::default().show_inside(ui, |ui| {
                    state.preview_pane(ui, current.as_deref(), &mut commands, editor, render_state)
                });
            },
        );
        state.window = shown.map(|shown| shown.response.rect);
        for command in commands {
            match command {
                Command::Use(name) => {
                    if let Err(error) = use_instance(editor, &self.instance_browser.pick, &name) {
                        editor.message = error;
                    }
                }
                Command::Open(path) => {
                    let _ = editor.open_in_tab(&path);
                }
                Command::Copy(name) => {
                    editor.message = format!("Copied {name}");
                    editor.system_clipboard = Some(name);
                }
                Command::Reveal(path) => reveal(&path),
                Command::BrowseFile => match browse_file(lookup.as_ref()) {
                    Some(Ok(name)) => {
                        if let Err(error) = use_instance(editor, &self.instance_browser.pick, &name) {
                            editor.message = error;
                        }
                    }
                    Some(Err(error)) => editor.message = error,
                    None => {}
                },
                Command::Rescan => {
                    let state = &mut self.instance_browser;
                    state.listing = None;
                    state.listing_load = None;
                    state.cache.clear();
                    state.scene = None;
                    state.reveal = true;
                }
            }
        }
        if !open {
            editor.instance_browser_open = false;
        }
    }
}

/// Selection commands shared by Tools and the viewport context menu.
pub(super) fn instance_menu(ui: &mut egui::Ui, editor: &mut Editor) {
    ui.menu_button("Instances", |ui| {
        let targets = editor.instance_targets();
        let create = ui
            .add_enabled(!editor.selection.is_empty(), egui::Button::new("Create Instance from Selection..."))
            .on_hover_text("Save a new VMF around the pivot or selection center. Undo keeps the file.")
            .clicked();
        let edit = ui
            .add_enabled(targets.len() == 1, egui::Button::new("Edit Instance"))
            .on_hover_text("Open the linked VMF. Shared edits sync automatically. Local edits update every copy on save.")
            .clicked();
        let collapse = ui
            .add_enabled(!targets.is_empty(), egui::Button::new("Collapse Selected Instances"))
            .on_hover_text("Replace selected instances and their nested links with editable objects from disk.")
            .clicked();
        let result = if create {
            create_instance(editor)
        } else if edit {
            let file = editor.entity(targets[0]).and_then(instance::instance_file).map(str::to_owned);
            file.ok_or_else(|| "The selected instance has no file".to_owned())
                .and_then(|file| open_instance_in_tab(editor, &file))
        } else if collapse {
            editor.collapse_instances()
        } else {
            return;
        };
        ui.close_menu();
        if let Err(error) = result {
            editor.message = format!("Instances: {error}");
        }
    });
}

/// Chooses a new linked VMF and resolves nested links relative to its new home.
fn create_instance(editor: &mut Editor) -> Result<(), String> {
    let source = Lookup::of(editor).ok_or("Save the parent map before creating an instance")?;
    let Some(mut path) = rfd::FileDialog::new()
        .set_title("Create Instance from Selection")
        .set_directory(&source.folder)
        .add_filter("Valve Map File", &["vmf"])
        .set_file_name("instance.vmf")
        .save_file()
    else {
        return Ok(());
    };
    path.set_extension("vmf");
    let child = Lookup {
        folder: canonical(path.parent().ok_or("Choose a folder for the instance")?),
        instance_folders: source.instance_folders.clone(),
    };
    let target = child.folder.join(path.file_name().ok_or("Choose a VMF name")?);
    let key = relative_name(&target, &canonical(&source.folder))
        .filter(|name| !name.contains(['"', '\r', '\n']))
        .ok_or("Choose a file closer to the parent map, preferably in an instances subfolder")?;
    editor.create_instance_from_selection(&path, &key, |file| child.key_for(&source.resolve(file)?))
}

/// Opens the map that the instance name `file` places in a tab of its own, looked for
/// the way the compilers look for it from the open map's folder.
pub(super) fn open_instance_in_tab(editor: &mut Editor, file: &str) -> Result<(), String> {
    if editor.document.as_ref().is_some_and(|doc| doc.bundle.is_some()) {
        return editor.open_shared_instance(file);
    }
    let lookup = Lookup::of(editor).ok_or_else(|| "Save the map first, so its instances can be found".to_owned())?;
    let path = lookup
        .resolve(file)
        .ok_or_else(|| {
            format!(
                "Can't find the instance map {file}. Put it in this map's folder or in the game's instance folder, \
                 where the compiler looks"
            )
        })?;
    editor.open_in_tab(&path)
}

/// Where instance maps are found from the open map, as VBSP finds them: beside the map,
/// below the first `maps` folder in its path, and in the game's instance folders (its
/// `InstancePath` in each of its search folders).
#[derive(Clone, Debug, PartialEq)]
struct Lookup {
    /// The folder of the open map, which instance names are read from.
    folder: PathBuf,
    instance_folders: Vec<PathBuf>,
}

impl Lookup {
    /// The lookup for the open map; `None` until the map has been saved.
    fn of(editor: &Editor) -> Option<Self> {
        let folder = editor
            .document
            .as_ref()
            .and_then(|document| document.path.as_deref())
            .and_then(Path::parent)?;
        Some(Self {
            folder: folder.to_path_buf(),
            instance_folders: editor.instances.instance_folders().to_vec(),
        })
    }

    /// The file VBSP places for the instance name `file`.
    fn resolve(&self, file: &str) -> Option<PathBuf> {
        candidate_paths(file, Some(&self.folder), &self.instance_folders)
            .into_iter()
            .find(|path| path.is_file())
            .map(|path| canonical(&path))
    }

    /// Every folder the maps an instance can place are found below: the map's own, its
    /// `maps` folder when that is not inside it, and each game instance folder there is.
    fn search_roots(&self) -> Vec<PathBuf> {
        let mut roots = vec![self.folder.clone()];
        let more = maps_folder(&self.folder).into_iter().chain(self.instance_folders.iter().cloned());
        for root in more {
            if root.is_dir() && !roots.iter().any(|known| root.starts_with(known)) {
                roots.push(root);
            }
        }
        roots
    }

    /// The shortest name an instance places `path` by that VBSP finds the same file by, or
    /// `None` when VBSP cannot reach it from this map at all.
    fn key_for(&self, path: &Path) -> Option<String> {
        let target = canonical(path);
        let below = |root: &Path| {
            target
                .strip_prefix(canonical(root))
                .ok()
                .map(|relative| relative.to_string_lossy().replace('\\', "/"))
        };
        let mut names: Vec<String> = relative_name(&target, &canonical(&self.folder)).into_iter().collect();
        names.extend(maps_folder(&self.folder).and_then(|maps| below(&maps)));
        names.extend(self.instance_folders.iter().filter_map(|root| below(root)));
        names.sort_by_key(|name| (name.matches('/').count(), name.len()));
        names.dedup();
        names
            .into_iter()
            .find(|name| self.resolve(name).as_deref() == Some(target.as_path()))
    }
}

/// `target` named from `folder`: down from it, or up out of it with `../` first, at most
/// [`CLIMB_LIMIT`] folders up.
fn relative_name(target: &Path, folder: &Path) -> Option<String> {
    let mut base = folder;
    for ups in 0..=CLIMB_LIMIT {
        if let Ok(rest) = target.strip_prefix(base) {
            return Some(format!("{}{}", "../".repeat(ups), rest.to_string_lossy().replace('\\', "/")));
        }
        base = base.parent()?;
    }
    None
}

/// The map `pick` names now: the first of its instances' `file` keys, or the entity tool's.
fn current_file(editor: &Editor, pick: &Pick) -> Option<String> {
    match pick {
        Pick::NewEntity => Some(editor.new_instance.trim().to_owned()),
        Pick::Keys { ids, key } => ids
            .iter()
            .filter_map(|id| editor.entity(*id))
            .find_map(|entity| entity.get(key).map(|file| file.trim().to_owned())),
    }
    .filter(|file| !file.is_empty())
}

/// `path` with its links and `..` worked out, so one file always has one path, written
/// the plain way rather than as a Windows `\\?\` path; `path` itself when it is not on disk.
fn canonical(path: &Path) -> PathBuf {
    let Ok(full) = path.canonicalize() else {
        return path.to_path_buf();
    };
    let text = full.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(plain) if !plain.starts_with("UNC") => PathBuf::from(plain),
        _ => full,
    }
}

/// Puts a picked map where `pick` says: in the instances' `file` key, or on the entity
/// tool, which switches to `func_instance`.
fn use_instance(editor: &mut Editor, pick: &Pick, name: &str) -> Result<(), String> {
    match pick {
        Pick::Keys { ids, key } => {
            editor.set_key_on(ids, key, name)?;
            editor.message = match ids.len() {
                1 => format!("The instance now places {name}"),
                count => format!("{count} instances now place {name}"),
            };
        }
        Pick::NewEntity => {
            editor.new_instance = name.to_owned();
            editor.entity_class = INSTANCE_CLASS.to_owned();
            editor.set_tool(Tool::Entity);
            editor.message = format!("The entity tool now places {INSTANCE_CLASS} of {name}");
        }
    }
    Ok(())
}

/// Asks for a map anywhere on disk, and gives the name an instance in the open map would
/// place it by: `None` when no map was picked, and an error when VBSP could not find the
/// picked map from this one, which no name in `file` would change.
fn browse_file(lookup: Option<&Lookup>) -> Option<Result<String, String>> {
    let mut dialog = rfd::FileDialog::new().add_filter("Valve Map File", &["vmf"]);
    if let Some(lookup) = lookup {
        dialog = dialog.set_directory(&lookup.folder);
    }
    let path = canonical(&dialog.pick_file()?);
    let Some(lookup) = lookup else {
        return Some(Err("Save the map first, so the instance can name its map from the map's folder".to_owned()));
    };
    Some(lookup.key_for(&path).ok_or_else(|| {
        format!(
            "The compiler would not find {} from this map: keep instance maps below the map's folder \
             or in the game's instance folder",
            path.display()
        )
    }))
}

/// Looks for instance maps for the map saved at `map` below each folder VBSP searches,
/// at most `SCAN_DEPTH` folders deep, leaving out the map itself.
fn scan(map: &Path, instance_folders: Vec<PathBuf>) -> Listing {
    let folder = map.parent().unwrap_or(map);
    let lookup = Lookup {
        folder: canonical(folder),
        instance_folders: instance_folders.clone(),
    };
    let roots = lookup.search_roots();
    let mut seen = HashSet::from([canonical(map)]);
    let mut entries = Vec::new();
    let mut truncated = false;
    let mut pending: Vec<(PathBuf, usize)> = roots.iter().map(|root| (root.clone(), 0)).collect();
    while let Some((dir, depth)) = pending.pop() {
        let Ok(read) = std::fs::read_dir(&dir) else {
            continue;
        };
        for item in read.flatten() {
            let path = item.path();
            let Ok(kind) = item.file_type() else {
                continue;
            };
            if kind.is_dir() {
                let name = item.file_name().to_string_lossy().to_ascii_lowercase();
                if depth < SCAN_DEPTH && !SKIPPED_FOLDERS.contains(&name.as_str()) && !name.starts_with('.') {
                    pending.push((path, depth + 1));
                }
                continue;
            }
            let is_map = path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("vmf"));
            if !is_map {
                continue;
            }
            let path = canonical(&path);
            if !seen.insert(path.clone()) {
                continue;
            }
            if entries.len() >= SCAN_LIMIT {
                truncated = true;
                break;
            }
            let Some(key) = lookup.key_for(&path) else {
                continue;
            };
            let folder = key
                .rsplit_once('/')
                .map_or_else(String::new, |(folder, _)| folder.to_owned());
            entries.push(Entry { path, key, folder });
        }
        if truncated {
            break;
        }
    }
    entries.sort_by(|a, b| {
        (a.folder.to_ascii_lowercase(), a.key.to_ascii_lowercase())
            .cmp(&(b.folder.to_ascii_lowercase(), b.key.to_ascii_lowercase()))
    });
    Listing {
        map: map.to_path_buf(),
        instance_folders,
        entries,
        searched: roots,
        truncated,
    }
}

/// Reads the map at `path` and gathers what the preview draws and lists.
fn read_preview(path: &Path) -> Result<Preview, String> {
    let bytes = std::fs::read(path).map_err(|error| mallet_content::plain_io_error(&error))?;
    let vmf = Vmf::parse(&String::from_utf8_lossy(&bytes)).map_err(|error| error.to_string())?;
    let mut preview = Preview {
        edges: Vec::new(),
        points: Vec::new(),
        bounds: Bounds::EMPTY,
        brushes: 0,
        entities: 0,
        classes: Vec::new(),
        nested: Vec::new(),
        parameters: Vec::new(),
        custom_origin: false,
        truncated: false,
        vmf: None,
    };
    let mut classes: BTreeMap<String, usize> = BTreeMap::new();
    for entity in vmf.all_entities() {
        let world = entity.classname().eq_ignore_ascii_case("worldspawn");
        if !world {
            preview.entities += 1;
            *classes.entry(entity.classname().to_ascii_lowercase()).or_default() += 1;
        }
        if instance::is_instance(entity) {
            if let Some(file) = instance::instance_file(entity) {
                preview.nested.push(file.to_owned());
            }
        }
        let class = entity.classname();
        if class.eq_ignore_ascii_case("func_instance_origin") {
            preview.custom_origin = true;
        }
        if class.eq_ignore_ascii_case("func_instance_parms") {
            preview.parameters.extend(parameters(entity));
        }
        let mut has_solids = false;
        for solid in entity.solids() {
            has_solids = true;
            preview.brushes += 1;
            for face in solid_faces(solid) {
                for (index, start) in face.vertices.iter().enumerate() {
                    let end = face.vertices[(index + 1) % face.vertices.len()];
                    preview.bounds.add_point(*start);
                    if preview.edges.len() < MAX_EDGES {
                        preview.edges.push(([start.as_vec3(), end.as_vec3()], !world));
                    } else {
                        preview.truncated = true;
                    }
                }
            }
        }
        if !has_solids && !world {
            if let Some(origin) = entity.origin() {
                preview.bounds.add_point(origin);
                preview.points.push((origin.as_vec3(), instance::is_instance(entity)));
            }
        }
    }
    preview.nested.sort();
    preview.nested.dedup();
    let mut classes: Vec<(String, usize)> = classes.into_iter().collect();
    classes.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    preview.classes = classes;
    preview.parameters.sort_by(|a, b| a.name.cmp(&b.name));
    preview.parameters.dedup_by(|a, b| a.name == b.name);
    preview.vmf = Some(vmf);
    Ok(preview)
}

/// The `$variables` a `func_instance_parms` declares in its `parmNN` keys, each written
/// as `$name type default`.
fn parameters(entity: &mallet_vmf::Entity) -> Vec<Parameter> {
    entity
        .items
        .iter()
        .filter_map(|item| match item {
            mallet_vmf::EntityItem::Key(pair) if pair.key.to_ascii_lowercase().starts_with("parm") => {
                let mut words = pair.value.split_whitespace();
                let name = words.next().filter(|name| name.starts_with('$'))?.to_owned();
                let kind = words.next().unwrap_or("string").to_owned();
                let default = words.collect::<Vec<_>>().join(" ");
                Some(Parameter { name, kind, default })
            }
            _ => None,
        })
        .collect()
}

/// Shows `path` in the file manager: selected in Explorer on Windows, and its folder
/// opened elsewhere.
fn reveal(path: &Path) {
    #[cfg(windows)]
    let mut command = {
        let mut command = std::process::Command::new("explorer");
        command.arg(format!("/select,{}", path.display()));
        command
    };
    #[cfg(not(windows))]
    let mut command = {
        let mut command = std::process::Command::new("xdg-open");
        command.arg(path.parent().unwrap_or(path));
        command
    };
    let _ = command.spawn();
}

/// What the window shows before the map is saved, when instance names have nothing to
/// be relative to.
fn unsaved_state(ui: &mut egui::Ui, commands: &mut Vec<Command>) {
    ui.add_space(24.0);
    ui.vertical_centered(|ui| {
        ui.label(RichText::new(icon::FLOPPY_DISK).size(32.0).color(muted(ui)));
        ui.label(RichText::new("Save the map first").strong());
        ui.label(
            RichText::new(
                "An instance names its map relative to the folder of the map that holds it, so the \
                 browser lists instance maps once this map has a folder.",
            )
            .color(muted(ui)),
        );
        ui.add_space(8.0);
        if ui.button(format!("{} Pick a map file...", icon::FOLDER_OPEN)).clicked() {
            commands.push(Command::BrowseFile);
        }
    });
}

impl InstanceBrowserState {
    /// Looks for instance maps on another thread when another map is open, and takes the
    /// list in once it is ready.
    fn list(&mut self, map: &Path, instance_folders: &[PathBuf]) {
        if let Some(receiver) = &self.listing_load {
            match receiver.try_recv() {
                Ok(listing) => {
                    self.listing = Some(listing);
                    self.listing_load = None;
                    self.reveal = true;
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => self.listing_load = None,
            }
            return;
        }
        if self
            .listing
            .as_ref()
            .is_some_and(|listing| listing.map == map && listing.instance_folders == instance_folders)
        {
            return;
        }
        let (sender, receiver) = mpsc::channel();
        let map = map.to_path_buf();
        let instance_folders = instance_folders.to_vec();
        let spawned = std::thread::Builder::new()
            .name("mallet instance list".to_owned())
            .spawn(move || {
                let _ = sender.send(scan(&map, instance_folders));
            });
        if spawned.is_ok() {
            self.listing_load = Some(receiver);
        }
    }

    fn cached(&self, path: &Path) -> Option<&Result<Preview, String>> {
        self.cache
            .iter()
            .find(|(cached, _)| cached == path)
            .map(|(_, preview)| preview)
    }

    /// Takes in the preview that finished reading, and starts reading the selected map
    /// when it is not read yet.
    fn load_selected(&mut self) {
        if let Some((path, receiver)) = self.loading.take() {
            match receiver.try_recv() {
                Ok(preview) => {
                    self.cache.retain(|(cached, _)| *cached != path);
                    self.cache.push((path, preview));
                    if self.cache.len() > CACHED_PREVIEWS {
                        let _ = self.cache.remove(0);
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {
                    self.loading = Some((path, receiver));
                    return;
                }
                Err(mpsc::TryRecvError::Disconnected) => {}
            }
        }
        let Some(path) = self.selected.clone() else {
            return;
        };
        if self.cached(&path).is_some() {
            return;
        }
        let (sender, receiver) = mpsc::channel();
        let file = path.clone();
        let spawned = std::thread::Builder::new()
            .name("mallet instance preview".to_owned())
            .spawn(move || {
                let _ = sender.send(read_preview(&file));
            });
        if spawned.is_ok() {
            self.loading = Some((path, receiver));
        }
    }

    fn filtered(&self) -> Vec<usize> {
        let Some(listing) = &self.listing else {
            return Vec::new();
        };
        let search = Search::parse(&self.filter);
        listing
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| search.matches(&entry.key))
            .map(|(index, _)| index)
            .collect()
    }

    /// The list of maps, grouped by folder: a click previews one, a double-click uses it,
    /// and `steps` rows down (or up, when negative) is where the arrow keys move.
    fn list_pane(&mut self, ui: &mut egui::Ui, current: Option<&Path>, steps: i32, commands: &mut Vec<Command>) {
        let shown = self.filtered();
        let Some(listing) = &self.listing else {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("Looking for instance maps...").color(muted(ui)));
            });
            return;
        };
        if listing.entries.is_empty() {
            ui.label(RichText::new("No instance maps found. Mallet looked in:").color(muted(ui)));
            for root in &listing.searched {
                ui.label(RichText::new(root.display().to_string()).small().color(muted(ui)));
            }
            ui.add_space(6.0);
            ui.label(
                RichText::new(
                    "Put instance maps in this map's folder or a folder below it, or in the game's instance folder \
                     (InstancePath in gameinfo.txt), where the compiler looks for them.",
                )
                .color(muted(ui)),
            );
            return;
        }
        if shown.is_empty() {
            ui.label(RichText::new("No map matches the search.").color(muted(ui)));
            return;
        }
        let position = self
            .selected
            .as_ref()
            .and_then(|selected| shown.iter().position(|index| listing.entries[*index].path == *selected));
        if steps != 0 {
            let last = shown.len() as i64 - 1;
            let next = position.map_or(0, |position| (position as i64 + i64::from(steps)).clamp(0, last));
            self.selected = Some(listing.entries[shown[next as usize]].path.clone());
            self.reveal = true;
        }
        let selected = self.selected.clone();
        let mut lines: Vec<Line> = Vec::new();
        let mut last_folder: Option<&str> = None;
        for index in &shown {
            let folder = listing.entries[*index].folder.as_str();
            if last_folder != Some(folder) {
                lines.push(Line::Folder(folder));
                last_folder = Some(folder);
            }
            lines.push(Line::Map(*index));
        }
        let reveal_line = self.reveal.then(|| {
            lines.iter().position(
                |line| matches!(line, Line::Map(index) if Some(&listing.entries[*index].path) == selected.as_ref()),
            )
        });
        self.reveal = false;
        let mut clicked = None;
        let mut scroll = egui::ScrollArea::vertical().auto_shrink([false, false]);
        if let Some(Some(line)) = reveal_line {
            let visible = ui.available_height();
            scroll = scroll.vertical_scroll_offset((line as f32 * ROW_HEIGHT - visible / 2.0).max(0.0));
        }
        scroll.show_rows(ui, ROW_HEIGHT, lines.len(), |ui, range| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
            for line in &lines[range] {
                let index = match line {
                    Line::Folder(folder) => {
                        let name = if folder.is_empty() { "(beside the map)" } else { folder };
                        ui.horizontal(|ui| {
                            ui.set_height(ROW_HEIGHT);
                            ui.label(RichText::new(format!("{} {name}", icon::FOLDER)).color(muted(ui)));
                        });
                        continue;
                    }
                    Line::Map(index) => index,
                };
                let entry = &listing.entries[*index];
                let name = entry.key.rsplit('/').next().unwrap_or(&entry.key);
                let in_use = current == Some(entry.path.as_path());
                let mut text = RichText::new(name);
                if in_use {
                    text = text.color(accent(ui)).strong();
                }
                let response = ui
                    .horizontal(|ui| {
                        ui.set_height(ROW_HEIGHT);
                        ui.add_space(14.0);
                        let label = ui.selectable_label(selected.as_ref() == Some(&entry.path), text);
                        if in_use {
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(RichText::new("in use").small().color(muted(ui)));
                            });
                        }
                        label
                    })
                    .inner
                    .on_hover_text(format!("{}\n{}", entry.key, entry.path.display()));
                if response.clicked() {
                    clicked = Some(entry.path.clone());
                }
                if response.double_clicked() {
                    commands.push(Command::Use(entry.key.clone()));
                }
                response.context_menu(|ui| {
                    if ui.button(format!("{} Use", icon::CHECK)).clicked() {
                        commands.push(Command::Use(entry.key.clone()));
                        ui.close_menu();
                    }
                    if ui.button(format!("{} Open in a tab", icon::ARROW_SQUARE_OUT)).clicked() {
                        commands.push(Command::Open(entry.path.clone()));
                        ui.close_menu();
                    }
                    if ui.button(format!("{} Copy name", icon::COPY)).clicked() {
                        commands.push(Command::Copy(entry.key.clone()));
                        ui.close_menu();
                    }
                    if ui.button(format!("{} Show in folder", icon::FOLDER_OPEN)).clicked() {
                        commands.push(Command::Reveal(entry.path.clone()));
                        ui.close_menu();
                    }
                });
            }
        });
        if let Some(path) = clicked {
            self.selected = Some(path);
        }
    }

    /// The preview of the selected map, what it holds, and the buttons to use it.
    fn preview_pane(
        &mut self,
        ui: &mut egui::Ui,
        current: Option<&Path>,
        commands: &mut Vec<Command>,
        editor: &mut Editor,
        render_state: Option<&RenderState>,
    ) {
        let Some(path) = self.selected.clone() else {
            ui.centered_and_justified(|ui| {
                ui.label(RichText::new("Pick a map on the left to see it here").color(muted(ui)));
            });
            return;
        };
        let key = self
            .listing
            .as_ref()
            .and_then(|listing| listing.entries.iter().find(|entry| entry.path == path))
            .map(|entry| entry.key.clone());
        ui.horizontal(|ui| {
            let name = key.clone().unwrap_or_else(|| path.display().to_string());
            ui.label(RichText::new(&name).strong().size(15.0));
            if current == Some(path.as_path()) {
                ui.label(RichText::new("in use").color(accent(ui)));
            }
        });
        ui.label(RichText::new(path.display().to_string()).small().color(muted(ui)));
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let use_button = ui.add_enabled(key.is_some(), egui::Button::new(format!("{} Use", icon::CHECK)));
            if use_button
                .on_hover_text("Place this map: set it on the instances, or on the entity tool")
                .clicked()
            {
                if let Some(key) = &key {
                    commands.push(Command::Use(key.clone()));
                }
            }
            if ui
                .button(format!("{} Open in a tab", icon::ARROW_SQUARE_OUT))
                .on_hover_text("Edit the instance map in a tab of its own")
                .clicked()
            {
                commands.push(Command::Open(path.clone()));
            }
            if ui.button(format!("{} Show in folder", icon::FOLDER_OPEN)).clicked() {
                commands.push(Command::Reveal(path.clone()));
            }
            if let Some(key) = &key {
                if ui
                    .button(icon::COPY)
                    .on_hover_text("Copy the name an instance places it by")
                    .clicked()
                {
                    commands.push(Command::Copy(key.clone()));
                }
            }
        });
        ui.separator();
        let loading = self.loading.as_ref().is_some_and(|(loading, _)| *loading == path);
        let Self {
            orbit,
            spin,
            look,
            gpu,
            texture,
            scene,
            cache,
            pick,
            ..
        } = self;
        let Some(preview) = cache
            .iter()
            .find(|(cached, _)| *cached == path)
            .map(|(_, preview)| preview)
        else {
            if loading {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("Reading the map...").color(muted(ui)));
                });
            }
            return;
        };
        let preview = match preview {
            Ok(preview) => preview,
            Err(error) => {
                ui.label(RichText::new(format!("Could not read this map: {error}")).color(warning(ui)));
                return;
            }
        };
        egui::SidePanel::right("instance_browser_details")
            .resizable(true)
            .default_width(240.0)
            .width_range(180.0..=380.0)
            .show_inside(ui, |ui| details(ui, preview));
        egui::CentralPanel::default().show_inside(ui, |ui| {
            ui.horizontal(|ui| {
                if ui
                    .selectable_label(false, "3D")
                    .on_hover_text("Look at it from an angle")
                    .clicked()
                {
                    *orbit = Orbit {
                        zoom: orbit.zoom,
                        ..Orbit::default()
                    };
                }
                if ui
                    .selectable_label(false, "Top")
                    .on_hover_text("Look straight down")
                    .clicked()
                {
                    *orbit = Orbit {
                        yaw: 0.0,
                        pitch: 90.0,
                        zoom: orbit.zoom,
                    };
                }
                if ui
                    .selectable_label(false, "Front")
                    .on_hover_text("Look along the Y axis")
                    .clicked()
                {
                    *orbit = Orbit {
                        yaw: 90.0,
                        pitch: 0.0,
                        zoom: orbit.zoom,
                    };
                }
                if ui
                    .selectable_label(false, "Side")
                    .on_hover_text("Look along the X axis")
                    .clicked()
                {
                    *orbit = Orbit {
                        yaw: 0.0,
                        pitch: 0.0,
                        zoom: orbit.zoom,
                    };
                }
                ui.toggle_value(spin, format!("{} Turn", icon::ARROWS_CLOCKWISE))
                    .on_hover_text("Turn the preview by itself");
                if render_state.is_some() {
                    ui.separator();
                    ui.selectable_value(look, Look::Textured, "Textured")
                        .on_hover_text("Its textures and models, as the camera view draws them");
                    ui.selectable_value(look, Look::Lit, "Lit")
                        .on_hover_text("Lit by its own lights, as the lighting preview draws them");
                    ui.selectable_value(look, Look::Wireframe, "Wireframe")
                        .on_hover_text("Every brush edge");
                }
            });
            let Some(render_state) = render_state else {
                draw_preview(ui, preview, orbit, *spin);
                return;
            };
            let generation = editor.instances.generation();
            let in_use = current == Some(path.as_path());
            let replacements = replacements(preview, editor, pick, in_use);
            let stale = scene.as_ref().is_none_or(|built| {
                built.path != path || built.generation != generation || built.replacements != replacements
            });
            if stale {
                if let Some(vmf) = &preview.vmf {
                    let placement = Placement {
                        matrix: DMat4::IDENTITY,
                        name: None,
                        style: FixupStyle::None,
                        replacements: replacements.clone(),
                    };
                    let placed = instance::place(vmf, &placement);
                    *scene = Some(PreviewScene {
                        path: path.clone(),
                        generation,
                        replacements,
                        scene: editor.preview_scene(&placed, &path),
                    });
                }
            }
            let Some(built) = scene.as_mut() else {
                return;
            };
            built.scene.show_models(&editor.models);
            let target = GpuTarget {
                render_state,
                gpu,
                texture,
            };
            render_preview(ui, preview, &built.scene, orbit, *spin, *look, editor, target);
        });
    }

    fn bottom_bar(&mut self, ui: &mut egui::Ui, folder: &Path, commands: &mut Vec<Command>) {
        ui.add_space(2.0);
        ui.horizontal_wrapped(|ui| {
            SearchBox {
                hint: "such as door !large",
                help: "Every word must be in the map's name or folder. Start a word with ! to leave out maps that \
                       have it. * stands for any text and ? for one character.",
                width: 200.0,
            }
            .show(ui, &mut self.filter, &mut self.filter_history, &mut self.focus_search);
            ui.separator();
            let count = self.listing.as_ref().map_or(0, |listing| listing.entries.len());
            let shown = self.filtered().len();
            let text = if shown == count {
                format!("{} instance maps", thousands(count))
            } else {
                format!("{} of {} instance maps", thousands(shown), thousands(count))
            };
            ui.label(RichText::new(text).color(muted(ui)));
            if self.listing.as_ref().is_some_and(|listing| listing.truncated) {
                ui.label(RichText::new("(list cut short)").color(warning(ui)));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .button(format!("{} Rescan", icon::ARROW_CLOCKWISE))
                    .on_hover_text("Look for instance maps again")
                    .clicked()
                {
                    commands.push(Command::Rescan);
                }
                if ui
                    .button(format!("{} Other map...", icon::FOLDER_OPEN))
                    .on_hover_text(format!(
                        "Pick a map file anywhere; its name is made relative to {} when VBSP can find it from there",
                        folder.display()
                    ))
                    .clicked()
                {
                    commands.push(Command::BrowseFile);
                }
            });
        });
    }
}

/// What the map holds: its size, brushes and entities, the `$variables` it takes and the
/// maps its own instances place.
fn details(ui: &mut egui::Ui, preview: &Preview) {
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.label(RichText::new("Contents").strong());
        if !preview.bounds.is_empty() {
            let size = preview.bounds.size();
            ui.label(format!(
                "Size {} x {} x {}",
                size.x.round(),
                size.y.round(),
                size.z.round()
            ));
        }
        ui.label(format!(
            "{} brushes, {} entities",
            thousands(preview.brushes),
            thousands(preview.entities)
        ));
        if preview.custom_origin {
            ui.label(RichText::new("Placed from its func_instance_origin").color(muted(ui)));
        }
        if preview.truncated {
            ui.label(RichText::new("Too many brushes to draw them all").color(warning(ui)));
        }
        ui.add_space(6.0);
        ui.label(RichText::new("Parameters").strong());
        if preview.parameters.is_empty() {
            ui.label(RichText::new("None: it has no func_instance_parms").color(muted(ui)));
        } else {
            egui::Grid::new("instance_parameters").striped(true).show(ui, |ui| {
                for parameter in &preview.parameters {
                    ui.label(RichText::new(&parameter.name).monospace());
                    ui.label(RichText::new(&parameter.kind).color(muted(ui)));
                    ui.label(&parameter.default);
                    ui.end_row();
                }
            });
            ui.label(
                RichText::new("Set them on the instance as replace01, replace02... keys: \"$name value\"")
                    .small()
                    .color(muted(ui)),
            );
        }
        if !preview.nested.is_empty() {
            ui.add_space(6.0);
            ui.label(RichText::new("Instances inside").strong());
            for file in &preview.nested {
                ui.label(RichText::new(file).small());
            }
        }
        if !preview.classes.is_empty() {
            ui.add_space(6.0);
            ui.label(RichText::new("Entities").strong());
            egui::Grid::new("instance_classes").show(ui, |ui| {
                for (class, count) in &preview.classes {
                    ui.label(RichText::new(class).small());
                    ui.label(RichText::new(thousands(*count)).small().color(muted(ui)));
                    ui.end_row();
                }
            });
        }
    });
}

/// What each of the map's `$variables` stands for in the preview: the default its
/// `func_instance_parms` gives, or, for the map the picked instance already places, that
/// instance's own `replaceNN` value. Longest variable first, as VBSP replaces them.
fn replacements(preview: &Preview, editor: &Editor, pick: &Pick, in_use: bool) -> Vec<(String, String)> {
    let mut replacements: Vec<(String, String)> = preview
        .parameters
        .iter()
        .filter(|parameter| !parameter.default.is_empty())
        .map(|parameter| (parameter.name.clone(), parameter.default.clone()))
        .collect();
    let own = match pick {
        Pick::Keys { ids, .. } if in_use => ids.first().and_then(|id| editor.entity(*id)).map(Placement::of),
        _ => None,
    };
    for (variable, value) in own.map(|placement| placement.replacements).unwrap_or_default() {
        replacements.retain(|(name, _)| *name != variable);
        replacements.push((variable, value));
    }
    replacements.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));
    replacements
}

/// Where the 3D preview draws: the window's graphics card, the preview's own renderer
/// and the egui texture that shows its picture.
struct GpuTarget<'a> {
    render_state: &'a RenderState,
    gpu: &'a mut Option<Renderer3D>,
    texture: &'a mut Option<egui::TextureId>,
}

/// Draws the map's scene with the 3D views' renderer, seen from `orbit` around its
/// middle, with the axes where the instance's origin goes drawn over it; dragging turns
/// the view, the wheel zooms and a double-click frames it again.
#[allow(clippy::too_many_arguments)]
fn render_preview(
    ui: &mut egui::Ui,
    preview: &Preview,
    scene: &Scene,
    orbit: &mut Orbit,
    spin: bool,
    look: Look,
    editor: &mut Editor,
    target: GpuTarget<'_>,
) {
    let (rect, response) = ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
    steer(ui, &response, orbit, spin);
    let painter = ui.painter_at(rect);
    let mut bounds = scene.bounds;
    if bounds.is_empty() {
        bounds = preview.bounds;
    }
    if bounds.is_empty() || rect.width() < 2.0 || rect.height() < 2.0 {
        painter.rect_filled(rect, 4.0, ui.visuals().extreme_bg_color);
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "This map is empty",
            egui::FontId::proportional(14.0),
            muted(ui),
        );
        return;
    }
    let camera = orbit_camera(&bounds, orbit, PREVIEW_FOV, rect);
    let scale = ui.ctx().pixels_per_point();
    let size = [
        (rect.width() * scale).round().max(1.0) as u32,
        (rect.height() * scale).round().max(1.0) as u32,
    ];
    let lighting = LightingInput {
        options: &editor.config.lighting,
        texture_lights: &editor.texture_lights,
    };
    let filter = ViewFilter {
        occlusion: false,
        grid: Default::default(),
        ..editor.view_filter()
    };
    let renderer = target
        .gpu
        .get_or_insert_with(|| super::new_renderer(target.render_state));
    let (view, recreated) = renderer.render(
        0,
        look.style(),
        scene,
        &Overlay::default(),
        &camera,
        size,
        editor.materials.as_mut(),
        &editor.models,
        lighting,
        filter,
    );
    let id = super::show_texture(target.render_state, target.texture, view, recreated);
    if renderer.textures_loading() > 0 || (look == Look::Lit && renderer.lighting_pending()) {
        ui.ctx().request_repaint();
    }
    let full = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
    painter.image(id, rect, full, Color32::WHITE);
    let radius = (bounds.size().length() * 0.5).max(32.0);
    draw_origin(&painter, &camera, rect, (radius * 0.08).max(16.0));
    painter.text(
        rect.left_bottom() + egui::vec2(8.0, -6.0),
        egui::Align2::LEFT_BOTTOM,
        "Drag to turn, wheel to zoom. The axes mark where the instance's origin goes.",
        egui::FontId::proportional(11.0),
        Color32::from_white_alpha(170),
    );
}

/// A camera looking at the middle of `bounds` from `orbit`, far enough back that all of
/// it fits in `rect` at zoom 1.
fn orbit_camera(bounds: &Bounds, orbit: &Orbit, fov: f64, rect: egui::Rect) -> Camera3D {
    let mut camera = Camera3D::new();
    camera.yaw = f64::from(orbit.yaw);
    camera.pitch = -f64::from(orbit.pitch);
    camera.fov = fov;
    camera.aspect = f64::from(rect.width() / rect.height());
    let radius = (bounds.size().length() * 0.5).max(32.0);
    let across = (fov * 0.5).to_radians();
    let down = (across.tan() / camera.aspect).atan();
    let distance = radius / across.min(down).sin() / f64::from(orbit.zoom);
    camera.position = bounds.center() - camera.forward() * distance;
    camera.far = (distance + radius * 4.0).max(4096.0);
    camera
}

/// Draws the X, Y and Z axes at the map's origin as `camera` sees it in `rect`.
fn draw_origin(painter: &egui::Painter, camera: &Camera3D, rect: egui::Rect, length: f64) {
    let right = camera.right();
    let forward = camera.forward();
    let up = right.cross(forward);
    let focal = f64::from(rect.width()) * 0.5 / (camera.fov * 0.5).to_radians().tan();
    let middle = rect.center();
    let project = |point: glam::DVec3| -> Option<egui::Pos2> {
        let offset = point - camera.position;
        let depth = offset.dot(forward);
        (depth > 1.0).then(|| {
            egui::pos2(
                middle.x + (offset.dot(right) * focal / depth) as f32,
                middle.y - (offset.dot(up) * focal / depth) as f32,
            )
        })
    };
    let Some(origin) = project(glam::DVec3::ZERO) else {
        return;
    };
    for (direction, colour) in [
        (glam::DVec3::X, Color32::from_rgb(0xe0, 0x50, 0x50)),
        (glam::DVec3::Y, Color32::from_rgb(0x50, 0xc0, 0x50)),
        (glam::DVec3::Z, Color32::from_rgb(0x50, 0x80, 0xe0)),
    ] {
        if let Some(tip) = project(direction * length) {
            painter.line_segment([origin, tip], egui::Stroke::new(2.0_f32, colour));
        }
    }
}

/// Turns and zooms `orbit` by what the pointer did on the preview, and turns it by itself
/// while `spin` is on.
fn steer(ui: &egui::Ui, response: &egui::Response, orbit: &mut Orbit, spin: bool) {
    if response.dragged() {
        let delta = response.drag_delta();
        orbit.yaw -= delta.x * 0.4;
        orbit.pitch = (orbit.pitch + delta.y * 0.4).clamp(-89.0, 89.0);
    }
    if response.hovered() {
        let scroll = ui.input(|input| input.smooth_scroll_delta.y);
        if scroll != 0.0 {
            orbit.zoom = (orbit.zoom * (scroll * 0.002).exp()).clamp(0.2, 20.0);
        }
    }
    if response.double_clicked() {
        orbit.zoom = 1.0;
    }
    if spin && !response.dragged() {
        let dt = ui.input(|input| input.stable_dt).min(0.1);
        orbit.yaw = (orbit.yaw + SPIN_SPEED * dt) % 360.0;
        ui.ctx().request_repaint();
    }
}

/// Draws the map's brushes as lines and its point entities as dots, seen from `orbit`,
/// when there is no graphics card to draw it with the 3D views' renderer.
fn draw_preview(ui: &mut egui::Ui, preview: &Preview, orbit: &mut Orbit, spin: bool) {
    let (rect, response) = ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, ui.visuals().extreme_bg_color);
    steer(ui, &response, orbit, spin);
    if preview.bounds.is_empty() {
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "This map is empty",
            egui::FontId::proportional(14.0),
            muted(ui),
        );
        return;
    }
    let center = preview.bounds.center().as_vec3();
    let radius = (preview.bounds.size().length() as f32 * 0.5).max(16.0);
    let (yaw, pitch) = (orbit.yaw.to_radians(), orbit.pitch.to_radians());
    let forward = Vec3::new(pitch.cos() * yaw.cos(), pitch.cos() * yaw.sin(), -pitch.sin());
    let right = forward.cross(Vec3::Z).try_normalize().unwrap_or(Vec3::Y);
    let up = right.cross(forward);
    let scale = rect.width().min(rect.height()) * 0.45 * orbit.zoom / radius;
    let middle = Vec2::new(rect.center().x, rect.center().y);
    let project = |point: Vec3| -> (egui::Pos2, f32) {
        let offset = point - center;
        let screen = middle + Vec2::new(offset.dot(right), -offset.dot(up)) * scale;
        (egui::pos2(screen.x, screen.y), offset.dot(forward) / radius)
    };
    let world = ui.visuals().text_color();
    let brush_entity = accent(ui);
    let mut shapes = Vec::with_capacity(preview.edges.len() + preview.points.len());
    for ([start, end], entity) in &preview.edges {
        let (a, depth_a) = project(*start);
        let (b, depth_b) = project(*end);
        let depth = ((depth_a + depth_b) * 0.5).clamp(-1.0, 1.0);
        let alpha = 0.35 + 0.5 * (1.0 - (depth + 1.0) * 0.5);
        let colour = if *entity { brush_entity } else { world };
        shapes.push(egui::Shape::line_segment(
            [a, b],
            egui::Stroke::new(1.0_f32, colour.gamma_multiply(alpha)),
        ));
    }
    for (point, nested) in &preview.points {
        let (position, _) = project(*point);
        let colour = if *nested {
            Color32::from_rgb(0xd0, 0x7c, 0xf0)
        } else {
            Color32::from_rgb(0xf0, 0xb4, 0x40)
        };
        shapes.push(egui::Shape::rect_filled(
            egui::Rect::from_center_size(position, egui::vec2(5.0, 5.0)),
            1.0,
            colour,
        ));
    }
    let (origin, _) = project(Vec3::ZERO);
    let axis = 16.0_f32.max(radius * 0.08);
    for (direction, colour) in [
        (Vec3::X, Color32::from_rgb(0xe0, 0x50, 0x50)),
        (Vec3::Y, Color32::from_rgb(0x50, 0xc0, 0x50)),
        (Vec3::Z, Color32::from_rgb(0x50, 0x80, 0xe0)),
    ] {
        let (tip, _) = project(direction * axis);
        shapes.push(egui::Shape::line_segment(
            [origin, tip],
            egui::Stroke::new(2.0_f32, colour),
        ));
    }
    painter.extend(shapes);
    painter.text(
        rect.left_bottom() + egui::vec2(8.0, -6.0),
        egui::Align2::LEFT_BOTTOM,
        "Drag to turn, wheel to zoom. The axes mark where the instance's origin goes.",
        egui::FontId::proportional(11.0),
        muted(ui),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("mallet-instance-names-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("mapsrc/instances/kit")).unwrap();
        std::fs::create_dir_all(root.join("game/maps/instances/shared")).unwrap();
        canonical(&root)
    }

    #[test]
    fn names_maps_the_way_the_compiler_finds_them() {
        let root = folder("names");
        let tile = root.join("mapsrc/instances/kit/tile.vmf");
        let shared = root.join("game/maps/instances/shared/door.vmf");
        let outside = root.join("elsewhere.vmf");
        for path in [&tile, &shared, &outside] {
            std::fs::write(path, "world\n{\n}\n").unwrap();
        }
        let lookup = Lookup {
            folder: root.join("mapsrc"),
            instance_folders: vec![root.join("game/maps/instances")],
        };
        assert_eq!(lookup.key_for(&tile).as_deref(), Some("instances/kit/tile.vmf"));
        assert_eq!(lookup.key_for(&shared).as_deref(), Some("shared/door.vmf"));
        assert_eq!(lookup.key_for(&outside).as_deref(), Some("../elsewhere.vmf"));
        assert!(lookup.resolve("kit/tile.vmf").is_none(), "no instances folder of its own is searched");
        let without = Lookup {
            instance_folders: Vec::new(),
            ..lookup
        };
        assert!(without.key_for(&shared).as_deref() != Some("shared/door.vmf"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
