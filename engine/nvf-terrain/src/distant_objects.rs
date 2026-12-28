//! Distant objects (#3014; docs/design/graphics-enhanced.md §3.21): with the settings
//! page's Distant objects row at 8 or 12 cells, static scenery the distant LOD blocks do
//! not hold is drawn beyond the loaded cells (and beyond the full-detail ring,
//! full_detail.rs), out to that many grid steps from the camera's cell: from the
//! reference's own `<model>_lod.nif` when the load order has one beside its full model,
//! else from its full model when it is large enough for its distance. Off by default and
//! in both presets. Everything here is NVForever's own design, not the original's
//! behaviour.
//!
//! - **The original's rule** [documented: GECK wiki "Static", "World LOD"]: a base flagged
//!   "Visible When Distant" (record header flag 0x8000) has its references baked into the
//!   generated object LOD blocks when a `<model>_lod.nif` exists in the same folder. The
//!   blocks are made for one load order, so plugins and LOD packs added later change
//!   nothing until the blocks are made again.
//! - **What is drawn** ([`choose`]): exterior STAT and SCOL references that pass the
//!   ring's scenery filter (not deleted, not an imposter, primitive or marker, not hidden).
//!   A reference with a model override (`Streamer::model_overrides`: a destroyed object's
//!   stage, a swap) is not drawn here at all: when its override comes, its shapes are
//!   despawned at once from every distant cell holding it (drawn, replaced or being
//!   spawned), and when the overrides of a cell's references change either way, the cell
//!   is judged again ([`override_changes`]). Conservative first rule, free of doubling while
//!   the blocks match the load order: a reference flagged visible when distant (its own
//!   flag or its base's, in any plugin's version: `fnv_world::placed::visible_when_distant`)
//!   is left to the block while its cell's segment is not empty or not known yet
//!   (`lod::BlockContents`). Every other reference is drawn from its LOD model when one
//!   exists ([`lod_model`]: `<model>_lod.nif`, else `<model>_lod_0.nif`), else from its
//!   full model when its scaled bound radius (OBND) is at least [`SIZE_RATIO`] of its
//!   distance from the centre of the loaded grid's middle cell, else not at all.
//! - **Triangle budget** ([`fit_budget`], [`Budget`]): the full models drawn may sum to at
//!   most [`FULL_TRIANGLE_BUDGET`] triangles; past it the size ratio is raised for the
//!   farthest cells first (by [`RATIO_RAISE`] up to [`RATIO_MAX`]), and a full model that
//!   would still pass the cap is left out ([`admits`]). Logged when it bites. The sum is
//!   never kept as a running count: it is read from the cells alive (their retained
//!   models, the reservations of cells being spawned, the predecessors still fading out),
//!   so a cell dropped half-spawned or retired gives its share back by leaving. One
//!   rebuilt cell at a time counts without its predecessor's share, so the total passes
//!   the cap by at most that one predecessor's share, from the replacement's first full
//!   model until the predecessor has faded out. A model refused for the budget is
//!   recorded apart from one too small ([`Choice::Budget`]), and its cell is judged again
//!   once room for it comes back.
//! - **Draw-only**, as the ring's cells: a distant cell's entity carries [`DistantCell`]
//!   and `nvf_play::DrawOnlyCell`, never `world::CellEntity` or `nvf_play::RenderCell`; its
//!   models keep `RefVisual` (the simulation's enable state, `activate::sync_visuals` on
//!   every `RefChanged`, and moved references reach them) and carry `nvf_play::DrawOnly`
//!   (`world::SpawnMode::Scenery`). No collider, light, emitter or script; no sun shadow
//!   (`NotShadowCaster` on every mesh). The draw-distance sliders leave them alone
//!   (`draw_distance::DrawClass::Distant`).
//! - **Streaming** ([`stream`]): the cells [`distant_cells`] names, from one step beyond
//!   max(loaded radius, ring radius) out to the reach, are listed on the worker threads
//!   (never on this thread: a cell's placements are read there) and the lists kept within
//!   [`KEEP_LISTS`] steps beyond the reach. Lists start only while the loaded cells' and
//!   the ring's read-ahead are idle; cells are spawned nearest first within
//!   [`SPAWN_BUDGET`] a frame, after the ring, only while the loaded grid and the ring are
//!   complete, and only with models already prepared on the workers (a cell waits for
//!   its models; the next [`PREFETCH_CELLS`] cells' models are asked for meanwhile). The
//!   budget's fit ([`fit_budget`] over every candidate) runs on a worker too, one at a
//!   time. What the main thread's budget bounds: starting lists (a cell's reference list
//!   is copied from the index), the scan for cells to judge again and the cells planned
//!   and spawned are each stopped at the deadline between items; a single item is never
//!   split, so a frame can pass the budget by one cell's plan (its entries judged) or one
//!   reference's spawn (all the shapes of its model). Starting lists, planning and
//!   spawning each take at least one item a frame, even past the deadline: the deadline
//!   counts from the system's start, and on a slow processor the frame's earlier work (the
//!   cells' fades with a few hundred cells drawn) can use the whole budget, and a check
//!   before the first item then started no list and spawned nothing, frame after frame
//!   [observed: 2026-12-04, a benchmark settings sweep on a Ryzen 7 5700X virtual machine,
//!   three runs alike: from 8 cells at rest to 12, three cells more in 60 s, no new model
//!   prepared, about 1.2 ms of this module's time a frame; after the change the step came
//!   to rest in three runs alike]. This is play's behaviour as much as the sweep's: on a
//!   slow machine a frame can now pass the budget by one list started, one cell planned and
//!   one reference spawned, where before it did none and the cells beyond the first reach
//!   never came (docs/design/graphics-enhanced.md §3.21) [hypothesis: the same starvation
//!   in play at 12 cells on a slow processor; not measured in play]. Taking finished lists in is bounded
//!   by [`MAX_LISTING`]; the override check is one pass over the overrides. A settled frame
//!   (nothing under way, every wanted cell at rest and judged for now, the inputs the
//!   same: centre, radii, the loaded cells' and the ring's counts and fades, the blocks'
//!   revision, the overrides) returns after comparing them, without a pass over the cells;
//!   the reported time covers both systems. A worker's fit is taken only while it is for
//!   the centre and reach judged now. Going indoors
//!   or turning the distant LOD off hides everything at once and despawns it over the next
//!   frames, in the bounded slices the loaded cells use (`world::despawn_dying`); a travel
//!   or another worldspace drops everything at once (behind the loading screen).
//! - **Fades** ([`distant_range`], [`fade_distant`]): a distant cell in a square drawn by
//!   a loaded or ring cell draws the complement of that cell's fade step (the same
//!   references in full) and is held at rest as the ring's cells are (`full_detail::hand_off`),
//!   so each pixel is drawn once (the cover is the loaded or ring cell's scenery level,
//!   [`scenery_level`], never the ring's tree level); alone it fades in and out by its own
//!   step, and always dithers out with distance between `reach - 1` and `reach` cells from
//!   the camera. One range cannot multiply two dithers, so a fading mesh is drawn at the
//!   smaller of its cell's step and the reach's fade at its own distance ([`band_range`]),
//!   and nothing beyond the reach; at rest the plain distance fade takes over at the same
//!   level. Such a range depends on the eye's distance: it is given again when the box of
//!   the cell's meshes' positions changes zone against the band ([`cell_zone`]), and,
//!   across it, once the eye has moved [`EYE_STEP`]; a still eye walks no mesh.
//!   After Off the cells fade out with the last reach's fade. A rebuilt cell crossfades with the one it
//!   replaces only where that whole cell lies within `reach - 2` cells of the middle cell's
//!   centre ([`crossfade_ok`]); nearer the edge it takes over at once, since the old cell's
//!   complement could not also carry the reach's fade, and a predecessor that no longer
//!   passes (the reach shrank, the centre moved) goes at once.
//!   Cells leave by fading out past `reach + 1` (or out of a smaller new reach), or once
//!   the loaded or ring cell over them is fully drawn.
//! - **Re-judging** ([`Stamp`]): each cell keeps the centre and the ratio table it was
//!   judged for. When the loaded grid's centre has moved [`REJUDGE_STEPS`] cells, or the
//!   budget's fit changes the ratios, or the block of a cell holding flagged references
//!   answers differently than when it was judged, the cell is judged again as soon as it
//!   is at rest, alone and not being replaced (a cell fading, covered or replacing then
//!   catches up later; the scan goes on in a stable order from where it stopped); one
//!   whose drawn set changes is built again and crossfaded with the
//!   old one (the new one's step against the old one's complement). A full model already
//!   drawn stays while its radius is at least [`HYSTERESIS`] of the threshold, so nothing
//!   flickers at it.
//! - **Logs** (only while on): `distant objects: reach N cells (ratio R)` when it comes on;
//!   at the exit `distant objects summary: <cells> cells, <drawn> drawn (<lod> lod, <full>
//!   full), <held> held by blocks, <unknown> block unknown, <small> too small, <b> past
//!   the triangle budget, <t> ms on the main thread`. When the row goes Off, once the last
//!   cell has gone: `distant objects: off, 0 cells left`.

use crate::world;
use bevy::math::Affine3A;
use bevy::prelude::*;
use fnv_world::alt_textures::AltTexture;
use fnv_world::placed::BaseObject;
use fnv_world::placed::Placement;
use fnv_world::CELL_SIZE;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

/// The settings page's Distant objects row (`Graphics::distant_objects`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DistantObjects {
    /// Past the loaded cells only the LOD blocks (as the original).
    #[default]
    Off,
    /// Out to [`REACH_NEAR`] grid steps.
    Eight,
    /// Out to [`REACH_FAR`] grid steps.
    Twelve,
}

/// The nearer reach (grid steps from the camera's cell) [design].
pub const REACH_NEAR: i32 = 8;
/// The farther reach [design].
pub const REACH_FAR: i32 = 12;

impl DistantObjects {
    /// The row's choices in its order, by the names it shows and saves.
    pub const CHOICES: [(&'static str, DistantObjects); 3] = [("Off", DistantObjects::Off), ("8 cells", DistantObjects::Eight), ("12 cells", DistantObjects::Twelve)];

    /// Grid steps from the camera's cell the distant objects reach (0: off).
    pub fn reach(self) -> i32 {
        match self {
            DistantObjects::Off => 0,
            DistantObjects::Eight => REACH_NEAR,
            DistantObjects::Twelve => REACH_FAR,
        }
    }

    /// The row's name of the choice.
    pub fn name(self) -> &'static str {
        Self::CHOICES.iter().find(|(_, d)| *d == self).map_or("Off", |(n, _)| n)
    }

    /// For `Graphics::describe` (empty while off).
    pub fn describe(self) -> &'static str {
        match self {
            DistantObjects::Off => "",
            DistantObjects::Eight => "distant objects 8 cells",
            DistantObjects::Twelve => "distant objects 12 cells",
        }
    }
}

/// A reference without a LOD model is drawn from its full model when its scaled bound
/// radius is at least this part of its distance: 328 units at 8 cells, 492 at 12
/// [engineering choice; the angular rule of `shadow_thin.rs`].
pub const SIZE_RATIO: f32 = 0.01;

/// A full model already drawn stays while its radius is at least this part of the
/// threshold ([`size_passes`]): the hysteresis that keeps a model on the edge of the rule
/// from coming and going as the centre moves [design].
pub const HYSTERESIS: f32 = 0.8;

/// The size rule is judged again when the loaded grid's centre has moved this many grid
/// steps since the last judgement [design].
pub const REJUDGE_STEPS: i32 = 2;

/// The most triangles the full models drawn may sum to ([`fit_budget`]) [engineering
/// choice: the study counted 1,900-2,700 qualifying references within 12 cells at
/// Goodsprings, Primm and Novac, against a median full model of 4,968 triangles].
pub const FULL_TRIANGLE_BUDGET: u64 = 4_000_000;

/// The triangles counted for a full model not prepared yet (the median full model with a
/// LOD sibling in the base game, measured from the data) [engineering choice].
pub const UNKNOWN_TRIANGLES: u64 = 5_000;

/// Each raise of a cell ring's size ratio when the budget is passed, and the highest
/// ratio it is raised to [design].
pub const RATIO_RAISE: f32 = 1.5;
pub const RATIO_MAX: f32 = 0.08;

/// Main-thread time a frame spends spawning distant cells, the bookkeeping included
/// [engineering choice: two thirds of the ring's; never waited for].
pub const SPAWN_BUDGET: Duration = Duration::from_millis(1);

/// Cells after a waiting one whose models are asked of the worker threads meanwhile.
pub const PREFETCH_CELLS: usize = 4;

/// Cell lists kept this many steps beyond the reach (a step back and forth reads none
/// again).
pub const KEEP_LISTS: i32 = 2;

/// Cell lists read on the worker threads at once (the loaded cells' read-ahead shares the
/// pool) [engineering choice].
pub const MAX_LISTING: usize = 8;

/// The LOD model of a full model (`meshes\...\name.nif`): `name_lod.nif` beside it when
/// `exists` says so, else `name_lod_0.nif` (one community pack's naming), else none.
pub fn lod_model(full: &str, exists: impl Fn(&str) -> bool) -> Option<String> {
    let stem = full.strip_suffix(".nif").or_else(|| full.strip_suffix(".NIF"))?;
    if stem.to_ascii_lowercase().ends_with("_lod") {
        return None;
    }
    [format!("{stem}_lod.nif"), format!("{stem}_lod_0.nif")].into_iter().find(|p| exists(p))
}

/// One reference of a cell list, as a worker thread found it.
#[derive(Debug, Clone)]
pub struct Entry {
    pub p: Placement,
    pub base: Arc<BaseObject>,
    /// The full model's archive path.
    pub full: String,
    /// The LOD model's, when the load order has one ([`lod_model`]).
    pub lod: Option<String>,
    /// Visible when distant in any version of the reference or its base.
    pub flagged: bool,
    /// The bound radius (OBND) times the reference's scale; 0 without bounds.
    pub radius: f32,
    /// Enabled at the start of a game.
    pub enabled: bool,
}

/// A cell's references that may be drawn, read on a worker thread.
#[derive(Debug, Default)]
pub struct CellList {
    pub entries: Vec<Entry>,
    /// References left out on the worker: no LOD model and too small for the nearest
    /// distance a distant reference can be at (`inner`).
    pub small: usize,
    /// The inner radius (grid steps) the list was read for.
    pub inner: i32,
}

/// The nearest a reference of a distant cell can be from the loaded grid's middle cell's
/// centre with `inner` the radius it starts beyond (half a cell short of `inner + 1`).
pub fn nearest(inner: i32) -> f32 {
    (inner as f32 + 0.5) * CELL_SIZE
}

/// A base as [`list_cell`] reads it once: the base, its full model and its LOD model;
/// `None` when the scenery filter leaves it out.
pub type ListedBase = Option<(Arc<BaseObject>, String, Option<String>)>;

/// Whether [`list_cell`] looks at reference `p` at all: not deleted, and drawn with its
/// cell by the renderer's rule ([`world::drawn_with_cell`]: no imposter, no primitive).
pub fn listed_ref(p: &Placement) -> bool {
    !p.deleted() && world::drawn_with_cell(p)
}

/// What [`choose`] made of a reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Choice {
    /// Drawn from its LOD model.
    Lod,
    /// Drawn from its full model.
    Full,
    /// Left out: its cell's block holds it.
    Held,
    /// Left out: flagged, and its cell's block is not known yet.
    Unknown,
    /// Left out: no LOD model and too small for its distance (or past the budget).
    Small,
    /// Left out for its state: a model override (destroyed, swapped), or not enabled with
    /// no simulation to show it.
    Skipped,
    /// A full model refused for the triangle budget (not too small): its cell is judged
    /// again when capacity comes back.
    Budget,
}

impl Choice {
    pub fn drawn(self) -> bool {
        matches!(self, Choice::Lod | Choice::Full)
    }
}

/// What [`choose`] reads of a reference.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Judge {
    pub flagged: bool,
    pub has_lod: bool,
    pub radius: f32,
}

/// The size rule: `radius` at least `ratio` of `distance`, or [`HYSTERESIS`] of that for
/// a model already drawn full; never without a radius.
pub fn size_passes(radius: f32, distance: f32, ratio: f32, was_full: bool) -> bool {
    let need = ratio * distance * if was_full { HYSTERESIS } else { 1.0 };
    radius > 0.0 && radius >= need
}

/// The rule (module notes): `segment` is whether the block of the reference's cell has a
/// non-empty segment for it (`None`: not known yet); `distance` from the loaded grid's
/// middle cell's centre; `was_full`: drawn full before ([`HYSTERESIS`]).
pub fn choose(j: Judge, segment: Option<bool>, distance: f32, ratio: f32, was_full: bool) -> Choice {
    if j.flagged {
        match segment {
            None => return Choice::Unknown,
            Some(true) => return Choice::Held,
            Some(false) => {}
        }
    }
    if j.has_lod {
        Choice::Lod
    } else if size_passes(j.radius, distance, ratio, was_full) {
        Choice::Full
    } else {
        Choice::Small
    }
}

/// The size ratio for a cell `s` steps out ([`fit_budget`]'s table, else [`SIZE_RATIO`]).
pub fn ratio_at(ratios: &[f32], s: i32) -> f32 {
    usize::try_from(s).ok().and_then(|i| ratios.get(i)).copied().unwrap_or(SIZE_RATIO)
}

/// The reach's fade band: fully drawn to `reach - 1` cell widths from the camera, nothing
/// from `reach` (game units).
pub fn edge_band(reach: i32) -> (f32, f32) {
    let inner = (reach - 1).max(1) as f32;
    (inner * CELL_SIZE, (inner + 1.0) * CELL_SIZE)
}

/// Where a distant cell's meshes lie against the reach's fade band seen from `eye` (game
/// space), from `extent`, the box of their positions (the points a mesh's range is measured
/// from) as last composed: 0 all short of the band, 2 all at or beyond the reach, 1 across
/// it, or not known (no box yet). The box is the meshes' own, not the cell's grid square:
/// a tall or offset mesh (a part of a large collection) stands where it stands. In zones
/// 0 and 2 a distance-dependent range ([`band_range`], [`under_range`]) is the same for
/// every mesh wherever the eye is; it is given again when the zone changes, and in zone 1
/// as the eye moves ([`regive`]).
pub fn cell_zone(extent: Option<(Vec3, Vec3)>, eye: Vec3, reach: i32) -> u8 {
    let Some((lo, hi)) = extent else { return 1 };
    let (z, w) = edge_band(reach);
    let near = eye.clamp(lo, hi).distance(eye);
    let far = (eye - lo).abs().max((eye - hi).abs()).length();
    if far < z {
        0
    } else if near >= w {
        2
    } else {
        1
    }
}

/// How far the eye moves before the distance-dependent ranges of a cell across the reach's
/// fade band are given again: a quarter of one dither step of the band (a cell width over
/// [`fade::STEPS`], 256 units) [engineering choice]. Meanwhile a mesh's level is at most
/// one step (1/16) behind, and stays so while the eye rests within that distance (an eye
/// stopping just past a rounding threshold keeps the step it was given until it moves on:
/// accepted, no re-walk at rest); within 128 units of either edge of the band the rounding gives the
/// same level, and a mesh under a cover keeps a complementary pattern at any level
/// ([`under_range`]), so nothing is ever drawn twice or past the reach.
pub const EYE_STEP: f32 = 64.0;

/// Whether the eye moved more than [`EYE_STEP`] (or came or went) between `was` and `now`.
pub fn eye_moved(was: Option<Vec3>, now: Option<Vec3>) -> bool {
    match (was, now) {
        (Some(a), Some(b)) => a.distance(b) > EYE_STEP,
        (None, None) => false,
        _ => true,
    }
}

/// The cell a rebuilt one replaces, still drawn as its complement, with the triangles of
/// each of its full models (still drawn, still counted).
#[derive(Debug)]
pub struct Old {
    pub entity: Entity,
    pub full_of: HashMap<u32, u64>,
    /// The references it draws, from their LOD or full models.
    pub drawn: HashSet<u32>,
}

impl Old {
    pub fn share(&self) -> u64 {
        self.full_of.values().sum()
    }
}

/// What the distant objects did over the run, for the exit summary.
#[derive(Default, Debug, Clone, Copy)]
pub struct DistantStats {
    pub cells: usize,
    pub lod: usize,
    pub full: usize,
    pub held: usize,
    pub unknown: usize,
    pub small: usize,
    /// Full models refused for the triangle budget.
    pub refused: usize,
    pub ms: f64,
}

/// The full models' triangles, in three parts (module notes): those of the drawn cells
/// (`retained`), those cells being spawned have drawn so far (`reserved`) and those of
/// the cells a rebuilt cell replaces while they fade out (`fading`). Each part is read
/// from the cells alive, never counted up and down.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    pub retained: u64,
    pub reserved: u64,
    pub fading: u64,
}

impl Budget {
    pub fn total(self) -> u64 {
        self.retained + self.reserved + self.fading
    }
}

/// Whether a full model of `tris` triangles may be drawn by a spawn within `cap`: against
/// everything drawn, reserved and fading, except, for the one rebuilt cell holding the
/// predecessor credit (`DistantState::credit`), its `predecessor`'s retained models (they
/// go once it rests; counting them would drop models the new cell keeps). So the total
/// passes the cap by at most one cell's share (that predecessor's), from the
/// replacement's first full model until the predecessor has faded out; every other
/// spawn counts everything [design].
pub fn admits(b: Budget, predecessor: u64, tris: u64, cap: u64) -> bool {
    b.retained.saturating_sub(predecessor) + b.reserved + b.fading + tris <= cap
}

/// The references whose model override came or went between `seen` and `now`.
pub fn override_changes(seen: &HashSet<u32>, now: &HashMap<u32, String>) -> HashSet<u32> {
    let mut out: HashSet<u32> = seen.iter().filter(|r| !now.contains_key(r)).copied().collect();
    out.extend(now.keys().filter(|r| !seen.contains(r)));
    out
}

/// The drawn part of a plan (reference, choice), to tell whether a cell must be built
/// again. A model refused for the budget counts as the full model it was planned as, so a
/// cell is not rebuilt for that alone (capacity coming back marks it, [`stream`]).
pub fn drawn_set(list: &CellList, plan: &[(usize, Choice)]) -> BTreeMap<u32, Choice> {
    plan.iter().filter(|(_, ch)| ch.drawn()).map(|&(i, ch)| (list.entries[i].p.form_id, ch)).collect()
}

/// [`drawn_set`] of what a drawn cell was planned to draw: a model refused for the budget
/// (`Choice::Budget`) counts as `Choice::Full` so a cell is not rebuilt just because a
/// model was refused when there is still no room for it.
fn planned_of(plan: &HashMap<u32, Choice>) -> BTreeMap<u32, Choice> {
    plan.iter()
        .filter_map(|(&r, &ch)| match ch {
            Choice::Lod => Some((r, Choice::Lod)),
            Choice::Full | Choice::Budget => Some((r, Choice::Full)),
            _ => None,
        })
        .collect()
}

/// Whether a queued rebuild of a drawn cell is unneeded: the new plan asks for the same
/// models as the cell's previous plan (counting `Choice::Budget` as `Choice::Full`), and
/// no model refused for the budget fits in `room` triangles now.
pub fn rebuild_unneeded(planned_now: &BTreeMap<u32, Choice>, prev_plan: &HashMap<u32, Choice>, refused_min: Option<u64>, room: u64) -> bool {
    *planned_now == planned_of(prev_plan) && !refused_min.is_some_and(|m| m <= room)
}

/// The model (path, alternate textures) a planned reference draws.
pub fn model_of(e: &Entry, ch: Choice) -> Option<(&str, &[AltTexture])> {
    match ch {
        Choice::Lod => e.lod.as_deref().map(|l| (l, &[][..])),
        Choice::Full => Some((e.full.as_str(), e.base.world_alt_textures.as_slice())),
        _ => None,
    }
}

/// The cells a budget fit reads: each listed wanted cell's steps from the centre, its
/// block's answer and its list.
pub type FitCells = Vec<(i32, Option<bool>, Arc<CellList>)>;

/// The scan position after looking at `looked` of `n` cells from `at` ([`queue_rebuilds`]).
pub fn scan_next(at: usize, looked: usize, n: usize) -> usize {
    (at + looked) % n.max(1)
}

/// A mesh's position in game space: its transforms up to its distant cell composed onto
/// the cell's origin (the frame a mesh is spawned its global transform is not yet there).
pub fn game_position(e: Entity, cell: Entity, origin: Vec3, transforms: &Query<&Transform>, parents: &Query<&ChildOf>) -> Vec3 {
    let mut m = Affine3A::IDENTITY;
    let mut at = e;
    while at != cell {
        let Ok(t) = transforms.get(at) else { break };
        m = t.compute_affine() * m;
        let Ok(p) = parents.get(at) else { break };
        at = p.parent();
    }
    origin + Vec3::from(m.translation)
}
