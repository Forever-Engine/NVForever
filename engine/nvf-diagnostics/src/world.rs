use bevy::prelude::*;
use std::f32::consts::FRAC_PI_2;

/// Game space → Bevy space.
pub fn game_to_bevy() -> Transform {
    Transform::from_rotation(Quat::from_rotation_x(-FRAC_PI_2))
}

/// Bevy-space position → game-space position.
pub fn bevy_to_game(p: Vec3) -> Vec3 {
    Vec3::new(p.x, -p.z, p.y)
}

/// The active world, including the host's current grid and winning load order.
pub trait WorldView: Resource<Mutability = bevy::ecs::component::Mutable> {
    fn load_order(&self) -> &'static fnv_esm::LoadOrder<'static>;
    fn index(&self) -> &fnv_world::WorldIndex;
    fn world_id(&self) -> u32;
    fn set_world(&mut self, id: u32);
    fn grid_cell(&self, grid: (i32, i32)) -> Option<&fnv_world::Cell>;
    fn validate_sky(&self, weather: &str, hour: f32, seed: u64) -> Result<(), String>;
}
