//! The pages of Mallet Options, one function each. Every page draws its settings as
//! cards of rows through a [`Form`], so a search can show any of them.

use std::path::PathBuf;

use eframe::egui::{self, Color32, RichText};
use egui_phosphor::regular as icon;

use super::form::{confirm_button, key_caps, muted, toggle, Form};
use super::Command;
use crate::app::compile_window::{open_folder, path_field};
use crate::compile::default_presets;
use crate::app::panels::Panel;
use crate::config::{self, ParticleShow, ToolKind, ViewOptions, WaterReflections};
use crate::dock_layout::DockPane;
use crate::editor::Editor;
use crate::festive::FestiveMode;
use crate::keymap::KeyMap;
use crate::lighting::{HelperMode, LightingDetail, Tonemap};
#[cfg(windows)]
use crate::shell;

pub(super) const GOOD: Color32 = Color32::from_rgb(90, 190, 110);
pub(super) const ERROR: Color32 = Color32::from_rgb(235, 90, 80);
const WARNING: Color32 = Color32::from_rgb(230, 180, 70);
/// Where compile logs are kept, as the compile options say it.
const LOGS_NOTE: &str = if cfg!(windows) {
    "Each compile's output is written to %APPDATA%\\Mallet\\logs."
} else {
    "Each compile's output is written to ~/.config/Mallet/logs."
};

/// The Game page: the game folder, the Steam folder, games mounted through mount.cfg and
/// the FGD files.
pub(super) fn game(ui: &mut egui::Ui, form: &mut Form, editor: &mut Editor, commands: &mut Vec<Command>) {
    form.card(ui, "Game folder", |ui, form| {
        form.block(ui, "game folder gameinfo.txt choose find installed open", |ui| {
            match editor.game_dir().map(|dir| dir.display().to_string()) {
                Some(folder) => {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(icon::CHECK_CIRCLE).color(GOOD).size(16.0));
                        ui.add(egui::Label::new(RichText::new(folder).monospace()).truncate());
                    });
                    if let Some(materials) = &editor.materials {
                        ui.label(
                            RichText::new(format!("{} search paths mounted", materials.filesystem().mounts().len()))
                                .size(12.0)
                                .color(muted(ui)),
                        );
                    }
                }
                None => {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(icon::WARNING_CIRCLE).color(ERROR).size(16.0));
                        ui.label(RichText::new("No game folder yet").color(ERROR).strong());
                    });
                    ui.add(
                        egui::Label::new(
                            RichText::new(
                                "Choose the folder that holds gameinfo.txt, such as GarrysMod\\garrysmod or \
                                 Half-Life 2\\hl2, or let Mallet look for an installed game.",
                            )
                            .color(muted(ui)),
                        )
                        .wrap(),
                    );
                }
            }
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                if ui.button(format!("{} Choose folder...", icon::FOLDER_OPEN)).clicked() {
                    if let Some(folder) = rfd::FileDialog::new()
                        .set_title("Choose the game folder that contains gameinfo.txt")
                        .pick_folder()
                    {
                        commands.push(Command::ChooseGame(folder));
                    }
                }
                if ui
                    .button(format!("{} Find an installed game", icon::MAGNIFYING_GLASS))
                    .on_hover_text("Looks in the Steam folder below and every Steam library it lists.")
                    .clicked()
                {
                    commands.push(Command::DetectGame);
                }
                if let Some(folder) = editor.game_dir() {
                    if ui
                        .button(format!("{} Show in Explorer", icon::ARROW_SQUARE_OUT))
                        .clicked()
                    {
                        open_folder(folder);
                    }
                }
            });
        });
        form.row(
            ui,
            "Steam folder",
            "Where Steam is installed, for finding installed games. Leave it empty for the usual place.",
            |ui| folder_field(ui, &mut editor.config.steam_dir, config::DEFAULT_STEAM_DIR),
        );
    });

    let games = editor.game_dir().map(mallet_content::mounted_games).unwrap_or_default();
    if !games.is_empty() {
        form.card(ui, "Mounted games", |ui, form| {
            form.note(
                ui,
                "Other games Garry's Mod mounts through cfg/mount.cfg, so their textures and models load. \
                 Turn one off to leave its content out.",
            );
            let mut changed = false;
            for (name, folder) in &games {
                let exists = folder.is_dir();
                let help = if exists {
                    folder.display().to_string()
                } else {
                    format!(
                        "Not installed, so its textures and models are missing. It was looked for in {}",
                        folder.display()
                    )
                };
                let mut on = exists
                    && !editor
                        .config
                        .unmounted_games
                        .iter()
                        .any(|skip| skip.eq_ignore_ascii_case(name));
                let flipped = form.row(ui, name, &help, |ui| {
                    ui.add_enabled_ui(exists, |ui| toggle(ui, &mut on).changed()).inner
                });
                if flipped {
                    editor
                        .config
                        .unmounted_games
                        .retain(|skip| !skip.eq_ignore_ascii_case(name));
                    if !on {
                        editor.config.unmounted_games.push(name.clone());
                    }
                    changed = true;
                }
            }
            if changed {
                commands.push(Command::Remount);
            }
        });
    }

    form.card(ui, "Entity classes", |ui, form| {
        form.note(
            ui,
            "Entities read their classes from these FGD files, in order; a later file's class replaces one of the              same name. Added files join the game's own FGD, as in Hammer's Game Data files list.",
        );
        form.block(ui, "entity classes fgd forge game data files add remove", |ui| {
            let custom = !editor.config.fgds.is_empty();
            let list = editor.fgd_list();
            if list.is_empty() {
                ui.label(RichText::new("No FGD is chosen and the game has none, so entities show plain keys.").color(WARNING));
            }
            for (index, path) in list.iter().enumerate() {
                ui.horizontal(|ui| {
                    if custom {
                        if ui
                            .small_button(icon::X)
                            .on_hover_text("Stop reading this FGD file")
                            .clicked()
                        {
                            commands.push(Command::RemoveFgd(index));
                        }
                    } else {
                        ui.label(RichText::new("Game's own").color(muted(ui)));
                    }
                    ui.add(egui::Label::new(RichText::new(path.display().to_string()).size(12.0).monospace()).truncate());
                });
            }
            if let Some(data) = editor.game_data.as_deref() {
                let included: Vec<&PathBuf> = data
                    .files
                    .iter()
                    .filter(|file| !list.iter().any(|chosen| chosen == *file))
                    .collect();
                let text = match included.len() {
                    0 => format!("{} classes loaded.", data.len()),
                    1 => format!("{} classes loaded, with 1 more file read through @include.", data.len()),
                    count => format!("{} classes loaded, with {count} more files read through @include.", data.len()),
                };
                let label = ui.label(RichText::new(text).color(muted(ui)));
                if !included.is_empty() {
                    let names: Vec<String> = included.iter().map(|file| file.display().to_string()).collect();
                    label.on_hover_text(names.join("
"));
                }
            }
            if let Some(note) = editor.game_data.as_deref().and_then(crate::editor::missing_includes_note) {
                ui.add(egui::Label::new(RichText::new(note).color(WARNING)).wrap());
            }
            if let Some(error) = &editor.fgd_error {
                ui.add(egui::Label::new(RichText::new(format!("Could not read the FGD files: {error}")).color(ERROR)).wrap());
            }
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                if ui.button(format!("{} Add FGD files...", icon::FILE_PLUS)).clicked() {
                    let mut dialog = rfd::FileDialog::new()
                        .set_title("Add FGD files")
                        .add_filter("Forge Game Data", &["fgd"]);
                    if let Some(bin) = editor
                        .game_dir()
                        .and_then(|dir| dir.parent())
                        .map(|root| root.join("bin"))
                    {
                        dialog = dialog.set_directory(bin);
                    }
                    if let Some(paths) = dialog.pick_files() {
                        commands.push(Command::AddFgds(paths));
                    }
                }
                if ui
                    .add_enabled(
                        custom,
                        egui::Button::new(format!("{} Use only the game's own FGD", icon::ARROW_COUNTER_CLOCKWISE)),
                    )
                    .clicked()
                {
                    commands.push(Command::ChooseFgds(Vec::new()));
                }
            });
        });
    });
}

/// The space a single-line text field adds around its text, left and right together.
const PATH_FIELD_MARGIN: f32 = 8.0;

/// How wide a button showing only `glyph` is drawn.
fn icon_button_width(ui: &egui::Ui, glyph: &str) -> f32 {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let text = ui.painter().layout_no_wrap(glyph.to_owned(), font, Color32::PLACEHOLDER);
    text.size().x + 2.0 * ui.spacing().button_padding.x
}

/// The Compile tools page: one row per compiler, with the copies found on this computer.
pub(super) fn tools(ui: &mut egui::Ui, form: &mut Form, editor: &mut Editor) {
    form.card(ui, "Programs", |ui, form| {
        form.note(
            ui,
            "Leave a path empty to let Mallet find the program next to the game. The arrow lists every copy \
             found, including 64-bit and Hammer++ builds.",
        );
        if !cfg!(windows) {
            form.note(
                ui,
                "On Linux, choose one of the Tools++ programs, such as vbsp++, and the others are found in its                  folder. Tools++ has no VBSPInfo, so Mallet writes that report itself.",
            );
        }
        for tool in ToolKind::ALL {
            let candidates = editor.tool_candidates(tool);
            let chosen = editor.config.tools.get(tool).cloned();
            let resolved = chosen.clone().or_else(|| candidates.first().cloned());
            form.row(ui, tool.label(), tool.description(), |ui| {
                let mut changed = false;
                ui.horizontal(|ui| {
                    let mut path = chosen.clone();
                    let buttons = icon_button_width(ui, icon::FOLDER_OPEN) + icon_button_width(ui, icon::CARET_DOWN);
                    let margins = 2.0 * ui.spacing().item_spacing.x + PATH_FIELD_MARGIN;
                    let width = (ui.available_width() - buttons - margins).max(120.0);
                    if path_field(ui, &mut path, width, "exe") {
                        editor.config.tools.set(tool, path);
                        changed = true;
                    }
                    ui.add_enabled_ui(!candidates.is_empty(), |ui| {
                        ui.menu_button(icon::CARET_DOWN, |ui| {
                            for candidate in &candidates {
                                if ui.button(candidate.display().to_string()).clicked() {
                                    editor.config.tools.set(tool, Some(candidate.clone()));
                                    changed = true;
                                    ui.close_menu();
                                }
                            }
                            ui.separator();
                            if ui.button("Find automatically").clicked() {
                                editor.config.tools.set(tool, None);
                                changed = true;
                                ui.close_menu();
                            }
                        })
                        .response
                        .on_hover_text("Copies found on this computer");
                    });
                });
                let (glyph, color, text) = match &resolved {
                    Some(path) if path.is_file() && chosen.is_none() => {
                        (icon::CHECK_CIRCLE, GOOD, format!("Found {}", path.display()))
                    }
                    Some(_) if chosen.as_deref().is_some_and(std::path::Path::is_file) => {
                        (icon::CHECK_CIRCLE, GOOD, "Ready".to_owned())
                    }
                    Some(path) => (icon::X_CIRCLE, ERROR, format!("{} does not exist", path.display())),
                    None if tool == ToolKind::Vbspinfo => (
                        icon::CHECK_CIRCLE,
                        muted(ui),
                        "Not found, so Mallet writes this report itself".to_owned(),
                    ),
                    None => (icon::X_CIRCLE, ERROR, "Not found on this computer".to_owned()),
                };
                ui.add(egui::Label::new(RichText::new(format!("{glyph} {text}")).size(12.0).color(color)).truncate());
                changed
            });
        }
    });
}

/// The Compiling page: how compiles run, their output and the default presets.
pub(super) fn compiling(ui: &mut egui::Ui, form: &mut Form, editor: &mut Editor) {
    let options = &mut editor.config.compile;
    form.card(ui, "When a compile runs", |ui, form| {
        form.toggle(
            ui,
            "Save the map first",
            "So compiles always see the latest changes.",
            &mut options.save_before,
        );
        form.toggle(
            ui,
            "Run compilers at low priority",
            "Keeps the editor and the rest of the computer responsive while compiling.",
            &mut options.low_priority,
        );
        form.toggle(
            ui,
            "Flash the taskbar when it ends",
            "Handy when Mallet is behind another window.",
            &mut options.notify,
        );
        form.toggle(
            ui,
            "Show the leak line",
            "When the map leaks, draw VBSP's pointfile in the views and move the 3D camera to the leak.",
            &mut options.load_pointfile,
        );
    });
    form.card(ui, "Output", |ui, form| {
        form.toggle(ui, "Keep a log of every compile", LOGS_NOTE, &mut options.keep_logs);
        form.row(
            ui,
            "Compile folder for .mallet maps",
            "The compilers read VMF only, so a .mallet map is compiled from a VMF copy in this folder beside it. \
             The BSP and logs end up there too.",
            |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut options.compile_folder)
                        .hint_text(crate::compile::COMPILE_FOLDER)
                        .desired_width(ui.available_width().min(260.0)),
                )
                .changed()
            },
        );
        form.row(
            ui,
            "Output lines kept",
            "The compile window drops the oldest lines past this, so a long compile cannot use up memory.",
            |ui| {
                ui.add(
                    egui::DragValue::new(&mut options.output_lines)
                        .range(1000..=1_000_000)
                        .speed(500.0)
                        .suffix(" lines"),
                )
                .changed()
            },
        );
        form.block(ui, "open compile logs folder", |ui| {
            if ui.button(format!("{} Open the compile logs", icon::FOLDER_OPEN)).clicked() {
                if let Some(folder) = config::data_dir().map(|dir| dir.join("logs")) {
                    open_folder(&folder);
                }
            }
        });
    });
    form.card(ui, "Presets", |ui, form| {
        form.row(
            ui,
            "Default presets",
            "Puts back Fast, Normal, Final, Entities only and Cubemaps as they came. Presets of your own stay.",
            |ui| {
                if confirm_button(
                    ui,
                    &format!("{} Restore...", icon::ARROWS_CLOCKWISE),
                    "Put the default compile presets back as they came? Changes made to them are lost.",
                    "Restore",
                ) {
                    for preset in default_presets() {
                        match editor
                            .compile_presets
                            .iter_mut()
                            .find(|existing| existing.name == preset.name)
                        {
                            Some(existing) => *existing = preset,
                            None => editor.compile_presets.push(preset),
                        }
                    }
                    editor.save_compile_presets();
                    editor.message = "Restored the default compile presets".to_owned();
                }
                false
            },
        );
    });
}

/// The Viewports page: the 3D view, its camera and the 2D views' grid.
pub(super) fn viewports(ui: &mut egui::Ui, form: &mut Form, editor: &mut Editor) {
    let view = &mut editor.config.view;
    form.card(ui, "3D view", |ui, form| {
        form.row(ui, "Field of view", "How wide the 3D view sees.", |ui| {
            ui.add(egui::Slider::new(&mut view.fov, 50.0..=120.0).integer().suffix("°"))
                .changed()
        });
        let draw_distance_hint = "Nothing of the map further from the camera than this is drawn. The 3D skybox always shows.";
        form.row(ui, "Draw distance", draw_distance_hint, |ui| {
            ui.add(
                egui::Slider::new(&mut view.draw_distance, 1024.0..=65536.0)
                    .logarithmic(true)
                    .integer()
                    .suffix(" units"),
            )
            .changed()
        });
        form.toggle(
            ui,
            "Prop fades",
            "Hide props past their fade distance (fademaxdist), as the game does.",
            &mut view.prop_fades,
        );
        form.toggle(
            ui,
            "Lower detail for distant props",
            "Draw models' simpler levels of detail as they get small on screen, at the distances the game switches them.",
            &mut view.model_lods,
        );
        form.toggle(
            ui,
            "Occlusion culling",
            "Skip brushes and props hidden behind what is in front of them. They can show a frame late as the camera moves.",
            &mut view.occlusion_culling,
        );
        form.toggle(
            ui,
            "Instances hide glows",
            "Walls and other brushes that instances place hide the glows behind them, as in the game. Turned off, glows shine through them.",
            &mut view.instances_hide_glows,
        );
        form.toggle(
            ui,
            "One-sided props",
            "Leave out prop faces seen from behind, as the game does, unless their material has $nocull. Turned off, props show both sides of every face.",
            &mut view.one_sided_props,
        );
        form.row(
            ui,
            "Particles",
            "Play the particle systems of info_particle_system entities in the 3D views. All plays those that start active and the selected ones.",
            |ui| {
                let mut changed = false;
                egui::ComboBox::from_id_salt("particles")
                    .selected_text(view.particles.label())
                    .show_ui(ui, |ui| {
                        for show in ParticleShow::ALL {
                            changed |= ui.selectable_value(&mut view.particles, show, show.label()).changed();
                        }
                    });
                changed
            },
        );
        form.row(
            ui,
            "Most particles",
            "How many particles the 3D views show at once. When there are more, the systems farthest away are left out.",
            |ui| {
                let limits = ViewOptions::PARTICLE_LIMITS;
                ui.add(egui::Slider::new(&mut view.particle_limit, limits).logarithmic(true)).changed()
            },
        );
        form.row(
            ui,
            "Particle distance",
            "How far away particle systems still play. 0 shows each as far as the game does.",
            |ui| {
                ui.add(
                    egui::Slider::new(&mut view.particle_distance, 0.0..=65536.0)
                        .logarithmic(true)
                        .smallest_positive(256.0)
                        .integer()
                        .suffix(" units"),
                )
                .changed()
            },
        );
        form.row(
            ui,
            "Water reflections",
            "What water mirrors in the 3D views, as the game's Water Detail setting: World is the game's Reflect world, where props show only in water whose material asks for them, and World and props its Reflect all.",
            |ui| {
                let mut changed = false;
                egui::ComboBox::from_id_salt("water_reflections")
                    .selected_text(view.water_reflections.label())
                    .show_ui(ui, |ui| {
                        for reflections in WaterReflections::ALL {
                            changed |= ui
                                .selectable_value(&mut view.water_reflections, reflections, reflections.label())
                                .changed();
                        }
                    });
                changed
            },
        );
        form.row(
            ui,
            "Shading strength",
            "How much 3D Shaded Textured darkens faces that point away from its light.",
            |ui| {
                let mut percent = view.shade_strength * 100.0;
                let changed = ui
                    .add(egui::Slider::new(&mut percent, 0.0..=100.0).integer().suffix("%"))
                    .changed();
                if changed {
                    view.shade_strength = percent / 100.0;
                }
                changed
            },
        );
        form.row(
            ui,
            "Frame rate limit",
            "The most frames drawn each second, which keeps the graphics card cool and quiet. 0 is no limit.",
            |ui| {
                ui.add(
                    egui::DragValue::new(&mut view.fps_limit)
                        .range(0..=1000)
                        .speed(1.0)
                        .suffix(" fps"),
                )
                .changed()
            },
        );
        form.toggle(ui, "Net graph", "Show frame timings in the 3D view.", &mut view.net_graph);
    });
    form.card(ui, "Camera", |ui, form| {
        camera_preview_rows(ui, form, view);
        form.row(ui, "Flying speed", "How fast the movement keys fly the camera.", |ui| {
            ui.add(
                egui::Slider::new(&mut view.camera_speed, 100.0..=8000.0)
                    .logarithmic(true)
                    .integer()
                    .suffix(" units/s"),
            )
            .changed()
        });
        form.row(
            ui,
            "Acceleration",
            "How quickly the camera gets up to speed. It stops as soon as you let go.",
            |ui| {
                ui.add(
                    egui::Slider::new(&mut view.flight_acceleration, 100.0..=20000.0)
                        .logarithmic(true)
                        .integer()
                        .suffix(" units/s²"),
                )
                .changed()
            },
        );
        form.row(
            ui,
            "Crouch speed",
            "How fast the camera flies while you hold Alt in mouselook, as a share of the flying speed.",
            |ui| percent_slider(ui, &mut view.crouch_speed, 5.0..=100.0),
        );
        form.row(ui, "Mouselook sensitivity", "How far the camera turns as the mouse moves.", |ui| {
            ui.add(egui::Slider::new(&mut view.look_sensitivity, 0.02..=1.0).logarithmic(true))
                .changed()
        });
        form.row(ui, "Mouse wheel", "How far one notch of the wheel moves the camera.", |ui| {
            ui.add(
                egui::Slider::new(&mut view.wheel_step, 8.0..=1024.0)
                    .logarithmic(true)
                    .integer()
                    .suffix(" units"),
            )
            .changed()
        });
    });
    form.card(ui, "2D views", |ui, form| {
        form.row(ui, "Zoom per wheel notch", "How much one notch of the wheel zooms.", |ui| {
            let mut percent = ((view.zoom_step - 1.0) * 100.0).round();
            let changed = ui
                .add(egui::Slider::new(&mut percent, 5.0..=100.0).integer().suffix("%"))
                .changed();
            if changed {
                view.zoom_step = 1.0 + percent / 100.0;
            }
            changed
        });
        form.row(
            ui,
            "Click tolerance",
            "How close a click must be to a brush's outline to select it.",
            |ui| {
                ui.add(egui::Slider::new(&mut view.pick_tolerance, 1.0..=16.0).suffix(" px"))
                    .changed()
            },
        );
    });
    form.card(ui, "Grid", |ui, form| {
        form.row(ui, "Grid size for new maps", "The grid a new map starts with, in units.", |ui| {
            let mut changed = false;
            egui::ComboBox::from_id_salt("default_grid")
                .selected_text(format!("{} units", view.default_grid))
                .show_ui(ui, |ui| {
                    for size in [1.0, 2.0, 4.0, 8.0, 16.0, 32.0, 64.0, 128.0, 256.0, 512.0] {
                        changed |= ui
                            .selectable_value(&mut view.default_grid, size, format!("{size} units"))
                            .changed();
                    }
                });
            changed
        });
        form.toggle(
            ui,
            "Show the 3D grid in new maps",
            "A new map starts with the grid drawn on brush faces in the 3D view (Map > Show 3D Grid, P). A map that \
             was saved keeps what it was saved with. Part of the 3D-first editing preset.",
            &mut view.grid_3d_new_maps,
        );
        form.row(
            ui,
            "Thin out lines closer than",
            "Grid lines closer together than this on screen are thinned out by doubling their spacing.",
            |ui| {
                ui.add(
                    egui::Slider::new(&mut view.grid_min_pixels, 2.0..=32.0)
                        .integer()
                        .suffix(" px"),
                )
                .changed()
            },
        );
        form.row(ui, "Highlight lines every", "A brighter grid line at this spacing.", |ui| {
            spacing_choice(ui, "grid_highlight", &mut view.grid_highlight, &[32.0, 64.0, 128.0, 256.0, 512.0])
        });
        form.row(ui, "Major lines every", "The brightest grid line, at this spacing.", |ui| {
            spacing_choice(ui, "grid_major", &mut view.grid_major, &[512.0, 1024.0, 2048.0, 4096.0, 8192.0])
        });
    });
    form.card(ui, "Map border", |ui, form| {
        form.note(
            ui,
            "The edge of the space a map can use, at ±16384 units. Brushes that reach it do not compile.",
        );
        form.toggle(ui, "Show it in the 2D views", "", &mut view.map_border_2d);
        form.toggle(ui, "Show it in the 3D views", "", &mut view.map_border_3d);
        let border_3d = view.map_border_3d;
        form.row(
            ui,
            "Draw it over brushes and props in 3D",
            "Off, brushes and props in front of the border hide it, as they hide anything behind them.",
            |ui| {
                ui.add_enabled_ui(border_3d, |ui| toggle(ui, &mut view.map_border_through).changed())
                    .inner
            },
        );
        form.toggle(
            ui,
            "End the 2D grid at the border",
            "As Hammer does. Off lets the grid run past it.",
            &mut view.grid_stops_at_border,
        );
    });
    form.card(ui, "Help in the 3D view", |ui, form| {
        form.toggle(
            ui,
            "Outline what the mouse is over",
            "Outline what a click in the 3D view would select, or the face the texture tool would pick.",
            &mut view.hover_highlight,
        );
        form.toggle(
            ui,
            "Show tool hints",
            "A line at the bottom of the 3D view that says what the mouse and the keys do right now.",
            &mut view.tool_hints,
        );
    });
    form.card(ui, "Troubleshooting", |ui, form| {
        form.toggle(
            ui,
            "Show the drag plane",
            "While a move is dragged in the 3D view, faintly draw the plane the selection slides along.",
            &mut view.debug_drag_plane,
        );
    });
}

/// The Lighting preview page: every setting of the 3D Lighting Preview viewport.
pub(super) fn lighting(ui: &mut egui::Ui, form: &mut Form, editor: &mut Editor) {
    let texture_light_count = editor.texture_lights.len();
    let mut reload = false;
    let lighting = &mut editor.config.lighting;
    form.card(ui, "Look", |ui, form| lighting_look_rows(ui, form, "lighting_options", lighting));
    form.card(ui, "Light sources", |ui, form| {
        form.toggle(
            ui,
            "Sun",
            "Sunlight from light_environment and light_directional shines in through sky faces.",
            &mut lighting.sun,
        );
        form.toggle(
            ui,
            "Sky light",
            "Ambient light from light_environment on what can see the sky, as VRAD's is.",
            &mut lighting.sky_light,
        );
        form.toggle(
            ui,
            "Dynamic lights",
            "light_dynamic and env_projectedtexture, which the engine adds while the game runs.",
            &mut lighting.dynamic_lights,
        );
        form.row(
            ui,
            "Texture lights",
            "Materials lights.rad lists give off light, split into patches as VRAD does. The map's own .rad file is read too.",
            |ui| {
                let mut changed = false;
                ui.horizontal(|ui| {
                    changed = toggle(ui, &mut lighting.texture_lights).changed();
                    ui.label(RichText::new(format!("{texture_light_count} listed")).color(muted(ui)));
                    reload = ui
                        .small_button(format!("{} Reload", icon::ARROW_CLOCKWISE))
                        .on_hover_text("Read lights.rad and the map's .rad file again")
                        .clicked();
                });
                changed
            },
        );
        form.toggle(
            ui,
            "Self-illumination",
            "$selfillum materials glow where their texture's alpha or mask says, and models add the light of $EmissiveBlendEnabled.",
            &mut lighting.self_illum,
        );
        form.toggle(
            ui,
            "Light lights that start dark",
            "Show named lights with the Initially dark flag as if they were turned on.",
            &mut lighting.dark_lights,
        );
        form.toggle(
            ui,
            "Play appearances",
            "Flicker, pulse, strobe and custom patterns, ten letters a second.",
            &mut lighting.animate,
        );
        form.toggle(
            ui,
            "HDR values",
            "Use _lightHDR, _ambientHDR and the HDR scales, as maps compiled with HDR do.",
            &mut lighting.hdr,
        );
    });
    form.card(ui, "Shadows", |ui, form| {
        form.row(ui, "Sun shadows", "One shadow map covers the whole map; larger is sharper.", |ui| {
            let mut changed = false;
            ui.horizontal(|ui| {
                changed |= toggle(ui, &mut lighting.sun_shadows).changed();
                ui.add_enabled_ui(lighting.sun_shadows, |ui| {
                    changed |= size_choice(ui, "sun_shadow_size", &mut lighting.sun_shadow_size, &[1024, 2048, 4096, 8192]);
                });
            });
            changed
        });
        form.row(
            ui,
            "Light shadows",
            "Point, spot, projected and texture lights. The nearest and brightest lights around the camera get shadow maps.",
            |ui| {
                let mut changed = false;
                ui.horizontal(|ui| {
                    changed |= toggle(ui, &mut lighting.light_shadows).changed();
                    ui.add_enabled_ui(lighting.light_shadows, |ui| {
                        changed |= size_choice(ui, "light_shadow_size", &mut lighting.shadow_size, &[256, 512, 1024, 2048]);
                    });
                });
                changed
            },
        );
        form.row(
            ui,
            "Lights with shadows",
            "More looks right further away but uses more video memory.",
            |ui| {
                ui.add(egui::Slider::new(&mut lighting.shadowed_lights, 0..=64).suffix(" lights"))
                    .changed()
            },
        );
        form.row(
            ui,
            "More lights with small shadows",
            "Lights past those get small shadow maps, drawn a few each frame, so they do not shine through walls either.",
            |ui| {
                ui.add(
                    egui::Slider::new(&mut lighting.more_shadowed_lights, 0..=1024)
                        .logarithmic(true)
                        .suffix(" lights"),
                )
                .changed()
            },
        );
        form.row(
            ui,
            "Small shadow size",
            "Pixels across each small shadow map; larger is sharper but uses more video memory.",
            |ui| {
                let changed = size_choice(ui, "small_shadow_size", &mut lighting.small_shadow_size, &[64, 128, 256]);
                let side = u64::from(lighting.small_map_size());
                let bytes = lighting.more_shadowed_count() as u64 * 6 * side * side * 2;
                let megabytes = bytes.div_ceil(1024 * 1024);
                ui.label(
                    RichText::new(format!("Up to {megabytes} MB of video memory"))
                        .size(12.0)
                        .color(muted(ui)),
                );
                changed
            },
        );
        form.row(ui, "Softness", "How soft shadow edges are, in shadow map pixels.", |ui| {
            ui.add(egui::Slider::new(&mut lighting.shadow_softness, 0.0..=4.0).suffix(" px"))
                .changed()
        });
        form.toggle(ui, "Prop shadows", "Prop models block light.", &mut lighting.prop_shadows);
        form.row(
            ui,
            "Sky light directions",
            "Sky light is traced from this many directions to find what can see the sky. 0 lets it reach everywhere, indoors too.",
            |ui| ui.add(egui::Slider::new(&mut lighting.sky_samples, 0..=32)).changed(),
        );
    });
    form.card(ui, "Speed", |ui, form| {
        form.row(
            ui,
            "Light cutoff",
            "Each light ends where it is dimmer than this share of full brightness. Lower is more exact but slower.",
            |ui| {
                let mut percent = lighting.cutoff * 100.0;
                let changed = ui
                    .add(egui::Slider::new(&mut percent, 0.05..=5.0).logarithmic(true).suffix("%"))
                    .changed();
                if changed {
                    lighting.cutoff = percent / 100.0;
                }
                changed
            },
        );
        form.row(
            ui,
            "Lights per spot",
            "The most lights that light one spot; the brightest are kept.",
            |ui| {
                ui.add(egui::Slider::new(&mut lighting.lights_per_area, 4..=256).logarithmic(true))
                    .changed()
            },
        );
        form.toggle(
            ui,
            "Props skip hidden lights",
            "Props are lit only by the lights that reach them past walls, found in the background. Many times faster where there are many lights, and lights no longer shine through walls onto props. Turned off, every pixel of a prop adds up every light in range.",
            &mut lighting.light_sight,
        );
        form.toggle(
            ui,
            "Keep baked light while editing",
            "After an edit, faces keep the light baked before it until the new bake is ready, and only the edited faces are lit live. Turned off, every face is lit live as soon as something changes: new shadows show at once, but the light looks different until the bake is done and the frames after an edit are slower.",
            &mut lighting.keep_baked_light,
        );
    });
    if reload {
        editor.reload_texture_lights();
        editor.message = format!("Read {} texture lights", editor.texture_lights.len());
    }
}

/// The settings for how the lighting preview looks, shared by Mallet Options and the
/// viewport's sun button.
fn lighting_look_rows(ui: &mut egui::Ui, form: &mut Form, id: &str, lighting: &mut config::LightingOptions) {
    form.row(
        ui,
        "Detail",
        "Luxels bake lightmaps in the background like the game's, with every light casting shadows. Every pixel lights live and sharper, but is slower on big maps.",
        |ui| {
            let mut changed = false;
            egui::ComboBox::from_id_salt((id, "detail"))
                .selected_text(lighting.detail.label())
                .show_ui(ui, |ui| {
                    for detail in LightingDetail::ALL {
                        changed |= ui
                            .selectable_value(&mut lighting.detail, detail, detail.label())
                            .changed();
                    }
                });
            changed
        },
    );
    form.toggle(
        ui,
        "Filter luxels",
        "Blend each luxel into its neighbours, as the game filters lightmaps. Off shows every luxel as a square, as mat_filterlightmaps 0 does.",
        &mut lighting.filter_luxels,
    );
    form.row(ui, "Exposure", "Brightness of the picture in stops: +1 doubles it.", |ui| {
        ui.add(
            egui::Slider::new(&mut lighting.exposure, -6.0..=6.0)
                .step_by(0.25)
                .suffix(" stops"),
        )
        .changed()
    });
    form.row(ui, "Tone mapping", "How light brighter than full white looks.", |ui| {
        let mut changed = false;
        egui::ComboBox::from_id_salt((id, "tonemap"))
            .selected_text(lighting.tonemap.label())
            .show_ui(ui, |ui| {
                for tonemap in Tonemap::ALL {
                    changed |= ui
                        .selectable_value(&mut lighting.tonemap, tonemap, tonemap.label())
                        .changed();
                }
            });
        changed
    });
    form.row(
        ui,
        "Fill light",
        "Light every surface gets, so unlit corners are not black.",
        |ui| percent_slider(ui, &mut lighting.fill, 0.0..=50.0),
    );
    form.toggle(
        ui,
        "Bounced light",
        "Light bounces between surfaces as VRAD bounces it, each reflecting as much as its texture does.",
        &mut lighting.bounced_light,
    );
    let faking = !lighting.bounced_light;
    form.row(
        ui,
        "Fake bounce",
        "With bounced light off: each light also adds this share of its light wherever it reaches.",
        |ui| ui.add_enabled_ui(faking, |ui| percent_slider(ui, &mut lighting.bounce, 0.0..=100.0)).inner,
    );
    form.toggle(ui, "Fog", "The first env_fog_controller with fog enabled.", &mut lighting.fog);
    form.toggle(
        ui,
        "Glows",
        "Glow sprites, env_lightglow, the sun's glow and spotlight beams.",
        &mut lighting.glows,
    );
    form.row(
        ui,
        "Light helpers",
        "Lines showing how far lights reach, their cones and the sun's direction.",
        |ui| {
            let mut changed = false;
            egui::ComboBox::from_id_salt((id, "helpers"))
                .selected_text(lighting.helpers.label())
                .show_ui(ui, |ui| {
                    for helpers in HelperMode::ALL {
                        changed |= ui
                            .selectable_value(&mut lighting.helpers, helpers, helpers.label())
                            .changed();
                    }
                });
            changed
        },
    );
}

/// The lighting settings used most, for the sun button of a lighting preview viewport.
/// `more` is set when "All lighting settings" is clicked.
pub(in crate::app) fn lighting_quick_settings(ui: &mut egui::Ui, editor: &mut Editor, more: &mut bool) {
    ui.spacing_mut().slider_width = 130.0;
    let lighting = &mut editor.config.lighting;
    let mut form = Form::compact();
    lighting_look_rows(ui, &mut form, "lighting_quick", lighting);
    ui.separator();
    egui::Grid::new("lighting_quick_toggles")
        .num_columns(2)
        .spacing([10.0, 4.0])
        .show(ui, |ui| {
            ui.checkbox(&mut lighting.sun, "Sun");
            ui.checkbox(&mut lighting.sky_light, "Sky light");
            ui.end_row();
            ui.checkbox(&mut lighting.sun_shadows, "Sun shadows");
            ui.checkbox(&mut lighting.light_shadows, "Light shadows");
            ui.end_row();
            ui.checkbox(&mut lighting.dynamic_lights, "Dynamic lights");
            ui.checkbox(&mut lighting.texture_lights, "Texture lights");
            ui.end_row();
            ui.checkbox(&mut lighting.dark_lights, "Lights that start dark");
            ui.checkbox(&mut lighting.animate, "Appearances");
            ui.end_row();
            ui.checkbox(&mut lighting.hdr, "HDR values");
            ui.end_row();
        });
    ui.add_space(4.0);
    if ui.button(format!("{} All lighting settings...", icon::GEAR)).clicked() {
        *more = true;
    }
}

/// Rows for showing the 3D camera in the 2D views and how far its view pyramid reaches.
fn camera_preview_rows(ui: &mut egui::Ui, form: &mut Form, view: &mut config::ViewOptions) {
    form.toggle(
        ui,
        "Camera in 2D views",
        "Draw where the 3D camera stands and what it sees in the 2D views.",
        &mut view.camera_preview,
    );
    form.row(
        ui,
        "Camera preview length",
        "How far ahead of the camera its view pyramid reaches in the 2D views.",
        |ui| {
            ui.add_enabled(
                view.camera_preview,
                egui::Slider::new(&mut view.camera_preview_length, 32.0..=8192.0)
                    .logarithmic(true)
                    .integer()
                    .suffix(" units"),
            )
            .changed()
        },
    );
}

/// The camera settings used most, for the camera button of a 3D viewport: field of view,
/// draw distance and the camera's preview in the 2D views. `more` is set when
/// "All viewport settings" is clicked. Returns whether a setting changed.
pub(in crate::app) fn camera_quick_settings(ui: &mut egui::Ui, editor: &mut Editor, more: &mut bool) -> bool {
    ui.spacing_mut().slider_width = 130.0;
    let view = &mut editor.config.view;
    let mut form = Form::compact();
    form.row(ui, "Field of view", "", |ui| {
        ui.add(egui::Slider::new(&mut view.fov, 50.0..=120.0).integer().suffix("°"))
            .changed()
    });
    form.row(ui, "Draw distance", "", |ui| {
        ui.add(
            egui::Slider::new(&mut view.draw_distance, 1024.0..=65536.0)
                .logarithmic(true)
                .integer()
                .suffix(" units"),
        )
        .changed()
    });
    camera_preview_rows(ui, &mut form, view);
    form.row(ui, "Camera colour", "", |ui| {
        ui.color_edit_button_srgb(&mut editor.config.colors.camera).changed()
    });
    ui.add_space(4.0);
    if ui.button(format!("{} All viewport settings...", icon::GEAR)).clicked() {
        *more = true;
    }
    form.dirty
}

/// A slider showing a share from 0 to 1 as a percentage. Returns whether it changed.
fn percent_slider(ui: &mut egui::Ui, share: &mut f64, range: std::ops::RangeInclusive<f64>) -> bool {
    let mut percent = (*share * 100.0).round();
    let changed = ui
        .add(egui::Slider::new(&mut percent, range).integer().suffix("%"))
        .changed();
    if changed {
        *share = percent / 100.0;
    }
    changed
}

/// A menu of shadow map sizes in pixels. Returns whether it changed.
fn size_choice(ui: &mut egui::Ui, id: &str, value: &mut u32, choices: &[u32]) -> bool {
    let mut changed = false;
    egui::ComboBox::from_id_salt(id)
        .selected_text(format!("{value} px"))
        .show_ui(ui, |ui| {
            for size in choices {
                changed |= ui.selectable_value(value, *size, format!("{size} px")).changed();
            }
        });
    changed
}

/// A menu of grid spacings in units, with an entry for none. Returns whether it changed.
fn spacing_choice(ui: &mut egui::Ui, id: &str, value: &mut f64, choices: &[f64]) -> bool {
    let label = |units: f64| {
        if units > 0.0 {
            format!("{units} units")
        } else {
            "Never".to_owned()
        }
    };
    let mut changed = false;
    egui::ComboBox::from_id_salt(id)
        .selected_text(label(*value))
        .show_ui(ui, |ui| {
            for units in choices.iter().copied().chain([0.0]) {
                changed |= ui.selectable_value(value, units, label(units)).changed();
            }
        });
    changed
}

/// The Sound preview page.
pub(super) fn sound(ui: &mut egui::Ui, form: &mut Form, editor: &mut Editor) {
    let sound = &mut editor.config.sound;
    form.card(ui, "Sound preview", |ui, form| {
        form.toggle(
            ui,
            "Play the sound preview",
            "Also on the toolbar's speaker button and in View > Sound Preview.",
            &mut sound.preview,
        );
        form.row(ui, "Volume", "", |ui| percent_slider(ui, &mut sound.volume, 0.0..=100.0));
        form.toggle(
            ui,
            "Silent while another window is active",
            "So the preview does not play over the game while you test the map.",
            &mut sound.mute_unfocused,
        );
        form.toggle(
            ui,
            "Name the soundscape in the 3D view",
            "Shows which soundscape the camera is hearing.",
            &mut sound.show_status,
        );
    });
    form.card(ui, "What plays", |ui, form| {
        form.toggle(
            ui,
            "Soundscapes",
            "env_soundscape and its proxy, triggerable and trigger variants, with the game's soundscape scripts and the map's own.",
            &mut sound.soundscapes,
        );
        form.toggle(
            ui,
            "Ambient sounds that play from the start",
            "ambient_generics that are looped and do not start silent, at their volume, pitch, fade in and radius.",
            &mut sound.ambient_generics,
        );
        form.toggle(
            ui,
            "Quieter behind walls",
            "Sounds lose 2.7 dB for each part of them a world brush hides, as in the game.",
            &mut sound.occlusion,
        );
        form.row(
            ui,
            "Sound scripts",
            "Read the game's soundscape and sound scripts again after editing them.",
            |ui| {
                if ui.button(format!("{} Reload", icon::ARROW_CLOCKWISE)).clicked() {
                    editor.sound.reload_scripts();
                }
                false
            },
        );
    });
    form.card(ui, "How it works", |ui, form| {
        form.note(
            ui,
            "You hear what a player standing at the 3D camera would: the soundscape of the nearest env_soundscape \
             whose radius the camera is in and whose origin it can see, kept until another takes over. Sounds \
             are found the way the game finds them, so a soundscape only plays once its script is in the game \
             folder. Room effects (dsp), sound mixers, sentences and ambient_generic presets and LFOs are left out.",
        );
    });
    let status = editor.sound.status();
    if status.running {
        form.card(ui, "Playing now", |ui, form| {
            form.block(ui, "playing now device soundscape voices", |ui| {
                if let Some(error) = &status.device_error {
                    ui.colored_label(WARNING, format!("No sound: {error}."));
                    if let Some(help) = &status.device_help {
                        ui.label(help);
                    }
                } else if let Some(device) = &status.device {
                    ui.label(format!("Playing on {device}."));
                }
                ui.label(format!(
                    "{} soundscapes from {} script files.",
                    status.scripts.soundscapes, status.scripts.soundscape_files
                ));
                for error in &status.scripts.errors {
                    ui.colored_label(WARNING, error);
                }
                if let Some(soundscape) = &status.soundscape {
                    for warning in &soundscape.warnings {
                        ui.colored_label(WARNING, warning);
                    }
                }
                for voice in &status.voices {
                    let state = match &voice.note {
                        Some(note) => format!("{}: {note}", voice.state),
                        None => voice.state.to_owned(),
                    };
                    ui.label(RichText::new(format!("{}  ({state})", voice.wave)).size(12.0).color(muted(ui)));
                }
                for ambient in status.ambient_generics.iter().filter(|ambient| !ambient.playing) {
                    if let Some(note) = &ambient.note {
                        let line = if ambient.from_instance {
                            format!("ambient_generic of instance {} ({}): {note}", ambient.entity, ambient.sound)
                        } else {
                            format!("ambient_generic {} ({}): {note}", ambient.entity, ambient.sound)
                        };
                        ui.label(RichText::new(line).size(12.0).color(muted(ui)));
                    }
                }
            });
        });
    }
}

/// The Colours page.
pub(super) fn colors(ui: &mut egui::Ui, form: &mut Form, editor: &mut Editor) {
    let colors = &mut editor.config.colors;
    let swatch = |ui: &mut egui::Ui, form: &mut Form, name: &str, help: &str, color: &mut config::Rgb| {
        form.row(ui, name, help, |ui| ui.color_edit_button_srgb(color).changed());
    };
    form.card(ui, "Background and grid", |ui, form| {
        swatch(ui, form, "Background", "Behind everything in the 2D views.", &mut colors.background);
        swatch(ui, form, "Grid", "", &mut colors.grid);
        swatch(ui, form, "Highlighted grid lines", "", &mut colors.grid_highlight);
        swatch(ui, form, "Major grid lines", "", &mut colors.grid_major);
        swatch(ui, form, "Axis lines", "The lines through the map's origin.", &mut colors.axis);
        swatch(ui, form, "Map border", "The edge of the space the engine allows.", &mut colors.map_border);
    });
    form.card(ui, "Selection and tools", |ui, form| {
        swatch(ui, form, "Selection", "Selected objects in the 2D views.", &mut colors.selection);
        swatch(
            ui,
            form,
            "Selection in the 3D view",
            "Outlines of selected brushes, displacements and boxed entities, and the glow while it has one colour.",
            &mut colors.selection_3d,
        );
        swatch(ui, form, "Selected prop boxes in the 3D view", "", &mut colors.prop_box_3d);
        swatch(ui, form, "Selection handles", "", &mut colors.handles);
        swatch(ui, form, "Block tool and marquee", "", &mut colors.tool);
        swatch(ui, form, "Faces picked for texturing", "", &mut colors.selected_faces);
        swatch(ui, form, "3D camera in the 2D views", "", &mut colors.camera);
    });
    form.card(ui, "Selection glow in the 3D view", |ui, form| {
        form.toggle(
            ui,
            "A colour for each kind",
            "Off, everything selected glows in the colour of Selection in the 3D view, as in Hammer++. On, each kind glows in its colour below.",
            &mut colors.glow_by_kind,
        );
        let by_kind = colors.glow_by_kind;
        let glow = |ui: &mut egui::Ui, form: &mut Form, name: &str, help: &str, color: &mut config::Rgb| {
            form.row(ui, name, help, |ui| {
                ui.add_enabled_ui(by_kind, |ui| ui.color_edit_button_srgb(color).changed())
                    .inner
            });
        };
        glow(ui, form, "Props", "The glow around selected props.", &mut colors.glow_props);
        glow(
            ui,
            form,
            "Entity icons",
            "The glow around a selected entity's icon and its name.",
            &mut colors.glow_icons,
        );
        glow(ui, form, "Sprites", "The glow around the bright part of a selected sprite.", &mut colors.glow_sprites);
        glow(ui, form, "Text", "The glow around the letters of selected text.", &mut colors.glow_text);
    });
}

/// The Editing page: defaults for new objects, and how selections move, turn and scale.
pub(super) fn editing(ui: &mut egui::Ui, form: &mut Form, editor: &mut Editor) {
    let mut three_d_first = editor.three_d_first();
    form.card(ui, "Way of working", |ui, form| {
        form.toggle(
            ui,
            "3D-first editing (preset)",
            "One switch for working mostly in the 3D view. It turns on the transform gizmo, nudging with the arrow \
             keys in the 3D view and the 3D grid, in the maps that are open and in new ones. Off is classic Hammer, \
             with all three off. Each has its own setting and can still be changed by itself; a map you open keeps \
             the 3D grid it was saved with.",
            &mut three_d_first,
        );
    });
    if three_d_first != editor.three_d_first() {
        editor.set_three_d_first(three_d_first);
    }
    let defaults = config::EditingOptions::default();
    let current_material = editor.material.clone();
    let current_entity = editor.entity_class.clone();
    let editing = &mut editor.config.editing;
    form.card(ui, "New objects", |ui, form| {
        form.row(
            ui,
            "Texture for new brushes",
            "What the Block tool starts with each time Mallet opens.",
            |ui| text_with_current(ui, &mut editing.default_material, &defaults.default_material, &current_material, "Use the current texture"),
        );
        form.row(
            ui,
            "Entity tool class",
            "What the Entity tool places each time Mallet opens.",
            |ui| text_with_current(ui, &mut editing.default_entity, &defaults.default_entity, &current_entity, "Use the current class"),
        );
        form.row(
            ui,
            "Recent textures listed",
            "How many recently used textures the texture bar keeps.",
            |ui| {
                ui.add(egui::DragValue::new(&mut editing.recent_textures).range(1..=100))
                    .changed()
            },
        );
    });
    let transform = &mut editor.config.transform;
    form.card(ui, "Moving, rotating and scaling", |ui, form| {
        form.toggle(
            ui,
            "Texture lock",
            "Textures move and turn with brushes. Shift+L flips it.",
            &mut transform.texture_lock,
        );
        form.toggle(
            ui,
            "Texture scale lock",
            "Textures stretch when brushes are scaled.",
            &mut transform.texture_scale_lock,
        );
        form.row(
            ui,
            "Rotation snap",
            "Rotations turn in steps of this angle; holding Shift does the opposite.",
            |ui| {
                let mut changed = false;
                ui.horizontal(|ui| {
                    changed |= toggle(ui, &mut transform.snap_rotation).changed();
                    changed |= ui
                        .add_enabled(
                            transform.snap_rotation,
                            egui::DragValue::new(&mut transform.rotation_snap)
                                .range(0.0..=90.0)
                                .speed(0.5)
                                .suffix("\u{b0}"),
                        )
                        .changed();
                });
                changed
            },
        );
        form.toggle(
            ui,
            "Nudge with the arrow keys in the 2D views",
            "Arrow keys move the selection in the 2D view under the mouse, one grid step at a time; hold Ctrl for one unit.",
            &mut transform.arrow_nudge,
        );
        form.toggle(
            ui,
            "Nudge with the arrow keys in the 3D view",
            "While something is selected, the arrow keys over the 3D view move it the way they point on screen instead \
             of turning the camera: across the floor when you look down, up and sideways when you look level. With \
             nothing selected they turn the camera as before.",
            &mut transform.arrow_nudge_3d,
        );
        form.row(ui, "3D gizmo", "Handles for moving, turning and scaling in the 3D view.", |ui| {
            let mut changed = false;
            ui.horizontal_wrapped(|ui| {
                changed |= toggle(ui, &mut transform.gizmo).changed();
                ui.add_enabled_ui(transform.gizmo, |ui| {
                    for mode in crate::transform::GizmoMode::ALL {
                        changed |= ui
                            .selectable_value(&mut transform.gizmo_mode, mode, mode.label())
                            .changed();
                    }
                });
            });
            changed
        });
        form.row(ui, "Gizmo axes", "The axes the 3D gizmo works along (Ctrl+J).", |ui| {
            let mut changed = false;
            ui.horizontal_wrapped(|ui| {
                for space in crate::transform::GizmoSpace::ALL {
                    changed |= ui
                        .selectable_value(&mut transform.gizmo_space, space, space.label())
                        .on_hover_text(space.hint())
                        .changed();
                }
            });
            changed
        });
    });
}

/// A text field with a button that fills in `current`. Returns whether it changed.
fn text_with_current(ui: &mut egui::Ui, text: &mut String, hint: &str, current: &str, button: &str) -> bool {
    let mut changed = ui
        .add(
            egui::TextEdit::singleline(text)
                .hint_text(hint)
                .desired_width(ui.available_width().min(280.0)),
        )
        .changed();
    let usable = !current.is_empty() && current != text.as_str();
    if ui
        .add_enabled(usable, egui::Button::new(button).small())
        .on_hover_text(current)
        .clicked()
    {
        *text = current.to_owned();
        changed = true;
    }
    changed
}

/// The Texture browser page.
pub(super) fn texture_browser(ui: &mut egui::Ui, form: &mut Form, editor: &mut Editor) {
    let view = &mut editor.config.view;
    let browser = &mut editor.config.texture_browser;
    form.card(ui, "Texture browser", |ui, form| {
        form.row(ui, "Scrolling", "How far one notch of the wheel scrolls, as a share of a card.", |ui| {
            let mut percent = (view.texture_scroll * 100.0).round();
            let changed = ui
                .add(egui::Slider::new(&mut percent, 25.0..=200.0).step_by(25.0).suffix("%"))
                .changed();
            if changed {
                view.texture_scroll = percent / 100.0;
            }
            changed
        });
        form.row(
            ui,
            "Thumbnail size",
            "Larger thumbnails look sharper on big cards but load slower and use more memory.",
            |ui| {
                let mut changed = false;
                egui::ComboBox::from_id_salt("thumbnail_size")
                    .selected_text(format!("{} px", browser.thumbnail_size))
                    .show_ui(ui, |ui| {
                        for side in [128, 256, 512, 1024] {
                            changed |= ui
                                .selectable_value(&mut browser.thumbnail_size, side, format!("{side} px"))
                                .changed();
                        }
                    });
                changed
            },
        );
        form.row(ui, "Loading threads", "How many thumbnails load at once.", |ui| {
            ui.add(egui::Slider::new(&mut browser.threads, 1..=16)).changed()
        });
        form.row(
            ui,
            "Thumbnails kept in memory",
            "Past this, thumbnails are dropped and load again when they scroll back into view.",
            |ui| {
                ui.add(
                    egui::Slider::new(&mut browser.cache, 500..=20_000)
                        .logarithmic(true)
                        .step_by(100.0),
                )
                .changed()
            },
        );
    });
}

/// The Files page: saving, autosave and Windows file types.
pub(super) fn files(ui: &mut egui::Ui, form: &mut Form, editor: &mut Editor) {
    let files = &mut editor.config.files;
    let mut truncate = None;
    form.card(ui, "Saving", |ui, form| {
        form.row(
            ui,
            "Save new maps as",
            ".mallet is the same map at about a tenth of the size, several times faster to open and save. \
             Save As still offers both, and compiling a .mallet map writes a VMF copy for the compilers.",
            |ui| {
                let mut changed = false;
                ui.horizontal(|ui| {
                    changed |= ui
                        .selectable_value(&mut files.new_maps_as_mallet, true, ".mallet")
                        .on_hover_text("Mallet Map")
                        .changed();
                    changed |= ui
                        .selectable_value(&mut files.new_maps_as_mallet, false, ".vmf")
                        .on_hover_text("Valve Map File, which Hammer and the compilers read")
                        .changed();
                });
                changed
            },
        );
        form.row(ui, "Recent maps", "How many maps File > Recent Maps lists.", |ui| {
            let changed = ui
                .add(
                    egui::DragValue::new(&mut files.recent_maps)
                        .range(1..=config::MAX_RECENT_MAPS)
                        .suffix(" maps"),
                )
                .changed();
            if changed {
                truncate = Some(files.recent_map_count());
            }
            changed
        });
    });
    if let Some(keep) = truncate {
        editor.config.recent_maps.truncate(keep);
    }
    autosave(ui, form, &mut editor.config.autosave);
    #[cfg(windows)]
    file_types(ui, form, editor);
}

/// The autosave card of the Files page.
fn autosave(ui: &mut egui::Ui, form: &mut Form, autosave: &mut config::AutosaveOptions) {
    form.card(ui, "Autosave", |ui, form| {
        form.toggle(
            ui,
            "Autosave maps with unsaved changes",
            "Copies go to a folder of their own, so little is lost when the computer or Mallet stops without \
             warning. After such a stop, the next start offers them back.",
            &mut autosave.enabled,
        );
        let enabled = autosave.enabled;
        form.row(ui, "Every", "How long between autosaves.", |ui| {
            let unit = if autosave.minutes == 1 { " minute" } else { " minutes" };
            ui.add_enabled(
                enabled,
                egui::DragValue::new(&mut autosave.minutes)
                    .range(1..=config::AutosaveOptions::MAX_MINUTES)
                    .suffix(unit),
            )
            .changed()
        });
        form.row(
            ui,
            "Copies kept of each map",
            "The oldest copy of a map is removed when it has more than this.",
            |ui| {
                ui.add(egui::DragValue::new(&mut autosave.copies).range(1..=config::AutosaveOptions::MAX_COPIES))
                    .changed()
            },
        );
        form.row(
            ui,
            "Space the copies may take",
            "Past this, the oldest copies of any map are removed.",
            |ui| {
                ui.add(
                    egui::DragValue::new(&mut autosave.megabytes)
                        .range(config::AutosaveOptions::MEGABYTES)
                        .speed(10.0)
                        .suffix(" MB"),
                )
                .changed()
            },
        );
        let usual = config::default_autosave_folder()
            .map(|folder| folder.display().to_string())
            .unwrap_or_default();
        form.row(ui, "Autosave folder", "Leave it empty for the usual place.", |ui| {
            let changed = folder_field(ui, &mut autosave.folder, &usual);
            if let Some(folder) = autosave.folder() {
                if ui
                    .small_button(format!("{} Open the autosave folder", icon::FOLDER_OPEN))
                    .clicked()
                {
                    open_folder(&folder);
                }
            }
            changed
        });
        form.note(
            ui,
            "An error that stops Mallet copies every unsaved map first, whether autosave is on or not.",
        );
    });
}

/// The Windows file types card of the Files page.
#[cfg(windows)]
fn file_types(ui: &mut egui::Ui, form: &mut Form, editor: &mut Editor) {
    let types = shell::file_types();
    let mut mallet = None;
    let mut vmf = None;
    form.card(ui, "Windows file types", |ui, form| {
        form.note(
            ui,
            "For your Windows account only. While Mallet runs, opening a map from Explorer adds it as a tab \
             instead of starting another Mallet.",
        );
        form.row(
            ui,
            "Open .mallet maps in Mallet",
            "Double-clicking a .mallet file opens it here, and Explorer shows Mallet's icon for it.",
            |ui| {
                mallet = file_type_control(ui, &types.mallet);
                false
            },
        );
        form.row(
            ui,
            "Mallet in \"Open with\" for VMF files",
            "Right-click a VMF and choose Open with > Mallet. Hammer stays the program VMF files open in.",
            |ui| {
                vmf = file_type_control(ui, &types.vmf_open_with);
                false
            },
        );
    });
    let result = match (mallet, vmf) {
        (Some(true), _) => Some(shell::register_mallet()),
        (Some(false), _) => Some(shell::unregister_mallet()),
        (_, Some(true)) => Some(shell::add_vmf_open_with()),
        (_, Some(false)) => Some(shell::remove_vmf_open_with()),
        (None, None) => None,
    };
    match result {
        Some(Ok(())) => editor.message = "Updated the Windows file types".to_owned(),
        Some(Err(error)) => editor.message = format!("Could not update the Windows file types: {error}"),
        None => {}
    }
}

/// Whether a file type is set up, with a switch to set it up or undo it, or a button to
/// take it over from another copy of Mallet. Returns `Some(true)` to set it up for this
/// copy, `Some(false)` to undo it.
#[cfg(windows)]
fn file_type_control(ui: &mut egui::Ui, state: &shell::Registration) -> Option<bool> {
    let mut choice = None;
    match state {
        shell::Registration::ThisCopy | shell::Registration::No => {
            let mut on = matches!(state, shell::Registration::ThisCopy);
            if toggle(ui, &mut on).clicked() {
                choice = Some(on);
            }
        }
        shell::Registration::OtherCopy(path) => {
            ui.label(
                RichText::new(format!("{} Set up for {}", icon::WARNING_CIRCLE, path.display()))
                    .size(12.0)
                    .color(WARNING),
            );
            ui.horizontal(|ui| {
                if ui
                    .button("Use this copy")
                    .on_hover_text(
                        std::env::current_exe()
                            .map(|exe| exe.display().to_string())
                            .unwrap_or_default(),
                    )
                    .clicked()
                {
                    choice = Some(true);
                }
                if ui.button("Turn off").clicked() {
                    choice = Some(false);
                }
            });
        }
    }
    choice
}

/// The Interface page.
pub(super) fn interface(ui: &mut egui::Ui, form: &mut Form, editor: &mut Editor) {
    let interface = &mut editor.config.interface;
    form.card(ui, "Window", |ui, form| {
        form.row(
            ui,
            "Interface size",
            "Scales menus, panels and text. Applied once you let go.",
            |ui| {
                let mut percent = (interface.scale * 100.0).round();
                let changed = ui
                    .add(egui::Slider::new(&mut percent, 50.0..=300.0).step_by(5.0).suffix("%"))
                    .changed();
                if changed {
                    interface.scale = percent / 100.0;
                }
                changed
            },
        );
        form.toggle(
            ui,
            "Vertical sync",
            "Wait for the screen's refresh. Off draws as fast as the computer can, for the lowest input delay. \
             Takes effect when Mallet next starts; MALLET_PRESENT overrides it.",
            &mut interface.vsync,
        );
        form.row(
            ui,
            "Christmas decorations",
            "Snow falling over the window and a garland of lights along the top of the viewports. During the holidays shows them from 1 December to 6 January.",
            |ui| {
                let mut changed = false;
                egui::ComboBox::from_id_salt("festive")
                    .selected_text(interface.festive.label())
                    .show_ui(ui, |ui| {
                        for mode in FestiveMode::ALL {
                            changed |= ui
                                .selectable_value(&mut interface.festive, mode, mode.label())
                                .changed();
                        }
                    });
                changed
            },
        );
    });
    form.card(ui, "Panels", |ui, form| {
        let panels = &mut interface.panels;
        for panel in Panel::ALL {
            let help = match panel {
                Panel::Toolbar => {
                    "Where the icon toolbar sits: along the top or the bottom of the window, floating over \
                     it, or hidden. Dragging the dots at its start, or View > Panels, sets it too."
                }
                Panel::Tabs => {
                    "Where the tabs of the open maps sit: along the top or the bottom of the window, or \
                     hidden. Ctrl+Tab still switches maps while they are hidden."
                }
                Panel::ToolPalette => {
                    "Which side of the window the tool palette is on, floating over it, or hidden. The \
                     tools keep their keys and their entries in the Tools menu."
                }
            };
            form.row(ui, panel.label(), help, |ui| {
                let current = panel.spot(panels);
                let mut picked = current;
                egui::ComboBox::from_id_salt(("panel_place", panel))
                    .selected_text(current.label())
                    .show_ui(ui, |ui| {
                        for choice in panel.spots() {
                            ui.selectable_value(&mut picked, choice, choice.label());
                        }
                    });
                if picked != current {
                    panel.set_spot(panels, picked);
                }
                picked != current
            });
        }
        let docks = &mut interface.docks;
        for pane in DockPane::ALL {
            let help = "Where this part of the object panel is: in the dock on the left, on the right or along \
                        the bottom of the window, floating over it, or hidden. Dragging its name moves it \
                        too, onto another part's name to share its place as a tab.";
            form.row(ui, pane.label(), help, |ui| {
                let current = docks.place_of(pane);
                let mut picked = current;
                egui::ComboBox::from_id_salt(("pane_place", pane))
                    .selected_text(current.label_for(pane))
                    .show_ui(ui, |ui| {
                        for choice in pane.places() {
                            ui.selectable_value(&mut picked, choice, choice.label_for(pane));
                        }
                    });
                if picked != current {
                    docks.put(pane, picked);
                }
                picked != current
            });
        }
    });
    form.card(ui, "Controls", |ui, form| {
        form.row(
            ui,
            "Spin arrow hold delay",
            "How long a spin arrow, such as the Face Edit Sheet's, has to be held before it starts repeating.              A shorter press takes a single step.",
            |ui| {
                ui.add(egui::Slider::new(&mut interface.spin_delay, 0.1..=2.0).step_by(0.05).suffix(" s"))
                    .changed()
            },
        );
        form.row(
            ui,
            "Spin arrow repeat speed",
            "Steps a second a held spin arrow, such as the Face Edit Sheet's, takes once it starts repeating.              It speeds up to five times this the longer the arrow is held.",
            |ui| {
                ui.add(egui::Slider::new(&mut interface.spin_repeat, 1.0..=20.0).step_by(0.5).suffix("/s"))
                    .changed()
            },
        );
    });
    let discord = &mut editor.config.discord;
    form.card(ui, "Discord", |ui, form| {
        form.toggle(
            ui,
            "Show Mallet on your Discord profile",
            "Rich Presence shows the map being edited and how long Mallet has been open, while Discord runs.",
            &mut discord.enabled,
        );
        let enabled = discord.enabled;
        form.row(ui, "Show the map's name", "Off shows only that a map is being edited.", |ui| {
            ui.add_enabled_ui(enabled, |ui| toggle(ui, &mut discord.show_map_name).changed())
                .inner
        });
    });
    let updates = &mut editor.config.updates;
    form.card(ui, "Updates", |ui, form| {
        form.toggle(
            ui,
            "Check for updates automatically",
            "Asks GitHub for a newer release when Mallet starts and every two minutes while it is open, and shows Update available in the menu bar when there is one. Help > Check for Updates asks at any time.",
            &mut updates.check_on_start,
        );
    });
}

/// A folder path that can be typed or browsed for; empty means `automatic`. Returns
/// whether it changed.
fn folder_field(ui: &mut egui::Ui, folder: &mut Option<PathBuf>, automatic: &str) -> bool {
    let mut text = folder
        .as_ref()
        .map(|path| path.display().to_string())
        .unwrap_or_default();
    let mut changed = false;
    ui.horizontal(|ui| {
        let width = (ui.available_width() - 40.0).max(120.0);
        if ui
            .add(
                egui::TextEdit::singleline(&mut text)
                    .hint_text(automatic)
                    .desired_width(width),
            )
            .changed()
        {
            *folder = (!text.trim().is_empty()).then(|| PathBuf::from(text.trim()));
            changed = true;
        }
        if ui.button(icon::FOLDER_OPEN).on_hover_text("Browse").clicked() {
            let start = folder.clone().unwrap_or_else(|| PathBuf::from(automatic));
            if let Some(picked) = rfd::FileDialog::new().set_directory(start).pick_folder() {
                *folder = Some(picked);
                changed = true;
            }
        }
    });
    changed
}

/// The Keyboard page: every action with its shortcuts, which a search finds by action or
/// by key.
pub(super) fn keyboard(ui: &mut egui::Ui, form: &mut Form, keymap: &KeyMap) {
    let mut actions: Vec<(String, Vec<String>)> = Vec::new();
    for (action, chord) in keymap.bindings() {
        let name = action.name();
        let keys = chord.label();
        match actions.iter_mut().find(|(existing, _)| *existing == name) {
            Some((_, chords)) => chords.push(keys),
            None => actions.push((name, vec![keys])),
        }
    }
    form.card(ui, "Shortcuts", |ui, form| {
        for (name, chords) in &actions {
            form.block(ui, &format!("{name} {}", chords.join(" ")), |ui| {
                ui.horizontal_top(|ui| {
                    let width = (ui.available_width() * 0.48).clamp(150.0, 340.0);
                    ui.allocate_ui_with_layout(
                        egui::vec2(width, ui.spacing().interact_size.y),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.set_width(width);
                            ui.add(
                                egui::Label::new(RichText::new(name).color(ui.visuals().strong_text_color())).truncate(),
                            );
                        },
                    );
                    ui.add_space(16.0);
                    ui.vertical(|ui| {
                        for keys in chords {
                            key_caps(ui, keys);
                        }
                    });
                });
            });
        }
    });
}

/// The Automation page: the MCP server and how to connect a program to it.
pub(super) fn agents(ui: &mut egui::Ui, form: &mut Form, editor: &mut Editor, mcp_url: Option<&str>) {
    let agents = &mut editor.config.agents;
    let url = mcp_url
        .map(str::to_owned)
        .unwrap_or_else(|| format!("http://127.0.0.1:{}/mcp", agents.port));
    form.card(ui, "MCP server", |ui, form| {
        form.block(ui, "mcp server status running address url copy", |ui| {
            ui.horizontal(|ui| match mcp_url {
                Some(url) => {
                    ui.label(RichText::new(icon::CHECK_CIRCLE).color(GOOD).size(16.0));
                    ui.label(RichText::new("Running at").color(GOOD));
                    ui.label(RichText::new(url).monospace());
                    if ui.small_button(format!("{} Copy", icon::CLIPBOARD_TEXT)).clicked() {
                        ui.ctx().copy_text(url.to_owned());
                    }
                }
                None => {
                    ui.label(RichText::new(icon::X_CIRCLE).color(ERROR).size(16.0));
                    ui.label(RichText::new("The MCP server is off").color(ERROR));
                }
            });
        });
        form.toggle(
            ui,
            "Run the MCP server",
            "Also lets a map opened from Explorer join this Mallet as a tab. Takes effect when Mallet next starts.",
            &mut agents.enabled,
        );
        let enabled = agents.enabled;
        form.row(
            ui,
            "Port",
            &format!(
                "On 127.0.0.1, {} by default. MALLET_MCP_PORT overrides it, and 0 there turns the server off.",
                crate::mcp::DEFAULT_PORT
            ),
            |ui| {
                ui.add_enabled(enabled, egui::DragValue::new(&mut agents.port).range(1024..=65535))
                    .changed()
            },
        );
        form.toggle(
            ui,
            "Connected programs work in their own view",
            "They get their own tab, camera, views, grid, selection and tools, and cannot click, type or open \
             windows, so you can keep looking around while they edit. Their edits to the map still show at once.",
            &mut agents.own_view,
        );
        form.toggle(
            ui,
            "Show MCP as a multiplayer guest",
            "Share the independent camera with editors on the same shared tab. It leaves after about a minute of inactivity.",
            &mut agents.share_camera,
        );
        form.row(ui, "Fallback MCP nickname", "Used when a client supplies no name. Each session can call set_agent_name.", |ui| {
            let changed = ui.add_enabled(
                agents.own_view && agents.share_camera,
                egui::TextEdit::singleline(&mut agents.nickname)
                    .hint_text("MCP")
                    .char_limit(mallet_session::presence::NAME_LIMIT),
            ).changed();
            if changed {
                agents.nickname.retain(|c| c.is_alphanumeric() || " _-.".contains(c));
            }
            changed
        });
        form.row(ui, "MCP color", "Choose a separate guest color for the MCP camera.", |ui| {
            ui.add_enabled_ui(agents.own_view && agents.share_camera, |ui| {
                ui.horizontal(|ui| crate::app::multiplayer::guest_color_picker(ui, &mut agents.guest_color, None)).inner
            }).inner
        });
    });
    form.card(ui, "Connect a program", |ui, form| {
        let config = format!(r#"{{ "mcpServers": {{ "mallet": {{ "type": "http", "url": "{url}" }} }} }}"#);
        form.block(ui, "connect client configuration mcp.json claude", |ui| {
            ui.label("Add this to the program's .mcp.json:");
            ui.add_space(4.0);
            egui::Frame::new()
                .fill(ui.visuals().extreme_bg_color)
                .corner_radius(6.0)
                .inner_margin(egui::Margin::same(8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(egui::Label::new(RichText::new(&config).monospace()).wrap());
                });
            ui.add_space(4.0);
            if ui.button(format!("{} Copy", icon::CLIPBOARD_TEXT)).clicked() {
                ui.ctx().copy_text(config.clone());
            }
        });
    });
}
