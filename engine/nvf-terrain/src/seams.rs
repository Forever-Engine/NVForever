//! Shared world inputs and coordinate conversions. Opening plugins stays with the host.
use bevy::prelude::*;
use bevy::math::Affine3A;
use fnv_esm::{LoadOrder, Schema as EsmSchema};
use fnv_world::{WorldIndex, cell_of, imposter::ImposterRegions, placed::{Placement, placement}, transform::ref_rotation};
use std::{collections::HashMap, f32::consts::FRAC_PI_2};


#[derive(Resource)]
pub struct WorldData {
    /// Leaked (they live for the whole run) so `nvf-play` can share them.
    pub lo: &'static LoadOrder<'static>,
    pub schema: &'static EsmSchema,
    pub index: &'static WorldIndex,
    pub world: u32,
    /// The worldspace's persistent references by the grid square they stand in.
    pub persistent_by_grid: HashMap<(i32, i32), Vec<u32>>,
    /// Regions with imposter lists (imposters.rs).
    pub imposters: &'static ImposterRegions,
    /// Regions with weather lists (sky.rs `weather_region`).
    pub weather_regions: &'static [fnv_world::sky::RegionWeather],
    /// Plugins left out of the load order, one line each ([`open_plugins`]); logged once
    /// the log is up.
    pub dropped_plugins: Vec<String>,
}

impl WorldData {
    /// Draw worldspace `world` (FormID): index its persistent references by grid square.
    pub fn set_world(&mut self, world: u32) {
        self.world = world;
        self.persistent_by_grid.clear();
        let pc = self.index.worldspaces.get(&world).and_then(|w| w.persistent_cell).and_then(|c| self.index.cells.get(&c));
        for &r in pc.map_or(&[][..], |c| &c.refs) {
            if let Some(p) = self.index.placement(self.lo, self.schema, r) {
                self.persistent_by_grid.entry(cell_of(p.position[0], p.position[1])).or_default().push(r);
            }
        }
    }

    pub fn grid_cell(&self, g: (i32, i32)) -> Option<&fnv_world::Cell> {
        let w = self.index.worldspaces.get(&self.world)?;
        self.index.cells.get(w.grid.get(&g)?)
    }

    /// The LAND of grid square `g` and of the eight around it
    /// (`fnv_world::land_surface::LandIds`): a cell's texture layers are stitched to its
    /// side neighbours' ([`crate::terrain::NEIGHBOURS`]) and its smoothed surface reads
    /// their heights along its edges (#2149).
    pub fn land_ids(&self, g: (i32, i32)) -> fnv_world::land_surface::LandIds {
        fnv_world::land_surface::land_ids(g, |n| self.grid_cell(n).and_then(|c| c.land))
    }

    /// The landscape surface of grid square `g` as this run draws and collides it (smoothed
    /// or as stored, `nvf_play::smooth_terrain::spec`); `None` without landscape.
    pub fn land_surface(&self, g: (i32, i32)) -> Option<fnv_world::land_surface::Surface> {
        fnv_world::land_surface::load_surface(self.lo, self.schema, &self.land_ids(g), nvf_play::smooth_terrain::spec())
    }

    /// Whether a reference is enabled at the start of a game: not deleted, and its enable
    /// parent in the required state, or with no parent not initially disabled [documented:
    /// XESP; the parent chain is followed, cycles count as disabled]. Under a parent its
    /// own flag does not count, as `fnv_sim::World::is_enabled` has it (simulation.md §1).
    pub fn enabled(&self, p: &Placement, depth: usize) -> bool {
        enabled(self.lo, self.schema, p, depth)
    }
}

/// [`WorldData::enabled`] from the load order (for worker threads).
pub fn enabled(lo: &LoadOrder, schema: &EsmSchema, p: &Placement, depth: usize) -> bool {
    if p.deleted() {
        return false;
    }
    match p.enable_parent {
        None => !p.initially_disabled(),
        Some(_) if depth > 16 => false,
        Some((parent, opposite)) => match placement(lo, schema, parent) {
            Some(pp) => enabled(lo, schema, &pp, depth + 1) != opposite,
            None => !opposite && !p.initially_disabled(),
        },
    }
}

/// Marks the root that maps game space (Z up) to Bevy space (Y up).
#[derive(Component)]
pub struct WorldRoot;

/// Game space → Bevy space.
pub fn game_to_bevy() -> Transform {
    Transform::from_rotation(Quat::from_rotation_x(-FRAC_PI_2))
}

/// Bevy-space position → game-space position.
pub fn bevy_to_game(p: Vec3) -> Vec3 {
    Vec3::new(p.x, -p.z, p.y)
}

pub fn ref_affine(p: &Placement) -> Affine3A {
    let m = Mat3::from_cols_array(&ref_rotation(p.rotation)).transpose(); // row-major
    Affine3A::from_mat3_translation(m * p.scale, Vec3::from_array(p.position))
}

/// Whether a placed reference is drawn with its cell: not an imposter (drawn by the regions
/// the camera is in, imposters.rs) and not a primitive (a trigger volume, room bounds, a
/// portal: seen only in the editor, even where its activator was copied from one with a
/// model, level-design.md §4.1). Every drawing path asks this.
pub fn drawn_with_cell(p: &Placement) -> bool {
    !p.imposter && p.draws_base_model()
}
