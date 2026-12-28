//! Distant lights at night (`distant-lights`, docs/design/graphics-enhanced.md §3.22,
//! #3013): an enhanced-look switch of NVForever's own, off by default and in both presets,
//! never a parity item. Nothing here is a fact about the original game; every number is an
//! engineering choice, judged by eye [design].
//!
//! Placed lights are spawned only with their cell (world.rs, lights.rs), so beyond the
//! loaded grid no lamp exists and a town at night is a dark shape until its cells load.
//! With the switch on, the LIGH references of the exterior cells within [`REACH_CELLS`] of
//! the camera's cell are drawn as small additive glows: sprites only, no light entity, no
//! shadow, no game state.
//!
//! - **Source.** The cells in reach not read yet are listed on a worker thread (the read
//!   pool, as world.rs reads cells ahead), [`CELLS_PER_JOB`] at a time, from the same references
//!   world.rs spawns a loaded cell from ([`cell_refs`]: the cell's own and the persistent
//!   ones standing in it): those whose base is a LIGH, not deleted, neither negative nor off
//!   by default, with a radius and a colour (the record's DATA, `fnv_world::lighting`; the
//!   flags as the GECK wiki "GetLightFlag" lists them [documented]). Lights disabled at the
//!   start are kept with that state. Kept per cell, and listed again when a script's
//!   SetInternalMarker changes the markers ([`DistantLights::relist_for_markers`]). Whether a light shows is the
//!   simulation's present state (`SimState::present`; without a simulation, the state at
//!   the start), checked within [`CHECKS_PER_FRAME`] units a frame (a hard bound, resumed
//!   inside a cell), a pass every [`RECHECK_SECS`]; a cell whose set of present lights
//!   changed is merged again.
//! - **The scan.** One job at a time on the worker (cells, then the models they ask for,
//!   [`MODELS_PER_JOB`] at a time, at most [`MODELS_PER_SCAN`] per camera cell), checking a
//!   shared epoch between cells and between models: switching off, another worldspace,
//!   going indoors or daylight move it on, so a running job stops at its next check and its
//!   unread models go back to the queue; no job starts while a stopped one still runs.
//!   Models are asked for on the main thread only, each once ([`GlowModels`]).
//! - **Glow statics.** Statics, moveable statics, activators and static collections
//!   (STAT, MSTT, ACTI, SCOL) whose model glows by its shapes' properties
//!   (`nvf_assets::model_glow`: added glow cards and beams, unlit shapes emitting over
//!   white, lit shapes self-lit at full emission; read once per model and kept,
//!   [`GlowModels`]) are sources too ([`static_source`]): at the glowing shapes' centre (a
//!   lamp post's bulb), of their colour, their radius × [`GLOW_RADIUS_SCALE`] standing in
//!   for a light's radius. They go through the same present state, merge, cap, night share,
//!   fog and hand-over.
//! - **Hand-over.** No glow for a cell inside the loaded grid ([`cell_share`]): its own
//!   lights draw, or will once it is loaded. A cell outside it that is still drawn (fading
//!   out) gives its glows 1 − its fade level (`Streamer::cell_level`, fade.rs). Model-glow
//!   sources drawn by the full-detail scenery ring (STAT, MSTT, SCOL and flagged ACTI,
//!   `full_detail.rs`) also hand over by 1 − the ring cell's fade level ([`ring_cell_share`],
//!   #5036), while placed LIGH sources and unflagged activators stay until the cell loads.
//! - **Budget.** Lights of a cell within [`MERGE_DISTANCE`] of each other are one glow
//!   (a bucket grid, [`merge`]); of all glows the [`CAP`] with the most light for their
//!   distance are drawn ([`select`], a partial selection, not a full sort).
//! - **Drawing.** One mesh for all glows (distant_lights.wesl): camera-facing cards, sized
//!   from the light's radius ([`half_size`]) and never under [`MIN_PIXELS`] output pixels
//!   (nor one render pixel) in half size, faded over the reach's last [`FADE_CELLS`] cells
//!   ([`reach_fade`]) and by the view's fog. Colours are display values (the record's
//!   bytes / 255), peaking at [`PEAK`], added to the frame in display values as the NIF
//!   materials' additive shapes are (nvf_assets `add_display`).
//! - **Physical lighting.** Under Physical lighting (`nvf_assets::authored::physical_pbr`,
//!   fixed at the start) the reach, cap, peak and listing budget are [`Limits::PHYSICAL`] in
//!   place of the constants above ([`Limits::active`]), and the shader adds the glows as
//!   linear radiance to the HDR frame (distant_lights.wesl, `NVF_PHYSICAL_PBR`) [design].
//! - **Daylight.** The world view's exposure only ever brightens (eye_adapt.rs), so an
//!   additive dot would show on a sunlit hillside; the glows are scaled by the sun's
//!   elevation instead ([`night_share`]) [design: a fitted choice, not the original's]. While
//!   the share is 0 nothing is listed, checked or built, and the mesh is hidden.
//!
//! Log: `distant lights: on (reach 12 cells, cap 400)` (Physical lighting: `reach 24 cells,
//! cap 1400`) when the switch turns on, `distant
//! lights: off` when it is turned off again, and at the exit `distant lights summary: …`
//! ([`Stats::summary`]) if it was ever on. Nothing with the switch off.

use crate::world::WorldData;
use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, MeshVertexBufferLayoutRef, PrimitiveTopology};
use bevy::pbr::{MaterialPipeline, MaterialPipelineKey};
use bevy::prelude::*;
use bevy::render::render_resource::{AsBindGroup, RenderPipelineDescriptor, ShaderType, SpecializedMeshPipelineError};
use bevy::shader::ShaderRef;
use fnv_world::lighting::LightData;
use nvf_assets::model_glow::ModelGlow;
use fnv_world::CELL_SIZE;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::Arc;

pub type Grid = (i32, i32);

/// Cells around the camera's whose lights are drawn (closest point within this many cells)
/// [design, #3013].
pub const REACH_CELLS: i32 = 12;
/// Glows drawn at most [design: "a few hundred", #3013].
pub const CAP: usize = 400;
/// Lights of one cell closer than this (game units) are drawn as one glow [design].
pub const MERGE_DISTANCE: f32 = 192.0;
/// A glow's half size per unit of the light's radius, and its bounds (game units) [design].
pub const SIZE_PER_RADIUS: f32 = 0.5;
pub const MIN_HALF: f32 = 24.0;
pub const MAX_HALF: f32 = 320.0;
/// The smallest half size on screen, in output pixels: a far light stays a few pixels wide
/// [design: fitted by pictures, 2026-11-18; at 1 the glows of a town 10 cells off could not
/// be told from stars].
pub const MIN_PIXELS: f32 = 2.0;
/// The smallest half size in render pixels, under an upscaler whose render size is below the
/// output's: a card under a render pixel would flicker between samples [design].
pub const MIN_RENDER_PIXELS: f32 = 1.0;
/// The least light per pixel a card widened to the pixel floor keeps in display mode
/// (its own area over the area drawn, held to this) [design: 0.85 since the glows are added
/// in display values, review round 2: a floored glow's centre pixel at about 0.5 display
/// before fog].
pub const FAR_FLOOR: f32 = 0.85;
/// The least light per pixel a widened card keeps under Physical lighting, allowing distant
/// minor lamps to dim naturally while bright landmarks still punch into HDR bloom [design].
pub const PHYSICAL_FAR_FLOOR: f32 = 0.42;
/// Gentle upward lift (game units) applied to placed `LIGH` glows under Physical lighting so
/// coarse distant terrain LOD does not bury campfires and ground lanterns; Display-value
/// lighting draws them at the light [design].
pub const LOW_LIGHT_LIFT: f32 = 18.0;
/// Maximum dusk onset shift (degrees of sun elevation) under full overcast in Physical mode
/// so towns light up earlier beneath storm/overcast skies [design].
pub const OVERCAST_DUSK_BIAS: f32 = 5.0;
/// The reach's last cells, over which the glows fade out [design].
pub const FADE_CELLS: f32 = 2.0;
/// The brightest a glow's core is, as a share of its colour (display values; the sum with
/// the frame behind is held as the NIF additive shapes' is) [design: 1.0 since the glows
/// are added in display values, where 0.8 left a few-pixel glow's centre near 0.5; still to
/// fit by picture].
pub const PEAK: f32 = 1.0;
/// A shaft's light per pixel against the area-matched share of its round glow
/// ([`shaft_factor`]) [design: 1, the same light as its dot; to fit by picture].
pub const SHAFT_BRIGHTNESS: f32 = 1.5;
/// The most a shaft's light per pixel is raised to keep its total light (a very thin shaft
/// would otherwise turn into a white bar) [design].
pub const MAX_SHAFT_GAIN: f32 = 4.0;
/// A directed shaft's soft start at its source end, as a share of its length (the lamp at
/// the source is a round core of its own) [design].
pub const SOURCE_RAMP: f32 = 0.08;
/// The round core at a directed shaft's source end (the lamp): its strength, and its light
/// radius per unit of the shaft's width there [design].
pub const SOURCE_CORE: f32 = 0.6;
/// A placed light's halo: its share of the centre's brightness, the rest a small bright core
/// [design: to fit by picture].
pub const HALO_SHARE: f32 = 0.35;
/// The most strength a glow gets from merged lights [design].
pub const MERGED_MAX: f32 = 2.0;
/// Sun elevations (degrees): the glows are full at or below the first and gone at or above
/// the second [design: fitted, a choice of ours; the original lights nothing beyond its
/// loaded cells].
pub const NIGHT: (f32, f32) = (-4.0, 6.0);
/// How deep the shimmer of flickering and pulsing lights goes [design].
pub const SHIMMER: f32 = 0.15;
/// Seconds between passes over the simulation's present states [design].
pub const RECHECK_SECS: f32 = 2.0;
/// A glow static's light reach per unit of its glowing shapes' radius, for the size and
/// the budget rules a LIGH light's radius feeds: a glow card 40 units across reads like a
/// light of radius 80 [design].
pub const GLOW_RADIUS_SCALE: f32 = 4.0;
/// Cells a listing job reads at most (one job at a time; the scan stops between cells)
/// [design].
pub const CELLS_PER_JOB: usize = 32;
/// Models a model job reads at most (the scan stops between models) [design].
pub const MODELS_PER_JOB: usize = 32;
/// Models one scan (from one camera cell) reads at most; the rest wait for the next scan
/// [design: above the 895 static models read within reach six cells west of Novac,
/// observed 2026-11-19].
pub const MODELS_PER_SCAN: usize = 1024;
/// Source lights checked against the simulation per frame at most (new cells first, then
/// the running pass) [design: a few hundred microseconds at worst].
pub const CHECKS_PER_FRAME: usize = 2048;

/// Cells beyond the reach whose lists (and listed cells) are kept when the camera moves, so
/// stepping back and forth across a cell edge does not list them again [design].
pub const KEEP_BEYOND_CELLS: i32 = 3;

/// The run's reach, budget and peak: one set for display-value lighting, one for Physical
/// lighting ([`Limits::active`]). Every pure function takes them as data, so the tests run
/// the same code the game runs with either set.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    /// Cells around the camera's whose lights are drawn.
    pub reach_cells: i32,
    /// Glows drawn at most.
    pub cap: usize,
    /// The brightest a glow's core is, as a share of its colour.
    pub peak: f32,
    /// The least light per pixel a card widened to the pixel floor keeps.
    pub far_floor: f32,
    /// Cells a listing job reads at most.
    pub cells_per_job: usize,
    /// Models one scan reads at most.
    pub models_per_scan: usize,
}

impl Limits {
    /// Display-value lighting: [`REACH_CELLS`], [`CAP`], [`PEAK`], [`FAR_FLOOR`],
    /// [`CELLS_PER_JOB`] and [`MODELS_PER_SCAN`].
    pub const DISPLAY: Limits = Limits { reach_cells: REACH_CELLS, cap: CAP, peak: PEAK, far_floor: FAR_FLOOR, cells_per_job: CELLS_PER_JOB, models_per_scan: MODELS_PER_SCAN };

    /// Physical lighting (`nvf_assets::authored::physical_pbr`): twice the reach (24 cells) so
    /// far landmarks such as the Strip still glow across the basin at dusk, a cap of 1400 so
    /// 4x the area keeps distant towns populated, a linear radiance peak of 4.8 driving tight
    /// incandescent pinpoint cores into HDR bloom, a lower distance floor ([`PHYSICAL_FAR_FLOOR`])
    /// so far minor lamps dim naturally, and twice the listing budget (64 cells per job, 2048
    /// models per scan). All choices are fitted by picture, not taken from the original [design].
    pub const PHYSICAL: Limits = Limits { reach_cells: 24, cap: 1400, peak: 4.8, far_floor: PHYSICAL_FAR_FLOOR, cells_per_job: 64, models_per_scan: 2048 };

    /// The run's set: [`Self::PHYSICAL`] under Physical lighting, else [`Self::DISPLAY`]. The
    /// one place the budget reads the lighting mode (fixed at the start of the run); the
    /// material's shader definition reads it in `GlowMaterial::specialize`.
    pub fn active() -> &'static Limits {
        if nvf_assets::authored::physical_pbr() { &Self::PHYSICAL } else { &Self::DISPLAY }
    }

    /// The reach in game units.
    pub fn reach_units(&self) -> f32 {
        self.reach_cells as f32 * CELL_SIZE
    }

    /// The cells whose glows can lie within [`Self::reach_units`] from any camera position
    /// inside cell `c`, nearest first (#5038): `c`'s centre plus half a cell's diagonal so
    /// walking across `c` from one edge to the opposite edge never brings a cell into the
    /// shader's fade band before it is wanted.
    pub fn wanted_cells(&self, c: Grid) -> Vec<Grid> {
        let centre = Vec2::new((c.0 as f32 + 0.5) * CELL_SIZE, (c.1 as f32 + 0.5) * CELL_SIZE);
        crate::treelod::cells_within(centre, self.reach_units() + CELL_SIZE * std::f32::consts::FRAC_1_SQRT_2)
    }

    /// Whether cell `g`'s lists are kept with the camera in cell `c`: within the reach plus
    /// [`KEEP_BEYOND_CELLS`] on both axes.
    pub fn keeps(&self, c: Grid, g: Grid) -> bool {
        let r = self.reach_cells + KEEP_BEYOND_CELLS;
        (g.0 - c.0).abs() <= r && (g.1 - c.1).abs() <= r
    }
}

/// One placed light as listed from the records (game space).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SourceLight {
    pub form_id: u32,
    pub pos: [f32; 3],
    /// Display values (bytes / 255).
    pub color: [f32; 3],
    pub radius: f32,
    /// The record's FNAM fade, held to 0..2.
    pub strength: f32,
    /// 0 steady, 1 flicker, 2 pulse (`lights::LightMotion`).
    pub motion: u8,
    /// Enabled at the start of a game (`world::enabled`): what shows without a simulation.
    pub start_enabled: bool,
    /// A long glowing part (a light beam) drawn along its axis; `None`: round.
    pub shaft: Option<Segment>,
    /// A placed light (LIGH): a bright core with a fainter halo.
    pub halo: bool,
    /// Drawn in full by the full-detail scenery ring (STAT, MSTT, SCOL, or visible-when-distant
    /// ACTI; #5036): hands over with the ring cell's fade as well as the loaded cell's.
    pub in_ring: bool,
}

/// A shaft in game space: its ends (`a` the bright end, a beam's source, when `directed`),
/// its width at each.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Segment {
    pub a: [f32; 3],
    pub b: [f32; 3],
    pub width_a: f32,
    pub width_b: f32,
    pub directed: bool,
}

impl Segment {
    pub fn length(&self) -> f32 {
        Vec3::from_array(self.a).distance(Vec3::from_array(self.b))
    }
}

/// One glow to draw: a light or several merged, or a shaft.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Glow {
    pub pos: [f32; 3],
    pub color: [f32; 3],
    pub radius: f32,
    pub strength: f32,
    pub motion: u8,
    /// 0..1, keeping glows out of step.
    pub seed: f32,
    pub shaft: Option<Segment>,
    pub halo: bool,
    /// From a source drawn by the full-detail scenery ring ([`SourceLight::in_ring`], #5036).
    pub in_ring: bool,
}

impl Glow {
    /// How much light the glow gives, for the budget.
    pub fn weight(&self) -> f32 {
        self.strength * self.color.iter().copied().fold(0.0, f32::max) * half_size(self.radius)
    }
}

/// Why a light reference gives no glow ([`source_light`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skip {
    /// Negative or off by default.
    NegativeOff,
    /// No radius left (DATA radius plus XRDS at or under 0).
    NoRadius,
    /// No colour of the record's own (black; a model's colour is not read) or no fade.
    NoColour,
}

/// What the listing read and left out, for the exit summary.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Stats {
    pub cells: usize,
    /// References read in those cells.
    pub refs: usize,
    /// Lights listed, and how many of them (and of the glow statics) were disabled at the
    /// start (kept).
    pub lights: usize,
    pub disabled: usize,
    /// References whose model glows (`nvf_assets::model_glow`), listed: statics and
    /// moveable statics, activators, static collections.
    pub glow_statics: usize,
    pub glow_activators: usize,
    pub glow_collections: usize,
    /// Static models read for their glow, and how many of them glow (from the cache).
    pub models_read: usize,
    pub glow_models: usize,
    pub deleted: usize,
    pub no_colour: usize,
    pub negative_off: usize,
    pub no_radius: usize,
    pub most_drawn: usize,
}

impl Stats {
    pub fn add(&mut self, o: &Stats) {
        self.cells += o.cells;
        self.refs += o.refs;
        self.lights += o.lights;
        self.disabled += o.disabled;
        self.deleted += o.deleted;
        self.no_colour += o.no_colour;
        self.negative_off += o.negative_off;
        self.no_radius += o.no_radius;
    }

    /// The exit line.
    pub fn summary(&self) -> String {
        format!(
            "distant lights summary: {} cells listed ({} references), {} lights, {} glow statics, {} glow activators, {} glow collections ({} glowing models of {} read), {} disabled at the start, {} drawn at most, skipped: {} deleted, {} no colour, {} negative/off, {} no radius",
            self.cells, self.refs, self.lights, self.glow_statics, self.glow_activators, self.glow_collections, self.glow_models, self.models_read, self.disabled, self.most_drawn, self.deleted, self.no_colour, self.negative_off, self.no_radius
        )
    }
}

/// The references of exterior cell `g` as world.rs spawns them when it loads the cell
/// (`load_cell`): the cell's own, then the worldspace's persistent ones standing in it.
pub fn cell_refs(world: &WorldData, g: Grid) -> Vec<u32> {
    let mut refs = world.grid_cell(g).map(|c| c.refs.clone()).unwrap_or_default();
    refs.extend(world.persistent_by_grid.get(&g).into_iter().flatten());
    refs
}

/// What kind of reference with a model may glow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlowKind {
    /// A static or moveable static (STAT, MSTT).
    Static,
    /// An activator (ACTI), shown in its model's stored look: whether a script switched it
    /// is not known beyond the loaded cells (activators.rs follows only radio receivers'
    /// on state, and only while drawn); it glows while enabled.
    Activator,
    /// A static collection (SCOL), drawn by its own combined model as world.rs draws it, so
    /// its glowing parts are found in that model.
    Collection,
}

/// What a reference's base is to the listing, read once per base.
#[derive(Debug, Clone, PartialEq)]
pub enum BaseKind {
    Light(LightData),
    /// A base with this model (an archive path) that glows if the model does.
    Static(String, GlowKind),
    Other,
}

/// A static placed in a cell whose model may glow: what [`resolve`] needs once the model's
/// glow is known.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacedStatic {
    pub form_id: u32,
    pub transform: bevy::math::Affine3A,
    pub scale: f32,
    pub start_enabled: bool,
    /// The model (an archive path).
    pub model: Arc<str>,
    pub kind: GlowKind,
    /// Drawn by the full-detail scenery ring (STAT, MSTT, SCOL, or visible-when-distant ACTI; #5036).
    pub in_ring: bool,
}

/// One cell as listed from the records: its lights, and its statics with a model.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CellList {
    pub lights: Vec<SourceLight>,
    pub statics: Vec<PlacedStatic>,
}

/// The glow sources of a static placed by `transform` (scale `scale`) whose model glows as
/// `g`, steady, of strength 1 or, with `by_model` (Physical lighting, [`resolve`]), carrying
/// the model's calibrated relative intensity (`g.intensity`): its round
/// glow (unless every glowing part is long) at the round shapes' centre taken by the
/// reference's transform, its radius scaled by the reference's scale and
/// [`GLOW_RADIUS_SCALE`], the model's colour; and a shaft per long part, its ends taken by
/// the transform, its widths by the scale, standing in for a light of radius half its
/// length × [`GLOW_RADIUS_SCALE`] (for the budget and its round fallback), with a round
/// core of [`SOURCE_CORE`] scaled by intensity at a directed shaft's source end.
pub fn static_source(s: &PlacedStatic, g: &ModelGlow, by_model: bool) -> Vec<SourceLight> {
    let mut out = Vec::new();
    let intensity = if by_model && g.intensity.is_finite() && g.intensity > 0.0 { g.intensity } else { 1.0 };
    if !g.shafts_only {
        let at = s.transform.transform_point3(Vec3::from_array(g.centre));
        out.push(SourceLight { form_id: s.form_id, pos: at.to_array(), color: g.colour, radius: (g.radius * s.scale * GLOW_RADIUS_SCALE).max(1.0), strength: intensity, motion: 0, start_enabled: s.start_enabled, shaft: None, halo: false, in_ring: s.in_ring });
    }
    for sh in g.shafts.iter().flatten() {
        let (a, b) = (s.transform.transform_point3(Vec3::from_array(sh.a)), s.transform.transform_point3(Vec3::from_array(sh.b)));
        let seg = Segment { a: a.to_array(), b: b.to_array(), width_a: sh.width_a * s.scale, width_b: sh.width_b * s.scale, directed: sh.directed };
        let reach = seg.length().max(seg.width_a).max(seg.width_b) * 0.5;
        out.push(SourceLight { form_id: s.form_id, pos: ((a + b) * 0.5).to_array(), color: sh.colour, radius: (reach * GLOW_RADIUS_SCALE).max(1.0), strength: intensity.min(1.6), motion: 0, start_enabled: s.start_enabled, shaft: Some(seg), halo: false, in_ring: s.in_ring });
        // The lamp at a directed shaft's source: a small round core.
        if seg.directed {
            out.push(SourceLight { form_id: s.form_id, pos: seg.a, color: sh.colour, radius: (seg.width_a * GLOW_RADIUS_SCALE).max(1.0), strength: SOURCE_CORE * intensity.min(1.5), motion: 0, start_enabled: s.start_enabled, shaft: None, halo: false, in_ring: s.in_ring });
        }
    }
    out
}

/// A cell's glow sources: its lights and the statics whose model's glow is known to be
/// there (`glow`: `Some(Some(_))` glows, `Some(None)` does not, `None` not read yet). The
/// statics take their model's intensity under Physical lighting only (fixed at the start of
/// the run, as [`Limits::active`]); under Display-value lighting each has strength 1.
pub fn resolve(cell: &CellList, glow: impl Fn(&str) -> Option<Option<ModelGlow>>) -> Vec<SourceLight> {
    let by_model = nvf_assets::authored::physical_pbr();
    let mut out = cell.lights.clone();
    out.extend(cell.statics.iter().filter_map(|s| glow(&s.model).flatten().map(|g| static_source(s, &g, by_model))).flatten());
    out
}

/// A shared epoch: work started under one stops at its next check once it moves on
/// (switched off, another worldspace, indoors, daylight).
#[derive(Default, Clone)]
pub struct Epoch(pub Arc<std::sync::atomic::AtomicU64>);

impl Epoch {
    pub fn now(&self) -> u64 {
        self.0.load(std::sync::atomic::Ordering::Acquire)
    }

    /// Stop every piece of work started before.
    pub fn bump(&self) {
        self.0.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    }
}

/// Set while a scan's job runs on the worker, cleared when it ends (finished, stopped or
/// dropped): no second job starts before (never two scans at once).
#[derive(Default, Clone)]
pub struct Busy(pub Arc<std::sync::atomic::AtomicBool>);

pub struct BusyGuard(pub Arc<std::sync::atomic::AtomicBool>);

impl Drop for BusyGuard {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::Release);
    }
}

impl Busy {
    pub fn running(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::Acquire)
    }

    /// Mark a job as running until the guard goes.
    pub fn start(&self) -> BusyGuard {
        self.0.store(true, std::sync::atomic::Ordering::Release);
        BusyGuard(self.0.clone())
    }
}

/// Model glows read by a job, each put in as soon as it is read, so a stopped job's reads
/// are kept ([`DistantLights::drain_models`]).
pub type ModelSink = Arc<std::sync::Mutex<Vec<(Arc<str>, Option<ModelGlow>)>>>;

/// Read the glows of `models` with `read` into `sink`, each as it is read, stopping before a
/// read once `epoch` moved on from `started`. Returns the models not reached.
pub fn read_models(models: Vec<Arc<str>>, epoch: &Epoch, started: u64, mut read: impl FnMut(&str) -> Option<ModelGlow>, sink: &ModelSink) -> Vec<Arc<str>> {
    let mut rest = models.into_iter();
    for m in rest.by_ref() {
        if epoch.now() != started {
            let mut unread = vec![m];
            unread.extend(rest);
            return unread;
        }
        let g = read(&m);
        if let Ok(mut s) = sink.lock() {
            s.push((m, g));
        }
    }
    Vec::new()
}

/// One cell's lights as glows: each light, brightest first, joins the earliest glow within
/// `within` of it, else starts one. A merged glow sits at the strength-weighted mean of its
/// lights with their weighted colour, the largest radius and the summed strength (held to
/// [`MERGED_MAX`]); it shimmers if its first light does. Glows are kept in a grid of
/// buckets `within` wide by their current position, so a light looks at the 3 × 3 buckets
/// around it, not at every glow.
pub fn merge(lights: &[SourceLight], within: f32) -> Vec<Glow> {
    let within = within.max(1e-3);
    let mut order: Vec<&SourceLight> = lights.iter().collect();
    let w = |l: &SourceLight| l.strength * l.color.iter().copied().fold(0.0, f32::max) * half_size(l.radius);
    order.sort_by(|a, b| w(b).total_cmp(&w(a)).then(a.form_id.cmp(&b.form_id)));
    let bucket = |p: Vec3| ((p.x / within).floor() as i64, (p.y / within).floor() as i64);
    let mut buckets: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
    // Sums per glow: position and colour weighted by strength, the weight.
    let mut sums: Vec<(Vec3, Vec3, f32)> = Vec::new();
    let mut out: Vec<Glow> = Vec::new();
    for l in order {
        let p = Vec3::from_array(l.pos);
        // A shaft keeps its shape: it neither joins nor is joined.
        if l.shaft.is_some() {
            sums.push((p, Vec3::from_array(l.color), l.strength));
            out.push(Glow { pos: l.pos, color: l.color, radius: l.radius, strength: l.strength, motion: l.motion, seed: seed(l.form_id), shaft: l.shaft, halo: l.halo, in_ring: l.in_ring });
            continue;
        }
        let (bx, by) = bucket(p);
        let mut near: Option<usize> = None;
        for dx in -1..=1 {
            for dy in -1..=1 {
                for &i in buckets.get(&(bx + dx, by + dy)).into_iter().flatten() {
                    // Ring-drawn model glows hand over to the full-detail ring while placed
                    // lights stay until the cell loads (#5036), so they never merge together.
                    if out[i].in_ring == l.in_ring && Vec3::from_array(out[i].pos).distance(p) < within && near.is_none_or(|n| i < n) {
                        near = Some(i);
                    }
                }
            }
        }
        match near {
            Some(i) => {
                let before = bucket(Vec3::from_array(out[i].pos));
                let s = &mut sums[i];
                s.0 += p * l.strength;
                s.1 += Vec3::from_array(l.color) * l.strength;
                s.2 += l.strength;
                let g = &mut out[i];
                g.pos = (s.0 / s.2).to_array();
                g.color = (s.1 / s.2).to_array();
                g.radius = g.radius.max(l.radius);
                g.strength = s.2.min(MERGED_MAX);
                let after = bucket(Vec3::from_array(g.pos));
                if after != before {
                    if let Some(v) = buckets.get_mut(&before) {
                        v.retain(|&j| j != i);
                    }
                    buckets.entry(after).or_default().push(i);
                }
            }
            None => {
                buckets.entry((bx, by)).or_default().push(out.len());
                sums.push((p * l.strength, Vec3::from_array(l.color) * l.strength, l.strength));
                out.push(Glow { pos: l.pos, color: l.color, radius: l.radius, strength: l.strength, motion: l.motion, seed: seed(l.form_id), shaft: None, halo: l.halo, in_ring: l.in_ring });
            }
        }
    }
    out
}

/// A phase 0..1 from a reference's FormID.
pub fn seed(form_id: u32) -> f32 {
    (form_id.wrapping_mul(2_654_435_761) >> 8) as f32 / 16_777_216.0
}

/// Whether exterior cell `g` lies inside the loaded grid around `centre` (`Streamer::radius`
/// steps, the square world.rs loads): its own lights draw there, or will once it is loaded.
pub fn in_loaded_grid(g: Grid, centre: Option<Grid>, radius: i32) -> bool {
    centre.is_some_and(|c| (g.0 - c.0).abs().max((g.1 - c.1).abs()) <= radius)
}

/// The share of their strength a cell's glows keep: while the initial grid has not settled
/// (`!settled`), none inside the loaded grid so glows do not flash over the spawn cell before
/// it loads; once settled, `1 − level` everywhere so approaching cells crossfade smoothly as
/// they load and fade in rather than snapping dark.
pub fn cell_share_settled(g: Grid, level: f32, centre: Option<Grid>, radius: i32, settled: bool) -> f32 {
    if !settled && in_loaded_grid(g, centre, radius) {
        0.0
    } else {
        1.0 - level.clamp(0.0, 1.0)
    }
}

/// The share of their strength a cell's glows keep before the grid settles: none inside the
/// loaded grid, else 1 − the cell's fade level.
#[cfg_attr(not(test), allow(dead_code))]
pub fn cell_share(g: Grid, level: f32, centre: Option<Grid>, radius: i32) -> f32 {
    cell_share_settled(g, level, centre, radius, false)
}

/// The share of their strength a cell's ring-drawn model glows keep (#5036), accounting for
/// whether the loaded grid has settled ([`cell_share_settled`]).
pub fn ring_cell_share_settled(g: Grid, loaded_level: f32, ring_level: f32, centre: Option<Grid>, radius: i32, settled: bool) -> f32 {
    cell_share_settled(g, loaded_level.max(ring_level), centre, radius, settled)
}

/// The share of their strength a cell's ring-drawn model glows keep (#5036): none inside
/// the loaded grid, else 1 − max(loaded level, ring level) so a full-detail ring cell's
/// glowing models hand over smoothly without doubling over synthetic distant glows.
#[cfg_attr(not(test), allow(dead_code))]
pub fn ring_cell_share(g: Grid, loaded_level: f32, ring_level: f32, centre: Option<Grid>, radius: i32) -> f32 {
    ring_cell_share_settled(g, loaded_level, ring_level, centre, radius, false)
}

/// Forward-hemisphere weight for budget selection: lights in front of the camera keep full
/// weight (1.0), lights behind it drop smoothly to 0.25 so behind-camera clusters do not
/// starve visible horizons under the cap (`forward == Vec3::ZERO` disables weighting).
pub fn view_priority(delta: Vec3, forward: Vec3) -> f32 {
    let fwd = Vec2::new(forward.x, forward.y);
    let fwd_len = fwd.length();
    if fwd_len < 1e-4 {
        return 1.0;
    }
    let dir = Vec2::new(delta.x, delta.y);
    let dir_len = dir.length();
    if dir_len < 1e-4 {
        return 1.0;
    }
    let dot = (dir / dir_len).dot(fwd / fwd_len);
    0.25 + 0.75 * fnv_world::sky::smoothstep(-0.2, 0.35, dot)
}

/// Quantized camera heading (0..8 octants) used to key view-prioritized glow selection.
pub fn yaw_octant(forward: Vec3) -> u8 {
    let angle = forward.y.atan2(forward.x);
    ((angle.rem_euclid(std::f32::consts::TAU) / std::f32::consts::FRAC_PI_4).floor() as u8) & 7
}

/// The glows to draw for a camera at `eye` looking along `forward` (game space; pass
/// `Vec3::ZERO` for omnidirectional selection): of each cell's glows (`cells`: the cell, its
/// merged glows, and the `(loaded, ring)` shares of strength they keep), the `cap` with the
/// most light for their distance and view priority, brightest first.
pub fn select_for_view<'a>(cells: impl IntoIterator<Item = (Grid, &'a [Glow], (f32, f32))>, eye: Vec3, forward: Vec3, cap: usize) -> Vec<Glow> {
    if cap == 0 {
        return Vec::new();
    }
    let mut all: Vec<(f32, Glow)> = Vec::new();
    for (_, glows, (keep_light, keep_ring)) in cells {
        if keep_light <= 0.0 && keep_ring <= 0.0 {
            continue;
        }
        for g in glows {
            let keep = if g.in_ring { keep_ring } else { keep_light };
            if keep <= 0.0 {
                continue;
            }
            let g = Glow { strength: g.strength * keep, ..*g };
            let delta = Vec3::from_array(g.pos) - eye;
            let d2 = delta.length_squared();
            let priority = view_priority(delta, forward);
            all.push((g.weight() * priority / (d2 + CELL_SIZE * CELL_SIZE), g));
        }
    }
    let order = |a: &(f32, Glow), b: &(f32, Glow)| -> Ordering { b.0.total_cmp(&a.0).then(a.1.pos[0].total_cmp(&b.1.pos[0])).then(a.1.pos[1].total_cmp(&b.1.pos[1])) };
    if all.len() > cap {
        all.select_nth_unstable_by(cap - 1, order);
        all.truncate(cap);
    }
    all.sort_by(order);
    all.into_iter().map(|(_, g)| g).collect()
}

/// Omnidirectional glow selection (see [`select_for_view`]).
#[cfg_attr(not(test), allow(dead_code))]
pub fn select<'a>(cells: impl IntoIterator<Item = (Grid, &'a [Glow], (f32, f32))>, eye: Vec3, cap: usize) -> Vec<Glow> {
    select_for_view(cells, eye, Vec3::ZERO, cap)
}

/// A glow's own half size (game units) for a light of `radius`.
pub fn half_size(radius: f32) -> f32 {
    (radius * SIZE_PER_RADIUS).clamp(MIN_HALF, MAX_HALF)
}

/// The share of its light a glow keeps at distance `d`: 1, then down to 0 over the reach's
/// last [`FADE_CELLS`] cells (the shader's own copy: distant_lights.wesl).
#[cfg_attr(not(test), allow(dead_code))]
pub fn reach_fade(d: f32, reach: f32) -> f32 {
    1.0 - fnv_world::sky::smoothstep(reach - FADE_CELLS * CELL_SIZE, reach, d)
}

/// The half size drawn and the light per pixel kept for a glow of half size `own` where an
/// output pixel is `pixel` units wide and a render pixel `render_pixel` (the same without
/// an upscaler; the shader's own copy).
#[cfg_attr(not(test), allow(dead_code))]
pub fn drawn_size(own: f32, pixel: f32, render_pixel: f32) -> (f32, f32) {
    let own = own.max(1e-3);
    let half = own.max(MIN_PIXELS * pixel).max(MIN_RENDER_PIXELS * render_pixel);
    (half, ((own / half) * (own / half)).clamp(FAR_FLOOR, 1.0))
}

/// The share of the glows shown at a sun elevation of `elevation` degrees ([`NIGHT`]).
pub fn night_share(elevation: f32) -> f32 {
    1.0 - fnv_world::sky::smoothstep(NIGHT.0, NIGHT.1, elevation)
}

/// The share of the glows shown under overcast/storm skies (`overcast` in `0..1`): biases
/// twilight onset earlier by up to [`OVERCAST_DUSK_BIAS`] degrees so towns light up under
/// darkened overcast twilight [design].
pub fn night_share_with_overcast(elevation: f32, overcast: f32) -> f32 {
    let bias = overcast.clamp(0.0, 1.0) * OVERCAST_DUSK_BIAS;
    1.0 - fnv_world::sky::smoothstep(NIGHT.0 + bias, NIGHT.1 + bias, elevation)
}

/// The kinds of glow card, the shader's `shape.w` (distant_lights.wesl).
pub const CARD_ROUND: f32 = 0.0;
pub const CARD_SHAFT: f32 = 1.0;
pub const CARD_SHAFT_DIRECTED: f32 = 2.0;
pub const CARD_HALO: f32 = 3.0;
/// Macro town skyglow dome (Physical lighting only).
pub const CARD_SKYGLOW: f32 = 4.0;
/// Subtle ground-bounce light pool beneath a cluster (Physical lighting only).
pub const CARD_POOL: f32 = 5.0;

/// Cluster radii (game units) used to aggregate dense clusters into unified town skyglow
/// domes (large enough that a settlement never splits across grid boundaries) and localized
/// ground-bounce pools [design].
const SKYGLOW_CLUSTER_RADIUS: f32 = 5500.0;
const POOL_CLUSTER_RADIUS: f32 = 2400.0;
/// Maximum synthesized skyglow domes and ground-bounce pools drawn per rebuild [design].
const MAX_SKYGLOWS: usize = 32;
const MAX_POOLS: usize = 48;

/// A synthesized settlement-scale atmospheric card (Physical lighting): either an upward
/// skyglow dome ([`CARD_SKYGLOW`]) over a town cluster or a flattened ground-bounce pool
/// ([`CARD_POOL`]) hugging the terrain beneath a cluster [design].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MacroGlow {
    pub pos: [f32; 3],
    /// Normalized display hue (0..1).
    pub color: [f32; 3],
    /// World-space half-width (game units).
    pub half: f32,
    /// Linear HDR strength (multiplied by night share, not pinpoint peak).
    pub strength: f32,
    /// [`CARD_SKYGLOW`] or [`CARD_POOL`].
    pub kind: f32,
}

/// Aggregate dense clusters of `chosen` glows into macro town skyglow domes and subtle
/// ground-bounce pools (Physical lighting). Uses distance-based clustering so towns never
/// split across arbitrary grid lines, and stores turbidity-independent base strength so
/// `distant_lights.wesl` tracks live weather transitions smoothly without mesh rebuilds;
/// driven purely by spatial flux density, never by cell or town names [design].
pub fn synthesize_macro_glows(chosen: &[Glow], eye: Vec3) -> Vec<MacroGlow> {
    if chosen.len() < 2 {
        return Vec::new();
    }
    struct Cluster {
        count: usize,
        flux: f32,
        pos_sum: Vec3,
        color_sum: Vec3,
        min_z: f32,
        max_z: f32,
        points: Vec<Vec2>,
    }
    impl Cluster {
        fn centroid(&self) -> Vec3 {
            self.pos_sum / self.flux.max(1e-5)
        }
    }
    let cluster_by = |radius: f32| -> Vec<Cluster> {
        let mut items: Vec<(f32, Vec3, Vec3)> = chosen
            .iter()
            .filter_map(|g| {
                let max_c = g.color.iter().copied().fold(0.0f32, f32::max);
                let flux = (g.strength * max_c).max(0.0);
                (flux > 1e-4).then(|| (flux, Vec3::from_array(g.pos), Vec3::from_array(g.color)))
            })
            .collect();
        items.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.x.total_cmp(&b.1.x)).then(a.1.y.total_cmp(&b.1.y)));
        let r2 = radius * radius;
        let mut clusters: Vec<Cluster> = Vec::new();
        for (flux, p, col) in items {
            let p2 = Vec2::new(p.x, p.y);
            let hit = clusters.iter().position(|c| {
                let cen = c.centroid();
                Vec2::new(cen.x, cen.y).distance_squared(p2) <= r2
            });
            match hit {
                Some(i) => {
                    let c = &mut clusters[i];
                    c.count += 1;
                    c.flux += flux;
                    c.pos_sum += p * flux;
                    c.color_sum += col * flux;
                    c.min_z = c.min_z.min(p.z);
                    c.max_z = c.max_z.max(p.z);
                    c.points.push(p2);
                }
                None => clusters.push(Cluster {
                    count: 1,
                    flux,
                    pos_sum: p * flux,
                    color_sum: col * flux,
                    min_z: p.z,
                    max_z: p.z,
                    points: vec![p2],
                }),
            }
        }
        clusters
    };
    let norm_hue = |c: Vec3| -> [f32; 3] {
        let top = c.max_element();
        if top > 1e-5 { (c / top).to_array() } else { [1.0, 0.85, 0.6] }
    };
    let mut skyglows: Vec<(f32, MacroGlow)> = Vec::new();
    for c in cluster_by(SKYGLOW_CLUSTER_RADIUS) {
        if c.count < 5 || c.flux < 5.0 {
            continue;
        }
        let centroid = c.centroid();
        let c2 = Vec2::new(centroid.x, centroid.y);
        let rms = (c.points.iter().map(|pt| pt.distance_squared(c2)).sum::<f32>() / c.points.len().max(1) as f32).sqrt();
        let base_hue = Vec3::from_array(norm_hue(c.color_sum / c.flux));
        let dome_density = ((c.flux - 4.5) / 22.0).clamp(0.0, 1.0).sqrt();
        let dome_color = norm_hue(base_hue.lerp(Vec3::new(1.0, 0.78, 0.52), 0.30));
        // Anchor dome height near the flux centroid (clamped rise toward max_z) so a single
        // tall tower spire never pulls the whole town skyglow thousands of units upward.
        let dome_z = centroid.z + (c.max_z - centroid.z).clamp(0.0, 400.0) + 160.0 + rms * 0.12;
        let d2 = centroid.distance_squared(eye) + CELL_SIZE * CELL_SIZE;
        skyglows.push((
            c.flux / d2,
            MacroGlow {
                pos: [centroid.x, centroid.y, dome_z],
                color: dome_color,
                half: (rms * 2.1 + 1600.0).clamp(1800.0, 4800.0),
                strength: 0.025 + 0.085 * dome_density,
                kind: CARD_SKYGLOW,
            },
        ));
    }
    let mut pools: Vec<(f32, MacroGlow)> = Vec::new();
    for c in cluster_by(POOL_CLUSTER_RADIUS) {
        if c.count < 2 || c.flux < 2.0 {
            continue;
        }
        let centroid = c.centroid();
        let c2 = Vec2::new(centroid.x, centroid.y);
        let rms = (c.points.iter().map(|pt| pt.distance_squared(c2)).sum::<f32>() / c.points.len().max(1) as f32).sqrt();
        let base_hue = Vec3::from_array(norm_hue(c.color_sum / c.flux));
        let pool_density = ((c.flux - 1.8) / 15.0).clamp(0.0, 1.0).sqrt();
        let pool_color = norm_hue(base_hue.lerp(Vec3::new(1.0, 0.80, 0.56), 0.18));
        // Anchor pool near the lower edge of the cluster without letting a deep ravine pull it
        // underground.
        let pool_z = centroid.z - (centroid.z - c.min_z).clamp(0.0, 120.0) + 55.0;
        let d2 = centroid.distance_squared(eye) + CELL_SIZE * CELL_SIZE;
        pools.push((
            c.flux / d2,
            MacroGlow {
                pos: [centroid.x, centroid.y, pool_z],
                color: pool_color,
                half: (rms * 1.10 + 260.0).clamp(320.0, 1150.0),
                strength: 0.04 + 0.095 * pool_density,
                kind: CARD_POOL,
            },
        ));
    }
    let by_score = |a: &(f32, MacroGlow), b: &(f32, MacroGlow)| b.0.total_cmp(&a.0).then(a.1.pos[0].total_cmp(&b.1.pos[0])).then(a.1.pos[1].total_cmp(&b.1.pos[1]));
    skyglows.sort_by(by_score);
    skyglows.truncate(MAX_SKYGLOWS);
    pools.sort_by(by_score);
    pools.truncate(MAX_POOLS);
    skyglows.into_iter().chain(pools).map(|(_, m)| m).collect()
}

/// The integral of a round card's profile ([`card_profile`], `exp(-4 r²) (1 - r²)`) over a
/// card of half size 1, in closed form: 2π ∫₀¹ r p(r) dr = π ∫₀¹ e^(-4u) (1 - u) du
/// (u = r²) = π (3 + e^(-4)) / 16, about 0.5927.
pub fn round_integral() -> f32 {
    std::f32::consts::PI * (3.0 + (-4.0f32).exp()) / 16.0
}

/// A shaft profile's integrals, the same for every shaft of a kind: the profile is the
/// product of one function across and one along ([`card_profile`]), so a shaft's integral
/// is a few multiplies of these ([`shaft_integral`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShaftMoments {
    /// ∫ across(x) dx over -1..1.
    pub across: f32,
    /// ∫ along(v) dv and ∫ v along(v) dv over 0..1: for [`CARD_SHAFT`], then
    /// [`CARD_SHAFT_DIRECTED`].
    pub along: [[f32; 2]; 2],
}

/// [`ShaftMoments`], computed once (midpoint sums of [`card_profile`] itself, so they follow
/// any change to it).
pub fn shaft_moments() -> &'static ShaftMoments {
    static MOMENTS: std::sync::OnceLock<ShaftMoments> = std::sync::OnceLock::new();
    MOMENTS.get_or_init(|| {
        let n = 4096;
        let mid = |i: usize| (i as f32 + 0.5) / n as f32;
        // card_profile at v = 0.5 is across(x) × 1 for a plain shaft.
        let across = (0..n).map(|i| card_profile([-1.0 + 2.0 * mid(i), 0.5], CARD_SHAFT)).sum::<f32>() * 2.0 / n as f32;
        // card_profile at x = 0 is 1 × along(v).
        let along = [CARD_SHAFT, CARD_SHAFT_DIRECTED].map(|kind| {
            let (mut p0, mut p1) = (0.0, 0.0);
            for i in 0..n {
                let v = mid(i);
                let p = card_profile([0.0, v], kind);
                p0 += p;
                p1 += v * p;
            }
            [p0 / n as f32, p1 / n as f32]
        });
        ShaftMoments { across, along }
    })
}

/// The integral of a shaft's profile over its card in world units: across (x from -1 to 1
/// spanning the half width at that point, which changes linearly from `a` to `b`; the
/// shader maps each fragment so, distant_lights.wesl `shaft_x`, CPU copy [`shaft_x`]) and
/// along its length. With half width h(v) = (w_a + (w_b - w_a) v) / 2 it is
/// length × ∫across × ∫ along(v) h(v) dv = length × ∫across × (w_a (P0 - P1) + w_b P1) / 2.
pub fn shaft_integral(seg: &Segment) -> f32 {
    let m = shaft_moments();
    let [p0, p1] = m.along[usize::from(seg.directed)];
    seg.length() * m.across * 0.5 * (seg.width_a * (p0 - p1) + seg.width_b * p1)
}

/// A shaft fragment's across coordinate (-1..1, the profile's x) from what the shader
/// interpolates over the card's triangles: `s` the offset across in world units (∓ the
/// drawn half width at each corner), `v` along (0 at `a`, 1 at `b`), and the drawn half
/// widths at `a` and `b` (the shader's own copy, `shaft_x`). Both `s` and `v` are linear
/// in each triangle, so `s` divided by the half width at `v` puts the profile's centre on
/// the axis at every cross-section, as [`shaft_integral`] assumes.
#[cfg_attr(not(test), allow(dead_code))]
pub fn shaft_x(s: f32, v: f32, half_a: f32, half_b: f32) -> f32 {
    s / (half_a + (half_b - half_a) * v.clamp(0.0, 1.0)).max(1e-6)
}

/// The light per pixel of a shaft: [`SHAFT_BRIGHTNESS`] × its round glow's integrated light
/// over its own (both profiles' integrals included), so at 1 a beam gives the light its dot
/// gave, held to [`MAX_SHAFT_GAIN`].
pub fn shaft_factor(radius: f32, seg: &Segment) -> f32 {
    let h = half_size(radius);
    let dot = round_integral() * h * h;
    (SHAFT_BRIGHTNESS * dot / shaft_integral(seg).max(1e-3)).min(MAX_SHAFT_GAIN)
}

/// How bright a card is at `corner` for its kind (`CARD_*`), 1 at its brightest and 0
/// outside (the shader's own copy): a round card a soft spot; a placed light a small bright
/// core and a halo of [`HALO_SHARE`]; a shaft (corner x across, y along from `a` at 0 to `b`
/// at 1) soft across, fading from `a` to nothing at `b` when it fades from `a`, else bright
/// in its middle.
#[cfg_attr(not(test), allow(dead_code))]
pub fn card_profile(corner: [f32; 2], kind: f32) -> f32 {
    if kind > 0.5 && kind < 2.5 {
        let x = corner[0];
        if x.abs() >= 1.0 {
            return 0.0;
        }
        let v = corner[1].clamp(0.0, 1.0);
        let across = (-4.0 * x * x).exp() * (1.0 - x * x);
        let along = if kind > 1.5 { fnv_world::sky::smoothstep(0.0, SOURCE_RAMP, v) * (1.0 - v) * (1.0 - v) } else { 1.0 - (2.0 * v - 1.0).powi(2) };
        return across * along;
    }
    let r2 = corner[0] * corner[0] + corner[1] * corner[1];
    if r2 >= 1.0 {
        return 0.0;
    }
    if kind > 3.5 && kind < 4.5 {
        let up_mask = fnv_world::sky::smoothstep(-0.45, 0.22, corner[1]);
        return (-1.8 * r2).exp() * (1.0 - r2) * (1.0 - r2) * up_mask;
    }
    if kind >= 4.5 {
        return (-3.0 * r2).exp() * (1.0 - r2) * (1.0 - r2);
    }
    if kind > 2.5 {
        return (1.0 - HALO_SHARE) * (-14.0 * r2).exp() + HALO_SHARE * (-3.0 * r2).exp() * (1.0 - r2);
    }
    (-4.0 * r2).exp() * (1.0 - r2)
}

/// Whether a shaft is drawn as one: its ends' distance on screen at least two floors in
/// output pixels ([`MIN_PIXELS`]) and in render pixels ([`MIN_RENDER_PIXELS`]); shorter, it
/// is drawn as its round glow. The shader decides it once for the whole card, from both
/// ends, with the end-on and behind-the-eye tests of [`axial_corners`] (its own copy).
#[cfg_attr(not(test), allow(dead_code))]
pub fn shaft_shows(length_px: f32, length_render_px: f32) -> bool {
    length_px >= 2.0 * MIN_PIXELS && length_render_px >= 2.0 * MIN_RENDER_PIXELS
}

/// The four corners of a shaft's card (corner order of [`glow_mesh`]: `a` side across −1
/// and +1, then `b` side +1 and −1) seen from `eye`: the segment widened across by each
/// end's half width, facing the camera around its axis (the shader's own copy, without the
/// pixel floor). `None` seen end-on.
#[cfg_attr(not(test), allow(dead_code))]
pub fn axial_corners(a: Vec3, b: Vec3, half_a: f32, half_b: f32, eye: Vec3) -> Option<[Vec3; 4]> {
    let d = (b - a).normalize_or_zero();
    let side = |end: Vec3| d.cross((eye - end).normalize_or_zero());
    let (sa, sb) = (side(a), side(b));
    if sa.length_squared() < 1e-8 || sb.length_squared() < 1e-8 {
        return None;
    }
    let (sa, sb) = (sa.normalize(), sb.normalize());
    Some([a - sa * half_a, a + sa * half_a, b + sb * half_b, b - sb * half_b])
}

/// One mesh of camera-facing cards for `glows` and optional settlement-scale `macros`
/// (distant_lights.wesl), positions relative to `origin` (game space). Per vertex: POSITION
/// the card's centre; UV_0 its corner; UV_1 its round half size and motion + phase; COLOR
/// its normalized display hue in rgb and strength in alpha; NORMAL a shaft's half vector
/// from the centre to its bright end `a` (zero for a round card); TANGENT a shaft's half
/// widths at `a` and `b`, its light per pixel ([`shaft_factor`]), and the card's kind
/// (`CARD_*`). `physical` (Physical lighting): a placed light's card is raised by
/// [`LOW_LIGHT_LIFT`].
pub fn glow_mesh_with_macros(glows: &[Glow], macros: &[MacroGlow], origin: Vec3, physical: bool) -> Mesh {
    let n = glows.len() + macros.len();
    let (mut pos, mut corner, mut size, mut color, mut idx) = (Vec::with_capacity(4 * n), Vec::with_capacity(4 * n), Vec::with_capacity(4 * n), Vec::with_capacity(4 * n), Vec::with_capacity(6 * n));
    let (mut offset, mut shape) = (Vec::with_capacity(4 * n), Vec::with_capacity(4 * n));
    for g in glows {
        let mut world_pos = Vec3::from_array(g.pos);
        if physical && g.halo && g.shaft.is_none() {
            world_pos.z += LOW_LIGHT_LIFT;
        }
        let at = (world_pos - origin).to_array();
        let first = pos.len() as u32;
        let (half, card) = match &g.shaft {
            Some(seg) => {
                let mid = (Vec3::from_array(seg.a) + Vec3::from_array(seg.b)) * 0.5;
                ((Vec3::from_array(seg.a) - mid).to_array(), [seg.width_a * 0.5, seg.width_b * 0.5, shaft_factor(g.radius, seg), if seg.directed { CARD_SHAFT_DIRECTED } else { CARD_SHAFT }])
            }
            None => ([0.0; 3], [0.0, 0.0, 1.0, if g.halo { CARD_HALO } else { CARD_ROUND }]),
        };
        let at = match &g.shaft {
            Some(seg) => (((Vec3::from_array(seg.a) + Vec3::from_array(seg.b)) * 0.5) - origin).to_array(),
            None => at,
        };
        for c in [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]] {
            pos.push(at);
            corner.push(c);
            size.push([half_size(g.radius), g.motion as f32 + g.seed.clamp(0.0, 0.999)]);
            color.push([g.color[0], g.color[1], g.color[2], g.strength]);
            offset.push(half);
            shape.push(card);
        }
        idx.extend([first, first + 1, first + 2, first, first + 2, first + 3]);
    }
    for m in macros {
        let at = (Vec3::from_array(m.pos) - origin).to_array();
        let first = pos.len() as u32;
        for c in [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]] {
            pos.push(at);
            corner.push(c);
            size.push([m.half, 0.0]);
            color.push([m.color[0], m.color[1], m.color[2], m.strength]);
            offset.push([0.0; 3]);
            shape.push([0.0, 0.0, 1.0, m.kind]);
        }
        idx.extend([first, first + 1, first + 2, first, first + 2, first + 3]);
    }
    let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD);
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, pos);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, offset);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, corner);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_1, size);
    mesh.insert_attribute(Mesh::ATTRIBUTE_TANGENT, shape);
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, color);
    mesh.insert_indices(Indices::U32(idx));
    mesh
}

/// One mesh of camera-facing cards for `glows` without macro cards, as Display-value
/// lighting draws them (see [`glow_mesh_with_macros`]).
#[cfg_attr(not(test), allow(dead_code))]
pub fn glow_mesh(glows: &[Glow], origin: Vec3) -> Mesh {
    glow_mesh_with_macros(glows, &[], origin, false)
}

/// The `GlowParams` uniform of distant_lights.wesl.
#[derive(Clone, Copy, Debug, Default, PartialEq, ShaderType)]
pub struct GlowParams {
    /// x: night share × [`Limits::peak`]; y, z: reach fade start and end; w: [`MIN_PIXELS`].
    pub shape: Vec4,
    /// x: [`Limits::far_floor`]; y: [`SHIMMER`]; z: [`MIN_RENDER_PIXELS`]; w: [`HALO_SHARE`].
    pub extra: Vec4,
    /// x: raw night share (0..1, for macro skyglow/pool cards); y: weather turbidity (0..1);
    /// z, w: unused.
    pub atmo: Vec4,
}

impl GlowParams {
    pub fn at(night: f32, turbidity: f32, limits: &Limits) -> GlowParams {
        let reach = limits.reach_units();
        GlowParams {
            shape: Vec4::new(night * limits.peak, reach - FADE_CELLS * CELL_SIZE, reach, MIN_PIXELS),
            extra: Vec4::new(limits.far_floor, SHIMMER, MIN_RENDER_PIXELS, HALO_SHARE),
            atmo: Vec4::new(night, turbidity.clamp(0.0, 1.0), 0.0, 0.0),
        }
    }
}

/// The glows' material: unlit, additive, depth-tested without writing depth (Bevy's
/// transparent pass), no prepass, no shadows.
#[derive(Asset, TypePath, AsBindGroup, Debug, Clone)]
pub struct GlowMaterial {
    #[uniform(0)]
    pub params: GlowParams,
}

const SHADER: &str = "embedded://nvforever/distant_lights.wesl";

/// The fragment definition that marks the glows' pipeline (pipeline_gate.rs).
pub const DISTANT_LIGHTS_DEF: &str = "NVF_DISTANT_LIGHTS";

impl Material for GlowMaterial {
    fn vertex_shader() -> ShaderRef {
        SHADER.into()
    }
    fn fragment_shader() -> ShaderRef {
        SHADER.into()
    }
    fn alpha_mode(&self) -> AlphaMode {
        AlphaMode::Add
    }
    fn enable_prepass() -> bool {
        false
    }
    fn enable_shadows() -> bool {
        false
    }
    fn specialize(_: &MaterialPipeline, descriptor: &mut RenderPipelineDescriptor, _: &MeshVertexBufferLayoutRef, _: MaterialPipelineKey<Self>) -> Result<(), SpecializedMeshPipelineError> {
        descriptor.primitive.cull_mode = None;
        if nvf_assets::authored::physical_pbr() {
            descriptor.vertex.shader_defs.push("NVF_PHYSICAL_PBR".into());
        }
        // A mark for the pipeline log (pipeline_gate.rs `distant lights pipeline <n> ready`);
        // the shader does not read it.
        if let Some(f) = descriptor.fragment.as_mut() {
            f.shader_defs.push(DISTANT_LIGHTS_DEF.into());
            if nvf_assets::authored::physical_pbr() {
                f.shader_defs.push("NVF_PHYSICAL_PBR".into());
            }
        }
        Ok(())
    }
}

/// One cell's glows from the lights present now, and the key of which those are (their
/// FormIDs and count, `DistantLights::check_present`).
pub struct CellGlows {
    pub glows: Vec<Glow>,
    pub key: u64,
}

/// A cell's present-state check under way, resumed in the next frame when the budget runs
/// out inside it.
pub struct Checking {
    pub cell: Grid,
    pub list: Arc<Vec<SourceLight>>,
    pub at: usize,
    pub here: Vec<SourceLight>,
    pub key: std::collections::hash_map::DefaultHasher,
}

/// What a scan's job gives back.
pub enum Found {
    /// Cells listed, for this worldspace.
    Cells(u32, Vec<(Grid, CellList)>, Stats),
    /// The models a stopped job did not reach (what it read is in the sink).
    Models(Vec<Arc<str>>),
}

/// A job to start ([`DistantLights::next_job`]).
pub enum NextJob {
    Cells(Vec<(Grid, Vec<u32>)>),
    Models(Vec<Arc<str>>),
}
