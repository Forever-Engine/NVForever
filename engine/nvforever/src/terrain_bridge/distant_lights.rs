//! Host systems and integration tests for nvf_terrain::distant_lights.

pub(crate) use nvf_terrain::distant_lights::*;
use crate::graphics::Graphics;
use crate::sky::SkyState;
use crate::world::{bevy_to_game, Streamer, WorldData, WorldRoot};
use bevy::camera::visibility::NoFrustumCulling;
use bevy::light::{NotShadowCaster, NotShadowReceiver};
use bevy::prelude::*;
use bevy::tasks::{futures::check_ready, Task};
use fnv_esm::{LoadOrder, Schema as EsmSchema};
use fnv_world::lighting::{light_data, light_flags, placed_light_radius, ref_xrds, LightData};
use fnv_world::placed::base_object;
use nvf_assets::model_glow::ModelGlow;
use fnv_world::{cell_of, CELL_SIZE};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

/// The glow a LIGH record's light gives, placed at `pos`, or why it gives none: negative,
/// off by default, without a radius, or without a colour of its own (a colour from the
/// model is not read for distant lights) [design].
pub fn source_light(form_id: u32, pos: [f32; 3], l: &LightData, xrds: Option<f32>, start_enabled: bool) -> Result<SourceLight, Skip> {
    let radius = placed_light_radius(l.radius, xrds);
    if l.flags & (light_flags::NEGATIVE | light_flags::OFF_BY_DEFAULT) != 0 {
        return Err(Skip::NegativeOff);
    }
    if radius <= 0.0 {
        return Err(Skip::NoRadius);
    }
    if l.color == [0; 3] || l.fade.is_nan() || l.fade <= 0.0 {
        return Err(Skip::NoColour);
    }
    let motion = match crate::lights::LightMotion::of(l.flags) {
        None => 0,
        Some(crate::lights::LightMotion::Flicker | crate::lights::LightMotion::FlickerSlow) => 1,
        Some(_) => 2,
    };
    Ok(SourceLight { form_id, pos, color: l.color.map(|b| b as f32 / 255.0), radius, strength: l.fade.min(2.0), motion, start_enabled, shaft: None, halo: true, in_ring: false })
}

/// What base `base` is to the listing.
fn base_kind(lo: &LoadOrder, schema: &EsmSchema, base: u32) -> BaseKind {
    if let Some(l) = light_data(lo, schema, base) {
        return BaseKind::Light(l);
    }
    match base_object(lo, schema, base) {
        Some(b) => {
            let kind = match &b.sig {
                b"STAT" | b"MSTT" => GlowKind::Static,
                b"ACTI" => GlowKind::Activator,
                b"SCOL" => GlowKind::Collection,
                _ => return BaseKind::Other,
            };
            // A model the renderer never draws (an editor marker) gives no glow.
            b.world_model_path().filter(|m| !crate::world::is_drawn_marker(b.form_id, m)).map_or(BaseKind::Other, |m| BaseKind::Static(m, kind))
        }
        _ => BaseKind::Other,
    }
}

/// A cell's light references and its statics with a model (`refs`: [`cell_refs`]), with
/// what was left out counted in `stats`. Deleted references are left out; disabled ones are
/// kept with their start state. Each reference's base is the one `index` draws (its
/// BaseObjectSwapper swaps applied, as every drawing path). No model is read here. Runs on a
/// worker thread.
pub fn list_cell(lo: &LoadOrder, schema: &EsmSchema, index: &fnv_world::WorldIndex, refs: &[u32], bases: &mut HashMap<u32, BaseKind>, stats: &mut Stats) -> CellList {
    let mut out = CellList::default();
    stats.refs += refs.len();
    for &r in refs {
        let Some(p) = index.placement(lo, schema, r) else { continue };
        let Some(base) = p.base else { continue };
        let kind = bases.entry(base).or_insert_with(|| base_kind(lo, schema, base)).clone();
        // Only what the renderer draws with the cell (no imposters, no editor primitives).
        if matches!(kind, BaseKind::Other) || !crate::world::drawn_with_cell(&p) {
            continue;
        }
        if p.deleted() {
            stats.deleted += usize::from(matches!(kind, BaseKind::Light(_)));
            continue;
        }
        let start = crate::world::enabled(lo, schema, &p, 0);
        match kind {
            BaseKind::Light(l) => match source_light(p.form_id, p.position, &l, ref_xrds(lo, schema, r), start) {
                Ok(s) => {
                    stats.lights += 1;
                    stats.disabled += usize::from(!start);
                    out.lights.push(s);
                }
                Err(Skip::NegativeOff) => stats.negative_off += 1,
                Err(Skip::NoRadius) => stats.no_radius += 1,
                Err(Skip::NoColour) => stats.no_colour += 1,
            },
            BaseKind::Static(model, kind) => {
                // STAT, MSTT and SCOL are always drawn by full_detail.rs; ACTI only when
                // flagged visible when distant (`full_detail::ring_choice`, #5036).
                let in_ring = matches!(kind, GlowKind::Static | GlowKind::Collection) || fnv_world::placed::placement_visible_when_distant(lo, &p);
                out.statics.push(PlacedStatic { form_id: p.form_id, transform: crate::world::ref_affine(&p), scale: p.scale, start_enabled: start, model: model.into(), kind, in_ring });
            }
            BaseKind::Other => {}
        }
    }
    out
}

/// The static models' glows by model path, read once each on a worker and kept for the run
/// (`None`: no glowing shape, or the file could not be read), and the reads still to make.
/// Only the main thread asks for a read, each model once, so no model is read twice.
#[derive(Default)]
pub struct GlowModels {
    known: HashMap<Arc<str>, Option<ModelGlow>>,
    asked: HashSet<Arc<str>>,
    queue: std::collections::VecDeque<Arc<str>>,
}

impl GlowModels {
    /// The model's glow if read (see [`resolve`]).
    pub fn get(&self, model: &str) -> Option<Option<ModelGlow>> {
        self.known.get(model).copied()
    }

    /// Queue model `model` for a read unless it was read or asked for already.
    pub fn ask(&mut self, model: &Arc<str>) {
        if !self.known.contains_key(model) && self.asked.insert(model.clone()) {
            self.queue.push_back(model.clone());
        }
    }

    /// Up to `n` models to read next, nearest asked first (a model read meanwhile, by a
    /// stopped job that finished its read, is skipped).
    pub fn next_batch(&mut self, n: usize) -> Vec<Arc<str>> {
        let mut out = Vec::new();
        while out.len() < n {
            let Some(m) = self.queue.pop_front() else { break };
            if !self.known.contains_key(&m) {
                out.push(m);
            }
        }
        out
    }

    /// Whether the model's glow is read.
    pub fn is_read(&self, model: &str) -> bool {
        self.known.contains_key(model)
    }

    /// Take in what a read found. Models a cancelled read did not reach go back in front of
    /// the queue.
    pub fn take(&mut self, read: Vec<(Arc<str>, Option<ModelGlow>)>, unread: Vec<Arc<str>>) {
        for (m, g) in read {
            self.asked.remove(&m);
            self.known.insert(m, g);
        }
        for m in unread.into_iter().rev() {
            self.queue.push_front(m);
        }
    }

    /// Drop queued and in-flight model reads while keeping already-read model glows.
    pub fn clear_pending(&mut self) {
        self.asked.clear();
        self.queue.clear();
    }

    /// Models waiting for a read.
    #[cfg(test)]
    pub fn waiting(&self) -> usize {
        self.queue.len()
    }

    /// Models read, and how many of them glow.
    pub fn counts(&self) -> (usize, usize) {
        (self.known.len(), self.known.values().filter(|g| g.is_some()).count())
    }
}

/// List `cells` (cell, its references) with [`list_cell`], stopping before a cell once
/// `epoch` moved on from `started`. Returns the cells listed.
pub fn list_cells(lo: &LoadOrder, schema: &EsmSchema, index: &fnv_world::WorldIndex, cells: Vec<(Grid, Vec<u32>)>, epoch: &Epoch, started: u64, stats: &mut Stats) -> Vec<(Grid, CellList)> {
    let mut bases = HashMap::new();
    let mut out = Vec::new();
    for (g, refs) in cells {
        if epoch.now() != started {
            break;
        }
        stats.cells += 1;
        out.push((g, list_cell(lo, schema, index, &refs, &mut bases, stats)));
    }
    out
}

/// The lights of `list` that show now (`shows`), and a key of which they are: two sets of
/// the same size have different keys.
#[cfg(test)]
pub fn present_lights(list: &[SourceLight], shows: impl Fn(&SourceLight) -> bool) -> (Vec<SourceLight>, u64) {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let here: Vec<SourceLight> = list.iter().filter(|l| shows(l)).copied().collect();
    here.len().hash(&mut h);
    for l in &here {
        l.form_id.hash(&mut h);
    }
    (here, h.finish())
}

/// Smooth weather overcast/turbidity estimate (`0..1`) derived purely from weather
/// classification, rain, and fog far distance (no sun-elevation blueness step, so twilight
/// transitions never jump).
pub fn sky_overcast(sky: &SkyState) -> f32 {
    let of = |w: &fnv_world::sky::Weather| -> f32 {
        if w.rainy || (w.classification & 4) != 0 {
            0.85
        } else if (w.classification & 2) != 0 {
            0.55
        } else {
            0.0
        }
    };
    let cur = of(&sky.weather);
    let class_overcast = match &sky.look.prev {
        Some(p) => {
            let old = of(p);
            old + (cur - old) * sky.look.fade.clamp(0.0, 1.0)
        }
        None => cur,
    };
    let fog_turbidity = sky
        .fog()
        .map_or(0.0, |(_, far, _)| 1.0 - fnv_world::sky::smoothstep(6_000.0, 28_000.0, far));
    class_overcast.max(fog_turbidity * 0.75).clamp(0.0, 1.0)
}

/// The lights listed for the cells in reach, and what is drawn.
#[derive(Resource, Default)]
pub struct DistantLights {
    on: bool,
    ever_on: bool,
    /// The worldspace the lists are for.
    world: Option<u32>,
    centre: Option<Grid>,
    /// Cells in reach, nearest first.
    want: Vec<Grid>,
    /// Cells as listed from the records.
    cells: HashMap<Grid, CellList>,
    /// Glow sources per cell: its lights and the statics whose model glows, as far as the
    /// models are read ([`resolve`]).
    lists: HashMap<Grid, Arc<Vec<SourceLight>>>,
    glows: HashMap<Grid, CellGlows>,
    /// The scan's one job on the worker (dropping it cancels it once it is not running).
    job: Option<Task<Found>>,
    epoch: Epoch,
    busy: Busy,
    /// The models the running job was given (those not read go back to the queue if it is
    /// stopped).
    in_flight: Vec<Arc<str>>,
    /// The models' glows the jobs read, as they read them.
    sink: ModelSink,
    /// The cells whose statics show each model, to resolve only those when it is read.
    model_cells: HashMap<Arc<str>, Vec<Grid>>,
    /// Merges of cells with more lights than the frame budget, on a worker, with the key of
    /// the lights they merge.
    merging: HashMap<Grid, (u64, Task<Vec<Glow>>)>,
    /// Models read in this scan (since the camera's cell changed): at most
    /// [`MODELS_PER_SCAN`], the rest wait for the next scan.
    scan_models: usize,
    /// The running pass over the present states: the cells left to check.
    pass: Vec<Grid>,
    checking: Option<Checking>,
    /// What the drawn mesh was built for: the centre, quantized camera heading, and a digest
    /// of the cells' shares and keys.
    built: Option<(Grid, u8, u64)>,
    since_check: f32,
    entity: Option<Entity>,
    /// Reusable GPU mesh handle mutated in place on rebuilds.
    mesh: Option<Handle<Mesh>>,
    /// The glows' entity is hidden (by day).
    hidden: bool,
    material: Option<Handle<GlowMaterial>>,
    night: f32,
    turbidity: f32,
    stats: Stats,
    /// The static models' glows (main thread only).
    models: GlowModels,
    /// Statics found glowing (for the summary), and those of them disabled at the start.
    glowing: HashSet<u32>,
    /// The scripts' marker generation the cells were listed under
    /// (`world::script_markers_generation`).
    markers: u64,
    /// The streamer's travel counter last seen (fast travel / door transitions).
    travels: u64,
}

impl DistantLights {
    /// Despawn the glows and forget what was chosen (the lists stay).
    fn clear(&mut self, commands: &mut Commands) {
        if let Some(e) = self.entity.take() {
            commands.entity(e).despawn();
        }
        self.mesh = None;
        self.centre = None;
        self.want.clear();
        self.pass.clear();
        self.checking = None;
        self.merging.clear();
        self.built = None;
    }

    /// Stop the scan's job: its next check sees the epoch moved on; the handle is dropped.
    /// What it read is kept; the models it was given and did not read go back in front of
    /// the queue (one it is still reading is skipped later if its read arrives first).
    fn stop_scan(&mut self) {
        self.epoch.bump();
        self.job = None;
        self.drain_models();
        let back: Vec<Arc<str>> = std::mem::take(&mut self.in_flight).into_iter().filter(|m| !self.models.is_read(m)).collect();
        self.models.take(Vec::new(), back);
    }

    /// Take in the models' glows read so far, and resolve the cells that show them.
    fn drain_models(&mut self) {
        let read: Vec<(Arc<str>, Option<ModelGlow>)> = self.sink.lock().map(|mut s| std::mem::take(&mut *s)).unwrap_or_default();
        if read.is_empty() {
            return;
        }
        self.scan_models += read.len();
        let mut cells: Vec<Grid> = read.iter().flat_map(|(m, _)| self.model_cells.get(m).into_iter().flatten().copied()).collect();
        self.models.take(read, Vec::new());
        cells.sort_unstable();
        cells.dedup();
        for g in cells {
            self.resolve_cell(g);
        }
    }

    /// Drop the index entries of cells no longer kept.
    fn prune_model_cells(&mut self) {
        let cells = &self.cells;
        self.model_cells.retain(|_, v| {
            v.retain(|g| cells.contains_key(g));
            !v.is_empty()
        });
    }

    /// Take in the merges done on the worker. `merging` holds a cell's latest requested merge
    /// only (a newer check's outcome drops an older task, and dropped cells drop theirs), and a
    /// result is published only for a cell still wanted.
    fn poll_merges(&mut self) {
        let mut done = Vec::new();
        self.merging.retain(|g, (key, task)| match check_ready(task) {
            Some(glows) => {
                done.push((*g, *key, glows));
                false
            }
            None => true,
        });
        for (g, key, glows) in done {
            if self.want.contains(&g) {
                self.glows.insert(g, CellGlows { glows, key });
            }
        }
    }

    /// Start over for worldspace `world`: every list, glow, pass and job of the last one
    /// goes (the models' glows stay: models are the same everywhere). Returns the glows'
    /// entity to despawn.
    fn reset_for_world(&mut self, world: u32) -> Option<Entity> {
        self.stop_scan();
        self.models.clear_pending();
        self.world = Some(world);
        self.centre = None;
        self.want.clear();
        self.cells.clear();
        self.lists.clear();
        self.glows.clear();
        self.model_cells.clear();
        self.merging.clear();
        self.pass.clear();
        self.checking = None;
        self.built = None;
        self.mesh = None;
        self.entity.take()
    }

    /// A script's SetInternalMarker changed which bases are markers (`markers`: the new
    /// generation): the cells were listed under the old markers, so they are listed again.
    /// A running job is stopped (it may read the old ones); the lists and glows of the
    /// cells in reach stay drawn until the new listing replaces them ([`Self::resolve_cell`]
    /// drops a cell's glows when its sources differ), those beyond it go.
    fn relist_for_markers(&mut self, markers: u64) {
        self.markers = markers;
        self.stop_scan();
        self.cells.clear();
        self.model_cells.clear();
        let want = &self.want;
        self.lists.retain(|g, _| want.contains(g));
        self.scan_models = 0;
    }

    /// Take in a listed cell: queue its unread models, resolve its sources.
    fn add_cell(&mut self, g: Grid, cell: CellList) {
        for s in &cell.statics {
            self.models.ask(&s.model);
            let cells = self.model_cells.entry(s.model.clone()).or_default();
            if !cells.contains(&g) {
                cells.push(g);
            }
        }
        self.cells.insert(g, cell);
        self.resolve_cell(g);
    }

    /// The cell's sources from what is read; its glows are made again if they changed.
    fn resolve_cell(&mut self, g: Grid) {
        let Some(cell) = self.cells.get(&g) else { return };
        let models = &self.models;
        let list = resolve(cell, |m| models.get(m));
        for s in cell.statics.iter().filter(|s| matches!(models.get(&s.model), Some(Some(_)))) {
            if self.glowing.insert(s.form_id) {
                match s.kind {
                    GlowKind::Static => self.stats.glow_statics += 1,
                    GlowKind::Activator => self.stats.glow_activators += 1,
                    GlowKind::Collection => self.stats.glow_collections += 1,
                }
                self.stats.disabled += usize::from(!s.start_enabled);
            }
        }
        if self.lists.get(&g).is_none_or(|l| **l != list) {
            self.lists.insert(g, Arc::new(list));
            self.glows.remove(&g);
            self.merging.remove(&g);
        }
    }

    /// Bring the cells' glows up to date with `shows`: the cells listed but not merged yet
    /// first, then the running pass. A hard bound: at most `budget` units a frame, a light
    /// checked or merged one unit, starting a cell or handing a merge to the worker one; a
    /// check stopped inside a cell resumes in the next frame, a merge that does not fit
    /// waits for the next frame, and a cell with more present lights than the budget is
    /// merged on a worker ([`Self::poll_merges`] swaps the result in). Returns the units used.
    fn check_present(&mut self, shows: &impl Fn(Grid, &SourceLight) -> bool, budget: usize) -> usize {
        let mut used = 0;
        let mut fresh: std::collections::VecDeque<Grid> =
            self.want.iter().filter(|g| self.lists.contains_key(g) && !self.glows.contains_key(g) && !self.merging.contains_key(g)).copied().collect();
        while used < budget {
            if self.checking.is_none() {
                let next = std::iter::from_fn(|| fresh.pop_front()).find(|g| !self.glows.contains_key(g) && !self.merging.contains_key(g));
                let Some(cell) = next.or_else(|| self.pass.pop()) else { break };
                let Some(list) = self.lists.get(&cell).cloned() else { continue };
                self.checking = Some(Checking { cell, list, at: 0, here: Vec::new(), key: std::collections::hash_map::DefaultHasher::new() });
                used += 1;
            }
            let c = self.checking.as_mut().expect("set above");
            // The cell's sources changed meanwhile (a model read): start it again.
            if self.lists.get(&c.cell).is_none_or(|l| !Arc::ptr_eq(l, &c.list)) {
                self.checking = None;
                continue;
            }
            let take = (budget - used).min(c.list.len() - c.at);
            for l in &c.list[c.at..c.at + take] {
                if shows(c.cell, l) {
                    c.here.push(*l);
                    l.form_id.hash(&mut c.key);
                }
            }
            c.at += take;
            used += take;
            if c.at < c.list.len() {
                break;
            }
            // Checked whole: merged here within the budget (else in the next frame), or on a
            // worker when it has more lights than the budget.
            let large = c.here.len() > budget;
            if (!large && used + c.here.len() > budget) || (large && used >= budget) {
                break;
            }
            let c = self.checking.take().expect("set above");
            let mut key = c.key;
            c.here.len().hash(&mut key);
            let key = key.finish();
            // This outcome supersedes a merge of the cell still on the worker.
            self.merging.remove(&c.cell);
            if self.glows.get(&c.cell).is_some_and(|g| g.key == key) {
                continue;
            }
            if large {
                used += 1;
                let here = c.here;
                let task = bevy::tasks::AsyncComputeTaskPool::get_or_init(bevy::tasks::TaskPool::default).spawn(async move { merge(&here, MERGE_DISTANCE) });
                self.merging.insert(c.cell, (key, task));
            } else {
                used += c.here.len();
                self.glows.insert(c.cell, CellGlows { glows: merge(&c.here, MERGE_DISTANCE), key });
            }
        }
        used
    }

    /// The digest of what the glows depend on besides the centre: each wanted cell's shares
    /// (loaded and ring, as fade steps) and the key of its present lights.
    fn digest(&self, share: impl Fn(Grid) -> (f32, f32)) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for g in &self.want {
            if let Some(c) = self.glows.get(g) {
                let (loaded, ring) = share(*g);
                (g, crate::fade::step(loaded), crate::fade::step(ring), c.key).hash(&mut h);
            }
        }
        h.finish()
    }

    /// Take in a finished job's result, ignoring cells no longer within `limits.keeps`.
    fn take_found(&mut self, found: Found, limits: &Limits) {
        match found {
            Found::Cells(world, cells, stats) => {
                if Some(world) != self.world {
                    return;
                }
                self.stats.add(&stats);
                for (g, cell) in cells {
                    if self.centre.is_none_or(|c| limits.keeps(c, g)) {
                        self.add_cell(g, cell);
                    }
                }
            }
            Found::Models(unread) => {
                self.in_flight.clear();
                self.drain_models();
                self.models.take(Vec::new(), unread);
            }
        }
    }

    /// The next job of the scan, if any: the nearest cells not listed yet, a few at a time,
    /// then the models they asked for, a few at a time, at most [`Limits::models_per_scan`] in
    /// this scan. `cell_refs` gives a cell's references (copied on this thread).
    fn next_job(&mut self, limits: &Limits, cell_refs: impl Fn(Grid) -> Vec<u32>) -> Option<NextJob> {
        let missing: Vec<Grid> = self.want.iter().filter(|g| !self.cells.contains_key(g)).take(limits.cells_per_job).copied().collect();
        if !missing.is_empty() {
            return Some(NextJob::Cells(missing.into_iter().map(|g| (g, cell_refs(g))).collect()));
        }
        let room = limits.models_per_scan.saturating_sub(self.scan_models).min(MODELS_PER_JOB);
        let models = self.models.next_batch(room);
        (!models.is_empty()).then_some(NextJob::Models(models))
    }
}

pub struct DistantLightsPlugin;

impl Plugin for DistantLightsPlugin {
    fn build(&self, app: &mut App) {
        nvf_terrain::shaders::distant_lights(app);
        app.add_plugins(MaterialPlugin::<GlowMaterial>::default())
            .init_resource::<DistantLights>()
            .add_systems(Update, update.after(crate::fade::fade_cells))
            .add_systems(Last, report);
    }
}

type WorldViews<'w> = (Option<Res<'w, Streamer>>, Option<Res<'w, crate::full_detail::FullDetailRing>>, Option<Res<'w, crate::distant_objects::DistantState>>);

#[allow(clippy::too_many_arguments)]
fn update(
    mut commands: Commands,
    graphics: Option<Res<Graphics>>,
    world: Option<Res<WorldData>>,
    (streamer, ring, distant): WorldViews,
    sky: Option<Res<SkyState>>,
    sim: Option<Res<nvf_play::sim::SimState>>,
    data: Option<Res<nvf_assets::GameData>>,
    time: Res<Time>,
    mut state: ResMut<DistantLights>,
    root: Query<Entity, With<WorldRoot>>,
    camera: Query<&GlobalTransform, crate::fly::WorldCamera>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<GlowMaterial>>,
) {
    let st = &mut *state;
    let limits = Limits::active();
    let wanted = graphics.as_deref().is_some_and(|g| g.distant_lights);
    if wanted != st.on {
        st.on = wanted;
        if wanted {
            st.ever_on = true;
            info!("distant lights: on (reach {} cells, cap {})", limits.reach_cells, limits.cap);
        } else {
            st.clear(&mut commands);
            st.stop_scan();
            info!("distant lights: off");
        }
    }
    if !wanted {
        return;
    }
    let (Some(world), Some(streamer)) = (world, streamer) else { return };
    if streamer.interior.is_some() {
        if st.entity.is_some() || st.centre.is_some() || st.job.is_some() {
            st.clear(&mut commands);
            st.stop_scan();
        }
        return;
    }
    if st.world != Some(world.world) {
        if let Some(e) = st.reset_for_world(world.world) {
            commands.entity(e).despawn();
        }
    }
    // Checked before any job starts this frame, so a job that read the old markers is
    // stopped at the latest in the frame after the change.
    let markers = crate::world::script_markers_generation();
    if markers != st.markers {
        st.relist_for_markers(markers);
    }
    // By day nothing is listed, checked or built; the mesh is hidden and a scan stopped.
    let physical = nvf_assets::authored::physical_pbr();
    let elevation = sky.as_deref().map_or(90.0, |s| s.sun_elevation());
    let overcast = sky.as_deref().map_or(0.0, sky_overcast);
    let night = if physical { night_share_with_overcast(elevation, overcast) } else { night_share(elevation) };
    let hide = night <= 0.0;
    if let Some(e) = st.entity {
        if hide != st.hidden {
            st.hidden = hide;
            commands.entity(e).insert(if hide { Visibility::Hidden } else { Visibility::Inherited });
        }
    }
    if hide {
        if st.job.is_some() {
            st.stop_scan();
        }
        return;
    }
    let (Ok(root), Ok(cam)) = (root.single(), camera.single()) else { return };
    let eye = bevy_to_game(cam.translation());
    let forward = bevy_to_game(cam.translation() + cam.forward().as_vec3()) - eye;
    let c = cell_of(eye.x, eye.y);
    let traveled = streamer.travels != st.travels;
    if traveled {
        st.travels = streamer.travels;
    }
    if st.centre != Some(c) || traveled {
        let jumped = traveled || st.centre.is_some_and(|old| (old.0 - c.0).abs().max((old.1 - c.1).abs()) > limits.reach_cells / 2);
        st.centre = Some(c);
        st.want = limits.wanted_cells(c);
        let keep: HashSet<Grid> = st.want.iter().copied().collect();
        // Keep the lists of cells a little beyond the reach.
        let near = |g: &Grid| limits.keeps(c, *g);
        st.cells.retain(|g, _| near(g));
        st.lists.retain(|g, _| near(g));
        st.prune_model_cells();
        st.glows.retain(|g, _| keep.contains(g));
        st.pass.retain(|g| keep.contains(g));
        st.merging.retain(|g, _| keep.contains(g));
        // A check under way could publish into a cell no longer wanted.
        st.checking = None;
        st.built = None;
        st.scan_models = 0;
        if jumped {
            st.stop_scan();
            st.models.clear_pending();
            for cell in st.cells.values() {
                for s in &cell.statics {
                    st.models.ask(&s.model);
                }
            }
        }
    }
    // The scan: take in its job's result, then start its next job (one at a time, never
    // while a stopped one still runs).
    if let Some(task) = st.job.as_mut() {
        if let Some(found) = check_ready(task) {
            st.job = None;
            st.take_found(found, limits);
        }
    }
    st.drain_models();
    if st.job.is_none() && !st.busy.running() {
        // A stopped job may have put its last read in and ended since the drain above.
        st.drain_models();
        let next = st.next_job(limits, |g| cell_refs(&world, g));
        let (epoch, busy, started, at) = (st.epoch.clone(), st.busy.clone(), st.epoch.now(), world.world);
        st.job = match next {
            Some(NextJob::Cells(cells)) => {
                let (lo, schema, index): (&'static LoadOrder<'static>, &'static EsmSchema, &'static fnv_world::WorldIndex) = (world.lo, world.schema, world.index);
                let guard = busy.start();
                Some(nvf_assets::read_pool::read_pool().spawn(async move {
                    let _running = guard;
                    let mut stats = Stats::default();
                    let cells = list_cells(lo, schema, index, cells, &epoch, started, &mut stats);
                    Found::Cells(at, cells, stats)
                }))
            }
            // Without the game's files (no archives) no model is read: none glows.
            Some(NextJob::Models(models)) => {
                st.in_flight = models.clone();
                let (data, sink) = (data.as_deref().cloned(), st.sink.clone());
                let guard = busy.start();
                Some(nvf_assets::read_pool::read_pool().spawn(async move {
                    let _running = guard;
                    let unread = read_models(models, &epoch, started, |m| data.as_ref().and_then(|d| nvf_assets::model_glow::model_glow(d, m)), &sink);
                    Found::Models(unread)
                }))
            }
            None => None,
        };
    }
    // The lights present now: new cells at once, a pass over every cell every RECHECK_SECS,
    // both within CHECKS_PER_FRAME units a frame.
    st.since_check += time.delta_secs();
    if st.since_check >= RECHECK_SECS && st.pass.is_empty() {
        st.since_check = 0.0;
        st.pass = st.want.iter().rev().copied().collect();
    }
    let distant = distant.as_deref();
    let shows = |cell: Grid, l: &SourceLight| {
        let present = sim.as_deref().map_or(l.start_enabled, |s| s.present(l.form_id));
        present && !(!l.halo && distant.is_some_and(|d| d.is_full_drawn(cell, l.form_id)))
    };
    st.poll_merges();
    st.check_present(&shows, CHECKS_PER_FRAME);
    // The material: made once, its night share and weather turbidity kept current.
    let material = match &st.material {
        Some(h) => h.clone(),
        None => {
            let h = materials.add(GlowMaterial { params: GlowParams::at(night, overcast, limits) });
            st.night = night;
            st.turbidity = overcast;
            st.material = Some(h.clone());
            h
        }
    };
    if (night - st.night).abs() > 0.002 || (overcast - st.turbidity).abs() > 0.01 {
        st.night = night;
        st.turbidity = overcast;
        if let Some(mut m) = materials.get_mut(&material) {
            m.params = GlowParams::at(night, overcast, limits);
        }
    }
    // The mesh again when the centre, view octant, a cell's share or its present lights changed.
    let (grid, radius, settled) = (streamer.centre, streamer.radius, streamer.settled);
    let ring = ring.as_deref();
    let share = |g: Grid| {
        let loaded = streamer.cell_level(g);
        let ring_level = ring.and_then(|r| r.cells.get(&g)).map_or(0.0, |s| s.level);
        (cell_share_settled(g, loaded, grid, radius, settled), ring_cell_share_settled(g, loaded, ring_level, grid, radius, settled))
    };
    let total_candidates: usize = st.want.iter().filter_map(|g| st.glows.get(g).map(|cg| cg.glows.len())).sum();
    // Only key rebuilds on view heading when total candidates exceed the cap; under cap
    // every light is drawn regardless of camera yaw.
    let octant = if total_candidates > limits.cap { yaw_octant(forward) } else { 0 };
    let key = (c, octant, st.digest(share));
    if st.built != Some(key) {
        st.built = Some(key);
        let cells = st.want.iter().filter_map(|g| st.glows.get(g).map(|cg| (*g, cg.glows.as_slice(), share(*g))));
        let chosen = select_for_view(cells, eye, forward, limits.cap);
        st.stats.most_drawn = st.stats.most_drawn.max(chosen.len());
        let origin = Vec3::new(c.0 as f32 * CELL_SIZE, c.1 as f32 * CELL_SIZE, 0.0);
        if chosen.is_empty() {
            if let Some(e) = st.entity.take() {
                commands.entity(e).despawn();
            }
            st.mesh = None;
        } else {
            let macros = if physical { synthesize_macro_glows(&chosen, eye) } else { Vec::new() };
            let mut built = Some(glow_mesh_with_macros(&chosen, &macros, origin, physical));
            let reused = if let Some(mut m) = st.mesh.as_ref().and_then(|h| meshes.get_mut(h)) {
                *m = built.take().expect("set above");
                true
            } else {
                false
            };
            if let Some(m) = built {
                st.mesh = Some(meshes.add(m));
            }
            let mesh_handle = st.mesh.clone().expect("set above");
            match st.entity {
                Some(e) if reused => {
                    commands.entity(e).insert(Transform::from_translation(origin));
                }
                Some(e) => {
                    commands.entity(e).insert((Mesh3d(mesh_handle), Transform::from_translation(origin)));
                }
                None => {
                    let e = commands
                        .spawn((
                            Name::new("Distant lights"),
                            Mesh3d(mesh_handle),
                            MeshMaterial3d(material),
                            Transform::from_translation(origin),
                            Visibility::Inherited,
                            NoFrustumCulling,
                            NotShadowCaster,
                            NotShadowReceiver,
                            ChildOf(root),
                        ))
                        .id();
                    st.entity = Some(e);
                    st.hidden = false;
                }
            }
        }
    }
}

fn report(mut exit: MessageReader<AppExit>, state: Res<DistantLights>) {
    if exit.read().last().is_some() && state.ever_on {
        let mut s = state.stats;
        (s.models_read, s.glow_models) = state.models.counts();
        info!("{}", s.summary());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::mesh::VertexAttributeValues;

    fn light(id: u32, pos: [f32; 3], strength: f32) -> SourceLight {
        SourceLight { form_id: id, pos, color: [1.0, 0.5, 0.25], radius: 512.0, strength, motion: 0, start_enabled: true, shaft: None, halo: true, in_ring: false }
    }

    fn data(flags: u32) -> LightData {
        LightData { radius: 256.0, color: [255, 128, 0], flags, falloff_exponent: 1.0, fov: 90.0, fade: 1.0 }
    }

    #[test]
    fn negative_off_dark_and_radiusless_lights_give_no_glow() {
        let s = source_light(7, [1.0, 2.0, 3.0], &data(0), Some(64.0), true).expect("a plain light");
        assert_eq!((s.radius, s.color, s.motion, s.start_enabled), (320.0, [1.0, 128.0 / 255.0, 0.0], 0, true));
        assert_eq!(source_light(7, [0.0; 3], &data(light_flags::NEGATIVE), None, true), Err(Skip::NegativeOff));
        assert_eq!(source_light(7, [0.0; 3], &data(light_flags::OFF_BY_DEFAULT), None, true), Err(Skip::NegativeOff));
        assert_eq!(source_light(7, [0.0; 3], &data(0), Some(-300.0), true), Err(Skip::NoRadius));
        assert_eq!(source_light(7, [0.0; 3], &LightData { color: [0; 3], ..data(0) }, None, true), Err(Skip::NoColour));
        assert_eq!(source_light(7, [0.0; 3], &LightData { fade: 0.0, ..data(0) }, None, true), Err(Skip::NoColour));
        assert_eq!(source_light(7, [0.0; 3], &data(light_flags::FLICKER), None, true).unwrap().motion, 1);
        assert_eq!(source_light(7, [0.0; 3], &data(1 << 7), None, true).unwrap().motion, 2, "pulse");
        assert_eq!(source_light(7, [0.0; 3], &LightData { fade: 5.0, ..data(0) }, None, true).unwrap().strength, 2.0);
        // Disabled at the start: listed, with that state.
        assert!(!source_light(7, [0.0; 3], &data(0), None, false).unwrap().start_enabled);
    }

    #[test]
    fn lights_close_together_merge_and_far_ones_stay_apart() {
        let lights = [light(1, [0.0, 0.0, 0.0], 1.0), light(2, [100.0, 0.0, 0.0], 1.0), light(3, [1000.0, 0.0, 0.0], 1.0)];
        let glows = merge(&lights, MERGE_DISTANCE);
        assert_eq!(glows.len(), 2);
        let pair = glows.iter().find(|g| g.pos[0] < 500.0).unwrap();
        assert_eq!(pair.pos, [50.0, 0.0, 0.0], "the mean of the two");
        assert_eq!(pair.strength, 2.0);
        // Many lamps in one place are held to MERGED_MAX.
        let crowd: Vec<SourceLight> = (0..10).map(|i| light(i, [i as f32, 0.0, 0.0], 1.0)).collect();
        let one = merge(&crowd, MERGE_DISTANCE);
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].strength, MERGED_MAX);
        assert!(merge(&[], MERGE_DISTANCE).is_empty());
        // Across a bucket edge (192 / 191.9 sit in different buckets) and at negative
        // coordinates: still one glow.
        let edge = merge(&[light(1, [191.0, -5.0, 0.0], 1.0), light(2, [193.0, 5.0, 0.0], 1.0)], MERGE_DISTANCE);
        assert_eq!(edge.len(), 1);
        let negative = merge(&[light(1, [-10.0, -10.0, 0.0], 1.0), light(2, [10.0, 10.0, 0.0], 1.0)], MERGE_DISTANCE);
        assert_eq!(negative.len(), 1);
    }

    /// The bucket grid gives what the plain search over every glow gave: a line of lights
    /// 150 apart (each within reach of the glow before it as it moves) and a scatter.
    #[test]
    fn the_bucket_merge_matches_a_plain_search() {
        fn plain(lights: &[SourceLight], within: f32) -> Vec<Glow> {
            let mut order: Vec<&SourceLight> = lights.iter().collect();
            let w = |l: &SourceLight| l.strength * l.color.iter().copied().fold(0.0, f32::max) * half_size(l.radius);
            order.sort_by(|a, b| w(b).total_cmp(&w(a)).then(a.form_id.cmp(&b.form_id)));
            let mut sums: Vec<(Vec3, Vec3, f32)> = Vec::new();
            let mut out: Vec<Glow> = Vec::new();
            for l in order {
                let p = Vec3::from_array(l.pos);
                match out.iter().position(|g| Vec3::from_array(g.pos).distance(p) < within) {
                    Some(i) => {
                        let s = &mut sums[i];
                        s.0 += p * l.strength;
                        s.1 += Vec3::from_array(l.color) * l.strength;
                        s.2 += l.strength;
                        let g = &mut out[i];
                        g.pos = (s.0 / s.2).to_array();
                        g.color = (s.1 / s.2).to_array();
                        g.radius = g.radius.max(l.radius);
                        g.strength = s.2.min(MERGED_MAX);
                    }
                    None => {
                        sums.push((p * l.strength, Vec3::from_array(l.color) * l.strength, l.strength));
                        out.push(Glow { pos: l.pos, color: l.color, radius: l.radius, strength: l.strength, motion: l.motion, seed: seed(l.form_id), shaft: None, halo: l.halo, in_ring: l.in_ring });
                    }
                }
            }
            out
        }
        let line: Vec<SourceLight> = (0..20).map(|i| light(i, [i as f32 * 150.0, 0.0, 0.0], 1.0 + (i % 3) as f32 * 0.1)).collect();
        assert_eq!(merge(&line, MERGE_DISTANCE), plain(&line, MERGE_DISTANCE));
        let scatter: Vec<SourceLight> = (0..200u32)
            .map(|i| {
                let h = i.wrapping_mul(2_654_435_761);
                light(i, [(h % 4096) as f32, ((h >> 12) % 4096) as f32, 0.0], 0.5 + (h % 7) as f32 * 0.1)
            })
            .collect();
        assert_eq!(merge(&scatter, MERGE_DISTANCE), plain(&scatter, MERGE_DISTANCE));
    }

    fn glow(x: f32, strength: f32) -> Glow {
        Glow { pos: [x, 0.0, 0.0], color: [1.0; 3], radius: 512.0, strength, motion: 0, seed: 0.0, shaft: None, halo: true, in_ring: false }
    }

    #[test]
    fn the_cap_keeps_the_nearest_and_brightest() {
        let a = [glow(10_000.0, 1.0), glow(40_000.0, 1.0)];
        let b = [glow(-20_000.0, 2.0), glow(-45_000.0, 0.1)];
        let chosen = select([((2, 0), &a[..], (1.0, 1.0)), ((-5, 0), &b[..], (1.0, 1.0))], Vec3::ZERO, 2);
        assert_eq!(chosen.len(), 2);
        assert_eq!(chosen[0].pos[0], 10_000.0, "nearest first");
        assert_eq!(chosen[1].pos[0], -20_000.0, "a brighter light further away before a dimmer nearer one");
        assert_eq!(select([((2, 0), &a[..], (1.0, 1.0))], Vec3::ZERO, 10).len(), 2, "under the cap all are drawn");
        assert!(select([((2, 0), &a[..], (1.0, 1.0))], Vec3::ZERO, 0).is_empty());
        // The partial selection gives the same as a full sort and truncate.
        let many: Vec<Glow> = (0..500).map(|i| glow(5_000.0 + (i * 7919 % 40_000) as f32, 0.2 + (i % 5) as f32 * 0.3)).collect();
        let picked = select([((1, 0), &many[..], (1.0, 1.0))], Vec3::ZERO, 40);
        let mut all: Vec<Glow> = many.clone();
        all.sort_by(|x, y| (y.weight() / (y.pos[0] * y.pos[0] + CELL_SIZE * CELL_SIZE)).total_cmp(&(x.weight() / (x.pos[0] * x.pos[0] + CELL_SIZE * CELL_SIZE))).then(x.pos[0].total_cmp(&y.pos[0])));
        assert_eq!(picked, all[..40].to_vec());
    }

    #[test]
    fn loaded_cells_hand_over_and_the_loaded_grid_gives_none() {
        let a = [glow(10_000.0, 1.0)];
        let centre = Some((0, 0));
        // Outside the grid (radius 2): as the cell's fade level leaves.
        assert_eq!(cell_share((5, 0), 0.0, centre, 2), 1.0);
        assert_eq!(cell_share((5, 0), 0.25, centre, 2), 0.75, "a cell still drawn dims its glows");
        assert_eq!(cell_share((5, 0), 1.0, centre, 2), 0.0, "a fully drawn cell draws its own lights");
        // Inside it: none, loaded or not yet (pending).
        assert_eq!(cell_share((2, -2), 0.0, centre, 2), 0.0, "a pending cell in the grid gives no glow");
        assert_eq!(cell_share((1, 0), 0.5, centre, 2), 0.0);
        assert!(in_loaded_grid((-2, 2), centre, 2) && !in_loaded_grid((3, 0), centre, 2));
        assert!(!in_loaded_grid((0, 0), None, 2), "no grid loaded: nothing inside it");
        let s = cell_share((5, 0), 0.25, centre, 2);
        let half = select([((5, 0), &a[..], (s, s))], Vec3::ZERO, CAP);
        assert_eq!(half[0].strength, 0.75);
        let z = cell_share((1, 0), 0.0, centre, 2);
        assert!(select([((1, 0), &a[..], (z, z))], Vec3::ZERO, CAP).is_empty());
    }

    /// #5036: model-glow sources drawn by the full-detail ring hand over with the ring's
    /// fade level, while placed LIGH sources stay until their cell loads; the two never
    /// merge together at the same lamp post, and a ring fade step moves the mesh digest.
    #[test]
    fn ring_models_hand_over_to_full_detail_ring_while_placed_lights_stay() {
        let centre = Some((0, 0));
        // Ring cell at (3, 0) outside the loaded 5 x 5 (radius 2).
        assert_eq!(ring_cell_share((3, 0), 0.0, 0.0, centre, 2), 1.0, "ring off");
        assert_eq!(ring_cell_share((3, 0), 0.0, 0.25, centre, 2), 0.75, "ring fading in");
        assert_eq!(ring_cell_share((3, 0), 0.0, 1.0, centre, 2), 0.0, "ring at rest");
        assert_eq!(ring_cell_share((3, 0), 0.5, 1.0, centre, 2), 0.0, "ring standing by under a loaded hysteresis cell");
        assert_eq!(ring_cell_share((3, 0), 0.75, 0.0, centre, 2), 0.25, "loaded hysteresis without ring");
        assert_eq!(ring_cell_share((2, 0), 0.0, 0.0, centre, 2), 0.0, "inside loaded grid");
        // A placed light and a ring-drawn lamp static at the same spot stay distinct through merge.
        let placed = light(1, [12_500.0, 100.0, 0.0], 1.0);
        let bulb = SourceLight { form_id: 2, halo: false, in_ring: true, ..light(2, [12_500.0, 100.0, 0.0], 1.0) };
        let merged = merge(&[placed, bulb], MERGE_DISTANCE);
        assert_eq!(merged.len(), 2, "LIGH and ring-drawn static never merge together");
        assert_eq!(merged.iter().filter(|g| g.in_ring).count(), 1);
        assert_eq!(merged.iter().filter(|g| !g.in_ring).count(), 1);
        // Ring at rest: the static glow drops out while the placed LIGH stays at full strength.
        let rest_shares = (cell_share((3, 0), 0.0, centre, 2), ring_cell_share((3, 0), 0.0, 1.0, centre, 2));
        let chosen = select([((3, 0), merged.as_slice(), rest_shares)], Vec3::ZERO, CAP);
        assert_eq!(chosen.len(), 1);
        assert!(!chosen[0].in_ring && chosen[0].strength == 1.0);
        // Ring at 0.25: static glow dims to 0.75 while placed LIGH keeps 1.0.
        let fade_shares = (cell_share((3, 0), 0.0, centre, 2), ring_cell_share((3, 0), 0.0, 0.25, centre, 2));
        let fading = select([((3, 0), merged.as_slice(), fade_shares)], Vec3::ZERO, CAP);
        assert_eq!(fading.len(), 2);
        assert_eq!(fading.iter().find(|g| g.in_ring).unwrap().strength, 0.75);
        assert_eq!(fading.iter().find(|g| !g.in_ring).unwrap().strength, 1.0);
        // Digest follows the ring fade step so the mesh rebuilds as ring cells fade.
        let mut st = DistantLights { want: vec![(3, 0)], ..default() };
        st.glows.insert((3, 0), CellGlows { glows: merged, key: 42 });
        let d0 = st.digest(|_| (1.0, 1.0));
        let d1 = st.digest(|_| (1.0, 0.5));
        let d2 = st.digest(|_| (1.0, 0.0));
        assert!(d0 != d1 && d1 != d2 && d0 != d2);
    }

    /// #5038: walking across a cell from one edge to the opposite edge never brings a cell
    /// inside `reach_units()` before it is already listed in `wanted_cells(c)`, with either
    /// set of limits.
    #[test]
    fn wanted_cells_covers_reach_from_every_corner_of_the_camera_cell() {
        for limits in [Limits::DISPLAY, Limits::PHYSICAL] {
            for c in [(0, 0), (-17, 5)] {
                let want: HashSet<Grid> = limits.wanted_cells(c).into_iter().collect();
                let base = Vec2::new(c.0 as f32 * CELL_SIZE, c.1 as f32 * CELL_SIZE);
                for fx in [0.001, 0.5, 0.999] {
                    for fy in [0.001, 0.5, 0.999] {
                        let eye = base + Vec2::new(fx * CELL_SIZE, fy * CELL_SIZE);
                        for g in crate::treelod::cells_within(eye, limits.reach_units()) {
                            assert!(want.contains(&g), "cell {g:?} within reach from {eye:?} inside {c:?} missing from wanted_cells ({limits:?})");
                        }
                    }
                }
            }
        }
    }

    /// The two sets of limits: the display values are the module's constants, the Physical
    /// set doubles the reach; the wanted cells reach as far as each set says and no farther.
    #[test]
    fn limits_sets_and_their_wanted_cells() {
        assert_eq!(Limits::DISPLAY, Limits { reach_cells: REACH_CELLS, cap: CAP, peak: PEAK, far_floor: FAR_FLOOR, cells_per_job: CELLS_PER_JOB, models_per_scan: MODELS_PER_SCAN });
        assert_eq!((Limits::DISPLAY.reach_cells, Limits::DISPLAY.cap), (12, 400));
        assert_eq!(Limits::PHYSICAL, Limits { reach_cells: 24, cap: 1400, peak: 4.8, far_floor: PHYSICAL_FAR_FLOOR, cells_per_job: 64, models_per_scan: 2048 });
        // The tests run without Physical lighting fixed for the run.
        assert_eq!(*Limits::active(), Limits::DISPLAY);
        let mut counts = Vec::new();
        for limits in [Limits::DISPLAY, Limits::PHYSICAL] {
            let c = (3, -4);
            let want = limits.wanted_cells(c);
            assert_eq!(want[0], c, "nearest first: the camera's own cell");
            let unique: HashSet<Grid> = want.iter().copied().collect();
            assert_eq!(unique.len(), want.len(), "no cell twice");
            let farthest = want.iter().map(|g| (g.0 - c.0).abs().max((g.1 - c.1).abs())).max().unwrap();
            // Reach plus half a cell's diagonal from the cell's centre: one cell more on an axis.
            assert_eq!(farthest, limits.reach_cells + 1, "{limits:?}");
            // About the disc's area in cells (r = reach + 0.707 cells, plus the cells it cuts).
            let r = limits.reach_cells as f32 + std::f32::consts::FRAC_1_SQRT_2;
            let area = std::f32::consts::PI * r * r;
            assert!((want.len() as f32) > area && (want.len() as f32) < area * 1.35, "{} cells for {limits:?}", want.len());
            counts.push(want.len());
        }
        assert!(counts[1] > counts[0] * 3, "the Physical reach lists about four times the cells: {counts:?}");
    }

    /// The lists kept around the camera reach three cells beyond each set's reach.
    #[test]
    fn lists_are_kept_three_cells_beyond_the_reach() {
        for limits in [Limits::DISPLAY, Limits::PHYSICAL] {
            let c = (-5, 7);
            let r = limits.reach_cells + KEEP_BEYOND_CELLS;
            assert!(limits.keeps(c, c));
            assert!(limits.keeps(c, (c.0 + r, c.1 - r)), "the corner of the kept square");
            assert!(!limits.keeps(c, (c.0 + r + 1, c.1)), "one beyond on x");
            assert!(!limits.keeps(c, (c.0, c.1 - r - 1)), "one beyond on y");
        }
        assert!(Limits::PHYSICAL.keeps((0, 0), (27, 0)) && !Limits::DISPLAY.keeps((0, 0), (27, 0)));
        assert!(Limits::DISPLAY.keeps((0, 0), (15, 0)) && !Limits::DISPLAY.keeps((0, 0), (16, 0)));
    }

    /// Each set's cap holds: of more glows than the cap, the cap are drawn.
    #[test]
    fn select_honours_each_cap() {
        let many: Vec<Glow> = (0..1600).map(|i| glow(1_000.0 + i as f32 * 10.0, 1.0)).collect();
        for limits in [Limits::DISPLAY, Limits::PHYSICAL] {
            let chosen = select([((0, 0), many.as_slice(), (1.0, 1.0))], Vec3::ZERO, limits.cap);
            assert_eq!(chosen.len(), limits.cap, "{limits:?}");
            // The nearest are the ones kept.
            assert_eq!(chosen[0].pos[0], 1_000.0);
            assert!(chosen.iter().all(|g| g.pos[0] < 1_000.0 + limits.cap as f32 * 10.0));
        }
    }

    /// The shader's fade band follows each set's reach: the last FADE_CELLS cells before it.
    #[test]
    fn glow_params_fade_band_follows_the_reach() {
        for limits in [Limits::DISPLAY, Limits::PHYSICAL] {
            let p = GlowParams::at(0.5, 0.25, &limits);
            let reach = limits.reach_units();
            assert_eq!(p.shape.z, reach, "{limits:?}");
            assert!(p.shape.y < p.shape.z);
            assert_eq!(p.shape.z - p.shape.y, FADE_CELLS * CELL_SIZE);
            assert_eq!(p.shape.x, 0.5 * limits.peak);
            assert_eq!(p.extra.x, limits.far_floor);
            assert_eq!((p.atmo.x, p.atmo.y), (0.5, 0.25));
        }
        assert_eq!(GlowParams::at(1.0, 0.0, &Limits::PHYSICAL).shape.z, 24.0 * CELL_SIZE);
        assert_eq!(GlowParams::at(1.0, 0.0, &Limits::DISPLAY).shape.z, 12.0 * CELL_SIZE);
    }

    /// Review #3013: one light disabled and another enabled between two checks leaves the
    /// count the same; the key and the glows still follow.
    #[test]
    fn swapping_lights_of_the_same_count_is_seen() {
        let list = [light(1, [0.0; 3], 1.0), light(2, [3000.0, 0.0, 0.0], 1.0)];
        let (a, ka) = present_lights(&list, |l| l.form_id == 1);
        let (b, kb) = present_lights(&list, |l| l.form_id == 2);
        assert_eq!((a.len(), b.len()), (1, 1));
        assert_ne!(ka, kb);
        let mut st = DistantLights { want: vec![(0, 0)], ..default() };
        st.lists.insert((0, 0), Arc::new(list.to_vec()));
        st.check_present(&|_, l: &SourceLight| l.form_id == 1, usize::MAX);
        let before = st.digest(|_| (1.0, 1.0));
        assert_eq!(st.glows[&(0, 0)].glows[0].pos, [0.0; 3]);
        st.pass = vec![(0, 0)];
        st.check_present(&|_, l: &SourceLight| l.form_id == 2, usize::MAX);
        assert_eq!(st.glows[&(0, 0)].glows.len(), 1);
        assert_eq!(st.glows[&(0, 0)].glows[0].pos, [3000.0, 0.0, 0.0], "B drawn, A gone");
        assert_ne!(st.digest(|_| (1.0, 1.0)), before, "the mesh is rebuilt");
    }

    /// Review #3013: a light disabled at the start stays listed; without a simulation it
    /// shows its start state, and once the simulation enables it, it shows.
    #[test]
    fn a_light_disabled_at_the_start_shows_once_enabled() {
        let off = SourceLight { start_enabled: false, ..light(9, [0.0; 3], 1.0) };
        let mut st = DistantLights { want: vec![(0, 0)], ..default() };
        st.lists.insert((0, 0), Arc::new(vec![off]));
        let start = |_: Grid, l: &SourceLight| l.start_enabled;
        st.check_present(&start, usize::MAX);
        assert!(st.glows[&(0, 0)].glows.is_empty(), "not shown at the start");
        let mut enabled = HashSet::new();
        enabled.insert(9u32);
        st.pass = vec![(0, 0)];
        st.check_present(&|_, l: &SourceLight| enabled.contains(&l.form_id), usize::MAX);
        assert_eq!(st.glows[&(0, 0)].glows.len(), 1, "a script enabled it");
    }

    /// The present-state checks are a hard bound: never more than the budget in a frame, a
    /// cell resumed inside where the budget ran out; a cell with more lights than the
    /// budget is checked over frames and merged alone.
    #[test]
    fn checks_are_sliced() {
        let mut st = DistantLights { want: vec![(0, 0), (1, 0), (2, 0)], ..default() };
        for (g, n) in [((0, 0), 10), ((1, 0), 10), ((2, 0), 40)] {
            st.lists.insert(g, Arc::new((0..n).map(|i| light(i, [g.0 as f32 * 4096.0 + i as f32 * 300.0, 0.0, 0.0], 1.0)).collect()));
        }
        let all = |_: Grid, _: &SourceLight| true;
        let mut frames = 0;
        let start = std::time::Instant::now();
        while st.glows.len() < 3 {
            st.poll_merges();
            let used = st.check_present(&all, 15);
            assert!(used <= 15, "frame {frames}: {used} over the budget");
            frames += 1;
            // The merge runs on the process-wide async pool, which every test in this binary
            // shares: on a busy runner it can wait behind other tests' work for longer than
            // 10,000 yields (#7906), so the bound is the clock's, not a count of frames.
            assert!(start.elapsed() < MERGE_WAIT, "stuck after {frames} frames");
            if !st.merging.is_empty() {
                std::thread::yield_now();
            }
        }
        assert!(frames >= 5, "{frames} frames: 60 lights and their merges do not fit in fewer at 15 a frame");
        // The big cell (40 present lights over a budget of 15) was merged on a worker.
        assert_eq!(st.glows[&(2, 0)].glows.len(), 40);
        assert!(st.checking.is_none() && st.merging.is_empty());
    }

    /// The bound holds when a large cell's check ends on the frame's last unit: its merge is
    /// handed on in the next frame (15 units: 1 to start, 14 + 15 checks, then the hand-on).
    #[test]
    fn a_large_merge_waits_when_the_budget_is_spent() {
        let mut st = DistantLights { want: vec![(0, 0)], ..default() };
        st.lists.insert((0, 0), Arc::new((0..29).map(|i| light(i, [i as f32 * 300.0, 0.0, 0.0], 1.0)).collect()));
        let all = |_: Grid, _: &SourceLight| true;
        assert_eq!(st.check_present(&all, 15), 15);
        assert_eq!(st.check_present(&all, 15), 15, "checked whole on the last unit: no hand-on in this frame");
        assert!(st.merging.is_empty());
        assert_eq!(st.check_present(&all, 15), 1);
        assert!(st.merging.contains_key(&(0, 0)));
    }

    fn pending(glows: Vec<Glow>) -> Task<Vec<Glow>> {
        bevy::tasks::AsyncComputeTaskPool::get_or_init(bevy::tasks::TaskPool::default).spawn(async move { glows })
    }

    /// How long a test waits for merges on the shared async pool before calling them stuck
    /// (#7906: a count of yields ran out on a busy CI runner).
    const MERGE_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

    fn settle(st: &mut DistantLights) {
        let start = std::time::Instant::now();
        while start.elapsed() < MERGE_WAIT {
            st.poll_merges();
            if st.merging.is_empty() {
                return;
            }
            std::thread::yield_now();
        }
        panic!("merges never finished");
    }

    /// A merge superseded by a newer check of its cell never lands, and one for a cell no
    /// longer wanted is not published.
    #[test]
    fn superseded_and_dropped_merges_are_not_published() {
        let mut st = DistantLights { want: vec![(0, 0)], ..default() };
        st.lists.insert((0, 0), Arc::new((0..3).map(|i| light(i, [i as f32 * 300.0, 0.0, 0.0], 1.0)).collect()));
        st.merging.insert((0, 0), (1, pending(vec![glow(9.0, 1.0)])));
        st.pass = vec![(0, 0)];
        st.check_present(&|_: Grid, _: &SourceLight| true, 100);
        assert!(st.merging.is_empty(), "the newer check dropped the old merge");
        settle(&mut st);
        assert_eq!(st.glows[&(0, 0)].glows.len(), 3, "the newer result stays");
        st.merging.insert((5, 5), (2, pending(vec![glow(9.0, 1.0)])));
        settle(&mut st);
        assert!(!st.glows.contains_key(&(5, 5)), "a cell no longer wanted gets no glows");
    }

    /// A cell's sources replaced while it is being checked (a model read) are checked again
    /// from the start.
    #[test]
    fn a_check_restarts_when_its_cell_changes() {
        let mut st = DistantLights { want: vec![(0, 0)], ..default() };
        st.lists.insert((0, 0), Arc::new((0..10).map(|i| light(i, [i as f32 * 300.0, 0.0, 0.0], 1.0)).collect()));
        let all = |_: Grid, _: &SourceLight| true;
        st.check_present(&all, 5);
        assert!(st.checking.is_some());
        st.lists.insert((0, 0), Arc::new((0..3).map(|i| light(100 + i, [i as f32 * 300.0, 0.0, 0.0], 1.0)).collect()));
        st.check_present(&all, 100);
        assert_eq!(st.glows[&(0, 0)].glows.len(), 3);
    }

    /// A worldspace change drops everything listed for the last one.
    #[test]
    fn a_world_change_clears_the_lists() {
        let mut st = DistantLights { world: Some(1), want: vec![(0, 0)], centre: Some((0, 0)), built: Some(((0, 0), 0, 7)), pass: vec![(0, 0)], ..default() };
        st.lists.insert((0, 0), Arc::new(vec![light(1, [0.0; 3], 1.0)]));
        st.models.ask(&Arc::from("meshes\\pending.nif"));
        st.check_present(&|_: Grid, _: &SourceLight| true, usize::MAX);
        assert!(st.reset_for_world(2).is_none());
        assert_eq!(st.world, Some(2));
        assert!(st.lists.is_empty() && st.glows.is_empty() && st.want.is_empty() && st.pass.is_empty() && st.cells.is_empty());
        assert!(st.centre.is_none() && st.built.is_none() && st.job.is_none() && st.checking.is_none() && st.mesh.is_none());
        assert_eq!(st.models.waiting(), 0, "pending model reads from the previous worldspace are cleared");
    }

    #[test]
    fn sizes_and_fades() {
        assert_eq!(half_size(512.0), 256.0);
        assert_eq!(half_size(10.0), MIN_HALF);
        assert_eq!(half_size(4096.0), MAX_HALF);
        let reach = Limits::DISPLAY.reach_units();
        assert_eq!(reach_fade(0.0, reach), 1.0);
        assert_eq!(reach_fade(reach - FADE_CELLS * CELL_SIZE, reach), 1.0);
        assert_eq!(reach_fade(reach, reach), 0.0);
        let mid = reach_fade(reach - CELL_SIZE, reach);
        assert!(mid > 0.4 && mid < 0.6, "{mid}");
        // Near: the glow's own size and all its light; far: two pixels, less light per pixel.
        assert_eq!(drawn_size(128.0, 10.0, 10.0), (128.0, 1.0));
        let (h, share) = drawn_size(64.0, 128.0, 128.0);
        assert_eq!((h, share), (256.0, FAR_FLOOR), "a sixteenth of the light per pixel, held to the floor");
        let (h, share) = drawn_size(100.0, 52.0, 52.0);
        assert_eq!(h, 104.0);
        assert!((share - (100.0f32 / 104.0).powi(2)).abs() < 1e-6);
        assert_eq!(drawn_size(10.0, 1000.0, 1000.0).1, FAR_FLOOR);
        // Under an upscaler the floor is in output pixels, and never under a render pixel.
        assert_eq!(drawn_size(10.0, 100.0, 150.0).0, 200.0, "two output pixels");
        assert_eq!(drawn_size(10.0, 100.0, 300.0).0, 300.0, "one render pixel at a third of the size");
        assert_eq!(night_share(-30.0), 1.0);
        assert_eq!(night_share(45.0), 0.0);
        let dusk = night_share(1.0);
        assert!(dusk > 0.0 && dusk < 1.0);
        assert!(night_share_with_overcast(6.0, 1.0) > 0.0 && night_share_with_overcast(6.0, 0.0) == 0.0, "overcast biases dusk onset earlier");
        let p = GlowParams::at(1.0, 0.0, &Limits::DISPLAY);
        assert_eq!((p.shape.x, p.shape.z, p.extra.x, p.extra.z), (PEAK, reach, FAR_FLOOR, MIN_RENDER_PIXELS));
    }

    #[test]
    fn mesh_layout() {
        let glows = [Glow { motion: 2, seed: 0.5, ..glow(5000.0, 0.5) }];
        let m = glow_mesh(&glows, Vec3::new(4096.0, 0.0, 0.0));
        assert_eq!(m.count_vertices(), 4);
        assert_eq!(m.indices().unwrap().len(), 6);
        let Some(VertexAttributeValues::Float32x3(p)) = m.attribute(Mesh::ATTRIBUTE_POSITION) else { panic!() };
        assert!(p.iter().all(|v| *v == [904.0, 0.0, 0.0]), "Display-value lighting: at the light");
        // Physical lighting raises a placed light's card (a halo, no shaft) and nothing else.
        let lifted = glow_mesh_with_macros(&glows, &[], Vec3::new(4096.0, 0.0, 0.0), true);
        let Some(VertexAttributeValues::Float32x3(lp)) = lifted.attribute(Mesh::ATTRIBUTE_POSITION) else { panic!() };
        assert!(lp.iter().all(|v| *v == [904.0, 0.0, LOW_LIGHT_LIFT]));
        let round = [Glow { halo: false, ..glow(5000.0, 0.5) }];
        let unlifted = glow_mesh_with_macros(&round, &[], Vec3::new(4096.0, 0.0, 0.0), true);
        let Some(VertexAttributeValues::Float32x3(rp)) = unlifted.attribute(Mesh::ATTRIBUTE_POSITION) else { panic!() };
        assert!(rp.iter().all(|v| *v == [904.0, 0.0, 0.0]), "a static's round glow is not raised");
        let Some(VertexAttributeValues::Float32x2(s)) = m.attribute(Mesh::ATTRIBUTE_UV_1) else { panic!() };
        // Half size from the radius (512 × SIZE_PER_RADIUS), motion 2 + phase 0.5.
        assert_eq!(s[0], [half_size(512.0), 2.5]);
        assert_eq!(s[0][0], 256.0);
        let Some(VertexAttributeValues::Float32x4(c)) = m.attribute(Mesh::ATTRIBUTE_COLOR) else { panic!() };
        assert_eq!(c[0], [1.0, 1.0, 1.0, 0.5]);
        // A placed light's round card: no offset, the halo kind.
        let Some(VertexAttributeValues::Float32x3(o)) = m.attribute(Mesh::ATTRIBUTE_NORMAL) else { panic!() };
        assert_eq!(o[0], [0.0; 3]);
        let Some(VertexAttributeValues::Float32x4(k)) = m.attribute(Mesh::ATTRIBUTE_TANGENT) else { panic!() };
        assert_eq!(k[0], [0.0, 0.0, 1.0, CARD_HALO]);
    }

    fn beam() -> Segment {
        Segment { a: [0.0, 0.0, 1000.0], b: [0.0, 2000.0, 1000.0], width_a: 20.0, width_b: 400.0, directed: true }
    }

    /// A shaft's card: centred at the segment's middle, the half vector to its bright end,
    /// its half widths, its light per pixel and the directed kind.
    #[test]
    fn shaft_mesh_layout() {
        let g = Glow { shaft: Some(beam()), halo: false, radius: 4000.0, ..glow(0.0, 1.0) };
        let m = glow_mesh(&[g], Vec3::ZERO);
        let Some(VertexAttributeValues::Float32x3(p)) = m.attribute(Mesh::ATTRIBUTE_POSITION) else { panic!() };
        assert_eq!(p[0], [0.0, 1000.0, 1000.0]);
        let Some(VertexAttributeValues::Float32x3(o)) = m.attribute(Mesh::ATTRIBUTE_NORMAL) else { panic!() };
        assert_eq!(o[0], [0.0, -1000.0, 0.0]);
        let Some(VertexAttributeValues::Float32x4(k)) = m.attribute(Mesh::ATTRIBUTE_TANGENT) else { panic!() };
        assert_eq!((k[0][0], k[0][1], k[0][3]), (10.0, 200.0, CARD_SHAFT_DIRECTED));
        assert!((k[0][2] - shaft_factor(4000.0, &beam())).abs() < 1e-6);
    }

    /// The attributes sit where the shader reads them (Bevy's mesh locations: position 0,
    /// normal 1, UV_0 2, UV_1 3, tangent 4, colour 5).
    #[test]
    fn the_attribute_layout_matches_the_shader() {
        let shader = include_str!("../../../nvf-terrain/src/distant_lights.wesl");
        for line in ["@location(0) position: vec3<f32>", "@location(1) offset: vec3<f32>", "@location(2) corner: vec2<f32>", "@location(3) size: vec2<f32>", "@location(4) shape: vec4<f32>", "@location(5) color: vec4<f32>"] {
            assert!(shader.contains(line), "the shader declares {line}");
        }
        let m = glow_mesh(&[glow(0.0, 1.0)], Vec3::ZERO);
        for (attr, loc) in [(Mesh::ATTRIBUTE_POSITION, 0), (Mesh::ATTRIBUTE_NORMAL, 1), (Mesh::ATTRIBUTE_UV_0, 2), (Mesh::ATTRIBUTE_UV_1, 3), (Mesh::ATTRIBUTE_TANGENT, 4), (Mesh::ATTRIBUTE_COLOR, 5)] {
            assert!(m.attribute(attr).is_some(), "{} in the mesh", attr.name);
            assert_eq!(attr.at_shader_location(loc).shader_location, loc);
        }
    }

    /// The axial card for a known camera: the beam along +y at height 1000, seen from the
    /// side (+x): the card spreads up and down (z), half widths 10 and 200.
    #[test]
    fn axial_corners_face_the_camera_around_the_axis() {
        let s = beam();
        let eye = Vec3::new(5000.0, 1000.0, 1000.0);
        let c = axial_corners(Vec3::from_array(s.a), Vec3::from_array(s.b), 10.0, 200.0, eye).expect("seen from the side");
        let close = |p: Vec3, q: Vec3| (p - q).length() < 1e-2;
        // d = +y; side = d × (eye − end) is ∓z: the corners lie at z = 1000 ∓ the half width.
        assert!(close(c[0], Vec3::new(0.0, 0.0, 1010.0)) || close(c[0], Vec3::new(0.0, 0.0, 990.0)), "{:?}", c[0]);
        assert!((c[0].z - c[1].z).abs() > 19.9 && (c[2].z - c[3].z).abs() > 399.0);
        assert!(c.iter().all(|p| p.x.abs() < 1e-3), "the card stays in the plane facing the camera");
        // Seen end-on: no card.
        assert!(axial_corners(Vec3::ZERO, Vec3::new(0.0, 100.0, 0.0), 1.0, 1.0, Vec3::new(0.0, 500.0, 0.0)).is_none());
    }

    /// A shaft shorter on screen than two pixel floors, output or render, is drawn round;
    /// a shaft's integrated light is SHAFT_BRIGHTNESS times its dot's, held to the gain cap.
    #[test]
    fn short_shafts_go_round_and_beams_keep_their_light() {
        assert!(!shaft_shows(2.0 * MIN_PIXELS - 0.1, 100.0));
        assert!(!shaft_shows(100.0, 2.0 * MIN_RENDER_PIXELS - 0.1), "under the render floor (an upscaler)");
        assert!(shaft_shows(2.0 * MIN_PIXELS, 2.0 * MIN_RENDER_PIXELS));
        // The round profile's integral over the unit disc: pi (1 - e^-4) / 4 - pi (1 - 5 e^-4) / 16.
        let e4 = (-4.0f32).exp();
        let exact = std::f32::consts::PI * ((1.0 - e4) / 4.0 - (1.0 - 5.0 * e4) / 16.0);
        assert!((round_integral() - exact).abs() < 1e-3, "{} against {exact}", round_integral());
        let f = shaft_factor(4000.0, &beam());
        let dot = round_integral() * half_size(4000.0).powi(2);
        let light = f * shaft_integral(&beam());
        assert!(f < MAX_SHAFT_GAIN && (light - SHAFT_BRIGHTNESS * dot).abs() < 1e-3 * dot, "{light} against {}", SHAFT_BRIGHTNESS * dot);
        // By hand (round_integral 0.59264, half size 320: dot 60,687; the beam's integral
        // 28,907, shaft_moments_by_hand): 1.5 × 60,687 / 28,907 = 3.149.
        assert!((f - 3.149).abs() < 0.005, "{f}");
        // The light the card's two triangles draw, integrated over them as the shader maps
        // them (independent of shaft_integral's closed form): the same.
        let drawn = f * drawn_shaft_light(&beam(), Vec3::new(5000.0, 1000.0, 1000.0), true);
        assert!((drawn - SHAFT_BRIGHTNESS * dot).abs() < 0.01 * SHAFT_BRIGHTNESS * dot, "{drawn} against {}", SHAFT_BRIGHTNESS * dot);
        // A hair-thin shaft is held to the cap, not a white bar.
        let thin = Segment { width_a: 0.1, width_b: 0.1, ..beam() };
        assert_eq!(shaft_factor(4000.0, &thin), MAX_SHAFT_GAIN);
    }

    /// A shaft's profile integrated over its card's two triangles (glow_mesh's indices 0 1 2
    /// and 0 2 3, corners from [`axial_corners`] seen from `eye`, no pixel floor): each
    /// triangle cut into n² small ones, the profile taken at their centroids from the
    /// attributes interpolated there, times their world area. `mapped`: the shader's mapping
    /// across ([`shaft_x`] of the offset `s`, ∓ the half width at each corner); else the
    /// across coordinate itself interpolated (∓1 at each corner), the mapping before it.
    fn drawn_shaft_light(seg: &Segment, eye: Vec3, mapped: bool) -> f32 {
        let (ha, hb) = (seg.width_a * 0.5, seg.width_b * 0.5);
        let p = axial_corners(Vec3::from_array(seg.a), Vec3::from_array(seg.b), ha, hb, eye).expect("seen from the side");
        let kind = if seg.directed { CARD_SHAFT_DIRECTED } else { CARD_SHAFT };
        // Per corner (glow_mesh's order): the across attribute and v.
        let across = if mapped { [-ha, ha, hb, -hb] } else { [-1.0, 1.0, 1.0, -1.0] };
        let attr = [(across[0], 0.0), (across[1], 0.0), (across[2], 1.0), (across[3], 1.0)];
        let n = 300;
        let mut total = 0.0f64;
        for [i0, i1, i2] in [[0, 1, 2], [0, 2, 3]] {
            let area = 0.5 * (p[i1] - p[i0]).cross(p[i2] - p[i0]).length();
            let at = |b1: f32, b2: f32| {
                let b0 = 1.0 - b1 - b2;
                let s = b0 * attr[i0].0 + b1 * attr[i1].0 + b2 * attr[i2].0;
                let v = b0 * attr[i0].1 + b1 * attr[i1].1 + b2 * attr[i2].1;
                let x = if mapped { shaft_x(s, v, ha, hb) } else { s };
                card_profile([x, v], kind) as f64
            };
            let mut sum = 0.0f64;
            for i in 0..n {
                for j in 0..n - i {
                    sum += at((i as f32 + 1.0 / 3.0) / n as f32, (j as f32 + 1.0 / 3.0) / n as f32);
                    if j + 1 < n - i {
                        sum += at((i as f32 + 2.0 / 3.0) / n as f32, (j as f32 + 2.0 / 3.0) / n as f32);
                    }
                }
            }
            total += sum * area as f64 / (n * n) as f64;
        }
        total as f32
    }

    /// The shaft integrals: the moments against their values by hand, the beam's integral
    /// against the triangles drawn, and the mapping across.
    #[test]
    fn shaft_moments_by_hand() {
        let m = shaft_moments();
        // ∫ e^(-4x²)(1 - x²) dx over -1..1 = 0.77640 (a fine midpoint sum, worked apart).
        assert!((m.across - 0.7764).abs() < 1e-3, "{}", m.across);
        // A plain shaft: along = 4v(1 - v): ∫ = 2/3, ∫ v × it = 4/3 - 1 = 1/3.
        assert!((m.along[0][0] - 2.0 / 3.0).abs() < 1e-4 && (m.along[0][1] - 1.0 / 3.0).abs() < 1e-4, "{:?}", m.along[0]);
        // A directed one: (1 - v)² gives 1/3 and 1/12; the ramp over 0..0.08 takes off
        // between 0.04 × 0.8464 and 0.04 (smoothstep's mean is a half; (1 - v)² is 1 to
        // 0.8464 there), and less than 0.08 × 0.04 from the second.
        let [p0, p1] = m.along[1];
        assert!(p0 > 1.0 / 3.0 - 0.0401 && p0 < 1.0 / 3.0 - 0.0338, "{p0}");
        assert!(p1 > 1.0 / 12.0 - 0.0033 && p1 < 1.0 / 12.0, "{p1}");
        // The beam (length 2000, widths 20 and 400, directed): 2000 × 0.7764 × (20 (P0 - P1)
        // + 400 P1) / 2 with P0 0.29522, P1 0.08244 = 28,907.
        let beam_integral = shaft_integral(&beam());
        assert!((beam_integral - 28_907.0).abs() < 30.0, "{beam_integral}");
        // Seen from the side, the triangles as the shader maps them draw that light; the
        // across coordinate interpolated as it was drew about 20,231, 30 % short.
        let eye = Vec3::new(5000.0, 1000.0, 1000.0);
        let mapped = drawn_shaft_light(&beam(), eye, true);
        assert!((mapped - beam_integral).abs() < 0.005 * beam_integral, "{mapped} against {beam_integral}");
        let plain = drawn_shaft_light(&beam(), eye, false);
        assert!((plain - 20_231.0).abs() < 100.0, "{plain}");
        // An even shaft (both widths 100): both mappings agree; 2000 × 0.7764 × 50 × 2/3.
        let even = Segment { width_a: 100.0, width_b: 100.0, directed: false, ..beam() };
        let want = 2000.0 * m.across * 50.0 * (2.0 / 3.0);
        assert!((shaft_integral(&even) - want).abs() < 1.0);
        for mapped in [true, false] {
            let d = drawn_shaft_light(&even, eye, mapped);
            assert!((d - want).abs() < 0.005 * want, "{d} against {want}");
        }
        // The mapping: the edges at ±1 at every v, the axis at 0.
        assert_eq!(shaft_x(-10.0, 0.0, 10.0, 200.0), -1.0);
        assert_eq!(shaft_x(200.0, 1.0, 10.0, 200.0), 1.0);
        assert!((shaft_x(105.0, 0.5, 10.0, 200.0) - 1.0).abs() < 1e-6);
        assert_eq!(shaft_x(0.0, 0.3, 10.0, 200.0), 0.0);
        let shader = include_str!("../../../nvf-terrain/src/distant_lights.wesl");
        assert!(
            shader.contains("corner.x = shaft_x(corner.x, corner.y, in.widths)") && shader.contains("corner = vec2<f32>(vertex.corner.x * half_w,") && shader.contains("s / max(mix(widths.x, widths.y, clamp(v, 0.0, 1.0)), 1e-6)"),
            "the shader maps a shaft's fragments as shaft_x"
        );
    }

    /// A script's marker change lists the cells again: the listing is dropped (the glows in
    /// reach stay until the new one replaces them) and the next job lists the cells.
    #[test]
    fn a_marker_change_lists_the_cells_again() {
        let mut st = DistantLights { want: vec![(0, 0)], centre: Some((0, 0)), ..default() };
        st.cells.insert((0, 0), CellList::default());
        st.cells.insert((14, 0), CellList::default());
        st.lists.insert((0, 0), Arc::new(vec![light(1, [0.0; 3], 1.0)]));
        st.lists.insert((14, 0), Arc::new(vec![light(2, [0.0; 3], 1.0)]));
        st.check_present(&|_: Grid, _: &SourceLight| true, usize::MAX);
        assert!(st.glows.contains_key(&(0, 0)));
        assert!(st.next_job(&Limits::DISPLAY, |_| Vec::new()).is_none(), "all listed");
        st.relist_for_markers(1);
        assert_eq!(st.markers, 1);
        assert!(st.cells.is_empty() && st.job.is_none());
        assert!(st.lists.contains_key(&(0, 0)) && !st.lists.contains_key(&(14, 0)), "only the lists in reach stay");
        assert!(st.glows.contains_key(&(0, 0)), "drawn until listed again");
        assert!(matches!(st.next_job(&Limits::DISPLAY, |_| Vec::new()), Some(NextJob::Cells(c)) if c.len() == 1 && c[0].0 == (0, 0)));
        // Listed again with a different source: the old glows go.
        st.add_cell((0, 0), CellList { lights: vec![light(3, [0.0; 3], 1.0)], statics: Vec::new() });
        assert!(!st.glows.contains_key(&(0, 0)));
    }

    /// The cards' profiles: 1 at the brightest point, a halo wider than the core, a directed
    /// shaft fading from its source to nothing, a symmetric one bright in its middle.
    #[test]
    fn card_profiles() {
        assert_eq!(card_profile([0.0, 0.0], CARD_ROUND), 1.0);
        assert!((card_profile([0.0, 0.0], CARD_HALO) - 1.0).abs() < 1e-6);
        // At half the radius the halo keeps more than a core alone would.
        let mid = card_profile([0.5, 0.0], CARD_HALO);
        assert!(mid > (1.0 - HALO_SHARE) * (-14.0f32 * 0.25).exp() && mid < card_profile([0.5, 0.0], CARD_ROUND));
        // A directed shaft starts softly (the lamp is its own round core) and is near its
        // brightest just past the ramp.
        assert_eq!(card_profile([0.0, 0.0], CARD_SHAFT_DIRECTED), 0.0);
        assert!(card_profile([0.0, SOURCE_RAMP], CARD_SHAFT_DIRECTED) > 0.8);
        assert!(card_profile([0.0, SOURCE_RAMP * 0.5], CARD_SHAFT_DIRECTED) < card_profile([0.0, SOURCE_RAMP], CARD_SHAFT_DIRECTED));
        assert_eq!(card_profile([0.0, 1.0], CARD_SHAFT_DIRECTED), 0.0);
        assert!(card_profile([0.0, 0.25], CARD_SHAFT_DIRECTED) > card_profile([0.0, 0.75], CARD_SHAFT_DIRECTED));
        assert_eq!(card_profile([0.0, 0.5], CARD_SHAFT), 1.0);
        assert_eq!(card_profile([0.0, 0.0], CARD_SHAFT), 0.0);
        assert_eq!(card_profile([1.0, 0.5], CARD_SHAFT), 0.0);
        assert_eq!(card_profile([0.8, 0.8], CARD_ROUND), 0.0, "outside the round card");
        let shader = include_str!("../../../nvf-terrain/src/distant_lights.wesl");
        assert!(shader.contains("exp(-14.0 * r2)") && shader.contains("smoothstep(0.0, 0.08, v) * (1.0 - v) * (1.0 - v)"), "the shader's profile is this one");
        assert_eq!(SOURCE_RAMP, 0.08, "the ramp written in the shader");
    }

    /// Shafts keep their shape: they are not merged with a lamp beside them.
    #[test]
    fn shafts_are_not_merged() {
        let shaft = SourceLight { shaft: Some(beam()), halo: false, ..light(1, [0.0, 1000.0, 1000.0], 1.0) };
        let lamp = light(2, [10.0, 1000.0, 1000.0], 1.0);
        let glows = merge(&[shaft, lamp], MERGE_DISTANCE);
        assert_eq!(glows.len(), 2);
        assert!(glows.iter().any(|g| g.shaft == Some(beam())) && glows.iter().any(|g| g.shaft.is_none() && g.halo));
    }

    /// A static whose model has a beam and a lamp gives the lamp's round glow and the beam's
    /// shaft, taken by the reference's transform and scale.
    #[test]
    fn a_static_gives_its_round_glow_and_its_shafts() {
        use nvf_assets::model_glow::Shaft;
        let mut g = ModelGlow { centre: [0.0, 0.0, -20.0], radius: 10.0, colour: [1.0, 0.8, 0.5], shapes: 2, ..ModelGlow::default() };
        g.shafts[0] = Some(Shaft { a: [0.0; 3], b: [0.0, 0.0, 500.0], width_a: 4.0, width_b: 80.0, directed: true, colour: [0.9, 0.9, 1.0] });
        let s = PlacedStatic { form_id: 7, transform: bevy::math::Affine3A::from_scale_rotation_translation(Vec3::splat(2.0), bevy::math::Quat::IDENTITY, Vec3::new(100.0, 0.0, 0.0)), scale: 2.0, start_enabled: true, model: "m".into(), kind: GlowKind::Static, in_ring: true };
        let out = static_source(&s, &g, false);
        assert_eq!(out.len(), 3, "the round glow, the shaft and the lamp at its source");
        assert!(out.iter().all(|l| l.in_ring), "each part of a ring static carries in_ring");
        assert!(out[0].shaft.is_none() && !out[0].halo);
        assert_eq!(out[0].pos, [100.0, 0.0, -40.0]);
        let seg = out[1].shaft.expect("a shaft");
        assert_eq!((seg.a, seg.b, seg.width_a, seg.width_b, seg.directed), ([100.0, 0.0, 0.0], [100.0, 0.0, 1000.0], 8.0, 160.0, true));
        assert_eq!((out[1].pos, out[1].color), ([100.0, 0.0, 500.0], [0.9, 0.9, 1.0]));
        assert!(out[2].shaft.is_none() && out[2].pos == [100.0, 0.0, 0.0] && out[2].strength == SOURCE_CORE, "the lamp: a round core at the source");
        // The model's intensity counts under Physical lighting only (`by_model`): Display-value
        // lighting keeps strength 1 whatever the model's is (review of #6204).
        g.intensity = 2.0;
        let display = static_source(&s, &g, false);
        assert_eq!((display[0].strength, display[1].strength, display[2].strength), (1.0, 1.0, SOURCE_CORE));
        let physical = static_source(&s, &g, true);
        assert_eq!((physical[0].strength, physical[1].strength, physical[2].strength), (2.0, 1.6, SOURCE_CORE * 1.5));
        g.intensity = 0.45;
        let dim = static_source(&s, &g, true);
        assert_eq!((dim[0].strength, dim[1].strength, dim[2].strength), (0.45, 0.45, SOURCE_CORE * 0.45));
        g.shafts_only = true;
        assert_eq!(static_source(&s, &g, false).len(), 2, "no round glow when every part is long");
    }

    #[test]
    fn the_summary_names_what_was_left_out() {
        let mut s = Stats { cells: 3, refs: 40, lights: 5, glow_statics: 12, glow_activators: 3, glow_collections: 2, disabled: 2, deleted: 1, no_colour: 4, negative_off: 6, no_radius: 7, most_drawn: 5, ..Stats::default() };
        let mut models = GlowModels::default();
        models.take(vec![("meshes\\a.nif".into(), Some(ModelGlow { centre: [0.0; 3], radius: 10.0, colour: [1.0; 3], shapes: 1, ..ModelGlow::default() })), ("meshes\\b.nif".into(), None)], Vec::new());
        (s.models_read, s.glow_models) = models.counts();
        assert_eq!(
            s.summary(),
            "distant lights summary: 3 cells listed (40 references), 5 lights, 12 glow statics, 3 glow activators, 2 glow collections (1 glowing models of 2 read), 2 disabled at the start, 5 drawn at most, skipped: 1 deleted, 4 no colour, 6 negative/off, 7 no radius"
        );
    }

    /// A model is asked for once while waiting or read, whatever it gave, and kept.
    #[test]
    fn model_glows_are_read_once() {
        let mut models = GlowModels::default();
        let (lamp, rock): (Arc<str>, Arc<str>) = ("meshes\\lamp.nif".into(), "meshes\\rock.nif".into());
        for _ in 0..3 {
            models.ask(&lamp);
            models.ask(&rock);
        }
        assert_eq!(models.waiting(), 2);
        let batch = models.next_batch(8);
        assert_eq!(batch, vec![lamp.clone(), rock.clone()]);
        // Asked again while being read: not queued twice.
        models.ask(&lamp);
        assert_eq!(models.waiting(), 0);
        let glow = ModelGlow { centre: [0.0, 0.0, 300.0], radius: 10.0, colour: [1.0, 0.8, 0.5], shapes: 1, ..ModelGlow::default() };
        models.take(vec![(lamp.clone(), Some(glow)), (rock.clone(), None)], Vec::new());
        models.ask(&lamp);
        models.ask(&rock);
        assert_eq!(models.waiting(), 0, "read already");
        assert_eq!((models.get(&lamp), models.get(&rock), models.get("meshes\\other.nif")), (Some(Some(glow)), Some(None), None));
        assert_eq!(models.counts(), (2, 1));
    }

    /// A scan stopped mid-read: the read stops before its next model, the models not reached
    /// and those of a dropped job go back to the queue, and no job starts while one runs.
    #[test]
    fn a_scan_stops_between_reads() {
        let epoch = Epoch::default();
        let started = epoch.now();
        let models: Vec<Arc<str>> = ["a", "b", "c"].iter().map(|&m| m.into()).collect();
        let mut reads = 0;
        let sink = ModelSink::default();
        let unread = read_models(models.clone(), &epoch, started, |_| {
            reads += 1;
            epoch.bump();
            None
        }, &sink);
        assert_eq!((reads, sink.lock().unwrap().len(), unread.len()), (1, 1, 2), "stopped after the read under way, which is kept");
        assert_eq!(unread, models[1..].to_vec());
        // A job given a and b read a before it was stopped: a is kept, only b asked again.
        let mut st = DistantLights::default();
        for m in &models {
            st.models.ask(m);
        }
        st.in_flight = st.models.next_batch(2);
        st.sink.lock().unwrap().push((models[0].clone(), None));
        st.stop_scan();
        assert!(st.models.is_read(&models[0]), "what the stopped job read is kept");
        assert_eq!(st.models.waiting(), 2, "b and c wait");
        // A read that arrives after the stop (the job finishing the read under way) is taken
        // in, and the model it read is not read again: the next batch is b alone, in front.
        st.sink.lock().unwrap().push((models[2].clone(), None));
        st.drain_models();
        assert_eq!(st.models.next_batch(8), vec![models[1].clone()], "c is read already");
        let busy = Busy::default();
        let guard = busy.start();
        assert!(busy.running());
        drop(guard);
        assert!(!busy.running(), "cleared when the job ends or is dropped");
    }

    /// A model read resolves only the cells that show it.
    #[test]
    fn a_model_read_resolves_only_its_cells() {
        let mut st = DistantLights::default();
        let lamp: Arc<str> = "meshes\\lamp.nif".into();
        let other: Arc<str> = "meshes\\other.nif".into();
        let placed = |id: u32, model: &Arc<str>| PlacedStatic { form_id: id, transform: bevy::math::Affine3A::IDENTITY, scale: 1.0, start_enabled: true, model: model.clone(), kind: GlowKind::Static, in_ring: true };
        st.add_cell((0, 0), CellList { lights: Vec::new(), statics: vec![placed(1, &lamp)] });
        st.add_cell((1, 0), CellList { lights: Vec::new(), statics: vec![placed(2, &other)] });
        assert_eq!(st.model_cells[&lamp], vec![(0, 0)]);
        // The other model known behind the cells' back: a resolve of (1, 0) would now give it
        // a glow static, so its list shows whether it was resolved.
        let glow = ModelGlow { centre: [0.0; 3], radius: 10.0, colour: [1.0; 3], shapes: 1, ..ModelGlow::default() };
        st.models.take(vec![(other.clone(), Some(glow))], Vec::new());
        st.sink.lock().unwrap().push((lamp.clone(), Some(glow)));
        st.drain_models();
        assert_eq!(st.lists[&(0, 0)].len(), 1, "the lamp's cell has its glow static");
        assert!(st.lists[&(1, 0)].is_empty(), "the other cell was not resolved again");
        // Cells no longer kept leave the index.
        st.cells.remove(&(1, 0));
        st.prune_model_cells();
        assert!(!st.model_cells.contains_key(&other));
    }

    /// A scan reads at most MODELS_PER_SCAN models; the rest wait for the next one.
    #[test]
    fn a_scan_reads_a_bounded_number_of_models() {
        let mut st = DistantLights::default();
        for i in 0..MODELS_PER_SCAN + 20 {
            st.models.ask(&Arc::from(format!("m{i}").as_str()));
        }
        st.scan_models = MODELS_PER_SCAN - 3;
        let Some(NextJob::Models(m)) = st.next_job(&Limits::DISPLAY, |_| Vec::new()) else { panic!("a model job") };
        assert_eq!(m.len(), 3);
        st.scan_models = MODELS_PER_SCAN;
        assert!(st.next_job(&Limits::DISPLAY, |_| Vec::new()).is_none(), "the rest wait for the next scan");
        // Cells come first, a few at a time.
        st.want = (0..40).map(|i| (i, 0)).collect();
        let Some(NextJob::Cells(c)) = st.next_job(&Limits::DISPLAY, |g| vec![g.0 as u32]) else { panic!("a cell job") };
        assert_eq!(c.len(), CELLS_PER_JOB);
        assert_eq!(c[1], ((1, 0), vec![1]));
    }

    /// The Physical set's listing budget: more cells per job and models per scan.
    #[test]
    fn a_scan_follows_the_physical_budget() {
        let limits = Limits::PHYSICAL;
        let mut st = DistantLights::default();
        for i in 0..limits.models_per_scan + 20 {
            st.models.ask(&Arc::from(format!("m{i}").as_str()));
        }
        st.scan_models = limits.models_per_scan - 3;
        let Some(NextJob::Models(m)) = st.next_job(&limits, |_| Vec::new()) else { panic!("a model job") };
        assert_eq!(m.len(), 3);
        st.scan_models = MODELS_PER_SCAN;
        assert!(matches!(st.next_job(&limits, |_| Vec::new()), Some(NextJob::Models(_))), "the display budget's end is not the Physical one's");
        st.scan_models = limits.models_per_scan;
        assert!(st.next_job(&limits, |_| Vec::new()).is_none());
        st.want = (0..100).map(|i| (i, 0)).collect();
        let Some(NextJob::Cells(c)) = st.next_job(&limits, |g| vec![g.0 as u32]) else { panic!("a cell job") };
        assert_eq!(c.len(), limits.cells_per_job);
    }

    #[test]
    fn the_switch_is_off_in_both_looks_and_has_its_own_key() {
        use crate::graphics::Preset;
        assert!(!Graphics::preset(Preset::Vanilla).distant_lights && !Graphics::preset(Preset::Enhanced).distant_lights);
        let on = Graphics::only(&["distant-lights".into()]).expect("distant-lights");
        assert!(on.distant_lights);
        assert_eq!(on.describe(), "light glow, distant lights");
        let mut g = Graphics::preset(Preset::Vanilla);
        *g.switch("distant-lights").expect("settings key") = true;
        assert_eq!(g, on);
        assert!(!Graphics::preset(Preset::Enhanced).describe().contains("distant lights"));
    }

    /// Once the initial grid has settled, newly approached cells inside the loaded square
    /// keep their distant glows and crossfade smoothly with `1 - level` instead of snapping dark.
    #[test]
    fn settled_handover_crossfades_approaching_cells_without_blackout() {
        let centre = Some((0, 0));
        // Before settling: pending cell inside the loaded square stays suppressed.
        assert_eq!(cell_share_settled((2, 0), 0.0, centre, 2, false), 0.0);
        assert_eq!(ring_cell_share_settled((2, 0), 0.0, 0.0, centre, 2, false), 0.0);
        // Once settled: pending cell inside the loaded square keeps full glow until it fades in.
        assert_eq!(cell_share_settled((2, 0), 0.0, centre, 2, true), 1.0);
        assert_eq!(cell_share_settled((2, 0), 0.4, centre, 2, true), 0.6);
        assert_eq!(cell_share_settled((2, 0), 1.0, centre, 2, true), 0.0);
        assert_eq!(ring_cell_share_settled((2, 0), 0.25, 0.75, centre, 2, true), 0.25);
    }

    /// Forward-hemisphere weighting keeps visible horizon lights over equal-distance lights
    /// behind the camera when the cap binds.
    #[test]
    fn forward_view_priority_protects_horizon_under_cap() {
        let ahead = [glow(20_000.0, 1.0)];
        let behind = [glow(-15_000.0, 1.0)];
        let chosen = select_for_view([((5, 0), &ahead[..], (1.0, 1.0)), ((-4, 0), &behind[..], (1.0, 1.0))], Vec3::ZERO, Vec3::X, 1);
        assert_eq!(chosen.len(), 1);
        assert_eq!(chosen[0].pos[0], 20_000.0, "forward light wins over slightly closer behind-camera light");
        assert_eq!(view_priority(Vec3::X, Vec3::X), 1.0);
        assert!((view_priority(-Vec3::X, Vec3::X) - 0.25).abs() < 1e-6);
        assert_eq!(view_priority(-Vec3::X, Vec3::ZERO), 1.0, "zero forward disables weighting");
    }

    /// Out-of-range cells arriving from a pre-teleport listing job are discarded by `take_found`,
    /// while in-range cells are retained.
    #[test]
    fn take_found_drops_out_of_range_cells_after_teleport() {
        let mut st = DistantLights { world: Some(1), centre: Some((100, 100)), ..default() };
        let far = ((0, 0), CellList { lights: vec![light(1, [0.0; 3], 1.0)], statics: Vec::new() });
        let near = ((102, 100), CellList { lights: vec![light(2, [417_792.0, 409_600.0, 0.0], 1.0)], statics: Vec::new() });
        st.take_found(Found::Cells(1, vec![far, near], Stats::default()), &Limits::DISPLAY);
        assert!(!st.cells.contains_key(&(0, 0)), "stale cell beyond reach+keep dropped");
        assert!(st.cells.contains_key(&(102, 100)), "in-range cell kept");
    }

    /// Dense clusters synthesize both a town skyglow dome and a ground-bounce pool, while a
    /// lone lantern produces neither; outlier spires/ravines do not pull macro Z far off the
    /// cluster centroid, and macro cards append cleanly to the mesh.
    #[test]
    fn macro_skyglow_and_ground_pools_synthesize_from_dense_clusters() {
        let lone = [glow(20_000.0, 1.0)];
        assert!(synthesize_macro_glows(&lone, Vec3::ZERO).is_empty());
        let mut town: Vec<Glow> = (0..6)
            .map(|i| Glow { pos: [30_000.0 + i as f32 * 180.0, 400.0, 100.0 + i as f32 * 20.0], color: [1.0, 0.7, 0.3], ..glow(30_000.0, 1.2) })
            .collect();
        // Add an extreme spire light and a deep ravine light to verify clamped vertical anchoring.
        town.push(Glow { pos: [30_200.0, 400.0, 5_000.0], color: [1.0, 0.9, 0.8], ..glow(30_200.0, 0.5) });
        town.push(Glow { pos: [30_400.0, 400.0, -2_000.0], color: [1.0, 0.7, 0.3], ..glow(30_400.0, 0.2) });
        let macros = synthesize_macro_glows(&town, Vec3::ZERO);
        let dome = macros.iter().find(|m| m.kind == CARD_SKYGLOW).expect("skyglow dome");
        let pool = macros.iter().find(|m| m.kind == CARD_POOL).expect("ground pool");
        assert!(dome.pos[2] > pool.pos[2], "skyglow rises above the ground pool");
        assert!(dome.pos[2] < 2_000.0, "a single spire does not yank the whole town skyglow to 5000: {}", dome.pos[2]);
        assert!(pool.pos[2] > -200.0, "a single ravine light does not bury the ground pool: {}", pool.pos[2]);
        assert_eq!(macros.iter().filter(|m| m.kind == CARD_SKYGLOW).count(), 1, "one unified skyglow dome for the town");
        assert!(card_profile([0.0, 0.25], CARD_SKYGLOW) > card_profile([0.0, -0.4], CARD_SKYGLOW));
        assert!(card_profile([0.0, 0.0], CARD_POOL) > 0.99);
        let mesh = glow_mesh_with_macros(&town, &macros, Vec3::ZERO, true);
        assert_eq!(mesh.count_vertices(), 4 * (town.len() + macros.len()));
    }

    /// The listing on a synthetic plugin (no game data): a worldspace with a temporary light
    /// in cell (0, 0), a persistent one standing in cell (1, 0), one disabled at the start,
    /// one deleted, one off by default and a static.
    mod listing {
        use super::*;
        use fnv_esm::raw::{write_subrecords, Subrecord};
        use fnv_esm::{Plugin, Schema};
        use fnv_world::placed::ref_flags;
        use fnv_world::WorldIndex;

        const LAMP: u32 = 0x100;
        const OFF_LAMP: u32 = 0x101;
        const ROCK: u32 = 0x102;
        const WRLD: u32 = 0x200;
        const PERSISTENT_CELL: u32 = 0x201;
        const CELL_A: u32 = 0x202;
        const CELL_B: u32 = 0x203;
        const TEMP_REF: u32 = 0x301;
        const PERSISTENT_REF: u32 = 0x302;
        const DORMANT_REF: u32 = 0x303;
        const DELETED_REF: u32 = 0x304;
        const OFF_REF: u32 = 0x305;
        const ROCK_REF: u32 = 0x306;
        const POST: u32 = 0x103;
        const BOULDER: u32 = 0x104;
        const POST_REF: u32 = 0x307;
        const BOULDER_REF: u32 = 0x308;
        const NEON: u32 = 0x105;
        const PLAIN: u32 = 0x106;
        const BLOCK: u32 = 0x107;
        const NEON_REF: u32 = 0x309;
        const PLAIN_REF: u32 = 0x30A;
        const BLOCK_REF: u32 = 0x30B;
        const PRIM_REF: u32 = 0x30C;

        fn sub(sig: &[u8; 4], data: Vec<u8>) -> Subrecord {
            Subrecord { sig: *sig, data, extended: false }
        }

        fn record(sig: &[u8; 4], flags: u32, fid: u32, subs: &[Subrecord]) -> Vec<u8> {
            let payload = write_subrecords(subs);
            [sig.as_slice(), &(payload.len() as u32).to_le_bytes(), &flags.to_le_bytes(), &fid.to_le_bytes(), &[0; 4], &15u16.to_le_bytes(), &[0; 2], &payload].concat()
        }

        fn group(label: [u8; 4], gtype: i32, body: &[u8]) -> Vec<u8> {
            [b"GRUP".as_slice(), &((24 + body.len()) as u32).to_le_bytes(), &label, &gtype.to_le_bytes(), &[0; 8], body].concat()
        }

        /// LIGH DATA: time, radius, colour, flags, falloff exponent, fov, value, weight.
        fn ligh(fid: u32, flags: u32) -> Vec<u8> {
            let data = [0i32.to_le_bytes().as_slice(), &300u32.to_le_bytes(), &[255, 200, 100, 0], &flags.to_le_bytes(), &1f32.to_le_bytes(), &90f32.to_le_bytes(), &0u32.to_le_bytes(), &0f32.to_le_bytes()].concat();
            record(b"LIGH", 0, fid, &[sub(b"DATA", data), sub(b"FNAM", 1f32.to_le_bytes().to_vec())])
        }

        fn refr(fid: u32, flags: u32, base: u32, pos: [f32; 3]) -> Vec<u8> {
            let data: Vec<u8> = [pos[0], pos[1], pos[2], 0.0, 0.0, 0.0].iter().flat_map(|f| f.to_le_bytes()).collect();
            record(b"REFR", flags, fid, &[sub(b"NAME", base.to_le_bytes().to_vec()), sub(b"DATA", data)])
        }

        /// A trigger primitive (XPRM) whose activator was copied from one with a model.
        fn primitive(fid: u32, base: u32, pos: [f32; 3]) -> Vec<u8> {
            let data: Vec<u8> = [pos[0], pos[1], pos[2], 0.0, 0.0, 0.0].iter().flat_map(|f| f.to_le_bytes()).collect();
            record(b"REFR", 0, fid, &[sub(b"NAME", base.to_le_bytes().to_vec()), sub(b"XPRM", vec![0; 32]), sub(b"DATA", data)])
        }

        fn cell(fid: u32, grid: Option<(i32, i32)>) -> Vec<u8> {
            let mut subs = vec![sub(b"DATA", vec![0])];
            if let Some((x, y)) = grid {
                subs.push(sub(b"XCLC", [x.to_le_bytes(), y.to_le_bytes(), 0u32.to_le_bytes()].concat()));
            }
            record(b"CELL", 0, fid, &subs)
        }

        fn world_data() -> WorldData {
            let hedr = [1.34f32.to_le_bytes(), 0i32.to_le_bytes(), 0x800u32.to_le_bytes()].concat();
            let tes4 = record(b"TES4", 0, 0, &[sub(b"HEDR", hedr)]);
            let lights = group(*b"LIGH", 0, &[ligh(LAMP, 0), ligh(OFF_LAMP, light_flags::OFF_BY_DEFAULT)].concat());
            let stats = [
                record(b"STAT", 0, ROCK, &[sub(b"EDID", b"Rock\0".to_vec())]),
                record(b"STAT", 0, POST, &[sub(b"EDID", b"LampPost\0".to_vec()), sub(b"MODL", b"Lamp.nif\0".to_vec())]),
                record(b"STAT", 0, BOULDER, &[sub(b"EDID", b"Boulder\0".to_vec()), sub(b"MODL", b"Boulder.nif\0".to_vec())]),
            ];
            let stat = group(*b"STAT", 0, &stats.concat());
            // Two activators (a neon sign whose model glows, a plain one) and a static
            // collection drawn by its combined model.
            let acti = group(
                *b"ACTI",
                0,
                &[
                    record(b"ACTI", 0, NEON, &[sub(b"EDID", b"Neon\0".to_vec()), sub(b"MODL", b"Neon.nif\0".to_vec())]),
                    record(b"ACTI", 0, PLAIN, &[sub(b"EDID", b"Plain\0".to_vec()), sub(b"MODL", b"Plain.nif\0".to_vec())]),
                ]
                .concat(),
            );
            let scol = group(*b"SCOL", 0, &record(b"SCOL", 0, BLOCK, &[sub(b"EDID", b"Block\0".to_vec()), sub(b"MODL", b"SCOL\\Block.nif\0".to_vec())]));
            let wrld = record(b"WRLD", 0, WRLD, &[sub(b"EDID", b"TestWorld\0".to_vec())]);
            // The persistent cell (directly in the world children), its persistent light
            // standing in grid square (1, 0).
            let persistent = [cell(PERSISTENT_CELL, Some((0, 0))), group(PERSISTENT_CELL.to_le_bytes(), 6, &group(PERSISTENT_CELL.to_le_bytes(), 8, &refr(PERSISTENT_REF, ref_flags::PERSISTENT, LAMP, [5000.0, 100.0, 0.0])))].concat();
            let temps = [
                refr(TEMP_REF, 0, LAMP, [100.0, 100.0, 50.0]),
                refr(DORMANT_REF, ref_flags::INITIALLY_DISABLED, LAMP, [2000.0, 100.0, 50.0]),
                refr(DELETED_REF, ref_flags::DELETED, LAMP, [3000.0, 100.0, 50.0]),
                refr(OFF_REF, 0, OFF_LAMP, [1000.0, 100.0, 50.0]),
                refr(ROCK_REF, 0, ROCK, [10.0, 10.0, 0.0]),
                refr(POST_REF, 0, POST, [400.0, 600.0, 20.0]),
                refr(BOULDER_REF, 0, BOULDER, [800.0, 600.0, 20.0]),
            ]
            .concat();
            let exterior = [
                cell(CELL_A, Some((0, 0))),
                group(CELL_A.to_le_bytes(), 6, &group(CELL_A.to_le_bytes(), 9, &temps)),
                cell(CELL_B, Some((1, 0))),
                group(
                    CELL_B.to_le_bytes(),
                    6,
                    &group(
                        CELL_B.to_le_bytes(),
                        9,
                        &[refr(NEON_REF, 0, NEON, [4500.0, 800.0, 30.0]), refr(PLAIN_REF, 0, PLAIN, [4600.0, 800.0, 30.0]), refr(BLOCK_REF, 0, BLOCK, [6000.0, 900.0, 0.0]), primitive(PRIM_REF, NEON, [4700.0, 800.0, 30.0])].concat(),
                    ),
                ),
            ]
            .concat();
            let children = group(WRLD.to_le_bytes(), 1, &[persistent, group([0; 4], 4, &group([0; 4], 5, &exterior))].concat());
            let bytes = [tes4, lights, stat, acti, scol, group(*b"WRLD", 0, &[wrld, children].concat())].concat();
            let plugins: &'static [Plugin] = Box::leak(vec![Plugin::parse(&bytes, "Lights.esm".into()).unwrap()].into_boxed_slice());
            let lo: &'static LoadOrder<'static> = Box::leak(Box::new(LoadOrder::new(plugins).unwrap()));
            let schema: &'static Schema = Box::leak(Box::new(Schema::load_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../schemas/fnv")).unwrap()));
            let index: &'static WorldIndex = Box::leak(Box::new(WorldIndex::build(lo, schema)));
            let mut w = WorldData { lo, schema, index, ..crate::outfits::tests::empty_world_data() };
            w.set_world(WRLD);
            w
        }

        #[test]
        fn temporary_and_persistent_lights_of_their_cells_are_listed() {
            let w = world_data();
            assert!(w.index.errors.is_empty(), "{:?}", w.index.errors);
            let mut stats = Stats::default();
            let epoch = Epoch::default();
            let cells = list_cells(w.lo, w.schema, w.index, vec![((0, 0), cell_refs(&w, (0, 0))), ((1, 0), cell_refs(&w, (1, 0)))], &epoch, epoch.now(), &mut stats);
            assert_eq!(cells.len(), 2);
            // The lamp post's model glows at its bulb, 300 up; the boulder's does not.
            let bulb = ModelGlow { centre: [0.0, 0.0, 300.0], radius: 10.0, colour: [1.0, 0.8, 0.5], shapes: 1, ..ModelGlow::default() };
            let mut asked: Vec<String> = cells[0].1.statics.iter().map(|s| s.model.to_string()).collect();
            // The neon sign's model glows 100 up, the collection's combined model at a part
            // 50 along and 10 up; the plain activator's does not.
            let neon = ModelGlow { centre: [0.0, 0.0, 100.0], radius: 20.0, colour: [1.0, 0.2, 0.6], shapes: 2, ..ModelGlow::default() };
            let part = ModelGlow { centre: [50.0, 0.0, 10.0], radius: 8.0, colour: [1.0, 0.9, 0.7], shapes: 1, ..ModelGlow::default() };
            let glow = |path: &str| {
                Some(match path {
                    "meshes\\lamp.nif" => Some(bulb),
                    "meshes\\neon.nif" => Some(neon),
                    "meshes\\scol\\block.nif" => Some(part),
                    _ => None,
                })
            };
            let a = resolve(&cells[0].1, glow);
            let b = resolve(&cells[1].1, glow);
            // Before the models are read only the lights are sources.
            assert_eq!(resolve(&cells[0].1, |_| None).len(), 2);
            let ids = |v: &[SourceLight]| v.iter().map(|l| (l.form_id, l.start_enabled)).collect::<Vec<_>>();
            // Cell (0, 0): its temporary light and the one disabled at the start (kept, with
            // that state), the lamp post as a glow static; not the deleted light, the one off
            // by default, the boulder or the static without a model.
            assert_eq!(ids(&a), vec![(TEMP_REF, true), (DORMANT_REF, false), (POST_REF, true)]);
            assert!(!a[0].in_ring && !a[1].in_ring && a[2].in_ring, "LIGH stays until loaded; STAT hands over to the ring (#5036)");
            assert_eq!(a[0].pos, [100.0, 100.0, 50.0]);
            let post = a[2];
            assert_eq!(post.pos, [400.0, 600.0, 320.0], "at the bulb, taken by the reference");
            assert_eq!((post.color, post.radius, post.strength, post.motion), ([1.0, 0.8, 0.5], 10.0 * GLOW_RADIUS_SCALE, 1.0, 0));
            asked.sort();
            assert_eq!(asked, vec!["meshes\\boulder.nif".to_string(), "meshes\\lamp.nif".to_string()], "only statics with a model are asked");
            // Cell (1, 0): the persistent light standing in it, the glowing activator and the
            // collection's glowing part, each at its glow; not the plain activator, nor the
            // trigger primitive copied from the glowing one (the renderer never draws it).
            let kinds: Vec<GlowKind> = cells[1].1.statics.iter().map(|s| s.kind).collect();
            assert_eq!(kinds, vec![GlowKind::Activator, GlowKind::Activator, GlowKind::Collection]);
            assert_eq!(ids(&b), vec![(PERSISTENT_REF, true), (NEON_REF, true), (BLOCK_REF, true)]);
            assert!(!b[0].in_ring && !b[1].in_ring && b[2].in_ring, "unflagged ACTI stays until loaded; SCOL hands over to the ring (#5036)");
            assert_eq!((b[1].pos, b[1].color), ([4500.0, 800.0, 130.0], [1.0, 0.2, 0.6]));
            assert_eq!(b[2].pos, [6050.0, 900.0, 10.0]);
            assert!(cells[1].1.statics.iter().all(|s| s.form_id != PRIM_REF));
            assert_eq!(stats, Stats { cells: 2, refs: 12, lights: 3, disabled: 1, deleted: 1, negative_off: 1, ..Stats::default() });
            // Counted apart once their models are read.
            let mut st = DistantLights::default();
            st.add_cell((1, 0), cells[1].1.clone());
            for (m, g) in [("meshes\\neon.nif", Some(neon)), ("meshes\\plain.nif", None), ("meshes\\scol\\block.nif", Some(part))] {
                st.sink.lock().unwrap().push((m.into(), g));
            }
            st.drain_models();
            assert_eq!((st.stats.glow_statics, st.stats.glow_activators, st.stats.glow_collections), (0, 1, 1));
            // A stopped listing lists no more cells.
            epoch.bump();
            assert!(list_cells(w.lo, w.schema, w.index, vec![((0, 0), cell_refs(&w, (0, 0)))], &epoch, 0, &mut stats).is_empty());
        }

        /// #5036: an activator flagged visible when distant is drawn by the full-detail
        /// ring (`full_detail::ring_choice`), so its glow static carries `in_ring == true`
        /// while an unflagged activator carries `false`.
        #[test]
        fn flagged_activator_hands_over_to_the_ring() {
            const FAR_SIGN_REF: u32 = 0x30D;
            let hedr = [1.34f32.to_le_bytes(), 0i32.to_le_bytes(), 0x800u32.to_le_bytes()].concat();
            let tes4 = record(b"TES4", 0, 0, &[sub(b"HEDR", hedr)]);
            let acti = group(*b"ACTI", 0, &record(b"ACTI", 0, NEON, &[sub(b"EDID", b"Neon\0".to_vec()), sub(b"MODL", b"Neon.nif\0".to_vec())]));
            let wrld = record(b"WRLD", 0, WRLD, &[sub(b"EDID", b"TestWorld\0".to_vec())]);
            let temps = [
                refr(NEON_REF, 0, NEON, [100.0, 100.0, 30.0]),
                refr(FAR_SIGN_REF, ref_flags::VISIBLE_WHEN_DISTANT, NEON, [200.0, 100.0, 30.0]),
            ]
            .concat();
            let exterior = [cell(CELL_A, Some((0, 0))), group(CELL_A.to_le_bytes(), 6, &group(CELL_A.to_le_bytes(), 9, &temps))].concat();
            let children = group(WRLD.to_le_bytes(), 1, &[group([0; 4], 4, &group([0; 4], 5, &exterior))].concat());
            let bytes = [tes4, acti, group(*b"WRLD", 0, &[wrld, children].concat())].concat();
            let plugins: &'static [Plugin] = Box::leak(vec![Plugin::parse(&bytes, "Flagged.esm".into()).unwrap()].into_boxed_slice());
            let lo: &'static LoadOrder<'static> = Box::leak(Box::new(LoadOrder::new(plugins).unwrap()));
            let schema: &'static Schema = Box::leak(Box::new(Schema::load_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../schemas/fnv")).unwrap()));
            let index: &'static WorldIndex = Box::leak(Box::new(WorldIndex::build(lo, schema)));
            let mut w = WorldData { lo, schema, index, ..crate::outfits::tests::empty_world_data() };
            w.set_world(WRLD);
            let mut stats = Stats::default();
            let mut bases = HashMap::new();
            let listed = list_cell(w.lo, w.schema, w.index, &cell_refs(&w, (0, 0)), &mut bases, &mut stats);
            let by_id: HashMap<u32, bool> = listed.statics.iter().map(|s| (s.form_id, s.in_ring)).collect();
            assert_eq!(by_id.get(&NEON_REF), Some(&false), "unflagged ACTI is not drawn by the ring");
            assert_eq!(by_id.get(&FAR_SIGN_REF), Some(&true), "visible-when-distant ACTI is drawn by the ring");
        }
    }
}
