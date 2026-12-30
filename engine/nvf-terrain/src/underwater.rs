//! Under-water fog: while the camera is below the water surface of its cell, the
//! camera's distance fog becomes the water type's under-water fog (WATR DNAM under fog
//! near / far [documented: xEdit names]). Its colour goes from the water type's shallow
//! colour at the surface to its deep colour [`DEEP_AT`] units down, and is not lit: the
//! picture's grade (the image space by time of day) does the rest ([`fog_bytes`];
//! world.md §6 "Under-water colour", #2916) [observed in the original, hypothesis for the rule]. Leaving the
//! water hands the fog back to the weather.
//! Water effects also increases density with camera depth, capped at 2.5x, using
//! each type's above-water deep-plane reference [hypothesis; an optional enhancement].

use bevy::prelude::*;
use fnv_world::sky::Water;
use std::collections::HashMap;

/// Whether the main camera is under water this frame (set by [`underwater_fog`], so in
/// `PostUpdate`, where the app has the resource: the volumetric clouds are not drawn while it is).
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CameraSubmerged(pub bool);

/// Water types read so far, by FormID.
#[derive(Default)]
pub struct WaterTypes(pub HashMap<u32, Option<Water>>);

pub fn highest_submerged(cell: Option<(f32, u32)>, placed: Option<(f32, u32)>, camera_z: f32) -> Option<(f32, u32)> {
    cell.into_iter().chain(placed).filter(|(height, _)| camera_z < *height).max_by(|a, b| a.0.total_cmp(&b.0))
}

/// Enhanced murk [hypothesis]: a camera deeper below the shallow/deep reference
/// planes sees a denser medium. Scale both under-fog planes, preserving the record's
/// entry appearance and its zero-distance share even when the near plane is negative.
/// A 2.5x ceiling keeps very deep views usable; malformed/narrow reference ranges
/// retain the existing fog rather than turning into an almost opaque medium.
pub fn depth_fog_range(above: [f32; 3], under: [f32; 3], depth: f32, enhanced: bool) -> (f32, f32) {
    let [near, far, _] = under;
    let far = far.max(near + 1.0);
    let reference = above[1] - above[0].max(0.0);
    if !enhanced || !above[0].is_finite() || !above[1].is_finite() || !reference.is_finite() || reference < 1.0 || !depth.is_finite() {
        return (near, far);
    }
    let density = (1.0 + depth.max(0.0) / reference).min(2.5);
    (near / density, far / density)
}

/// The water type an interior's under-water fog takes: the placed water's own (its PWAT's
/// DNAM "Water", the type the renderer draws that pool with, world.rs
/// `spawn_placed_water`), else the cell's (XCWT), else the worldspace's [hypothesis: the
/// fog matches the pool's look; e.g. Vault 34's pools hold toxic water, not the
/// worldspace's Potomac].
pub fn fog_water_type(placed: Option<u32>, cell: Option<u32>, worldspace: Option<u32>) -> Option<u32> {
    placed.or(cell).or(worldspace)
}

/// How far below the surface the camera sees the water's deep colour alone
/// [hypothesis, fitted: under Lake Mead the original's picture darkens evenly with the
/// player's depth and stops about 1,100 units down, the camera some 120 above the feet;
/// both waters measured store under fog near −1,000, which may be where it comes from].
pub const DEEP_AT: f32 = 1000.0;

/// The under-water colour as display bytes with the camera `depth` units below the
/// surface: the shallow colour at the surface, the deep colour from [`DEEP_AT`] down, in
/// proportion between [observed, base game and Tale of Two Wastelands, 2026-11-18,
/// world.md §6 "Under-water colour": Lake Mead at noon, feet 150 to 1,250 units down, (72, 81, 38) to
/// (36, 42, 15), the same whichever way the camera looks; the Pitt's river 180 down,
/// (46, 53, 33) for shallow (56, 60, 34)].
pub fn fog_bytes(shallow: [u8; 3], deep: [u8; 3], depth: f32) -> [u8; 3] {
    let t = if depth.is_finite() { (depth / DEEP_AT).clamp(0.0, 1.0) } else { 0.0 };
    std::array::from_fn(|i| (shallow[i] as f32 + (deep[i] as f32 - shallow[i] as f32) * t).round() as u8)
}

/// [`fog_bytes`]' colour unrounded, in linear light.
pub fn fog_linear(shallow: [u8; 3], deep: [u8; 3], depth: f32) -> [f32; 3] {
    let t = if depth.is_finite() { (depth / DEEP_AT).clamp(0.0, 1.0) } else { 0.0 };
    std::array::from_fn(|i| {
        let c = (shallow[i] as f32 + (deep[i] as f32 - shallow[i] as f32) * t) / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    })
}
