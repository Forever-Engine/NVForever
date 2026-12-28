//! Pure lighting, display-value color, tonemapper curve, and shader-hook primitives
//! shared between `nvf-render` and `nvforever` (#9331).

use bevy::prelude::*;
use bevy::shader::Shader;
use fnv_world::lighting::light_flags;
use std::f32::consts::PI;

pub mod display_shader;
#[cfg(any(test, feature = "test-support"))]
pub use self::display_shader::{
    flashlight_display_scale, flashlight_specular_scale, lighting_patched, BEVY_ATTENUATION,
    FIRST_PERSON_FLASHLIGHT_DIFFUSE, FIRST_PERSON_FLASHLIGHT_SPECULAR, FRESNEL_EDIT,
    GAME_ATTENUATION, PHYSICAL_ATTENUATION, SPECULAR_EDITS,
};
pub use self::display_shader::unix_lines;
#[cfg(any(test, feature = "test-support"))]
pub mod hook_resolve;
#[cfg(any(test, feature = "test-support"))]
pub mod hook_text;
#[cfg(feature = "test-support")]
pub mod flashlight_fixture;

/// A light colour of a world view as display values (bytes / 255, or a model's stored
/// colour): handed to Bevy unconverted, for the display-value sum (`display_shader`).
pub fn display_color(c: [f32; 3]) -> Color {
    Color::LinearRgba(LinearRgba::rgb(c[0], c[1], c[2]))
}

/// The display value (0..1, sRGB) of a linear colour channel: the inverse of
/// `fnv_world::sky::srgb_to_linear`, so a record's byte b comes back as b / 255.
pub fn linear_to_display(v: f32) -> f32 {
    let v = v.max(0.0);
    if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

/// A world view's ambient light colour (display values) for `GlobalAmbientLight`, with
/// the negative alpha that marks the view for the display-value sum.
pub fn display_ambient(c: [f32; 3]) -> Color {
    Color::LinearRgba(LinearRgba::new(c[0], c[1], c[2], -1.0))
}

/// Set once the clip is in place (`NVF_TONEMAP=tony` keeps Bevy's curve, a test aid);
/// sky.rs then leaves out its inverse of Tony McMapface.
static CLIP_INSTALLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether the main view shows display values clipped.
pub fn display_clip() -> bool {
    CLIP_INSTALLED.load(std::sync::atomic::Ordering::Relaxed)
}

/// Record whether the display-value clip has been installed in `bevy_core_pipeline`.
pub fn set_display_clip(installed: bool) {
    CLIP_INSTALLED.store(installed, std::sync::atomic::Ordering::Relaxed);
}

/// The main view's tonemapper curve, which everything that writes display values into the
/// HDR picture (the sky, the volumetric clouds) maps them for (`nvf_assets` `tone_input.wesl`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToneCurve {
    /// Display values clipped: the value is the input.
    Clipped,
    /// Bevy's Tony McMapface: Physical lighting ([`physical_tony`]) and `NVF_TONEMAP=tony`.
    TonyMcMapface,
    /// Bevy's AgX 3D LUT (visual preset override under linear-light tonemapping) [design, #7524].
    AgX,
    /// Bevy's Blender Filmic 3D LUT (visual preset override under linear-light tonemapping) [design, #7524].
    BlenderFilmic,
}

impl ToneCurve {
    /// The code the shaders take (`tone_input.wesl` `TONE_TONY` / `TONE_CLIPPED` /
    /// `TONE_AGX` / `TONE_BLENDER_FILMIC`).
    pub fn code(self) -> f32 {
        match self {
            ToneCurve::TonyMcMapface => 0.0,
            ToneCurve::Clipped => 1.0,
            ToneCurve::AgX => 2.0,
            ToneCurve::BlenderFilmic => 3.0,
        }
    }

    /// Resolve the curve for `display_clip`, `linear_tonemap`, and a visual preset `curve`
    /// override.
    pub fn from_preset(display_clip: bool, linear_tonemap: bool, curve: crate::tone_presets::PresetCurve) -> Self {
        if display_clip {
            return ToneCurve::Clipped;
        }
        if !linear_tonemap {
            return ToneCurve::TonyMcMapface;
        }
        match curve {
            crate::tone_presets::PresetCurve::Default | crate::tone_presets::PresetCurve::TonyMcMapface => ToneCurve::TonyMcMapface,
            crate::tone_presets::PresetCurve::AgX => ToneCurve::AgX,
            crate::tone_presets::PresetCurve::BlenderFilmic => ToneCurve::BlenderFilmic,
        }
    }
}

/// The main view's mode curve this frame (without visual preset curve overrides).
pub fn tone_curve() -> ToneCurve {
    if display_clip() { ToneCurve::Clipped } else { ToneCurve::TonyMcMapface }
}

/// The main view's active curve this frame, accounting for a visual preset's `curve` override
/// under linear-light tonemapping [design, #7524].
pub fn active_tone_curve(presets: Option<&crate::tone_presets::TonePresets>, in_studio: bool) -> ToneCurve {
    let curve = presets.map_or(crate::tone_presets::PresetCurve::Default, |t| t.effective_for_scene_ref(in_studio).curve);
    ToneCurve::from_preset(display_clip(), linear_tonemap_active(), curve)
}

/// Whether the main world view keeps Bevy's Tony McMapface curve under Physical lighting.
pub fn physical_tony() -> bool {
    nvf_assets::authored::physical_pbr()
}

/// Whether the main view runs a linear-light tonemapper curve (Physical lighting or
/// `NVF_TONEMAP=tony`) rather than the display-value clip.
pub fn linear_tonemap_active() -> bool {
    static FORCE_TONY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    physical_tony() || *FORCE_TONY.get_or_init(|| std::env::var("NVF_TONEMAP").is_ok_and(|v| v.eq_ignore_ascii_case("tony")))
}

/// The run's choices that decide which of the vendored `pbr_functions.wesl` hooks act (#6219).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PbrFunctionsRun {
    pub physical: bool,
    pub sss: bool,
    pub rt_hard: bool,
    pub pairing: bool,
}

/// The shader defs that turn on `run`'s hooks in the vendored `pbr_functions.wesl`.
pub fn pbr_functions_defs(run: PbrFunctionsRun) -> Vec<&'static str> {
    let mut defs = vec![if run.physical { "NVF_LIGHTS_PHYSICAL" } else { "NVF_LIGHTS_DISPLAY" }];
    if run.sss {
        defs.push("NVF_LIGHTS_SSS");
    }
    if run.rt_hard && !run.physical {
        defs.push("NVF_LIGHTS_RT_SHADOWS");
    }
    if run.pairing && run.physical {
        defs.push("NVF_LIGHTS_PAIRING");
    }
    defs
}

/// `shader` with `run`'s hooks turned on ([`pbr_functions_defs`]); any def of its own kept.
pub fn with_pbr_functions_defs(shader: &Shader, run: PbrFunctionsRun) -> Shader {
    let mut out = shader.clone();
    for def in pbr_functions_defs(run) {
        if !out.shader_defs.iter().any(|d| matches!(d, bevy::shader::ShaderDefVal::Bool(name, _) if name == def)) {
            out.shader_defs.push(bevy::shader::ShaderDefVal::Bool(def.into(), true));
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LightMotion {
    Flicker,
    FlickerSlow,
    Pulse,
    PulseSlow,
}

impl LightMotion {
    pub fn of(flags: u32) -> Option<LightMotion> {
        [
            (light_flags::FLICKER, LightMotion::Flicker),
            (1 << 6, LightMotion::FlickerSlow),
            (1 << 7, LightMotion::Pulse),
            (1 << 8, LightMotion::PulseSlow),
        ]
        .into_iter()
        .find(|(f, _)| flags & f != 0)
        .map(|(_, m)| m)
    }

    pub fn factor(self, t: f32, seed: f32) -> f32 {
        match self {
            LightMotion::Flicker => FLICKER_LOW + (1.0 - FLICKER_LOW) * noise(t * 12.0 + seed * 97.0),
            LightMotion::FlickerSlow => FLICKER_LOW + (1.0 - FLICKER_LOW) * noise(t * 3.0 + seed * 97.0),
            LightMotion::Pulse => 0.75 + 0.25 * (std::f32::consts::TAU * (t / 1.5 + seed)).sin(),
            LightMotion::PulseSlow => 0.75 + 0.25 * (std::f32::consts::TAU * (t / 4.0 + seed)).sin(),
        }
    }

    pub fn mean(self) -> f32 {
        match self {
            LightMotion::Flicker | LightMotion::FlickerSlow => (FLICKER_LOW + 1.0) / 2.0,
            LightMotion::Pulse | LightMotion::PulseSlow => 0.75,
        }
    }
}

const FLICKER_LOW: f32 = 0.8;

pub const FLAME_REACH: f32 = 1.5;

fn noise(x: f32) -> f32 {
    let hash = |i: f32| ((i * 12.9898).sin() * 43_758.547).rem_euclid(1.0);
    let i = x.floor();
    let f = x - i;
    let f = f * f * (3.0 - 2.0 * f);
    hash(i) + (hash(i + 1.0) - hash(i)) * f
}

/// On a placed light that flickers or pulses: its motion, full intensity and phase.
#[derive(Component, Debug, Clone, Copy)]
pub struct MovingLight {
    pub motion: LightMotion,
    pub full: f32,
    pub seed: f32,
}

/// Bevy lumens for a light that adds `brightness` × colour × attenuation × N·L on screen.
pub fn lumens(brightness: f32, unit: f32) -> f32 {
    4.0 * PI * PI * brightness * unit
}
