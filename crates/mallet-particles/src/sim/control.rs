//! Control points: the places in the world a particle system is steered by.

use glam::Vec3;

/// How many control points a system has.
pub const CONTROL_POINTS: usize = 64;

/// The direction a control point faces.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Axes {
    pub forward: Vec3,
    pub right: Vec3,
    pub up: Vec3,
}

impl Default for Axes {
    fn default() -> Self {
        Self::from_angles(Vec3::ZERO)
    }
}

impl Axes {
    /// The axes of an entity with these angles: pitch, yaw and roll in degrees.
    pub fn from_angles(angles: Vec3) -> Self {
        let (sp, cp) = angles.x.to_radians().sin_cos();
        let (sy, cy) = angles.y.to_radians().sin_cos();
        let (sr, cr) = angles.z.to_radians().sin_cos();
        Self {
            forward: Vec3::new(cp * cy, cp * sy, -sp),
            right: Vec3::new(-sr * sp * cy + cr * sy, -sr * sp * sy - cr * cy, -sr * cp),
            up: Vec3::new(cr * sp * cy + sr * sy, cr * sp * sy - sr * cy, cr * cp),
        }
    }

    /// Turns a vector written in the point's own space, x ahead, y to the left and z up,
    /// into the world's.
    pub fn rotate(&self, local: Vec3) -> Vec3 {
        self.forward * local.x - self.right * local.y + self.up * local.z
    }

    /// Turns a vector of the world into the point's own space; undoes [`Self::rotate`].
    pub fn unrotate(&self, world: Vec3) -> Vec3 {
        Vec3::new(self.forward.dot(world), -self.right.dot(world), self.up.dot(world))
    }
}

/// One control point.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ControlPoint {
    pub position: Vec3,
    /// Where it was before the step that is running.
    pub previous: Vec3,
    pub axes: Axes,
    /// The number of the control point it belongs to.
    pub parent: usize,
}
