//! Hammer's Check for Problems (Alt+P): what would make the map fail to compile or play,
//! with a fix for the problems Hammer can fix itself.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;

use mallet_content::{ClassKind, MaterialLoader, PropTraits};
use mallet_vmf::edit::Edit;
use mallet_vmf::displacement::{polygon_corners, DEFAULT_LIGHTMAP_SCALE};
use mallet_vmf::geometry::{faces_bounds, solid_faces, stale_corner_sides, Bounds, Face, MAP_LIMIT};
use mallet_vmf::lightmap::{displacement_luxels, MAX_DISPLACEMENT_LUXELS};
use mallet_vmf::kv::{clean_text, is_unsafe_text, Pair};
use mallet_vmf::particles::{ParticleEntity, PARTICLE_CLASS};
use mallet_vmf::{Connection, Entity, Solid};

use crate::editor::Editor;
use crate::logic::IssueKind;
use crate::particles::{add_to_manifest, map_folder, LoadedBy};
use crate::scene::Owner;

/// The classes that count as a place for players to start.
const PLAYER_STARTS: &[&str] = &[
    "info_player_start",
    "info_player_deathmatch",
    "info_player_combine",
    "info_player_rebel",
    "info_player_counterterrorist",
    "info_player_terrorist",
    "info_player_teamspawn",
    "info_player_axis",
    "info_player_allies",
];

/// Keys every entity may have although its FGD class does not list them.
const ALWAYS_USED: &[&str] = &["id", "classname", "origin", "angles", "spawnflags", "hammerid"];

/// Names outputs may target that are not entity names.
const SPECIAL_TARGETS_PREFIX: char = '!';

/// Classes the map compiler handles itself, so no game data lists them: VBSP++ turns
/// `func_detail_illusionary` into detail brushes that nothing collides with.
const COMPILER_CLASSES: &[&str] = &["func_detail_illusionary"];

/// The problem with the displacements of `solid`, whose face polygons are `faces`, whose
/// lightmaps are more than [`MAX_DISPLACEMENT_LUXELS`] a side at their scale, or `None`
/// when every one fits.
fn displacement_lightmap_problem(solid: &Solid, faces: &[Face], object: Option<Owner>) -> Option<Problem> {
    let mut sides = Vec::new();
    let mut largest = [0, 0];
    for (index, side) in solid.sides().enumerate() {
        if side.dispinfo().is_none() {
            continue;
        }
        let Some(face) = faces.iter().find(|face| face.side == index) else {
            continue;
        };
        let scale = side.lightmap_scale.unwrap_or(DEFAULT_LIGHTMAP_SCALE);
        let Some(luxels) = displacement_luxels(&polygon_corners(&face.vertices), scale) else {
            continue;
        };
        if luxels.iter().any(|count| *count > MAX_DISPLACEMENT_LUXELS) {
            sides.push(side.id.to_string());
            largest = [largest[0].max(luxels[0]), largest[1].max(luxels[1])];
        }
    }
    let first = sides.first()?;
    let id = solid.id().unwrap_or(0);
    let [width, height] = largest;
    let detail = match sides.len() {
        1 => format!(
            "Displacement face {first} of brush {id} is too large for shadows this sharp, so they will look blurred in \
             the game. Fix raises its luxel scale just enough, or split it into smaller displacements (its lightmap \
             needs {width} by {height} luxels, and {MAX_DISPLACEMENT_LUXELS} a side is the most)"
        ),
        count => format!(
            "{count} displacement faces of brush {id} are too large for shadows this sharp, so they will look blurred \
             in the game. Fix raises their luxel scale just enough, or split them into smaller displacements (their \
             lightmaps need up to {width} by {height} luxels, and {MAX_DISPLACEMENT_LUXELS} a side is the most)"
        ),
    };
    Some(Problem {
        kind: ProblemKind::DisplacementLightmapTooBig,
        object,
        detail,
        items: sides,
    })
}

/// The problem with the corners Hammer++ saved for `solid`, whose face polygons are
/// `faces`, when they are not where its planes put them, or `None` when they fit. Mallet
/// up to 0.166.0 left them behind when it moved or reshaped a brush.
fn stale_corners_problem(solid: &Solid, faces: &[Face], object: Option<Owner>) -> Option<Problem> {
    if faces.len() < 4 || stale_corner_sides(solid, faces).is_empty() {
        return None;
    }
    let id = solid.id()?;
    Some(Problem {
        kind: ProblemKind::StaleCorners,
        object,
        detail: format!(
            "Brush {id} was saved with corners for Hammer++ that are not where the brush is now, so Hammer++ may show \
             it in another place or shape. Fix takes those corners out and leaves the brush as you see it here"
        ),
        items: vec![id.to_string()],
    })
}

/// How many entities a problem with a particle file names before it only counts the rest.
const NAMED_ENTITIES: usize = 3;

/// What a problem calls the entity of a particle system.
fn particle_label(system: &ParticleEntity) -> String {
    match system.instance {
        Some(instance) => format!("The {PARTICLE_CLASS} in instance {instance}"),
        None => format!("{PARTICLE_CLASS} {}", system.entity),
    }
}

/// The manifest's path in the game for the map in the file `map`.
fn manifest_name(map: &std::path::Path) -> Option<String> {
    let stem = map.file_stem()?.to_string_lossy().to_ascii_lowercase();
    Some(format!("maps/{stem}_particles.txt"))
}

/// What kind of problem a check found, which decides what Fix does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProblemKind {
    NoPlayerStart,
    NoClass,
    EmptyBrushEntity,
    InvalidSolid,
    MissingTarget,
    /// An output that does nothing: no target or no input.
    BrokenOutput,
    /// A key, a value or an output holds a line break or a quotation mark, which can
    /// stop Hammer and the compilers reading the map file.
    UnsafeText,
    /// An output the entity's class does not fire.
    UnknownOutput,
    /// An input the target's class does not take.
    UnknownInput,
    /// A parameter the input cannot read, or one it needs and does not get.
    BadParameter,
    UnusedKeys,
    BadLightmapScale,
    /// A displacement's lightmap is more than 125 luxels a side at its scale, so VBSP
    /// squeezes it and stretches its luxels.
    DisplacementLightmapTooBig,
    /// The corners Hammer++ saved for a brush are not those its planes make.
    StaleCorners,
    DuplicateId,
    WrongPropClass,
    UnknownClass,
    MissingParent,
    MissingInstance,
    OutsideMap,
    /// An `info_particle_system` that names no effect.
    NoParticleEffect,
    /// An `info_particle_system` that names an effect no particle file has.
    UnknownParticleEffect,
    /// A particle file the map's effects need and the game does not load for it.
    ParticleNotLoaded,
    /// A file the map's particle manifest lists that does not exist.
    MissingParticleFile,
    /// The leak line shown says the map leaks.
    Leak,
}

impl ProblemKind {
    /// What the problem is called in the list.
    pub fn label(self) -> &'static str {
        match self {
            Self::NoPlayerStart => "No player start",
            Self::NoClass => "Entity with no class",
            Self::EmptyBrushEntity => "Brush entity with no brushes",
            Self::InvalidSolid => "Brush with a gap or no thickness",
            Self::MissingTarget => "Missing target",
            Self::BrokenOutput => "Broken output",
            Self::UnsafeText => "Text that breaks the map file",
            Self::UnknownOutput => "Unknown output",
            Self::UnknownInput => "Unknown input",
            Self::BadParameter => "Output parameter",
            Self::UnusedKeys => "Unused keyvalues",
            Self::BadLightmapScale => "Shadow detail not set (luxel scale 0)",
            Self::DisplacementLightmapTooBig => "Displacement too large for its shadow detail",
            Self::StaleCorners => "Wrong corners saved for Hammer++",
            Self::DuplicateId => "Same number used twice",
            Self::WrongPropClass => "Wrong prop class",
            Self::UnknownClass => "Unknown class",
            Self::MissingParent => "Missing parent",
            Self::MissingInstance => "Instance not shown",
            Self::OutsideMap => "Brush at the map border",
            Self::NoParticleEffect => "Particle system with no effect",
            Self::UnknownParticleEffect => "Unknown particle effect",
            Self::ParticleNotLoaded => "Particle file the game will not load",
            Self::MissingParticleFile => "Missing particle file",
            Self::Leak => "Map leaks",
        }
    }
}

/// One problem: its kind, the object it is about, and what exactly is wrong.
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    pub kind: ProblemKind,
    pub object: Option<Owner>,
    pub detail: String,
    /// For unused keyvalues, the keys; for a bad lightmap scale or a displacement lightmap
    /// that is too big, the side ids; for wrong saved corners, the brush id; for a prop
    /// with the wrong class, the class Fix gives it, when one stands in for its own; for a
    /// particle file the game will not load, the file and the manifest Fix lists it in,
    /// when the map has a name.
    pub items: Vec<String>,
}

impl Problem {
    /// Whether Fix can repair it. A prop with the wrong class can be fixed when a class
    /// stands in for its own.
    pub fn fixable(&self) -> bool {
        match self.kind {
            ProblemKind::NoClass
            | ProblemKind::EmptyBrushEntity
            | ProblemKind::InvalidSolid
            | ProblemKind::UnusedKeys
            | ProblemKind::BadLightmapScale
            | ProblemKind::DisplacementLightmapTooBig
            | ProblemKind::StaleCorners => true,
            ProblemKind::WrongPropClass => !self.items.is_empty(),
            ProblemKind::ParticleNotLoaded => self.items.len() > 1,
            ProblemKind::UnsafeText => self.object.is_some(),
            ProblemKind::NoPlayerStart
            | ProblemKind::MissingTarget
            | ProblemKind::BrokenOutput
            | ProblemKind::UnknownOutput
            | ProblemKind::UnknownInput
            | ProblemKind::BadParameter
            | ProblemKind::DuplicateId
            | ProblemKind::UnknownClass
            | ProblemKind::MissingParent
            | ProblemKind::MissingInstance
            | ProblemKind::OutsideMap
            | ProblemKind::NoParticleEffect
            | ProblemKind::UnknownParticleEffect
            | ProblemKind::MissingParticleFile
            | ProblemKind::Leak => false,
        }
    }

    /// What Fix does about it, where the kind of problem does not say: the class a prop
    /// with the wrong class is given.
    pub fn fix_note(&self) -> Option<String> {
        if let (ProblemKind::ParticleNotLoaded, Some(manifest)) = (self.kind, self.items.get(1)) {
            return Some(format!(
                "Fix adds the file to {manifest}, which is written at once and is not undone by Undo."
            ));
        }
        let class = self
            .items
            .first()
            .filter(|_| self.kind == ProblemKind::WrongPropClass)?;
        Some(format!("Fix makes it a {class}, which keeps the model."))
    }
}

/// What decides which prop classes keep the models a check meets, read once for each
/// model however many props use it.
struct PropModels {
    /// The game's loader, or `None` without a game to read models from.
    loader: Option<MaterialLoader>,
    /// Each model looked at so far, by its path in lower case with forward slashes: its
    /// traits and whether it has a collision model, or `None` when it cannot be read.
    known: HashMap<String, Option<(PropTraits, bool)>>,
}

impl PropModels {
    fn new(loader: Option<MaterialLoader>) -> Self {
        Self {
            loader,
            known: HashMap::new(),
        }
    }

    /// The problem of a prop whose class the map compiler or the game takes its model
    /// from, when `entity` is one, with the class that stands in for its own if there is
    /// one. Only the `prop_` classes have such rules, so no other entity's model is
    /// read. Nothing is said without a game, or about a model that cannot be read.
    fn wrong_class(&mut self, entity: &Entity, owner: Option<Owner>) -> Option<Problem> {
        let classname = entity.classname();
        if !classname.trim().to_ascii_lowercase().starts_with("prop_") {
            return None;
        }
        let model = entity
            .get("model")
            .filter(|model| model.to_ascii_lowercase().ends_with(".mdl"))?;
        let loader = self.loader.as_ref()?;
        let (traits, collision) = self
            .known
            .entry(model.replace('\\', "/").to_ascii_lowercase())
            .or_insert_with(|| Some((loader.model_prop_traits(model)?, loader.model_has_collision(model))))
            .as_ref()?;
        let reason = traits.class_problem(classname, *collision)?;
        Some(Problem {
            kind: ProblemKind::WrongPropClass,
            object: owner,
            detail: format!("{classname} {} uses {model}. {reason}", entity.id().unwrap_or(0)),
            items: traits
                .replacement_class(classname, *collision)
                .map(str::to_owned)
                .into_iter()
                .collect(),
        })
    }
}

/// The problem with the text of `entity`, when a key, a value or an output holds something
/// a map file cannot carry, such as the line break of a pasted line.
fn unsafe_text_problem(entity: &Entity, owner: Option<Owner>) -> Option<Problem> {
    let mut places: Vec<String> = entity
        .keys()
        .filter(|pair| is_unsafe_text(&pair.key) || is_unsafe_text(&pair.value))
        .map(|pair| clean_text(&pair.key).into_owned())
        .collect();
    if entity.has_unsafe_connections() {
        places.push("its outputs".to_owned());
    }
    (!places.is_empty()).then(|| Problem {
        kind: ProblemKind::UnsafeText,
        object: owner,
        detail: format!(
            "{} {} has a line break or a quotation mark in {}, which can stop Hammer and the compilers reading the map",
            clean_text(entity.classname()),
            entity.id().unwrap_or(0),
            places.join(", ")
        ),
        items: Vec::new(),
    })
}

/// What is wrong with a brush whose box reaches the map border, or `None` for one well
/// inside it. VBSP stops at a brush past the border, and VBSP++ at one that touches it.
fn border_problem(id: u32, bounds: &Bounds) -> Option<String> {
    if bounds.is_empty() {
        return None;
    }
    let reach = bounds.min.abs().max(bounds.max.abs()).max_element();
    if reach < MAP_LIMIT {
        return None;
    }
    let how = if reach > MAP_LIMIT { "crosses" } else { "touches" };
    Some(format!(
        "Brush {id} {how} the map border at ±{MAP_LIMIT}: it spans {} to {}. Move it inside, or the map will not compile",
        point(bounds.min),
        point(bounds.max)
    ))
}

/// A point as the problem list writes it, in whole units where they are whole.
fn point(at: glam::DVec3) -> String {
    let number = |value: f64| format!("{}", (value * 100.0).round() / 100.0);
    format!("({} {} {})", number(at.x), number(at.y), number(at.z))
}

impl Editor {
    /// Checks the open map the way Hammer's Check for Problems does, and for props whose
    /// class loses their model, which Hammer leaves to the compile log and the game's
    /// console.
    pub fn check_for_problems(&self) -> Vec<Problem> {
        let Some(document) = &self.document else {
            return Vec::new();
        };
        let vmf = &document.vmf;
        let mut problems = Vec::new();
        let mut models = PropModels::new(self.materials.as_ref().map(|materials| materials.loader()));
        let names: HashSet<String> = vmf
            .all_entities()
            .flat_map(|entity| [entity.get("targetname"), Some(entity.classname())])
            .flatten()
            .filter(|name| !name.is_empty())
            .map(str::to_ascii_lowercase)
            .collect();
        let starts = vmf
            .entities()
            .any(|entity| PLAYER_STARTS.iter().any(|class| entity.classname().eq_ignore_ascii_case(class)));
        if !starts {
            problems.push(Problem {
                kind: ProblemKind::NoPlayerStart,
                object: None,
                detail: "Players have nowhere to start; add an info_player_start".to_owned(),
                items: Vec::new(),
            });
        }
        let mut solid_ids: HashMap<u32, usize> = HashMap::new();
        let mut entity_ids: HashMap<u32, usize> = HashMap::new();
        for entity in vmf.all_entities() {
            let world = entity.classname().eq_ignore_ascii_case("worldspawn");
            let owner = entity.id().map(Owner::Entity);
            if let Some(id) = entity.id().filter(|_| !world) {
                *entity_ids.entry(id).or_default() += 1;
            }
            problems.extend(unsafe_text_problem(entity, owner));
            for solid in entity.solids() {
                let solid_owner = if world { solid.id().map(Owner::Solid) } else { owner };
                if let Some(id) = solid.id() {
                    *solid_ids.entry(id).or_default() += 1;
                }
                let faces = solid_faces(solid);
                if let Some(detail) = border_problem(solid.id().unwrap_or(0), &faces_bounds(&faces)) {
                    problems.push(Problem {
                        kind: ProblemKind::OutsideMap,
                        object: solid_owner,
                        detail,
                        items: Vec::new(),
                    });
                }
                if solid.sides().all(|side| side.dispinfo().is_none()) && faces.len() < 4 {
                    problems.push(Problem {
                        kind: ProblemKind::InvalidSolid,
                        object: solid_owner,
                        detail: format!(
                            "Brush {} has a gap or no thickness, so the game cannot use it; Fix deletes it",
                            solid.id().unwrap_or(0)
                        ),
                        items: solid.id().map(|id| vec![id.to_string()]).unwrap_or_default(),
                    });
                }
                let bad_scales: Vec<String> = solid
                    .sides()
                    .filter(|side| side.lightmap_scale == Some(0))
                    .map(|side| side.id.to_string())
                    .collect();
                if !bad_scales.is_empty() {
                    problems.push(Problem {
                        kind: ProblemKind::BadLightmapScale,
                        object: solid_owner,
                        detail: format!(
                            "Brush {} has {} with a luxel scale of 0, which gives the compiler no size for its \
                             shadows. Fix sets {DEFAULT_LIGHTMAP_SCALE}, the usual value; Face Edit can change it",
                            solid.id().unwrap_or(0),
                            crate::app::count(bad_scales.len(), "face")
                        ),
                        items: bad_scales,
                    });
                }
                problems.extend(displacement_lightmap_problem(solid, &faces, solid_owner));
                problems.extend(stale_corners_problem(solid, &faces, solid_owner));
            }
            if world {
                continue;
            }
            self.check_entity(entity, owner, &names, &mut models, &mut problems);
        }
        let logic = self.logic();
        for wire in &logic.wires {
            let label = logic.label(wire.source);
            let classname = label.map_or("entity", |label| label.classname.as_str());
            for issue in wire.issues.iter().filter(|issue| issue.kind != IssueKind::UnsafeText) {
                problems.push(Problem {
                    kind: match issue.kind {
                        IssueKind::MissingTarget => ProblemKind::MissingTarget,
                        IssueKind::NoTarget | IssueKind::NoInput => ProblemKind::BrokenOutput,
                        IssueKind::UnsafeText => ProblemKind::UnsafeText,
                        IssueKind::UnknownOutput => ProblemKind::UnknownOutput,
                        IssueKind::UnknownInput => ProblemKind::UnknownInput,
                        IssueKind::MissingParameter | IssueKind::BadParameter => ProblemKind::BadParameter,
                    },
                    object: Some(Owner::Entity(wire.source)),
                    detail: format!(
                        "{classname} {}'s output {} to {} {}: {}",
                        wire.source,
                        wire.connection.output,
                        wire.connection.target,
                        wire.connection.input,
                        issue.text
                    ),
                    items: Vec::new(),
                });
            }
        }
        if let Some(leak) = self.pointfile.as_ref().filter(|_| !self.leak_stale()) {
            let mut detail = format!("{}.", leak.summary());
            if let Some(hole) = &leak.hole {
                for note in &hole.notes {
                    detail.push(' ');
                    detail.push_str(note);
                }
            }
            problems.push(Problem {
                kind: ProblemKind::Leak,
                object: leak.source.as_ref().map(|source| Owner::Entity(source.entity)),
                detail,
                items: Vec::new(),
            });
        }
        for problem in &self.scene.instance_problems {
            problems.push(Problem {
                kind: ProblemKind::MissingInstance,
                object: Some(Owner::Entity(problem.entity)),
                detail: format!("Instance {} {}", problem.entity, problem.detail),
                items: Vec::new(),
            });
        }
        self.check_particles(&names, &mut problems);
        for (ids, noun) in [(&solid_ids, "brushes"), (&entity_ids, "entities")] {
            let mut duplicates: Vec<(&u32, &usize)> = ids.iter().filter(|(_, count)| **count > 1).collect();
            duplicates.sort();
            for (id, count) in duplicates {
                problems.push(Problem {
                    kind: ProblemKind::DuplicateId,
                    object: None,
                    detail: format!(
                        "{count} {noun} share the number {id}, so editing one of them may change another instead"
                    ),
                    items: Vec::new(),
                });
            }
        }
        problems
    }

    /// The checks of the particle systems, the map's own and those its instances place.
    /// What needs the particle files is left out while they are not read; callers that
    /// can wait for them call [`Editor::wait_for_particles`] first.
    fn check_particles(&self, names: &HashSet<String>, problems: &mut Vec<Problem>) {
        let effects = self.particles.effects();
        let known = !effects.is_empty() && !self.particles.is_loading();
        let map = self.document.as_ref().and_then(|document| document.path.as_deref());
        let manifest = map.and_then(manifest_name);
        let mut unloaded: BTreeMap<String, Vec<&ParticleEntity>> = BTreeMap::new();
        for system in &self.scene.particles {
            let owner = Some(Owner::Entity(system.owner()));
            let label = particle_label(system);
            let problem = |kind: ProblemKind, detail: String| Problem {
                kind,
                object: owner,
                detail,
                items: Vec::new(),
            };
            if system.effect.is_empty() {
                problems.push(problem(
                    ProblemKind::NoParticleEffect,
                    format!("{label} has no effect_name, so it shows nothing"),
                ));
            } else if known && !system.effect.contains('$') {
                if effects.get(&system.effect).is_none() {
                    problems.push(problem(
                        ProblemKind::UnknownParticleEffect,
                        format!("{label} plays \"{}\", which no particle file has", system.effect),
                    ));
                }
                for effect in effects.family(&system.effect) {
                    if effect.loaded_by == LoadedBy::Nothing {
                        let users = unloaded.entry(effect.file.to_string()).or_default();
                        if users.last().is_none_or(|last| last.entity != system.entity) {
                            users.push(system);
                        }
                    }
                }
            }
            let own_points_are_checked = system.instance.is_none()
                && self.entity_class(PARTICLE_CLASS).is_some_and(|class| {
                    class.property("cpoint1").is_some_and(|property| property.kind == "target_destination")
                });
            if own_points_are_checked {
                continue;
            }
            for point in system.points.iter().filter(|point| point.anchor.is_none()) {
                let name = point.name.split(',').next().unwrap_or_default().trim().to_ascii_lowercase();
                if !name.contains('$') && !name.starts_with(SPECIAL_TARGETS_PREFIX) && !names.contains(&name) {
                    problems.push(problem(
                        ProblemKind::MissingTarget,
                        format!("{label}'s cpoint{} names \"{}\", which nothing is called", point.index, point.name),
                    ));
                }
            }
        }
        for (file, users) in unloaded {
            let mut who: Vec<String> = users.iter().take(NAMED_ENTITIES).map(|system| particle_label(system)).collect();
            if users.len() > NAMED_ENTITIES {
                who.push(format!("{} more", users.len() - NAMED_ENTITIES));
            }
            let (needs, items) = match &manifest {
                Some(manifest) => (format!("{manifest} listing it"), vec![file.clone(), manifest.clone()]),
                None => (
                    "a maps/<map>_particles.txt listing it, so save the map first".to_owned(),
                    Vec::new(),
                ),
            };
            problems.push(Problem {
                kind: ProblemKind::ParticleNotLoaded,
                object: users.first().map(|system| Owner::Entity(system.owner())),
                detail: format!(
                    "The game does not load {file}, so it cannot show {}. The map needs {needs}",
                    who.join(", ")
                ),
                items,
            });
        }
        if let Some(manifest) = &manifest {
            for file in effects.missing.iter().filter(|_| !self.particles.is_loading()) {
                problems.push(Problem {
                    kind: ProblemKind::MissingParticleFile,
                    object: None,
                    detail: format!("{manifest} lists {file}, which does not exist"),
                    items: Vec::new(),
                });
            }
        }
    }

    /// Lists `files` in the open map's particle manifest: the one there is, or else a new
    /// one in the `maps` folder of the map's `_pak` folder, or of the game without one.
    /// What a manifest holds already is kept.
    fn list_particle_files(&mut self, files: &[String]) -> Result<PathBuf, String> {
        let map = self
            .document
            .as_ref()
            .and_then(|document| document.path.clone())
            .ok_or("save the map first, as its particle manifest is named after it")?;
        let manifest = manifest_name(&map).ok_or("the map's file has no name")?;
        self.wait_for_particles();
        let effects = self.particles.effects();
        let (path, text) = match &effects.map_manifest {
            Some(path) => {
                let text = std::fs::read(path).map_err(|error| format!("could not read {}: {error}", path.display()))?;
                (path.clone(), text)
            }
            None => {
                let folder = map_folder(&map)
                    .or_else(|| self.game_dir().map(std::path::Path::to_owned))
                    .ok_or("choose a game folder first")?;
                let text = match effects.map_files.as_slice() {
                    [] => Vec::new(),
                    listed => crate::particles::manifest_text(listed).into_bytes(),
                };
                (folder.join(&manifest), text)
            }
        };
        let listed = crate::particles::manifest_files(&String::from_utf8_lossy(&text));
        let new: Vec<String> = files.iter().filter(|file| !listed.contains(file)).cloned().collect();
        if new.is_empty() {
            return Ok(path);
        }
        let added = add_to_manifest(&text, &new)
            .ok_or_else(|| format!("{} is not a particle manifest; add the files by hand", path.display()))?;
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)
                .map_err(|error| format!("could not create {}: {error}", folder.display()))?;
        }
        std::fs::write(&path, added).map_err(|error| format!("could not write {}: {error}", path.display()))?;
        self.particles.forget();
        Ok(path)
    }

    /// The checks of one entity other than the world.
    fn check_entity(
        &self,
        entity: &Entity,
        owner: Option<Owner>,
        names: &HashSet<String>,
        models: &mut PropModels,
        problems: &mut Vec<Problem>,
    ) {
        let classname = entity.classname();
        if classname.trim().is_empty() {
            problems.push(Problem {
                kind: ProblemKind::NoClass,
                object: owner,
                detail: format!("Entity {} has no class", entity.id().unwrap_or(0)),
                items: Vec::new(),
            });
            return;
        }
        let class = self.entity_class(classname);
        let compiler_class = COMPILER_CLASSES.iter().any(|known| known.eq_ignore_ascii_case(classname.trim()));
        if class.is_none() && self.game_data.is_some() && !compiler_class {
            problems.push(Problem {
                kind: ProblemKind::UnknownClass,
                object: owner,
                detail: format!("{classname} {} is not a class the game data knows", entity.id().unwrap_or(0)),
                items: Vec::new(),
            });
        }
        if class.is_some_and(|class| class.kind == ClassKind::Solid) && entity.solids().next().is_none() {
            problems.push(Problem {
                kind: ProblemKind::EmptyBrushEntity,
                object: owner,
                detail: format!("{classname} {} has no brushes", entity.id().unwrap_or(0)),
                items: Vec::new(),
            });
        }
        problems.extend(models.wrong_class(entity, owner));
        let exists = |target: &str| {
            target.is_empty()
                || target.starts_with(SPECIAL_TARGETS_PREFIX)
                || target.ends_with('*')
                || names.contains(&target.to_ascii_lowercase())
        };
        let parent = entity
            .get("parentname")
            .map(|parent| parent.split(',').next().unwrap_or("").trim())
            .filter(|parent| !exists(parent));
        if let Some(parent) = parent {
            problems.push(Problem {
                kind: ProblemKind::MissingParent,
                object: owner,
                detail: format!(
                    "{classname} {}'s parent is \"{parent}\", which nothing is called",
                    entity.id().unwrap_or(0)
                ),
                items: Vec::new(),
            });
        }
        let Some(class) = class else { return };
        for property in class.properties.iter().filter(|property| property.kind == "target_destination") {
            if let Some(target) = entity.get(&property.name).filter(|target| !exists(target)) {
                problems.push(Problem {
                    kind: ProblemKind::MissingTarget,
                    object: owner,
                    detail: format!(
                        "{classname} {}'s {} names \"{target}\", which nothing is called",
                        entity.id().unwrap_or(0),
                        property.display
                    ),
                    items: Vec::new(),
                });
            }
        }
        let unused: Vec<String> = entity
            .items
            .iter()
            .filter_map(|item| match item {
                mallet_vmf::EntityItem::Key(pair) => Some(pair.key.clone()),
                _ => None,
            })
            .filter(|key| !is_unsafe_text(key))
            .filter(|key| {
                !ALWAYS_USED.iter().any(|always| always.eq_ignore_ascii_case(key)) && class.property(key).is_none()
            })
            .collect();
        if !unused.is_empty() {
            problems.push(Problem {
                kind: ProblemKind::UnusedKeys,
                object: owner,
                detail: format!("{classname} {} has keys its class does not use: {}", entity.id().unwrap_or(0), unused.join(", ")),
                items: unused,
            });
        }
    }

    /// The edits that give a prop another class to keep its model: the class change
    /// Object Properties makes, and the removal of each key that still holds a default of
    /// the old class and that the new class does not have, so the fix leaves no unused
    /// keyvalues behind. A key that was given a value of its own stays, and so does every
    /// key when the game data lacks either class.
    fn prop_class_edits(&self, id: u32, classname: &str) -> Vec<Edit> {
        let mut edits = self.class_change_edits(&[id], classname);
        let Some(entity) = self.entity(id) else {
            return edits;
        };
        let (Some(old), Some(new)) = (self.entity_class(entity.classname()), self.entity_class(classname)) else {
            return edits;
        };
        let stale = entity
            .items
            .iter()
            .filter_map(|item| match item {
                mallet_vmf::EntityItem::Key(pair) => Some(pair),
                _ => None,
            })
            .filter(|pair| !ALWAYS_USED.iter().any(|always| always.eq_ignore_ascii_case(&pair.key)))
            .filter(|pair| new.property(&pair.key).is_none())
            .filter(|pair| {
                old.property(&pair.key)
                    .is_some_and(|property| !property.default.is_empty() && property.default == pair.value)
            });
        edits.extend(stale.map(|pair| Edit::RemoveKey {
            entity: id,
            key: pair.key.clone(),
        }));
        edits
    }

    /// The edits that make an entity's keys, values and outputs text a map file can carry.
    fn clean_text_edits(&self, id: u32) -> Vec<Edit> {
        let Some(entity) = self.entity(id) else {
            return Vec::new();
        };
        let mut edits = Vec::new();
        if entity.keys().any(|pair| is_unsafe_text(&pair.key) || is_unsafe_text(&pair.value)) {
            edits.push(Edit::ReplaceKeys {
                entity: id,
                keys: entity
                    .keys()
                    .map(|pair| Pair::new(clean_text(&pair.key), clean_text(&pair.value)))
                    .collect(),
            });
        }
        if entity.has_unsafe_connections() {
            edits.push(Edit::SetConnections {
                entity: id,
                connections: entity.connections().iter().map(Connection::cleaned).collect(),
            });
        }
        edits
    }

    /// Copies of the brushes with these ids without the corners Hammer++ saved for them.
    fn without_saved_corners(&self, ids: &BTreeSet<u32>) -> Vec<Solid> {
        let Some(document) = &self.document else {
            return Vec::new();
        };
        ids.iter()
            .filter_map(|id| document.vmf.solid_by_id(*id).cloned())
            .map(|mut solid| {
                solid.drop_saved_corners();
                solid
            })
            .collect()
    }

    /// Fixes the problems that can be fixed, as one undo step: entities with no class or no
    /// brushes and invalid brushes are deleted, unused keys removed, lightmap scales of 0
    /// set to 16, displacements whose lightmaps are too big given the finest scale at which
    /// they fit, wrong corners saved for Hammer++ taken out, line breaks and quotation
    /// marks taken out of keys, values and outputs, and a prop with the wrong class is
    /// given the class that stands in for its own. Particle files the game will not load
    /// are listed in the map's particle manifest, which Undo leaves as it is. Returns how
    /// many problems were fixed.
    pub fn fix_problems(&mut self, problems: &[Problem]) -> Result<usize, String> {
        let mut edits = Vec::new();
        let mut fixed = 0;
        let mut scales: Vec<u32> = Vec::new();
        let mut too_big: BTreeSet<u32> = BTreeSet::new();
        let mut stale: BTreeSet<u32> = BTreeSet::new();
        let mut particle_files: Vec<String> = Vec::new();
        for problem in problems.iter().filter(|problem| problem.fixable()) {
            match (problem.kind, problem.object) {
                (ProblemKind::NoClass | ProblemKind::EmptyBrushEntity, Some(Owner::Entity(entity))) => {
                    edits.push(Edit::RemoveEntity { entity });
                }
                (ProblemKind::InvalidSolid, _) => {
                    edits.extend(
                        problem
                            .items
                            .iter()
                            .filter_map(|id| id.parse().ok())
                            .map(|solid| Edit::RemoveSolid { solid }),
                    );
                }
                (ProblemKind::UnusedKeys, Some(Owner::Entity(entity))) => {
                    edits.extend(problem.items.iter().map(|key| Edit::RemoveKey {
                        entity,
                        key: key.clone(),
                    }));
                }
                (ProblemKind::UnsafeText, Some(Owner::Entity(entity))) => {
                    edits.extend(self.clean_text_edits(entity));
                }
                (ProblemKind::BadLightmapScale, _) => {
                    scales.extend(problem.items.iter().filter_map(|id| id.parse::<u32>().ok()));
                }
                (ProblemKind::DisplacementLightmapTooBig, _) => {
                    too_big.extend(problem.items.iter().filter_map(|id| id.parse::<u32>().ok()));
                }
                (ProblemKind::StaleCorners, _) => {
                    stale.extend(problem.items.iter().filter_map(|id| id.parse::<u32>().ok()));
                }
                (ProblemKind::ParticleNotLoaded, _) => {
                    particle_files.extend(problem.items.first().cloned());
                }
                (ProblemKind::WrongPropClass, Some(Owner::Entity(entity))) => {
                    let Some(class) = problem.items.first() else { continue };
                    edits.extend(self.prop_class_edits(entity, class));
                }
                _ => continue,
            }
            fixed += 1;
        }
        let cleared = self.without_saved_corners(&stale);
        if !cleared.is_empty() {
            edits.insert(0, Edit::ReplaceSolids(cleared));
        }
        if !edits.is_empty() {
            self.apply_edit(&Edit::Batch(edits))?;
        }
        if !scales.is_empty() {
            let sides = scales.into_iter().collect();
            self.edit_sides(&sides, None, |side, _| side.lightmap_scale = Some(DEFAULT_LIGHTMAP_SCALE))?;
        }
        if !too_big.is_empty() {
            self.edit_sides(&too_big, None, |side, polygon| {
                side.fit_displacement_lightmap(polygon);
            })?;
        }
        self.message = format!("Fixed {fixed} problems");
        if !particle_files.is_empty() {
            let path = self.list_particle_files(&particle_files)?;
            self.message = format!("Fixed {fixed} problems; wrote {}", path.display());
        }
        Ok(fixed)
    }
}

#[cfg(test)]
mod tests {
    use glam::DVec3;
    use serde_json::json;

    use mallet_vmf::build::box_solid;

    use super::*;
    use crate::tools::run;
    use crate::tools::test_game::{json_of, TestGame};

    /// Adds an entity of a class with a model, and returns its id.
    fn place(editor: &mut Editor, classname: &str, model: &str) -> u32 {
        let keys = [("model".to_owned(), model.to_owned())];
        editor.create_entity(classname, DVec3::ZERO, &keys).unwrap()
    }

    /// The props whose class loses their model, with what is said about each.
    fn wrong_classes(editor: &Editor) -> Vec<Problem> {
        let mut problems = editor.check_for_problems();
        problems.retain(|problem| problem.kind == ProblemKind::WrongPropClass);
        problems
    }

    #[test]
    fn props_whose_class_loses_their_model_are_found() {
        let game = TestGame::new("prop-classes");
        game.model("test/drum", true, Some("Metal.Medium"), true);
        game.model("test/lamp", true, None, true);
        game.model("test/citizen", false, None, true);
        let mut editor = game.editor();
        let static_drum = place(&mut editor, "prop_static", "models/test/drum.mdl");
        let dynamic_drum = place(&mut editor, "prop_dynamic", "Models\\Test\\Drum.MDL");
        place(&mut editor, "prop_physics", "models/test/drum.mdl");
        place(&mut editor, "prop_dynamic_override", "models/test/drum.mdl");
        place(&mut editor, "prop_static", "models/test/lamp.mdl");
        let physics_lamp = place(&mut editor, "prop_physics", "models/test/lamp.mdl");
        let static_citizen = place(&mut editor, "prop_static", "models/test/citizen.mdl");
        place(&mut editor, "npc_citizen", "models/test/citizen.mdl");
        place(&mut editor, "prop_static", "models/test/missing.mdl");

        let found = wrong_classes(&editor);
        let props: Vec<Option<Owner>> = found.iter().map(|problem| problem.object).collect();
        let expected = [static_drum, dynamic_drum, physics_lamp, static_citizen].map(|id| Some(Owner::Entity(id)));
        assert_eq!(props, expected);
        assert_eq!(
            found[0].detail,
            format!(
                "prop_static {static_drum} uses models/test/drum.mdl. It has prop data, which makes it a physics \
                 prop, so VBSP leaves it out of the map."
            )
        );
        assert!(
            found[1].detail.contains("prop_dynamic_override takes it"),
            "{}",
            found[1].detail
        );
        assert!(found[2].detail.contains("no prop data"), "{}", found[2].detail);
        assert!(found[3].detail.contains("$staticprop"), "{}", found[3].detail);
    }

    #[test]
    fn fixing_a_prop_gives_it_a_class_that_keeps_its_model() {
        let game = TestGame::new("prop-class-fix");
        game.model("test/drum", true, Some("Metal.Medium"), true);
        game.model("test/crate", true, None, true);
        game.model("test/citizen", false, None, true);
        game.model("test/sign", true, None, false);
        let mut editor = game.editor();
        let props = [
            place(&mut editor, "prop_static", "models/test/drum.mdl"),
            place(&mut editor, "prop_dynamic", "models/test/drum.mdl"),
            place(&mut editor, "prop_physics", "models/test/crate.mdl"),
            place(&mut editor, "prop_static", "models/test/citizen.mdl"),
            place(&mut editor, "prop_physics", "models/test/sign.mdl"),
        ];
        let classes = |editor: &Editor| props.map(|id| editor.entity(id).unwrap().classname().to_owned());

        let found = wrong_classes(&editor);
        let fixes: Vec<&str> = found
            .iter()
            .map(|problem| problem.items.first().map_or("none", String::as_str))
            .collect();
        let fixed = [
            "prop_dynamic_override",
            "prop_dynamic_override",
            "prop_physics_override",
            "prop_dynamic",
        ];
        assert_eq!(fixes[..4], fixed);
        assert_eq!(
            fixes[4], "none",
            "no class stands in for a physics prop without a collision model"
        );
        assert!(found[0].fixable() && !found[4].fixable());
        assert_eq!(
            found[0].fix_note().as_deref(),
            Some("Fix makes it a prop_dynamic_override, which keeps the model.")
        );
        assert_eq!(found[4].fix_note(), None);

        assert_eq!(editor.fix_problems(&found), Ok(4));
        assert_eq!(classes(&editor)[..4], fixed);
        assert_eq!(classes(&editor)[4], "prop_physics");
        let left = wrong_classes(&editor);
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].object, Some(Owner::Entity(props[4])));

        assert_eq!(
            editor.step_history(false),
            Ok(true),
            "the whole fix is one step to undo"
        );
        let before = [
            "prop_static",
            "prop_dynamic",
            "prop_physics",
            "prop_static",
            "prop_physics",
        ];
        assert_eq!(classes(&editor), before);
    }

    #[test]
    fn fixing_a_prop_drops_the_defaults_its_new_class_has_no_use_for() {
        let classes = "@PointClass = prop_static : \"A static prop.\" [\n\
            model(studio) : \"Model\"\n\
            solid(integer) : \"Collisions\" : 6\n\
            screenspacefade(integer) : \"Screen space fade\" : 0\n\
            ]\n\
            @PointClass = prop_dynamic_override : \"A dynamic prop.\" [\n\
            model(studio) : \"Model\"\n\
            solid(integer) : \"Collisions\" : 6\n\
            health(integer) : \"Health\" : 0\n\
            ]\n";
        let game = TestGame::new("prop-class-keys");
        game.model("test/drum", true, Some("Metal.Medium"), true);
        let mut editor = game.editor();
        editor.game_data = Some(std::sync::Arc::new(mallet_content::GameData::parse(classes).unwrap()));
        let plain = place(&mut editor, "prop_static", "models/test/drum.mdl");
        let tuned = place(&mut editor, "prop_static", "models/test/drum.mdl");
        editor.set_key_on(&[tuned], "screenspacefade", "1").unwrap();
        editor.set_key_on(&[tuned], "targetname", "drum").unwrap();
        assert_eq!(editor.entity(plain).unwrap().get("screenspacefade"), Some("0"));

        let found = wrong_classes(&editor);
        assert_eq!(editor.fix_problems(&found), Ok(2));
        let keys = |id: u32| {
            let entity = editor.entity(id).unwrap();
            ["classname", "screenspacefade", "solid", "health", "targetname"].map(|key| entity.get(key))
        };
        let class = Some("prop_dynamic_override");
        assert_eq!(keys(plain), [class, None, Some("6"), Some("0"), None]);
        assert_eq!(keys(tuned), [class, Some("1"), Some("6"), Some("0"), Some("drum")]);
        let unused: Vec<Option<Owner>> = editor
            .check_for_problems()
            .iter()
            .filter(|problem| problem.kind == ProblemKind::UnusedKeys)
            .map(|problem| problem.object)
            .collect();
        assert_eq!(
            unused,
            [Some(Owner::Entity(tuned))],
            "only keys with a value of their own are left"
        );
    }

    #[test]
    fn agents_are_told_the_fix_and_can_ask_for_it() {
        let game = TestGame::new("prop-class-tool");
        game.model("test/drum", true, Some("Metal.Medium"), true);
        let mut editor = game.editor();
        let drum = place(&mut editor, "prop_static", "models/test/drum.mdl");
        let wrong = |listed: &serde_json::Value| -> Vec<serde_json::Value> {
            let problems = listed["problems"].as_array().unwrap().iter();
            problems
                .filter(|entry| entry["kind"] == "Wrong prop class")
                .cloned()
                .collect()
        };

        let listed = wrong(&json_of(&run(&mut editor, "check_for_problems", &json!({}))));
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0]["object"]["entity"], drum);
        assert_eq!(listed[0]["fixable"], true);
        assert_eq!(
            listed[0]["fix"],
            "Fix makes it a prop_dynamic_override, which keeps the model."
        );

        let fixed = json_of(&run(&mut editor, "check_for_problems", &json!({ "fix": true })));
        assert!(wrong(&fixed).is_empty());
        assert_eq!(editor.entity(drum).unwrap().classname(), "prop_dynamic_override");
    }

    /// A map as a program that knows nothing of the limits of a map file wrote it.
    const BROKEN: &str = "world\n{\n\"id\" \"1\"\n\"classname\" \"worldspawn\"\n\"message\" \"A map\n\"\n}\n\
        entity\n{\n\"id\" \"2\"\n\"classname\" \"sky_camera\"\n\"fogcolor\" \"79 67 57\n\"\n\"origin\" \"0 0 0\"\n}\n\
        entity\n{\n\"id\" \"3\"\n\"classname\" \"logic_relay\"\n\"targetname\" \"relay\"\nconnections\n{\n\
        \"OnTrigger\" \"relay,Disable,,0,-1\r\n\"\n}\n}\n\
        entity\n{\n\"id\" \"4\"\n\"classname\" \"editor_text\"\n\"message\" \"one\\ntwo\"\n}\n";

    #[test]
    fn line_breaks_in_a_saved_map_are_found_and_fixed() {
        let mut editor = Editor::default();
        editor.new_map();
        editor.document.as_mut().unwrap().vmf = mallet_vmf::Vmf::parse(BROKEN).unwrap();
        let broken = |editor: &Editor| -> Vec<Problem> {
            let mut problems = editor.check_for_problems();
            problems.retain(|problem| problem.kind == ProblemKind::UnsafeText);
            problems
        };
        let found = broken(&editor);
        let owners: Vec<Option<Owner>> = found.iter().map(|problem| problem.object).collect();
        assert_eq!(owners, [1, 2, 3].map(|id| Some(Owner::Entity(id))));
        assert!(found[1].detail.starts_with("sky_camera 2 has a line break"), "{}", found[1].detail);
        assert!(found[1].detail.contains("in fogcolor,"), "{}", found[1].detail);
        assert!(found[2].detail.contains("in its outputs,"), "{}", found[2].detail);
        assert!(found.iter().all(Problem::fixable));

        assert_eq!(editor.fix_problems(&found), Ok(3));
        assert!(broken(&editor).is_empty());
        assert_eq!(editor.entity(1).unwrap().get("message"), Some("A map"));
        assert_eq!(editor.entity(2).unwrap().get("fogcolor"), Some("79 67 57"));
        assert_eq!(editor.entity(4).unwrap().get("message"), Some("one\\ntwo"));
        assert_eq!(editor.entity(3).unwrap().connections().len(), 1);

        assert_eq!(editor.step_history(false), Ok(true));
        let values = [(1, "message", "A map\n"), (2, "fogcolor", "79 67 57\n")];
        for (id, key, value) in values {
            assert_eq!(editor.entity(id).unwrap().get(key), Some(value), "the whole fix is one step to undo");
        }
    }

    #[test]
    fn a_key_with_a_line_break_in_its_name_is_fixed_with_everything_else() {
        let game = TestGame::new("unsafe-keys");
        let mut editor = game.editor();
        editor.game_data = Some(std::sync::Arc::new(
            mallet_content::GameData::parse("@PointClass = light : \"A light.\" [ style(integer) : \"Style\" : 0 ]").unwrap(),
        ));
        let map = "world { \"id\" \"1\" \"classname\" \"worldspawn\" }\n\
                   entity { \"id\" \"2\" \"classname\" \"light\" \"style\n\" \"1\" \"extra\n\" \"2\" \"more\" \"3\" }";
        editor.document.as_mut().unwrap().vmf = mallet_vmf::Vmf::parse(map).unwrap();
        let problems = editor.check_for_problems();
        assert!(editor.fix_problems(&problems).is_ok());
        let light = editor.entity(2).unwrap();
        assert_eq!(["style", "extra", "more"].map(|key| light.get(key)), [Some("1"), Some("2"), None]);
        let unused = editor.check_for_problems();
        let unused = unused.iter().find(|problem| problem.kind == ProblemKind::UnusedKeys).unwrap();
        assert_eq!(unused.items, ["extra"]);
    }

    #[test]
    fn prop_classes_are_not_judged_without_a_game() {
        let mut editor = Editor::default();
        editor.new_map();
        place(&mut editor, "prop_static", "models/test/drum.mdl");
        assert!(wrong_classes(&editor).is_empty());
    }

    #[test]
    fn an_empty_map_needs_a_player_start_and_missing_targets_are_found() {
        let mut editor = Editor::default();
        editor.new_map();
        let kinds = |editor: &Editor| editor.check_for_problems().iter().map(|problem| problem.kind).collect::<Vec<_>>();
        assert_eq!(kinds(&editor), [ProblemKind::NoPlayerStart]);
        let keys = [("target".to_owned(), "nowhere".to_owned())];
        editor.create_entity("info_player_start", DVec3::ZERO, &[]).unwrap();
        let relay = editor.create_entity("logic_relay", DVec3::ZERO, &keys).unwrap();
        let connection = mallet_vmf::Connection {
            output: "OnTrigger".to_owned(),
            target: "missing_door".to_owned(),
            input: "Open".to_owned(),
            parameter: String::new(),
            delay: 0.0,
            refires: -1,
        };
        editor.set_outputs(relay, vec![connection]).unwrap();
        assert!(kinds(&editor).contains(&ProblemKind::MissingTarget));
        assert!(!kinds(&editor).contains(&ProblemKind::NoPlayerStart));
    }

    #[test]
    fn wrong_corners_saved_for_hammer_are_found_and_taken_out() {
        let game = TestGame::new("stale-corners");
        let mut editor = game.editor();
        let mut brush = |x: f64, saved_at: f64| {
            let mut ids = mallet_vmf::IdAllocator::for_map(&editor.document.as_ref().unwrap().vmf);
            let corner = DVec3::new(x, 0.0, 0.0);
            let mut solid = box_solid(corner, corner + DVec3::splat(64.0), "DEV/A", &mut ids).unwrap();
            let faces = solid_faces(&solid);
            for (index, side) in solid.sides_mut().enumerate() {
                let mut block = mallet_vmf::kv::Block::new("vertices_plus");
                for vertex in &faces.iter().find(|face| face.side == index).unwrap().vertices {
                    block.push_pair("v", mallet_vmf::format_vec3(*vertex + DVec3::X * (saved_at - x)));
                }
                side.extra.push(mallet_vmf::kv::Item::Block(block));
            }
            let id = solid.id().unwrap();
            let entity = editor.document.as_ref().unwrap().vmf.world().unwrap().id().unwrap();
            let edit = Edit::AddSolid { entity, index: None, solid };
            editor.apply_edit(&edit).unwrap();
            id
        };
        let good = brush(0.0, 0.0);
        let stale = brush(256.0, 248.0);
        let corners = |editor: &Editor, id: u32| {
            let solid = editor.document.as_ref().unwrap().vmf.solid_by_id(id).unwrap();
            solid.sides().map(|side| side.saved_corners().len()).sum::<usize>()
        };
        let wrong = |editor: &Editor| {
            let mut problems = editor.check_for_problems();
            problems.retain(|problem| problem.kind == ProblemKind::StaleCorners);
            problems
        };

        let found = wrong(&editor);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].object, Some(Owner::Solid(stale)));
        assert_eq!(editor.fix_problems(&found), Ok(1));
        assert_eq!((corners(&editor, good), corners(&editor, stale)), (24, 0));
        assert!(wrong(&editor).is_empty());
        editor.step_history(false).unwrap();
        assert_eq!(corners(&editor, stale), 24, "undo brings the saved corners back");
    }
}
