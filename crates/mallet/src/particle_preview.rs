//! Shows a particle system on its own, for the particle browser and the tools: a small
//! map with one `info_particle_system` in it, drawn with the 3D views' renderer.

use eframe::egui::Color32;
use glam::DVec3;
use mallet_vmf::geometry::Bounds;
use mallet_vmf::Vmf;

use crate::config::ParticleShow;
use crate::editor::Editor;
use crate::particles::Effects;
use crate::render3d::{CameraStyle, LightingInput, ParticlePlayback, Renderer3D, ViewFilter};
use crate::scene::{Overlay, Scene};
use crate::view3d::Camera3D;

/// How far apart the control points of a preview stand.
const POINT_SPACING: f64 = 128.0;
/// The least radius of what the camera is pulled back to show.
const LEAST_RADIUS: f64 = 24.0;
/// The preview's field of view, in degrees.
const FOV: f64 = 60.0;

/// How much further back than needed the camera stands.
const MARGIN: f64 = 1.03;
/// What is behind the effect: dark enough for glows and light enough for smoke.
const BACKDROP: Color32 = Color32::from_rgb(58, 64, 74);

/// Where the camera of a preview stands around the effect.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PreviewAngle {
    pub yaw: f64,
    /// Above 0 looks down on the effect.
    pub pitch: f64,
    /// How many times closer than where all of it fits.
    pub zoom: f64,
}

impl Default for PreviewAngle {
    fn default() -> Self {
        Self {
            yaw: 45.0,
            pitch: 15.0,
            zoom: 1.0,
        }
    }
}

/// A particle system on show.
pub struct ParticlePreview {
    renderer: Renderer3D,
    scene: Scene,
    /// The system on show, and the reading of the particle files it is from.
    shown: Option<(String, u64)>,
    /// How far apart its control points stand.
    spacing: f64,
    /// The room it has taken so far, so the camera does not follow every spark.
    bounds: Bounds,
}

/// The control points besides the first that a system and its children read, as far as
/// their settings name them.
pub fn control_points(effects: &Effects, name: &str) -> Vec<usize> {
    let mut points: Vec<usize> = effects
        .family(name)
        .into_iter()
        .flat_map(|effect| effect.definition.read_points())
        .filter(|point| *point > 0)
        .collect();
    points.sort_unstable();
    points.dedup();
    points
}

/// The text of a map with the system at the origin and its control points in a row.
fn map_text(name: &str, points: &[usize], spacing: f64) -> String {
    let name = name.replace(['"', '\n', '\r'], "");
    let keys: String = points.iter().map(|point| format!("\t\"cpoint{point}\" \"point{point}\"\n")).collect();
    let targets: String = points
        .iter()
        .enumerate()
        .map(|(index, point)| {
            let along = (index + 1) as f64 * spacing;
            format!(
                "entity\n{{\n\t\"id\" \"{}\"\n\t\"classname\" \"info_target\"\n\t\"targetname\" \"point{point}\"\n\t\"origin\" \"{along} 0 0\"\n}}\n",
                index + 10
            )
        })
        .collect();
    format!(
        "world\n{{\n\t\"id\" \"1\"\n\t\"classname\" \"worldspawn\"\n}}\nentity\n{{\n\t\"id\" \"2\"\n\t\"classname\" \"info_particle_system\"\n\t\"origin\" \"0 0 0\"\n\t\"angles\" \"0 0 0\"\n\t\"start_active\" \"1\"\n\t\"effect_name\" \"{name}\"\n{keys}}}\n{targets}"
    )
}

impl ParticlePreview {
    pub fn new(mut renderer: Renderer3D) -> Self {
        renderer.set_backdrop(BACKDROP);
        Self {
            renderer,
            scene: Scene::default(),
            shown: None,
            spacing: POINT_SPACING,
            bounds: Bounds::EMPTY,
        }
    }

    /// Puts another system on show, from its start.
    pub fn show(&mut self, editor: &Editor, name: &str) -> Result<(), String> {
        let wanted = (name.to_ascii_lowercase(), editor.particles.generation());
        if self.shown.as_ref() == Some(&wanted) {
            return Ok(());
        }
        let points = control_points(editor.particles.effects(), name);
        let vmf = Vmf::parse(&map_text(name, &points, self.spacing)).map_err(|error| error.to_string())?;
        self.scene = Scene::build(&vmf, &editor.models, None, &editor.decal_sizes);
        self.renderer.set_particle_effects(editor.particles.effects());
        self.renderer.restart_particles();
        self.bounds = Bounds::EMPTY;
        self.shown = Some(wanted);
        Ok(())
    }

    /// Starts the system on show over.
    pub fn restart(&mut self) {
        self.renderer.restart_particles();
        self.bounds = Bounds::EMPTY;
    }

    /// Runs the system on show on by `seconds` at once.
    pub fn skip(&mut self, seconds: f64) {
        self.renderer.skip_particles(seconds);
    }

    /// How many particles there are now.
    pub fn particle_count(&self) -> usize {
        self.renderer.particle_count()
    }

    /// Whether what it needs is still being loaded.
    pub fn is_loading(&self) -> bool {
        self.renderer.textures_loading() > 0
    }

    pub fn renderer(&mut self) -> &mut Renderer3D {
        &mut self.renderer
    }

    /// The camera that shows all the room the system has taken so far from `angle`.
    fn camera(&mut self, angle: PreviewAngle, aspect: f64) -> Camera3D {
        if let Some((min, max)) = self.renderer.particle_bounds() {
            self.bounds.add_point(min.as_dvec3());
            self.bounds.add_point(max.as_dvec3());
        }
        let bounds = if self.bounds.is_empty() {
            Bounds {
                min: DVec3::splat(-LEAST_RADIUS),
                max: DVec3::splat(LEAST_RADIUS),
            }
        } else {
            self.bounds
        };
        let mut camera = Camera3D::new();
        camera.yaw = angle.yaw;
        camera.pitch = -angle.pitch;
        camera.fov = FOV;
        camera.aspect = aspect;
        let radius = (bounds.size().length() * 0.5).max(LEAST_RADIUS);
        let across = (FOV * 0.5).to_radians().tan();
        let down = across / aspect.max(0.01);
        let (forward, right) = (camera.forward(), camera.right());
        let up = right.cross(forward);
        let half = (bounds.size() * 0.5).max(DVec3::splat(LEAST_RADIUS * 0.5));
        let distance = (0..8)
            .map(|corner| {
                let side = |axis: i32| if corner >> axis & 1 == 0 { -1.0 } else { 1.0 };
                let corner = half * DVec3::new(side(0), side(1), side(2));
                (corner.dot(right).abs() / across).max(corner.dot(up).abs() / down) - corner.dot(forward)
            })
            .fold(0.0, f64::max);
        let distance = distance * MARGIN / angle.zoom.max(0.01);
        camera.position = bounds.center() - camera.forward() * distance;
        camera.far = distance + radius * 4.0;
        camera
    }

    /// Whether all of the system has ended and nothing is left of it.
    pub fn is_finished(&self) -> bool {
        self.renderer.particles_finished()
    }

    /// Plays a system that has ended again, seen from where it was.
    pub fn replay(&mut self) {
        self.renderer.restart_particles();
    }

    /// Whether the picture of the last draw changes by itself, so it has to be drawn
    /// again.
    pub fn is_moving(&self) -> bool {
        self.renderer.sprites_animating(0)
    }

    /// Draws the system into the renderer's first slot, `size` pixels large. Returns
    /// whether its picture was made anew.
    pub fn draw(
        &mut self,
        editor: &mut Editor,
        angle: PreviewAngle,
        playback: ParticlePlayback,
        size: [u32; 2],
    ) -> bool {
        self.draw_view(editor, angle, playback, size).1
    }

    /// [`Self::draw`] that also gives the picture, to show it in the window.
    pub fn draw_view(
        &mut self,
        editor: &mut Editor,
        angle: PreviewAngle,
        playback: ParticlePlayback,
        size: [u32; 2],
    ) -> (&eframe::wgpu::TextureView, bool) {
        self.renderer.set_particle_playback(ParticlePlayback {
            restarts: self.renderer.particle_restarts(),
            distance: 0.0,
            ..playback
        });
        let camera = self.camera(angle, f64::from(size[0]) / f64::from(size[1].max(1)));
        let lighting = LightingInput {
            options: &editor.config.lighting,
            texture_lights: &editor.texture_lights,
        };
        let filter = ViewFilter {
            helpers: false,
            occlusion: false,
            skybox_3d: false,
            particles: ParticleShow::All,
            grid: Default::default(),
            ..editor.view_filter()
        };
        self.renderer.render(
            0,
            CameraStyle::Textured,
            &self.scene,
            &Overlay::default(),
            &camera,
            size,
            editor.materials.as_mut(),
            &editor.models,
            lighting,
            filter,
        )
    }
}
