//! The sound browser: every sound file the game mounts and every game sound its scripts
//! and Lua files define, laid out like the texture, model and soundscape browsers. A
//! sidebar narrows the files to a source and a folder, or the game sounds to a script;
//! the pane on the right draws the picked sound's wave with its loop point, says what a
//! game sound plays, and plays it; and double-clicking one puts it on the selected
//! entities or makes it the sound of new `ambient_generic` entities.

use std::collections::hash_map::DefaultHasher;
use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use eframe::egui::{self, RichText};
use egui_phosphor::regular as icon;
use mallet_content::{GameFs, SoundData};
use mallet_vmf::sound::{split_sound_name, Interval, ScriptSound};
use mallet_vmf::EntityItem;

use super::asset_browser::{
    self, accent, chip, hidden_paths, in_folder, muted, remember, restore_hidden, thousands, toggle_chip,
    toggle_favourite, warning, Catalog, FolderPick, Listing, Received, Search, SearchBox,
};
use super::model_browser::Pick;
use super::soundscape_browser::list_steps;
use super::MalletApp;
use crate::config::{SoundBrowserView, SoundKinds};
use crate::dock_layout::DockPane;
use crate::editor::{Editor, Tool, AMBIENT_CLASS, AMBIENT_SOUND_KEY};
use crate::sound::{AuditionStatus, SoundLookup};

const SIDEBAR_WIDTH: f32 = 240.0;
const DETAILS_WIDTH: f32 = 420.0;
const ROW_HEIGHT: f32 = 20.0;
const WAVE_HEIGHT: f32 = 96.0;
/// How many columns a drawn wave has at most.
const WAVE_COLUMNS: usize = 900;
/// The kinds of sound file the engine plays.
const EXTENSIONS: [&str; 3] = [".wav", ".mp3", ".ogg"];
/// How often the window draws again while a sound loads or plays, so the playhead moves.
const PLAYING_REPAINT: Duration = Duration::from_millis(30);

/// One game sound of the list.
struct ScriptEntry {
    name: String,
    /// The name in lower case, which searches and the map's entities are matched on.
    key: String,
    /// The script or Lua file that defines it.
    file: String,
    lua: bool,
}

/// What the used sounds were counted from: the map's geometry generation and the
/// reading of the scripts.
type UsedFrom = (u64, Option<u64>);

/// The game sounds sorted by name, rebuilt when the scripts are read again.
struct ScriptList {
    /// Which reading of the scripts the list was built from.
    built_from: u64,
    entries: Vec<ScriptEntry>,
    /// The files that define them, with how many each defines and whether it is Lua.
    files: Vec<(String, usize, bool)>,
}

/// What the picked sound will be used for, worked out each frame.
struct Target {
    /// The sound in use now, as the list names it in lower case, to highlight it.
    current: Option<String>,
    /// What the Use button does, such as "Use on 3 entities".
    action: String,
}

/// A sound file's wave, drawn in the details pane.
struct Waveform {
    /// The file under `sound/` it was made from.
    file: String,
    /// The lowest and highest sample of each column, from -1 to 1.
    columns: Vec<[f32; 2]>,
    seconds: f64,
    /// Where the file repeats from, in seconds.
    loop_start: Option<f64>,
    rate: u32,
    channels: u16,
}

/// What the sound browser remembers between frames.
#[derive(Default)]
pub(super) struct SoundBrowserState {
    pub(super) pick: Pick,
    /// Whether the window was open last frame, to tell when it opens.
    was_open: bool,
    /// The filters, saved to the settings when they change.
    view: SoundBrowserView,
    /// Whether `view` has been read from the settings yet.
    view_loaded: bool,
    /// The editor's count of game changes when the search was last dropped for one.
    game_changes: u32,
    /// The game's sound files, by their path under `sound/`.
    catalog: Catalog<()>,
    /// How many file listings have arrived, so the filtered list knows when to start over.
    listings: u64,
    hidden_sources: HashSet<usize>,
    scripts: Option<ScriptList>,
    /// The sound clicked last, as the list names it, shown in the details pane.
    selected: Option<String>,
    /// The sounds the map's entities name, in lower case, cached per geometry generation
    /// and reading of the scripts.
    used: Option<(UsedFrom, Arc<HashSet<String>>)>,
    /// The rows passing every filter, kept until a filter or a listing changes.
    shown: Option<(u64, Arc<Vec<usize>>)>,
    waveform: Option<Waveform>,
    folder_search: String,
    reveal_folder: bool,
    focus_search: bool,
    /// Scroll the list to the selected sound this frame.
    reveal: bool,
    /// Bring the selected row into view this frame, scrolling no further than needed.
    follow: bool,
    /// The selection was just picked by hand, which starts it playing when listening is
    /// automatic.
    picked: bool,
    /// Where the window was last frame, so the keys move through the list only while
    /// the mouse is over it.
    window: Option<egui::Rect>,
}

/// A sound to play from the browser.
enum Play {
    File(String),
    /// A game sound, and which of its files to play instead of a random one.
    Script(String, Option<usize>),
}

/// Something the browser asks for once it is drawn.
enum Command {
    Use(String),
    Copy(String),
    Play(Play),
    Seek(f64),
    Stop,
    Reload,
}

impl MalletApp {
    /// Opens the sound browser to pick a sound for `pick`.
    pub(super) fn open_sound_browser(&mut self, editor: &mut Editor, pick: Pick) {
        editor.sound_browser_open = true;
        self.sound_browser.pick = pick;
        self.sound_browser.was_open = true;
        self.sound_browser.focus_search = true;
        self.sound_browser.select_current(editor);
    }

    pub(super) fn sound_browser_window(&mut self, ctx: &egui::Context, editor: &mut Editor) {
        if !self.sound_browser.view_loaded {
            self.sound_browser.view = editor.config.sound_browser_view.clone();
            self.sound_browser.view_loaded = true;
            self.sound_browser.game_changes = editor.game_changes;
        }
        if self.sound_browser.game_changes != editor.game_changes {
            self.sound_browser.game_changes = editor.game_changes;
            self.sound_browser.view.clear_search();
            self.sound_browser.selected = None;
        }
        if let Some(filter) = editor.sound_browser_filter.take() {
            self.sound_browser.view.filter = filter;
        }
        if !editor.sound_browser_open {
            if self.sound_browser.was_open {
                self.sound_browser.was_open = false;
                self.sound_browser.waveform = None;
                editor.sound.stop_audition();
                if self.sound_browser.view != editor.config.sound_browser_view {
                    editor.config.sound_browser_view = self.sound_browser.view.clone();
                    editor.save_config();
                }
            }
            return;
        }
        let Some(filesystem) = editor.materials.as_ref().map(|materials| materials.shared_filesystem()) else {
            editor.sound_browser_open = false;
            editor.message = "Choose a game folder first, so there are sounds to browse".to_owned();
            return;
        };
        if !self.sound_browser.was_open {
            let ids = editor.sound_targets();
            let pick = if ids.is_empty() {
                Pick::NewEntity
            } else {
                Pick::Keys {
                    ids,
                    key: AMBIENT_SOUND_KEY.to_owned(),
                }
            };
            self.open_sound_browser(editor, pick);
        }
        let game = editor.game_dir().map(PathBuf::from).unwrap_or_default();
        let state = &mut self.sound_browser;
        state.start(&game, &filesystem);
        state.receive(ctx);
        state.list_scripts(editor);
        let used = state.used_sounds(editor);
        let target = state.target(editor);
        let shown = state.filtered(&used);
        let playing = editor.sound.audition();
        let scripts_read = editor.sound.game_sounds().is_some();

        let title = match &state.pick {
            Pick::NewEntity => format!("{} Sounds: pick the sound for new entities", icon::SPEAKER_HIGH),
            Pick::Keys { ids, .. } if ids.len() == 1 => {
                format!("{} Sounds: pick the entity's sound", icon::SPEAKER_HIGH)
            }
            Pick::Keys { ids, .. } => format!(
                "{} Sounds: pick the sound of {} entities",
                icon::SPEAKER_HIGH,
                ids.len()
            ),
        };
        let mut open = true;
        let mut commands = Vec::new();
        let over_window = ctx
            .pointer_hover_pos()
            .zip(state.window)
            .is_some_and(|(pointer, window)| window.contains(pointer));
        let keys = over_window && !ctx.wants_keyboard_input();
        let steps = if keys { list_steps(ctx) } else { 0 };
        if keys {
            state.read_keys(ctx, playing.as_ref(), &mut commands);
        }
        let window = super::dialogs::show(
            ctx,
            DockPane::Sounds,
            title,
            Some(&mut open),
            |window| {
                window
                    .id(egui::Id::new("sound_browser"))
                    .default_size([1120.0, 700.0])
                    .max_height(ctx.screen_rect().height() - 60.0)
                    .min_width(720.0)
                    .min_height(360.0)
                    .resizable(true)
                    .collapsible(false)
            },
            |ui| {
                egui::TopBottomPanel::top("sound_browser_tools")
                    .show_inside(ui, |ui| state.toolbar(ui, used.len(), &mut commands));
                egui::TopBottomPanel::bottom("sound_browser_status")
                    .show_inside(ui, |ui| state.status(ui, editor, shown.len(), &target, &mut commands));
                egui::SidePanel::left("sound_browser_sources")
                    .resizable(true)
                    .default_width(SIDEBAR_WIDTH)
                    .width_range(170.0..=400.0)
                    .show_inside(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("sound_sidebar")
                            .auto_shrink([false, false])
                            .show(ui, |ui| state.sidebar(ui));
                    });
                egui::SidePanel::right("sound_browser_details")
                    .resizable(true)
                    .default_width(DETAILS_WIDTH)
                    .width_range(300.0..=680.0)
                    .show_inside(ui, |ui| {
                        state.details(ui, editor, &target, playing.as_ref(), &mut commands);
                    });
                egui::CentralPanel::default().show_inside(ui, |ui| {
                    state.list_pane(
                        ui,
                        &shown,
                        &used,
                        &target,
                        playing.as_ref(),
                        steps,
                        scripts_read,
                        &mut commands,
                    );
                });
            },
        );
        state.window = window.map(|window| window.response.rect);
        if std::mem::take(&mut state.picked) && state.view.listen_on_select {
            if let Some(play) = state.play_selected() {
                commands.push(Command::Play(play));
            }
        }
        if playing
            .as_ref()
            .is_some_and(|playing| matches!(playing.state, "playing" | "loading"))
        {
            ctx.request_repaint_after(PLAYING_REPAINT);
        }
        state.save_view(ctx, editor);
        for command in commands {
            match command {
                Command::Use(name) => {
                    remember(&mut self.sound_browser.view.recent, &name);
                    let pick = self.sound_browser.pick.clone();
                    if let Err(error) = use_sound(editor, &pick, &name) {
                        editor.message = error;
                    }
                    editor.sound_browser_open = false;
                }
                Command::Copy(name) => {
                    editor.message = format!("Copied {name}");
                    editor.system_clipboard = Some(name);
                }
                Command::Play(Play::File(file)) => editor.sound.audition_file(&file),
                Command::Play(Play::Script(name, wave)) => editor.sound.audition_sound(&name, wave),
                Command::Seek(seconds) => editor.sound.seek_audition(seconds),
                Command::Stop => editor.sound.stop_audition(),
                Command::Reload => {
                    self.sound_browser.catalog.reset();
                    self.sound_browser.waveform = None;
                    editor.sound.reload_scripts();
                }
            }
        }
        if !open {
            editor.sound_browser_open = false;
        }
    }
}

/// Puts a picked sound where `pick` says: on the entities' key, or on the entity tool,
/// which switches to `ambient_generic` when it places another class.
fn use_sound(editor: &mut Editor, pick: &Pick, name: &str) -> Result<(), String> {
    match pick {
        Pick::Keys { ids, key } => {
            editor.set_key_on(ids, key, name)?;
            editor.message = match ids.len() {
                1 => format!("Set the sound to {name}"),
                count => format!("Set the sound of {count} entities to {name}"),
            };
        }
        Pick::NewEntity => {
            editor.new_sound = name.to_owned();
            if !editor.entity_class.trim().eq_ignore_ascii_case(AMBIENT_CLASS) {
                editor.entity_class = AMBIENT_CLASS.to_owned();
            }
            editor.set_tool(Tool::Entity);
            editor.message = format!("The entity tool now places {AMBIENT_CLASS} with {name}");
        }
    }
    Ok(())
}

/// The game's sound files by their path under `sound/`, with where each comes from.
fn list_files(game: PathBuf, filesystem: &GameFs) -> Listing<()> {
    let entries = filesystem
        .list_sourced("sound/", "")
        .into_iter()
        .filter(|(path, _)| EXTENSIONS.iter().any(|extension| path.ends_with(extension)))
        .filter_map(|(path, sources)| Some((path.strip_prefix("sound/")?.to_owned(), sources)))
        .collect();
    Listing::new(game, entries, filesystem.sources().to_vec(), |name| name, ())
}

impl SoundBrowserState {
    /// Lists the game's sound files in the background, once per game.
    fn start(&mut self, game: &Path, filesystem: &Arc<GameFs>) {
        let (reader, listed) = (Arc::clone(filesystem), game.to_path_buf());
        if self.catalog.list(game, move || list_files(listed, &reader)) {
            self.shown = None;
            self.waveform = None;
        }
    }

    /// Takes in a finished listing of the files.
    fn receive(&mut self, ctx: &egui::Context) {
        match self.catalog.receive(ctx) {
            Received::Nothing => return,
            Received::Fresh => {
                let Some(listing) = &self.catalog.listing else {
                    return;
                };
                self.hidden_sources = restore_hidden(&listing.sources, &self.view.hidden_sources);
                let gone = |folder: &String| !listing.folders.contains(folder);
                if self.view.folder.as_ref().is_some_and(gone) {
                    self.view.folder = None;
                }
                self.reveal_folder = true;
            }
            Received::Refreshed { .. } => {}
        }
        self.listings += 1;
        self.reveal = true;
    }

    /// Sorts the game sounds by name once the scripts are read, and again when they or
    /// the Lua files were read anew. A name both a script and a Lua file define shows
    /// once, as the script's.
    fn list_scripts(&mut self, editor: &Editor) {
        let generation = editor.sound.library_generation();
        if self.scripts.as_ref().is_some_and(|list| list.built_from == generation) {
            return;
        }
        let scripted = editor.sound.game_sounds().into_iter().flat_map(|sounds| sounds.iter());
        let lua = editor.sound.lua_sounds().into_iter().flatten();
        let mut seen = HashSet::new();
        let mut entries: Vec<ScriptEntry> = scripted
            .map(|sound| (sound, false))
            .chain(lua.map(|sound| (sound, true)))
            .filter(|(sound, _)| seen.insert(sound.name.to_ascii_lowercase()))
            .map(|(sound, lua)| ScriptEntry {
                name: sound.name.clone(),
                key: sound.name.to_ascii_lowercase(),
                file: sound.file.clone(),
                lua,
            })
            .collect();
        entries.sort_by(|a, b| a.key.cmp(&b.key));
        let mut files: Vec<(String, usize, bool)> = Vec::new();
        for entry in &entries {
            match files.iter_mut().find(|(file, _, _)| *file == entry.file) {
                Some((_, defined, _)) => *defined += 1,
                None => files.push((entry.file.clone(), 1, entry.lua)),
            }
        }
        files.sort_by(|a, b| (a.2, &a.0).cmp(&(b.2, &b.0)));
        let gone = |script: &String| !files.iter().any(|(file, _, _)| file == script);
        if !entries.is_empty() && self.view.script.as_ref().is_some_and(gone) {
            self.view.script = None;
        }
        self.scripts = Some(ScriptList {
            built_from: generation,
            entries,
            files,
        });
    }

    /// Selects the sound in use where the pick goes, and shows the files or the game
    /// sounds by which of them it is, so the browser opens on it.
    fn select_current(&mut self, editor: &Editor) {
        let current = match &self.pick {
            Pick::Keys { ids, key } => ids
                .first()
                .and_then(|id| editor.entity(*id))
                .and_then(|entity| entity.get(key))
                .map(str::to_owned),
            Pick::NewEntity => Some(editor.new_sound.clone()),
        };
        let Some(current) = current
            .map(|name| name.trim().to_owned())
            .filter(|name| !name.is_empty())
        else {
            return;
        };
        if is_file_name(&current) {
            self.view.kinds = SoundKinds::Files;
            self.selected = Some(split_sound_name(&current).1);
        } else {
            self.view.kinds = SoundKinds::Scripts;
            self.selected = Some(current);
        }
        self.reveal = true;
    }

    fn target(&self, editor: &Editor) -> Target {
        match &self.pick {
            Pick::Keys { ids, key } => {
                let mut values = ids
                    .iter()
                    .filter_map(|id| editor.entity(*id))
                    .map(|entity| list_key(entity.get(key).unwrap_or_default()));
                let first = values.next();
                let same = first.is_some() && values.all(|value| Some(&value) == first.as_ref());
                Target {
                    current: first.filter(|name| same && !name.is_empty()),
                    action: match ids.len() {
                        1 => "Use on the entity".to_owned(),
                        count => format!("Use on {count} entities"),
                    },
                }
            }
            Pick::NewEntity => Target {
                current: Some(list_key(&editor.new_sound)).filter(|name| !name.is_empty()),
                action: "Use for new entities".to_owned(),
            },
        }
    }

    /// Every sound the map's entities name in any of their keys, recounted when the map
    /// or the scripts change: files by their path under `sound/` and game sounds by name,
    /// lower case. A value counts when it names a sound file or a game sound the scripts
    /// define, so other keys' values are left out; a plain number never counts, since
    /// some addons name game sounds "1" and "2".
    fn used_sounds(&mut self, editor: &Editor) -> Arc<HashSet<String>> {
        let scripts = self.scripts.as_ref();
        let generation = (editor.scene.geometry_generation, scripts.map(|list| list.built_from));
        let game_sound = |key: &str| {
            key.parse::<f64>().is_err()
                && scripts.is_some_and(|list| list.entries.binary_search_by(|entry| entry.key.as_str().cmp(key)).is_ok())
        };
        if let Some((cached, used)) = &self.used {
            if *cached == generation {
                return Arc::clone(used);
            }
        }
        let used: HashSet<String> = editor
            .document
            .as_ref()
            .into_iter()
            .flat_map(|document| document.vmf.entities())
            .flat_map(|entity| entity.items.iter())
            .filter_map(|item| match item {
                EntityItem::Key(pair) if !pair.value.trim().is_empty() => Some(&pair.value),
                _ => None,
            })
            .filter(|value| is_file_name(value.trim()) || game_sound(&value.trim().to_ascii_lowercase()))
            .map(|value| list_key(value))
            .collect();
        let used = Arc::new(used);
        self.used = Some((generation, Arc::clone(&used)));
        used
    }

    /// The rows passing every filter, in name order: indices into the file listing or
    /// into the game sounds, by which of them shows. Worked out again only when a filter
    /// or a listing changed, since a game has tens of thousands of sound files.
    fn filtered(&mut self, used: &Arc<HashSet<String>>) -> Arc<Vec<usize>> {
        let mut hasher = DefaultHasher::new();
        let view = &self.view;
        (
            view.kinds == SoundKinds::Files,
            &view.filter,
            &view.folder,
            &view.script,
        )
            .hash(&mut hasher);
        (
            view.used_only,
            view.starred_only,
            view.show_wav,
            view.show_mp3,
            view.show_ogg,
        )
            .hash(&mut hasher);
        let mut hidden: Vec<usize> = self.hidden_sources.iter().copied().collect();
        hidden.sort_unstable();
        hidden.hash(&mut hasher);
        self.listings.hash(&mut hasher);
        self.scripts.as_ref().map(|list| list.built_from).hash(&mut hasher);
        if view.starred_only {
            view.favourites.hash(&mut hasher);
        }
        if view.used_only {
            self.used.as_ref().map(|(generation, _)| generation).hash(&mut hasher);
        }
        let key = hasher.finish();
        if let Some((cached, shown)) = &self.shown {
            if *cached == key {
                return Arc::clone(shown);
            }
        }
        let search = Search::parse(&view.filter);
        let starred = |name: &str| {
            view.favourites
                .iter()
                .any(|favourite| favourite.eq_ignore_ascii_case(name))
        };
        let shown: Vec<usize> = match view.kinds {
            SoundKinds::Files => self
                .catalog
                .listing
                .iter()
                .flat_map(|listing| listing.entries.iter().enumerate())
                .filter(|(_, (name, _))| {
                    (view.show_wav || !name.ends_with(".wav"))
                        && (view.show_mp3 || !name.ends_with(".mp3"))
                        && (view.show_ogg || !name.ends_with(".ogg"))
                })
                .filter(|(_, (_, sources))| sources.iter().any(|source| !self.hidden_sources.contains(source)))
                .filter(|(_, (name, _))| view.folder.as_deref().is_none_or(|folder| in_folder(name, folder)))
                .filter(|(_, (name, _))| !view.used_only || used.contains(name.as_str()))
                .filter(|(_, (name, _))| !view.starred_only || starred(name))
                .filter(|(_, (name, _))| search.matches(name))
                .map(|(index, _)| index)
                .collect(),
            SoundKinds::Scripts => self
                .scripts
                .iter()
                .flat_map(|list| list.entries.iter().enumerate())
                .filter(|(_, entry)| view.script.as_ref().is_none_or(|script| *script == entry.file))
                .filter(|(_, entry)| !view.used_only || used.contains(&entry.key))
                .filter(|(_, entry)| !view.starred_only || starred(&entry.name))
                .filter(|(_, entry)| search.matches(&entry.key))
                .map(|(index, _)| index)
                .collect(),
        };
        let shown = Arc::new(shown);
        self.shown = Some((key, Arc::clone(&shown)));
        shown
    }

    /// The name of row `index` of the list that shows.
    fn row_name(&self, index: usize) -> Option<&str> {
        match self.view.kinds {
            SoundKinds::Files => {
                let listing = self.catalog.listing.as_ref()?;
                listing.entries.get(index).map(|(name, _)| name.as_str())
            }
            SoundKinds::Scripts => {
                let list = self.scripts.as_ref()?;
                list.entries.get(index).map(|entry| entry.name.as_str())
            }
        }
    }

    /// What playing the selected sound asks for.
    fn play_selected(&self) -> Option<Play> {
        let name = self.selected.clone()?;
        Some(match self.view.kinds {
            SoundKinds::Files => Play::File(name),
            SoundKinds::Scripts => Play::Script(name, None),
        })
    }

    /// Space plays or stops the selected sound and Enter uses it, while the mouse is
    /// over the window. The keys are used up, so nothing behind the window acts on them.
    fn read_keys(&self, ctx: &egui::Context, playing: Option<&AuditionStatus>, commands: &mut Vec<Command>) {
        let pressed = |key| ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, key));
        if pressed(egui::Key::Space) {
            if self.is_playing(playing) {
                commands.push(Command::Stop);
            } else if let Some(play) = self.play_selected() {
                commands.push(Command::Play(play));
            }
        }
        if pressed(egui::Key::Enter) {
            if let Some(name) = &self.selected {
                commands.push(Command::Use(name.clone()));
            }
        }
    }

    /// Whether the selected sound is the one playing or about to.
    fn is_playing(&self, playing: Option<&AuditionStatus>) -> bool {
        let Some((playing, selected)) = playing.zip(self.selected.as_ref()) else {
            return false;
        };
        matches!(playing.state, "playing" | "loading") && playing.name.eq_ignore_ascii_case(selected)
    }

    /// The bar along the top: the search, which sounds show and the filters.
    fn toolbar(&mut self, ui: &mut egui::Ui, used: usize, commands: &mut Vec<Command>) {
        ui.add_space(2.0);
        ui.horizontal_wrapped(|ui| {
            SearchBox {
                hint: "such as drip !loop",
                help: "Every word must be in the sound's path or name. Start a word with ! to leave out sounds \
                       that have it. * stands for any text and ? for one character, such as ambient/*/wind?",
                width: 220.0,
            }
            .show(
                ui,
                &mut self.view.filter,
                &mut self.view.filter_history,
                &mut self.focus_search,
            );
            ui.separator();
            if self.view.kinds == SoundKinds::Files {
                toggle_chip(ui, &mut self.view.show_wav, "WAV", None).on_hover_text("Show WAV files");
                toggle_chip(ui, &mut self.view.show_mp3, "MP3", None).on_hover_text("Show MP3 files");
                toggle_chip(ui, &mut self.view.show_ogg, "OGG", None).on_hover_text("Show OGG files");
                ui.separator();
            }
            toggle_chip(
                ui,
                &mut self.view.starred_only,
                &format!("{} Starred", icon::STAR),
                Some(self.view.favourites.len()),
            )
            .on_hover_text("Show only the sounds you starred");
            toggle_chip(ui, &mut self.view.used_only, "Only used", Some(used))
                .on_hover_text("Show only the sounds the map's entities name");
            let automatic = toggle_chip(
                ui,
                &mut self.view.listen_on_select,
                &format!("{} Play on click", icon::PLAY),
                None,
            )
            .on_hover_text(
                "Play each sound as soon as you pick it in the list, with a click or with the arrow keys while \
                 the mouse is over this window, without pressing Play",
            );
            if automatic.clicked() && self.view.listen_on_select {
                self.picked = true;
            }
            ui.separator();
            self.recent_menu(ui);
            if ui
                .button(icon::ARROWS_CLOCKWISE)
                .on_hover_text("List the game's sound files and read its sound scripts and Lua files again")
                .clicked()
            {
                commands.push(Command::Reload);
            }
        });
        ui.add_space(2.0);
    }

    /// The sounds used last, to go back to one with a click.
    fn recent_menu(&mut self, ui: &mut egui::Ui) {
        let recent = self.view.recent.clone();
        ui.add_enabled_ui(!recent.is_empty(), |ui| {
            ui.menu_button(format!("{} Recent", icon::CLOCK_COUNTER_CLOCKWISE), |ui| {
                for name in recent {
                    if ui.button(&name).clicked() {
                        self.view.kinds = if is_file_name(&name) {
                            SoundKinds::Files
                        } else {
                            SoundKinds::Scripts
                        };
                        self.view.filter.clear();
                        self.view.folder = None;
                        self.view.script = None;
                        self.selected = Some(name);
                        self.picked = true;
                        self.reveal = true;
                        ui.close_menu();
                    }
                }
            })
            .response
            .on_hover_text("The sounds you used last");
        });
    }

    /// The sidebar: the switch between sound files and game sounds, then the sources and
    /// folders of the files, or the scripts that define the game sounds.
    fn sidebar(&mut self, ui: &mut egui::Ui) {
        let files = self.catalog.listing.as_ref().map(|listing| listing.entries.len());
        let scripted = self.scripts.as_ref().map(|list| list.entries.len());
        ui.horizontal_wrapped(|ui| {
            let label = format!("{} Files", icon::FILE_AUDIO);
            if chip(ui, self.view.kinds == SoundKinds::Files, &label, files)
                .on_hover_text("The sound files under the game's sound folders")
                .clicked()
            {
                self.switch_to(SoundKinds::Files);
            }
            let label = format!("{} Game sounds", icon::SCROLL);
            if chip(ui, self.view.kinds == SoundKinds::Scripts, &label, scripted)
                .on_hover_text(
                    "The named sounds the game's sound scripts define, and the ones its Lua files register with \
                     sound.Add",
                )
                .clicked()
            {
                self.switch_to(SoundKinds::Scripts);
            }
        });
        ui.add_space(6.0);
        match self.view.kinds {
            SoundKinds::Files => {
                asset_browser::sidebar(
                    ui,
                    &self.catalog,
                    "sounds",
                    &mut self.hidden_sources,
                    FolderPick {
                        folder: &mut self.view.folder,
                        search: &mut self.folder_search,
                        reveal: self.reveal_folder,
                    },
                    |_| false,
                );
                self.reveal_folder = false;
            }
            SoundKinds::Scripts => self.script_files(ui),
        }
    }

    /// Shows the files or the game sounds, dropping a selection of the other kind.
    fn switch_to(&mut self, kinds: SoundKinds) {
        if self.view.kinds != kinds {
            self.view.kinds = kinds;
            self.selected = None;
            self.reveal = true;
        }
    }

    /// The scripts and Lua files that define the game sounds, each with a count.
    fn script_files(&mut self, ui: &mut egui::Ui) {
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
        let Some(list) = &self.scripts else {
            return;
        };
        let count = |ui: &mut egui::Ui, count: usize| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(thousands(count)).small().color(muted(ui)));
            });
        };
        ui.horizontal(|ui| {
            if ui.selectable_label(self.view.script.is_none(), "All scripts").clicked() {
                self.view.script = None;
            }
            count(ui, list.entries.len());
        });
        for lua in [false, true] {
            let mut members = list.files.iter().filter(|(_, _, from_lua)| *from_lua == lua).peekable();
            if members.peek().is_none() {
                continue;
            }
            ui.add_space(6.0);
            ui.label(RichText::new(if lua { "Lua files" } else { "Sound scripts" }).strong());
            for (file, defined, _) in members {
                ui.horizontal(|ui| {
                    let chosen = self.view.script.as_deref() == Some(file.as_str());
                    if ui
                        .selectable_label(chosen, short_script(file))
                        .on_hover_text(file)
                        .clicked()
                    {
                        self.view.script = (!chosen).then(|| file.clone());
                    }
                    count(ui, *defined);
                });
            }
        }
    }

    /// The list of sounds: a click selects, a double-click uses, the star keeps one at
    /// hand, and `steps` rows down (or up, when negative) is where the arrow keys move
    /// the selection. `scripts_read` says whether the game sound scripts have been read.
    #[allow(clippy::too_many_arguments)]
    fn list_pane(
        &mut self,
        ui: &mut egui::Ui,
        shown: &[usize],
        used: &HashSet<String>,
        target: &Target,
        playing: Option<&AuditionStatus>,
        steps: i32,
        scripts_read: bool,
        commands: &mut Vec<Command>,
    ) {
        let files = self.view.kinds == SoundKinds::Files;
        let listed = if files {
            self.catalog.listing.is_some()
        } else {
            scripts_read
        };
        if !listed {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(if files {
                    "Listing the game's sound files..."
                } else {
                    "Reading the game's sound scripts..."
                });
            });
            return;
        }
        if shown.is_empty() {
            let nothing = if files || self.scripts.as_ref().is_some_and(|list| !list.entries.is_empty()) {
                "No sound matches the filters."
            } else {
                "This game's sound scripts and Lua files define no game sounds."
            };
            ui.label(RichText::new(nothing).color(muted(ui)));
            return;
        }
        let selected_key = self.selected.as_ref().map(|name| name.to_ascii_lowercase());
        let row_of = |state: &Self| {
            let key = selected_key.as_ref()?;
            shown.iter().position(|index| {
                state
                    .row_name(*index)
                    .is_some_and(|name| name.eq_ignore_ascii_case(key))
            })
        };
        if steps != 0 {
            let last = shown.len() as i64 - 1;
            let row = match row_of(self) {
                Some(row) => (row as i64 + i64::from(steps)).clamp(0, last),
                None if steps > 0 => 0,
                None => last,
            };
            let name = self.row_name(shown[row as usize]).map(str::to_owned);
            if name.is_some() && self.selected != name {
                self.selected = name;
                self.picked = true;
                self.follow = true;
            }
        }
        let selected_key = self.selected.as_ref().map(|name| name.to_ascii_lowercase());
        let reveal = std::mem::take(&mut self.reveal);
        let follow = std::mem::take(&mut self.follow);
        let mut area = egui::ScrollArea::vertical()
            .id_salt("sound_list")
            .auto_shrink([false, false]);
        let selected_row = if reveal || follow { row_of(self) } else { None };
        if let (true, Some(row)) = (reveal, selected_row) {
            let spacing = ui.spacing().item_spacing.y;
            area = area.vertical_scroll_offset((row as f32 * (ROW_HEIGHT + spacing) - 60.0).max(0.0));
        }
        let mut followed = false;
        let mut clicked = None;
        let mut played = None;
        let mut starred = None;
        area.show_rows(ui, ROW_HEIGHT, shown.len(), |ui, rows| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
            for row in rows {
                let Some(name) = self.row_name(shown[row]) else {
                    continue;
                };
                let key = name.to_ascii_lowercase();
                let chosen = Some(&key) == selected_key.as_ref();
                let current = target.current.as_ref() == Some(&key);
                let favourite = self.view.favourites.iter().any(|old| old.eq_ignore_ascii_case(name));
                let sounding = playing
                    .is_some_and(|playing| playing.state == "playing" && playing.name.eq_ignore_ascii_case(name));
                ui.horizontal(|ui| {
                    ui.set_height(ROW_HEIGHT);
                    let star = if favourite {
                        RichText::new(icon::STAR).color(accent(ui))
                    } else {
                        RichText::new(icon::STAR).color(muted(ui))
                    };
                    if ui
                        .add(egui::Button::new(star).frame(false).small())
                        .on_hover_text(if favourite {
                            "Take the star away"
                        } else {
                            "Star this sound"
                        })
                        .clicked()
                    {
                        starred = Some(name.to_owned());
                    }
                    let mut text = RichText::new(if sounding {
                        format!("{} {name}", icon::SPEAKER_HIGH)
                    } else {
                        name.to_owned()
                    });
                    if current && !chosen {
                        text = text.color(accent(ui)).strong();
                    } else if current {
                        text = text.strong();
                    }
                    let label = ui.selectable_label(chosen, text);
                    if follow && chosen {
                        label.scroll_to_me(None);
                        followed = true;
                    }
                    if label.double_clicked() {
                        commands.push(Command::Use(name.to_owned()));
                    } else if label.clicked() {
                        clicked = Some(name.to_owned());
                    }
                    label.context_menu(|ui| {
                        if ui.button(format!("{} Play", icon::PLAY)).clicked() {
                            played = Some(name.to_owned());
                            ui.close_menu();
                        }
                        if ui.button(&target.action).clicked() {
                            commands.push(Command::Use(name.to_owned()));
                            ui.close_menu();
                        }
                        if ui.button(format!("{} Copy the name", icon::COPY)).clicked() {
                            commands.push(Command::Copy(name.to_owned()));
                            ui.close_menu();
                        }
                    });
                    if used.contains(&key) {
                        ui.label(RichText::new("used").small().color(muted(ui)));
                    }
                });
            }
        });
        if let Some(name) = starred {
            toggle_favourite(&mut self.view.favourites, &name);
        }
        if let Some(name) = clicked {
            self.selected = Some(name);
            self.picked = true;
        }
        if let Some(name) = played {
            self.selected = Some(name);
            self.picked = false;
            if let Some(play) = self.play_selected() {
                commands.push(Command::Play(play));
            }
        }
        if follow && !followed && selected_row.is_some() {
            self.reveal = true;
            ui.ctx().request_repaint();
        }
    }

    /// What the selected sound is, with its wave and the buttons to play and use it.
    fn details(
        &mut self,
        ui: &mut egui::Ui,
        editor: &mut Editor,
        target: &Target,
        playing: Option<&AuditionStatus>,
        commands: &mut Vec<Command>,
    ) {
        let Some(name) = self.selected.clone() else {
            ui.add_space(8.0);
            ui.label(
                RichText::new(
                    "Click a sound to see its wave and hear it. Space plays and stops it, the arrow keys move \
                     through the list, and Enter or a double-click uses it.",
                )
                .color(muted(ui)),
            );
            return;
        };
        let files = self.view.kinds == SoundKinds::Files;
        let sounding = self.is_playing(playing);
        ui.add_space(4.0);
        ui.label(RichText::new(&name).strong().size(15.0));
        let script = (!files).then(|| editor.sound.script_sound(&name).cloned()).flatten();
        if let Some(sound) = &script {
            ui.label(RichText::new(&sound.file).small().color(muted(ui)));
        } else if files {
            self.source_line(ui, &name);
        }
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            let play = if sounding {
                ui.button(format!("{} Stop", icon::STOP))
            } else {
                ui.button(format!("{} Play", icon::PLAY))
                    .on_hover_text("Play the sound by itself, in place of what the map plays at the camera")
            };
            if play.clicked() {
                match (sounding, self.play_selected()) {
                    (false, Some(play)) => commands.push(Command::Play(play)),
                    _ => commands.push(Command::Stop),
                }
            }
            if ui.button(&target.action).clicked() {
                commands.push(Command::Use(name.clone()));
            }
            if ui.button(icon::COPY).on_hover_text("Copy the name").clicked() {
                commands.push(Command::Copy(name.clone()));
            }
        });
        volume_slider(ui, editor);
        ui.separator();
        if files {
            self.wave_pane(ui, editor, &name, &name, playing, commands);
            return;
        }
        let Some(sound) = script else {
            ui.colored_label(
                warning(ui),
                "No sound script defines this name, so the game plays nothing for it.",
            );
            return;
        };
        let heard = playing
            .filter(|playing| playing.name.eq_ignore_ascii_case(&name) && !playing.wave.is_empty())
            .map(|playing| playing.wave.clone())
            .or_else(|| sound.waves.first().cloned());
        if let Some(wave) = &heard {
            self.wave_pane(ui, editor, &name, wave, playing, commands);
            ui.separator();
        }
        script_facts(ui, &sound);
        ui.add_space(4.0);
        egui::ScrollArea::vertical()
            .id_salt("sound_script_waves")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (index, wave) in sound.waves.iter().enumerate() {
                    let missing = editor.sound.has_sound(wave) == Some(false);
                    let current = heard.as_ref() == Some(wave);
                    ui.horizontal(|ui| {
                        if ui
                            .small_button(icon::PLAY)
                            .on_hover_text("Play this file of the game sound")
                            .clicked()
                        {
                            commands.push(Command::Play(Play::Script(name.clone(), Some(index))));
                        }
                        let mut text = RichText::new(wave).small();
                        if missing {
                            text = text.color(warning(ui));
                        } else if current {
                            text = text.strong();
                        }
                        let label = ui.label(text);
                        if missing {
                            label.on_hover_text("This sound file is not among the game's files");
                        }
                    });
                }
            });
    }

    /// Where the selected file loads from, and which other sources have it too.
    fn source_line(&self, ui: &mut egui::Ui, name: &str) {
        let Some(listing) = &self.catalog.listing else {
            return;
        };
        let Ok(index) = listing.entries.binary_search_by(|(entry, _)| entry.as_str().cmp(name)) else {
            ui.colored_label(warning(ui), "This file is not among the game's sound files.");
            return;
        };
        if let Some((_, sources)) = listing.source_names(index) {
            let text = match sources.as_slice() {
                [] => return,
                [only] => format!("From {only}"),
                [first, others @ ..] => format!("From {first}, also in {}", others.join(", ")),
            };
            ui.label(RichText::new(text).small().color(muted(ui)));
        }
    }

    /// The wave of the file `wave`, with its loop point and the playhead while `name`
    /// plays it, and what the file is under it. A click on the wave plays the sound, and
    /// while it plays a click or a drag moves the playhead.
    fn wave_pane(
        &mut self,
        ui: &mut egui::Ui,
        editor: &mut Editor,
        name: &str,
        wave: &str,
        playing: Option<&AuditionStatus>,
        commands: &mut Vec<Command>,
    ) {
        let (_, file) = split_sound_name(wave);
        if self.waveform.as_ref().is_none_or(|waveform| waveform.file != file) {
            self.waveform = None;
            match editor.sound.sound_file(wave) {
                SoundLookup::Ready(sound) => self.waveform = Some(Waveform::new(file.clone(), &sound)),
                SoundLookup::Loading => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Reading the file...");
                    });
                    ui.ctx().request_repaint_after(PLAYING_REPAINT);
                    return;
                }
                SoundLookup::Failed(error) => {
                    ui.colored_label(warning(ui), error);
                    return;
                }
            }
        }
        let Some(waveform) = &self.waveform else {
            return;
        };
        let heard = playing.filter(|playing| {
            playing.state == "playing"
                && playing.name.eq_ignore_ascii_case(name)
                && split_sound_name(&playing.wave).1 == file
        });
        if let Some((seconds, clicked)) = waveform.show(ui, heard.map(|playing| playing.position)) {
            if heard.is_some() {
                commands.push(Command::Seek(seconds));
            } else if let Some(play) = self.play_selected().filter(|_| clicked) {
                commands.push(Command::Play(play));
            }
        }
        let position = heard.map_or(String::new(), |playing| format!("{} / ", clock(playing.position)));
        ui.label(format!(
            "{position}{}  ·  {}  ·  {} Hz  ·  {}",
            clock(waveform.seconds),
            kind_of(&file),
            thousands(waveform.rate as usize),
            if waveform.channels >= 2 { "stereo" } else { "mono" },
        ));
        match waveform.loop_start {
            Some(start) => {
                ui.label(format!(
                    "{} Loops from {}: an entity that keeps it playing repeats it from there.",
                    icon::REPEAT,
                    clock(start)
                ));
            }
            None if file.ends_with(".wav") => {
                ui.label(
                    RichText::new("No loop point: the game plays it once, even on an entity set to loop.")
                        .color(muted(ui)),
                );
            }
            None => {
                ui.label(
                    RichText::new("Only WAV files carry a loop point, so the game plays this once.").color(muted(ui)),
                );
            }
        }
        if file.ends_with(".ogg") {
            ui.label(
                RichText::new(
                    "The engine's own sound system plays WAV and MP3. An OGG file plays only where the game plays it \n                     another way, as sound.PlayFile does in Garry's Mod.",
                )
                .small()
                .color(muted(ui)),
            );
        }
        if let Some(note) = playing
            .filter(|playing| playing.name.eq_ignore_ascii_case(name))
            .and_then(|playing| playing.note.as_ref())
        {
            ui.colored_label(warning(ui), note);
        }
    }

    /// The line along the bottom: how many sounds show, what the scripts hold, and the
    /// selected sound with its Use button.
    fn status(
        &mut self,
        ui: &mut egui::Ui,
        editor: &Editor,
        shown: usize,
        target: &Target,
        commands: &mut Vec<Command>,
    ) {
        let files = self.view.kinds == SoundKinds::Files;
        let total = if files {
            self.catalog.listing.as_ref().map(|listing| listing.entries.len())
        } else {
            self.scripts.as_ref().map(|list| list.entries.len())
        };
        let noun = if files { "sound files" } else { "game sounds" };
        let scripts = &editor.sound.status().scripts;
        asset_browser::status_line(ui, noun, shown, total, None, |ui| {
            if !files {
                ui.separator();
                let lua = match scripts.lua_sounds {
                    Some(count) => format!("{} from Lua files", thousands(count)),
                    None => "Reading the Lua files...".to_owned(),
                };
                ui.label(RichText::new(lua).small().color(muted(ui)));
                for error in &scripts.errors {
                    ui.separator();
                    ui.label(RichText::new(error).small().color(warning(ui)));
                }
            }
            if let Some(name) = &self.selected {
                ui.separator();
                ui.label(RichText::new(name).monospace().small());
                if ui.small_button(&target.action).clicked() {
                    commands.push(Command::Use(name.clone()));
                }
            }
        });
    }

    /// Saves the filters to the settings once they changed and nothing is being typed.
    fn save_view(&mut self, ctx: &egui::Context, editor: &mut Editor) {
        if let Some(listing) = &self.catalog.listing {
            self.view.hidden_sources = hidden_paths(&listing.sources, &self.hidden_sources);
        }
        if self.view == editor.config.sound_browser_view || ctx.wants_keyboard_input() {
            return;
        }
        editor.config.sound_browser_view = self.view.clone();
        editor.save_config();
    }
}

impl Waveform {
    /// Reduces a sound to the lowest and highest sample of each column.
    fn new(file: String, sound: &SoundData) -> Self {
        let frames = sound.frames();
        let channels = usize::from(sound.channels.max(1));
        let count = frames.clamp(1, WAVE_COLUMNS);
        let columns = (0..count)
            .map(|column| {
                let from = column * frames / count;
                let to = ((column + 1) * frames / count).max(from + 1).min(frames);
                let samples = sound.samples.get(from * channels..to * channels).unwrap_or_default();
                let (low, high) = samples.iter().fold((0i16, 0i16), |(low, high), sample| {
                    (low.min(*sample), high.max(*sample))
                });
                [f32::from(low) / 32768.0, f32::from(high) / 32768.0]
            })
            .collect();
        let rate = f64::from(sound.rate.max(1));
        Self {
            file,
            columns,
            seconds: sound.seconds(),
            loop_start: sound.loop_start.map(|start| f64::from(start) / rate),
            rate: sound.rate,
            channels: sound.channels,
        }
    }

    /// Draws the wave with the part that repeats tinted and the playhead at `position`
    /// seconds. Returns the time clicked or dragged to, in seconds, and whether it was a
    /// click.
    fn show(&self, ui: &mut egui::Ui, position: Option<f64>) -> Option<(f64, bool)> {
        let size = egui::vec2(ui.available_width(), WAVE_HEIGHT);
        let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        let visuals = ui.visuals();
        painter.rect_filled(rect, 4.0, visuals.extreme_bg_color);
        let seconds = self.seconds.max(f64::EPSILON);
        let x_at = |time: f64| rect.left() + rect.width() * (time / seconds).clamp(0.0, 1.0) as f32;
        if let Some(start) = self.loop_start {
            let looped = egui::Rect::from_min_max(egui::pos2(x_at(start), rect.top()), rect.right_bottom());
            painter.rect_filled(looped, 0.0, accent(ui).gamma_multiply(0.12));
            painter.vline(x_at(start), rect.y_range(), egui::Stroke::new(1.0_f32, accent(ui)));
        }
        let middle = rect.center().y;
        let half = rect.height() * 0.5 - 3.0;
        painter.hline(
            rect.x_range(),
            middle,
            egui::Stroke::new(1.0_f32, visuals.weak_text_color().gamma_multiply(0.4)),
        );
        let stroke = egui::Stroke::new(1.0_f32, visuals.text_color().gamma_multiply(0.8));
        let pixels = rect.width().max(1.0) as usize;
        for pixel in 0..pixels {
            let from = pixel * self.columns.len() / pixels;
            let to = ((pixel + 1) * self.columns.len() / pixels).clamp(from + 1, self.columns.len());
            let Some(columns) = self.columns.get(from..to) else {
                continue;
            };
            let (low, high) = columns.iter().fold((0.0f32, 0.0f32), |(low, high), column| {
                (low.min(column[0]), high.max(column[1]))
            });
            let x = rect.left() + pixel as f32 + 0.5;
            painter.vline(x, (middle - high * half)..=(middle - low * half + 1.0), stroke);
        }
        if let Some(position) = position {
            painter.vline(x_at(position), rect.y_range(), egui::Stroke::new(1.5_f32, warning(ui)));
        }
        let pointer = response.interact_pointer_pos()?;
        let seconds = f64::from((pointer.x - rect.left()) / rect.width().max(1.0)).clamp(0.0, 1.0) * self.seconds;
        (response.clicked() || response.dragged()).then_some((seconds, response.clicked()))
    }
}

/// The preview volume, as the soundscape browser and the options show it.
fn volume_slider(ui: &mut egui::Ui, editor: &mut Editor) {
    ui.horizontal(|ui| {
        ui.label("Volume");
        let mut percent = editor.config.sound.volume * 100.0;
        let slider = egui::Slider::new(&mut percent, 0.0..=100.0)
            .suffix(" %")
            .fixed_decimals(0);
        let volume = ui.add(slider);
        if volume.changed() {
            editor.config.sound.volume = percent / 100.0;
        }
        if volume.drag_stopped() || volume.lost_focus() {
            editor.save_config();
        }
    });
}

/// What a game sound's script says about how it plays.
fn script_facts(ui: &mut egui::Ui, sound: &ScriptSound) {
    let range = |interval: &Interval, scale: f64, unit: &str| {
        let low = interval.start * scale;
        let high = (interval.start + interval.range) * scale;
        if interval.range == 0.0 {
            format!("{low:.0}{unit}")
        } else {
            format!("{:.0} to {:.0}{unit}", low.min(high), low.max(high))
        }
    };
    egui::Grid::new("sound_script_facts")
        .num_columns(2)
        .spacing([12.0, 2.0])
        .show(ui, |ui| {
            let mut row = |label: &str, value: String| {
                ui.label(RichText::new(label).color(muted(ui)));
                ui.label(value);
                ui.end_row();
            };
            if !sound.channel.is_empty() {
                row("Channel", sound.channel.clone());
            }
            row("Volume", range(&sound.volume, 100.0, " %"));
            row("Pitch", range(&sound.pitch, 1.0, ""));
            row(
                "Sound level",
                if sound.soundlevel == 0 {
                    "0 dB, heard everywhere".to_owned()
                } else {
                    format!("{} dB", sound.soundlevel)
                },
            );
            row(
                "Files",
                match sound.waves.len() {
                    0 => "none".to_owned(),
                    1 => "1".to_owned(),
                    count => format!("{count}, one picked at random"),
                },
            );
        });
}

/// Whether a sound an entity names is a file rather than a game sound.
fn is_file_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    EXTENSIONS.iter().any(|extension| lower.contains(extension))
}

/// A sound an entity names as the list names it in lower case: a file's path under
/// `sound/` without the characters scripts put in front of it, or a game sound's name.
fn list_key(value: &str) -> String {
    let value = value.trim();
    if is_file_name(value) {
        split_sound_name(value).1
    } else {
        value.to_ascii_lowercase()
    }
}

/// A file's kind by its extension, as the details pane names it.
fn kind_of(file: &str) -> &'static str {
    match file.rsplit('.').next() {
        Some("wav") => "WAV",
        Some("mp3") => "MP3",
        Some("ogg") => "OGG",
        _ => "sound",
    }
}

/// Seconds as minutes, seconds and tenths, such as `1:07.4`.
fn clock(seconds: f64) -> String {
    let tenths = (seconds.max(0.0) * 10.0).round() as u64;
    format!("{}:{:02}.{}", tenths / 600, tenths / 10 % 60, tenths % 10)
}

/// A script or Lua file's name without its folder, extension and `game_sounds_` prefix.
fn short_script(file: &str) -> &str {
    let name = file.rsplit('/').next().unwrap_or(file);
    let name = name
        .strip_suffix(".txt")
        .or_else(|| name.strip_suffix(".lua"))
        .unwrap_or(name);
    name.strip_prefix("game_sounds_")
        .filter(|rest| !rest.is_empty())
        .unwrap_or(name)
}
