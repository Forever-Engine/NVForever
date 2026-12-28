//! Main world camera and water-reflection camera markers, shared between `nvf-render`
//! and `nvforever` (#9331).

use bevy::prelude::*;

/// Test aid: move the camera forward (horizontally) at this many units per second.
#[derive(Resource, Default)]
pub struct AutoFly(pub f32);

/// The main world camera, the player's view (docs/design/layer4-play.md §2, "The main
/// view"): put once on the camera `setup` spawns (`nvforever/src/main.rs`) and never moved,
/// with or without `--play` (`nvf_base::PlayerCamera` joins it on the same entity with `--play`).
/// Systems that mean "where the player looks from" find the camera by [`WorldCamera`], not as
/// the only `Camera3d`: menus and scopes spawn 3D cameras of their own [design: issue #1753].
#[derive(Component)]
pub struct FlyCam {
    pub yaw: f32,
    pub pitch: f32,
    /// World units per second.
    pub speed: f32,
}

/// Marks the water-reflection mirror camera (`nvforever::reflection`). Placed here so
/// [`WorldCamera`] stays disjoint from it without depending on `nvforever`.
#[derive(Component)]
pub struct ReflectionCamera;

/// Query filter for the main world camera (the player's view): the [`FlyCam`] camera, never
/// the water reflection's, a scope lens's or a menu view's `Camera3d` beside it. The
/// `Without<ReflectionCamera>` keeps queries that also write the reflection camera
/// disjoint from it (`reflection::update_reflection`) [design: issue #1753].
pub type WorldCamera = (With<Camera3d>, With<FlyCam>, Without<ReflectionCamera>);
