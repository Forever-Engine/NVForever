//! Narrow rendering seams shared between `nvf-render` and `nvforever` (#9331).
//!
//! Holds pure marker components, ordering sets, setting enums, and read-only synced
//! snapshots so rendering subsystems in `nvf-render` never depend on `nvf-play` or
//! `nvforever`.

use bevy::prelude::*;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

/// Cross-crate system ordering sets for systems that remain in `nvforever` (`update_sky`,
/// `apply_preset`, `blur_pass`, `shafts_pass`, `world::stream`, `solid_cores::CoreSystems`).
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RenderSet {
    UpdateSky,
    UpdateClouds,
    UpdateNightSky,
    ApplyPreset,
    BlurPass,
    ShaftsPass,
    WorldStream,
    CoreSystems,
    UnderwaterFog,
    ImageSpaceGrade,
}

/// Whether the main camera is currently underwater (`nvforever::underwater`).
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct CameraSubmerged(pub bool);

/// Handoff window hidden state (`nvforever::handoff`).
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hidden(pub bool);

/// Exclusive fullscreen step-down flag (`nvforever::window_mode`).
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExclusiveStepDown(pub bool);

/// The menu's frame-rate cap (`nvforever::menu_pace`; 0 = none).
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct MenuCap(pub u32);

/// Marks extra cameras (scope lenses, menus, etc.) in `nvforever::extra_camera`.
#[derive(Component, Default, Debug, Clone, Copy)]
pub struct ExtraCameraTag;

/// Marks a 3D weapon scope lens camera (`nvforever::scope_view`).
#[derive(Component, Default, Debug, Clone, Copy)]
pub struct LensCamera;

/// Marks a codemod render-to-texture camera (`nvforever::codemod_render_fx`).
#[derive(Component, Default, Debug, Clone, Copy)]
pub struct CodemodRttCamera;

/// Marks the player's Pip-Boy flashlight entity (`nvforever::flashlight`).
#[derive(Component, Default, Debug, Clone, Copy)]
pub struct PlayerFlashlight;

/// Sun shafts component (`nvforever::shafts`).
#[derive(Component, Default, Debug, Clone, Copy)]
pub struct LightShafts {
    pub strength: f32,
}

/// Reflected clouds target metadata (`nvforever::reflection::clouds`).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct ReflectedCloudsTarget {
    pub plane: (u32, f32),
    pub size: UVec2,
    pub main_proxy: Entity,
    pub mesh: AssetId<Mesh>,
    pub sky_cuts: u32,
    pub epoch: u32,
}

/// The water camera's cloud dome and the small linear image it composes (`nvforever::reflection::clouds`).
#[derive(Resource, Default)]
pub struct ReflectedClouds {
    pub image: Option<Handle<Image>>,
    pub ready: std::sync::Arc<std::sync::Mutex<Option<AssetId<Image>>>>,
    pub proxy: Option<Entity>,
    pub target: Option<ReflectedCloudsTarget>,
    pub material: Option<Handle<crate::volumetric_clouds::CloudVolumeMaterial>>,
}

impl ReflectedClouds {
    pub fn release(
        &mut self,
        commands: &mut Commands,
        images: &mut Assets<Image>,
        materials: &mut Assets<crate::volumetric_clouds::CloudVolumeMaterial>,
    ) {
        if let Some(e) = self.proxy.take() {
            commands.entity(e).try_despawn();
        }
        if let Some(m) = self.material.take() {
            materials.remove(&m);
        }
        if let Some(image) = self.image.take() {
            images.remove(&image);
        }
        self.target = None;
        self.ready = std::sync::Arc::default();
    }
}

/// Shader def for distant lights (`nvforever::distant_lights`).
pub const DISTANT_LIGHTS_DEF: &str = "NVF_DISTANT_LIGHTS";

/// Settings key for screen-space reflections (`nvforever::surface_buffer::reflect`).
pub const SSR_KEY: &str = "screen-space-reflections";

/// Settings keys for RTGI / RT shadows (`nvforever::rt_settings`).
pub const BOUNCE_KEY: &str = "rt-bounce-light";
pub const OUTDOORS_KEY: &str = "rt-bounce-light-outdoors";
pub const LAMP_SHADOWS_KEY: &str = "rt-lamp-shadows";

/// Full-detail scenery ring choice (`nvforever::full_detail`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FullDetail {
    #[default]
    Off,
    Seven,
    Nine,
}

impl FullDetail {
    pub const CHOICES: [(&'static str, FullDetail); 3] = [
        ("Off", FullDetail::Off),
        ("7 x 7", FullDetail::Seven),
        ("9 x 9", FullDetail::Nine),
    ];

    pub fn radius(self) -> i32 {
        match self {
            FullDetail::Off => 0,
            FullDetail::Seven => 3,
            FullDetail::Nine => 4,
        }
    }

    pub fn side(self) -> i32 {
        2 * self.radius() + 1
    }

    pub fn name(self) -> &'static str {
        match self {
            FullDetail::Off => "Off",
            FullDetail::Seven => "7 x 7",
            FullDetail::Nine => "9 x 9",
        }
    }

    pub fn describe(self) -> &'static str {
        match self {
            FullDetail::Off => "",
            FullDetail::Seven => "full-detail scenery 7 x 7",
            FullDetail::Nine => "full-detail scenery 9 x 9",
        }
    }

    pub fn of(text: &str) -> Option<FullDetail> {
        let t = text.trim();
        Self::CHOICES.into_iter().find(|(n, _)| n.eq_ignore_ascii_case(t)).map(|(_, v)| v)
    }
}

/// Distant objects reach (`nvforever::distant_objects`).
pub const REACH_NEAR: i32 = 8;
pub const REACH_FAR: i32 = 12;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DistantObjects {
    #[default]
    Off,
    Eight,
    Twelve,
}

impl DistantObjects {
    pub const CHOICES: [(&'static str, DistantObjects); 3] = [
        ("Off", DistantObjects::Off),
        ("8 cells", DistantObjects::Eight),
        ("12 cells", DistantObjects::Twelve),
    ];

    pub fn reach(self) -> i32 {
        match self {
            DistantObjects::Off => 0,
            DistantObjects::Eight => REACH_NEAR,
            DistantObjects::Twelve => REACH_FAR,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            DistantObjects::Off => "Off",
            DistantObjects::Eight => "8 cells",
            DistantObjects::Twelve => "12 cells",
        }
    }

    pub fn describe(self) -> &'static str {
        match self {
            DistantObjects::Off => "",
            DistantObjects::Eight => "distant objects 8 cells",
            DistantObjects::Twelve => "distant objects 12 cells",
        }
    }

    pub fn of(text: &str) -> Option<DistantObjects> {
        let t = text.trim();
        Self::CHOICES.into_iter().find(|(n, _)| n.eq_ignore_ascii_case(t)).map(|(_, v)| v)
    }
}

/// RT bounce-light look (`nvforever::rt_settings::Look`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RtBounceLook {
    #[default]
    Faithful,
    Softer,
    Pronounced,
}

impl RtBounceLook {
    pub const ALL: [RtBounceLook; 3] = [RtBounceLook::Faithful, RtBounceLook::Softer, RtBounceLook::Pronounced];

    pub fn name(self) -> &'static str {
        match self {
            RtBounceLook::Faithful => "Faithful",
            RtBounceLook::Softer => "Softer",
            RtBounceLook::Pronounced => "Pronounced",
        }
    }

    pub fn describe(self) -> &'static str {
        match self {
            RtBounceLook::Faithful => "faithful bounce light look",
            RtBounceLook::Softer => "softer bounce light look",
            RtBounceLook::Pronounced => "pronounced bounce light look",
        }
    }

    pub fn of(text: &str) -> Option<RtBounceLook> {
        let t = text.trim();
        Self::ALL.into_iter().find(|l| l.name().eq_ignore_ascii_case(t))
    }

    /// Each look's openness of the exterior window's bounce [design, the project lead's call of
    /// 2026-11-28]: the weight on the window's bounce is mix(1 - V, 1, open), V the sky the surface sees
    /// (rtgi_volume.wesl `nvf_rtgi_sky_light`). Faithful 0: the bounce only gives back what the sky's
    /// shadowing took, so open ground and open walls keep the stock light; Softer 0.5; Pronounced 1, the
    /// street's light on the walls in the open too. Read by the window's driver (rtgi_window/driver.rs
    /// `sun_open`, where its aid wins).
    pub const SUN_OPEN: [(RtBounceLook, f32); 3] = [
        (RtBounceLook::Faithful, 0.0),
        (RtBounceLook::Softer, 0.5),
        (RtBounceLook::Pronounced, 1.0),
    ];

    pub fn sun_open(self) -> f32 {
        Self::SUN_OPEN.iter().find(|(l, _)| *l == self).map_or(0.0, |(_, o)| *o)
    }
}

/// Dynamic quality governor overrides (`nvforever::quality_governor`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Overrides {
    pub shadows: bool,
    pub cloud_steps: u8,
    pub upscale_steps: u8,
}

impl Overrides {
    pub const NONE: Overrides = Overrides { shadows: false, cloud_steps: 0, upscale_steps: 0 };

    pub fn cloud_level(self, chosen: crate::volumetric_clouds::CloudLevel) -> crate::volumetric_clouds::CloudLevel {
        use crate::volumetric_clouds::CloudLevel;
        const ORDER: [CloudLevel; 3] = [CloudLevel::Performance, CloudLevel::Normal, CloudLevel::High];
        let i = ORDER.iter().position(|&l| l == chosen).unwrap_or(1);
        ORDER[i.saturating_sub(usize::from(self.cloud_steps))]
    }

    pub fn upscale(self, requested: crate::upscaler::UpscalerChoice) -> crate::upscaler::UpscalerChoice {
        use crate::upscaler::{UpscaleQuality, UpscalerChoice};
        let Some(q) = requested.quality() else {
            return requested;
        };
        const ORDER: [UpscaleQuality; 4] = [
            UpscaleQuality::NativeAa,
            UpscaleQuality::Quality,
            UpscaleQuality::Balanced,
            UpscaleQuality::Performance,
        ];
        let Some(i) = ORDER.iter().position(|&x| x == q) else {
            return requested;
        };
        let lowered = ORDER[(i + usize::from(self.upscale_steps)).min(ORDER.len() - 1)];
        match requested {
            UpscalerChoice::Off => UpscalerChoice::Off,
            UpscalerChoice::Fsr(_) => UpscalerChoice::Fsr(lowered),
            UpscalerChoice::Dlss(_) => UpscalerChoice::Dlss(lowered),
            UpscalerChoice::Sgsr2(_) => UpscalerChoice::Sgsr2(lowered),
            UpscalerChoice::MetalFx(_) => UpscalerChoice::MetalFx(lowered),
            UpscalerChoice::Bilinear(_) => UpscalerChoice::Bilinear(lowered),
        }
    }
}

#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QualityOverrides(pub Overrides);

/// Narrow read-only snapshot of `nvforever::imagespace::ScreenModifiers` synced each frame.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq)]
pub struct RenderScreenModifiers {
    pub hdr_active: Option<(fnv_world::imagespace::Hdr, fnv_world::imagespace::Hdr)>,
}

impl RenderScreenModifiers {
    pub fn graded_hdr(&self) -> Option<fnv_world::imagespace::Hdr> {
        self.hdr_active.map(|(_, graded)| graded)
    }

    pub fn hdr_ratio(&self, i: usize) -> f32 {
        let Some((base, graded)) = self.hdr_active else {
            return 1.0;
        };
        let b = base.v[i];
        if b.abs() > 1e-6 { graded.v[i] / b } else { 1.0 }
    }

    #[cfg(test)]
    pub fn set_hdr_for_test(&mut self, base: fnv_world::imagespace::Hdr, graded: fnv_world::imagespace::Hdr) {
        self.hdr_active = Some((base, graded));
    }
}

/// Narrow read-only snapshot of whether RTGI bounce light is active (`nvforever::rtgi_volume`).
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderRtgiActive(pub bool);

/// Narrow read-only snapshot of whether Pip-Boy native resolution is active (`nvforever::upscaler::pipboy_native`).
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderPipBoyNative {
    pub native: bool,
    pub screen_mark: bool,
}

impl RenderPipBoyNative {
    pub fn settings(s: crate::upscaler::prep::UpscaleSettings, native: bool) -> Option<crate::upscaler::prep::UpscaleSettings> {
        use crate::upscaler::prep::UpscaleSettings;
        use crate::upscaler::UpscaleQuality;
        if !native {
            return Some(s);
        }
        match s {
            UpscaleSettings::Fsr(fsr) => Some(UpscaleSettings::Fsr(crate::fsr::FsrUpscaling { quality: UpscaleQuality::NativeAa, ..fsr })),
            UpscaleSettings::Dlss(_) => Some(UpscaleSettings::Dlss(UpscaleQuality::NativeAa)),
            UpscaleSettings::Sgsr2(_) => Some(UpscaleSettings::Sgsr2(UpscaleQuality::NativeAa)),
            UpscaleSettings::Bilinear(_) | UpscaleSettings::Scale(_) => None,
        }
    }
}

/// Narrow read-only snapshot of whether split-screen shadow reduction is active (`nvforever::draw_distance`).
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderShadowSplit(pub bool);

/// Narrow read-only snapshot of mobile thermal runtime cap & upscaler request (`nvforever::mobile_performance`).
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderThermalRuntime {
    pub cap: u32,
    pub forced_upscaler: Option<crate::upscaler::UpscalerChoice>,
}

impl RenderThermalRuntime {
    pub fn effective_cap(&self, asked: u32) -> u32 {
        match (asked, self.cap) {
            (0, c) => c,
            (a, 0) => a,
            (a, c) => a.min(c),
        }
    }

    pub fn render_request(&self, asked: crate::upscaler::UpscalerChoice, supported: bool) -> crate::upscaler::UpscalerChoice {
        if supported { self.forced_upscaler.unwrap_or(asked) } else { asked }
    }
}

/// Runtime hooks registered once at startup by `nvforever` for `dlss` / `frame_gen` / `shadow_rate`.
pub struct RenderHostHooks {
    pub dlss_download_offered: fn(&World) -> bool,
    pub chosen_gpu: fn() -> Option<(String, u32, u32)>,
    pub adapter_choice: fn() -> bevy::render::settings::AdapterChoice,
    pub memory_hints_at_start: fn() -> bevy::render::settings::MemoryHints,
    pub set_shadows: fn(&mut World, bool),
    pub world_material_counts: fn(&bevy::render::renderer::RenderDevice) -> (crate::sun_visibility::StageCounts, bool),
}

static HOST_HOOKS: OnceLock<RenderHostHooks> = OnceLock::new();

pub fn register_host_hooks(hooks: RenderHostHooks) {
    let _ = HOST_HOOKS.set(hooks);
}

pub fn host_hooks() -> Option<&'static RenderHostHooks> {
    HOST_HOOKS.get()
}

/// Counter of outside-frame GPU work (`nvforever::rtgi_volume::outside_frame_gpu`).
pub static FRAME_GPU_OUTSIDE: AtomicU64 = AtomicU64::new(0);

pub fn outside_frame_gpu() {
    FRAME_GPU_OUTSIDE.fetch_add(1, Ordering::Relaxed);
}

/// Whether this tick is the first render substep (`nvforever::pilot_frame::first_substep`).
pub fn first_substep(world: &World) -> bool {
    world
        .get_resource::<bevy::pbr::FirstRenderSubstep>()
        .is_none_or(|step| step.0)
}

/// Wind vector in Bevy space (`nvforever::tree::wind_vector`).
pub fn wind_vector(sky: &crate::sky::SkyState) -> Vec4 {
    wind_vector_by(sky, sky.look.prev.as_ref(), sky.look.fade)
}

pub fn game_wind_vector(sky: &crate::sky::SkyState) -> Vec4 {
    wind_vector_by(sky, sky.prev.as_ref(), sky.fade)
}

fn wind_vector_by(sky: &crate::sky::SkyState, prev: Option<&fnv_world::sky::Weather>, fade: f32) -> Vec4 {
    if let Some(wind_game) = sky.codemod_override.as_deref().and_then(|o| o.wind_vector_game) {
        if sky.interior.is_some() {
            return Vec4::new(1.0, 0.0, 0.0, 0.0);
        }
        let dir = Vec2::new(wind_game[0], -wind_game[1]);
        let speed = dir.length();
        let norm = if speed > 1e-4 { dir / speed } else { Vec2::X };
        return Vec4::new(norm.x, 0.0, norm.y, (speed / 255.0).clamp(0.0, 1.0));
    }
    let speed = |w: &fnv_world::sky::Weather| w.wind_speed as f32 / 255.0;
    let now = speed(&sky.weather);
    let strength = match prev {
        Some(p) => speed(p) + (now - speed(p)) * fade.clamp(0.0, 1.0),
        None => now,
    };
    let strength = if sky.interior.is_some() { 0.0 } else { strength };
    let a = sky.script_wind.unwrap_or(20.0).to_radians();
    Vec3::new(a.cos(), 0.0, -a.sin()).extend((strength * 1000.0).round() / 1000.0)
}

/// Water surface height & type near a cell (`nvforever::water::near_water_surface`).
pub fn near_water_surface(c: &fnv_world::Cell, ws: &fnv_world::Worldspace) -> Option<(f32, u32)> {
    Some((c.water_surface(ws.default_water_height)?, c.water_type.or(ws.water)?))
}

/// Resolve a LOD NIF path for a full model path (`nvforever::distant_objects::lod_model`).
pub fn lod_model(full: &str, exists: impl Fn(&str) -> bool) -> Option<String> {
    let stem = full.strip_suffix(".nif").or_else(|| full.strip_suffix(".NIF"))?;
    if stem.to_ascii_lowercase().ends_with("_lod") {
        return None;
    }
    [format!("{stem}_lod.nif"), format!("{stem}_lod_0.nif")].into_iter().find(|p| exists(p))
}

/// Pure LOD grid helpers shared with `nvforever::lod`.
pub mod lod_core {
    use super::*;

    pub const LEVELS: [i32; 4] = [4, 8, 16, 32];
    pub const LEVEL: i32 = LEVELS[0];
    pub const DEFAULT_FAR: f32 = 125_000.0;

    pub type Grid = (i32, i32);

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct LodGrids {
        pub terrain: Grid,
        pub blocks: Grid,
    }

    pub fn align(c: i32, o: i32, l: i32) -> i32 {
        o + (c - o).div_euclid(l) * l
    }

    pub fn lod_world_name(index: &fnv_world::WorldIndex, world: u32) -> String {
        index
            .worldspaces
            .get(&index.lod_world(world))
            .and_then(|w| w.edid.clone())
            .unwrap_or_default()
            .to_ascii_lowercase()
    }

    pub fn block_path(world_name: &str, x: i32, y: i32) -> String {
        format!("meshes\\landscape\\lod\\{world_name}\\blocks\\{world_name}.level{LEVEL}.x{x}.y{y}.nif")
    }

    pub fn settings_origin(b: &[u8]) -> Option<Grid> {
        let i = |k: usize| b.get(k..k + 2).map(|s| i16::from_le_bytes([s[0], s[1]]) as i32);
        Some((i(12)?, i(14)?))
    }

    fn block_square(world_name: &str, path: &str) -> Option<Grid> {
        let file = path
            .strip_prefix("meshes\\landscape\\lod\\")?
            .strip_prefix(world_name)?
            .strip_prefix("\\blocks\\")?;
        let (x, y) = file
            .strip_prefix(world_name)?
            .strip_prefix(".level4.x")?
            .strip_suffix(".nif")?
            .split_once(".y")?;
        let sq = (x.parse().ok()?, y.parse().ok()?);
        (block_path(world_name, sq.0, sq.1) == path).then_some(sq)
    }

    fn blocks_origin(settings: Grid, squares: impl Iterator<Item = Grid>) -> Grid {
        let mut counts: HashMap<Grid, (usize, Grid)> = HashMap::new();
        for (x, y) in squares {
            let rem = (x.rem_euclid(LEVEL), y.rem_euclid(LEVEL));
            counts
                .entry(rem)
                .and_modify(|(n, min)| {
                    *n += 1;
                    *min = (min.0.min(x), min.1.min(y));
                })
                .or_insert((1, (x, y)));
        }
        if counts.is_empty() {
            return settings;
        }
        let settings_rem = (settings.0.rem_euclid(LEVEL), settings.1.rem_euclid(LEVEL));
        if counts.contains_key(&settings_rem) {
            return settings;
        }
        counts
            .into_iter()
            .max_by(|(ra, (na, _)), (rb, (nb, _))| na.cmp(nb).then_with(|| rb.cmp(ra)))
            .map_or(settings, |(_, (_, min))| min)
    }

    pub fn named_lod_grids(game: &nvf_assets::GameData, name: &str) -> LodGrids {
        let terrain = game
            .read(&format!("lodsettings\\{name}.dlodsettings"))
            .as_deref()
            .and_then(settings_origin)
            .unwrap_or((0, 0));
        let files = game.vfs.paths(|p| block_square(name, p).is_some());
        let blocks = blocks_origin(terrain, files.iter().filter_map(|p| block_square(name, p)));
        if blocks != terrain {
            info!(
                "distant LOD: {name}: none of its {} object blocks is on the grid from {terrain:?}; taken from the files, from {blocks:?}",
                files.len()
            );
        }
        LodGrids { terrain, blocks }
    }
}
