//! Adapters for diagnostics that need application state or scheduling.
use crate::{benchmark, Args};
use bevy::prelude::*;
use nvf_diagnostics::seams::{BenchmarkArgs, HostSet};

impl From<&Args> for BenchmarkArgs {
    fn from(args: &Args) -> Self {
        Self {
            data: args.data.clone(),
            plugins: args.plugins.clone(),
            mo2: args.mo2.clone(),
            profile: args.profile.clone(),
            mod_layers: args.mod_layers.clone(),
            world: args.world.clone(),
            cell: args.cell.clone(),
            pos: args.pos.clone(),
            heading: args.heading,
            pitch: args.pitch,
            hour: args.hour,
            weather: args.weather.clone(),
            weather_seed: args.weather_seed,
            no_lod: args.no_lod,
            no_lodgen: args.no_lodgen,
            day: args.day,
            sun_shadows: args.sun_shadows,
            no_sun_shadows: args.no_sun_shadows,
            light_shadows: args.light_shadows,
            no_grass: args.no_grass,
            fov: args.fov,
            eye_height: args.eye_height,
            time_scale: args.time_scale,
            no_overlay: args.no_overlay,
            frame_generation: args.frame_generation,
            graphics: args.graphics,
            benchmark: args.benchmark.clone(),
            benchmark_presets: args.benchmark_presets.clone(),
            benchmark_actors: args.benchmark_actors,
            benchmark_out: args.benchmark_out.clone(),
            benchmark_screenshots: args.benchmark_screenshots,
            benchmark_process: args.benchmark_process,
            benchmark_upload: args.benchmark_upload,
            benchmark_settings: args.benchmark_settings,
            benchmark_overlay: args.benchmark_overlay,
            benchmark_quality: args.benchmark_quality,
            benchmark_sweep: args.benchmark_sweep,
            benchmark_sweep_plan: args.benchmark_sweep_plan,
            benchmark_sweep_baseline: args.benchmark_sweep_baseline,
            benchmark_sweep_rows: args.benchmark_sweep_rows.clone(),
            play: args.play,
            no_actors: args.no_actors,
            still_sky: args.still_sky,
            npc_packages: args.npc_packages.clone(),
            npc_timescale: args.npc_timescale,
            god: args.god,
            new_game: args.new_game,
            menu: args.menu,
            no_messages: args.no_messages,
            no_voice: args.no_voice,
            no_sound: args.no_sound,
            no_music: args.no_music,
        }
    }
}

pub fn receive(args: &mut Args) -> Result<benchmark::Job, String> {
    let mut launch = BenchmarkArgs::from(&*args);
    let job = benchmark::Job::receive(&mut launch)?;
    args.plugins = launch.plugins;
    args.mo2 = launch.mo2;
    args.mod_layers = launch.mod_layers;
    args.world = launch.world;
    args.cell = launch.cell;
    args.pos = launch.pos;
    args.heading = launch.heading;
    args.pitch = launch.pitch;
    args.hour = launch.hour;
    args.weather = launch.weather;
    args.weather_seed = launch.weather_seed;
    args.no_lod = launch.no_lod;
    args.no_lodgen = launch.no_lodgen;
    args.day = launch.day;
    args.sun_shadows = launch.sun_shadows;
    args.no_sun_shadows = launch.no_sun_shadows;
    args.light_shadows = launch.light_shadows;
    args.no_grass = launch.no_grass;
    args.eye_height = launch.eye_height;
    args.time_scale = launch.time_scale;
    args.no_overlay = launch.no_overlay;
    args.frame_generation = launch.frame_generation;
    args.graphics = launch.graphics;
    args.play = launch.play;
    args.no_actors = launch.no_actors;
    args.still_sky = launch.still_sky;
    args.npc_packages = launch.npc_packages;
    args.npc_timescale = launch.npc_timescale;
    args.god = launch.god;
    args.new_game = launch.new_game;
    args.menu = launch.menu;
    args.no_messages = launch.no_messages;
    args.no_voice = launch.no_voice;
    args.no_sound = launch.no_sound;
    args.no_music = launch.no_music;
    Ok(job)
}

use crate::sky::SkyState;
use benchmark::Runtime;
use bevy::ecs::system::SystemParam;
/// What taking a shared process into its next scene resets: door travel's worldspace
/// switch and the scene's own graphics choices.
#[derive(SystemParam)]
struct SceneReset<'w, 's> {
    commands: Commands<'w, 's>,
    sky: ResMut<'w, SkyState>,
    lod: ResMut<'w, crate::lod::LodState>,
    water: ResMut<'w, crate::water::DistantWater>,
    sky_entities: Query<'w, 's, Entity, crate::worldspace::SkyEntity>,
    game: Res<'w, nvf_assets::GameData>,
    args: Res<'w, crate::Args>,
}

fn enter_scene(
    mut run: ResMut<Runtime>,
    mut reset: SceneReset,
    mut transition: benchmark::SceneTransition<crate::world::WorldData, crate::graphics::Graphics, crate::pipeline_gate::PipelineGate>,
) {
    let r = &mut reset;
    transition.enter(&mut run, &mut |world, to, scene| {
        let (start, sky_day) = (r.args.start_weather.clone(), r.args.sky_day);
        crate::worldspace::switch_to(
            &mut r.commands,
            to,
            world,
            &mut r.sky,
            &mut r.lod,
            &mut r.water,
            &r.sky_entities,
            &r.game,
            &r.args,
            true,
            |world, old| scene_sky(world, old, scene, start.as_deref(), sky_day),
        )
    });
}

fn pool(
    mut commands: Commands,
    world: Res<crate::world::WorldData>,
    mut models: nvf_assets::model::ModelCtx,
    mut water: crate::water::WaterCtx,
) {
    let Some(wid) = world.index.worldspaces[&world.world].water else {
        return;
    };
    let game = crate::world::bevy_to_game(benchmark::ORIGIN);
    let Some(material) = crate::water::water_material(
        &world,
        wid,
        true,
        false,
        Some(game),
        &mut models,
        &mut water,
    ) else {
        return;
    };
    let mesh = water.plane(&mut models.meshes);
    let scale = 0.48;
    commands.insert_resource(benchmark::Pool {
        center: benchmark::ORIGIN,
        half_width: fnv_world::CELL_SIZE * scale / 2.0,
    });
    commands.spawn((
        Mesh3d(mesh),
        MeshMaterial3d(material),
        crate::world::game_to_bevy()
            .with_translation(benchmark::ORIGIN)
            .with_scale(Vec3::new(scale, scale, 1.0)),
        bevy::camera::visibility::RenderLayers::layer(crate::reflection::WATER_LAYER),
    ));
}

fn still_busy(world: &World) -> Option<String> {
    let streamer = world.get_resource::<crate::world::Streamer>()?;
    if !streamer.settled || !streamer.spawning.is_empty() {
        return Some("loaded cells loading".into());
    }
    if !streamer.fades.is_empty() {
        return Some("loaded cells fading".into());
    }
    let centre = streamer.centre.filter(|_| streamer.interior.is_none());
    if world
        .get_resource::<crate::full_detail::FullDetailRing>()
        .is_some_and(|ring| !ring.at_rest(centre, streamer.radius))
    {
        return Some("the full-detail ring loading, fading or unloading".into());
    }
    if world
        .get_resource::<crate::lod::LodState>()
        .is_some_and(|lod| lod.gen_pending() > 0)
    {
        return Some("the distant LOD generating".into());
    }
    // Their own word for what is under way, so a settle that times out says which part.
    if let Some(why) = world
        .get_resource::<crate::distant_objects::DistantState>()
        .and_then(|d| d.busy_reason())
    {
        return Some(format!("distant objects: {why}"));
    }
    None
}

pub fn connect() {
    nvf_diagnostics::seams::connect(nvf_diagnostics::seams::Host {
        install: |path| crate::setup::game_install(path, true, &|_| {}),
        commit: crate::build_commit,
        profile: env!("NVF_BUILD_PROFILE"),
        opt_level: env!("NVF_OPT_LEVEL"),
        apply_quality: |world, label| {
            crate::quality::apply_preset(world, label, crate::quality::given, true)
        },
        add_pool: |app| {
            app.add_systems(PostStartup, pool);
        },
        add_travel: |app| {
            app.add_systems(
                Update,
                (enter_scene, crate::world::travel)
                    .chain()
                    .after(HostSet::Tick)
                    .before(crate::fly::fly)
                    .before(crate::world::stream),
            );
        },
        add_telemetry: |app| {
            app.init_resource::<nvf_diagnostics::seams::Settled>()
                .add_systems(
                    Update,
                    sample_settled
                        .in_set(HostSet::Telemetry)
                        .after(crate::window_mode::ApplyWindowMode)
                        .after(crate::world::loading_gate)
                        .after(crate::handoff::reveal),
                );
        },
        frame_parts: crate::frame_parts::plugin,
        add_reports: nvf_diagnostics::reports::register_world::<crate::world::WorldData>,
        upscaler_reach,
        upscaler_drawn,
        busy: still_busy,
        context: crate::events_log::context,
        test_stall: || crate::stall_watch::test_stall().is_some(),
        place: crate::crash::place_text,
        run_log: crate::crash::run_log_path,
        #[cfg(target_os = "android")]
        ram: crate::memory_budget::read_total_ram_mb,
        cpu: crate::profile::process_cpu_secs,
        stored: crate::settings::stored_at_start,
    });
}

pub fn register(app: &mut App) {
    app.configure_sets(Update, HostSet::Fly.before(crate::fly::fly))
        .init_resource::<nvf_diagnostics::perf_overlay::UpscaleSample>()
        .add_systems(Update, (sample, sample_upscale).in_set(HostSet::Sample).before(HostSet::Tick));
}

fn sample(
    mut commands: Commands,
    streamer: Option<Res<crate::world::Streamer>>,
    lod: Option<Res<crate::lod::LodState>>,
    memory: Option<Res<crate::memory_budget::MemoryBudget>>,
    mut stream: Option<ResMut<nvf_diagnostics::seams::Streaming>>,
    mut budget: Option<ResMut<nvf_diagnostics::seams::MemoryBudget>>,
) {
    use nvf_diagnostics::seams::{MemoryBudget, Streaming};
    if let Some(s) = streamer {
        let value = Streaming {
            loaded: s.loaded.len(),
            settled: s.settled,
            radius: s.radius,
            interior: s.interior,
            pending: lod.as_ref().map_or(0, |l| l.gen_pending()),
        };
        if let Some(old) = stream.as_deref_mut() {
            *old = value;
        } else {
            commands.insert_resource(value);
        }
    } else if stream.is_some() {
        commands.remove_resource::<Streaming>();
    }
    if let Some(m) = memory {
        let value = MemoryBudget {
            vram_use_mb: m.vram_use_mb,
            vram_capacity_mb: m.vram_capacity_mb,
            ram_share: m.ram_share,
            pressed: m.pressed,
        };
        if let Some(old) = budget.as_deref_mut() {
            *old = value;
        } else {
            commands.insert_resource(value);
        }
    } else if budget.is_some() {
        commands.remove_resource::<MemoryBudget>();
    }
}

fn sample_settled(
    streamer: Option<Res<crate::world::Streamer>>,
    mut settled: ResMut<nvf_diagnostics::seams::Settled>,
) {
    settled.0 = streamer.map(|s| s.settled);
}

use crate::world::WorldData;
use nvf_diagnostics::benchmark::path::Scene;

impl nvf_diagnostics::world::WorldView for WorldData {
    fn load_order(&self) -> &'static fnv_esm::LoadOrder<'static> { self.lo }
    fn index(&self) -> &fnv_world::WorldIndex { self.index }
    fn world_id(&self) -> u32 { self.world }
    fn set_world(&mut self, id: u32) { WorldData::set_world(self, id); }
    fn grid_cell(&self, grid: (i32, i32)) -> Option<&fnv_world::Cell> { WorldData::grid_cell(self, grid) }
    fn validate_sky(&self, weather: &str, hour: f32, seed: u64) -> Result<(), String> {
        SkyState::new(self, Some(weather), None, hour, seed)
            .or_else(|e| SkyState::fallback(self, Some(weather), None, hour, seed).map_err(|_| e))
            .map(drop)
    }
}

impl nvf_diagnostics::seams::Pipelines for crate::pipeline_gate::PipelineGate {
    fn install(app: &mut App) {
        if !app.is_plugin_added::<crate::pipeline_gate::PipelineGatePlugin>() {
            app.add_plugins(crate::pipeline_gate::PipelineGatePlugin);
        }
    }
    fn frames(&self) -> u32 { self.frames() }
    fn busy(&self) -> u32 { self.busy() }
    fn asked(&self) -> u32 { self.asked() }
}

impl nvf_diagnostics::seams::SceneGraphics for crate::graphics::Graphics {
    fn describe(&self) -> String { self.describe() }
    fn upscaler(&self) -> crate::upscaler::UpscalerChoice { self.upscaler }
    fn clouds(&self) -> bool { self.volumetric_clouds }
    fn set_clouds(&mut self, on: bool) { self.volumetric_clouds = on; }
    fn enable_overdraw(&mut self) {
        self.volumetric_clouds = true;
        self.volumetric_light = true;
        self.water_reflections = true;
        self.water_effects = true;
    }
}

impl nvf_diagnostics::seams::SceneSky for SkyState {
    fn shadows(&self) -> bool { self.shadows }
}

/// A scene's sky as a fresh process starts it: its weather, hour and day with the
/// benchmark's weather seed, so the weather rolls are the ones a fresh process makes.
/// The look the start took from the command line and the plugin INIs is kept; the
/// previous scene's clock and weather are not (`worldspace::carry_sky` would carry both).
fn scene_sky(
    world: &WorldData,
    old: &SkyState,
    scene: &Scene,
    start: Option<&str>,
    sky_day: Option<f32>,
) -> Result<SkyState, String> {
    let (weather, hour, seed) = (
        Some(scene.weather.as_str()),
        scene.hour,
        benchmark::WEATHER_SEED,
    );
    let mut sky = SkyState::new(world, weather, start, hour, seed)
        .or_else(|e| SkyState::fallback(world, weather, start, hour, seed).map_err(|_| e))?;
    sky.shadows = old.shadows;
    sky.shadow_distance = old.shadow_distance;
    sky.shadow_reach = old.shadow_reach;
    sky.shadow_layout = old.shadow_layout;
    sky.grade = old.grade;
    sky.fog_override = old.fog_override;
    sky.moonlight = old.moonlight;
    sky.cloud_upgrade = old.cloud_upgrade;
    sky.time_scale = 0.0;
    sky.days_passed = nvf_diagnostics::seams::start_days(Some(scene.day), sky_day, None).1;
    Ok(sky)
}

/// Why an Upscaler choice the row offers cannot draw in this run, by the rule that decides
/// what draws (`upscaler::resolve`): FSR or SGSR 2 where they cannot run (the row holds only
/// DLSS and SGSR 2 out of reach itself; review point 3), DLSS where it would need a restart
/// because Streamline was not loaded at the start (review point 4). The session is the
/// upscaler status's once it exists (the first frame), else read now from the supports (one
/// not decided yet counts as there).
fn upscaler_reach(world: &World, name: &str) -> Option<String> {
    use crate::upscaler::{DlssState, Upscaler, UpscalerStatus};
    let session = match world.get_resource::<UpscalerStatus>() {
        Some(status) => status.session,
        // A support not decided yet counts as there: the plan does not claim what it cannot see.
        None => {
            let fsr = world.get_resource::<crate::fsr::FsrSupport>().is_none_or(|s| s.0);
            // MetalFX only ever runs on macOS; there, a support not decided yet counts as there.
            let metalfx = if crate::upscaler::metalfx_platform() {
                let support = world.get_resource::<crate::fsr::MetalFxSupport>().map_or(crate::fsr::MetalFxSupport(true), |s| crate::fsr::MetalFxSupport(s.0));
                crate::fsr::metalfx_unavailable(fsr, Some(&support))
            } else {
                Some(crate::upscaler::Unavailable::MetalFxUnsupported)
            };
            crate::upscaler::session_now(fsr, world.get_resource::<crate::upscaler::sgsr2::Support>().is_none_or(|s| s.0), metalfx)
        }
    };
    match crate::settings::upscaler_named(name)? {
        // Bilinear draws on every GPU (`upscaler::resolve`).
        Upscaler::Off | Upscaler::Bilinear => None,
        Upscaler::Fsr => session.fsr.map(|why| why.words().to_owned()),
        Upscaler::Sgsr2 => session.sgsr2.map(|why| why.words().to_owned()),
        // Where MetalFX can't run, FSR 3.1 draws on a Mac and nothing off one: either way not MetalFX.
        Upscaler::MetalFx => session.metalfx.map(|why| why.words().to_owned()),
        Upscaler::Dlss => match session.dlss {
            DlssState::Ready => None,
            DlssState::Unavailable(why) => Some(why.words().to_owned()),
            DlssState::NotLoaded => Some(benchmark::sweep::DLSS_RESTART.to_owned()),
        },
    }
}

fn upscaler_drawn(world: &World) -> Option<String> {
    let requested = world.get_resource::<crate::graphics::Graphics>()?.upscaler;
    let status = world.get_resource::<crate::upscaler::UpscalerStatus>()?;
    (status.effective() != requested || status.restart_pending()).then(|| status.describe(requested))
}

use crate::fsr::FsrSupport;
use crate::graphics::Graphics;
use crate::upscaler::{UpscaleDrawn, UpscalerStatus};
use bevy::window::PrimaryWindow;
use nvf_diagnostics::perf_overlay::{FpsCounter, Upscale, UpscaleSample};

/// What the upscaling row reads ([`Upscale`]): the main world's effective choice,
/// the DLSS model asked for, what the render world drew and the primary window's size.
#[derive(SystemParam)]
struct UpscaleInputs<'w, 's> {
    graphics: Option<Res<'w, Graphics>>,
    fsr: Option<Res<'w, FsrSupport>>,
    status: Option<Res<'w, UpscalerStatus>>,
    drawn: Option<Res<'w, UpscaleDrawn>>,
    windows: Query<'w, 's, &'static Window, With<PrimaryWindow>>,
}

impl UpscaleInputs<'_, '_> {
    /// None without the graphics settings (a run that draws nothing).
    fn read(&self) -> Option<Upscale> {
        let graphics = self.graphics.as_ref()?;
        let effective = crate::upscaler::effective_temporal(graphics.upscaler, self.fsr.as_ref().is_some_and(|s| s.0), self.status.as_deref());
        Some(Upscale {
            effective,
            model: graphics.dlss_model,
            drawn: self.drawn.as_ref().and_then(|d| d.get()),
            window: self.windows.single().ok().map(|w| w.physical_size()),
        })
    }
}

fn sample_upscale(counter: Option<Res<FpsCounter>>, inputs: UpscaleInputs, mut sample: ResMut<UpscaleSample>) {
    sample.0 = counter.filter(|c| c.show && c.rows.upscale).and_then(|_| inputs.read());
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvf_diagnostics::seams::{MemoryBudget, Streaming};

    #[test]
    fn benchmark_and_overlay_see_current_host_state_including_removal() {
        let mut app = App::new();
        register(&mut app);
        let streamer = crate::sky::cartographer_live_tests::test_streamer(Some(17));
        app.insert_resource(streamer).init_resource::<crate::memory_budget::MemoryBudget>();
        app.world_mut().resource_mut::<crate::memory_budget::MemoryBudget>().vram_use_mb = Some((40, 80));
        app.add_systems(
            Update,
            (|s: Option<Res<Streaming>>, b: Option<Res<MemoryBudget>>, mut frame: Local<u32>| {
                match *frame {
                    0 => {
                        assert_eq!(s.unwrap().interior, Some(17));
                        assert_eq!(b.unwrap().vram_use_mb, Some((40, 80)));
                    }
                    1 => {
                        assert!(!s.unwrap().settled);
                        assert!(b.unwrap().pressed);
                    }
                    _ => assert!(s.is_none() && b.is_none()),
                }
                *frame += 1;
            })
            .in_set(HostSet::Tick),
        );
        app.update();
        app.world_mut()
            .resource_mut::<crate::world::Streamer>()
            .settled = false;
        app.world_mut()
            .resource_mut::<crate::memory_budget::MemoryBudget>()
            .pressed = true;
        app.update();
        app.world_mut().remove_resource::<crate::world::Streamer>();
        app.world_mut()
            .remove_resource::<crate::memory_budget::MemoryBudget>();
        app.update();
    }
}
