//! Water surfaces: one plane per "has water" cell (world.rs) drawn with a material built
//! from the water type's WATR record (fnv_world::sky::water). Which record fields mean
//! what is documented (xEdit names); how the engine combines them is a hypothesis
//! (docs/spec-notes/world.md §6), checked against in-game screenshots:
//!
//! - Seen from above, the water body takes its colour by how far below the surface the
//!   opaque surface behind it lies (from the camera's depth prepass; the above fog's
//!   near and far planes are depths below the surface [documented: GECK wiki
//!   WaterType]), shallow to deep colour from the near to the far depth (-80 / 850 for
//!   Lake Mead's NVCleanWater), and its opacity by the length of the view ray inside the
//!   water over the same ramp, opaque beyond the far plane. Placed water (PWAT) only
//!   reaches the above fog's amount (the deep plane's transparency [documented: same
//!   page]); cell and distant water are not capped, as the cap left the lake bed showing
//!   far out in Lake Mead (NVCleanWater, amount 0.75) [design, until a far-out Lake Mead
//!   comparison is made]. So the bed shows at the waterline and fades out as it drops,
//!   and a pool shallower than the far depth keeps its shallow colour, opaque at a
//!   grazing look (the Ultra-Luxe fountain, #1787; before that the colour too followed
//!   the ray, which made small pools the deep colour). Compared with the original:
//!   fogging by the distance from the camera turned the water opaque right at the shore
//!   when seen from a few metres up; the opacity by the depth alone showed the
//!   fountain's floor (world.md §6).
//! - Reflective types reflect the world (reflection.rs: a mirrored camera's image of
//!   the scene above the water nearest the camera; the weather's sky gradient for water
//!   at other heights), others their reflection colour, weighted by
//!   `reflectivity × mix(1, Schlick fresnel, fresnel amount)`; the sun adds a highlight
//!   with the type's shininess as exponent.
//! - The noise texture holds three height layers, one per channel (R, G, B: fine to
//!   coarse) [observed: uncorrelated, tileable channels in WastelandWaterPotomac.dds];
//!   layer i scrolls with its wind direction and speed and is scaled by its amplitude.
//!
//! - Refraction: the water is drawn after the opaque pass with a copy of it (Bevy's view
//!   transmission texture) and composites itself over that copy, sampled with an offset
//!   along the wave normal's screen-space tilt, growing over the first 200 units of
//!   water [tuned by eye]; where the offset sample lands on something in front of the
//!   water, the unshifted one is used.
//! - Under water, the camera's fog becomes the water's (underwater.rs).
//!
//! - Ripples from rain and from things moving through the water (ripples.rs) add to
//!   the wave normal.
//!
//! - Shore fade: seen from above, the whole surface (reflection included) fades in over
//!   the type's depth falloff, from its start to its end in units of water the view ray
//!   crosses (`fnv_world::sky::Water::edge_falloff`), so the reflecting surface meets
//!   the land without a seam ("used for edges of the water, to blend it smoothly with
//!   the land" [documented: GECK wiki WaterType]; the units are a hypothesis).
//!
//! - A script's RemapWaterType (Fallout 3's; `fnv_game::Game::water_type`) draws one
//!   water type as another: [`WaterRemaps`] holds the game's remaps and
//!   [`water_material`] builds the remapped type's material. Water already drawn keeps
//!   its material until its cell is drawn again [design].
//!
//! - Placed water (PWAT) is drawn with its own water type; one whose PWAT does not set
//!   "Reflects" (bit 0) reflects nothing, only its water body shows
//!   (`fnv_world::sky::placeable_water_reflects`; the Ultra-Luxe fountain, #1780).
//!
//! Not done: the ANAM opacity (the GECK wiki names it without a meaning), distortion,
//! light radius and brightness.

use crate::world::WorldData;
use bevy::mesh::MeshVertexBufferLayoutRef;
use bevy::pbr::{MaterialPipeline, MaterialPipelineKey};
use bevy::prelude::*;
use bevy::render::render_resource::AsBindGroup;
use bevy::render::render_resource::RenderPipelineDescriptor;
use bevy::render::render_resource::SpecializedMeshPipelineError;
use bevy::render::storage::ShaderBuffer;
use bevy::shader::ShaderRef;
use bevy::tasks::Task;
use fnv_world::land::{load_land, LandParts, SIDE};
use fnv_world::sky::srgb_to_linear;
use fnv_world::sky::Water;
use fnv_world::CELL_SIZE;
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use nvf_shader_types::ShotRingUniform;
// Keep the newest crossings under automatic fire. The shader stops at the first empty slot.
use nvf_shader_types::MAX_SHOT_RINGS;

/// Height of the noise texture's full range in game units: the record's "noise normals
/// scale" [hypothesis] times this factor [tuned by eye against in-game screenshots].
const WAVE_HEIGHT_FACTOR: f32 = 2.0;

pub use nvf_shader_types::WaterParams;

#[derive(Asset, TypePath, AsBindGroup, Debug, Clone)]
pub struct WaterMaterial {
    #[uniform(0)]
    pub params: WaterParams,
    /// Original WATR layers and their CPU-baked river counterparts.
    pub wind_layers: [Vec4; 3],
    pub current_layers: [Vec4; 3],
    #[texture(1)]
    #[sampler(2)]
    pub noise: Option<Handle<Image>>,
    #[texture(3)]
    #[sampler(4)]
    pub reflection: Option<Handle<Image>>,
    /// R32Float ripple heights (not filterable: the shader interpolates).
    #[texture(5, sample_type = "float", filterable = false)]
    pub ripples: Option<Handle<Image>>,
    /// Shared visibility packet: an atomic fragment count followed by the probe
    /// generation, source frame and source time written by `crate::reflection`.
    /// It requires storage buffers in the fragment stage (not available in WebGL2).
    /// Omitted from the GPU bind group on Android so water keeps hardware TBDR Early-Z
    /// with zero fragment writable storage buffers (#7983).
    #[cfg_attr(not(target_os = "android"), storage(6, visibility(fragment)))]
    pub seen: Handle<ShaderBuffer>,
}

impl Material for WaterMaterial {
    fn fragment_shader() -> ShaderRef {
        "embedded://nvforever/water.wesl".into()
    }

    // Opaque, drawn after the opaque pass with a copy of it (the view transmission
    // texture), which the shader refracts and composites the water over.
    fn alpha_mode(&self) -> AlphaMode {
        AlphaMode::Opaque
    }

    fn reads_view_transmission_texture(&self) -> bool {
        true
    }

    fn enable_prepass() -> bool {
        false
    }

    fn enable_shadows() -> bool {
        false
    }

    fn specialize(
        _pipeline: &MaterialPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _layout: &MeshVertexBufferLayoutRef,
        _key: MaterialPipelineKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        // Visible from below as well.
        descriptor.primitive.cull_mode = None;
        // Not in the depth prepass: the ambient occlusion's texels under the water are the
        // bed's (and within the lighting's distance tolerance of shallow water), so it does
        // not read them (ssao_lighting.rs).
        nvf_assets::ambient_occlusion_opt_out(descriptor);
        if water_seen_buffer_enabled() {
            if let Some(fragment) = descriptor.fragment.as_mut() {
                fragment.shader_defs.push(WATER_SEEN_BUFFER_DEF.into());
            }
        }
        // The Physical lighting row's sum is not the display-value one the lamps' share of
        // the bed seen through the water is estimated in (water.wesl `lamps_through_water`).
        if nvf_assets::authored::physical_pbr() {
            if let Some(fragment) = descriptor.fragment.as_mut() {
                fragment.shader_defs.push(WATER_PHYSICAL_DEF.into());
            }
        }
        Ok(())
    }
}

/// Whether `WaterMaterial` binds and increments the fragment `water_seen` GPU visibility
/// counter SSBO (`NVF_WATER_SEEN_BUFFER`). Disabled on Android so water preserves hardware
/// TBDR Early-Z and executes without `OpKill` (#7983).
pub const fn water_seen_buffer_enabled() -> bool {
    !cfg!(target_os = "android")
}

/// Enables the fragment read-write `water_seen` visibility counter SSBO and software
/// depth-prepass early-discard path on Desktop. Disabled on Android so water preserves
/// hardware TBDR Early-Z and executes without `OpKill` (#7983).
pub const WATER_SEEN_BUFFER_DEF: &str = "NVF_WATER_SEEN_BUFFER";

/// The water fragment's def under the Physical lighting row: the lamps above the surface
/// keep their light on the bed seen through it (water.wesl `lamps_through_water`).
pub const WATER_PHYSICAL_DEF: &str = "NVF_WATER_PHYSICAL";

/// The water's shallow tint on what is seen through it: the length of path over which it
/// comes in, and the share of brightness it keeps at most [design, by eye] (water.wesl
/// `SHALLOW_TINT_LENGTH`, `SHALLOW_TINT_FLOOR`).
#[cfg_attr(not(test), allow(dead_code))]
pub const SHALLOW_TINT_LENGTH: f32 = 90.0;
#[cfg_attr(not(test), allow(dead_code))]
pub const SHALLOW_TINT_FLOOR: f32 = 0.62;

/// Water SSR fade & fog-deficit constants (`water.wesl` `SSR_*`, #8590 slice 2) [design].
#[cfg_attr(not(test), allow(dead_code))]
pub const SSR_EDGE_FADE: f32 = 0.1;
#[cfg_attr(not(test), allow(dead_code))]
pub const SSR_BACK_FADE_START: f32 = 0.35;
#[cfg_attr(not(test), allow(dead_code))]
pub const SSR_BACK_FADE_END: f32 = 0.85;
#[cfg_attr(not(test), allow(dead_code))]
pub const SSR_FOG_DEFICIT_EPS: f32 = 1.0;

/// The part under the surface (at `surface_y`) of a lamp's straight path down to a
/// receiver, Bevy space (y up); 0 for a receiver not under the surface or a lamp not above
/// it (CPU mirror of water.wesl `lamp_path_in_water`, #4829).
#[cfg_attr(not(test), allow(dead_code))]
pub fn lamp_path_in_water(receiver: Vec3, surface_y: f32, lamp: Vec3) -> f32 {
    let depth = surface_y - receiver.y;
    let to_lamp = lamp - receiver;
    if depth <= 0.0 || to_lamp.y <= depth {
        return 0.0;
    }
    depth * to_lamp.length() / to_lamp.y
}

/// The water a lamp's light crosses (#4829): `fog` the above fog's near, far and amount,
/// `cell` whether it is cell water (its opacity ramp gathers, and it tints), `placed`
/// whether placed water (opacity capped at the amount), `hue` the shallow colour over its
/// largest channel.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone, Copy, Debug)]
pub struct LampWater {
    pub near: f32,
    pub far: f32,
    pub amount: f32,
    pub cell: bool,
    pub placed: bool,
    pub hue: Vec3,
}

/// What the water lets through over `length` of path to a receiver `depth` under the
/// surface: the opacity the view ray takes over the same length, and for cell water the
/// shallow tint (CPU mirror of water.wesl `water_transmission`).
#[cfg_attr(not(test), allow(dead_code))]
pub fn lamp_transmission(w: &LampWater, length: f32, depth: f32) -> Vec3 {
    let ray01 = ((length - w.near) / (w.far - w.near).max(1.0)).clamp(0.0, 1.0);
    let mut opacity = ray01;
    let mut tint = Vec3::ONE;
    if w.cell && w.far > w.near.max(0.0) {
        let x = ((depth - w.near.max(0.0)) / (w.far - w.near.max(0.0))).clamp(0.0, 1.0);
        let column = x * x * (3.0 - 2.0 * x);
        opacity += (1.0 - ray01) * ray01 * column;
        opacity = 1.0 - (1.0 - opacity) * (1.0 - ray01);
        tint = (w.hue * SHALLOW_TINT_FLOOR).lerp(Vec3::ONE, (-length.max(0.0) / SHALLOW_TINT_LENGTH).exp());
    }
    if w.placed {
        opacity *= w.amount.clamp(0.0, 1.0);
    }
    (1.0 - opacity) * tint
}

/// The factor on the light of a receiver seen through the water (#4829): `sum` the
/// display-value lighting sum there (ambient, suns and lamps), `lost` what the lamps above
/// the surface lose in the water on the way down. The display value goes by
/// `(sum - lost) / sum`; the copy's light by that to the 2.2 (CPU mirror of the end of
/// water.wesl `lamps_through_water`).
#[cfg_attr(not(test), allow(dead_code))]
pub fn lamps_kept(sum: Vec3, lost: Vec3) -> Vec3 {
    if lost.cmple(Vec3::ZERO).all() {
        return Vec3::ONE;
    }
    ((sum - lost) / sum.max(Vec3::splat(1e-4))).clamp(Vec3::ZERO, Vec3::ONE).powf(2.2)
}
const SHOT_RING_LIFETIME: f64 = 1.2;
pub const BLAST_RING_LIFETIME: f64 = 3.4;
pub const BLAST_RING: u32 = 2;

/// Horizontal spread and strength of the surface wave [design].
/// A deeper blast spreads and weakens as it reaches the surface. An airburst
/// loses coupling as its height above the water grows.
pub fn blast_surface_scale(blast: nvf_play::combat::SurfaceBlast) -> Vec2 {
    // A conventional frag's 900-unit EXPL radius and a missile's 1000 both
    // stay in the scaling range (docs/spec-notes/explosion-effects.md).
    let size = (blast.radius.max(0.0) / 600.0).sqrt().clamp(0.55, 1.8);
    let depth = (blast.depth / blast.reach.max(1.0)).clamp(-1.0, 1.0);
    let width = size * (1.0 + 0.15 * depth.max(0.0));
    let height = size * (1.0 - 0.56 * depth.max(0.0) - 0.75 * (-depth).max(0.0));
    Vec2::new(width, height)
}

#[derive(Default)]
pub struct ShotRings {
    // Ordered by birth; the first value is its expiry on the unwrapped clock.
    pub live: VecDeque<(f64, ShotRingUniform)>,
    pub space: Option<(u32, Option<u32>)>,
}

impl ShotRings {
    pub fn push(&mut self, entry: nvf_play::combat::ShotWaterEntry, now: f64, shader_time: f32) {
        use nvf_play::combat::WaterImpact;
        let (kind, lifetime, travel, blast_scale) = match entry.kind {
            WaterImpact::Blast(blast) => {
                let axis = Vec2::from_angle((entry.point[0] * 0.013 + entry.point[1] * 0.027 + shader_time).rem_euclid(std::f32::consts::TAU));
                (BLAST_RING, BLAST_RING_LIFETIME, axis, blast_surface_scale(blast))
            }
            WaterImpact::HeavyEntry => (1, SHOT_RING_LIFETIME, Vec3::from_array(entry.direction).truncate(), Vec2::ZERO),
            WaterImpact::Bullet => (0, SHOT_RING_LIFETIME, Vec3::from_array(entry.direction).truncate(), Vec2::ZERO),
        };
        if self.live.len() == MAX_SHOT_RINGS {
            // A burst of pistol fire must not cut off a grenade's receding wave.
            if let Some(index) = self.live.iter().position(|(_, ring)| ring.kind != BLAST_RING) {
                self.live.remove(index);
            } else if kind == BLAST_RING {
                self.live.pop_front();
            } else {
                return;
            }
        }
        self.live.push_back((now + lifetime, ShotRingUniform {
            point_time: Vec3::from_array(entry.point).extend(shader_time + 1.0),
            travel,
            receiver: entry.receiver,
            kind,
            blast_scale,
        }));
    }

    pub fn expire(&mut self, now: f64) {
        self.live.retain(|(expires, _)| *expires > now);
    }
}

/// The game's RemapWaterType remaps (old water type → new), copied each frame they change.
#[derive(Resource, Default, PartialEq)]
pub struct WaterRemaps(pub HashMap<u32, u32>);

impl WaterRemaps {
    pub fn resolve(&self, wid: u32) -> u32 {
        self.0.get(&wid).copied().unwrap_or(wid)
    }
}

pub fn sync_remaps(script: Option<Res<nvf_play::script::ScriptState>>, mut remaps: ResMut<WaterRemaps>) {
    let Some(g) = script.as_deref().and_then(|s| s.rt.as_ref()).map(|rt| &rt.game) else { return };
    let now = WaterRemaps(g.forms.water_remaps.iter().map(|(a, b)| (a.0, b.0)).collect());
    if *remaps != now {
        info!("water: {} water type(s) remapped (RemapWaterType)", now.0.len());
        *remaps = now;
    }
}

/// Water planes beyond the loaded cells, over the cells of the distant terrain chunks
/// chosen now ([`LodState::chosen_chunks`]), so the water ends where the terrain does:
/// one per cell whose water surface lies above the lowest point of its landscape (or that
/// has no landscape). Not for a cell or worldspace flagged No LOD Water. Without them a
/// lake ends at the loaded cells and its LOD bed shows.
#[derive(Resource, Default)]
pub struct DistantWater {
    /// Per cell: its visible water surface (height, water type), or `None`, as a loaded
    /// cell draws it ([`DistantWater::near_surface`], No LOD Water included);
    /// [`DistantWater::surface`] is the distant-water rule on top of it.
    pub surfaces: HashMap<(i32, i32), Option<(f32, u32)>>,
    /// Per cell with a visible surface: the part of it where the water stands above the
    /// land, `[x0, y0, x1, y1]` in game units ([`DistantWater::wet_area`]).
    pub wet: HashMap<(i32, i32), [f32; 4]>,
    pub planes: HashMap<(i32, i32), Entity>,
    /// [design, #10848] Monotonic revision bumped whenever `planes` changes or `clear` runs,
    /// so reflection cell-visibility caches know when to rebuild.
    pub planes_rev: u64,
    /// The worldspace's cells that can have distant water ([`water_candidates`]), found
    /// once per worldspace (its FormID).
    pub candidates: Option<(u32, BTreeSet<(i32, i32)>)>,
    /// The candidates under the chosen terrain chunks, loaded or not.
    pub want: Vec<(i32, i32)>,
    /// Fast membership mirror of `want` for validating async surface read completions.
    pub want_set: HashSet<(i32, i32)>,
    /// Worldspace, LOD choice ([`LodState::choice`]) and whether distant water is on, that
    /// `want` was found for.
    pub want_for: Option<WantKey>,
    /// `want_for` the planes were placed for.
    pub built_for: Option<WantKey>,
    /// Cells of `want` skipped by the read budget ([`SURFACE_READS_PER_FRAME`]), in `want`'s
    /// order: popped in O(reads_a_frame) while neither the choice nor the loaded cells change
    /// (#3879, #5248).
    pub unread: VecDeque<(i32, i32)>,
    /// Background `load_land` batches queued on `AsyncComputeTaskPool` (#5248).
    pub pending_reads: Vec<Task<SurfaceReadBatch>>,
    /// Cells currently being read by a task in `pending_reads`.
    pub in_flight: HashSet<(i32, i32)>,
    /// Cells whose async `load_land` finished and still need a distant-plane pass.
    pub ready: Vec<(i32, i32)>,
    /// When true, bypass `AsyncComputeTaskPool` and perform budgeted synchronous reads
    /// (for deterministic unit tests regardless of process-global task pool state).
    #[cfg_attr(not(test), allow(dead_code))]
    pub sync_reads_only: bool,
    /// The loaded cells the planes were placed for, sorted ([`loaded_changed`]), and a
    /// buffer for this frame's.
    pub loaded_seen: Vec<(i32, i32)>,
    pub loaded_now: Vec<(i32, i32)>,
}

pub type WantKey = (u32, u64, bool);
pub type SurfaceReadBatch = (u32, Vec<((i32, i32), Option<(f32, u32, [f32; 4])>)>);

impl DistantWater {
    /// Whether [`DistantWater::near_surface`] of cell `g` is already known (no landscape
    /// read).
    pub fn surface_known(&self, g: (i32, i32)) -> bool {
        self.surfaces.contains_key(&g)
    }

    /// The visible water surface of cell `g` (height, water type) as distant water draws
    /// it, computed on first use: [`DistantWater::near_surface`], none for a cell or
    /// worldspace flagged No LOD Water ([`lod_water`]).
    pub fn surface(&mut self, world: &WorldData, g: (i32, i32)) -> Option<(f32, u32)> {
        let ws = world.index.worldspaces.get(&world.world)?;
        lod_water(world.grid_cell(g)?, ws)?;
        self.near_surface(world, g)
    }

    /// The visible water surface of cell `g` (height, water type) as a loaded cell draws
    /// it, computed on first use: [`near_water_surface`] where some of the cell's
    /// landscape lies under it (planes buried under the land do not count), No LOD Water
    /// cells and worldspaces included, which have no distant water but draw their near
    /// plane all the same [design, review 2026-11-30: rain and wading ripples, reflections
    /// there]. In the masters that is seven Zion Canyon cells, whose 5000 default stands
    /// over a dip of their land; no cell of a world flagged No LOD Water has its water
    /// above its land [observed, 2026-11-30: a read of the masters' CELL and LAND records].
    pub fn record_surface(&mut self, g: (i32, i32), v: Option<(f32, u32, [f32; 4])>) -> Option<(f32, u32)> {
        if let Some((_, _, wet)) = v {
            self.wet.insert(g, wet);
        }
        let s = v.map(|(h, w, _)| (h, w));
        self.surfaces.insert(g, s);
        s
    }

    pub fn near_surface(&mut self, world: &WorldData, g: (i32, i32)) -> Option<(f32, u32)> {
        if let Some(s) = self.surfaces.get(&g) {
            return *s;
        }
        let v = visible_surface(world, g);
        self.record_surface(g, v)
    }

    /// The part of cell `g` where its visible water stands above the land, `[x0, y0, x1,
    /// y1]` in game units: the box round the landscape's vertices under the surface,
    /// widened by one vertex step (the shore lies between a vertex under it and one
    /// above), or the whole cell without a landscape. `None` without a visible surface
    /// ([`DistantWater::near_surface`], so No LOD Water cells have one).
    pub fn wet_area(&mut self, world: &WorldData, g: (i32, i32)) -> Option<[f32; 4]> {
        self.near_surface(world, g)?;
        self.wet.get(&g).copied()
    }

    /// The cells that have a distant water plane now.
    pub fn plane_cells(&self) -> impl Iterator<Item = (i32, i32)> + '_ {
        self.planes.keys().copied()
    }

    /// Monotonic revision bumped whenever distant water planes change or the cache clears.
    pub fn planes_rev(&self) -> u64 {
        self.planes_rev
    }

    /// Forget every surface and remove every plane (the worldspace changed).
    pub fn clear(&mut self, commands: &mut Commands) {
        if !self.planes.is_empty() || !self.surfaces.is_empty() {
            self.planes_rev = self.planes_rev.wrapping_add(1);
        }
        // `try_despawn`: a plane is a child of the `WorldRoot`, which may be gone first.
        for (_, e) in self.planes.drain() {
            commands.entity(e).try_despawn();
        }
        self.surfaces.clear();
        self.wet.clear();
        self.candidates = None;
        self.want.clear();
        self.want_set.clear();
        self.unread.clear();
        self.pending_reads.clear();
        self.in_flight.clear();
        self.ready.clear();
        self.want_for = None;
        self.built_for = None;
        self.loaded_seen.clear();
        self.loaded_now.clear();
    }

    /// The drawn worldspace's [`water_candidates`], found on first use.
    pub fn candidates(&mut self, world: &WorldData) -> &BTreeSet<(i32, i32)> {
        if self.candidates.as_ref().is_none_or(|(w, _)| *w != world.world) {
            let set = world.index.worldspaces.get(&world.world).map_or_else(BTreeSet::new, |ws| water_candidates(ws, &world.index.cells));
            self.candidates = Some((world.world, set));
        }
        &self.candidates.as_ref().expect("set above").1
    }
}

/// Cell `c`'s water surface (height, water type) as distant water would draw it in
/// worldspace `ws`, before the landscape is looked at. "No LOD Water" on the cell (CELL
/// DATA bit 3) or the worldspace (WRLD DATA bit 4): no distant water for it [documented:
/// xEdit flag names]. Zion Canyon sets it on its cells (7 of them had a plane at the 5000
/// default over a dip), and five worldspaces (Big MT, the Higgs Village and Lucky 38
/// worlds among them) on the whole world [observed].
pub fn lod_water(c: &fnv_world::Cell, ws: &fnv_world::Worldspace) -> Option<(f32, u32)> {
    if c.no_lod_water() || ws.data_flags & 0x10 != 0 {
        return None;
    }
    near_water_surface(c, ws)
}

/// Cell `c`'s own water plane in worldspace `ws` (height, water type), as a loaded cell
/// draws it (`world::spawn_water`) and the physics swims in it: the "has water" flag,
/// the cell's surface ([`fnv_world::Cell::water_surface`], XCLW else the worldspace's
/// default), its XCWT else the worldspace's NAM2. Unlike [`lod_water`] it keeps the cells
/// and worldspaces flagged No LOD Water, whose near planes are drawn all the same (Zion
/// Canyon's cells). No landscape is read ([`DistantWater::near_surface`] adds that): for
/// the camera's own cell, where whatever stands below the land is hidden by it [design].
/// The water type is
/// before `WaterRemaps` ([`WaterRemaps::resolve`]).
pub fn near_water_surface(c: &fnv_world::Cell, ws: &fnv_world::Worldspace) -> Option<(f32, u32)> {
    Some((c.water_surface(ws.default_water_height)?, c.water_type.or(ws.water)?))
}

/// The grid cells of worldspace `ws` that can have a distant water plane ([`lod_water`]
/// gives them a surface); whether the water stands above the land is found later, only
/// for the cells under the chosen terrain chunks ([`DistantWater::surface`]).
pub fn water_candidates(ws: &fnv_world::Worldspace, cells: &HashMap<u32, fnv_world::Cell>) -> BTreeSet<(i32, i32)> {
    ws.grid.iter().filter(|(_, id)| cells.get(id).is_some_and(|c| lod_water(c, ws).is_some())).map(|(&g, _)| g).collect()
}

/// The cells of `candidates` under the terrain chunks `chunks` (a level-`l` chunk at
/// `(x, y)` covers cells `x..x + l` by `y..y + l`). The chunks do not overlap
/// ([`crate::lod::select_chunks`]), so no cell comes twice; one range of the set per chunk
/// column, so cells without water cost nothing.
pub fn cells_under(chunks: &[crate::lod::Chunk], candidates: &BTreeSet<(i32, i32)>) -> Vec<(i32, i32)> {
    let mut out = Vec::new();
    for &(l, x, y) in chunks {
        for cx in x..x + l {
            out.extend(candidates.range((cx, y)..(cx, y + l)).copied());
        }
    }
    out
}

/// Whether the loaded cells differ from `seen` (the set the planes were last placed for,
/// sorted): `now` is refilled from `loaded` and sorted; when they differ it becomes `seen`.
/// An exact comparison, so a cell unloading in the same frame another finishes loading is
/// seen too (the count alone stays the same) [design, #3055 review]; at most the loaded
/// grid's 25 to 81 cells, in buffers kept between frames.
pub fn loaded_changed(seen: &mut Vec<(i32, i32)>, now: &mut Vec<(i32, i32)>, loaded: impl Iterator<Item = (i32, i32)>) -> bool {
    now.clear();
    now.extend(loaded);
    now.sort_unstable();
    if now == seen {
        return false;
    }
    std::mem::swap(seen, now);
    true
}

/// Cell `g`'s [`near_water_surface`] where some of its landscape lies under it, with its
/// wet part ([`DistantWater::wet_area`]).
fn visible_surface(world: &WorldData, g: (i32, i32)) -> Option<(f32, u32, [f32; 4])> {
    let c = world.grid_cell(g)?;
    let ws = world.index.worldspaces.get(&world.world)?;
    let (height, wid) = near_water_surface(c, ws)?;
    visible_surface_for(world.lo, world.schema, g, height, wid, c.land)
}

pub fn visible_surface_for(
    lo: &fnv_esm::LoadOrder<'_>,
    schema: &fnv_esm::Schema,
    g: (i32, i32),
    height: f32,
    wid: u32,
    land: Option<u32>,
) -> Option<(f32, u32, [f32; 4])> {
    let (x0, y0) = (g.0 as f32 * CELL_SIZE, g.1 as f32 * CELL_SIZE);
    let mut wet = [x0, y0, x0 + CELL_SIZE, y0 + CELL_SIZE];
    if let Some(land) = land {
        let heights = load_land(lo, schema, land, LandParts::HEIGHTS)?.heights?;
        // A smoothed landscape (#2149) can dip up to its bound below the stored vertices, so a
        // vertex that close above the water may have wet ground beside it [design, #2149].
        let slack = nvf_play::smooth_terrain::spec().bound();
        let [i0, j0, i1, j1] = wet_vertices(&heights, height + slack)?;
        let step = CELL_SIZE / (SIDE - 1) as f32;
        wet = [x0 + i0 as f32 * step, y0 + j0 as f32 * step, x0 + i1 as f32 * step, y0 + j1 as f32 * step];
    }
    Some((height, wid, wet))
}

/// The box `[col0, row0, col1, row1]` round the vertices of a `SIDE` × `SIDE` height grid
/// (row-major, rows south to north) that lie under `surface`, one vertex wider on every
/// side and kept inside the grid; `None` when none lies under it.
pub fn wet_vertices(heights: &[f32], surface: f32) -> Option<[usize; 4]> {
    let mut b: Option<[usize; 4]> = None;
    for (k, &h) in heights.iter().enumerate() {
        if h >= surface {
            continue;
        }
        let (col, row) = (k % SIDE, k / SIDE);
        b = Some(match b {
            None => [col, row, col, row],
            Some([c0, r0, c1, r1]) => [c0.min(col), r0.min(row), c1.max(col), r1.max(row)],
        });
    }
    b.map(|[c0, r0, c1, r1]| [c0.saturating_sub(1), r0.saturating_sub(1), (c1 + 1).min(SIDE - 1), (r1 + 1).min(SIDE - 1)])
}

/// The distant water's landscape reads in one frame ([`distant_water`]).
pub const SURFACE_READS_PER_FRAME: usize = 12;
/// Maximum concurrent background `load_land` batches queued on `AsyncComputeTaskPool`
/// (kept small so cell streaming and terrain LOD workers are not starved).
pub const MAX_PENDING_READ_BATCHES: usize = 2;

pub fn linear(c: [u8; 3]) -> Vec3 {
    Vec3::from_array(c.map(srgb_to_linear))
}

/// Shader parameters for a water type (sky colours are filled in by [`update_water_sky`]).
pub fn water_params(w: &Water) -> WaterParams {
    let layer = |l: &fnv_world::sky::NoiseLayer| {
        // Layer UV scale in game units per texture repeat; 0 (as in the masters) falls
        // back to the record's noise normals UV scale [hypothesis].
        let scale = if l.uv_scale > 0.0 { l.uv_scale } else { w.noise_normals_uv_scale.max(1.0) };
        // Wind direction in compass degrees, 0 = north (+y) [hypothesis]; speed in texture
        // repeats per second [hypothesis].
        let (sin, cos) = l.wind_direction.to_radians().sin_cos();
        Vec4::new(sin * l.wind_speed, cos * l.wind_speed, 1.0 / scale, l.amplitude)
    };
    WaterParams {
        shallow: linear(w.shallow).extend(1.0),
        deep: linear(w.deep).extend(1.0),
        reflection: linear(w.reflection).extend(if w.reflective { 1.0 } else { 0.0 }),
        sky_upper: Vec4::ONE,
        sky_horizon: Vec4::ONE,
        above_fog: Vec3::from_array(w.above_fog).extend(0.0),
        under_fog: Vec3::from_array(w.under_fog).extend(0.0),
        surface: Vec4::new(w.reflectivity, w.fresnel, w.shininess, w.noise_normals_scale * WAVE_HEIGHT_FACTOR),
        layers: [layer(&w.noise_layers[0]), layer(&w.noise_layers[1]), layer(&w.noise_layers[2])],
        reflection_plane: Vec4::ZERO,
        ripple: Vec4::ZERO,
        edge: w.edge_falloff().map_or(Vec4::ZERO, |(a, b)| Vec4::new(a, b, 1.0, 0.0)),
        seen_plane: Vec4::ZERO,
        water_sun: Vec4::ZERO,
        reflection_clip_from_world: Mat4::IDENTITY,
        shot_rings: [ShotRingUniform::default(); MAX_SHOT_RINGS],
    }
}

/// The share of the current each noise layer travels at [design, by eye].
pub const LAYER_PACE: [f32; 3] = [1.0, 0.75, 1.3];

/// Bake advection once per material [design]. UVs add velocity over time, so
/// moving a crest downstream requires subtracting the physical current. Bound
/// each layer's wind to 40% of its current in UV units; opposing wind therefore
/// cannot reverse any layer. Scale and amplitude remain exactly as authored.
pub fn current_layers(wind_layers: [Vec4; 3], current: Vec2) -> [Vec4; 3] {
    let speed = current.length();
    if speed == 0.0 {
        return wind_layers;
    }
    let mut i = 0;
    wind_layers.map(|layer| {
        // Each layer rides the current at its own pace, so the surface changes shape
        // as it travels instead of sliding past as one rigid sheet.
        let current = current * LAYER_PACE[i];
        i += 1;
        let speed = current.length();
        let wind = layer.xy();
        let share = (0.4 * speed * layer.z / wind.length().max(1e-6)).min(1.0);
        let velocity = wind * share - current * layer.z;
        Vec4::new(velocity.x, velocity.y, layer.z, layer.w)
    })
}

pub fn cell_water_center((x, y): (i32, i32), height: f32) -> Vec3 {
    Vec3::new((x as f32 + 0.5) * CELL_SIZE, (y as f32 + 0.5) * CELL_SIZE, height)
}

/// How far the caustics' sun must move (direction components, daylight) before the water
/// materials are written again: an explorer's running clock moved it every frame, and
/// each write prepares every water material anew.
pub const SUN_STEP: f32 = 2.0e-3;
