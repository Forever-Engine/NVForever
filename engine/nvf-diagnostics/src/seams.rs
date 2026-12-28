//! Data and scheduling contracts shared with the application.
use bevy::prelude::*;
use std::path::{Path, PathBuf};

#[derive(Resource, Default)]
pub struct MemoryBudget {
    pub vram_use_mb: Option<(u64, u64)>,
    pub vram_capacity_mb: Option<u64>,
    pub ram_share: Option<f64>,
    pub pressed: bool,
}

#[derive(Resource, Default)]
pub struct Streaming {
    pub loaded: usize,
    pub interior: Option<u32>,
    pub radius: i32,
    pub settled: bool,
    pub pending: usize,
}

/// Sampled after loading and handoff, just before telemetry collection.
#[derive(Resource, Default)]
pub struct Settled(pub Option<bool>);

#[derive(SystemSet, Debug, Clone, Copy, Hash, PartialEq, Eq)]
pub enum HostSet {
    Fly,
    CapRate,
    Telemetry,
    Sample,
    Tick,
}

pub const GPU_PRESSURE: (f64, f64) = (0.85, 0.75);
pub const USE_GPU_PRESSURE: bool = !cfg!(target_os = "android");
pub const RAM_PRESSURE: (f64, f64) = (0.90, 0.80);
pub const P2_ENV: &str = "NVF_SPLIT_P2";
/// The log directive for Bevy's warning per idle system, the only line of that module
/// [documented: bevy_ecs 0.20.1 `system/system.rs`]. It stands before the `[Log]` levels, so
/// `bevy_ecs::system::system=warn` there brings the lines back.
pub const LOG_DIRECTIVE: &str = "bevy_ecs::system::system=error";

use crate::{benchmark, frame_gen, graphics, light_shadows, shadow_rate};

/// Only the command-line state the benchmark driver reads or changes.
#[derive(Default, Resource)]
pub struct BenchmarkArgs {
    pub data: Option<PathBuf>,
    pub plugins: Vec<String>,
    pub mo2: Option<PathBuf>,
    pub profile: Option<String>,
    pub mod_layers: Vec<PathBuf>,
    pub world: String,
    pub cell: String,
    pub pos: Option<String>,
    pub heading: f32,
    pub pitch: f32,
    pub hour: Option<f32>,
    pub weather: Option<String>,
    pub weather_seed: Option<u64>,
    pub no_lod: bool,
    pub no_lodgen: bool,
    pub day: Option<f32>,
    pub sun_shadows: Option<shadow_rate::SunShadowMode>,
    pub no_sun_shadows: bool,
    pub light_shadows: Option<light_shadows::LightShadowMode>,
    pub no_grass: bool,
    pub fov: f32,
    pub eye_height: f32,
    pub time_scale: f32,
    pub no_overlay: bool,
    pub frame_generation: Option<frame_gen::FrameGenKind>,
    pub graphics: Option<graphics::Preset>,
    pub benchmark: Option<String>,
    pub benchmark_presets: Vec<graphics::Preset>,
    pub benchmark_actors: bool,
    pub benchmark_out: Option<PathBuf>,
    pub benchmark_screenshots: bool,
    pub benchmark_process: Option<benchmark::Process>,
    pub benchmark_upload: bool,
    pub benchmark_settings: Option<benchmark::SettingsSource>,
    pub benchmark_overlay: Option<benchmark::Overlay>,
    pub benchmark_quality: Option<benchmark::QualityArg>,
    pub benchmark_sweep: Option<benchmark::SweepMode>,
    pub benchmark_sweep_plan: bool,
    pub benchmark_sweep_baseline: Option<benchmark::SweepBaseline>,
    pub benchmark_sweep_rows: Vec<String>,
    pub play: bool,
    pub no_actors: bool,
    pub still_sky: bool,
    pub npc_packages: Vec<String>,
    pub npc_timescale: f32,
    pub god: bool,
    pub new_game: bool,
    pub menu: bool,
    pub no_messages: bool,
    pub no_voice: bool,
    pub no_sound: bool,
    pub no_music: bool,
}

/// Application hooks shared by startup, ECS systems and background reporting threads.
/// The function pointers never retain a World or a player's launch arguments.
pub struct Host {
    pub install: fn(Option<&Path>) -> Result<fnv_install::GameInstall, String>,
    pub profile: &'static str,
    pub opt_level: &'static str,
    pub commit: fn() -> Option<&'static str>,
    pub apply_quality: fn(&mut World, &str) -> Option<Vec<&'static str>>,
    pub add_pool: fn(&mut App),
    pub add_travel: fn(&mut App),
    pub add_telemetry: fn(&mut App),
    pub frame_parts: fn(&mut App),
    pub add_reports: fn(&mut App),
    pub upscaler_reach: fn(&World, &str) -> Option<String>,
    pub upscaler_drawn: fn(&World) -> Option<String>,
    pub busy: fn(&World) -> Option<String>,
    pub context: fn() -> (Option<f32>, &'static str),
    pub test_stall: fn() -> bool,
    pub place: fn() -> String,
    pub run_log: fn() -> Option<&'static Path>,
    #[cfg(target_os = "android")]
    pub ram: fn() -> Option<u64>,
    pub cpu: fn() -> Option<f64>,
    pub stored: fn(&str) -> Option<String>,
}

pub(crate) static HOST: std::sync::OnceLock<Host> = std::sync::OnceLock::new();

/// Android restarts reuse the same process and the same host functions.
pub fn connect(hooks: Host) {
    HOST.get_or_init(|| hooks);
}

pub(crate) fn host() -> &'static Host {
    HOST.get()
        .expect("connect diagnostics before launching the application")
}

pub fn start_days(day: Option<f32>, sky_day: Option<f32>, plugins: Option<f32>) -> (f32, f32) {
    let game = day.or(plugins).unwrap_or(0.0).floor();
    (game, sky_day.map_or(game, f32::floor))
}

pub(crate) fn mo2_folders(args: &BenchmarkArgs) -> Vec<(std::path::PathBuf, &'static str)> {
    let Some(instance) = args.mo2.clone().or_else(fnv_install::mo2::instance_dir) else {
        return Vec::new();
    };
    let layout = fnv_install::mo2::Layout::open(&instance, args.profile.as_deref()).ok();
    crate::reports::mo2_folders(&instance, layout.as_ref())
}

/// Read the live renderer counters without caching them across frames.
pub trait Pipelines: Resource + Clone {
    fn install(app: &mut App);
    fn frames(&self) -> u32;
    fn busy(&self) -> u32;
    fn asked(&self) -> u32;
}

pub trait SceneGraphics: Resource<Mutability = bevy::ecs::component::Mutable> {
    fn describe(&self) -> String;
    fn upscaler(&self) -> crate::upscaler::UpscalerChoice;
    fn clouds(&self) -> bool;
    fn set_clouds(&mut self, on: bool);
    fn enable_overdraw(&mut self);
}

pub trait SceneSky: Resource {
    fn shadows(&self) -> bool;
}
