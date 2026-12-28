//! GraphicsPlugin and live settings application. Core `Graphics` resource, presets, and
//! MSAA/shadow-resolution helpers live in `nvf_render::graphics` (#9331).

use crate::fly::FlyCam;
use crate::fsr::FsrUpscaling;
#[cfg(test)]
use crate::fsr::FsrQuality;
use crate::post::PostEffects;
use crate::shafts::LightShafts;
use crate::sky::{SkyState, Sun};
use crate::ssao::AmbientOcclusion;
#[cfg(test)]
use crate::upscaler::UpscaleQuality;
use crate::upscaler::{DlssUpscaling, UpscalerChoice, UpscalerStatus};
use bevy::anti_alias::fxaa::Fxaa;
use bevy::anti_alias::smaa::Smaa;
use bevy::light::{CascadeShadowConfig, DirectionalLightShadowMap, ShadowFilteringMethod};
use bevy::prelude::*;
use bevy::render::camera::{MipBias, TemporalJitter};

pub use nvf_render::graphics::*;

/// The maps' side for the chosen side and the split profile (on or off) from now: the
/// chosen side, or [`split_map_side`] of it while split (`draw_distance::set_split`).
pub fn apply_shadow_map(world: &mut World, split: bool) {
    let chosen = chosen_map_side(world);
    world.insert_resource(ChosenShadowMap(chosen));
    put_map_side(world, if split { split_map_side(chosen) } else { chosen });
}

/// Choose Shadow resolution `i` of [`SHADOW_RESOLUTIONS`].
pub fn set_shadow_resolution_choice(world: &mut World, i: usize) {
    let side = SHADOW_RESOLUTIONS[i.min(SHADOW_RESOLUTIONS.len() - 1)].1;
    world.insert_resource(ChosenShadowMap(side));
    let split = world.get_resource::<crate::draw_distance::DrawDistances>().is_some_and(|d| d.split);
    put_map_side(world, if split { split_map_side(side) } else { side });
}

/// The maps take `side` now, with the cascades laid out for it on the sun at once.
pub fn put_map_side(world: &mut World, side: usize) {
    let mut map = world.get_resource_or_insert_with(|| DirectionalLightShadowMap { size: SHADOW_MAP });
    if map.size == side {
        return;
    }
    map.size = side;
    let Some(want) = world.get_resource::<SkyState>().and_then(|sky| shadow_key_of(sky, side).wanted()) else { return };
    let mut suns = world.query_filtered::<&mut CascadeShadowConfig, With<Sun>>();
    for mut c in suns.iter_mut(world) {
        *c = want.clone();
    }
}

pub struct GraphicsPlugin(pub Graphics, pub Msaa, pub Option<FrameTimes>);

impl Plugin for GraphicsPlugin {
    fn build(&self, app: &mut App) {
        let g = self.0;
        nvf_assets::texture::set_anisotropy(if g.anisotropic { 16 } else { 8 });
        app.insert_resource(g)
            .insert_resource(MsaaSetting(self.1))
            .insert_resource(DirectionalLightShadowMap { size: SHADOW_MAP })
            .add_plugins((crate::ssao::SsaoPlugin, crate::ssgi::SsgiPlugin, crate::post::PostPlugin, crate::taa::TaaPlugin, crate::shafts::ShaftsPlugin, crate::heat_haze::HeatHazePlugin, crate::upscaler::prep::PrepPlugin, crate::fsr::FsrPlugin, crate::dlss::DlssPassPlugin, crate::upscaler::sgsr2::Sgsr2Plugin, crate::upscaler::scale::ScalePlugin))
            .add_systems(Startup, |g: Res<Graphics>| info!("graphics: {}", g.describe()))
            .add_systems(Update, (crate::upscaler::follow_request, apply, sun_shadow_key.pipe(sun_shadow_quality).after(crate::sky::update_sky)).chain())
            .add_systems(Update, crate::upscaler::announce_missing_files.after(crate::upscaler::follow_request))
            .add_systems(PostUpdate, log_shadow_map.before(bevy::light::SimulationLightSystems::UpdateDirectionalLightCascades));
        if let Some(render_app) = app.get_sub_app_mut(bevy::render::RenderApp) {
            render_app.add_systems(bevy::render::ExtractSchedule, extract_shadow_far_fade);
        }
        if let Some(ft) = self.2.clone().filter(|f| f.every > 0.0) {
            // GPU time per render pass (timestamp queries), logged with the frame time.
            ensure_render_diagnostics(app);
            // What the player's fixed steps cost, counted while this resource exists and
            // logged with the frame time (`nvf_play::phys_load`).
            app.init_resource::<nvf_play::phys_load::PhysLoad>();
            // What the GPU API holds, logged with the frame time: every command buffer costs
            // by how many buffers, textures and bind groups exist, so a count that only grows
            // over a session slows every frame (the playtest of 2026-11-24: a session an hour
            // long ran at two thirds of a fresh one's frame rate in the same room).
            let every = ft.every;
            if let Some(render_app) = app.get_sub_app_mut(bevy::render::RenderApp) {
                render_app.add_systems(bevy::render::Render, (move |instance: Res<bevy::render::renderer::RenderInstance>, mut last: Local<Option<std::time::Instant>>| {
                    let now = std::time::Instant::now();
                    if last.is_some_and(|l| now.duration_since(l).as_secs_f32() < every) {
                        return;
                    }
                    *last = Some(now);
                    if let Some(report) = instance.generate_report() {
                        let h = report.hub_report();
                        info!(
                            "gpu resources: {} buffers, {} textures, {} texture views, {} bind groups, {} bind group layouts, {} samplers, {} render pipelines, {} compute pipelines, {} shader modules, {} command buffers",
                            h.buffers.num_allocated, h.textures.num_allocated, h.texture_views.num_allocated, h.bind_groups.num_allocated, h.bind_group_layouts.num_allocated, h.samplers.num_allocated, h.render_pipelines.num_allocated, h.compute_pipelines.num_allocated, h.shader_modules.num_allocated, h.command_buffers.num_allocated
                        );
                    }
                }).in_set(bevy::render::RenderSystems::Cleanup));
            }
            // (time in this period, time counted, slowest, frames counted, cycle index)
            #[allow(clippy::type_complexity)]
            app.add_systems(Update, move |mut commands: Commands, time: Res<Time<Real>>, mut g: ResMut<Graphics>, sky: Res<SkyState>, store: Res<bevy::diagnostic::DiagnosticsStore>, lights: Query<(Option<&Name>, &DirectionalLight, &bevy::camera::visibility::CascadesVisibleEntities)>, views: Query<Option<&Name>, With<Camera>>, mut acc: Local<(f32, f32, f32, u32, usize)>, mut cpu_at: Local<Option<(f64, f64)>>, mut threads_at: Local<Option<Vec<crate::profile::ThreadCpu>>>, mut start_shadows: Local<Option<(bool, f32, crate::sky::CascadeLayout, f32)>>, thin: Res<crate::shadow_thin::ShadowThin>, refs: Query<&nvf_play::RefVisual>, mut phys_load: ResMut<nvf_play::phys_load::PhysLoad>| {
                let first = start_shadows.is_none();
                let start = *start_shadows.get_or_insert((sky.shadows, sky.shadow_distance, sky.shadow_layout, thin.ratio));
                if first {
                    if let Some(step) = ft.cycle.first() {
                        apply_shadow_step(&mut commands, &sky, start, step);
                    }
                }
                let dt = time.delta_secs();
                acc.0 += dt;
                if acc.0 > 0.5 || ft.cycle.is_empty() {
                    acc.1 += dt;
                    acc.2 = acc.2.max(dt);
                    acc.3 += 1;
                }
                if acc.0 >= ft.every {
                    info!("frame time: {:.2} ms mean, {:.1} ms slowest over {} frames; graphics: {}; sun shadows {}; sun at heading {:.0}, elevation {:.0}", acc.1 * 1e3 / acc.3.max(1) as f32, acc.2 * 1e3, acc.3, g.describe(), if sky.shadows { format!("to {:.0} in {} cascades", sky.shadow_distance, sky.shadow_layout.count()) } else { "off".into() }, sky.sun_heading(), sky.sun_elevation());
                    // Processor time a frame over the period: this (the main) thread's and the
                    // whole process's, which a display's frame cap does not hide as it does
                    // the frame time.
                    if let (Some(main), Some(all)) = (crate::profile::thread_cpu_secs(), crate::profile::process_cpu_secs()) {
                        if let Some((m0, a0)) = cpu_at.replace((main, all)) {
                            let n = f64::from(acc.3.max(1));
                            info!("cpu time: main thread {:.2} ms a frame, process {:.2} ms a frame", (main - m0) * 1e3 / n, (all - a0) * 1e3 / n);
                        }
                    }
                    // Where the process's time went: each thread's processor time over the
                    // same period, summed by the thread's name into groups (render thread,
                    // read pool, Bevy's pools, ...: `profile::threads_line`). Read only here,
                    // once a period; no line where the threads cannot be read.
                    if let Some(now) = crate::profile::threads_cpu() {
                        if let Some(before) = threads_at.as_deref() {
                            info!("{}", crate::profile::threads_line(before, &now, acc.3));
                        }
                        *threads_at = Some(now);
                    }
                    // The GPU's time in the passes that cost the most (ms, about the last
                    // second's average).
                    let mut passes: Vec<(String, f64)> = store
                        .iter()
                        .filter(|d| d.path().as_str().starts_with("render/") && d.path().as_str().ends_with("/elapsed_gpu"))
                        .filter_map(|d| Some((d.path().as_str().trim_start_matches("render/").trim_end_matches("/elapsed_gpu").to_string(), d.average()?)))
                        .collect();
                    passes.sort_by(|a, b| b.1.total_cmp(&a.1));
                    let is_real_top = |n: &str| !n.contains('/') && !n.starts_with("enc:") && !n.starts_with("zz:");
                    let total: f64 = passes.iter().filter(|(n, _)| is_real_top(n)).map(|(_, t)| t).sum();
                    let list: Vec<String> = passes.iter().filter(|(n, _)| is_real_top(n)).take(12).map(|(n, t)| format!("{n} {t:.2}")).collect();
                    let wall = passes.iter().find(|(n, _)| n == "zz:frame_gpu_wall").map(|(_, t)| format!(" (wall {t:.2} ms)")).unwrap_or_default();
                    info!("gpu time: {total:.2} ms{wall} in all top-level passes; {}", list.join(", "));
                    // FSR's parts (fsr.rs sub-spans): AMD's upscaler and NVForever's passes.
                    let fsr: Vec<String> = passes.iter().filter_map(|(n, t)| n.strip_prefix("nvf_fsr_3_1/").map(|part| format!("{part} {t:.3}"))).collect();
                    if !fsr.is_empty() {
                        info!("gpu time in FSR: {}", fsr.join(", "));
                    }
                    // The screen-space bounce light's stages (ssgi.rs sub-spans, #5222).
                    let ssgi: Vec<String> = passes.iter().filter_map(|(n, t)| n.strip_prefix("nvf_ssgi/").map(|part| format!("{part} {t:.3}"))).collect();
                    if !ssgi.is_empty() {
                        info!("gpu time in SSGI: {}", ssgi.join(", "));
                    }
                    // The player's fixed steps over the whole period (none logged when no
                    // frame was played).
                    if let Some(line) = phys_load.take_line() {
                        info!("{line}");
                    }
                    // What the shadow passes draw (Bevy times no shadow pass): the casters
                    // in each cascade of each light with shadows, per view.
                    let mut casters = Vec::new();
                    for (name, light, cascades) in &lights {
                        if !light.shadow_maps_enabled {
                            continue;
                        }
                        let name = name.map_or("light", |n| n.as_str());
                        for (view, per_cascade) in &cascades.entities {
                            let view = views.get(*view).ok().flatten().map_or("view", |n| n.as_str());
                            let counts: Vec<String> = per_cascade.iter().map(|c| c.entities.len().to_string()).collect();
                            casters.push(format!("{name} for {view}: [{}]", counts.join(", ")));
                        }
                    }
                    info!("shadow casters per cascade: {}", if casters.is_empty() { "none (sun shadows off)".to_string() } else { casters.join("; ") });
                    if !casters.is_empty() {
                        info!("shadow thinning: ratio {}; {} of {} references ({} meshes) far and small cast none", thin.ratio, thin.refs.1, thin.refs.0, thin.thinned);
                        // What the sun's last cascade draws: meshes of placed references by
                        // their angular size (radius / distance), and the other meshes.
                        let buckets = crate::shadow_thin::SIZE_BUCKETS;
                        for (name, light, cascades) in &lights {
                            if !light.shadow_maps_enabled || name.is_none_or(|n| n.as_str() != "Sun") {
                                continue;
                            }
                            for per_cascade in cascades.entities.values() {
                                let Some(last) = per_cascade.last() else { continue };
                                let (mut near, mut other, mut unjudged) = (0, 0, 0);
                                let mut by_size = [0usize; 7];
                                for e in last.entities.iter() {
                                    match refs.get(*e).ok().map(|r| thin.sizes.get(&r.0)) {
                                        None => other += 1,
                                        Some(None) => unjudged += 1,
                                        Some(Some(None)) => near += 1,
                                        Some(Some(Some(v))) => by_size[buckets.iter().position(|b| *v < *b).unwrap_or(buckets.len())] += 1,
                                    }
                                }
                                let sizes: Vec<String> = by_size.iter().enumerate().map(|(i, n)| match i {
                                    0 => format!("<{} {n}", buckets[0]),
                                    i if i == buckets.len() => format!(">={} {n}", buckets[i - 1]),
                                    i => format!("{}-{} {n}", buckets[i - 1], buckets[i]),
                                }).collect();
                                info!("sun's last cascade: {} meshes; placed references within {} units {near}, by angular size {}; not judged {unjudged}; other meshes (terrain, trees, LOD, effects) {other}", last.entities.len(), crate::shadow_thin::NEAR, sizes.join(", "));
                            }
                        }
                    }
                    let next = acc.4 + 1;
                    *acc = (0.0, 0.0, 0.0, 0, next);
                    if !ft.cycle.is_empty() {
                        let step = ft.cycle[next % ft.cycle.len()];
                        *g = step.graphics;
                        apply_shadow_step(&mut commands, &sky, start, &step);
                    }
                }
            });
        }
    }

    /// Read the adapter's sample counts for the view's formats once the renderer has its
    /// adapter (#7298), and lower a `--msaa 2` (or a saved 2x) the device cannot draw.
    /// No render app (unit tests): no adapter is recorded and every count stands.
    fn finish(&self, app: &mut App) {
        let support = app
            .get_sub_app(bevy::render::RenderApp)
            .map(|render| {
                render
                    .world()
                    .get_resource::<bevy::render::renderer::RenderAdapter>()
                    .map_or(MsaaSupport(0), adapter_msaa_support)
            })
            .unwrap_or_default();
        app.insert_resource(support);
        let mut setting = app.world_mut().resource_mut::<MsaaSetting>();
        let drawn = supported_samples(setting.0, support);
        if drawn != setting.0 {
            info!("graphics: multisampling {} is not supported by this device's view formats; using {}", msaa_name(setting.0), msaa_name(drawn));
            setting.0 = drawn;
        }
    }
}

/// The sun's shadows of a `--graphics-cycle` set: `start` (on, distance, cascade layout,
/// thinning) as at the start, changed by the set's keys. `cascades=<n>` asks for `n`
/// cascades in the spacing every count had before #2843 (`sky::CascadeLayout::Spaced`),
/// so that `cascades=3` still measures the 3 cascades of before against the modes'
/// layouts; a set without it keeps the start's layout (Quality's, or Performance's with
/// `--sun-shadows=performance`).
fn apply_shadow_step(commands: &mut Commands, sky: &SkyState, start: (bool, f32, crate::sky::CascadeLayout, f32), step: &CycleStep) {
    let on = start.0 && !step.no_sun_shadows;
    let distance = step.shadow_distance.unwrap_or(start.1);
    let cascades = step.cascades.map_or(start.2, crate::sky::CascadeLayout::Spaced);
    let ratio = step.shadow_thin.unwrap_or(start.3);
    commands.queue(move |w: &mut World| {
        let mut thin = w.resource_mut::<crate::shadow_thin::ShadowThin>();
        if thin.ratio != ratio {
            thin.ratio = ratio;
        }
    });
    if on != sky.shadows || distance != sky.shadow_distance || cascades != sky.shadow_layout {
        commands.queue(move |w: &mut World| {
            let mut sky = w.resource_mut::<SkyState>();
            sky.shadow_distance = distance;
            sky.shadow_layout = cascades;
            crate::sky::set_shadows(w, on);
        });
    }
}

/// The moon's shadows (the sun's light below the horizon) reach this far, in one cascade
/// [engineering choice, owner
/// 2026-11-02 (#1369): by night the light is dimmer and softer and the dark hides the far
/// shadows; by day's settings they cost about 2.5 ms on the Strip at 22:00, RTX 4070].
pub const MOON_SHADOW_DISTANCE: f32 = 3_000.0;
/// On the sun while it casts the moon's shadows (#8996): its one cascade fades to unshadowed
/// over the outer part of [`MOON_SHADOW_DISTANCE`] ([`far_fade_span`]) instead of ending in
/// a hard edge across the facades 3,000 units away [engineering choice]. Mirrored onto the
/// render world as bevy_pbr's `NvfShadowFarFade` ([`extract_shadow_far_fade`]), which
/// the vendored `shadows.wesl` `fetch_directional_shadow` reads. Not by day: the day's
/// last cascade hands on to the terrain's shadow-height map past its far bound
/// (sun_visibility.rs), and the day's look is left as it was.
#[derive(Component, Clone, Copy, Default, Debug, PartialEq)]
pub struct ShadowFarFade;

/// Where a far-fading light's last cascade starts to fade and where it is unshadowed, in
/// game units from the camera, for its cascades `config` (the vendored `shadows.wesl`
/// `fetch_directional_shadow` computes the same on the GPU): over the same outer share of
/// the last far bound over which a cascade blends into the next (`overlap_proportion`).
/// The moon's: 2,400 to 3,000.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn far_fade_span(config: &CascadeShadowConfig) -> Option<(f32, f32)> {
    let far = *config.bounds.last()?;
    Some(((1.0 - config.overlap_proportion) * far, far))
}

/// Mirror [`ShadowFarFade`] onto the render-world entity of each [`Sun`] as bevy_pbr's
/// `NvfShadowFarFade` (the way ssao_lighting.rs mirrors the primary key light).
#[allow(clippy::type_complexity)]
fn extract_shadow_far_fade(
    mut commands: Commands,
    suns: bevy::render::Extract<Query<(bevy::render::sync_world::RenderEntity, Has<ShadowFarFade>), With<Sun>>>,
    marked: Query<Entity, With<bevy::pbr::NvfShadowFarFade>>,
) {
    for e in &marked {
        if !suns.iter().any(|(s, fade)| fade && s == e) {
            commands.entity(e).try_remove::<bevy::pbr::NvfShadowFarFade>();
        }
    }
    for (e, fade) in &suns {
        if fade && !marked.contains(e) {
            commands.entity(e).try_insert(bevy::pbr::NvfShadowFarFade);
        }
    }
}

/// Below this share of its strength (the fade at the horizon) the sun or moon casts no
/// shadows at all: its maps are not drawn [engineering choice: at a tenth of the light the
/// shadow is too faint to see go].
const SHADOW_FADED: f32 = 0.1;

/// Which shadows the sun's light casts at the sun's current height, or indoors.
#[derive(Clone, Copy, PartialEq, Debug)]
enum SunShadows {
    Day,
    Moon,
    Faded,
    /// In an interior with lighting of its own, with the No sun shadows indoors row on: none
    /// ([`shadow_key_of`], `crate::sky::interior_sun_unshadowed`).
    Indoors,
}

impl SunShadows {
    /// For the sun's height above the horizon (below 0: the moon) and the light's fade.
    /// Indoors the sun is the cell's directional light (XCLL), which has nothing to do with
    /// the hour outside: it casts the day's shadows. With the No sun shadows indoors row on
    /// it casts none ([`SunShadows::Indoors`], [`shadow_key_of`], #5246) [design: the sun's
    /// cascades out to the shadow distance (8,000 units by default) were culled and drawn in
    /// every interior, 2.1% + 5.1% of the CPU on the Lucky 38's casino floor, 0.17 ms of GPU
    /// in Doc Mitchell's house (#5246's trace) [observed]; whether the original shadows from
    /// it is observer check #101, open, so the saving is opt-in: maintainer 2026-12-13].
    /// Lamps indoors keep their own shadows (rt_shadows.rs), the contact shadows stay.
    fn at(indoors: bool, height: f32, fade: f32) -> Self {
        if indoors {
            SunShadows::Day
        } else if fade < SHADOW_FADED {
            SunShadows::Faded
        } else if height < 0.0 {
            SunShadows::Moon
        } else {
            SunShadows::Day
        }
    }
}

/// What the sun's shadows depend on: the phase and the shadow settings.
#[derive(Clone, Copy, PartialEq, Debug)]
struct SunShadowKey {
    phase: SunShadows,
    shadows: bool,
    distance: f32,
    reach: f32,
    cascades: crate::sky::CascadeLayout,
    /// The shadow maps' side (the Shadow resolution row): Quality's layout follows it.
    map: usize,
}

impl SunShadowKey {
    /// The cascades the sun casts under this key: by day the settings' layout, by night the
    /// moon's single cascade; none with the shadows off, a shadow distance of 0
    /// (`crate::sky::casts_sun_shadows`), the light faded at the horizon or indoors with the
    /// No sun shadows indoors row on.
    fn wanted(&self) -> Option<CascadeShadowConfig> {
        match self.phase {
            _ if !crate::sky::casts_sun_shadows(self.shadows, self.distance) => None,
            SunShadows::Faded | SunShadows::Indoors => None,
            SunShadows::Moon => Some(crate::sky::shadow_cascades(MOON_SHADOW_DISTANCE.min(self.distance), 1.0, crate::sky::CascadeLayout::Spaced(1), self.map)),
            SunShadows::Day => Some(crate::sky::shadow_cascades(self.distance, self.reach, self.cascades, self.map)),
        }
    }
    /// Whether the sun's last cascade fades out under this key ([`ShadowFarFade`]): while
    /// it casts the moon's shadows.
    fn far_fade(&self) -> bool {
        self.phase == SunShadows::Moon && self.wanted().is_some()
    }
}

/// The phase for the sun's height now (the day's indoors; none indoors with the No sun
/// shadows indoors row on, #5246) and the shadow settings, with shadow maps `map` texels on
/// a side.
fn shadow_key_of(sky: &SkyState, map: usize) -> SunShadowKey {
    let indoors = sky.interior.is_some();
    let (height, fade) = if indoors { (1.0, 1.0) } else { crate::sky::sun_height_and_fade(sky) };
    SunShadowKey {
        phase: if crate::sky::interior_sun_unshadowed(sky) { SunShadows::Indoors } else { SunShadows::at(indoors, height, fade) },
        shadows: sky.shadows,
        distance: sky.shadow_distance,
        reach: sky.shadow_reach,
        cascades: sky.shadow_layout,
        map,
    }
}

/// [`shadow_key_of`] the sky now and the maps' side now.
fn sun_shadow_key(sky: Res<SkyState>, map: Option<Res<DirectionalLightShadowMap>>) -> SunShadowKey {
    shadow_key_of(&sky, crate::sky::map_side(map.as_deref()))
}

/// The sun's shadow quality for the hour: by day the settings' cascade layout, reach and
/// map size (Quality's layout follows the Shadow resolution row's maps);
/// by night the moon's cheaper ones ([`MOON_SHADOW_DISTANCE`]); none while the light is
/// faded at the horizon. Applied when the phase or a shadow setting changes, and again when
/// a sun is spawned (a worldspace switch makes a new one with the day's cascades) or someone
/// else puts cascades on it ([`apply`], [`crate::sky::set_shadows`] with an unchanged value).
/// It writes the cascades in place, so its own writes do not count as someone else's.
#[allow(clippy::type_complexity)]
fn sun_shadow_quality(
    In(key): In<SunShadowKey>,
    mut commands: Commands,
    new_suns: Query<(), Added<Sun>>,
    mut suns: Query<(Entity, &mut DirectionalLight, Option<&mut CascadeShadowConfig>, Has<ShadowFarFade>), With<Sun>>,
    mut done: Local<Option<SunShadowKey>>,
) {
    if suns.is_empty() {
        return;
    }
    let replaced = !new_suns.is_empty() || suns.iter_mut().any(|(_, _, c, _)| c.is_some_and(|c| c.is_changed()));
    if !replaced && *done == Some(key) {
        return;
    }
    let phase = key.phase;
    if done.is_some_and(|d| d.phase != phase) {
        info!("sun shadows: {phase:?}");
    }
    *done = Some(key);
    // None with the shadows off, the light faded, indoors with the No sun shadows indoors row
    // on or a shadow distance of 0% (the menu overhaul): [`SunShadowKey::wanted`].
    let want = key.wanted();
    let on = want.is_some();
    let fade = key.far_fade();
    for (e, mut light, cascades, faded) in &mut suns {
        if light.shadow_maps_enabled != on {
            light.shadow_maps_enabled = on;
        }
        if fade && !faded {
            commands.entity(e).insert(ShadowFarFade);
        } else if !fade && faded {
            commands.entity(e).remove::<ShadowFarFade>();
        }
        if let Some(want) = want.clone() {
            match cascades {
                Some(mut c) => *c = want,
                None => {
                    commands.entity(e).insert(want);
                }
            }
        }
    }
}

/// Put the improvements that are on onto the main camera and the sun, take those that are
/// off away (when a switch changes, and once at the start).
///
/// What every temporal upscaler needs follows the effective upscaler (`temporal`: the HDR
/// view, the depth and motion prepasses, the jitter and mip bias, blended cut-outs drawn
/// alpha-tested, multisampling and the other anti-aliasing replaced); FSR's own sharpening and
/// component follow FSR alone, and DLSS's component DLSS alone
/// (`upscaler::effective_temporal`).
/// The render scale `apply` last put on the cameras (its `done` state's last field).
#[allow(clippy::type_complexity)]
fn done_scale(done: &Option<(Graphics, Msaa, bool, UpscalerChoice, Vec<Entity>, bool, bool, Option<UVec2>)>) -> Option<UVec2> {
    done.as_ref().and_then(|d| d.7)
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn apply(
    mut commands: Commands,
    g: Res<Graphics>,
    msaa: Res<MsaaSetting>,
    fsr_support: Res<crate::fsr::FsrSupport>,
    status: Option<Res<UpscalerStatus>>,
    mut sky: ResMut<SkyState>,
    cams: Query<(Entity, &Msaa, Option<&FsrUpscaling>, Option<&DlssUpscaling>, Option<&crate::upscaler::sgsr2::Sgsr2Upscaling>, Option<&crate::upscaler::scale::BilinearUpscaling>, Has<crate::taa::TemporalAa>, Has<Fxaa>, Has<Smaa>), With<FlyCam>>,
    suns: Query<(Entity, &DirectionalLight), With<Sun>>,
    eye: Res<crate::eye_adapt::EyeCurve>,
    cutouts: Option<ResMut<nvf_assets::nif_material::BlendedCutouts>>,
    map: Option<Res<DirectionalLightShadowMap>>,
    mut done: Local<Option<(Graphics, Msaa, bool, UpscalerChoice, Vec<Entity>, bool, bool, Option<UVec2>)>>,
    scale_wanted: Option<Res<crate::upscaler::scale::RenderScaleWanted>>,
    scaled: Query<&crate::upscaler::scale::RenderScale, With<FlyCam>>,
    work: Option<ResMut<crate::quality_probe::Work>>,
    air: Option<Res<crate::medium_air_demand::AirWanted>>,
) {
    let cam_count = cams.iter().count();
    if cam_count == 0 {
        return;
    }
    let upscaler = crate::upscaler::effective_temporal(g.upscaler, fsr_support.0, status.as_deref());
    // FSR's preparation and pass draw FSR and MetalFX alike (`metalfx` picks the reconstruction).
    let (fsr, dlss, sgsr2, metalfx) = (upscaler.fsr_pipeline(), upscaler.dlss(), upscaler.sgsr2(), upscaler.metalfx().is_some());
    let temporal = upscaler.is_temporal();
    // The Upscaler row's Bilinear (#2414, upscaler/scale.rs): the plain render scale at the
    // mode's size. Not temporal: no motion vectors, jitter or history; FXAA and SMAA stay.
    let bilinear = upscaler.bilinear();
    // A plain render scale (upscaler/scale.rs, full screen below the display's size on
    // macOS, Wayland and AMD in Windows, or with no video mode of that size): only without
    // an upscaler (temporal or Bilinear), which already draws below the window's size. It needs the
    // single-sampled HDR view the upscalers' common preparation needs.
    let asked_scale = scale_wanted.and_then(|w| w.0);
    let upscaling = upscaler != UpscalerChoice::Off;
    let scale = asked_scale.filter(|_| !upscaling);
    // Said when a temporal upscaler takes the render scale's place, since `window_mode`
    // announced the scale without knowing the upscaler.
    // (A static: `apply` is at Bevy's limit of system parameters.)
    static SET_ASIDE: std::sync::Mutex<Option<(UVec2, UpscalerChoice)>> = std::sync::Mutex::new(None);
    let aside = asked_scale.filter(|_| upscaling).map(|s| (s, upscaler));
    if let Ok(mut said) = SET_ASIDE.lock() {
        if *said != aside {
            if let Some((s, u)) = aside {
                info!("graphics: render scale {}x{} set aside: {} draws below the window's size instead", s.x, s.y, u.upscaler().name());
            }
            *said = aside;
        }
    }
    let single_sampled = temporal || scale.is_some() || bilinear.is_some();
    // TAA steps aside under the render scale as under an upscaler: its jitter and mip bias
    // would be the scale's zeros (`scale::policy`), and it would resolve the stretched picture.
    let taa_on = g.screen_aa == ScreenAa::Taa && !single_sampled;
    // Blended shapes that draw the same as cut-outs (the corn rows) are cut-outs for a
    // temporal upscaler, which needs their depth and motion (nif_material::BlendedCutouts).
    if let Some(mut cutouts) = cutouts {
        cutouts.set_if_neq(nvf_assets::nif_material::BlendedCutouts(temporal));
    }
    let want_msaa = if g.screen_aa == ScreenAa::Off && !single_sampled { msaa.0 } else { Msaa::Off };
    let aa_matches = cams.iter().all(|(_, actual_msaa, actual_fsr, actual_dlss, actual_sgsr2, actual_bilinear, taa, fxaa, smaa)| {
        *actual_msaa == want_msaa && actual_fsr.map(|f| (f.quality, f.metalfx)) == fsr.map(|q| (q, metalfx)) && actual_dlss.map(|d| d.quality) == dlss
            && actual_sgsr2.map(|s| s.0) == sgsr2
            && actual_bilinear.map(|b| b.0) == bilinear
            && taa == taa_on
            && fxaa == (g.screen_aa == ScreenAa::Fxaa && !temporal)
            && smaa == (g.screen_aa == ScreenAa::Smaa && !temporal)
    }) && (scaled.iter().count() == if scale.is_some() { cam_count } else { 0 })
        && scaled.iter().all(|s| Some(s.0) == scale);
    let mut entities: Vec<Entity> = cams.iter().map(|c| c.0).chain(suns.iter().map(|s| s.0)).collect();
    entities.sort_unstable();
    // The light in the air (medium_air_demand.rs) and live HDR output (hdr.rs) keep the main
    // view HDR even when glow and upscaling are off; absent (tests, or before its plugin) air
    // counts as off. Track `hdr` so live Display-page HDR switches re-apply `Hdr` (#5065).
    let air = air.is_some_and(|a| a.0);
    let hdr = crate::hdr::on();
    if aa_matches && done.as_ref().is_some_and(|(d, m, supported, effective, previous, was_air, was_hdr, _)| *d == *g && *m == msaa.0 && *supported == fsr_support.0 && *effective == upscaler && *previous == entities && *was_air == air && *was_hdr == hdr && done_scale(&done) == scale) {
        return;
    }
    let first = done.is_none();
    let msaa_changed = done.as_ref().is_some_and(|(previous, saved, _, effective, .., previous_scale)| {
        let previous_effective = if previous.screen_aa == ScreenAa::Off && *effective == UpscalerChoice::Off && previous_scale.is_none() { *saved } else { Msaa::Off };
        previous_effective != want_msaa || *saved != msaa.0
    });
    let sgsr2_changed = done.as_ref().is_none_or(|(_, _, _, effective, ..)| effective.sgsr2() != sgsr2);
    let fsr_changed = done.as_ref().is_none_or(|(_, _, _, effective, ..)| effective.fsr_pipeline() != fsr);
    let dlss_changed = done.as_ref().is_none_or(|(_, _, _, effective, ..)| effective.dlss() != dlss);
    let bilinear_changed = done.as_ref().is_none_or(|(_, _, _, effective, ..)| effective.bilinear() != bilinear);
    *done = Some((*g, msaa.0, fsr_support.0, upscaler, entities, air, hdr, scale));
    if let Some(mut work) = work {
        work.graphics += 1;
    }
    for (cam, cam_msaa, ..) in &cams {
        let mut e = commands.entity(cam);
        if g.ambient_occlusion {
            e.insert(AmbientOcclusion::at(g.ambient_occlusion_level));
        } else {
            e.remove::<AmbientOcclusion>();
        }
        // FSR already runs its own RCAS sharpening; do not sharpen the picture twice. MetalFX
        // has no sharpening of its own here, so the separate pass runs for it as it does natively
        // [design].
        let post_sharpen = g.sharpen && upscaler.fsr().is_none();
        if g.bloom || post_sharpen {
            let fx = PostEffects::new_with_hdr_glow(g.bloom, post_sharpen, nvf_assets::authored::physical_pbr() && g.glow);
            e.insert((fx, crate::post::PostEffectsBase(fx.params)));
        } else {
            e.remove::<(PostEffects, crate::post::PostEffectsBase)>();
        }
        // The light glow: an HDR main view (values over 1 kept until the tonemapper) and
        // Bevy's energy-conserving bloom on it, its strength and the bright pass's set
        // every frame from the image space (post.rs `image_space_glow`). The enhanced
        // Bloom adds to it (owner's playtest 2026-10-25: with Bloom on, the Strip's neon
        // had no glow at all).
        if g.glow {
            e.insert((bevy::camera::Hdr, crate::post::glow_bloom(), crate::post::ImageSpaceGlow));
        } else {
            e.remove::<(bevy::post_process::bloom::Bloom, bevy::camera::Hdr, crate::post::ImageSpaceGlow)>();
        }
        // HDR output (hdr.rs) keeps the main view in fp16 so its highlights band no more
        // than the screen's.
        // The volumetric medium's far buffer is composed in the linear HDR picture before
        // tonemapping (medium.rs, volumetric_clouds.rs), so its row keeps the view HDR whatever
        // the glow and the upscaler say [design, #3032 decision 10]; the light in the air of
        // stage 3 likewise.
        // The Interior light beams row (room_beam_pass.rs) composes its shafts into the HDR
        // picture; on High it keeps the view HDR indoors and outdoors alike, so the camera is
        // not reconfigured at every door [design, #4698; docs/design/room-beams.md].
        // Physical lighting works on linear light up to the tonemapper (§3.25).
        // The screen-space reflections (#6151) read the surface buffer, which HDR views alone get
        // (surface_buffer.rs `decide`), and add to the picture in linear light.
        if temporal || g.volumetric_clouds || scale.is_some() || bilinear.is_some() || hdr || air || g.interior_beams || nvf_assets::authored::physical_pbr() || crate::ssgi::effective_enabled(g.ssgi) || crate::surface_buffer::reflect::running() {
            e.insert(bevy::camera::Hdr);
        }
        // Eye adaptation (eye_adapt.rs) and the bright pass need the HDR view; each has
        // its own switch.
        if (g.glow || nvf_assets::authored::physical_pbr()) && g.eye_adaptation {
            e.insert(crate::eye_adapt::auto_exposure(&eye));
        } else {
            e.remove::<bevy::post_process::auto_exposure::AutoExposure>();
        }
        if g.glow && g.neon_glow {
            e.insert(crate::post::BrightPass::default());
        } else {
            e.remove::<crate::post::BrightPass>();
        }
        // Anti-aliasing after the picture replaces the multisampling.
        if *cam_msaa != want_msaa {
            e.insert(want_msaa);
        }
        if taa_on {
            e.insert(crate::taa::components());
        } else {
            e.remove::<(crate::taa::TemporalAa, TemporalJitter, MipBias)>();
        }
        if let Some(quality) = fsr {
            e.insert((
                FsrUpscaling { quality, sharpness: if g.sharpen && !metalfx { 0.2 } else { 0.0 }, metalfx },
                bevy::core_pipeline::prepass::DepthPrepass,
                bevy::core_pipeline::prepass::MotionVectorPrepass,
                TemporalJitter::default(),
                MipBias(-1.0),
            ));
        } else {
            e.remove::<FsrUpscaling>();
        }
        if let Some(quality) = dlss {
            e.insert((
                DlssUpscaling { quality },
                bevy::core_pipeline::prepass::DepthPrepass,
                bevy::core_pipeline::prepass::MotionVectorPrepass,
                TemporalJitter::default(),
                MipBias(-1.0),
            ));
        } else {
            e.remove::<DlssUpscaling>();
        }
        if let Some(quality) = sgsr2 {
            e.insert((crate::upscaler::sgsr2::Sgsr2Upscaling(quality), TemporalJitter::default(), MipBias(-1.0)));
        } else {
            e.remove::<crate::upscaler::sgsr2::Sgsr2Upscaling>();
        }
        match bilinear {
            Some(quality) => {
                // As the render scale below: the common preparation's view query needs the
                // jitter and mip bias, both zero (`scale::bilinear_policy`).
                e.insert((crate::upscaler::scale::BilinearUpscaling(quality), TemporalJitter::default(), MipBias(0.0)));
            }
            None => {
                e.remove::<crate::upscaler::scale::BilinearUpscaling>();
            }
        }
        if !temporal {
            e.remove::<bevy::core_pipeline::prepass::MotionVectorPrepass>();
        }
        match scale {
            Some(asked) => {
                // The common preparation's view query needs the jitter and mip bias (zero
                // here: `scale::policy`), which the anti-aliasing above removes without TAA.
                e.insert((crate::upscaler::scale::RenderScale(asked), TemporalJitter::default(), MipBias(0.0)));
            }
            None => {
                e.remove::<crate::upscaler::scale::RenderScale>();
            }
        }
        if g.screen_aa == ScreenAa::Fxaa && !temporal {
            e.insert(Fxaa::default());
        } else {
            e.remove::<Fxaa>();
        }
        if g.screen_aa == ScreenAa::Smaa && !temporal {
            e.insert(Smaa::default());
        } else {
            e.remove::<Smaa>();
        }
        // Without the component Bevy filters as Gaussian: vanilla leaves the camera as it was.
        if g.shadow_filter == ShadowFilteringMethod::Gaussian {
            e.remove::<ShadowFilteringMethod>();
        } else {
            e.insert(g.shadow_filter);
        }
        if g.light_shafts {
            e.insert(LightShafts::default());
        } else {
            e.remove::<LightShafts>();
        }
        if g.heat_haze {
            e.insert(crate::heat_haze::HeatHaze::default());
        } else {
            e.remove::<crate::heat_haze::HeatHaze>();
        }
        if crate::ssgi::effective_enabled(g.ssgi) {
            e.insert(crate::ssgi::ScreenSpaceGi::default());
        } else {
            e.remove::<crate::ssgi::ScreenSpaceGi>();
        }
    }
    let reach = if g.fine_shadows { FINE_SHADOW_REACH } else { 1.0 };
    let reach_changed = sky.shadow_reach != reach;
    if reach_changed {
        sky.shadow_reach = reach;
    }
    for (e, light) in &suns {
        if light.shadow_maps_enabled && (reach_changed || first) {
            commands.entity(e).insert(crate::sky::shadow_cascades(sky.shadow_distance, sky.shadow_reach, sky.shadow_layout, crate::sky::map_side(map.as_deref())));
        }
    }
    if !first {
        info!("graphics: {}", g.describe());
    }
    if msaa_changed {
        info!("graphics: multisampling {}", msaa_name(want_msaa));
    }
    if let Some(quality) = fsr.filter(|_| fsr_changed) {
        info!("graphics: FSR {quality:?} active; native anti-aliasing off");
    }
    if let Some(quality) = dlss.filter(|_| dlss_changed) {
        info!("graphics: DLSS {quality:?} active; native anti-aliasing off");
    }
    if let Some(quality) = sgsr2.filter(|_| sgsr2_changed) {
        info!("graphics: SGSR 2 {} active; native anti-aliasing off", quality.name());
    }
    if let Some(quality) = bilinear.filter(|_| bilinear_changed) {
        info!("graphics: Bilinear {} active; no motion vectors or temporal pass, multisampling and TAA off", quality.name());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `apply` reads the process-wide HDR flag (`crate::hdr::on`), so every test built on this
    /// app holds `crate::hdr::test_lock()`: another test flipping the flag mid-test would
    /// make `apply` run in full again and move change ticks (#6814).
    fn aa_app(screen_aa: ScreenAa, supported: bool) -> (App, Entity) {
        let mut app = App::new();
        let mut graphics = Graphics::preset(Preset::Vanilla);
        graphics.screen_aa = screen_aa;
        app.insert_resource(graphics)
            .insert_resource(MsaaSetting(Msaa::Sample8))
            .insert_resource(crate::fsr::FsrSupport(supported))
            .init_resource::<SkyState>()
            .init_resource::<Assets<bevy::post_process::auto_exposure::AutoExposureCompensationCurve>>()
            .init_resource::<Assets<Image>>()
            .init_resource::<crate::eye_adapt::EyeCurve>()
            .add_systems(Update, apply);
        let camera = app.world_mut().spawn((FlyCam { yaw: 0.0, pitch: 0.0, speed: 800.0 }, Msaa::Sample8)).id();
        app.world_mut().spawn((Sun, DirectionalLight::default()));
        (app, camera)
    }

    fn assert_native_aa(app: &App, camera: Entity, selected: ScreenAa) {
        let camera = app.world().entity(camera);
        assert!(!camera.contains::<FsrUpscaling>());
        assert_eq!(*camera.get::<Msaa>().unwrap(), if selected == ScreenAa::Off { Msaa::Sample8 } else { Msaa::Off });
        assert_eq!(camera.contains::<crate::taa::TemporalAa>(), selected == ScreenAa::Taa);
        assert_eq!(camera.contains::<TemporalJitter>(), selected == ScreenAa::Taa);
        assert_eq!(camera.contains::<MipBias>(), selected == ScreenAa::Taa);
        assert_eq!(camera.contains::<Fxaa>(), selected == ScreenAa::Fxaa);
        assert_eq!(camera.contains::<Smaa>(), selected == ScreenAa::Smaa);
        assert!(!camera.contains::<bevy::core_pipeline::prepass::MotionVectorPrepass>());
    }

    #[test]
    fn fsr_exclusively_owns_aa_and_off_restores_the_saved_native_choice() {
        let _hdr = crate::hdr::test_lock();
        for selected in [ScreenAa::Off, ScreenAa::Taa, ScreenAa::Fxaa, ScreenAa::Smaa] {
            for quality in FSR_CHOICES.into_iter().filter_map(|(_, m)| m.quality()) {
                let (mut app, camera) = aa_app(selected, true);
                app.update();
                assert_native_aa(&app, camera, selected);

                app.world_mut().resource_mut::<Graphics>().set_fsr(Some(quality));
                app.update();
                let entity = app.world().entity(camera);
                assert_eq!(entity.get::<FsrUpscaling>().unwrap().quality, quality);
                assert_eq!(*entity.get::<Msaa>().unwrap(), Msaa::Off);
                assert!(!entity.contains::<crate::taa::TemporalAa>());
                assert!(!entity.contains::<Fxaa>());
                assert!(!entity.contains::<Smaa>());
                assert!(entity.contains::<TemporalJitter>());
                assert!(entity.contains::<bevy::core_pipeline::prepass::MotionVectorPrepass>());
                assert!(entity.contains::<bevy::core_pipeline::prepass::DepthPrepass>());
                assert_eq!(app.world().resource::<Graphics>().screen_aa, selected, "FSR preserves the saved native AA choice");

                app.world_mut().resource_mut::<Graphics>().set_fsr(None);
                app.update();
                assert_native_aa(&app, camera, selected);
            }
        }
    }

    /// The render scale (upscaler/scale.rs): single-sampled and HDR with its zero jitter while
    /// on, TAA set aside like under an upscaler, and off leaves the native choice exactly as
    /// before it, with no jitter or mip bias left behind (#5424 review).
    #[test]
    fn the_render_scale_single_samples_and_off_restores_the_native_choice() {
        use crate::upscaler::scale::{RenderScale, RenderScaleWanted};
        let asked = UVec2::new(1920, 1080);
        for selected in [ScreenAa::Off, ScreenAa::Taa, ScreenAa::Fxaa, ScreenAa::Smaa] {
            let (mut app, camera) = aa_app(selected, true);
            app.insert_resource(RenderScaleWanted(None));
            app.update();
            assert_native_aa(&app, camera, selected);

            app.insert_resource(RenderScaleWanted(Some(asked)));
            app.update();
            let entity = app.world().entity(camera);
            assert_eq!(entity.get::<RenderScale>(), Some(&RenderScale(asked)), "{selected:?}");
            assert_eq!(*entity.get::<Msaa>().unwrap(), Msaa::Off);
            assert!(entity.contains::<bevy::camera::Hdr>());
            assert!(!entity.contains::<crate::taa::TemporalAa>(), "TAA steps aside under the scale");
            assert_eq!(entity.get::<MipBias>().map(|m| m.0), Some(0.0));
            assert!(entity.contains::<TemporalJitter>());
            assert_eq!(entity.contains::<Fxaa>(), selected == ScreenAa::Fxaa);
            assert_eq!(entity.contains::<Smaa>(), selected == ScreenAa::Smaa);
            assert_eq!(app.world().resource::<Graphics>().screen_aa, selected, "the scale keeps the saved native AA choice");

            app.insert_resource(RenderScaleWanted(None));
            app.update();
            assert!(!app.world().entity(camera).contains::<RenderScale>());
            assert_native_aa(&app, camera, selected);
        }
    }

    /// The Upscaler row's Bilinear (#2414): single-sampled and HDR with zero jitter and mip bias,
    /// no motion vectors and no temporal upscaler's component, TAA set aside but FXAA and SMAA
    /// kept; it is not temporal; Off restores the native choice exactly, nothing left behind.
    #[test]
    fn bilinear_has_no_motion_vectors_or_temporal_pass_and_off_restores_the_native_choice() {
        let _hdr = crate::hdr::test_lock();
        use crate::upscaler::scale::BilinearUpscaling;
        use crate::upscaler::prep::{self, UpscaleSettings};
        use crate::upscaler::{Session, Unavailable};
        // A session where nothing temporal can run: Bilinear draws all the same.
        let none = Session {
            streamline_loaded: false,
            dlss: crate::upscaler::DlssState::Unavailable(Unavailable::NotWindows),
            fsr: Some(Unavailable::FsrUnsupported),
            sgsr2: Some(Unavailable::Sgsr2Unsupported),
            metalfx: Some(Unavailable::MetalFxUnsupported),
        };
        for selected in [ScreenAa::Off, ScreenAa::Taa, ScreenAa::Fxaa, ScreenAa::Smaa] {
            for quality in [UpscaleQuality::Quality, UpscaleQuality::Performance] {
                let (mut app, camera) = aa_app(selected, false);
                app.insert_resource(UpscalerStatus::new(none));
                app.update();
                assert_native_aa(&app, camera, selected);

                let requested = UpscalerChoice::Bilinear(quality);
                app.world_mut().resource_mut::<Graphics>().upscaler = requested;
                app.world_mut().resource_mut::<UpscalerStatus>().update(requested);
                app.update();
                let entity = app.world().entity(camera);
                assert_eq!(entity.get::<BilinearUpscaling>(), Some(&BilinearUpscaling(quality)), "{selected:?}");
                assert!(!entity.contains::<bevy::core_pipeline::prepass::MotionVectorPrepass>(), "no motion vectors");
                assert!(!entity.contains::<FsrUpscaling>() && !entity.contains::<DlssUpscaling>() && !entity.contains::<crate::upscaler::sgsr2::Sgsr2Upscaling>(), "no temporal pass");
                assert!(!entity.contains::<crate::taa::TemporalAa>(), "TAA steps aside");
                assert!(!entity.contains::<crate::upscaler::scale::RenderScale>());
                assert_eq!(entity.get::<TemporalJitter>().map(|j| j.offset), Some(Vec2::ZERO), "no jitter");
                assert_eq!(entity.get::<MipBias>().map(|m| m.0), Some(0.0), "no mip bias");
                assert_eq!(*entity.get::<Msaa>().unwrap(), Msaa::Off);
                assert!(entity.contains::<bevy::camera::Hdr>());
                assert_eq!(entity.contains::<Fxaa>(), selected == ScreenAa::Fxaa, "FXAA stays");
                assert_eq!(entity.contains::<Smaa>(), selected == ScreenAa::Smaa, "SMAA stays");
                assert!(!crate::upscaler::temporal_active(app.world()) && !fsr_active(app.world()));
                assert_eq!(app.world().resource::<Graphics>().screen_aa, selected, "the saved native AA choice is kept");
                // The render world's settings for this camera: Bilinear, at FSR's size, no jitter.
                let settings = prep::camera_settings(None, None, None, false).or(entity.get::<BilinearUpscaling>().map(|b| UpscaleSettings::Bilinear(b.0))).unwrap();
                let policy = prep::policy(settings, UVec2::new(1920, 1080), &wgpu::Limits::default(), |_| panic!("not DLSS")).unwrap();
                assert_eq!((policy.render_size, policy.jitter_phases, policy.mip_bias), (quality.render_size(UVec2::new(1920, 1080)), 0, 0.0));

                app.world_mut().resource_mut::<Graphics>().upscaler = UpscalerChoice::Off;
                app.world_mut().resource_mut::<UpscalerStatus>().update(UpscalerChoice::Off);
                app.update();
                assert!(!app.world().entity(camera).contains::<BilinearUpscaling>());
                assert_native_aa(&app, camera, selected);
            }
        }
    }

    /// Bilinear wins over the macOS render scale, as a temporal upscaler does.
    #[test]
    fn bilinear_sets_the_render_scale_aside() {
        let _hdr = crate::hdr::test_lock();
        use crate::upscaler::scale::{BilinearUpscaling, RenderScale, RenderScaleWanted};
        let (mut app, camera) = aa_app(ScreenAa::Off, true);
        app.insert_resource(RenderScaleWanted(Some(UVec2::new(1920, 1080))));
        let requested = UpscalerChoice::Bilinear(crate::upscaler::UpscaleQuality::Balanced);
        app.world_mut().resource_mut::<Graphics>().upscaler = requested;
        let mut status = UpscalerStatus::new(crate::upscaler::Session::default());
        status.update(requested);
        app.insert_resource(status);
        app.update();
        let entity = app.world().entity(camera);
        assert!(entity.contains::<BilinearUpscaling>());
        assert!(!entity.contains::<RenderScale>());
    }

    /// A temporal upscaler wins over the render scale: no `RenderScale` while FSR draws.
    #[test]
    fn a_temporal_upscaler_sets_the_render_scale_aside() {
        use crate::upscaler::scale::{RenderScale, RenderScaleWanted};
        let (mut app, camera) = aa_app(ScreenAa::Off, true);
        app.insert_resource(RenderScaleWanted(Some(UVec2::new(1920, 1080))));
        app.world_mut().resource_mut::<Graphics>().set_fsr(Some(FsrQuality::Quality));
        app.update();
        let entity = app.world().entity(camera);
        assert!(entity.contains::<FsrUpscaling>());
        assert!(!entity.contains::<RenderScale>());
    }

    #[test]
    fn dlss_owns_aa_like_fsr_without_fsr_components_and_off_restores_the_saved_native_choice() {
        let _hdr = crate::hdr::test_lock();
        use crate::upscaler::{DlssState, Session, UpscaleQuality};
        let ready = Session { streamline_loaded: true, dlss: DlssState::Ready, fsr: None, sgsr2: None, metalfx: None };
        for selected in [ScreenAa::Off, ScreenAa::Taa, ScreenAa::Fxaa, ScreenAa::Smaa] {
            let (mut app, camera) = aa_app(selected, true);
            app.update();
            assert_native_aa(&app, camera, selected);

            let mut status = UpscalerStatus::new(ready);
            status.update(UpscalerChoice::Dlss(UpscaleQuality::Balanced));
            app.insert_resource(status);
            app.world_mut().resource_mut::<Graphics>().upscaler = UpscalerChoice::Dlss(UpscaleQuality::Balanced);
            app.update();
            let dlss_drawn = |app: &App| {
                let entity = app.world().entity(camera);
                assert_eq!(entity.get::<DlssUpscaling>().unwrap().quality, UpscaleQuality::Balanced);
                assert!(!entity.contains::<FsrUpscaling>(), "no FSR component while DLSS draws");
                assert_eq!(*entity.get::<Msaa>().unwrap(), Msaa::Off);
                assert!(!entity.contains::<crate::taa::TemporalAa>() && !entity.contains::<Fxaa>() && !entity.contains::<Smaa>());
                assert!(entity.contains::<TemporalJitter>() && entity.contains::<MipBias>());
                assert!(entity.contains::<bevy::core_pipeline::prepass::MotionVectorPrepass>());
                assert!(entity.contains::<bevy::core_pipeline::prepass::DepthPrepass>());
                assert!(entity.contains::<bevy::camera::Hdr>());
            };
            dlss_drawn(&app);
            assert_eq!(app.world().resource::<Graphics>().screen_aa, selected, "DLSS preserves the saved native AA choice");

            // FSR asked for while DLSS draws (Streamline loaded): FSR at once, never both.
            app.world_mut().resource_mut::<Graphics>().set_fsr(Some(FsrQuality::Quality));
            app.world_mut().resource_mut::<UpscalerStatus>().update(UpscalerChoice::Fsr(FsrQuality::Quality));
            app.update();
            let entity = app.world().entity(camera);
            assert_eq!(entity.get::<FsrUpscaling>().unwrap().quality, FsrQuality::Quality);
            assert!(!entity.contains::<DlssUpscaling>(), "no DLSS component while FSR draws");
            assert_eq!(*entity.get::<Msaa>().unwrap(), Msaa::Off);

            // Back to DLSS, then off: the saved native choice is back at once.
            app.world_mut().resource_mut::<Graphics>().upscaler = UpscalerChoice::Dlss(UpscaleQuality::Balanced);
            app.world_mut().resource_mut::<UpscalerStatus>().update(UpscalerChoice::Dlss(UpscaleQuality::Balanced));
            app.update();
            dlss_drawn(&app);
            app.world_mut().resource_mut::<Graphics>().set_fsr(None);
            app.world_mut().resource_mut::<UpscalerStatus>().update(UpscalerChoice::Off);
            app.update();
            assert_native_aa(&app, camera, selected);
            assert!(!app.world().entity(camera).contains::<DlssUpscaling>() && !app.world().entity(camera).contains::<FsrUpscaling>());
        }
    }

    /// Review P2 (2026-11-12): DLSS asked for while FSR draws in a session that started without
    /// Streamline (the files added since, or `NVF_DLSS_PRELOAD=0`): FSR keeps drawing (and
    /// frame generation's question stays yes) until the restart.
    #[test]
    fn fsr_keeps_drawing_while_dlss_waits_for_a_restart() {
        let _hdr = crate::hdr::test_lock();
        use crate::upscaler::{DlssState, Session, UpscaleQuality};
        let (mut app, camera) = aa_app(ScreenAa::Smaa, true);
        let stock = Session { streamline_loaded: false, dlss: DlssState::NotLoaded, fsr: None, sgsr2: None, metalfx: None };
        let mut status = UpscalerStatus::new(stock);
        status.update(UpscalerChoice::Fsr(UpscaleQuality::Balanced));
        app.insert_resource(status);
        app.world_mut().resource_mut::<Graphics>().set_fsr(Some(UpscaleQuality::Balanced));
        app.update();
        assert_eq!(app.world().entity(camera).get::<FsrUpscaling>().unwrap().quality, UpscaleQuality::Balanced);

        app.world_mut().resource_mut::<Graphics>().upscaler = UpscalerChoice::Dlss(UpscaleQuality::Quality);
        app.world_mut().resource_mut::<UpscalerStatus>().update(UpscalerChoice::Dlss(UpscaleQuality::Quality));
        assert!(app.world().resource::<UpscalerStatus>().restart_pending());
        app.update();
        let entity = app.world().entity(camera);
        assert_eq!(entity.get::<FsrUpscaling>().unwrap().quality, UpscaleQuality::Balanced, "FSR keeps drawing until the restart");
        assert!(!entity.contains::<DlssUpscaling>() && !entity.contains::<Smaa>());
        assert!(fsr_active(app.world()) && crate::upscaler::temporal_active(app.world()));
        assert_eq!(app.world().resource::<Graphics>().fsr(), None, "the request is DLSS");
    }

    /// The setting's DLSS, effective: the camera gets DLSS's component alone, the common
    /// preparation reads it as DLSS's (its policy from the size DLSS reports, no FSR state), the
    /// separate sharpening runs as it does natively (FSR's own is not there), and once DLSS's
    /// pass gives up (`EvaluateFailed`) the camera draws natively, not with FSR.
    #[test]
    fn a_dlss_camera_from_the_setting_gets_dlsss_policy_and_no_fsr_and_draws_natively_once_dlss_fails() {
        let _hdr = crate::hdr::test_lock();
        use crate::upscaler::prep::{self, UpscaleSettings};
        use crate::upscaler::{DlssState, Session, Unavailable};
        let (mut app, camera) = aa_app(ScreenAa::Fxaa, true);
        let requested = UpscalerChoice::Dlss(UpscaleQuality::Performance);
        {
            let mut g = app.world_mut().resource_mut::<Graphics>();
            g.sharpen = true;
            g.upscaler = requested;
        }
        let ready = Session { streamline_loaded: true, dlss: DlssState::Ready, fsr: None, sgsr2: None, metalfx: None };
        let mut status = UpscalerStatus::new(ready);
        status.update(requested);
        app.insert_resource(status);
        app.update();
        let entity = app.world().entity(camera);
        assert!(!entity.contains::<FsrUpscaling>(), "no FSR component");
        assert!(!fsr_active(app.world()) && crate::upscaler::temporal_active(app.world()));
        let settings = prep::camera_settings(entity.get::<FsrUpscaling>(), entity.get::<DlssUpscaling>(), None, true).expect("a temporal camera");
        assert!(matches!(settings, UpscaleSettings::Dlss(UpscaleQuality::Performance)));
        assert!(!prep::allocates_fsr_state(settings.upscaler()), "the common prepared view only");
        let output = UVec2::new(1280, 720);
        let optimal = crate::dlss::sizing::Optimal { render: UVec2::new(640, 360), min: UVec2::new(640, 360), max: UVec2::new(640, 360) };
        let policy = prep::policy(settings, output, &wgpu::Limits::default(), |quality| {
            assert_eq!(quality, UpscaleQuality::Performance);
            Some(optimal)
        })
        .expect("DLSS reported a size");
        assert_eq!(policy.render_size, optimal.render, "the size DLSS reports, not FSR's ratio");
        assert!(entity.get::<PostEffects>().is_some_and(|p| p.params.w > 0.0), "the separate sharpening, as natively");

        // DLSS's pass gives up: what follow_request makes of the session from then on.
        {
            let mut status = app.world_mut().resource_mut::<UpscalerStatus>();
            status.session.dlss = DlssState::Unavailable(Unavailable::EvaluateFailed);
            status.update(requested);
        }
        app.update();
        assert_native_aa(&app, camera, ScreenAa::Fxaa);
        assert!(!app.world().entity(camera).contains::<DlssUpscaling>());
        assert!(!crate::upscaler::temporal_active(app.world()) && !fsr_active(app.world()), "native, not FSR");
        assert_eq!(app.world().resource::<UpscalerStatus>().reason(), Some(Unavailable::EvaluateFailed));
    }

    #[test]
    fn fsr_aa_is_applied_without_a_sun_to_replacement_cameras_and_repairs_conflicting_components() {
        let _hdr = crate::hdr::test_lock();
        let (mut app, old) = aa_app(ScreenAa::Off, true);
        let suns: Vec<Entity> = app.world_mut().query_filtered::<Entity, With<Sun>>().iter(app.world()).collect();
        for sun in suns { app.world_mut().despawn(sun); }
        app.world_mut().resource_mut::<Graphics>().set_fsr(Some(FsrQuality::NativeAa));
        app.update();
        assert_eq!(*app.world().get::<Msaa>(old).unwrap(), Msaa::Off);
        assert!(app.world().get::<FsrUpscaling>(old).is_some());

        app.world_mut().despawn(old);
        let camera = app.world_mut().spawn((FlyCam { yaw: 0.0, pitch: 0.0, speed: 800.0 }, Msaa::Sample8)).id();
        app.update();
        assert_eq!(*app.world().get::<Msaa>(camera).unwrap(), Msaa::Off);
        assert!(app.world().get::<FsrUpscaling>(camera).is_some(), "same camera count, different camera");

        app.world_mut().entity_mut(camera).insert((Msaa::Sample8, crate::taa::TemporalAa::default(), Fxaa::default(), Smaa::default()));
        app.update();
        let entity = app.world().entity(camera);
        assert_eq!(*entity.get::<Msaa>().unwrap(), Msaa::Off);
        assert!(!entity.contains::<crate::taa::TemporalAa>() && !entity.contains::<Fxaa>() && !entity.contains::<Smaa>());
        let tick = entity.get_ref::<FsrUpscaling>().unwrap().last_changed();
        app.update();
        assert_eq!(app.world().entity(camera).get_ref::<FsrUpscaling>().unwrap().last_changed(), tick, "stable frames do not reset the camera components");

        app.world_mut().resource_mut::<crate::fsr::FsrSupport>().0 = false;
        app.update();
        assert_native_aa(&app, camera, ScreenAa::Off);
        app.world_mut().resource_mut::<crate::fsr::FsrSupport>().0 = true;
        app.update();
        assert_eq!(*app.world().get::<Msaa>(camera).unwrap(), Msaa::Off);
    }

    #[test]
    fn unsupported_fsr_keeps_native_aa_active() {
        let _hdr = crate::hdr::test_lock();
        for selected in [ScreenAa::Off, ScreenAa::Taa, ScreenAa::Fxaa, ScreenAa::Smaa] {
            let (mut app, camera) = aa_app(selected, false);
            app.world_mut().resource_mut::<Graphics>().set_fsr(Some(FsrQuality::Quality));
            app.update();
            assert_native_aa(&app, camera, selected);
        }
    }

    #[test]
    fn the_moon_casts_cheaper_shadows_and_none_at_the_horizon() {
        assert_eq!(SunShadows::at(false, 0.8, 1.0), SunShadows::Day);
        assert_eq!(SunShadows::at(false, -0.5, 1.0), SunShadows::Moon);
        assert_eq!(SunShadows::at(false, 0.005, 0.05), SunShadows::Faded, "sunrise: the light a twentieth of itself");
        assert_eq!(SunShadows::at(false, -0.005, 0.05), SunShadows::Faded, "moonset");
        assert_eq!(SunShadows::at(false, 0.02, SHADOW_FADED), SunShadows::Day, "back on at the threshold");
        // Indoors the sun is the cell's light: the day's shadows whatever the hour outside (the
        // No sun shadows indoors row off, the default; with it on, none: `shadow_key_of`).
        assert_eq!(SunShadows::at(true, -0.5, 1.0), SunShadows::Day, "an interior at night");
        assert_eq!(SunShadows::at(true, 0.005, 0.05), SunShadows::Day, "an interior at dawn");
    }

    #[derive(Resource)]
    struct TestKey(SunShadowKey);

    fn shadow_app(phase: SunShadows) -> App {
        let mut app = App::new();
        app.insert_resource(TestKey(SunShadowKey { phase, shadows: true, distance: 8000.0, reach: 1.0, cascades: crate::sky::CascadeLayout::Quality, map: 2048 }))
            .add_systems(Update, (|k: Res<TestKey>| k.0).pipe(sun_shadow_quality));
        app
    }

    /// A sun as `setup_sky` spawns it: shadows on, the day's cascades.
    fn spawn_day_sun(app: &mut App) -> Entity {
        let day = crate::sky::shadow_cascades(8000.0, 1.0, crate::sky::CascadeLayout::Quality, 2048);
        app.world_mut().spawn((Sun, DirectionalLight { shadow_maps_enabled: true, ..default() }, day)).id()
    }

    fn bounds(app: &App, e: Entity) -> Vec<f32> {
        app.world().get::<CascadeShadowConfig>(e).expect("cascades").bounds.clone()
    }

    /// #8996: by night the moon's one cascade fades out over its outer fifth, 2,400 to 3,000
    /// units, and only by night: the sun carries the marker under the moon's key, loses it
    /// by day, with the shadows off and with the light faded at the horizon.
    #[test]
    fn the_moons_cascade_fades_out_and_the_days_do_not() {
        let moon = crate::sky::shadow_cascades(MOON_SHADOW_DISTANCE, 1.0, crate::sky::CascadeLayout::Spaced(1), 2048);
        assert_eq!(far_fade_span(&moon), Some((2_400.0, 3_000.0)));
        // A shorter shadow distance shortens the moon's cascade and its fade with it.
        let short = SunShadowKey { phase: SunShadows::Moon, shadows: true, distance: 1600.0, reach: 1.0, cascades: crate::sky::CascadeLayout::Quality, map: 2048 };
        assert_eq!(far_fade_span(&short.wanted().unwrap()), Some((1_280.0, 1_600.0)));
        assert_eq!(far_fade_span(&CascadeShadowConfig { bounds: vec![], overlap_proportion: 0.2, minimum_distance: 5.0 }), None);

        let mut app = shadow_app(SunShadows::Moon);
        let sun = spawn_day_sun(&mut app);
        app.update();
        assert!(app.world().get::<ShadowFarFade>(sun).is_some(), "the moon's cascade fades out");
        for (phase, shadows) in [(SunShadows::Day, true), (SunShadows::Moon, false), (SunShadows::Faded, true)] {
            let key = app.world().resource::<TestKey>().0;
            app.world_mut().resource_mut::<TestKey>().0 = SunShadowKey { phase, shadows, ..key };
            app.update();
            assert!(app.world().get::<ShadowFarFade>(sun).is_none(), "{phase:?} with shadows {shadows}: no fade");
            app.world_mut().resource_mut::<TestKey>().0 = SunShadowKey { phase: SunShadows::Moon, shadows: true, ..key };
            app.update();
            assert!(app.world().get::<ShadowFarFade>(sun).is_some(), "back to the moon after {phase:?}");
        }
    }

    #[test]
    fn a_new_sun_or_new_cascades_get_the_phase_again() {
        let mut app = shadow_app(SunShadows::Moon);
        let moon = crate::sky::shadow_cascades(MOON_SHADOW_DISTANCE, 1.0, crate::sky::CascadeLayout::Spaced(1), 2048).bounds;
        let first = spawn_day_sun(&mut app);
        app.update();
        assert_eq!(bounds(&app, first), moon);

        // A worldspace switch: the old sun goes, a new one with the day's cascades comes in
        // the same frame, under the same phase.
        app.world_mut().despawn(first);
        let second = spawn_day_sun(&mut app);
        app.update();
        assert_eq!(bounds(&app, second), moon, "the new sun casts the moon's cascade");

        // sky::set_shadows(true) with nothing changed puts the day's cascades back.
        app.world_mut().entity_mut(second).insert(crate::sky::shadow_cascades(8000.0, 1.0, crate::sky::CascadeLayout::Quality, 2048));
        app.update();
        assert_eq!(bounds(&app, second), moon, "someone else's cascades are replaced");

        // Its own write does not count as someone else's: no re-apply every frame.
        let tick = app.world().entity(second).get_ref::<CascadeShadowConfig>().unwrap().last_changed();
        app.update();
        app.update();
        assert_eq!(app.world().entity(second).get_ref::<CascadeShadowConfig>().unwrap().last_changed(), tick);

        // While the light fades at the horizon a new sun casts nothing.
        app.world_mut().resource_mut::<TestKey>().0.phase = SunShadows::Faded;
        app.update();
        let third = spawn_day_sun(&mut app);
        app.update();
        assert!(!app.world().get::<DirectionalLight>(third).unwrap().shadow_maps_enabled);
        assert!(!app.world().get::<DirectionalLight>(second).unwrap().shadow_maps_enabled);
    }

    /// The Shadow resolution row's choices set the maps' side, and read back; a world
    /// without the resource reads the first choice and gets one when a choice is made.
    #[test]
    fn shadow_resolution_choices_set_the_map_side() {
        let expected = if cfg!(target_os = "android") {
            [("1024", 1024), ("2048", 2048)]
        } else {
            [("2048", 2048), ("4096", 4096)]
        };
        assert_eq!(SHADOW_RESOLUTIONS, expected);
        let default_side = SHADOW_RESOLUTIONS[0].1;
        let second_side = SHADOW_RESOLUTIONS[1].1;
        let mut world = World::new();
        assert_eq!(shadow_resolution_choice(&world), 0);
        set_shadow_resolution_choice(&mut world, 1);
        assert_eq!(world.resource::<DirectionalLightShadowMap>().size, second_side);
        assert_eq!(shadow_resolution_choice(&world), 1);
        set_shadow_resolution_choice(&mut world, 0);
        assert_eq!(world.resource::<DirectionalLightShadowMap>().size, SHADOW_MAP);
        assert_eq!(shadow_resolution_choice(&world), 0);
        // Past the end: the last choice.
        set_shadow_resolution_choice(&mut world, 9);
        assert_eq!(world.resource::<DirectionalLightShadowMap>().size, second_side);
        assert_eq!(default_side, SHADOW_MAP, "the default first");
        assert_eq!(default_shadow_map_for(false), 2048);
        assert_eq!(default_shadow_map_for(true), 1024);
    }

    /// The split profile draws the maps one step smaller and the row keeps the player's
    /// choice; ending split gives the chosen side back, and a choice made while split
    /// takes the smaller side at once.
    #[test]
    fn the_split_profile_draws_the_shadow_maps_one_step_smaller() {
        assert_eq!(split_map_side(4096), 2048);
        assert_eq!(split_map_side(2048), 1024);
        assert_eq!(split_map_side(1024), 1024, "not under the floor");
        assert_eq!(split_map_side(512), 512, "never larger than chosen");
        let default_side = SHADOW_RESOLUTIONS[0].1;
        let second_side = SHADOW_RESOLUTIONS[1].1;
        let mut world = World::new();
        world.insert_resource(DirectionalLightShadowMap { size: SHADOW_MAP });
        apply_shadow_map(&mut world, true);
        assert_eq!(world.resource::<DirectionalLightShadowMap>().size, split_map_side(default_side));
        assert_eq!(shadow_resolution_choice(&world), 0, "the row still reads the default");
        apply_shadow_map(&mut world, false);
        assert_eq!(world.resource::<DirectionalLightShadowMap>().size, default_side);
        set_shadow_resolution_choice(&mut world, 1);
        apply_shadow_map(&mut world, true);
        assert_eq!(world.resource::<DirectionalLightShadowMap>().size, split_map_side(second_side));
        assert_eq!(shadow_resolution_choice(&world), 1, "the row still reads the second choice");
        apply_shadow_map(&mut world, false);
        assert_eq!(world.resource::<DirectionalLightShadowMap>().size, second_side);
    }

    /// The Shadow resolution row puts the cascades laid out for the new side on the sun at
    /// once, by day and by night; with the shadows off it leaves them alone.
    #[test]
    fn a_new_resolution_puts_its_cascades_on_the_sun_at_once() {
        use crate::sky::CascadeLayout;
        let default_side = SHADOW_RESOLUTIONS[0].1;
        let second_side = SHADOW_RESOLUTIONS[1].1;
        let mut world = World::new();
        // The test build's derived default leaves the distance and reach at 0 (the game's
        // SkyState starts at DEFAULT_SHADOW_DISTANCE and a reach of 1).
        let mut sky = SkyState::default();
        sky.shadows = true;
        sky.shadow_distance = crate::sky::DEFAULT_SHADOW_DISTANCE;
        sky.shadow_reach = 1.0;
        // Noon outdoors under a made-up climate: the day's cascades.
        sky.climate = fnv_world::sky::Climate { sunrise: (6.0, 7.0), sunset: (18.0, 19.0), ..default() };
        sky.hour = 12.0;
        assert_eq!(shadow_key_of(&sky, SHADOW_MAP).phase, SunShadows::Day, "the test's sky is by day");
        world.insert_resource(sky);
        world.insert_resource(DirectionalLightShadowMap { size: SHADOW_MAP });
        let day = |map| crate::sky::shadow_cascades(crate::sky::DEFAULT_SHADOW_DISTANCE, 1.0, CascadeLayout::Quality, map);
        let sun = world.spawn((Sun, DirectionalLight { shadow_maps_enabled: true, ..default() }, day(default_side))).id();
        let config = |w: &World| {
            let c = w.get::<CascadeShadowConfig>(sun).unwrap();
            (c.bounds.clone(), c.overlap_proportion)
        };
        set_shadow_resolution_choice(&mut world, 1);
        assert_eq!(config(&world), (day(second_side).bounds, day(second_side).overlap_proportion));
        set_shadow_resolution_choice(&mut world, 0);
        assert_eq!(config(&world), (day(default_side).bounds, day(default_side).overlap_proportion));
        // With the shadows off the map changes and the cascades stay.
        world.resource_mut::<SkyState>().shadows = false;
        set_shadow_resolution_choice(&mut world, 1);
        assert_eq!(world.resource::<DirectionalLightShadowMap>().size, second_side);
        assert_eq!(config(&world).0, day(default_side).bounds);
        // The key's cascades: none faded or off, the moon's single one by night.
        let key = SunShadowKey { phase: SunShadows::Moon, shadows: true, distance: 8000.0, reach: 1.5, cascades: CascadeLayout::Quality, map: 4096 };
        assert_eq!(key.wanted().unwrap().bounds, vec![MOON_SHADOW_DISTANCE]);
        assert!(SunShadowKey { phase: SunShadows::Faded, ..key }.wanted().is_none());
        assert!(SunShadowKey { shadows: false, phase: SunShadows::Day, ..key }.wanted().is_none());
        // A shadow distance of 0 (the Shadow distance row's 0%) casts none, by day or night;
        // its least step above 0 (a fifth of 8,000) casts the layout.
        assert!(SunShadowKey { distance: 0.0, phase: SunShadows::Day, ..key }.wanted().is_none());
        assert!(SunShadowKey { distance: 0.0, ..key }.wanted().is_none());
        let short = SunShadowKey { distance: 1600.0, reach: 1.0, phase: SunShadows::Day, ..key };
        assert_eq!(short.wanted().unwrap().bounds, crate::sky::shadow_cascades(1600.0, 1.0, CascadeLayout::Quality, 4096).bounds);
        // Choosing a resolution at a distance of 0 leaves the cascades alone.
        world.resource_mut::<SkyState>().shadows = true;
        world.resource_mut::<SkyState>().shadow_distance = 0.0;
        set_shadow_resolution_choice(&mut world, 0);
        assert_eq!(config(&world).0, day(default_side).bounds);
    }

    /// The Shadow resolution row changes the key's map size: Quality's layout follows it
    /// without anything else changing, Performance's stays.
    #[test]
    fn quality_cascades_follow_the_map_size() {
        use crate::sky::CascadeLayout;
        let mut app = shadow_app(SunShadows::Day);
        let sun = spawn_day_sun(&mut app);
        app.update();
        assert_eq!(bounds(&app, sun), crate::sky::shadow_cascades(8000.0, 1.0, CascadeLayout::Quality, 2048).bounds);
        app.world_mut().resource_mut::<TestKey>().0.map = 4096;
        app.update();
        let wide = crate::sky::shadow_cascades(8000.0, 1.0, CascadeLayout::Quality, 4096);
        assert_eq!(bounds(&app, sun), wide.bounds);
        assert_eq!(app.world().get::<CascadeShadowConfig>(sun).unwrap().overlap_proportion, wide.overlap_proportion);
        app.world_mut().resource_mut::<TestKey>().0.cascades = CascadeLayout::Performance;
        app.update();
        assert_eq!(bounds(&app, sun), crate::sky::shadow_cascades(8000.0, 1.0, CascadeLayout::Performance, 2048).bounds);
    }

    /// A shadow distance of 0 (the Shadow distance row's 0%) switches the sun's shadow maps
    /// off and leaves its cascades; the row's least step above 0 brings them back.
    #[test]
    fn a_shadow_distance_of_zero_casts_none() {
        use crate::sky::CascadeLayout;
        let mut app = shadow_app(SunShadows::Day);
        let sun = spawn_day_sun(&mut app);
        app.world_mut().resource_mut::<TestKey>().0.distance = 0.0;
        app.update();
        assert!(!app.world().get::<DirectionalLight>(sun).unwrap().shadow_maps_enabled);
        assert_eq!(bounds(&app, sun), crate::sky::shadow_cascades(8000.0, 1.0, CascadeLayout::Quality, 2048).bounds);
        app.world_mut().resource_mut::<TestKey>().0.distance = 1600.0;
        app.update();
        assert!(app.world().get::<DirectionalLight>(sun).unwrap().shadow_maps_enabled);
        assert_eq!(bounds(&app, sun), crate::sky::shadow_cascades(1600.0, 1.0, CascadeLayout::Quality, 2048).bounds);
    }

    /// The No sun shadows indoors row off (the default, #5246): indoors the key's phase is Day
    /// whatever the hour, as before.
    #[test]
    fn going_indoors_at_night_gives_the_day_shadows_back() {
        let mut app = shadow_app(SunShadows::Moon);
        let sun = spawn_day_sun(&mut app);
        app.update();
        assert_eq!(bounds(&app, sun).len(), 1);
        // Indoors the key's phase is Day (SunShadows::at with indoors), whatever the hour.
        app.world_mut().resource_mut::<TestKey>().0.phase = SunShadows::at(true, -0.5, 1.0);
        app.update();
        assert_eq!(bounds(&app, sun), crate::sky::shadow_cascades(8000.0, 1.0, crate::sky::CascadeLayout::Quality, 2048).bounds);
        // And back out into the night.
        app.world_mut().resource_mut::<TestKey>().0.phase = SunShadows::at(false, -0.5, 1.0);
        app.update();
        assert_eq!(bounds(&app, sun).len(), 1);
    }

    /// #5246: the No sun shadows indoors row decides the phase indoors: off (the default) the
    /// day's shadows, as before; on, none. Outdoors it changes nothing, nor in an interior lit
    /// by the outdoor sun (no lighting of its own).
    #[test]
    fn the_no_sun_shadows_indoors_row_decides_the_phase_indoors() {
        let mut sky = SkyState::default();
        sky.shadows = true;
        sky.shadow_distance = crate::sky::DEFAULT_SHADOW_DISTANCE;
        sky.shadow_reach = 1.0;
        sky.interior = Some(Default::default());
        assert_eq!(shadow_key_of(&sky, SHADOW_MAP).phase, SunShadows::Day, "the row off: today's look");
        assert!(shadow_key_of(&sky, SHADOW_MAP).wanted().is_some());
        sky.no_interior_sun_shadows = true;
        assert_eq!(shadow_key_of(&sky, SHADOW_MAP).phase, SunShadows::Indoors);
        assert!(shadow_key_of(&sky, SHADOW_MAP).wanted().is_none(), "no sun cascades indoors");
        sky.interior = None;
        sky.climate = fnv_world::sky::Climate { sunrise: (6.0, 7.0), sunset: (18.0, 19.0), ..default() };
        sky.hour = 12.0;
        assert_eq!(shadow_key_of(&sky, SHADOW_MAP).phase, SunShadows::Day, "outdoors the row changes nothing");
    }

    /// #5246, the No sun shadows indoors row on: indoors the sun (the cell's directional
    /// light) casts no shadow maps, by day or night, and its cascades are left alone; out
    /// again it casts the hour's shadows.
    #[test]
    fn indoors_the_sun_casts_no_shadow_maps_and_outdoors_they_come_back() {
        let sun_light = |app: &App, sun| app.world().get::<DirectionalLight>(sun).unwrap().shadow_maps_enabled;
        let day = crate::sky::shadow_cascades(8000.0, 1.0, crate::sky::CascadeLayout::Quality, 2048).bounds;
        // By day outdoors: the day's cascades.
        let mut app = shadow_app(SunShadows::at(false, 0.5, 1.0));
        let sun = spawn_day_sun(&mut app);
        app.update();
        assert!(sun_light(&app, sun));
        // Indoors at noon: no shadow maps, the cascades as they were.
        app.world_mut().resource_mut::<TestKey>().0.phase = SunShadows::Indoors;
        app.update();
        assert!(!sun_light(&app, sun), "no sun cascades indoors");
        assert_eq!(bounds(&app, sun), day);
        // A new sun spawned indoors (a load into an interior) with shadows on gets them off.
        let second = spawn_day_sun(&mut app);
        app.update();
        assert!(!sun_light(&app, second));
        app.world_mut().despawn(second);
        // Out into the night: the moon's single cascade, shadows on again.
        app.world_mut().resource_mut::<TestKey>().0.phase = SunShadows::at(false, -0.5, 1.0);
        app.update();
        assert!(sun_light(&app, sun), "shadows back outdoors");
        assert_eq!(bounds(&app, sun).len(), 1);
        // In again at night and out by day: off, then the day's cascades.
        app.world_mut().resource_mut::<TestKey>().0.phase = SunShadows::Indoors;
        app.update();
        assert!(!sun_light(&app, sun));
        app.world_mut().resource_mut::<TestKey>().0.phase = SunShadows::at(false, 0.5, 1.0);
        app.update();
        assert!(sun_light(&app, sun));
        assert_eq!(bounds(&app, sun), day);
        // With the Shadows row off the way out casts none still.
        app.world_mut().resource_mut::<TestKey>().0.phase = SunShadows::Indoors;
        app.update();
        app.world_mut().resource_mut::<TestKey>().0.shadows = false;
        app.world_mut().resource_mut::<TestKey>().0.phase = SunShadows::at(false, 0.5, 1.0);
        app.update();
        assert!(!sun_light(&app, sun));
    }

    /// The Shadows row switched on indoors (`sky::set_shadows`) with the No sun shadows
    /// indoors row on leaves the sun's maps off there (#5246); switched on outdoors, or indoors
    /// with that row off (the default), it turns them on.
    #[test]
    fn the_shadows_row_turned_on_indoors_leaves_the_sun_without_maps() {
        let mut world = World::new();
        let mut sky = SkyState::default();
        sky.shadow_distance = crate::sky::DEFAULT_SHADOW_DISTANCE;
        sky.shadow_reach = 1.0;
        sky.interior = Some(Default::default());
        world.insert_resource(sky);
        let sun = world.spawn((Sun, DirectionalLight { shadow_maps_enabled: false, ..default() })).id();
        crate::sky::set_shadows(&mut world, true);
        assert!(world.get::<DirectionalLight>(sun).unwrap().shadow_maps_enabled, "the row off: the day's shadows indoors");
        world.get_mut::<DirectionalLight>(sun).unwrap().shadow_maps_enabled = false;
        world.entity_mut(sun).remove::<CascadeShadowConfig>();
        world.resource_mut::<SkyState>().no_interior_sun_shadows = true;
        crate::sky::set_shadows(&mut world, true);
        assert!(world.resource::<SkyState>().shadows, "the row's value is kept for outdoors");
        assert!(!world.get::<DirectionalLight>(sun).unwrap().shadow_maps_enabled);
        world.resource_mut::<SkyState>().interior = None;
        crate::sky::set_shadows(&mut world, true);
        assert!(world.get::<DirectionalLight>(sun).unwrap().shadow_maps_enabled);
        assert!(world.get::<CascadeShadowConfig>(sun).is_some());
    }

    #[test]
    fn every_key_is_a_switch_and_enhanced_leaves_taa_off() {
        let all = Graphics::only(&KEYS.map(String::from)).expect("keys");
        // Of the three anti-aliasings, the two shadow filters, the two full-detail sizes, the
        // two distant-object reaches, the clouds' three levels and the bounce light's two looks
        // the last named is on.
        assert_eq!(all.describe().split(", ").count(), KEYS.len() + 1 - 8);
        assert_eq!(all.volumetric_clouds_level, crate::volumetric_clouds::CloudLevel::High);
        assert_eq!(all.full_detail, crate::full_detail::FullDetail::Nine);
        assert_eq!(all.distant_objects, crate::distant_objects::DistantObjects::Twelve);
        assert_eq!((all.screen_aa, all.shadow_filter), (ScreenAa::Taa, ShadowFilteringMethod::Temporal));
        let enhanced = Graphics::preset(Preset::Enhanced);
        assert!(enhanced.screen_aa == ScreenAa::Off && enhanced.light_shafts && enhanced.water_reflections && enhanced.water_effects);
        assert_eq!(enhanced.shadow_filter, ShadowFilteringMethod::Gaussian);
        assert!(Graphics::only(&["nonsense".into()]).is_err());
        let cycle = FrameTimes::parse_cycle("vanilla; taa,light-shafts ;enhanced;vanilla,no-sun-shadows;shadow-distance=8000,cascades=3").expect("cycle");
        let graphics: Vec<Graphics> = cycle.iter().map(|c| c.graphics).collect();
        let vanilla = Graphics::preset(Preset::Vanilla);
        assert_eq!(graphics, vec![vanilla, Graphics::only(&["taa".into(), "light-shafts".into()]).unwrap(), enhanced, vanilla, vanilla]);
        assert_eq!(cycle.iter().map(|c| c.no_sun_shadows).collect::<Vec<_>>(), vec![false, false, false, true, false]);
        assert_eq!((cycle[4].shadow_distance, cycle[4].cascades), (Some(8000.0), Some(3)));
    }

    /// #8524: the `graphics:` line names subsurface scattering only when Physical lighting
    /// is on, the condition the effect itself needs (main.rs logs it off without it).
    #[test]
    fn subsurface_scattering_is_named_only_with_physical_lighting() {
        let mut g = Graphics::preset(Preset::Vanilla);
        g.subsurface_scattering = true;
        assert!(!g.describe().contains("subsurface scattering"), "named without Physical lighting");
        g.physical_pbr = true;
        assert!(g.describe().contains("subsurface scattering"), "not named with Physical lighting");
    }

    #[test]
    fn authored_materials_are_on_in_both_looks_and_can_be_switched_off() {
        assert!(Graphics::preset(Preset::Vanilla).authored_materials && Graphics::preset(Preset::Enhanced).authored_materials);
        let off = Graphics::only(&["no-authored-materials".into()]).expect("no-authored-materials");
        assert!(!off.authored_materials);
        assert_eq!(off.describe(), "light glow, no authored materials");
        assert!(Graphics::only(&[]).unwrap().authored_materials, "--graphics-only leaves it on unless told");
        let mut g = Graphics::preset(Preset::Vanilla);
        *g.switch(AUTHORED_MATERIALS_KEY).unwrap() = false;
        assert!(!g.authored_materials);
    }

    #[test]
    fn authored_reflections_are_on_in_both_looks_and_can_be_switched_off() {
        assert!(Graphics::preset(Preset::Vanilla).authored_reflections && Graphics::preset(Preset::Enhanced).authored_reflections);
        let off = Graphics::only(&["no-authored-reflections".into()]).expect("no-authored-reflections");
        assert!(!off.authored_reflections && off.authored_materials, "the materials row stays on");
        assert_eq!(off.describe(), "light glow, no authored reflections");
        let only = Graphics::only(&["authored-materials".into()]).unwrap();
        assert!(only.authored_reflections, "--graphics-only leaves it on unless told");
        let mut g = Graphics::preset(Preset::Vanilla);
        assert!(g.switch(AUTHORED_REFLECTIONS_KEY).is_none(), "a list since #6035, not a switch");
        g.set_reflections(Reflections::Off);
        assert!(!g.authored_reflections);
    }

    /// #6035 (graphics-enhanced.md §8.9): Reflections on authored materials is one row of
    /// three choices; Scene is off in both looks and has its own `--graphics-only` word, the
    /// row's key alone is Sky and room, and the last named wins.
    #[test]
    fn reflections_are_sky_and_room_in_both_looks_and_scene_has_its_own_word() {
        for preset in [Preset::Vanilla, Preset::Enhanced] {
            assert_eq!(Graphics::preset(preset).reflections(), Reflections::SkyAndRoom, "{preset:?}");
        }
        let on = Graphics::only(&["authored-reflections-scene".into()]).expect("authored-reflections-scene");
        assert_eq!(on.reflections(), Reflections::Scene);
        assert!(on.authored_reflections && on.scene_reflections && on.authored_materials, "every place that asks for the reflections row on sees it on");
        assert_eq!(on.describe(), "light glow, scene reflections");
        assert!(KEYS.contains(&"authored-reflections-scene"));
        let words = |w: &[&str]| Graphics::only(&w.iter().map(|k| k.to_string()).collect::<Vec<_>>()).unwrap().reflections();
        assert_eq!(words(&[AUTHORED_REFLECTIONS_KEY]), Reflections::SkyAndRoom);
        assert_eq!(words(&["authored-reflections-scene", AUTHORED_REFLECTIONS_KEY]), Reflections::SkyAndRoom, "the last named wins");
        assert_eq!(words(&[AUTHORED_REFLECTIONS_KEY, "authored-reflections-scene"]), Reflections::Scene);
        assert_eq!(words(&["authored-reflections-scene", "no-authored-reflections"]), Reflections::Off);
        let off = Graphics::only(&["authored-reflections-scene".into(), "no-authored-reflections".into()]).unwrap();
        assert!(!off.scene_reflections, "Off clears Scene");
        assert_eq!(off.describe(), "light glow, no authored reflections");
        // The choices and their names, in the page's order; the names read in any case.
        assert_eq!(Reflections::ALL.map(Reflections::name), ["Off", "Sky and room", "Scene"]);
        for r in Reflections::ALL {
            assert_eq!(Reflections::of_name(&format!(" {} ", r.name().to_uppercase())), Some(r));
            let mut g = Graphics::preset(Preset::Vanilla);
            g.set_reflections(r);
            assert_eq!(g.reflections(), r);
        }
        assert_eq!(Reflections::of_name("on"), None, "the older on/off is the settings row's to read");
    }

    #[test]
    fn light_glow_is_vanilla_and_can_be_switched_off() {
        let vanilla = Graphics::preset(Preset::Vanilla);
        assert!(vanilla.glow && !vanilla.bloom);
        assert_eq!(vanilla.describe(), "light glow");
        let off = Graphics::only(&["no-glow".into()]).expect("no-glow");
        assert!(!off.glow);
        assert_eq!(off.describe(), "vanilla (no engine-level improvements)");
        // Bloom, when on, adds to the glow.
        assert!(Graphics::only(&["bloom".into()]).unwrap().describe().contains("light glow"));
        // #5135: eye adaptation runs with the glow or under Physical lighting, so its absence
        // is said under either.
        let only = |keys: &[&str]| Graphics::only(&keys.iter().map(|k| k.to_string()).collect::<Vec<_>>()).unwrap().describe();
        assert!(only(&["no-glow", "no-eye-adaptation", "physical-pbr"]).contains("no eye adaptation"));
        assert!(only(&["no-eye-adaptation"]).contains("no eye adaptation"));
        assert!(!only(&["no-glow", "no-eye-adaptation"]).contains("eye adaptation"), "it would not run anyway");
    }

    /// #2661: the mesh terrain blend is off in both looks, so the enhanced look leaves it
    /// out, and `--graphics-only` and the row's key switch it.
    #[test]
    fn mesh_terrain_blend_is_off_in_both_looks_and_not_enhanced() {
        assert!(!Graphics::preset(Preset::Vanilla).mesh_terrain_blend);
        assert!(!Graphics::preset(Preset::Enhanced).mesh_terrain_blend);
        assert!(!crate::quality::enhanced_keys().contains(&"mesh-terrain-blend"), "not an enhanced effect");
        let on = Graphics::only(&["mesh-terrain-blend".into()]).expect("a --graphics-only key");
        assert!(on.mesh_terrain_blend);
        assert_eq!(on.describe(), "light glow, meshes blended into the ground");
        let mut g = Graphics::preset(Preset::Vanilla);
        *g.switch("mesh-terrain-blend").expect("settings key") = true;
        assert_eq!(g, on);
    }

    #[test]
    fn water_mirror_is_vanilla_and_can_be_switched_off() {
        let default_mirror = !cfg!(target_os = "android");
        assert_eq!(Graphics::preset(Preset::Vanilla).water_mirror, default_mirror);
        assert_eq!(Graphics::preset(Preset::Enhanced).water_mirror, default_mirror);
        assert!(default_water_mirror_for(false));
        assert!(!default_water_mirror_for(true));
        let off = Graphics::only(&["no-water-mirror".into()]).expect("no-water-mirror");
        assert!(!off.water_mirror);
        assert_eq!(off.describe(), "light glow, no mirrored water");
        let on = Graphics::only(&["water-mirror".into()]).expect("water-mirror");
        assert!(on.water_mirror);
        let mut g = Graphics::preset(Preset::Vanilla);
        *g.switch("water-mirror").expect("settings key") = false;
        assert_eq!(g, off);
        let mut g_on = Graphics::preset(Preset::Vanilla);
        *g_on.switch("water-mirror").expect("settings key") = true;
        assert_eq!(g_on, on);
    }

    #[test]
    fn terrain_height_blending_is_off_in_both_looks_and_has_its_own_key() {
        assert!(!Graphics::preset(Preset::Vanilla).terrain_height_blend && !Graphics::preset(Preset::Enhanced).terrain_height_blend);
        let on = Graphics::only(&["terrain-height-blend".into()]).expect("terrain-height-blend");
        assert!(on.terrain_height_blend);
        assert_eq!(on.describe(), "light glow, terrain height blending");
        let mut g = Graphics::preset(Preset::Vanilla);
        *g.switch("terrain-height-blend").expect("settings key") = true;
        assert_eq!(g, on);
        assert!(!Graphics::preset(Preset::Enhanced).describe().contains("terrain"));
    }

    #[test]
    fn cloud_shadows_are_off_in_both_looks_and_have_their_own_key() {
        assert!(!Graphics::preset(Preset::Vanilla).cloud_shadows && !Graphics::preset(Preset::Enhanced).cloud_shadows);
        let on = Graphics::only(&["cloud-shadows".into()]).expect("cloud-shadows");
        assert!(on.cloud_shadows && !on.terrain_anti_tiling);
        assert_eq!(on.describe(), "light glow, cloud shadows");
        let mut g = Graphics::preset(Preset::Vanilla);
        *g.switch("cloud-shadows").expect("settings key") = true;
        assert_eq!(g, on);
        let cycle = FrameTimes::parse_cycle("vanilla;cloud-shadows").expect("cycle");
        assert!(!cycle[0].graphics.cloud_shadows && cycle[1].graphics.cloud_shadows);
    }

    #[test]
    fn terrain_shadows_are_off_in_both_looks_and_have_their_own_key() {
        assert!(!Graphics::preset(Preset::Vanilla).terrain_shadows && !Graphics::preset(Preset::Enhanced).terrain_shadows);
        let on = Graphics::only(&["terrain-shadows".into()]).expect("terrain-shadows");
        assert!(on.terrain_shadows && !on.cloud_shadows);
        assert_eq!(on.describe(), "light glow, terrain shadows");
        let mut g = Graphics::preset(Preset::Vanilla);
        *g.switch("terrain-shadows").expect("settings key") = true;
        assert_eq!(g, on);
        let cycle = FrameTimes::parse_cycle("vanilla;terrain-shadows").expect("cycle");
        assert!(!cycle[0].graphics.terrain_shadows && cycle[1].graphics.terrain_shadows);
    }

    #[test]
    fn terrain_anti_tiling_is_off_in_both_looks_and_has_its_own_key() {
        assert!(!Graphics::preset(Preset::Vanilla).terrain_anti_tiling && !Graphics::preset(Preset::Enhanced).terrain_anti_tiling);
        let on = Graphics::only(&["terrain-anti-tiling".into()]).expect("terrain-anti-tiling");
        assert!(on.terrain_anti_tiling && !on.terrain_height_blend);
        assert_eq!(on.describe(), "light glow, terrain anti-tiling");
        let both = Graphics::only(&["terrain-height-blend".into(), "terrain-anti-tiling".into()]).expect("both");
        assert_eq!(both.describe(), "light glow, terrain height blending, terrain anti-tiling");
        let mut g = Graphics::preset(Preset::Vanilla);
        *g.switch("terrain-anti-tiling").expect("settings key") = true;
        assert_eq!(g, on);
    }

    #[test]
    fn terrain_parallax_is_off_in_both_looks_and_has_its_own_key() {
        assert!(!Graphics::preset(Preset::Vanilla).terrain_parallax && !Graphics::preset(Preset::Enhanced).terrain_parallax);
        let on = Graphics::only(&["terrain-parallax".into()]).expect("terrain-parallax");
        assert!(on.terrain_parallax && !on.terrain_anti_tiling && !on.terrain_height_blend);
        assert_eq!(on.describe(), "light glow, terrain parallax");
        let mut g = Graphics::preset(Preset::Vanilla);
        *g.switch("terrain-parallax").expect("settings key") = true;
        assert_eq!(g, on);
    }

    #[test]
    fn heat_haze_is_off_in_both_looks_and_has_its_own_key() {
        assert!(!Graphics::preset(Preset::Vanilla).heat_haze && !Graphics::preset(Preset::Enhanced).heat_haze);
        let on = Graphics::only(&["heat-haze".into()]).expect("heat-haze");
        assert!(on.heat_haze);
        assert_eq!(on.describe(), "light glow, heat haze");
        let mut g = Graphics::preset(Preset::Vanilla);
        *g.switch("heat-haze").expect("settings key") = true;
        assert_eq!(g, on);
        assert!(!Graphics::preset(Preset::Enhanced).describe().contains("heat haze"));
    }

    #[test]
    fn desert_haze_is_off_in_both_looks_and_has_its_own_key() {
        assert!(!Graphics::preset(Preset::Vanilla).desert_haze && !Graphics::preset(Preset::Enhanced).desert_haze);
        let on = Graphics::only(&["desert-haze".into()]).expect("desert-haze");
        assert!(on.desert_haze);
        assert_eq!(on.describe(), "light glow, desert haze");
        let mut g = Graphics::preset(Preset::Vanilla);
        *g.switch("desert-haze").expect("settings key") = true;
        assert_eq!(g, on);
        assert!(!Graphics::preset(Preset::Enhanced).describe().contains("haze"));
    }

    #[test]
    fn volumetric_clouds_are_off_in_both_looks_and_have_their_own_key() {
        assert!(!Graphics::preset(Preset::Vanilla).volumetric_clouds && !Graphics::preset(Preset::Enhanced).volumetric_clouds);
        let on = Graphics::only(&["volumetric-clouds".into()]).expect("volumetric-clouds");
        assert!(on.volumetric_clouds && !on.cloud_shadows, "the volume does not switch Cloud shadows on");
        assert_eq!(on.describe(), "light glow, volumetric clouds");
        let mut g = Graphics::preset(Preset::Vanilla);
        *g.switch("volumetric-clouds").expect("settings key") = true;
        assert_eq!(g, on);
        // The levels (2026-11-23): the switch alone is Normal; the last named wins.
        use crate::volumetric_clouds::CloudLevel;
        let level = |keys: &[&str]| {
            let g = Graphics::only(&keys.iter().map(|k| (*k).to_string()).collect::<Vec<_>>()).expect("keys");
            (g.volumetric_clouds, g.volumetric_clouds_level, g.describe())
        };
        let words = || "light glow, volumetric clouds".to_string();
        assert_eq!(level(&["volumetric-clouds"]), (true, CloudLevel::Normal, words()));
        assert_eq!(level(&["volumetric-clouds-performance"]), (true, CloudLevel::Performance, words()));
        assert_eq!(level(&["volumetric-clouds-performance", "volumetric-clouds-high"]), (true, CloudLevel::High, words()));
        assert_eq!(level(&["volumetric-clouds-high", "volumetric-clouds"]), (true, CloudLevel::Normal, words()));
        assert!(!Graphics::preset(Preset::Enhanced).describe().contains("volumetric"));
    }

    /// The volumetric medium is composed in the HDR picture: with Light glow off and no
    /// upscaler the row alone makes the main view HDR, and switching it off takes it away
    /// again while the game runs (#3032 decision 10).
    #[test]
    fn volumetric_clouds_keep_the_view_hdr_with_glow_and_upscaler_off() {
        let _hdr = crate::hdr::test_lock();
        for selected in [ScreenAa::Off, ScreenAa::Taa] {
            let (mut app, camera) = aa_app(selected, true);
            app.world_mut().resource_mut::<Graphics>().glow = false;
            app.update();
            assert!(!app.world().entity(camera).contains::<bevy::camera::Hdr>(), "{selected:?}: glow off, no upscaler: not HDR");
            app.world_mut().resource_mut::<Graphics>().volumetric_clouds = true;
            app.update();
            assert!(app.world().entity(camera).contains::<bevy::camera::Hdr>(), "{selected:?}: the row makes the view HDR");
            assert!(!app.world().entity(camera).contains::<bevy::post_process::bloom::Bloom>(), "{selected:?}: and nothing else of the glow");
            app.world_mut().resource_mut::<Graphics>().volumetric_clouds = false;
            app.update();
            assert!(!app.world().entity(camera).contains::<bevy::camera::Hdr>(), "{selected:?}: off again: not HDR");
        }
    }

    /// Switching HDR output live (Display page) must add and remove `Hdr` on the camera even
    /// when `Graphics`, MSAA, upscaler and entities stay unchanged (#5065).
    #[test]
    fn live_hdr_output_toggle_updates_camera_hdr_with_glow_off() {
        use std::sync::atomic::Ordering::Relaxed;
        struct RestoreHdr(bool);
        impl Drop for RestoreHdr {
            fn drop(&mut self) {
                bevy::render::view::window::NVF_HDR_SURFACE.store(self.0, Relaxed);
            }
        }
        let _hdr = crate::hdr::test_lock();
        let _restore = RestoreHdr(bevy::render::view::window::NVF_HDR_SURFACE.swap(false, Relaxed));
        let (mut app, camera) = aa_app(ScreenAa::Off, true);
        app.world_mut().resource_mut::<Graphics>().glow = false;
        app.update();
        assert!(!app.world().entity(camera).contains::<bevy::camera::Hdr>(), "glow off and HDR output off: not HDR");
        bevy::render::view::window::NVF_HDR_SURFACE.store(true, Relaxed);
        app.update();
        assert!(app.world().entity(camera).contains::<bevy::camera::Hdr>(), "live HDR output on must insert Hdr");
        bevy::render::view::window::NVF_HDR_SURFACE.store(false, Relaxed);
        app.update();
        assert!(!app.world().entity(camera).contains::<bevy::camera::Hdr>(), "live HDR output off must remove Hdr");
    }

    /// The Interior light beams row composes in the HDR picture: on High it alone keeps the
    /// main view HDR with Light glow off and no upscaler, outdoors as well as indoors (no
    /// interior is loaded in this app), and Off takes the HDR view away again (#4698).
    #[test]
    fn interior_beams_keep_the_view_hdr_everywhere_while_high() {
        let _hdr = crate::hdr::test_lock();
        assert!(!Graphics::preset(Preset::Vanilla).interior_beams && !Graphics::preset(Preset::Enhanced).interior_beams);
        for selected in [ScreenAa::Off, ScreenAa::Taa] {
            let (mut app, camera) = aa_app(selected, true);
            app.world_mut().resource_mut::<Graphics>().glow = false;
            app.update();
            assert!(!app.world().entity(camera).contains::<bevy::camera::Hdr>(), "{selected:?}: row off: not HDR");
            app.world_mut().resource_mut::<Graphics>().interior_beams = true;
            app.update();
            assert!(app.world().entity(camera).contains::<bevy::camera::Hdr>(), "{selected:?}: High makes the view HDR with no interior loaded");
            assert!(!app.world().entity(camera).contains::<bevy::post_process::bloom::Bloom>(), "{selected:?}: and nothing else of the glow");
            app.world_mut().resource_mut::<Graphics>().interior_beams = false;
            app.update();
            assert!(!app.world().entity(camera).contains::<bevy::camera::Hdr>(), "{selected:?}: off again: not HDR");
        }
    }

    #[test]
    fn aerial_perspective_is_off_in_both_looks_and_has_its_own_key() {
        assert!(!Graphics::preset(Preset::Vanilla).aerial_perspective && !Graphics::preset(Preset::Enhanced).aerial_perspective);
        let on = Graphics::only(&["aerial-perspective".into()]).expect("aerial-perspective");
        assert!(on.aerial_perspective);
        assert_eq!(on.describe(), "light glow, aerial perspective");
        let mut g = Graphics::preset(Preset::Vanilla);
        *g.switch("aerial-perspective").expect("settings key") = true;
        assert_eq!(g, on);
        assert!(!Graphics::preset(Preset::Enhanced).describe().contains("aerial"));
    }

    #[test]
    fn night_sky_detail_is_off_in_both_looks_and_has_its_own_key() {
        assert!(!Graphics::preset(Preset::Vanilla).night_sky_detail && !Graphics::preset(Preset::Enhanced).night_sky_detail);
        let on = Graphics::only(&["night-sky-detail".into()]).expect("night-sky-detail");
        assert!(on.night_sky_detail);
        assert_eq!(on.describe(), "light glow, night sky detail");
        let mut g = Graphics::preset(Preset::Vanilla);
        *g.switch("night-sky-detail").expect("settings key") = true;
        assert_eq!(g, on);
        assert!(!Graphics::preset(Preset::Enhanced).describe().contains("night sky"));
    }

    /// The light in the air (#3032 stage 3) is composed in the HDR picture too: its demand
    /// alone keeps the main view HDR, the cached change detection follows the demand both
    /// ways, and an absent or false demand changes nothing.
    #[test]
    fn light_in_the_air_keeps_the_view_hdr_with_glow_and_upscaler_off() {
        let _hdr = crate::hdr::test_lock();
        use crate::medium_air_demand::AirWanted;
        for selected in [ScreenAa::Off, ScreenAa::Taa] {
            let (mut app, camera) = aa_app(selected, true);
            app.world_mut().resource_mut::<Graphics>().glow = false;
            app.update();
            assert!(!app.world().entity(camera).contains::<bevy::camera::Hdr>(), "{selected:?}: no demand resource: not HDR");
            app.insert_resource(AirWanted(false));
            app.update();
            assert!(!app.world().entity(camera).contains::<bevy::camera::Hdr>(), "{selected:?}: demand off: not HDR");
            app.insert_resource(AirWanted(true));
            app.update();
            assert!(app.world().entity(camera).contains::<bevy::camera::Hdr>(), "{selected:?}: the demand makes the view HDR");
            assert!(!app.world().entity(camera).contains::<bevy::post_process::bloom::Bloom>(), "{selected:?}: and nothing else of the glow");
            app.insert_resource(AirWanted(false));
            app.update();
            assert!(!app.world().entity(camera).contains::<bevy::camera::Hdr>(), "{selected:?}: off again: not HDR");
        }
    }

    #[test]
    fn volumetric_light_is_off_in_both_looks_and_has_its_own_key() {
        assert!(!Graphics::preset(Preset::Vanilla).volumetric_light && !Graphics::preset(Preset::Enhanced).volumetric_light);
        let on = Graphics::only(&["volumetric-light".into()]).expect("volumetric-light");
        assert!(on.volumetric_light && !on.volumetric_clouds && !on.cloud_shadows && !on.terrain_shadows, "the light switches no other row on");
        assert_eq!(on.describe(), "light glow, volumetric light");
        let mut g = Graphics::preset(Preset::Vanilla);
        *g.switch("volumetric-light").expect("settings key") = true;
        assert_eq!(g, on);
        assert!(!Graphics::preset(Preset::Enhanced).describe().contains("volumetric"));
        assert!(KEYS.contains(&"volumetric-light"));
    }

    /// The Volumetric light row keeps the view HDR through the demand (medium_air_demand.rs
    /// `follow_demand`, the one writer of `AirWanted`) with Light glow off and no upscaler, and
    /// switching it off takes the HDR view away again.
    #[test]
    fn the_volumetric_light_row_keeps_the_view_hdr() {
        let _hdr = crate::hdr::test_lock();
        use crate::medium_air_demand::{follow_demand, AirAid, AirWanted};
        for selected in [ScreenAa::Off, ScreenAa::Taa] {
            let (mut app, camera) = aa_app(selected, true);
            app.init_resource::<AirAid>().init_resource::<AirWanted>().add_systems(PreUpdate, follow_demand);
            app.world_mut().resource_mut::<Graphics>().glow = false;
            app.update();
            assert!(!app.world().entity(camera).contains::<bevy::camera::Hdr>(), "{selected:?}: row off: not HDR");
            app.world_mut().resource_mut::<Graphics>().volumetric_light = true;
            app.update();
            assert!(app.world().resource::<AirWanted>().0, "{selected:?}: the row asks for the light");
            assert!(app.world().entity(camera).contains::<bevy::camera::Hdr>(), "{selected:?}: the row makes the view HDR");
            app.world_mut().resource_mut::<Graphics>().volumetric_light = false;
            app.update();
            assert!(!app.world().entity(camera).contains::<bevy::camera::Hdr>(), "{selected:?}: off again: not HDR");
        }
    }

    // The guard alone: repeated requests and an earlier registration. Both callers
    // together are covered by the smoke scenario render-diagnostics-combined.
    #[test]
    fn render_diagnostics_guard_allows_repeated_requests() {
        let mut app = App::new();
        ensure_render_diagnostics(&mut app);
        ensure_render_diagnostics(&mut app);
        assert!(app.is_plugin_added::<bevy::render::diagnostic::RenderDiagnosticsPlugin>());

        let mut already_added = App::new();
        already_added.add_plugins(bevy::render::diagnostic::RenderDiagnosticsPlugin);
        ensure_render_diagnostics(&mut already_added);
        assert!(already_added.is_plugin_added::<bevy::render::diagnostic::RenderDiagnosticsPlugin>());
        assert!(already_added.world().contains_resource::<MeasuringDiagnostics>(), "a measuring path marks the run even when the plugin was there");

        // The overlay's request: true only for the call that added it.
        let mut overlay = App::new();
        assert!(add_render_diagnostics(&mut overlay));
        assert!(!add_render_diagnostics(&mut overlay));
        assert!(!overlay.world().contains_resource::<MeasuringDiagnostics>());
    }

    /// The adapter's feature flags for a given sample count, as the device reports them:
    /// `{1, 4, 8}` is what the Lavapipe run of #7298 listed.
    fn features_of(counts: &'static [u32]) -> impl Fn(bevy::render::render_resource::TextureFormat) -> bevy::render::render_resource::TextureFormatFeatures {
        use bevy::render::render_resource::{TextureFormatFeatureFlags as Flags, TextureFormatFeatures, TextureUsages};
        let flags = counts.iter().fold(Flags::empty(), |f, &c| match c {
            2 => f | Flags::MULTISAMPLE_X2,
            4 => f | Flags::MULTISAMPLE_X4,
            8 => f | Flags::MULTISAMPLE_X8,
            _ => f,
        });
        move |_| TextureFormatFeatures { allowed_usages: TextureUsages::empty(), flags }
    }

    #[test]
    fn msaa_support_reads_the_adapters_list_for_the_view_formats() {
        use bevy::render::render_resource::TextureFormat;
        // #7298: Lavapipe lists {1, 4, 8}; 2 is outside the spec's guaranteed {1, 4} and the
        // adapter's list, so 2x is not offered and a 2x setting is lowered to off.
        let lavapipe = msaa_support(features_of(&[1, 4, 8]));
        assert!(lavapipe.supports(1) && lavapipe.supports(4) && lavapipe.supports(8));
        assert!(!lavapipe.supports(2), "2 is not in the adapter's list");
        assert_eq!(supported_samples(Msaa::Sample2, lavapipe), Msaa::Off);
        assert_eq!(supported_samples(Msaa::Sample8, lavapipe), Msaa::Sample8);
        // An adapter without 8 falls back to 4, not to a count it lacks.
        let no_eight = msaa_support(features_of(&[1, 4]));
        assert_eq!(supported_samples(Msaa::Sample8, no_eight), Msaa::Sample4);
        // Every count offered keeps the choice.
        let all = msaa_support(features_of(&[1, 2, 4, 8]));
        assert_eq!(supported_samples(Msaa::Sample2, all), Msaa::Sample2);
        // A format that lacks the count takes it out even when the others have it: the
        // depth target is Depth32Float, whose list can differ from the colour's.
        let depth_gates = msaa_support(|f| {
            if f == TextureFormat::Depth32Float { features_of(&[1, 4])(f) } else { features_of(&[1, 2, 4, 8])(f) }
        });
        assert!(!depth_gates.supports(2), "the depth format gates the count too");
    }

    #[test]
    fn anti_aliasing_row_hides_2x_and_refuses_it_where_the_adapter_lacks_it() {
        let mut app = App::new();
        app.insert_resource(Graphics::preset(Preset::Vanilla))
            .insert_resource(MsaaSetting(Msaa::Off))
            .insert_resource(MsaaSupport(1 | 4 | 8));
        let names: Vec<String> = aa_choice_names(app.world());
        assert_eq!(names, ["Off", "4x", "8x", "FXAA", "SMAA", "TAA"], "2x is not offered on {{1, 4, 8}}");
        // A saved or smoke-picked 2x lands on off, not on a count the device lacks.
        set_aa_choice(app.world_mut(), 1);
        assert_eq!(app.world().resource::<MsaaSetting>().0, Msaa::Off);
        // With no adapter recorded (unit tests) every count is offered.
        let mut open = App::new();
        open.insert_resource(Graphics::preset(Preset::Vanilla)).insert_resource(MsaaSetting(Msaa::Off));
        assert!(aa_choice_names(open.world()).contains(&"2x".to_string()));
    }
}
