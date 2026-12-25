//! The Propper window: Hammer++'s Propper++ settings, the Build and Compile buttons and
//! what the model compiler printed.

use eframe::egui;

use super::compile_window::open_folder;
use super::MalletApp;
use crate::config::ToolKind;
use crate::dock_layout::DockPane;
use crate::editor::{AtlasFormat, Editor, PropperOptions, PropperOrigin, PropperSkin, PropperSwap, PROPPER_VISGROUP};

/// Width of the window's text fields.
const FIELD_WIDTH: f32 = 300.0;

/// The longest side, in points, the atlas preview is shown at.
const PREVIEW_SIDE: f32 = 512.0;

/// Height of the compiler output's list.
const LOG_HEIGHT: f32 = 150.0;

/// The Propper window's state. Its settings live in the config, so they are kept
/// between runs.
#[derive(Default)]
pub(super) struct PropperWindow {
    open: bool,
    /// How the last Build or Compile went.
    status: String,
    /// The atlas last baked for a look, with what there is to say about it.
    picture: Option<(egui::TextureHandle, String)>,
}

/// What a button of the window asks for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Command {
    BuildAndCompile,
    Build,
    Compile,
    Explore,
    Defaults,
    Cancel,
    Preview,
    PickOrigin,
}

impl MalletApp {
    /// Opens the Propper window, or closes it when it is open.
    pub(super) fn toggle_propper(&mut self) {
        self.propper.open = !self.propper.open;
    }

    /// The Propper window. Also follows the model compiler while the window is closed,
    /// so a compile started before closing it still ends up in the map.
    pub(super) fn propper_window(&mut self, ctx: &egui::Context, editor: &mut Editor) {
        if let Some(outcome) = editor.propper_poll() {
            self.propper.status = match outcome {
                Ok(()) => editor.message.clone(),
                Err(error) => error,
            };
        }
        let running = editor.propper.job.as_ref().is_some_and(|job| job.running());
        if running {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        let marked = self.propper.open && (editor.config.propper.origin == PropperOrigin::Picked || editor.propper.picking_origin);
        editor.overlay.origin_mark = marked.then(|| glam::DVec3::from_array(editor.config.propper.origin_point));
        if !self.propper.open {
            editor.propper.picking_origin = false;
            return;
        }
        let mut open = true;
        let mut command = None;
        let before = editor.config.propper.clone();
        let picking_origin = editor.propper.picking_origin;
        let preview = editor.propper_preview();
        let models = preview.models;
        let built = editor.propper.build.is_some();
        let compiler = editor.tool_path(ToolKind::Studiomdl);
        let log = match &editor.propper.job {
            Some(job) => job.log(),
            None => editor.propper.log.clone(),
        };
        let baking = editor.propper.job.as_ref().and_then(|job| job.progress());
        let status = &self.propper.status;
        super::dialogs::show(
            ctx,
            DockPane::Propper,
            "Propper",
            Some(&mut open),
            |window| window.collapsible(false).resizable(false),
            |ui| {
                let options = &mut editor.config.propper;
                match models {
                    0 => ui.label("Select the brushes, displacements and props to turn into a model."),
                    1 => ui.label("The selection becomes one model."),
                    count => ui.colored_label(
                        ui.visuals().warn_fg_color,
                        format!(
                            "The selection becomes {count} models, one for each group, brush entity and loose \
                             object, named with _1, _2 and so on. Group it first to get one model."
                        ),
                    ),
                };
                if preview.props > 1 {
                    ui.label(format!(
                        "{} props, {} draw calls now and {} as built.",
                        preview.props, preview.draw_calls, preview.draw_calls_after
                    ))
                    .on_hover_text(
                        "The game draws every material of every prop on its own. One model draws each of its                          materials once, so combining props that share materials saves the most.",
                    );
                }
                if compiler.is_none() {
                    ui.colored_label(ui.visuals().error_fg_color, ToolKind::Studiomdl.missing());
                }
                ui.separator();
                if settings_grid(ui, options, picking_origin) {
                    command = Some(Command::PickOrigin);
                }
                ui.separator();
                toggles(ui, options);
                ui.separator();
                skins(ui, options, &preview.materials);
                if atlas(ui, options, models > 0 && !running) {
                    command = Some(Command::Preview);
                }
                ui.separator();
                ui.horizontal(|ui| {
                    let ready = models > 0 && !running;
                    let both = ui.add_enabled(ready && compiler.is_some(), egui::Button::new("Build + Compile"));
                    if both.on_hover_text("Write the model's files, compile them and put the model in the map.").clicked() {
                        command = Some(Command::BuildAndCompile);
                    }
                    let build = ui.add_enabled(ready, egui::Button::new("Build Only"));
                    if build.on_hover_text("Write the QC and SMD files without compiling, to edit them by hand first.").clicked() {
                        command = Some(Command::Build);
                    }
                    let compile = ui.add_enabled(built && !running && compiler.is_some(), egui::Button::new("Compile Only"));
                    if compile.on_hover_text("Compile the files of the last build as they are on disk now.").clicked() {
                        command = Some(Command::Compile);
                    }
                    let explore = ui.add_enabled(built, egui::Button::new("Explore"));
                    if explore.on_hover_text("Open the folder with the QC and SMD files.").clicked() {
                        command = Some(Command::Explore);
                    }
                    if ui.button("Defaults").on_hover_text("Put every setting back as it was at first.").clicked() {
                        command = Some(Command::Defaults);
                    }
                    if running {
                        ui.spinner();
                    }
                });
                if let Some(share) = baking {
                    ui.horizontal(|ui| {
                        ui.add(egui::ProgressBar::new(share).desired_width(FIELD_WIDTH).text("Baking ambient occlusion"));
                        if ui.button("Cancel").clicked() {
                            command = Some(Command::Cancel);
                        }
                    });
                }
                if !status.is_empty() {
                    ui.label(status.as_str());
                }
                if !log.is_empty() {
                    egui::ScrollArea::vertical()
                        .max_height(LOG_HEIGHT)
                        .auto_shrink([false, true])
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            for line in &log {
                                let lower = line.to_ascii_lowercase();
                                let color = if lower.contains("error") {
                                    ui.visuals().error_fg_color
                                } else if lower.contains("warning") {
                                    ui.visuals().warn_fg_color
                                } else {
                                    ui.visuals().text_color()
                                };
                                ui.label(egui::RichText::new(line).monospace().color(color));
                            }
                        });
                }
            },
        );
        if let Some(command) = command {
            self.propper.status = match run(command, editor) {
                Ok(status) => status,
                Err(error) => error,
            };
        }
        let baked = editor.propper.preview.lock().ok().and_then(|mut preview| preview.take());
        if let Some(picture) = baked {
            let size = [picture.width as usize, picture.height as usize];
            let image = egui::ColorImage::from_rgba_unmultiplied(size, &picture.rgba);
            let caption = format!(
                "{} by {}, {} pieces, {:.2} texels a unit, {:.0}% of the atlas used",
                picture.width,
                picture.height,
                picture.charts,
                picture.texels_per_unit,
                picture.filled * 100.0
            );
            let texture = ctx.load_texture("propper atlas preview", image, egui::TextureOptions::LINEAR);
            self.propper.picture = Some((texture, caption));
        }
        let mut keep = true;
        if let Some((texture, caption)) = &self.propper.picture {
            super::dialogs::show(
                ctx,
                DockPane::AtlasPreview,
                "Atlas preview",
                Some(&mut keep),
                |window| window.collapsible(false).resizable(false),
                |ui| {
                    let size = texture.size_vec2();
                    let shown = size * (PREVIEW_SIDE / size.max_elem()).min(1.0);
                    ui.image((texture.id(), shown));
                    ui.label(caption.as_str());
                },
            );
        }
        if !keep {
            self.propper.picture = None;
        }
        if editor.config.propper != before && !ctx.input(|input| input.pointer.any_down()) {
            editor.save_config();
        }
        if !open {
            self.propper.open = false;
            editor.save_config();
        }
    }
}

/// Does what a button asks, and says how it went.
fn run(command: Command, editor: &mut Editor) -> Result<String, String> {
    let options = editor.config.propper.clone();
    match command {
        Command::BuildAndCompile => {
            let notes = editor.propper_build(&options)?.notes.join(" ");
            editor.propper_compile()?;
            Ok(format!("Compiling... {notes}"))
        }
        Command::Build => {
            let build = editor.propper_build(&options)?;
            let noun = if build.models.len() == 1 { "model" } else { "models" };
            let status = format!(
                "Built the files of {} {noun} in {}. {}",
                build.models.len(),
                build.folder.display(),
                build.notes.join(" ")
            );
            editor.propper_bake()?;
            Ok(status)
        }
        Command::PickOrigin => {
            if !editor.stop_origin_pick() {
                editor.start_origin_pick();
            }
            Ok(String::new())
        }
        Command::Preview => {
            editor.propper_preview_atlas(&options)?;
            Ok("Baking a preview...".to_owned())
        }
        Command::Cancel => {
            if let Some(job) = &editor.propper.job {
                job.cancel();
            }
            Ok("Cancelling...".to_owned())
        }
        Command::Compile => {
            editor.propper_compile()?;
            Ok("Compiling...".to_owned())
        }
        Command::Explore => {
            if let Some(build) = &editor.propper.build {
                open_folder(&build.folder);
            }
            Ok(String::new())
        }
        Command::Defaults => {
            editor.config.propper = PropperOptions::default();
            Ok(String::new())
        }
    }
}

/// The settings with a value: names, folders, numbers and the origin.
fn settings_grid(ui: &mut egui::Ui, options: &mut PropperOptions, picking: bool) -> bool {
    let mut pick = false;
    let text = |ui: &mut egui::Ui, label: &str, value: &mut String, hint: &str| {
        ui.label(label);
        ui.add(egui::TextEdit::singleline(value).desired_width(FIELD_WIDTH))
            .on_hover_text(hint);
        ui.end_row();
    };
    egui::Grid::new("propper settings").num_columns(2).show(ui, |ui| {
        text(
            ui,
            "Model Path + Name",
            &mut options.model,
            "Under the game's models folder, without .mdl. $vmf stands for the map's name.",
        );
        ui.label("");
        ui.checkbox(
            &mut options.suffix_existing,
            "Add incremental suffix if already existing MDL name is found",
        )
        .on_hover_text("Names the model _0, _1 and so on rather than writing over a model of that name.");
        ui.end_row();
        text(
            ui,
            "Source file directory",
            &mut options.source_dir,
            "Where the QC and SMD files go: in the game folder, or a full path. $vmf stands for the map's name.",
        );
        text(
            ui,
            "Material path",
            &mut options.material_dir,
            "Where the model's versions of brush materials go, under the game's materials folder.",
        );
        text(
            ui,
            "Entity name as physics mesh",
            &mut options.physics,
            "The name of an entity whose brushes are the collision model, $self for the selection itself, or blank \
             for no collision.",
        );
        text(
            ui,
            "Entity classname",
            &mut options.classname,
            "The class of the entity that takes the selection's place.",
        );
        text(
            ui,
            "Prop data",
            &mut options.prop_data,
            "For a prop_physics class: the prop data the model is based on, such as Wooden.Medium or Metal.Large. Blank              picks one by the surface property.",
        );
        text(
            ui,
            "Surfaceprop",
            &mut options.surfaceprop,
            "Blank picks the surface property of the material covering the most area, or of the most common model.",
        );
        ui.label("Scale");
        ui.horizontal(|ui| {
            for (axis, value) in ["X", "Y", "Z"].into_iter().zip(&mut options.scale) {
                ui.label(axis);
                ui.add(egui::DragValue::new(value).speed(0.01).range(-100.0..=100.0));
            }
        })
        .response
        .on_hover_text("Scale along each axis. A negative value mirrors the model along it.");
        ui.end_row();
        text(
            ui,
            "Mass",
            &mut options.mass,
            "In kilograms. Blank lets the compiler work it out from the collision model.",
        );
        ui.label("Smoothing angle");
        ui.add(egui::DragValue::new(&mut options.smoothing).speed(1.0).range(0.0..=180.0).suffix("°"))
            .on_hover_text("Smooths brush faces that meet at less than this angle, for round shapes. 0 keeps them flat.");
        ui.end_row();
        ui.label("Origin");
        egui::ComboBox::from_id_salt("propper origin")
            .selected_text(options.origin.label())
            .show_ui(ui, |ui| {
                for origin in PropperOrigin::ALL {
                    ui.selectable_value(&mut options.origin, origin, origin.label());
                }
            })
            .response
            .on_hover_text(
                "Where the model's origin is. The first choice uses a single entity's own origin and the middle of \
                 the selection otherwise, as Hammer++ does. Picked point is one you place yourself.",
            );
        ui.end_row();
        ui.label("");
        ui.horizontal(|ui| {
            let button = ui.selectable_label(picking, "Pick in a view");
            if button
                .on_hover_text(
                    "Place the origin yourself: click a surface in the 3D view to put it there, or click and drag in \
                     the 2D views to move it along their axes. A yellow cross marks it, and can be dragged in the 2D views at any time. Escape stops.",
                )
                .clicked()
            {
                pick = true;
            }
            ui.add_enabled_ui(options.origin == PropperOrigin::Picked, |ui| {
                for (axis, value) in ["X", "Y", "Z"].into_iter().zip(&mut options.origin_point) {
                    ui.label(axis);
                    ui.add(egui::DragValue::new(value).speed(1.0));
                }
            });
        });
        ui.end_row();
    });
    pick
}

/// The settings that are on or off, in two columns.
fn toggles(ui: &mut egui::Ui, options: &mut PropperOptions) {
    let move_label = format!("Move selection to '{PROPPER_VISGROUP}' visgroup");
    ui.columns(2, |columns| {
        let [left, right] = columns else { return };
        left.checkbox(&mut options.relocate_materials, "Relocate materials")
            .on_hover_text("Writes the model's versions of brush materials into the material path, leaving the originals alone.");
        left.checkbox(&mut options.rename_shaders, "Rename shaders")
            .on_hover_text("Turns LightmappedGeneric, WorldVertexTransition and Water materials into VertexLitGeneric, which models need.");
        left.checkbox(&mut options.remove_bump, "Remove $bumpmap/$phong")
            .on_hover_text("Lets static props be lit per vertex, which bump maps and Phong prevent in most games.");
        left.checkbox(&mut options.concave, "$concave collision")
            .on_hover_text("Keeps each brush as its own collision piece. Off wraps one hull around everything.");
        left.checkbox(&mut options.remove_bad_faces, "Remove bad collision faces")
            .on_hover_text("Has the compiler drop tiny and thin collision faces ($remove2d).");
        left.checkbox(&mut options.bake_decals, "Bake overlays and decals")
            .on_hover_text("Bakes the overlays and decals lying on the model's brushes into it, without selecting them: painted into the atlas, or drawn just above the faces without one. Those that lie on these brushes alone go where the brushes go afterwards.");
        left.checkbox(&mut options.displacement_collision, "Collision for displacements")
            .on_hover_text("Gives each displacement a few convex collision pieces. Keep it off for large terrain.");
        right
            .checkbox(&mut options.skip_nodraw, "Skip nodraw faces")
            .on_hover_text("Leaves nodraw, sky and tool faces out of what the model draws. They still count for collision.");
        right
            .checkbox(&mut options.create_entity, "Create entity after compile")
            .on_hover_text("Puts an entity with the new model where the selection was.");
        right
            .add_enabled(options.create_entity, egui::Checkbox::new(&mut options.move_to_visgroup, move_label))
            .on_hover_text("Keeps the selection in a hidden VisGroup once the model has taken its place. Off deletes it.");
        right
            .horizontal(|ui| {
                ui.checkbox(&mut options.subdivide, "Subdivide, longest edge");
                ui.add_enabled(
                    options.subdivide,
                    egui::DragValue::new(&mut options.subdivide_size).speed(1.0).range(4.0..=4096.0),
                );
            })
            .response
            .on_hover_text("Splits triangles until no edge is longer than this many units. Large faces get the vertices that per-vertex lighting needs, small faces stay as they are. Smaller is smoother and heavier.");
        right
            .checkbox(&mut options.keep_lods, "Keep levels of detail")
            .on_hover_text("Gives the model the simpler far-away versions of the props that go into it, each at the distance its prop switched at.");
        right
            .checkbox(&mut options.cast_texture_shadows, "$casttextureshadows")
            .on_hover_text("Lets VRAD cast shadows through the model's see-through textures with -textureshadows.");
    });
}

/// The model's extra skins: for each, which materials it shows in place of the ones the
/// model is built with. `materials` are the selection's, to pick the replaced one from.
fn skins(ui: &mut egui::Ui, options: &mut PropperOptions, materials: &[String]) {
    let title = match options.skins.len() {
        0 => "Skins".to_owned(),
        count => format!("Skins ({})", count + 1),
    };
    egui::CollapsingHeader::new(title).id_salt("propper skins").show(ui, |ui| {
        ui.label("Skin 0 is the model as it is built. Each skin below shows other materials in place of some of its own.");
        let mut removed_skin = None;
        for (number, skin) in options.skins.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                ui.strong(format!("Skin {}", number + 1));
                if ui.small_button("Add replacement").clicked() {
                    skin.swaps.push(PropperSwap::default());
                }
                if ui.small_button("Remove skin").clicked() {
                    removed_skin = Some(number);
                }
            });
            let mut removed_swap = None;
            for (row, swap) in skin.swaps.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    let shown = if swap.from.is_empty() { "Material..." } else { swap.from.as_str() };
                    egui::ComboBox::from_id_salt(("propper swap", number, row))
                        .selected_text(shown.to_owned())
                        .width(FIELD_WIDTH * 0.6)
                        .show_ui(ui, |ui| {
                            for material in materials {
                                ui.selectable_value(&mut swap.from, material.clone(), material);
                            }
                        });
                    ui.label("as");
                    ui.add(
                        egui::TextEdit::singleline(&mut swap.to)
                            .hint_text("brick/brickwall001a")
                            .desired_width(FIELD_WIDTH * 0.6),
                    )
                    .on_hover_text("The material this skin shows instead, as the texture browser names it.");
                    if ui.small_button("x").on_hover_text("Remove this replacement").clicked() {
                        removed_swap = Some(row);
                    }
                });
            }
            if let Some(row) = removed_swap {
                skin.swaps.remove(row);
            }
        }
        if let Some(number) = removed_skin {
            options.skins.remove(number);
        }
        if ui.button("Add skin").clicked() {
            options.skins.push(PropperSkin {
                swaps: vec![PropperSwap::default()],
            });
        }
    });
}

/// The Lightmap Atlas settings: one texture for the whole model, which lets VRAD give a
/// static prop a lightmap.
fn atlas(ui: &mut egui::Ui, options: &mut PropperOptions, ready: bool) -> bool {
    let mut preview = false;
    let title = if options.atlas { "Lightmap Atlas (on)" } else { "Lightmap Atlas" };
    egui::CollapsingHeader::new(title).id_salt("propper atlas").show(ui, |ui| {
        ui.checkbox(&mut options.atlas, "Generate atlas").on_hover_text(
            "Bakes every material of the model into one texture with texture coordinates of its own, so the model              takes one draw call and can be lit with a lightmap. Displacement blends and tints are baked in; bump              maps, Phong and detail patterns are left out.",
        );
        ui.add_enabled_ui(options.atlas, |ui| {
            let side = |ui: &mut egui::Ui, label: &str, value: &mut u32| {
                ui.label(label);
                egui::ComboBox::from_id_salt(("propper atlas side", label))
                    .selected_text(value.to_string())
                    .width(70.0)
                    .show_ui(ui, |ui| {
                        for power in 6..=12 {
                            ui.selectable_value(value, 1 << power, (1u32 << power).to_string());
                        }
                    });
            };
            ui.horizontal(|ui| {
                side(ui, "Width", &mut options.atlas_width);
                side(ui, "Height", &mut options.atlas_height);
                ui.label("Format");
                egui::ComboBox::from_id_salt("propper atlas format")
                    .selected_text(options.atlas_format.label())
                    .width(90.0)
                    .show_ui(ui, |ui| {
                        for format in AtlasFormat::ALL {
                            ui.selectable_value(&mut options.atlas_format, format, format.label());
                        }
                    })
                    .response
                    .on_hover_text(
                        "DXT1 and DXT5 are compressed; RGB888 and RGBA8888 are not and much larger. DXT5 and RGBA8888                          keep alpha, for fences and glass.",
                    );
            });
            ui.horizontal(|ui| {
                ui.label("Padding");
                ui.add(egui::DragValue::new(&mut options.atlas_padding).range(0..=64).suffix(" px"))
                    .on_hover_text(
                        "Pixels between the pieces of the atlas. More keeps light from bleeding between them on coarse                          lightmaps; 1 or 2 leaves more room for the texture when the prop gets no lightmap.",
                    );
                ui.checkbox(&mut options.atlas_bilinear, "Bilinear filtering")
                    .on_hover_text("Blends between the materials' texels as the atlas is painted. Off looks sharper.");
                ui.checkbox(&mut options.atlas_old_algorithm, "Old algorithm").on_hover_text(
                    "Lays the pieces out as their textures are, joined where the texture runs on: fewer seams on                      shapes cut into many faces, such as arches, but uneven texture detail.",
                );
            });
            ui.separator();
            ui.checkbox(&mut options.ao, "Bake AO").on_hover_text(
                "Darkens the atlas in the model's creases and corners, where it shuts out the sky around itself,                  which VRAD does not do for props. Takes longer the more samples and the larger the atlas; it runs                  in the background and can be cancelled.",
            );
            ui.add_enabled_ui(options.ao, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Samples");
                    ui.add(egui::DragValue::new(&mut options.ao_samples).range(1..=1024))
                        .on_hover_text("Rays cast from each texel. More is smoother and slower.");
                    ui.label("Radius");
                    ui.add(egui::DragValue::new(&mut options.ao_radius).speed(1.0).range(1.0..=4096.0))
                        .on_hover_text("How far, in units, the model shades itself. Larger is stronger.");
                    ui.label("Margin");
                    ui.add(egui::DragValue::new(&mut options.ao_margin).range(0..=64).suffix(" px"))
                        .on_hover_text(
                            "Texels the shading is carried past the edges of the atlas's pieces. More hides seams; too                              much lets shading bleed between pieces.",
                        );
                    ui.label("Opacity");
                    ui.add(egui::DragValue::new(&mut options.ao_opacity).speed(0.01).range(0.0..=1.0))
                        .on_hover_text("How much of the shading shows on the texture.");
                });
                ui.checkbox(&mut options.ao_texture, "Also save the AO as a texture of its own")
                    .on_hover_text("Writes the shading beside the atlas as its name with _ao, for use in other materials.");
            });
            let button = ui.add_enabled(ready, egui::Button::new("Preview atlas"));
            if button
                .on_hover_text("Bakes the atlas of the selection's first model, with AO when it is on, and shows it without writing any files.")
                .clicked()
            {
                preview = true;
            }
        });
    });
    preview
}
