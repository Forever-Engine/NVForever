use bevy::prelude::*;

#[derive(Component)]
pub struct ReflectionCamera;

/// The main world camera, the player's view (docs/design/layer4-play.md §2, "The main
/// view"): put once on the camera `setup` spawns (main.rs) and never moved, with or without
/// `--play` (`nvf_play::PlayerCamera` joins it on the same entity with `--play`). Systems
/// that mean "where the player looks from" (streaming, level of detail, grass, water,
/// particles, actors' heads and feet) find the camera by [`WorldCamera`], not as the only
/// `Camera3d`: menus and scopes spawn 3D cameras of their own [design: issue #1753].
#[derive(Component)]
pub struct FlyCam {
    pub yaw: f32,
    pub pitch: f32,
    /// World units per second.
    pub speed: f32,
}

/// Query filter for the main world camera (the player's view): the [`FlyCam`] camera, never
/// the water reflection's, a scope lens's or a menu view's `Camera3d` beside it. The
/// `Without<ReflectionCamera>` keeps queries that also write the reflection camera
/// disjoint from it (`reflection::update_reflection`) [design: issue #1753].
pub type WorldCamera = (With<Camera3d>, With<FlyCam>, Without<ReflectionCamera>);
