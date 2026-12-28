//! Engine-level picture improvements that need no new or changed assets
//! (docs/design/graphics-enhanced.md). `--graphics vanilla` draws the picture the parity
//! checks compare; `--graphics enhanced` adds, each on its own switch of the settings page:
//!
//! - **Ambient occlusion**: a screen-space pass on the depth prepass darkens creases,
//!   corners and the ground under things (`ssao.rs`; works with the multisampled view).
//! - **Longer shadows** (`fine-shadows`): the sun's shadows reach half as far again
//!   (`SkyState::shadow_reach`), the first cascade as near. Their maps are as large as
//!   everyone's: 2048² by default (4096² cost about 2 ms at Novac, #1367; the owner chose
//!   the frame rate), 4096² with the Shadow resolution row ([`SHADOW_RESOLUTIONS`], #2843).
//! - **Bloom**: bright light (the sun and its glare, lamps, lit windows) glows into what
//!   lies around it, thresholded on the tonemapped picture (`post.rs`).
//!
//! One switch is on in `vanilla` too: **Light glow** (`glow`), the soft glow around neon,
//! lamps, glowing beams and fire that the original draws with its HDR pass (the owner
//! plays with `bDoHighDynamicRange=1`), driven by the image space's HDR values
//! (`post.rs` `glow_params`; docs/spec-notes/world.md §6 "HDR and bloom"). `--graphics-only
//! no-glow` (or the settings switch) turns it off. Bloom, when on, adds its pass to it
//! (until 2026-10-25 it replaced it, and with it the HDR view, eye adaptation and the
//! Strip's neon glow).
//! - **Sharpening**: contrast-adaptive sharpening of the picture (`post.rs`).
//! - **Anisotropic filtering 16x** (8x in vanilla) for the game's textures loaded from then on.
//! - **Anti-aliasing**, one choice and not part of `enhanced`: multisampling (`--msaa`,
//!   off, 2x, 4x or 8x), or the view drawn without it and smoothed afterwards by Bevy's
//!   FXAA or SMAA or by temporal anti-aliasing over the frames (`taa.rs`) ([`ScreenAa`]).
//! - **Shadow filtering** of the sun's shadow maps, also not part of `enhanced`: Bevy's
//!   default (Gaussian) as in vanilla, its cheaper hardware 2x2 or its temporal filter
//!   (meant for temporal anti-aliasing).
//! - **Sun shafts**: light streaming past what stands in front of the sun, as strong as
//!   the weather's fog makes the air hazy (`shafts.rs`).
//! - **Screen-space water reflections** where the mirrored reflection camera does not
//!   reach: water at another height than the one it shows, and interiors (`water.wesl`).
//! - **Terrain height blending** (`terrain-height-blend`, off in both presets: whether
//!   `enhanced` turns it on is the owner's call): where landscape texture layers meet, the
//!   incoming texture's brighter texels come through first (terrain.rs "Height blending",
//!   #2550).
//! - **Terrain anti-tiling** (`terrain-anti-tiling`, off in both presets, likewise): the
//!   landscape textures are read at a few offset places hashed from the world and blended,
//!   so their repeat no longer shows as a grid (terrain.rs "Anti-tiling", #2551).
//! - **Terrain parallax** (`terrain-parallax`, off in both presets, likewise until its cost
//!   is measured; it needs Authored materials): the landscape's texture layers whose
//!   texture pack gives a height map (`_p`) show relief near the camera (terrain.rs
//!   "Parallax", #3322).
//! - **Cloud shadows** (`cloud-shadows`, off in both presets: #2670 asked for it "in
//!   `enhanced`", a row the menu overhaul removed, and its strength is not calibrated yet):
//!   the weather's cloud layers darken the sun's direct light where their shadow falls
//!   (cloud_shadows.rs, sun_visibility.rs, docs/design/sun-visibility.md). Switching it
//!   rebuilds the world views' material pipelines.
//! - **Terrain shadows** (`terrain-shadows`, off in both presets: #2671 asked for it "in
//!   `enhanced`", likewise, and its softness and bias are not tuned yet): at a low sun the
//!   landscape shades itself beyond the sun shadows' range (sun_heightfield.rs,
//!   terrain_shadows.rs, sun_visibility.rs, docs/design/terrain-shadows.md). Switching it
//!   rebuilds the world views' material pipelines.
//! - **Heat haze** (`heat-haze`, a prototype, off in both presets): the far ground near the
//!   horizon shimmers slightly on hot clear days, by the sun and the live weather
//!   (`heat_haze.rs`).
//! - **Desert haze** (`desert-haze`, off in every preset): a thin dust haze added to the
//!   weather's own distance fog, thicker with distance and toward the ground, warmer toward
//!   the sun, as far as the weather's fog leaves room for it (haze.rs, #2675).
//! - **Volumetric clouds** (`volumetric-clouds`, a prototype, off in every preset): the
//!   weather's cloud layers drawn as a lit slab of cloud above the world, its cover the one
//!   Cloud shadows composes (volumetric_clouds.rs, #2991).
//! - **Volumetric light** (`volumetric-light`, a prototype, off in every preset): the sun's
//!   light in the air, rays and a glow toward a low sun from a froxel grid
//!   (medium_air*.rs, #3032 stage 3); its strength is a slider of its own
//!   (medium_air_demand.rs `AirStrengthSetting`, not part of this resource). Sun shafts
//!   yield to it while it draws (shafts.rs).
//! - **Aerial perspective** (`aerial-perspective`, off in every preset): far scenery takes on
//!   the weather's sky colours with distance, per colour channel and toward the sun, inside the
//!   weather's own fog (aerial.rs, #2993).
//! - **Night sky detail** (`night-sky-detail`, off in every preset): the stars twinkle, the
//!   moon has a glow and the clouds take its light, from the weather's own colours and fog
//!   (night_sky.rs, #2995).
//! - **Distant lights** (`distant-lights`, off in both presets): at night, placed lights in
//!   the cells beyond the loaded ones show as small glows (distant_lights.rs, #3013).
//!
//! Another switch is off in both looks and not part of `enhanced`: **Blend meshes into
//! ground** (`mesh-terrain-blend`, `mesh_terrain_blend.rs`), outdoor roads, rocks and
//! cliffs taking the landscape's colour and shading where they meet it (#2661).
//!
//! The game's own image space (the grade and the modifiers' blur, imagespace.rs) is left
//! as it is: none of these replaces or repeats it. Every value here is an engineering
//! choice made by eye, not a fact about the original game.

use crate::fsr::FsrQuality;
use crate::ssao::AoLevel;
use crate::upscaler::{DlssModel, UpscaleQuality, UpscalerChoice};
use bevy::light::{DirectionalLightShadowMap, ShadowFilteringMethod};
use bevy::prelude::*;

/// The command line and saved settings expose the same upscaling modes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum FsrMode {
    #[default]
    Off,
    NativeAa,
    Quality,
    Balanced,
    Performance,
    UltraPerformance,
}

impl FsrMode {
    pub fn quality(self) -> Option<FsrQuality> {
        match self {
            Self::Off => None,
            Self::NativeAa => Some(FsrQuality::NativeAa),
            Self::Quality => Some(FsrQuality::Quality),
            Self::Balanced => Some(FsrQuality::Balanced),
            Self::Performance => Some(FsrQuality::Performance),
            Self::UltraPerformance => Some(FsrQuality::UltraPerformance),
        }
    }
}

pub const FSR_CHOICES: [(&str, FsrMode); 6] = [
    ("Off", FsrMode::Off),
    ("Native AA", FsrMode::NativeAa),
    ("Quality", FsrMode::Quality),
    ("Balanced", FsrMode::Balanced),
    ("Performance", FsrMode::Performance),
    ("Ultra Performance", FsrMode::UltraPerformance),
];

/// The older `fsr-upscaling` row's choices by the names its INI lines and the test aids use:
/// [`FSR_CHOICES`]' six as they always were (off and FSR 3.1 at each quality), then DLSS at
/// each quality (#2198). The Upscaler and Upscaling mode rows took over from it and still
/// read these (`settings.rs` `parse_legacy`, the test aid's `fsr-upscaling=<name>`).
pub const FSR_UPSCALING_CHOICES: [(&str, UpscalerChoice); 11] = [
    ("Off", UpscalerChoice::Off),
    ("Native AA", UpscalerChoice::Fsr(UpscaleQuality::NativeAa)),
    ("Quality", UpscalerChoice::Fsr(UpscaleQuality::Quality)),
    ("Balanced", UpscalerChoice::Fsr(UpscaleQuality::Balanced)),
    ("Performance", UpscalerChoice::Fsr(UpscaleQuality::Performance)),
    ("Ultra Performance", UpscalerChoice::Fsr(UpscaleQuality::UltraPerformance)),
    ("DLSS Native AA", UpscalerChoice::Dlss(UpscaleQuality::NativeAa)),
    ("DLSS Quality", UpscalerChoice::Dlss(UpscaleQuality::Quality)),
    ("DLSS Balanced", UpscalerChoice::Dlss(UpscaleQuality::Balanced)),
    ("DLSS Performance", UpscalerChoice::Dlss(UpscaleQuality::Performance)),
    ("DLSS Ultra Performance", UpscalerChoice::Dlss(UpscaleQuality::UltraPerformance)),
];

/// The look as a whole (`--graphics`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Preset {
    /// The picture the parity and picture checks compare: nothing of this module.
    Vanilla,
    /// Every improvement of this module on.
    Enhanced,
}

/// The default of `--graphics` for normal play (test runs default to vanilla; see
/// `main.rs` `graphics_preset`). Vanilla: on the owner's PC (GTX 1050) the enhanced look
/// cost about a third of the frame rate at Goodsprings (docs/design/graphics-enhanced.md
/// §5), so it is asked for with `--graphics enhanced` or switched on in the settings.
pub const PLAY_DEFAULT: Preset = Preset::Vanilla;

/// Anti-aliasing of the finished picture instead of multisampling (the view is then drawn
/// without it). `Off`: the multisampling of [`MsaaSetting`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ScreenAa {
    #[default]
    Off,
    /// Bevy's FXAA (`bevy::anti_alias::fxaa`), at its default thresholds.
    Fxaa,
    /// Bevy's SMAA (`bevy::anti_alias::smaa`), at its default (high) preset.
    Smaa,
    /// Our temporal anti-aliasing (`taa.rs`).
    Taa,
}

/// Which improvements are on (the settings page switches each).
#[derive(Resource, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Graphics {
    pub ambient_occlusion: bool,
    /// Its level while it is on (the Ambient occlusion row's Performance or Quality,
    /// `--ambient-occlusion`; ssao.rs `AoLevel`): Quality in every preset.
    pub ambient_occlusion_level: AoLevel,
    pub fine_shadows: bool,
    pub bloom: bool,
    /// Light glow from the image space's HDR values (on in vanilla; see the module notes).
    pub glow: bool,
    /// Eye adaptation on the light glow's HDR view (`eye_adapt.rs`; on in vanilla).
    pub eye_adaptation: bool,
    /// The light glow's bright pass where the image space's Bright Scale is high (the
    /// Strip's neon at night, `post.rs` `BrightPass`; on in vanilla).
    pub neon_glow: bool,
    pub sharpen: bool,
    pub anisotropic: bool,
    pub screen_aa: ScreenAa,
    /// The requested temporal upscaler (`upscaler.rs`), the one setting for FSR and DLSS. What
    /// draws is the status's effective choice (`upscaler::UpscalerStatus`); it replaces the
    /// selected AA while active; UI is drawn at output resolution. FSR's code reads and writes
    /// it through [`Graphics::fsr`] and [`Graphics::set_fsr`].
    pub upscaler: UpscalerChoice,
    /// The DLSS model asked for (the DLSS model row, `--dlss-model`; `upscaler::DlssModel`):
    /// used while DLSS draws, kept meanwhile. Default: NVIDIA's own pick for each quality.
    pub dlss_model: DlssModel,
    pub light_shafts: bool,
    pub water_reflections: bool,
    pub water_effects: bool,
    /// Water mirrors the world through the reflection camera (`reflection.rs`; on in
    /// vanilla, as the original's water reflects the world). Off, water reflects the sky,
    /// and what is on the screen where `water_reflections` is on.
    pub water_mirror: bool,
    /// How the sun's shadow maps are filtered (Bevy's default, Gaussian, in vanilla).
    pub shadow_filter: ShadowFilteringMethod,
    /// Placed meshes blend into the landscape where they meet it (`mesh_terrain_blend.rs`,
    /// #2661): off in both looks and not part of `enhanced` (the maintainer decides that);
    /// the test aid `NVF_PLAY_TEST_MESH_BLEND` overrides it.
    pub mesh_terrain_blend: bool,
    /// Height-based blending of the landscape's folded texture layers (terrain.rs
    /// "Height blending"; off in both presets) [design, #2550].
    pub terrain_height_blend: bool,
    /// Anti-tiling of the landscape textures (terrain.rs "Anti-tiling"; off in both
    /// presets) [design, #2551].
    pub terrain_anti_tiling: bool,
    /// Parallax from authored height maps on the landscape's folded texture layers
    /// (terrain.rs "Parallax"; off in both presets) [design, #3322].
    pub terrain_parallax: bool,
    /// The weather's clouds shade the sun (cloud_shadows.rs; off in both presets)
    /// [design, #2670].
    pub cloud_shadows: bool,
    /// The landscape shades the sun beyond the cascades (terrain_shadows.rs; off in both
    /// presets) [design, #2671].
    pub terrain_shadows: bool,
    /// Heat haze at distance (heat_haze.rs; a prototype, off in both presets) [design].
    pub heat_haze: bool,
    /// A dust haze in the weather's fog (haze.rs; off in every preset) [design, #2675].
    pub desert_haze: bool,
    /// The weather's clouds as a lit volume (volumetric_clouds.rs; a prototype, off in every
    /// preset) [design, #2991].
    pub volumetric_clouds: bool,
    /// Its level while it is on (the Volumetric clouds row's Performance, Normal or High;
    /// `volumetric_clouds.rs` `CloudLevel`): Normal in every preset [design, 2026-11-23].
    pub volumetric_clouds_level: crate::volumetric_clouds::CloudLevel,
    /// Surfaces whose diffuse has an authored PBR set under `textures\pbr\` are shaded from
    /// it (#2981, docs/spec-notes/pbr-materials.md; on in both looks: a texture pack's maps
    /// are assets, as a diffuse replacer is). Read once at the start (nvf_assets
    /// `authored::set_enabled`, main.rs); this field is the settings row's value for the
    /// next start.
    pub authored_materials: bool,
    /// Authored materials reflect the sky or the room around them (#2981 reflections,
    /// reflection_sky.rs; docs/spec-notes/pbr-materials.md "Reflections on authored
    /// materials"; on in both looks: without a pack, or with Authored materials off, nothing
    /// changes): the row's Sky and room or Scene, not Off ([`Reflections`]). Read once at the
    /// start (nvf_assets `reflection_cube::set_enabled`, main.rs); this field is the settings
    /// row's value for the next start.
    pub authored_reflections: bool,
    /// The same row's Scene: the world camera's reflection cube is captured from the scene
    /// around it instead of the synthetic sky and room (scene_cube.rs, #6035;
    /// docs/spec-notes/pbr-materials.md "The captured scene"; off in both looks: an addition
    /// of our own, and it costs a camera). Counts only with `authored_reflections`
    /// ([`Graphics::reflections`]); the row's Off clears it ([`Graphics::set_reflections`]).
    pub scene_reflections: bool,
    /// Glows of placed lights beyond the loaded cells at night (distant_lights.rs; off in
    /// both presets) [design, #3013].
    pub distant_lights: bool,
    /// Full models of static scenery in the cells beyond the loaded ones, draw-only
    /// (full_detail.rs; 7 x 7 in `enhanced`, off in vanilla) [design, #2701; maintainer
    /// decision 2026-11-21 on #3048].
    pub full_detail: crate::seams::FullDetail,
    /// Static scenery the distant LOD blocks do not hold, from its own LOD models or full
    /// models by size, beyond the loaded cells and the ring, draw-only (distant_objects.rs;
    /// off in both presets) [design, #3014].
    pub distant_objects: crate::seams::DistantObjects,
    /// Far scenery takes on the sky's colours in the weather's fog (aerial.rs; off in every
    /// preset) [design, #2993].
    pub aerial_perspective: bool,
    /// Twinkling stars, a moon glow and moonlit clouds (night_sky.rs; off in every preset)
    /// [design, #2995].
    pub night_sky_detail: bool,
    /// Physical PBR lighting (graphics-enhanced.md §3.25; off in both presets, fixed at the
    /// start: nvf_assets `authored::set_physical_pbr`) [design, #3827].
    pub physical_pbr: bool,
    /// Skin, eyes, hair and foliage scattering (graphics-enhanced.md §3.26; needs
    /// `physical_pbr`; fixed at the start: nvf_assets `authored::set_sss_enabled`) [design, #1503].
    pub subsurface_scattering: bool,
    /// One bounce of screen-space indirect light (ssgi.rs; off in both presets; a live
    /// switch; `NVF_SSGI=1`/`0`/`debug` overrides it in a build with the developer aids)
    /// [design, #3827].
    pub ssgi: bool,
    /// Screen-space reflections on authored materials (surface_buffer/reflect.rs; off in every
    /// preset, fixed at the start, the row on with a reflection cube puts the thin surface buffer
    /// on and keeps the world view HDR) [design, #6151].
    pub screen_space_reflections: bool,
    /// The sun's light in the air (medium_air_demand.rs; a prototype, off in every preset)
    /// [design, #3032 stage 3].
    pub volumetric_light: bool,
    /// The ray-traced bounce light (rt_settings.rs; off in every preset, fixed at the start)
    /// [design, #3009].
    pub rt_bounce_light: bool,
    /// Its exterior part (off in every preset, and not turned on with the bounce light: opt-in)
    /// [design, #3009; owner decision 2026-12-11 on #4992: outdoor bounce light is opt-in].
    pub rt_bounce_outdoors: bool,
    /// Its look (Faithful in every preset) [design, #3009].
    pub rt_bounce_look: crate::seams::RtBounceLook,
    /// The ray-traced lamp shadows (off in every preset) [design, #3009].
    pub rt_lamp_shadows: bool,
    /// Depth-tested replacements for interior window cards [design, #4698].
    pub interior_beams: bool,
}

/// The settings key of the Authored materials row (#2981).
pub const AUTHORED_MATERIALS_KEY: &str = "authored-materials";

/// The settings key of the Reflections on authored materials row (#2981).
pub const AUTHORED_REFLECTIONS_KEY: &str = "authored-reflections";

/// The Reflections on authored materials row's choices (#2981 reflections; #6035, the
/// roadmap's decision in docs/design/graphics-enhanced.md §8.9: one row with a choice,
/// not a second row, since one cube fits a view). The INI keeps each by its [`name`]; the
/// row's older on/off still loads, on as Sky and room (its behaviour then) and off as Off.
///
/// [`name`]: Reflections::name
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reflections {
    /// No cube, metallic held at 0.
    Off,
    /// The synthetic cube: the sky outdoors, the lit room box indoors (reflection_sky.rs).
    SkyAndRoom,
    /// The cube captured from the scene (scene_cube.rs).
    Scene,
}

impl Reflections {
    /// The row's choices in its order.
    pub const ALL: [Reflections; 3] = [Reflections::Off, Reflections::SkyAndRoom, Reflections::Scene];

    /// The choice's name, as the page lists it and the INI keeps it.
    pub fn name(self) -> &'static str {
        match self {
            Reflections::Off => "Off",
            Reflections::SkyAndRoom => "Sky and room",
            Reflections::Scene => "Scene",
        }
    }

    /// The choice of this name, in any case; `None` otherwise.
    pub fn of_name(text: &str) -> Option<Reflections> {
        let t = text.trim();
        Reflections::ALL.into_iter().find(|r| r.name().eq_ignore_ascii_case(t))
    }
}

/// The keys of `--graphics-only`: the settings page's switches and the anti-aliasing,
/// shadow-filter, full-detail, distant-object, cloud-level, reflection and bounce-look choices
/// that are not vanilla's, in the order of [`Graphics::describe`].
pub const KEYS: [&str; 43] = [
    "ambient-occlusion",
    "fine-shadows",
    "bloom",
    "sharpen",
    "anisotropic",
    "fxaa",
    "smaa",
    "taa",
    "light-shafts",
    "water-reflections",
    "water-effects",
    "mesh-terrain-blend",
    "shadow-filter-hardware",
    "shadow-filter-temporal",
    "terrain-height-blend",
    "terrain-anti-tiling",
    "terrain-parallax",
    "cloud-shadows",
    "terrain-shadows",
    "heat-haze",
    "desert-haze",
    "full-detail-7x7",
    "full-detail-9x9",
    "distant-objects-8",
    "distant-objects-12",
    "volumetric-clouds",
    "volumetric-clouds-performance",
    "volumetric-clouds-high",
    "volumetric-light",
    "interior-beams",
    "aerial-perspective",
    "night-sky-detail",
    "physical-pbr",
    "subsurface-scattering",
    "ssgi",
    "screen-space-reflections",
    "distant-lights",
    "authored-reflections-scene",
    "rt-bounce-light",
    crate::seams::OUTDOORS_KEY,
    "rt-bounce-look-softer",
    "rt-bounce-look-pronounced",
    "rt-lamp-shadows",
];

impl Graphics {
    /// FSR's quality when FSR is the requested upscaler; `None` for off and for DLSS (FSR's
    /// code treats a DLSS request as no FSR).
    pub fn fsr(&self) -> Option<FsrQuality> {
        self.upscaler.fsr()
    }

    /// FSR at `quality`, or off: the requested upscaler as the FSR row and `--fsr` set it
    /// before DLSS joined them (both set `upscaler` now; the tests still use it).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn set_fsr(&mut self, quality: Option<FsrQuality>) {
        self.upscaler = UpscalerChoice::from_fsr(quality);
    }

    pub fn preset(p: Preset) -> Self {
        let on = p == Preset::Enhanced;
        Graphics {
            ambient_occlusion: on,
            ambient_occlusion_level: AoLevel::Quality,
            fine_shadows: on,
            bloom: on,
            glow: true,
            eye_adaptation: true,
            neon_glow: true,
            sharpen: on,
            anisotropic: on,
            // Anti-aliasing after the picture is the other choice to multisampling, not
            // part of the enhanced look: temporal softens textures while the view moves,
            // and the owner plays with 8x multisampling (docs/design/graphics-enhanced.md
            // §3.6). The shadow filter stays Bevy's default too (§3.9).
            screen_aa: ScreenAa::Off,
            upscaler: UpscalerChoice::Off,
            dlss_model: DlssModel::Default,
            light_shafts: on,
            water_reflections: on,
            water_effects: on,
            water_mirror: default_water_mirror_for(cfg!(target_os = "android")),
            shadow_filter: ShadowFilteringMethod::Gaussian,
            // Off in both looks, so `enhanced` (quality.rs `enhanced_keys`) leaves it out.
            mesh_terrain_blend: false,
            // Off in both looks: an addition of our own, not part of `enhanced` until the
            // owner chooses so [design, #2550].
            terrain_height_blend: false,
            // The same for anti-tiling [design, #2551].
            terrain_anti_tiling: false,
            // The same for terrain parallax, whose cost is still to measure [design, #3322;
            // the maintainer's call].
            terrain_parallax: false,
            // The same for cloud shadows, whose strength is still to calibrate [design,
            // #2670; the issue's "in enhanced" names a row the overhaul removed].
            cloud_shadows: false,
            // The same for terrain shadows, whose softness and bias are still to tune
            // [design, #2671; the issue's "in enhanced" names a row the overhaul removed].
            terrain_shadows: false,
            // Off in both looks: a prototype of our own [design].
            heat_haze: false,
            // Off in every preset: an addition of our own [design, #2675].
            desert_haze: false,
            // Off in every preset: a prototype of our own [design, #2991].
            volumetric_clouds: false,
            volumetric_clouds_level: crate::volumetric_clouds::CloudLevel::Normal,
            // On in both looks [design, #2981]: without a pack nothing changes.
            authored_materials: true,
            // On in both looks [design, #2981]: without a pack nothing reflects.
            authored_reflections: true,
            // Off in both looks: an addition of our own that draws the scene again [design,
            // #6035 asks the maintainer].
            scene_reflections: false,
            // Off in both looks: an addition of our own [design, #3013].
            distant_lights: false,
            // An addition of our own for machines with GPU headroom: the 7 x 7 ring in
            // `enhanced`, off in vanilla [design, #2701; maintainer decision 2026-11-21 on
            // #3048].
            full_detail: if on { crate::seams::FullDetail::Seven } else { crate::seams::FullDetail::Off },
            // Off in both looks: an addition of our own; whether `enhanced` turns it on is
            // the maintainer's call [design, #3014].
            distant_objects: crate::seams::DistantObjects::Off,
            // Off in every preset: an addition of our own [design, #2993].
            aerial_perspective: false,
            // Off in every preset: an addition of our own [design, #2995].
            night_sky_detail: false,
            physical_pbr: false,
            subsurface_scattering: false,
            ssgi: false,
            // Off in every preset: an experiment of our own [design, #6151; the fork owner's
            // decision, 2026-12-12].
            screen_space_reflections: false,
            // Off in every preset: a prototype of our own [design, #3032 stage 3].
            volumetric_light: false,
            // Off in every preset: additions of our own that need ray tracing [design, #3009].
            // The outdoors row too, and turning the bounce light on leaves it off until the
            // player turns it on [owner decision 2026-12-11 on #4992: outdoor bounce light is
            // opt-in].
            rt_bounce_light: false,
            rt_bounce_outdoors: false,
            rt_bounce_look: crate::seams::RtBounceLook::Faithful,
            rt_lamp_shadows: false,
            // Off in every preset: an addition of our own [design, #4698].
            interior_beams: false,
        }
    }

    /// The Reflections on authored materials row's choice (#6035).
    pub fn reflections(&self) -> Reflections {
        match (self.authored_reflections, self.scene_reflections) {
            (false, _) => Reflections::Off,
            (true, false) => Reflections::SkyAndRoom,
            (true, true) => Reflections::Scene,
        }
    }

    /// Take the Reflections on authored materials row's choice: Off clears Scene too, so
    /// `scene_reflections` is never left on without the row.
    pub fn set_reflections(&mut self, r: Reflections) {
        self.authored_reflections = r != Reflections::Off;
        self.scene_reflections = r == Reflections::Scene;
    }

    /// The switch with this settings key. Not `authored-reflections`: that row is a list of
    /// three choices since #6035, taken only through [`Graphics::set_reflections`], so a bare
    /// `bool` written here can never leave `scene_reflections` on without the row.
    pub fn switch(&mut self, key: &str) -> Option<&mut bool> {
        Some(match key {
            "ambient-occlusion" => &mut self.ambient_occlusion,
            "fine-shadows" => &mut self.fine_shadows,
            "bloom" => &mut self.bloom,
            "glow" => &mut self.glow,
            "eye-adaptation" => &mut self.eye_adaptation,
            "neon-glow" => &mut self.neon_glow,
            "water-mirror" => &mut self.water_mirror,
            "sharpen" => &mut self.sharpen,
            "anisotropic" => &mut self.anisotropic,
            "light-shafts" => &mut self.light_shafts,
            "water-reflections" => &mut self.water_reflections,
            "water-effects" => &mut self.water_effects,
            "mesh-terrain-blend" => &mut self.mesh_terrain_blend,
            "terrain-height-blend" => &mut self.terrain_height_blend,
            "terrain-anti-tiling" => &mut self.terrain_anti_tiling,
            "terrain-parallax" => &mut self.terrain_parallax,
            "cloud-shadows" => &mut self.cloud_shadows,
            "terrain-shadows" => &mut self.terrain_shadows,
            "heat-haze" => &mut self.heat_haze,
            "desert-haze" => &mut self.desert_haze,
            "volumetric-clouds" => &mut self.volumetric_clouds,
            "aerial-perspective" => &mut self.aerial_perspective,
            "night-sky-detail" => &mut self.night_sky_detail,
            "physical-pbr" => &mut self.physical_pbr,
            "subsurface-scattering" => &mut self.subsurface_scattering,
            "ssgi" => &mut self.ssgi,
            crate::seams::SSR_KEY => &mut self.screen_space_reflections,
            AUTHORED_MATERIALS_KEY => &mut self.authored_materials,
            "distant-lights" => &mut self.distant_lights,
            "volumetric-light" => &mut self.volumetric_light,
            crate::seams::BOUNCE_KEY => &mut self.rt_bounce_light,
            crate::seams::OUTDOORS_KEY => &mut self.rt_bounce_outdoors,
            crate::seams::LAMP_SHADOWS_KEY => &mut self.rt_lamp_shadows,
            "interior-beams" => &mut self.interior_beams,
            _ => return None,
        })
    }

    /// Exactly the improvements named ([`KEYS`]) on (`--graphics-only`); of the
    /// anti-aliasings, of the shadow filters, of the full-detail sizes, of the
    /// distant-object reaches, of the clouds' levels and of the reflections' choices the
    /// last named wins.
    pub fn only(keys: &[String]) -> Result<Self, String> {
        let mut g = Graphics::preset(Preset::Vanilla);
        for k in keys.iter().map(|k| k.trim()).filter(|k| !k.is_empty()) {
            match k {
                "fxaa" => g.screen_aa = ScreenAa::Fxaa,
                "smaa" => g.screen_aa = ScreenAa::Smaa,
                "taa" => g.screen_aa = ScreenAa::Taa,
                "shadow-filter-hardware" => g.shadow_filter = ShadowFilteringMethod::Hardware2x2,
                "shadow-filter-temporal" => g.shadow_filter = ShadowFilteringMethod::Temporal,
                "full-detail-7x7" => g.full_detail = crate::seams::FullDetail::Seven,
                "full-detail-9x9" => g.full_detail = crate::seams::FullDetail::Nine,
                "distant-objects-8" => g.distant_objects = crate::seams::DistantObjects::Eight,
                "distant-objects-12" => g.distant_objects = crate::seams::DistantObjects::Twelve,
                // The switch alone is Normal, as an INI written while the row was a switch.
                "volumetric-clouds" | "volumetric-clouds-performance" | "volumetric-clouds-high" => {
                    use crate::volumetric_clouds::CloudLevel;
                    g.volumetric_clouds = true;
                    g.volumetric_clouds_level = match k {
                        "volumetric-clouds-performance" => CloudLevel::Performance,
                        "volumetric-clouds-high" => CloudLevel::High,
                        _ => CloudLevel::Normal,
                    };
                }
                "no-glow" => g.glow = false,
                "no-eye-adaptation" => g.eye_adaptation = false,
                "no-neon-glow" => g.neon_glow = false,
                "no-water-mirror" => g.water_mirror = false,
                "no-authored-materials" => g.authored_materials = false,
                // The Reflections on authored materials row's three choices (#6035); the
                // last named wins, as of the clouds' levels.
                "no-authored-reflections" => g.set_reflections(Reflections::Off),
                AUTHORED_REFLECTIONS_KEY => g.set_reflections(Reflections::SkyAndRoom),
                "authored-reflections-scene" => g.set_reflections(Reflections::Scene),
                // Off already (opt-in since 2026-12-11); still taken, so older command lines run.
                "no-rt-bounce-light-outdoors" => g.rt_bounce_outdoors = false,
                "rt-bounce-look-softer" => g.rt_bounce_look = crate::seams::RtBounceLook::Softer,
                "rt-bounce-look-pronounced" => g.rt_bounce_look = crate::seams::RtBounceLook::Pronounced,
                _ => match g.switch(k) {
                    Some(on) => *on = true,
                    None => return Err(format!("--graphics-only {k}: expected one of {}, no-glow, no-eye-adaptation, no-neon-glow, no-water-mirror, no-authored-materials, no-authored-reflections, no-rt-bounce-light-outdoors", KEYS.join(", "))),
                },
            }
        }
        Ok(g)
    }

    /// The switches that are on, for the log.
    pub fn describe(&self) -> String {
        let names = [
            (self.ambient_occlusion, "ambient occlusion"),
            (self.fine_shadows, "longer shadows"),
            (self.bloom, "bloom"),
            (self.glow, "light glow"),
            ((self.glow || self.physical_pbr) && !self.eye_adaptation, "no eye adaptation"),
            (self.glow && !self.neon_glow, "no neon glow"),
            (self.sharpen, "sharpening"),
            (self.anisotropic, "16x anisotropic filtering"),
            (self.screen_aa == ScreenAa::Fxaa, "FXAA"),
            (self.screen_aa == ScreenAa::Smaa, "SMAA"),
            (self.screen_aa == ScreenAa::Taa, "temporal anti-aliasing"),
            (self.light_shafts, "sun shafts"),
            (self.water_reflections, "screen-space water reflections"),
            (self.water_effects, "water caustics and river flow"),
            (!self.water_mirror, "no mirrored water"),
            (self.mesh_terrain_blend, "meshes blended into the ground"),
            (self.shadow_filter == ShadowFilteringMethod::Hardware2x2, "hardware 2x2 shadow filtering"),
            (self.shadow_filter == ShadowFilteringMethod::Temporal, "temporal shadow filtering"),
            (self.terrain_height_blend, "terrain height blending"),
            (self.terrain_anti_tiling, "terrain anti-tiling"),
            (self.terrain_parallax, "terrain parallax"),
            (self.cloud_shadows, "cloud shadows"),
            (self.terrain_shadows, "terrain shadows"),
            (self.heat_haze, "heat haze"),
            (self.desert_haze, "desert haze"),
            (!self.authored_materials, "no authored materials"),
            (!self.authored_reflections, "no authored reflections"),
            (self.reflections() == Reflections::Scene, "scene reflections"),
            (self.full_detail != crate::seams::FullDetail::Off, self.full_detail.describe()),
            (self.distant_objects != crate::seams::DistantObjects::Off, self.distant_objects.describe()),
            (self.volumetric_clouds, "volumetric clouds"),
            (self.volumetric_light, "volumetric light"),
            (self.interior_beams, "interior beams"),
            (self.aerial_perspective, "aerial perspective"),
            (self.night_sky_detail, "night sky detail"),
            (self.physical_pbr, "physical PBR lighting"),
            // The effect needs Physical lighting (main.rs logs it off without it), so the
            // line names it only when that is on (#8524).
            (self.subsurface_scattering && self.physical_pbr, "subsurface scattering"),
            (self.ssgi, "screen-space global illumination"),
            (self.screen_space_reflections, "screen-space reflections on authored materials"),
            (self.distant_lights, "distant lights"),
            (self.rt_bounce_light, "ray-traced bounce light"),
            (self.rt_bounce_light && self.rt_bounce_outdoors, "ray-traced bounce light outdoors"),
            // The look and the lamp shadows need the bounce light (rt_settings.rs `Choice::any`).
            (self.rt_bounce_light && self.rt_bounce_look != crate::seams::RtBounceLook::Faithful, self.rt_bounce_look.describe()),
            (self.rt_bounce_light && self.rt_lamp_shadows, "ray-traced lamp shadows"),
        ];
        let mut on: Vec<&str> = names.iter().filter(|(on, _)| *on).map(|(_, n)| *n).collect();
        if self.fsr().is_some() {
            on.retain(|n| !matches!(*n, "FXAA" | "SMAA" | "temporal anti-aliasing"));
            on.push("FSR 3.1 upscaling");
        } else if self.upscaler.metalfx().is_some() {
            on.retain(|n| !matches!(*n, "FXAA" | "SMAA" | "temporal anti-aliasing"));
            on.push("MetalFX upscaling");
        } else if self.upscaler.is_dlss() {
            on.retain(|n| !matches!(*n, "FXAA" | "SMAA" | "temporal anti-aliasing"));
            on.push("DLSS upscaling");
        }
        if on.is_empty() {
            "vanilla (no engine-level improvements)".to_string()
        } else {
            on.join(", ")
        }
    }
}

/// Shadow map side of every directional light by default, with longer shadows or without
/// (Bevy's default). 4096² with longer shadows cost about 2.1 ms a frame at Novac and 0.65
/// ms at Goodsprings for edges hardly sharper near the player [observed 2026-11-03, RTX
/// 4070, 1920x1080; owner's choice 2026-11-03, #1367: the smaller maps, for the frame
/// rate]. The Shadow resolution row ([`SHADOW_RESOLUTIONS`]) can choose 4096 in play
/// [engineering choice: the contributor's proposal in #2843, for the maintainer to decide;
/// observed 2026-11-16 with the cascades of that time: 0.2-0.3 ms a frame at Goodsprings,
/// RTX 5070 Ti, 2560 × 1440 (docs/design/frame-rate-audit.md §12)], and the sun's Quality
/// cascades are laid out for the side chosen (sky.rs `shadow_cascade_layout`).
pub const SHADOW_MAP: usize = if cfg!(target_os = "android") { 1024 } else { 2048 };

/// Default sun shadow map side per target platform: `1024` on Android (~20 MiB for 5
/// depth layers instead of ~80.3 MiB at `2048`), keeping Desktop at `2048` [design, #7981].
#[cfg_attr(not(test), allow(dead_code))]
pub fn default_shadow_map_for(is_android: bool) -> usize {
    if is_android { 1024 } else { 2048 }
}

/// Default planar water mirror pass per platform: enabled on Desktop, disabled by default
/// on Android so water keeps hardware TBDR Early-Z without binding the fragment SSBO
/// visibility counter [design, #7983].
pub fn default_water_mirror_for(is_android: bool) -> bool {
    !is_android
}

/// The settings page's Shadow resolution choices, in its order: the side of
/// `DirectionalLightShadowMap`, [`SHADOW_MAP`] first [engineering choice, #2843]. Bevy
/// keeps every directional light's cascades and every shadowed spot light's map as layers
/// of one 32-bit depth texture of that side (the vendored bevy_pbr light.rs
/// `prepare_lights`: as many layers as the most cascades any view's directional lights
/// have, plus one per shadowed spot light), so the row sizes the sun's cascades, the
/// first-person arms' shade light's cascade (player_body.rs) and the flashlight's shadow
/// (flashlight.rs). By arithmetic a layer of 4096² takes 64 MiB against 16 MiB at 2048²:
/// on Quality by day in first person, four sun cascades and the arms' one, about 240 MiB more; on Performance
/// (three, no arms shade light) about 144 MiB more; with the flashlight on 48 MiB more
/// again, and its shadow pass draws 4096² too. Not measured.
#[cfg(target_os = "android")]
pub const SHADOW_RESOLUTIONS: [(&str, usize); 2] = [("1024", 1024), ("2048", 2048)];
#[cfg(not(target_os = "android"))]
pub const SHADOW_RESOLUTIONS: [(&str, usize); 2] = [("2048", 2048), ("4096", 4096)];

/// The Shadow resolution row's choice now (an index into [`SHADOW_RESOLUTIONS`]; a side
/// not among them reads as the first).
pub fn shadow_resolution_choice(world: &World) -> usize {
    let side = chosen_map_side(world);
    SHADOW_RESOLUTIONS.iter().position(|&(_, s)| s == side).unwrap_or(0)
}

/// The side the Shadow resolution row chose, kept apart from the maps' side in use while
/// the split profile draws them one step smaller ([`split_map_side`]), so the row and the
/// INI keep the player's choice.
#[derive(Resource, Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChosenShadowMap(pub usize);

/// The least side the split profile draws the shadow maps at [design].
pub const SPLIT_MAP_FLOOR: usize = 1024;

/// The split profile's shadow maps (one resolution step down): half the chosen side (4096 -> 2048, 2048 -> 1024), not under
/// [`SPLIT_MAP_FLOOR`]. A 1024² layer takes 4 MiB against 16 MiB at 2048² (by
/// arithmetic, 32-bit depth), and its shadow passes draw a quarter of the texels.
pub fn split_map_side(side: usize) -> usize {
    (side / 2).max(SPLIT_MAP_FLOOR).min(side)
}

/// The side the row chose: [`ChosenShadowMap`], or the maps' side before any choice.
pub fn chosen_map_side(world: &World) -> usize {
    world.get_resource::<ChosenShadowMap>().map_or_else(|| crate::sky::map_side(world.get_resource::<DirectionalLightShadowMap>()), |c| c.0)
}

/// Say the shadow maps' side at the start and whenever it changes (the Shadow resolution
/// row): `sun shadows: maps 2048 x 2048 texels`. PostUpdate, before Bevy builds the
/// cascades and so before `sky::log_sun_cascades` says their bounds: the side is said
/// before the bounds laid out for it.
pub fn log_shadow_map(map: Option<Res<DirectionalLightShadowMap>>) {
    if let Some(map) = map.filter(|m| m.is_changed()) {
        info!("sun shadows: maps {0} x {0} texels", map.size);
    }
}
/// With longer shadows they reach this many times `--shadow-distance`.
pub const FINE_SHADOW_REACH: f32 = 1.5;

/// The multisampling of the main view: `--msaa`, then the settings page's anti-aliasing
/// choice; used while [`Graphics::screen_aa`] is off. A count the device does not offer
/// is lowered when the setting is written ([`supported_samples`]) and the row's choices
/// leave it out ([`aa_choice_names`]), so the view never asks for a count its formats
/// cannot take (#7298).
#[derive(Resource, Clone, Copy, Debug, PartialEq, Eq)]
pub struct MsaaSetting(pub Msaa);

/// The formats the main view's multisampled targets are created in, which a sample count
/// must be supported on: the colour (`Rgba8UnormSrgb`, or `Rgba16Float` while the view is
/// HDR — glow, an upscaler, HDR output, physical lighting) and the depth (`Depth32Float`,
/// Bevy's `CORE_3D_DEPTH_FORMAT`). The log of #7298 names the first two targets that
/// failed: `main_texture_sampled` in `Rgba8UnormSrgb` and `view_depth_texture` in
/// `Depth32Float`.
pub const VIEW_SAMPLE_FORMATS: [bevy::render::render_resource::TextureFormat; 3] = [
    bevy::render::render_resource::TextureFormat::Rgba8UnormSrgb,
    bevy::render::render_resource::TextureFormat::Rgba16Float,
    bevy::render::render_resource::TextureFormat::Depth32Float,
];

/// Which sample counts the adapter allows for [`VIEW_SAMPLE_FORMATS`] (#7298): the WebGPU
/// spec guarantees only 1 and 4 samples for these formats, so 2 and 8 are the adapter's
/// to give. Bevy requests `TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES` by default
/// (`WgpuSettings::features`), so the adapter's own list is what texture creation checks.
#[derive(Resource, Clone, Copy, Debug, PartialEq, Eq)]
pub struct MsaaSupport(pub u32);

impl MsaaSupport {
    /// Every count offered (1, 2, 4 and 8): what stands in without an adapter (unit tests
    /// with no renderer).
    pub const ALL: MsaaSupport = MsaaSupport(1 | 2 | 4 | 8);

    /// Whether `samples` is supported.
    pub fn supports(self, samples: u32) -> bool {
        samples == 1 || (self.0 & samples != 0 && samples & (samples - 1) == 0)
    }
}

impl Default for MsaaSupport {
    fn default() -> Self {
        Self::ALL
    }
}

/// The sample counts 2, 4 and 8 the adapter allows for every format in
/// [`VIEW_SAMPLE_FORMATS`], from what it says of a format's flags.
pub fn msaa_support(features: impl Fn(bevy::render::render_resource::TextureFormat) -> bevy::render::render_resource::TextureFormatFeatures) -> MsaaSupport {
    let bits = [2u32, 4, 8]
        .into_iter()
        .filter(|&n| VIEW_SAMPLE_FORMATS.iter().all(|&f| features(f).flags.sample_count_supported(n)))
        .fold(0, |mask, n| mask | n);
    MsaaSupport(bits)
}

/// [`msaa_support`] of the adapter in use.
pub fn adapter_msaa_support(adapter: &bevy::render::renderer::RenderAdapter) -> MsaaSupport {
    msaa_support(|format| adapter.get_texture_format_features(format))
}

/// `asked` lowered to the highest count the adapter supports at or below it (off is 1):
/// the view's targets are never created at a count the adapter does not list (#7298).
pub fn supported_samples(asked: Msaa, support: MsaaSupport) -> Msaa {
    [Msaa::Sample8, Msaa::Sample4, Msaa::Sample2, Msaa::Off]
        .into_iter()
        .find(|m| m.samples() <= asked.samples() && support.supports(m.samples()))
        .unwrap_or(Msaa::Off)
}

/// The adapter's multisampling support as the app holds it; with no adapter recorded
/// (tests) every count is taken.
pub fn msaa_support_in(world: &World) -> MsaaSupport {
    world.get_resource::<MsaaSupport>().copied().unwrap_or_default()
}

/// The settings page's anti-aliasing choices, in its order: the multisampling levels,
/// then the anti-aliasing after the picture.
pub const AA_CHOICES: [(&str, ScreenAa, Msaa); 7] = [
    ("Off", ScreenAa::Off, Msaa::Off),
    ("2x", ScreenAa::Off, Msaa::Sample2),
    ("4x", ScreenAa::Off, Msaa::Sample4),
    ("8x", ScreenAa::Off, Msaa::Sample8),
    ("FXAA", ScreenAa::Fxaa, Msaa::Off),
    ("SMAA", ScreenAa::Smaa, Msaa::Off),
    ("TAA", ScreenAa::Taa, Msaa::Off),
];

/// Whether FSR draws now (the effective upscaler, `upscaler::effective`, is FSR): FSR's own
/// question. What every temporal upscaler shares asks `upscaler::temporal_active`. With DLSS
/// asked for while FSR keeps drawing until a restart, this stays true.
#[cfg(any(test, feature = "test-support"))]
pub fn fsr_active(world: &World) -> bool {
    crate::upscaler::effective(world).fsr().is_some()
}

/// The saved native anti-aliasing choice, an index of [`AA_CHOICES`]. It is kept
/// while FSR is active, so switching FSR off restores it.
pub fn aa_choice(world: &World) -> usize {
    let (aa, msaa) = (world.resource::<Graphics>().screen_aa, world.resource::<MsaaSetting>().0);
    AA_CHOICES.iter().position(|&(_, a, m)| a == aa && (aa != ScreenAa::Off || m == msaa)).unwrap_or(0)
}

/// The choices the anti-aliasing row shows: [`AA_CHOICES`] without a multisampling count
/// the adapter does not support for [`VIEW_SAMPLE_FORMATS`] (#7298: a device whose list
/// is `{1, 4, 8}` is not offered 2x).
pub fn aa_choice_names(world: &World) -> Vec<String> {
    let support = msaa_support_in(world);
    AA_CHOICES.iter().filter(|&&(_, _, m)| support.supports(m.samples())).map(|c| c.0.to_string()).collect()
}

/// Choose anti-aliasing `i` of [`AA_CHOICES`]: a multisampling level is also the one the
/// others give back to when chosen away from; the others keep the level. A level the
/// adapter does not support is lowered to the nearest it does ([`supported_samples`]) and
/// said once (#7298).
pub fn set_aa_choice(world: &mut World, i: usize) {
    let (name, aa, msaa) = AA_CHOICES[i.min(AA_CHOICES.len() - 1)];
    if aa == ScreenAa::Off {
        let wanted = supported_samples(msaa, msaa_support_in(world));
        if wanted != msaa {
            info!("graphics: multisampling {name} is not supported by this device's view formats; using {}", msaa_name(wanted));
        }
        world.resource_mut::<MsaaSetting>().0 = wanted;
    }
    world.resource_mut::<Graphics>().screen_aa = aa;
}

/// The settings page's shadow-filter choices, in its order.
pub const SHADOW_FILTERS: [(&str, ShadowFilteringMethod); 3] = [
    ("Fast", ShadowFilteringMethod::Hardware2x2),
    ("Smooth", ShadowFilteringMethod::Gaussian),
    ("Temporal", ShadowFilteringMethod::Temporal),
];

/// `--msaa`'s samples as a word for the log.
pub fn msaa_name(m: Msaa) -> &'static str {
    match m {
        Msaa::Off => "off",
        Msaa::Sample2 => "2x",
        Msaa::Sample4 => "4x",
        Msaa::Sample8 => "8x",
    }
}

/// Test aid for measuring (`--log-frame-times`, `--graphics-cycle`): log the frame time
/// every `every` seconds of real time and then, with a cycle, switch to its next set of
/// improvements (the first half second after a switch, when pipelines compile, is left
/// out of the figures). A set may also change the sun's shadows: `no-sun-shadows`,
/// `shadow-distance=<units>`, `cascades=<n>` (n cascades in the spacing of before #2843:
/// [`apply_shadow_step`]), `shadow-thin=<ratio>` (otherwise as at the start).
///
/// Each period also logs processor time a frame: `cpu time: main thread <m> ms a frame,
/// process <p> ms a frame` (Windows; `profile::thread_cpu_secs` of the thread running this
/// system, `profile::process_cpu_secs`) and `cpu time by thread: main <ms>, render <ms>,
/// read pool <ms>, compute <ms>, async compute <ms>, io <ms>, pipelines <ms>, other <ms>
/// ms a frame (<n> threads; <a> new, <g> gone)` (Windows, Linux and Android: every
/// thread's time summed by its name, `profile::threads_cpu` and `profile::threads_line`;
/// its `main` is the process's first thread; terrain bake, clouds, physics, scripts, audio
/// and present are listed before `other` when not zero, the new and gone threads when
/// any). Both are read at the same moments, the end of each period, and divided by the
/// same frames; the first period only takes the first reading.
#[derive(Clone, Default)]
pub struct FrameTimes {
    pub every: f32,
    pub cycle: Vec<CycleStep>,
}

/// One set of `--graphics-cycle`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CycleStep {
    pub graphics: Graphics,
    /// `no-sun-shadows` was among the keys: the sun casts no shadows during this set.
    pub no_sun_shadows: bool,
    /// `shadow-distance=<units>`.
    pub shadow_distance: Option<f32>,
    /// `cascades=<n>`: n cascades spaced as before #2843 (`sky::CascadeLayout::Spaced`).
    pub cascades: Option<usize>,
    /// `shadow-thin=<ratio>` (shadow_thin.rs).
    pub shadow_thin: Option<f32>,
}

impl FrameTimes {
    /// `--graphics-cycle`: sets separated by `;`, each `vanilla`, `enhanced` or keys as
    /// for `--graphics-only`, any of them with `no-sun-shadows` among its keys.
    pub fn parse_cycle(text: &str) -> Result<Vec<CycleStep>, String> {
        text.split(';').map(str::trim).filter(|t| !t.is_empty()).map(|t| {
            let keys: Vec<String> = t.split(',').map(|k| k.trim().to_string()).filter(|k| !k.is_empty()).collect();
            let no_sun_shadows = keys.iter().any(|k| k == "no-sun-shadows");
            let value = |name: &str| {
                keys.iter()
                    .find_map(|k| k.strip_prefix(name))
                    .map(|v| v.parse::<f32>().map_err(|e| format!("--graphics-cycle {name}{v}: {e}")))
                    .transpose()
            };
            let shadow_distance = value("shadow-distance=")?;
            let cascades = value("cascades=")?.map(|n| n as usize);
            let shadow_thin = value("shadow-thin=")?;
            let keys: Vec<String> = keys.iter().filter(|k| *k != "no-sun-shadows" && !k.contains('=')).cloned().collect();
            let graphics = match keys.as_slice() {
                [] => Graphics::preset(Preset::Vanilla),
                [k] if k == "vanilla" => Graphics::preset(Preset::Vanilla),
                [k] if k == "enhanced" => Graphics::preset(Preset::Enhanced),
                _ => Graphics::only(&keys)?,
            };
            Ok(CycleStep { graphics, no_sun_shadows, shadow_distance, cascades, shadow_thin })
        }).collect()
    }
}

/// The improvements to start with, `--msaa` and the frame-time test aid.
/// Marks a run whose measuring paths (the frame-time aid, frame telemetry's `gpu`, the span
/// profile) asked for the GPU diagnostics: they then record all the time, and the frame
/// split (`perf_overlay::split`) never takes the recorder out.
#[derive(Resource)]
pub struct MeasuringDiagnostics;

/// Add the shared GPU diagnostics once when a measuring path needs them, and mark the run
/// as measuring with them ([`MeasuringDiagnostics`]).
pub fn ensure_render_diagnostics(app: &mut App) {
    app.insert_resource(MeasuringDiagnostics);
    add_render_diagnostics(app);
}

/// Add the GPU diagnostics unless they are there (another path, or Bevy's own with Tracy);
/// true when this call added them.
pub fn add_render_diagnostics(app: &mut App) -> bool {
    if app.is_plugin_added::<bevy::render::diagnostic::RenderDiagnosticsPlugin>() {
        return false;
    }
    app.add_plugins(bevy::render::diagnostic::RenderDiagnosticsPlugin);
    true
}
