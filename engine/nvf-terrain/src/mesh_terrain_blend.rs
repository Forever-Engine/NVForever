//! [design] NVForever's mesh/landscape blend (#2661, docs/design/graphics-enhanced.md
//! §3.14): rigid exterior STAT and SCOL shapes, no noise, immutable source materials.
//!
//! On with the Graphics settings row `mesh-terrain-blend` ("Blend meshes into ground";
//! off by default, off in both looks, not part of `enhanced`), which draws
//! [`setting_config`]: an 8-unit band of the `height` shape, 512 colour texels per cell
//! (round 10b; 1024 before), full shading. The test aid `NVF_PLAY_TEST_MESH_BLEND=[band:]view[:shape[:resolution
//! [:shading[:flat,steep]]]]` overrides the row for comparison runs (it is not stored);
//! omitted parts take the same defaults, and hybrid v2's widths are `band / 16` and
//! `6 band`. These are NVForever's own choices.
//!
//! [design] Live switching ([`follow_setting`]): turning the blend on opens its material
//! gate ([`BlendGate`]), records the census and the landscape captures of what is already
//! drawn (world.rs::blend_backfill, terrain_surface.rs::backfill_cells) and lets the cache
//! bake; turning it off puts every shape's ordinary material back ([`stop`], in PostUpdate
//! after the material producers), drops the census, the captures, the atlas and the
//! enabled clones, and closes the gate once their materials are gone ([`close_gate`]).
//! While it is off no bake is scheduled and nothing is allocated; what still runs is
//! listed in docs/design/graphics-enhanced.md §3.14.
//!
//! [design] Census (round 6): every spawned STAT or SCOL shape carries a [`BlendCensus`]
//! with the reasons its reference and shape cannot blend, recorded before any filtering
//! (world.rs::spawn_model); the conversion adds the material and ownership reasons in each
//! full pass ([`pass_needed`]) and reports counts on the ready line and bounded DEBUG
//! `census-shape` lines. The census
//! is separate from [`BlendShape`]: only shapes without reference or shape reasons get a
//! `BlendShape`, so tracking a shape never makes it convertible.

use bevy::light::NotShadowCaster;
use bevy::pbr::MaterialGate;
use bevy::prelude::*;
use nvf_assets::nif_material::MaterialOverride;
use nvf_assets::nif_material::NifMaterial;
use nvf_assets::nif_material::SeeThroughNoShadow;
use nvf_assets::nif_surface_blend::ContactShape;
use nvf_assets::nif_surface_blend::NifBlendMaterial;
use nvf_assets::nif_surface_blend::Shading;
use std::collections::{HashMap, HashSet};
use std::hash::Hasher;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Variant { Surface, Weight, Normal, Selection, Status }

impl Variant {
    pub fn name(self) -> &'static str {
        match self { Self::Surface => "surface", Self::Weight => "weight", Self::Normal => "normal", Self::Selection => "selection", Self::Status => "status" }
    }
    pub fn number(self) -> f32 {
        match self { Self::Surface => 0.0, Self::Weight => 1.0, Self::Normal => 2.0, Self::Selection => 3.0, Self::Status => 4.0 }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "surface" => Self::Surface, "weight" => Self::Weight, "normal" => Self::Normal,
            "selection" => Self::Selection, "status" => Self::Status, _ => return None,
        })
    }
}

/// [design] Defaults of the parts the aid's value leaves out, and the settings row's look
/// ([`setting_config`]). Round 7 made `height` the default shape: at a road shoulder it
/// turned the broken asphalt edge into ground-lit dirt and left the road top alone, where
/// the hybrid shapes lost the effect or striped the road's lip (the user's comparison
/// pictures of round 7 [observed], #2661). `hybrid`, `hybrid-v1` and `penetration` stay
/// for the aid.
pub const DEFAULT_BAND: f32 = 8.0;
pub const DEFAULT_SHAPE: ContactShape = ContactShape::Height;
pub const DEFAULT_SHADING: Shading = Shading::Full;

pub const SYNTAX: &str = "expected [positive band:]surface|weight|normal|selection|status[:height|penetration|hybrid|hybrid-v1[:512|1024|2048[:albedo|full[:flat,steep]]]]";
pub const WIDTHS: &str = "widths must be flat,steep: finite positive numbers with flat <= band <= steep, for the hybrid shape only";

/// Whether the blend is on, for the spawns that record its census and captures
/// (world.rs::blend_census, terrain.rs::spawn_terrain); set by [`follow_setting`] only.
pub static RECORDING: AtomicBool = AtomicBool::new(false);

/// [design] The blend is on: a spawn records its census and landscape captures now.
pub fn recording() -> bool {
    RECORDING.load(Ordering::Relaxed)
}

/// [design] The gate of the blend's two material types, the enabled clones'
/// [`NifBlendMaterial`] and the bake's `SurfaceCaptureMaterial`, and of the bake view's
/// extraction (vendored bevy_pbr `MaterialGate`, engine/vendor/README.md). Open from the
/// moment the blend turns on until [`close_gate`] finds nothing of either type left after
/// it turned off; closed in a run that never turns it on.
#[derive(Resource, Clone)]
pub struct BlendGate(pub MaterialGate);

/// [design] The test aid `NVF_PLAY_TEST_MESH_BLEND_DETAIL=colour` keeps the colour cache
/// alone for comparison runs (read once; any other value is refused in the log).
pub fn detail_aid() -> bool {
    static FORCED: OnceLock<bool> = OnceLock::new();
    *FORCED.get_or_init(|| match std::env::var("NVF_PLAY_TEST_MESH_BLEND_DETAIL") {
        Ok(v) if v == "colour" => true,
        Ok(v) => { warn!("mesh terrain blend: rejected NVF_PLAY_TEST_MESH_BLEND_DETAIL={v:?}: expected colour"); false }
        Err(_) => false,
    })
}

/// [design] Code facts of a placed reference (world.rs::spawn_model, fnv-world
/// placed.rs/index.rs, model.rs::PreparedModel); no asset-name selection.
#[derive(Clone, Copy, Debug, Default)]
pub struct ReferenceFacts {
    /// In an exterior cell of the world being drawn.
    pub exterior: bool,
    /// A rig or skinned shapes.
    pub rigged: bool,
    pub particles: bool,
    /// Jointed, loose bodies, or drawn in a stored pose.
    pub posed: bool,
    pub damage_stages: bool,
    /// The base record has DEST (fnv-game/src/data.rs).
    pub destructible: bool,
    /// Drawn as a distant imposter.
    pub distant: bool,
}

/// Bits whose condition holds, combined.
pub fn mask_of<const N: usize>(conditions: [(bool, u32); N]) -> u32 {
    conditions.into_iter().filter(|c| c.0).fold(0, |mask, (_, bit)| mask | bit)
}

/// [design] The base record types whose rigid shapes can blend: STAT, and SCOL, a static
/// collection drawn as the one model the editor generated from its statics
/// [documented: GECK wiki "Static Collection", revision 40901, snapshot 2026-10-28:
/// "composed of Static forms", "do not react to Havok physics and cannot be destroyed",
/// its Model "the NIF file used for the object", usually generated on creation; GECK wiki
/// "Bethsoft Tutorial Static Collections", revision 38886: grouping "creates a new .NIF"].
/// world.rs draws a SCOL reference as that one model, as it draws a STAT (`spawn_model`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BaseType { Stat, Scol }
impl BaseType {
    /// The census's type of a base record signature; `None` for every other record.
    pub fn of(sig: &[u8; 4]) -> Option<Self> {
        match sig { b"STAT" => Some(Self::Stat), b"SCOL" => Some(Self::Scol), _ => None }
    }
    /// The record signature, as the `census-shape` lines name it.
    pub fn name(self) -> &'static str {
        match self { Self::Stat => "STAT", Self::Scol => "SCOL" }
    }
}

pub use nvf_assets::nif_surface_blend::BlendShape;

/// [design] Metadata of one spawned STAT or SCOL shape while the blend is on
/// (world.rs::spawn_model, or blend_backfill for what was drawn while it was off),
/// recorded before any filtering: its reference, base, base type and model, the shape's
/// index in the model (in a rigged model, its index among the drawn shapes), and its
/// reference and shape reasons. Diagnostics only: conversion follows [`BlendShape`] alone.
#[derive(Component, Clone, Debug)]
pub struct BlendCensus {
    pub reference: u32,
    pub base: u32,
    pub base_type: BaseType,
    pub model: Arc<str>,
    pub shape: usize,
    pub reasons: u32,
}
// [design] Fx-style word mixing. Frame arbitrary byte writes by length.
pub struct StampHasher(pub u64);
impl Hasher for StampHasher {
    fn finish(&self) -> u64 { self.0 }
    fn write_u64(&mut self, word: u64) {
        self.0 = (self.0.rotate_left(5) ^ word).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
    fn write_u32(&mut self, word: u32) { self.write_u64(word.into()); }
    fn write_u8(&mut self, word: u8) { self.write_u64(word.into()); }
    fn write(&mut self, bytes: &[u8]) {
        self.write_u64(bytes.len() as u64);
        for chunk in bytes.chunks(8) {
            let mut word = [0; 8];
            word[..chunk.len()].copy_from_slice(chunk);
            self.write_u64(u64::from_le_bytes(word));
        }
    }
}

/// [design] Census-only changes refresh the ready line at most once per this many frames
/// (a publication reports at once), so cell streaming does not log every frame.
pub const REFRESH_FRAMES: u32 = 60;
/// [design] #2956: at most this many blend clones made or restricted to a new coverage a
/// frame (each one the renderer prepares again). A publication's whole set (over a
/// thousand around Primm) then switches over some frames instead of in one 50-120 ms
/// frame [observed 2026-11-19, stress tour Goodsprings-Primm, `profile hitch` lines].
pub const CLONE_WORK_PER_FRAME: usize = 64;
/// [design] At most this many entity material-component swaps (`remove::<NifMaterial>` +
/// `insert::<NifBlendMaterial>`) per frame, so a ready publication with thousands of
/// eligible shapes amortizes ECS archetype table moves across frames instead of stalling
/// the main thread in one frame.
pub const SWAP_WORK_PER_FRAME: usize = 128;
/// [design] At most this many `census-shape` lines per run; each line is a distinct base
/// form, shape index and reason mask (the first reference seen of it).
pub const SHAPE_LINES: usize = 2048;

/// A publication's identity: its revision and colour atlas (the revision alone already
/// differs between publications of one cache; the atlas makes it hold across caches).
pub type PublicationKey = (u64, AssetId<Image>);
pub fn publication_key(p: &crate::terrain_surface::PublishedSurface) -> PublicationKey {
    (p.revision, p.colour.id())
}

/// [design] The test aid `NVF_PLAY_TEST_MESH_BLEND_VERIFY=1`: in every frame the gate
/// would skip, the full pass runs anyway and any change it makes is logged
/// (`verify diverged`, bounded), with a count line (`verify skipped-frames=`). Read once;
/// any other value is refused in the log.
fn verify_aid() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| match std::env::var("NVF_PLAY_TEST_MESH_BLEND_VERIFY") {
        Ok(v) if v == "1" => true,
        Ok(v) => { warn!("mesh terrain blend: rejected NVF_PLAY_TEST_MESH_BLEND_VERIFY={v:?}: expected 1"); false }
        Err(_) => false,
    })
}

/// At most this many `verify diverged` lines per run of the blend.
const VERIFY_LINES: usize = 16;
/// A `verify skipped-frames=` line at least once per this many skipped frames.
pub const VERIFY_PERIOD: u64 = 600;

/// Why a full pass ran ([`pass_needed`]), the names of the verify line's `pass-<name>=` counts.
pub const PASS_REASONS: [&str; 6] = ["first", "config", "publication", "pending", "shapes", "materials"];

/// Which shape signal ran a pass whose first reason was `shapes` ([`count_shape_signals`],
/// the verify aid only), the names of the verify line's `shapes-<name>=` counts: a
/// `BlendShape` or `BlendCensus` added or replaced, an ordinary material put on or written
/// on a convertible shape or (another handle) on a census-only one, a temporary marker
/// added, then each removal kind (the ordinary and marker removals on a shape still
/// tracked). Several can fire in one frame.
pub const SHAPE_SIGNALS: [&str; 10] = [
    "blend-shape", "census", "ordinary-convertible", "ordinary-census-only", "marker-added",
    "removed-blend-shape", "removed-census", "removed-ordinary", "removed-fading", "removed-override",
];
/// At most this many `verify shape-trigger` lines per signal per run of the blend (only
/// the five signals with a shape to name log one: at most 10 lines).
pub const TRIGGER_LINES: usize = 2;

/// The verify aid's state; `reasons` counts every pass by its first reason, aid or not.
pub struct Verify { pub on: bool, pub skipped: u64, pub diverged: u64, pub lines: usize, pub since_line: u64, pub reasons: [u64; PASS_REASONS.len()], pub signals: [u64; SHAPE_SIGNALS.len()], pub trigger_lines: [usize; SHAPE_SIGNALS.len()] }
impl Default for Verify {
    fn default() -> Self { Self { on: verify_aid(), skipped: 0, diverged: 0, lines: 0, since_line: 0, reasons: [0; PASS_REASONS.len()], signals: [0; SHAPE_SIGNALS.len()], trigger_lines: [0; SHAPE_SIGNALS.len()] } }
}
impl Verify {
    /// `verify skipped-frames=N diverged=M passes=P pass-first=.. pass-config=..
    /// pass-publication=.. pass-pending=.. pass-shapes=.. pass-materials=..`, then the
    /// shape signals' `shapes-<name>=..` counts.
    pub fn line(&mut self, passes: u64) -> String {
        use std::fmt::Write;
        self.since_line = 0;
        let mut out = format!("mesh terrain blend: verify skipped-frames={} diverged={} passes={passes}", self.skipped, self.diverged);
        for (name, n) in PASS_REASONS.iter().zip(self.reasons) { let _ = write!(out, " pass-{name}={n}"); }
        for (name, n) in SHAPE_SIGNALS.iter().zip(self.signals) { let _ = write!(out, " shapes-{name}={n}"); }
        out
    }
    /// One divergence: counted, and logged while under [`VERIFY_LINES`].
    pub fn diverged(&mut self, what: &str) {
        self.diverged += 1;
        self.lines += 1;
        if self.lines < VERIFY_LINES {
            warn!("mesh terrain blend: verify diverged skipped-frame={} {what}", self.skipped);
        } else if self.lines == VERIFY_LINES {
            warn!("mesh terrain blend: verify diverged lines stopped at {VERIFY_LINES}; the count goes on");
        }
    }
}
#[derive(Resource, Default)]
pub struct ReadinessInput {
    pub ids: HashSet<AssetId<NifBlendMaterial>>,
    pub ages: HashMap<AssetId<NifBlendMaterial>, u32>,
    pub steps: HashMap<AssetId<NifBlendMaterial>, u64>,
    pub delay: u32,
    pub ids_rev: u64,
}

/// [design] Round 10a review (P3): whether a prepared, bound material may be acknowledged:
/// older than the readiness delay aid's frames and not held by the crossing aid. The
/// crossing driver holds the materials first seen after its step `n` (`first_seen == n`,
/// `hold == n`) until it issues the next step, so the replacement its step started stays
/// pending until the step after it is issued; a delayed step can then never find the work
/// already settled (it would wait for pending work that cannot come, up to its timeout).
/// Materials seen before a step, the retained clones among them, are never held. Without
/// the crossing aid `hold` stays 0.
pub fn acknowledgeable(age: u32, delay: u32, first_seen: u64, hold: u64) -> bool {
    age > delay && (hold == 0 || first_seen != hold)
}

#[derive(SystemSet, Clone, Debug, PartialEq, Eq, Hash)]
pub struct BlendConversion;

/// The shapes the blend tracks, for switching it off, and whether a producer has put an
/// ordinary material on them.
pub type Switched<'w, 's> = Query<'w, 's, (Entity, Option<&'static BlendShape>, Has<MeshMaterial3d<NifMaterial>>), Or<(With<BlendShape>, With<BlendCensus>)>>;

/// [design] Frames in a row with no blend or capture material, asset or component, before
/// the gate closes: the removals made by [`stop`] are extracted and unloaded in the render
/// world in the first of them (vendored bevy_pbr `MaterialGate`).
pub const IDLE_FRAMES: u32 = 3;

pub type BlendDrawn<'w, 's> = Query<'w, 's, (), Or<(With<MeshMaterial3d<NifBlendMaterial>>, With<MeshMaterial3d<crate::terrain_surface::SurfaceCaptureMaterial>>)>>;

pub fn conversion_order<M>(system: impl IntoScheduleConfigs<bevy::ecs::system::ScheduleSystem, M>) -> bevy::ecs::schedule::ScheduleConfigs<bevy::ecs::system::ScheduleSystem> {
    system
        .after(bevy::asset::AssetEventSystems)
        .before(bevy::mesh::mark_3d_meshes_as_changed_if_their_assets_changed)
}

/// Temporary material owners (fades/actor alpha under `Fading`, overrides), whose copies never blend.
pub type Temporary = (Has<nvf_play::fade::Fading>, Has<MaterialOverride>);
/// The see-through shadow markers (nif_material.rs `see_through_casts_no_shadow`).
pub type ShadowMarks = (Has<NotShadowCaster>, Has<SeeThroughNoShadow>);
/// Every shape the blend tracks: convertible ones ([`BlendShape`]) and census-only ones.
pub type Tracked<'w, 's> = Query<'w, 's, (Entity, Option<&'static mut BlendShape>, Option<&'static BlendCensus>, Option<Ref<'static, MeshMaterial3d<NifMaterial>>>, Temporary, ShadowMarks), Or<(With<BlendShape>, With<BlendCensus>)>>;

/// [design] Tracked shapes whose conversion inputs changed since the conversion last ran:
/// a `BlendShape` added or replaced (only the conversion edits one in place, and a system
/// never sees its own edits as changes), a `BlendCensus` added or replaced, an ordinary
/// material put on or written on a convertible shape (any write: the pass's eviction of an
/// owned source republished under the same handle reads its change tick), a temporary
/// owner's marker added. Census-only shapes' ordinary materials: [`CensusDrawn`].
/// Removals: [`Removals`]. The shadow marks are left out on purpose: the pass reads them
/// only where it swaps a shape's material, which in a frame the gate skips no shape needs
/// (see [`pass_needed`]).
pub type ShapeChanges<'w, 's> = Query<'w, 's, (), (Or<(With<BlendShape>, With<BlendCensus>)>, Or<(
    Changed<BlendShape>, Changed<BlendCensus>, (Changed<MeshMaterial3d<NifMaterial>>, With<BlendShape>),
    Added<nvf_play::fade::Fading>, Added<MaterialOverride>,
)>)>;

/// [design] Census-only shapes (no `BlendShape`) whose ordinary material component was put
/// on or written since the conversion last ran. Of it the full pass reads only the handle
/// (which source's reasons join the mask; the source's own changes are the fingerprint's),
/// so such a write runs the pass only when the handle differs from the one the last pass
/// recorded ([`Variants::census_drawn`]): a rig's animated look published again under its
/// own handle (nvf-assets material_anim.rs, most frames for an animated STAT) runs none.
pub type CensusDrawn<'w, 's> = Query<'w, 's, (Entity, &'static MeshMaterial3d<NifMaterial>), (With<BlendCensus>, Without<BlendShape>, Changed<MeshMaterial3d<NifMaterial>>)>;

/// The verify aid only: each tracked shape's signals ([`count_shape_signals`]).
pub type Signals<'w, 's> = Query<'w, 's, (
    Entity, Option<Ref<'static, BlendShape>>, Option<Ref<'static, BlendCensus>>, Option<Ref<'static, MeshMaterial3d<NifMaterial>>>,
    Option<Ref<'static, nvf_play::fade::Fading>>, Option<Ref<'static, MaterialOverride>>,
), Or<(With<BlendShape>, With<BlendCensus>)>>;

/// The conversion's shape queries; one at a time.
pub type ShapeQueries<'w, 's> = ParamSet<'w, 's, (Tracked<'w, 's>, ShapeChanges<'w, 's>, CensusDrawn<'w, 's>, Signals<'w, 's>)>;

/// [design] Removals the gate reads: the tracking components (spawned shapes streaming out,
/// a despawn sends these too) count always, the others only on a shape still tracked.
#[derive(bevy::ecs::system::SystemParam)]
pub struct Removals<'w, 's> {
    pub shape: RemovedComponents<'w, 's, BlendShape>,
    pub census: RemovedComponents<'w, 's, BlendCensus>,
    pub ordinary: RemovedComponents<'w, 's, MeshMaterial3d<NifMaterial>>,
    pub fading: RemovedComponents<'w, 's, nvf_play::fade::Fading>,
    pub overridden: RemovedComponents<'w, 's, MaterialOverride>,
}
