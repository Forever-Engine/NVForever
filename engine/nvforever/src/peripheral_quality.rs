//! Configurable peripheral / columnar FOV quality optimization (`[design]`).
//!
//! Ultrawide (`21:9`, `32:9`) and high-FOV displays spend a large share of GPU shading work on
//! pixels at the far outer edges of the viewport that sit in the player's peripheral vision.
//! This module provides an opt-in, smoothly tapered peripheral quality system (**Off** by
//! default — 100% bit-identical zero-cost vanilla when Off or below the configured minimum
//! aspect ratio) with:
//!
//! - **Presets & Custom tuning**: `Off`, `Subtle`, `Balanced`, `Aggressive`, `Custom`. Picking
//!   a preset populates tuned geometry and per-subsystem scales; editing any tuning control
//!   while on a preset promotes the mode to `Custom` automatically.
//! - **Falloff geometry**: `Columnar` (horizontal `|ndc.x|` only — keeps the full vertical
//!   column from floor to zenith at 100% sharpness while trimming far-left and far-right wings
//!   on `21:9`/`32:9`), `Radial` (elliptical `length(ndc)` from screen centre for high-FOV
//!   `16:9` displays), or `Auto` (`Columnar` at aspect `>= 1.95`, `Radial` below).
//! - **Aspect-ratio gating**: `Always`, `Widescreen (16:9+)`, `Ultrawide (21:9+)` (default),
//!   `Super-Ultrawide (32:9+)`.
//! - **Real GPU consumers**:
//!   1. Volumetric clouds raymarch (`medium_trace.wesl`, `cloud_archetype_march.wesl`,
//!      `volumetric_clouds_march.wesl` via `MediumTraceUniform::peripheral`) — scales march steps
//!      with Beer-Lambert step-length compensation so cloud density and brightness never shift.
//!   2. Volumetric air-light froxel grid (`medium_air_grid.wesl` via `AirGpuUniform::peripheral`)
//!      — scales visibility samples per froxel in outer columns while integrating the exact full
//!      fog slice `[z0, z1]`.
//!   3. Screen-space ambient occlusion, architectural sky visibility, sun contact shadows, and
//!      screen-space global illumination (`ssao.wesl`, `ssgi.wesl`) — scales slices/steps in
//!      outer columns/zones with normalized integrals (`visible / unblocked`, `bounce / unblocked`).
//!   4. Post-processing (`post.wesl`, `imagespace.wesl`) — smoothly fades contrast-adaptive
//!      sharpening (skipping its 4-neighbour loads at outer edges), trims outer bloom Gaussian
//!      blur taps with weight renormalization, and reduces radial-blur taps.
//! - **Debug Zone Visualizer** (`peripheral-quality-overlay`, under `Debug`): draws subtle
//!   colour-coded inner (green), transition (amber), and outer (magenta) bands with contour
//!   lines in `imagespace.wesl` so players can dial in their inner zone and transition width live.

use bevy::prelude::*;
use bevy::render::{Extract, ExtractSchedule, RenderApp};
use nvf_play::settings::{add_choice_list, add_setting, choice_index, choice_of, ChoiceList, Setting, Slider};

/// Aspect ratio at and above which `Auto` shape selects `Columnar` (and `Ultrawide (21:9+)`
/// activates): catches `2:1`, `21:9` (`2.33`–`2.40`), and `32:9` (`3.56`) while leaving `16:9`
/// (`1.78`) and `16:10` (`1.60`) untouched `[design]`.
pub const AUTO_COLUMNAR_ASPECT: f32 = 1.95;

/// Minimum aspect ratio for `Widescreen (16:9+)` (`16:9` ≈ `1.778`, excluding `16:10` = `1.60`) `[design]`.
pub const WIDESCREEN_ASPECT: f32 = 1.70;

/// Minimum aspect ratio for `Super-Ultrawide (32:9+)` (`32:9` ≈ `3.556`, `32:10` = `3.20`) `[design]`.
pub const SUPER_ULTRAWIDE_ASPECT: f32 = 3.00;

/// Bounds for the inner full-quality zone fraction (`35%`..=`85%` in `5%` steps) `[design]`.
pub const INNER_MIN: f32 = 0.35;
pub const INNER_MAX: f32 = 0.85;

/// Bounds for the smooth Hermite transition band width (`5%`..=`45%` in `5%` steps) `[design]`.
pub const FALLOFF_MIN: f32 = 0.05;
pub const FALLOFF_MAX: f32 = 0.45;

/// Minimum peripheral quality scale for raymarched subsystems (`25%`..=`100%` in `5%` steps) `[design]`.
pub const SCALE_MIN: f32 = 0.25;

/// Settings keys.
pub const KEY_MODE: &str = "peripheral-quality";
pub const KEY_SHAPE: &str = "peripheral-shape";
pub const KEY_MIN_ASPECT: &str = "peripheral-min-aspect";
pub const KEY_INNER_ZONE: &str = "peripheral-inner-zone";
pub const KEY_FALLOFF: &str = "peripheral-falloff";
pub const KEY_CLOUDS: &str = "peripheral-clouds";
pub const KEY_VOLUMETRICS: &str = "peripheral-volumetrics";
pub const KEY_AO_GI: &str = "peripheral-ao-gi";
pub const KEY_POST_FX: &str = "peripheral-post-fx";
pub const KEY_OVERLAY: &str = "peripheral-quality-overlay";

/// Overall peripheral quality optimization profile `[design]`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PeripheralQualityMode {
    #[default]
    Off,
    Subtle,
    Balanced,
    Aggressive,
    Custom,
}

impl PeripheralQualityMode {
    pub const ALL: [Self; 5] = [Self::Off, Self::Subtle, Self::Balanced, Self::Aggressive, Self::Custom];

    pub fn name(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Subtle => "Subtle",
            Self::Balanced => "Balanced",
            Self::Aggressive => "Aggressive",
            Self::Custom => "Custom",
        }
    }

    pub fn from_index(i: usize) -> Self {
        Self::ALL[i.min(Self::ALL.len() - 1)]
    }

    pub fn is_preset(self) -> bool {
        matches!(self, Self::Subtle | Self::Balanced | Self::Aggressive)
    }
}

/// Screen-space geometry of the peripheral quality falloff `[design]`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PeripheralShape {
    #[default]
    Auto,
    Columnar,
    Radial,
}

impl PeripheralShape {
    pub const ALL: [Self; 3] = [Self::Auto, Self::Columnar, Self::Radial];

    pub fn name(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Columnar => "Columnar",
            Self::Radial => "Radial",
        }
    }

    pub fn from_index(i: usize) -> Self {
        Self::ALL[i.min(Self::ALL.len() - 1)]
    }
}

/// Minimum viewport aspect ratio required before peripheral optimization activates `[design]`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PeripheralMinAspect {
    Always,
    Widescreen,
    #[default]
    Ultrawide,
    SuperUltrawide,
}

impl PeripheralMinAspect {
    pub const ALL: [Self; 4] = [Self::Always, Self::Widescreen, Self::Ultrawide, Self::SuperUltrawide];

    pub fn name(self) -> &'static str {
        match self {
            Self::Always => "Always",
            Self::Widescreen => "Widescreen (16:9+)",
            Self::Ultrawide => "Ultrawide (21:9+)",
            Self::SuperUltrawide => "Super-Ultrawide (32:9+)",
        }
    }

    pub fn from_index(i: usize) -> Self {
        Self::ALL[i.min(Self::ALL.len() - 1)]
    }

    pub fn threshold(self) -> f32 {
        match self {
            Self::Always => 0.0,
            Self::Widescreen => WIDESCREEN_ASPECT,
            Self::Ultrawide => AUTO_COLUMNAR_ASPECT,
            Self::SuperUltrawide => SUPER_ULTRAWIDE_ASPECT,
        }
    }
}

/// Tuned preset values (geometry + per-subsystem edge scales) `[design]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PeripheralPresetValues {
    pub inner_zone: f32,
    pub falloff: f32,
    pub clouds: f32,
    pub volumetrics: f32,
    pub ao_gi: f32,
    pub post_fx: bool,
}

pub const PRESET_SUBTLE: PeripheralPresetValues = PeripheralPresetValues {
    inner_zone: 0.65,
    falloff: 0.20,
    clouds: 0.70,
    volumetrics: 0.75,
    ao_gi: 0.70,
    post_fx: true,
};

pub const PRESET_BALANCED: PeripheralPresetValues = PeripheralPresetValues {
    inner_zone: 0.55,
    falloff: 0.20,
    clouds: 0.50,
    volumetrics: 0.50,
    ao_gi: 0.50,
    post_fx: true,
};

pub const PRESET_AGGRESSIVE: PeripheralPresetValues = PeripheralPresetValues {
    inner_zone: 0.40,
    falloff: 0.15,
    clouds: 0.30,
    volumetrics: 0.25,
    ao_gi: 0.30,
    post_fx: true,
};

/// Live peripheral quality configuration (main world resource) `[design]`.
///
/// Defaults to `mode = Off` (zero-cost, bit-identical vanilla) with `Balanced` tuning values
/// pre-populated so switching directly to `Custom` starts from sensible ultrawide defaults.
#[derive(Resource, Clone, Copy, Debug, PartialEq)]
pub struct PeripheralQualitySettings {
    pub mode: PeripheralQualityMode,
    pub shape: PeripheralShape,
    pub min_aspect: PeripheralMinAspect,
    pub inner_zone: f32,
    pub falloff: f32,
    pub clouds: f32,
    pub volumetrics: f32,
    pub ao_gi: f32,
    pub post_fx: bool,
    pub overlay: bool,
}

impl Default for PeripheralQualitySettings {
    fn default() -> Self {
        Self {
            mode: PeripheralQualityMode::Off,
            shape: PeripheralShape::Auto,
            min_aspect: PeripheralMinAspect::Ultrawide,
            inner_zone: PRESET_BALANCED.inner_zone,
            falloff: PRESET_BALANCED.falloff,
            clouds: PRESET_BALANCED.clouds,
            volumetrics: PRESET_BALANCED.volumetrics,
            ao_gi: PRESET_BALANCED.ao_gi,
            post_fx: PRESET_BALANCED.post_fx,
            overlay: false,
        }
    }
}

impl PeripheralQualitySettings {
    /// Preset values for `Subtle`, `Balanced`, or `Aggressive`.
    pub fn preset_values(mode: PeripheralQualityMode) -> Option<PeripheralPresetValues> {
        match mode {
            PeripheralQualityMode::Subtle => Some(PRESET_SUBTLE),
            PeripheralQualityMode::Balanced => Some(PRESET_BALANCED),
            PeripheralQualityMode::Aggressive => Some(PRESET_AGGRESSIVE),
            PeripheralQualityMode::Off | PeripheralQualityMode::Custom => None,
        }
    }

    /// Select a mode; preset modes populate their tuned parameters while keeping the player's
    /// chosen screen shape, minimum aspect ratio, and debug overlay preference.
    pub fn apply_mode(&mut self, mode: PeripheralQualityMode) {
        self.mode = mode;
        if let Some(p) = Self::preset_values(mode) {
            self.inner_zone = p.inner_zone;
            self.falloff = p.falloff;
            self.clouds = p.clouds;
            self.volumetrics = p.volumetrics;
            self.ao_gi = p.ao_gi;
            self.post_fx = p.post_fx;
        }
    }

    /// Resolve active geometry `(inner, outer, mode_code)` for viewport aspect ratio `aspect`.
    /// `mode_code` is `1.0` for `Columnar` and `2.0` for `Radial`; returns `None` when `Off` or
    /// below `min_aspect`.
    pub fn active_geometry(&self, aspect: f32) -> Option<(f32, f32, f32)> {
        if self.mode == PeripheralQualityMode::Off || !aspect_active(self.min_aspect, aspect) {
            return None;
        }
        let inner = clamp_finite(self.inner_zone, INNER_MIN, INNER_MAX, PRESET_BALANCED.inner_zone);
        let falloff = clamp_finite(self.falloff, FALLOFF_MIN, FALLOFF_MAX, PRESET_BALANCED.falloff);
        let outer = inner + falloff;
        let code = match effective_shape(self.shape, aspect) {
            PeripheralShape::Radial => 2.0,
            PeripheralShape::Columnar | PeripheralShape::Auto => 1.0,
        };
        Some((inner, outer, code))
    }

    fn pack_scaled(&self, aspect: f32, raw_scale: f32) -> Vec4 {
        let Some((inner, outer, code)) = self.active_geometry(aspect) else {
            return Vec4::ZERO;
        };
        let scale = clamp_finite(raw_scale, SCALE_MIN, 1.0, 1.0);
        if scale >= 0.999 {
            return Vec4::ZERO;
        }
        Vec4::new(inner, outer, scale, code)
    }

    /// GPU uniform for volumetric cloud raymarchers (`medium_trace.wesl`, `cloud_archetype_march.wesl`).
    /// Exact `Vec4::ZERO` when inactive or at 100%.
    pub fn clouds_uniform(&self, aspect: f32) -> Vec4 {
        self.pack_scaled(aspect, self.clouds)
    }

    /// GPU uniform for the volumetric air-light froxel grid (`medium_air_grid.wesl`).
    /// Exact `Vec4::ZERO` when inactive or at 100%.
    pub fn volumetrics_uniform(&self, aspect: f32) -> Vec4 {
        self.pack_scaled(aspect, self.volumetrics)
    }

    /// GPU uniform for GTAO, architectural sky visibility, sun contact shadows, and SSGI
    /// (`ssao.wesl`, `ssgi.wesl`). Exact `Vec4::ZERO` when inactive or at 100%.
    pub fn ao_gi_uniform(&self, aspect: f32) -> Vec4 {
        self.pack_scaled(aspect, self.ao_gi)
    }

    /// GPU uniform for bloom blur tap trimming and CAS sharpening fade (`post.wesl`).
    /// Exact `Vec4::ZERO` when inactive or `post_fx` is off.
    pub fn post_fx_uniform(&self, aspect: f32) -> Vec4 {
        if !self.post_fx {
            return Vec4::ZERO;
        }
        let Some((inner, outer, code)) = self.active_geometry(aspect) else {
            return Vec4::ZERO;
        };
        Vec4::new(inner, outer, 1.0, code)
    }

    /// GPU uniform for `imagespace.wesl`: radial-blur tap reduction (`z`) and debug zone guide (`w`).
    ///
    /// `w` encoding:
    /// - `0.0`: inactive (zero overhead, bit-identical)
    /// - `1.0`: active Columnar, overlay off
    /// - `2.0`: active Radial, overlay off
    /// - `3.0`: active Columnar, overlay on
    /// - `4.0`: active Radial, overlay on
    /// - `5.0`: mode active but viewport narrower than `min_aspect`, overlay on (full-quality wash)
    pub fn imagespace_uniform(&self, aspect: f32) -> Vec4 {
        if self.mode == PeripheralQualityMode::Off {
            return Vec4::ZERO;
        }
        if let Some((inner, outer, code)) = self.active_geometry(aspect) {
            if !self.post_fx && !self.overlay {
                return Vec4::ZERO;
            }
            let post_flag = if self.post_fx { 1.0 } else { 0.0 };
            let mode = if self.overlay { code + 2.0 } else { code };
            Vec4::new(inner, outer, post_flag, mode)
        } else if self.overlay {
            Vec4::new(0.0, 0.0, 0.0, 5.0)
        } else {
            Vec4::ZERO
        }
    }
}

/// Render-world copy of [`PeripheralQualitySettings`], extracted every frame.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq)]
pub struct ExtractedPeripheralQuality(pub PeripheralQualitySettings);

pub struct PeripheralQualityPlugin;

impl Plugin for PeripheralQualityPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<PeripheralQualitySettings>();
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else { return };
        render_app
            .init_resource::<ExtractedPeripheralQuality>()
            .add_systems(ExtractSchedule, extract_peripheral_quality);
    }
}

fn extract_peripheral_quality(
    settings: Extract<Option<Res<PeripheralQualitySettings>>>,
    mut out: ResMut<ExtractedPeripheralQuality>,
) {
    let next = settings.as_deref().copied().unwrap_or_default();
    if out.0 != next {
        out.0 = next;
    }
}

// ---------------------------------------------------------------------------------------
// Pure math helpers (CPU mirrors of the WGSL evaluation)
// ---------------------------------------------------------------------------------------

fn clamp_finite(v: f32, lo: f32, hi: f32, fallback: f32) -> f32 {
    if v.is_finite() { v.clamp(lo, hi) } else { fallback }
}

/// Resolve `Auto` to `Columnar` on ultrawide displays (`>= 1.95`) and `Radial` below.
pub fn effective_shape(shape: PeripheralShape, aspect: f32) -> PeripheralShape {
    match shape {
        PeripheralShape::Auto => {
            if aspect.is_finite() && aspect >= AUTO_COLUMNAR_ASPECT {
                PeripheralShape::Columnar
            } else {
                PeripheralShape::Radial
            }
        }
        other => other,
    }
}

/// Whether `aspect` meets `min_aspect`'s activation threshold.
pub fn aspect_active(min_aspect: PeripheralMinAspect, aspect: f32) -> bool {
    if min_aspect == PeripheralMinAspect::Always {
        return true;
    }
    aspect.is_finite() && aspect >= min_aspect.threshold()
}

/// Cubic Hermite smoothstep matching WGSL `smoothstep(edge0, edge1, x)`.
pub fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0).max(1e-6)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// CPU mirror of the WGSL peripheral factor in `[0.0, 1.0]` for NDC `ndc` in `[-1, 1]^2` and
/// packed uniform `params = (inner, outer, scale, mode_code)`.
///
/// Returns `0.0` when inactive (`mode_code < 0.5`) or inside the inner full-quality zone,
/// rises smoothly across `[inner, outer]`, and reaches `1.0` at and beyond `outer`.
#[cfg_attr(not(test), allow(dead_code))]
pub fn peripheral_factor(ndc: Vec2, params: Vec4) -> f32 {
    if params.w < 0.5 {
        return 0.0;
    }
    let d = if params.w > 1.5 { ndc.length() } else { ndc.x.abs() };
    smoothstep(params.x, params.y, d)
}

/// CPU mirror of the WGSL quality scale in `[params.z, 1.0]` at NDC `ndc`.
#[cfg_attr(not(test), allow(dead_code))]
pub fn peripheral_scale(ndc: Vec2, params: Vec4) -> f32 {
    let pf = peripheral_factor(ndc, params);
    if pf <= 0.0 {
        return 1.0;
    }
    1.0 + (params.z - 1.0) * pf
}

/// CPU mirror of raymarch step scaling with a minimum floor (used by clouds, volumetrics, AO, GI).
#[cfg_attr(not(test), allow(dead_code))]
pub fn scaled_steps(base_steps: u32, min_steps: u32, ndc: Vec2, params: Vec4) -> u32 {
    let scale = peripheral_scale(ndc, params);
    if scale >= 0.999 {
        return base_steps;
    }
    ((base_steps as f32 * scale.clamp(SCALE_MIN, 1.0)).round() as u32).clamp(min_steps.min(base_steps), base_steps)
}

/// Step length for a span marched in `steps` intervals: widening `dt = span / steps` keeps
/// homogeneous Beer-Lambert optical depth `sum(sigma * dt) = sigma * span` invariant.
#[cfg_attr(not(test), allow(dead_code))]
pub fn compensated_step_length(span: f32, steps: u32) -> f32 {
    span / steps.max(1) as f32
}

// ---------------------------------------------------------------------------------------
// Settings registration (Graphics > Peripheral Quality & Debug)
// ---------------------------------------------------------------------------------------

const GROUP_GRAPHICS: &str = "Graphics";
const GROUP_DEBUG: &str = "Debug";

fn inner_to_part(inner: f32) -> f32 {
    let p = (clamp_finite(inner, INNER_MIN, INNER_MAX, PRESET_BALANCED.inner_zone) - INNER_MIN) / (INNER_MAX - INNER_MIN);
    ((p * 10.0).round() / 10.0).clamp(0.0, 1.0)
}

fn inner_from_part(part: f32) -> f32 {
    let step = (part.clamp(0.0, 1.0) * 10.0).round();
    INNER_MIN + step * 0.05
}

fn falloff_to_part(falloff: f32) -> f32 {
    let p = (clamp_finite(falloff, FALLOFF_MIN, FALLOFF_MAX, PRESET_BALANCED.falloff) - FALLOFF_MIN) / (FALLOFF_MAX - FALLOFF_MIN);
    ((p * 8.0).round() / 8.0).clamp(0.0, 1.0)
}

fn falloff_from_part(part: f32) -> f32 {
    let step = (part.clamp(0.0, 1.0) * 8.0).round();
    FALLOFF_MIN + step * 0.05
}

fn scale_step(part: f32) -> f32 {
    let step = ((part.clamp(SCALE_MIN, 1.0) - SCALE_MIN) / 0.05).round();
    (SCALE_MIN + step * 0.05).clamp(SCALE_MIN, 1.0)
}

fn read_settings(w: &World) -> PeripheralQualitySettings {
    w.get_resource::<PeripheralQualitySettings>().copied().unwrap_or_default()
}

fn edit_settings(w: &mut World, f: impl FnOnce(&mut PeripheralQualitySettings)) {
    if let Some(mut s) = w.get_resource_mut::<PeripheralQualitySettings>() {
        f(&mut s);
    } else {
        let mut s = PeripheralQualitySettings::default();
        f(&mut s);
        w.insert_resource(s);
    }
}

fn promote_custom_if_changed(s: &mut PeripheralQualitySettings, changed: bool) {
    if changed && s.mode.is_preset() {
        s.mode = PeripheralQualityMode::Custom;
    }
}

fn mode_names() -> Vec<String> {
    PeripheralQualityMode::ALL.iter().map(|m| m.name().to_string()).collect()
}

fn shape_names() -> Vec<String> {
    PeripheralShape::ALL.iter().map(|s| s.name().to_string()).collect()
}

fn min_aspect_names() -> Vec<String> {
    PeripheralMinAspect::ALL.iter().map(|a| a.name().to_string()).collect()
}

fn take_mode(w: &mut World, text: &str) -> bool {
    let names = mode_names();
    match choice_of(text, &names, |v| choice_index(v, PeripheralQualityMode::ALL.len())) {
        Some(i) => {
            edit_settings(w, |s| s.apply_mode(PeripheralQualityMode::from_index(i)));
            true
        }
        None => false,
    }
}

fn take_shape(w: &mut World, text: &str) -> bool {
    let names = shape_names();
    match choice_of(text, &names, |v| choice_index(v, PeripheralShape::ALL.len())) {
        Some(i) => {
            edit_settings(w, |s| s.shape = PeripheralShape::from_index(i));
            true
        }
        None => false,
    }
}

fn take_min_aspect(w: &mut World, text: &str) -> bool {
    let names = min_aspect_names();
    match choice_of(text, &names, |v| choice_index(v, PeripheralMinAspect::ALL.len())) {
        Some(i) => {
            edit_settings(w, |s| s.min_aspect = PeripheralMinAspect::from_index(i));
            true
        }
        None => false,
    }
}

/// Register the `Graphics › Peripheral Quality` settings rows (called by `platform_rows::register_graphics_rows`).
pub(crate) fn register_graphics(app: &mut App) {
    app.init_resource::<PeripheralQualitySettings>();
    add_choice_list(
        app,
        Setting {
            key: KEY_MODE,
            group: GROUP_GRAPHICS,
            label: "Peripheral quality",
            note: "Reduces outer-edge shading cost on wide screens while keeping the centre at full quality. Off changes nothing; presets tune the rows below. Not in the original.",
            switches: "",
            get: |_| false,
            set: |_, _| {},
            slider: None,
        },
        ChoiceList {
            names: |_| mode_names(),
            chosen: |w| read_settings(w).mode.name().to_string(),
            pick: take_mode,
            save: |w| read_settings(w).mode.name().to_string(),
            load: take_mode,
            ask_keep: false,
        },
    );
    add_choice_list(
        app,
        Setting {
            key: KEY_SHAPE,
            group: GROUP_GRAPHICS,
            label: "Peripheral falloff shape",
            note: "Auto uses vertical columns on 21:9+ displays and radial falloff on narrower screens. Columnar trims only the left and right edges; Radial trims all edges.",
            switches: "",
            get: |_| false,
            set: |_, _| {},
            slider: None,
        },
        ChoiceList {
            names: |_| shape_names(),
            chosen: |w| read_settings(w).shape.name().to_string(),
            pick: take_shape,
            save: |w| read_settings(w).shape.name().to_string(),
            load: take_shape,
            ask_keep: false,
        },
    );
    add_choice_list(
        app,
        Setting {
            key: KEY_MIN_ASPECT,
            group: GROUP_GRAPHICS,
            label: "Minimum aspect ratio",
            note: "Only activates peripheral optimizations when the viewport is at least this wide. Ultrawide (21:9+) auto-arms on 21:9 and 32:9 monitors without touching 16:9.",
            switches: "",
            get: |_| false,
            set: |_, _| {},
            slider: None,
        },
        ChoiceList {
            names: |_| min_aspect_names(),
            chosen: |w| read_settings(w).min_aspect.name().to_string(),
            pick: take_min_aspect,
            save: |w| read_settings(w).min_aspect.name().to_string(),
            load: take_min_aspect,
            ask_keep: false,
        },
    );
    add_setting(
        app,
        Setting::slider(
            KEY_INNER_ZONE,
            GROUP_GRAPHICS,
            "Inner full-quality zone",
            "Share of screen width or radius kept at 100% full quality around the centre before peripheral scaling begins (35% to 85%).",
            Slider {
                get: |w| inner_to_part(read_settings(w).inner_zone),
                set: |w, v| {
                    let next = inner_from_part(v);
                    edit_settings(w, |s| {
                        let changed = (s.inner_zone - next).abs() > 1e-4;
                        s.inner_zone = next;
                        promote_custom_if_changed(s, changed);
                    });
                },
                min: 0.0,
                step: 0.1,
                shown: Some(|v| format!("{:.0}%", inner_from_part(v) * 100.0)),
            },
        ),
    );
    add_setting(
        app,
        Setting::slider(
            KEY_FALLOFF,
            GROUP_GRAPHICS,
            "Peripheral transition width",
            "Width of the smooth blend from full quality to peripheral quality (5% to 45%). Wider bands hide transitions across clouds and lighting.",
            Slider {
                get: |w| falloff_to_part(read_settings(w).falloff),
                set: |w, v| {
                    let next = falloff_from_part(v);
                    edit_settings(w, |s| {
                        let changed = (s.falloff - next).abs() > 1e-4;
                        s.falloff = next;
                        promote_custom_if_changed(s, changed);
                    });
                },
                min: 0.0,
                step: 0.125,
                shown: Some(|v| format!("{:.0}%", falloff_from_part(v) * 100.0)),
            },
        ),
    );
    add_setting(
        app,
        Setting::slider(
            KEY_CLOUDS,
            GROUP_GRAPHICS,
            "Peripheral cloud march",
            "Volumetric cloud raymarch step share at the outer screen edges (25% to 100%). Step length compensates so cloud density and brightness stay matched.",
            Slider {
                get: |w| scale_step(read_settings(w).clouds),
                set: |w, v| {
                    let next = scale_step(v);
                    edit_settings(w, |s| {
                        let changed = (s.clouds - next).abs() > 1e-4;
                        s.clouds = next;
                        promote_custom_if_changed(s, changed);
                    });
                },
                min: SCALE_MIN,
                step: 0.05,
                shown: None,
            },
        ),
    );
    add_setting(
        app,
        Setting::slider(
            KEY_VOLUMETRICS,
            GROUP_GRAPHICS,
            "Peripheral volumetric light",
            "Volumetric air-light visibility sample share in outer froxel columns (25% to 100%). Fog integration keeps brightness matched across columns.",
            Slider {
                get: |w| scale_step(read_settings(w).volumetrics),
                set: |w, v| {
                    let next = scale_step(v);
                    edit_settings(w, |s| {
                        let changed = (s.volumetrics - next).abs() > 1e-4;
                        s.volumetrics = next;
                        promote_custom_if_changed(s, changed);
                    });
                },
                min: SCALE_MIN,
                step: 0.05,
                shown: None,
            },
        ),
    );
    add_setting(
        app,
        Setting::slider(
            KEY_AO_GI,
            GROUP_GRAPHICS,
            "Peripheral AO and bounce",
            "Ambient occlusion, sun contact shadow and screen-space bounce sample share at outer edges (25% to 100%). Preserves centre detail while cutting edge cost.",
            Slider {
                get: |w| scale_step(read_settings(w).ao_gi),
                set: |w, v| {
                    let next = scale_step(v);
                    edit_settings(w, |s| {
                        let changed = (s.ao_gi - next).abs() > 1e-4;
                        s.ao_gi = next;
                        promote_custom_if_changed(s, changed);
                    });
                },
                min: SCALE_MIN,
                step: 0.05,
                shown: None,
            },
        ),
    );
    add_setting(
        app,
        Setting {
            key: KEY_POST_FX,
            group: GROUP_GRAPHICS,
            label: "Peripheral post-processing",
            note: "On: relaxes contrast-adaptive sharpening, outer bloom blur taps and radial blur taps in peripheral edges. Off: runs post-processing uniformly across the screen.",
            switches: "",
            get: |w| read_settings(w).post_fx,
            set: |w, on| {
                edit_settings(w, |s| {
                    let changed = s.post_fx != on;
                    s.post_fx = on;
                    promote_custom_if_changed(s, changed);
                });
            },
            slider: None,
        },
    );
}

/// Register the `Debug` tab's peripheral quality zone visualizer row.
pub(crate) fn register_debug(app: &mut App) {
    app.init_resource::<PeripheralQualitySettings>();
    add_setting(
        app,
        Setting {
            key: KEY_OVERLAY,
            group: GROUP_DEBUG,
            label: "Peripheral quality zone guide",
            note: "On: tints full-quality (green), transition (amber) and peripheral (magenta) screen zones with boundary lines to tune ultrawide falloff live.",
            switches: "",
            get: |w| read_settings(w).overlay,
            set: |w, on| edit_settings(w, |s| s.overlay = on),
            slider: None,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_mode_produces_exact_zero_uniforms_everywhere() {
        let mut s = PeripheralQualitySettings::default();
        assert_eq!(s.mode, PeripheralQualityMode::Off);
        // Even with overlay toggled on, Off leaves every uniform at exact zero.
        s.overlay = true;
        for aspect in [4.0 / 3.0, 16.0 / 9.0, 21.0 / 9.0, 32.0 / 9.0] {
            assert_eq!(s.clouds_uniform(aspect), Vec4::ZERO);
            assert_eq!(s.volumetrics_uniform(aspect), Vec4::ZERO);
            assert_eq!(s.ao_gi_uniform(aspect), Vec4::ZERO);
            assert_eq!(s.post_fx_uniform(aspect), Vec4::ZERO);
            assert_eq!(s.imagespace_uniform(aspect), Vec4::ZERO);
        }
    }

    #[test]
    fn columnar_falloff_is_vertically_invariant_and_smooth_monotonic() {
        let mut s = PeripheralQualitySettings::default();
        s.apply_mode(PeripheralQualityMode::Balanced);
        s.shape = PeripheralShape::Columnar;
        s.min_aspect = PeripheralMinAspect::Always;
        let u = s.clouds_uniform(21.0 / 9.0);
        assert_eq!(u, Vec4::new(0.55, 0.75, 0.50, 1.0));

        // Inside inner zone (|x| <= 0.55): exact 0.0 at every vertical y.
        for x in [-0.55_f32, -0.25, 0.0, 0.25, 0.55] {
            for y in [-1.0_f32, -0.5, 0.0, 0.5, 1.0] {
                assert_eq!(peripheral_factor(Vec2::new(x, y), u), 0.0, "x={x} y={y}");
                assert_eq!(peripheral_scale(Vec2::new(x, y), u), 1.0, "x={x} y={y}");
            }
        }
        // Strictly monotonic across transition band [0.55, 0.75] and vertically invariant.
        let mut prev = 0.0_f32;
        for i in 1..=20 {
            let x = 0.55 + 0.20 * (i as f32 / 20.0);
            let f_top = peripheral_factor(Vec2::new(x, 0.95), u);
            let f_mid = peripheral_factor(Vec2::new(x, 0.0), u);
            let f_bot = peripheral_factor(Vec2::new(x, -0.95), u);
            assert!((f_top - f_mid).abs() < 1e-6 && (f_bot - f_mid).abs() < 1e-6, "vertical invariance at x={x}");
            assert!(f_mid >= prev, "monotonic at x={x}: {prev} -> {f_mid}");
            prev = f_mid;
        }
        assert!((prev - 1.0).abs() < 1e-6);
        // At outer columns (|x| >= 0.75): exact 1.0 factor and exact target scale 0.50.
        for x in [-1.0_f32, -0.85, -0.75, 0.75, 0.85, 1.0] {
            assert_eq!(peripheral_factor(Vec2::new(x, 0.0), u), 1.0);
            assert!((peripheral_scale(Vec2::new(x, 0.0), u) - 0.50).abs() < 1e-6);
        }
    }

    #[test]
    fn radial_falloff_is_isotropic_and_reaches_outer_corners() {
        let mut s = PeripheralQualitySettings::default();
        s.apply_mode(PeripheralQualityMode::Balanced);
        s.shape = PeripheralShape::Radial;
        s.min_aspect = PeripheralMinAspect::Always;
        let u = s.ao_gi_uniform(16.0 / 9.0);
        assert_eq!(u, Vec4::new(0.55, 0.75, 0.50, 2.0));

        // Center and inner ellipse stay at 100% quality.
        assert_eq!(peripheral_factor(Vec2::ZERO, u), 0.0);
        assert_eq!(peripheral_factor(Vec2::new(0.0, 0.55), u), 0.0);
        assert_eq!(peripheral_factor(Vec2::new(0.55, 0.0), u), 0.0);
        // Equal radius in X and Y yields identical factor.
        let fx = peripheral_factor(Vec2::new(0.65, 0.0), u);
        let fy = peripheral_factor(Vec2::new(0.0, -0.65), u);
        assert!((fx - fy).abs() < 1e-6 && (fx - 0.5).abs() < 1e-5);
        // Corners (r = sqrt(2)) saturate cleanly at 1.0.
        assert_eq!(peripheral_factor(Vec2::new(1.0, 1.0), u), 1.0);
        assert!((peripheral_scale(Vec2::new(-1.0, 1.0), u) - 0.50).abs() < 1e-6);
    }

    #[test]
    fn auto_shape_and_min_aspect_gating_work_across_monitor_aspects() {
        assert_eq!(effective_shape(PeripheralShape::Auto, 16.0 / 9.0), PeripheralShape::Radial);
        assert_eq!(effective_shape(PeripheralShape::Auto, 16.0 / 10.0), PeripheralShape::Radial);
        assert_eq!(effective_shape(PeripheralShape::Auto, 21.0 / 9.0), PeripheralShape::Columnar);
        assert_eq!(effective_shape(PeripheralShape::Auto, 32.0 / 9.0), PeripheralShape::Columnar);
        assert_eq!(effective_shape(PeripheralShape::Columnar, 16.0 / 9.0), PeripheralShape::Columnar);
        assert_eq!(effective_shape(PeripheralShape::Radial, 32.0 / 9.0), PeripheralShape::Radial);

        // Always arms everywhere.
        for a in [4.0 / 3.0, 16.0 / 10.0, 16.0 / 9.0, 21.0 / 9.0, 32.0 / 9.0] {
            assert!(aspect_active(PeripheralMinAspect::Always, a));
        }
        // Widescreen (16:9+): off on 16:10, on for 16:9+.
        assert!(!aspect_active(PeripheralMinAspect::Widescreen, 16.0 / 10.0));
        assert!(aspect_active(PeripheralMinAspect::Widescreen, 16.0 / 9.0));
        assert!(aspect_active(PeripheralMinAspect::Widescreen, 21.0 / 9.0));
        // Ultrawide (21:9+): off on 16:9, on for 21:9 and 32:9.
        assert!(!aspect_active(PeripheralMinAspect::Ultrawide, 16.0 / 9.0));
        assert!(aspect_active(PeripheralMinAspect::Ultrawide, 2560.0 / 1080.0));
        assert!(aspect_active(PeripheralMinAspect::Ultrawide, 3440.0 / 1440.0));
        assert!(aspect_active(PeripheralMinAspect::Ultrawide, 5120.0 / 1440.0));
        // Super-Ultrawide (32:9+): off on 21:9, on for 32:9.
        assert!(!aspect_active(PeripheralMinAspect::SuperUltrawide, 3440.0 / 1440.0));
        assert!(aspect_active(PeripheralMinAspect::SuperUltrawide, 5120.0 / 1440.0));
        // Non-finite aspect never activates gated modes.
        assert!(!aspect_active(PeripheralMinAspect::Ultrawide, f32::NAN));
    }

    #[test]
    fn presets_set_distinct_values_and_preserve_screen_preferences() {
        let mut s = PeripheralQualitySettings {
            shape: PeripheralShape::Columnar,
            min_aspect: PeripheralMinAspect::Always,
            overlay: true,
            ..Default::default()
        };

        s.apply_mode(PeripheralQualityMode::Subtle);
        assert_eq!(s.inner_zone, PRESET_SUBTLE.inner_zone);
        assert_eq!(s.clouds, PRESET_SUBTLE.clouds);
        assert_eq!(s.shape, PeripheralShape::Columnar);
        assert_eq!(s.min_aspect, PeripheralMinAspect::Always);
        assert!(s.overlay);

        s.apply_mode(PeripheralQualityMode::Aggressive);
        assert!(s.inner_zone < PRESET_BALANCED.inner_zone && PRESET_BALANCED.inner_zone < PRESET_SUBTLE.inner_zone);
        assert!(s.clouds < PRESET_BALANCED.clouds && PRESET_BALANCED.clouds < PRESET_SUBTLE.clouds);
        assert!(s.volumetrics < PRESET_BALANCED.volumetrics && PRESET_BALANCED.volumetrics < PRESET_SUBTLE.volumetrics);
        assert!(s.ao_gi < PRESET_BALANCED.ao_gi && PRESET_BALANCED.ao_gi < PRESET_SUBTLE.ao_gi);
    }

    #[test]
    fn step_scaling_and_beer_lambert_optical_depth_compensation() {
        let mut s = PeripheralQualitySettings::default();
        s.apply_mode(PeripheralQualityMode::Balanced);
        s.shape = PeripheralShape::Columnar;
        s.min_aspect = PeripheralMinAspect::Always;
        let u = s.clouds_uniform(21.0 / 9.0);

        let base_steps = 80_u32;
        let center_steps = scaled_steps(base_steps, 16, Vec2::new(0.0, 0.0), u);
        let mid_steps = scaled_steps(base_steps, 16, Vec2::new(0.65, 0.0), u);
        let edge_steps = scaled_steps(base_steps, 16, Vec2::new(0.95, 0.0), u);
        assert_eq!(center_steps, 80);
        assert_eq!(mid_steps, 60);
        assert_eq!(edge_steps, 40);

        // Homogeneous cloud slab optical depth tau = sum(sigma * dt) is identical across zones.
        let span = 24_000.0_f32;
        let sigma = 0.00025_f32;
        let tau_center = center_steps as f32 * sigma * compensated_step_length(span, center_steps);
        let tau_edge = edge_steps as f32 * sigma * compensated_step_length(span, edge_steps);
        assert!(((-tau_center).exp() - (-tau_edge).exp()).abs() < 1e-6);
    }

    #[test]
    fn imagespace_uniform_encodes_overlay_and_aspect_gating_cleanly() {
        let mut s = PeripheralQualitySettings::default();
        s.apply_mode(PeripheralQualityMode::Balanced);
        s.min_aspect = PeripheralMinAspect::Ultrawide;

        // 16:9 with overlay off -> exact zero.
        assert_eq!(s.imagespace_uniform(16.0 / 9.0), Vec4::ZERO);
        // 16:9 with overlay on -> mode 5.0 (aspect-gated full-quality indicator).
        s.overlay = true;
        assert_eq!(s.imagespace_uniform(16.0 / 9.0), Vec4::new(0.0, 0.0, 0.0, 5.0));
        // 21:9 with Auto shape + overlay on -> Columnar (1 + 2 = 3.0).
        assert_eq!(s.imagespace_uniform(21.0 / 9.0), Vec4::new(0.55, 0.75, 1.0, 3.0));
        // 21:9 with Radial + overlay on + post_fx off -> Radial (2 + 2 = 4.0), post_flag 0.0.
        s.shape = PeripheralShape::Radial;
        s.post_fx = false;
        assert_eq!(s.imagespace_uniform(21.0 / 9.0), Vec4::new(0.55, 0.75, 0.0, 4.0));
        // Turn overlay back off while post_fx is off -> exact zero.
        s.overlay = false;
        assert_eq!(s.imagespace_uniform(21.0 / 9.0), Vec4::ZERO);
    }

    #[test]
    fn registered_rows_respect_note_budget_slider_counts_and_custom_promotion() {
        let mut app = App::new();
        register_graphics(&mut app);
        register_debug(&mut app);
        let settings = app.world().resource::<nvf_play::settings::Settings>();
        for s in settings.list() {
            assert_eq!(nvf_play::settings::note_over_budget(s.note), None, "{}: {}", s.key, s.note);
            assert!(!nvf_play::settings::few_step_slider(s), "{}: slider has <= 7 steps", s.key);
        }
        // Selecting Balanced then setting the exact Balanced inner_zone value keeps Balanced.
        let world = app.world_mut();
        assert!(take_mode(world, "Balanced"));
        assert_eq!(read_settings(world).mode, PeripheralQualityMode::Balanced);
        let idx_inner = world.resource::<nvf_play::settings::Settings>().index(KEY_INNER_ZONE).unwrap();
        let row_inner = world.resource::<nvf_play::settings::Settings>().list()[idx_inner];
        row_inner.put(world, 0.40);
        assert_eq!(read_settings(world).mode, PeripheralQualityMode::Balanced, "unchanged value keeps preset");
        // Changing inner_zone to 65% (0.60) promotes Balanced -> Custom.
        row_inner.put(world, 0.60);
        assert_eq!(read_settings(world).mode, PeripheralQualityMode::Custom);
        assert!((read_settings(world).inner_zone - 0.65).abs() < 1e-6);
        // Switching to Off keeps Off even if a sub-row is restored.
        assert!(take_mode(world, "Off"));
        row_inner.put(world, 0.40);
        assert_eq!(read_settings(world).mode, PeripheralQualityMode::Off);
    }
}
