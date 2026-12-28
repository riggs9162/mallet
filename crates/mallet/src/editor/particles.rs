//! Keeps the particle systems of the game and the open map at hand for the 3D views, the
//! particle browser and the tools.

use super::Editor;
use crate::render3d::ParticlePlayback;
use mallet_content::Materials;

impl Editor {
    /// Reads the particle files of the game and the map when either changed, and tells the
    /// renderer which systems there are and how to play them.
    pub fn refresh_particles(&mut self) {
        let filesystem = self.materials.as_ref().map(Materials::shared_filesystem);
        let map = self.document.as_ref().and_then(|document| document.path.as_deref());
        self.particles.update(filesystem, map);
        let playback = ParticlePlayback {
            most: self.config.view.particle_limit() as usize,
            distance: self.config.view.particle_distance.max(0.0),
            ..self.particle_playback
        };
        if let Some(gpu) = &mut self.gpu {
            gpu.set_particle_effects(self.particles.effects());
            gpu.set_particle_playback(playback);
        }
    }

    /// Like [`Self::refresh_particles`], but waits until the files are read, for the tools
    /// and checks that need the systems at once.
    pub fn wait_for_particles(&mut self) {
        self.refresh_particles();
        if self.particles.is_loading() {
            self.particles.wait();
            self.refresh_particles();
        }
    }

    /// Like [`Self::wait_for_particles`], reading the files again first when those of the
    /// map's own folder have changed, which Mallet does not notice by itself.
    pub fn reread_particles(&mut self) {
        self.particles.forget_if_saved();
        self.wait_for_particles();
    }

    /// Starts every particle system of the views over.
    pub fn restart_particles(&mut self) {
        self.particle_playback.restarts += 1;
    }
}
