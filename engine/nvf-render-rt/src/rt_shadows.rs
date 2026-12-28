//! GPU visibility pass and spike readback.
use bevy::prelude::*;

pub mod effects;
pub mod pass;
pub mod split;
pub mod spike;

pub const K: usize = 4;
pub const PROBE: &str = include_str!("rt_shadows/probe.wgsl");
pub const CHECK: &str = include_str!("rt_shadows/check.wgsl");

/// Whether the world view has the RT bindings in this frame: set by the render world's
/// extraction, read by the spike's check, which counts colours only once they are bound.
#[derive(Resource, Clone, Default)]
pub struct ViewBound(pub std::sync::Arc<std::sync::atomic::AtomicBool>);

/// The selected view's main-pass and output sizes as the render world last prepared them (the
/// upscaler's override is the render world's), and how many times they changed: what the spike's
/// check scales its squares by, and how it knows a frame between its asking and its picture had
/// other sizes (a change and its reverse count twice).
#[derive(Resource, Clone, Default)]
pub struct FrameSizes(pub std::sync::Arc<std::sync::Mutex<(Option<[UVec2; 2]>, u64)>>);

/// A shape not named as a fixture is one for a light that lies within this far of its box
/// (game units, about 23 cm): a bulb or shade of another name the light sits
/// in [engineering choice].
pub const FIXTURE_MARGIN: f32 = 16.0;

/// Such a shape's bounding sphere is no larger than this (game units, about 1.8 m), so a
/// wall, floor, ceiling or room piece next to a light is never one [engineering choice: the
/// interior kits' pieces are 256 units and more].
pub const FIXTURE_RADIUS: f32 = 128.0;

/// How far `light` lies outside the box `aabb` placed by `to_world` (game units, 0 inside),
/// when the box is small enough to be a fixture ([`FIXTURE_RADIUS`]); `None` for a larger one.
pub fn fixture_gap(light: Vec3, to_world: &bevy::math::Affine3A, aabb: &bevy::camera::primitives::Aabb) -> Option<f32> {
    let m = to_world.matrix3;
    let scale = Vec3::new(m.x_axis.length(), m.y_axis.length(), m.z_axis.length());
    let half = Vec3::from(aabb.half_extents) * scale;
    let radius = half.length();
    if radius > FIXTURE_RADIUS {
        return None;
    }
    let centre = Vec3::from(to_world.transform_point3a(aabb.center));
    // Far from its sphere: no need for the box.
    let far = centre.distance(light) - radius;
    if far > FIXTURE_MARGIN {
        return Some(far);
    }
    let local = Vec3::from(to_world.inverse().transform_point3a(light.into()) - aabb.center);
    let outside = (local.abs() * scale - half).max(Vec3::ZERO);
    Some(outside.length())
}
