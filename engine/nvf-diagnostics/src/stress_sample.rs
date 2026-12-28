use bevy::{ecs::system::SystemParam, prelude::*};
use nvf_play::{RefVisual,phys::PhysState};
use std::sync::Arc;
use nvf_assets::actor::PreparedSkeleton;
/// An actor's skeleton as spawned, until its parts are matched ([`LimbRig`]).
#[derive(Component, Clone)]
pub struct ActorRig {
    pub reference: u32,
    pub base: u32,
    /// The base its body comes from: a creature's Model/Animation source (a template's
    /// pick), else `base`. Its body part data goes with the skeleton
    /// (`CombatForms::body_parts_for`).
    pub body: u32,
    pub skeleton: String,
    pub skel: Arc<PreparedSkeleton>,
    /// The skeleton's node entities, in `skel` order.
    pub nodes: Vec<Entity>,
    /// A creature's base scale (CREA BNAM) drawn on top of the reference's scale
    /// (`actors.rs`); 1 for NPCs and the player. Its gore is thrown at this size too
    /// (`dismember.rs`, #1587).
    pub base_scale: f32,
}

/// (mean, 1 % low, worst) of frame times in milliseconds: the 1 % low is the mean of the
/// slowest hundredth of the frames (one frame at least). Zeros with no frames.
pub fn frame_stats(ms: &[f32]) -> (f32, f32, f32) {
    if ms.is_empty() {
        return (0.0, 0.0, 0.0);
    }
    let mean = ms.iter().sum::<f32>() / ms.len() as f32;
    let mut sorted = ms.to_vec();
    sorted.sort_by(|a, b| b.total_cmp(a));
    let n = (ms.len() / 100).max(1);
    let low = sorted[..n].iter().sum::<f32>() / n as f32;
    (mean, low, sorted[0])
}

/// What is loaded now: the physics world's cells, the placed references drawn (with a
/// model), the actors with a rig, every entity ([`LoadedCounts`]). `refs` leaves out the
/// full-detail ring's draw-only meshes (`nvf_play::DrawOnly`, full_detail.rs), counted
/// apart in `ring_refs`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Loaded {
    pub cells: usize,
    pub refs: usize,
    pub actors: usize,
    pub entities: usize,
    pub ring_refs: usize,
}

/// The counts a stress sample's `cells`, `refs drawn`, `actors` and `entities` are, read
/// also by the performance overlay's loaded row (`perf_overlay`). The queries only count
/// when [`LoadedCounts::read`] is called.
#[derive(SystemParam)]
pub struct LoadedCounts<'w, 's> {
    entities: Query<'w, 's, Entity>,
    refs: Query<'w, 's, (), (With<RefVisual>, Without<nvf_play::DrawOnly>)>,
    ring: Query<'w, 's, (), (With<RefVisual>, With<nvf_play::DrawOnly>)>,
    actors: Query<'w, 's, (), With<ActorRig>>,
    phys: Option<Res<'w, PhysState>>,
}

impl LoadedCounts<'_, '_> {
    pub fn read(&self) -> Loaded {
        Loaded {
            cells: self.phys.as_deref().map_or(0, |p| p.cells.len()),
            refs: self.refs.iter().count(),
            actors: self.actors.iter().count(),
            entities: self.entities.iter().count(),
            ring_refs: self.ring.iter().count(),
        }
    }
}
