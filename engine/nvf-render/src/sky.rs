//! Sky, sun, ambient light and fog from the worldspace's climate and weather at a time of
//! day (fnv_world::sky; hypotheses listed there, in docs/spec-notes/world.md §6 and in
//! docs/design/layer3.md).
//!
//! The sky is the game's own sky meshes around the camera [observed: `meshes\sky\`]:
//! - `atmosphere.nif`, a dome coloured by the weather's horizon, sky-lower and sky-upper
//!   colours, weighted by its vertex colours' red, green and blue, mixed as display (sRGB)
//!   values (`dome_color`) [observed 2026-11-16 against the original's dome at five
//!   elevations, docs/spec-notes/world.md §6 "Dome weights"].
//! - `clouds.nif`, four cloud shapes whose vertex alpha fades them towards the horizon.
//!   The weather's cloud layers 0-3 (WTHR DNAM, CNAM, ANAM, BNAM textures and PNAM
//!   colours) go on the four shapes in file order [hypothesis: layer 0 is the top dome,
//!   which the night weather fills with a starfield; layer 3 the low dome, which the
//!   clear day weather fills with `NVCloudlight.dds`].
//! - The sun: the climate's sun texture and glare texture spread over angular squares
//!   around the sun, coloured by the weather's "sun" colour and drawn into the dome (the
//!   disc, behind the clouds) and the clouds (the glare) by sky.wesl [hypothesis, fitted].
//! - The climate's night-sky model (CLMT MODL, `Sky\Stars.nif`, additive at
//!   `STAR_STRENGTH`, weighted by the star texture's alpha where its shader flags set
//!   Alpha_Texture),
//!   coloured by the weather's "stars" colour and faded in as the sun sinks from 0° to
//!   −12° (sunset to full dark) [hypothesis: the stars colour is white by day, so the
//!   weather alone does not hide them].
//! - A moon disc opposite the sun (where the night light comes from), textured
//!   `sky\masser_<phase>.dds` by the climate's phase length and the days passed, faded in
//!   as the sun goes from +5° to −6° [hypothesis].
//!
//! Every sky part uses `SkyMaterial` (sky.wesl): its colour is a display value, mapped
//! through the inverse of the camera's tonemapper so the image-space grade sees the
//! weather's colours as the game's grade does, scaled by the image space's "LUM Ramp No
//! Tex" (`SkyLight`, `SkyState::sky_scale`) [hypothesis, fitted to two worldspaces].
//!
//! Without those meshes the sky falls back to a sphere. The sun lights the world as a
//! directional light (colour "sunlight"), optionally with cascaded shadow maps. Ambient
//! light uses "ambient", fog "fog" with the weather's day/night distances; an unset range
//! (far not beyond near) takes the other one, and a weather with neither has no fog
//! [hypothesis, world.md §6].

use crate::world::{game_to_bevy, WorldData};
use bevy::mesh::MeshVertexBufferLayoutRef;
use bevy::pbr::{ExtendedMaterial, MaterialExtension, MaterialExtensionKey, MaterialExtensionPipeline};
use bevy::prelude::*;
use bevy::render::render_resource::{AsBindGroup, RenderPipelineDescriptor, ShaderType, SpecializedMeshPipelineError};
use bevy::render::storage::ShaderBuffer;
use bevy::shader::ShaderRef;
use fnv_world::imagespace::{adapter, cinematic_at, image_space, weather_adapters, Adapter, Cinematic};
use fnv_world::sky::{
    climate, default_weather, eligible, global_value, moon_phase, roll, roll_due, smoothstep, sun_direction, weather, Climate, ColorType,
    RegionWeather, Weather, WeatherChoice, MOON_PHASES,
};
use std::collections::HashMap;
use std::f32::consts::PI;

#[path = "sky_ini.rs"]
pub mod ini;
pub use ini::{CloudUpgradeConfig, MoonlightConfig, CLOUD_UPGRADE_INI_PATH, MOONLIGHT_INI_PATH};

/// Dome radius in Bevy units (inside the camera's far plane).
pub const DOME_RADIUS: f32 = 350_000.0;
/// Radius of the game's sky meshes [observed: atmosphere.nif and clouds.nif span about
/// ±500 units horizontally].
pub const NIF_SKY_RADIUS: f32 = 500.0;
/// The atmosphere dome is flat: about 500 units across but only 250 high [observed], so
/// sky objects stay within half the dome radius to remain in front of it overhead.
pub const SKY_INNER: f32 = 0.5 * DOME_RADIUS;
/// Depth beyond this distance from the camera (game units) is the sky dome's (it is opaque
/// and in the depth prepass); nothing of the world is drawn this far (sun shafts,
/// `shafts.rs`).
pub const SKY_DEPTH_FROM: f32 = 0.9 * SKY_INNER;
/// Distance of the sun and moon discs and the sun's size [hypothesis: about 4 degrees
/// across].
pub const SUN_DISTANCE: f32 = 0.8 * SKY_INNER;
pub const SUN_SIZE: f32 = 0.07 * SUN_DISTANCE;
/// Angular size (full width, degrees) over which the sun texture is spread around the
/// sun and the factor on its colour, and the same for the glare texture [hypothesis,
/// fitted to the sun and its glow in screenshots of the original game,
/// docs/spec-notes/world.md §6 "Sun and glare"].
pub const SUN_SIZE_DEG: f32 = 20.0;
pub const SUN_STRENGTH: f32 = 1.8;
pub const GLARE_SIZE_DEG: f32 = 130.0;
pub const GLARE_STRENGTH: f32 = 0.12;
// Angular footprints of the same climate textures in clear daytime volume skies [design].
const FAIR_SUN_SIZE_DEG: f32 = 11.0;
const FAIR_GLARE_SIZE_DEG: f32 = 100.0;
const FAIR_GLARE_GAIN: f32 = 0.75;
// The sun there [design; judged by eye from stills and a play test, 2026-11-24]: the sun texture's
// halo widens to the plain sky's size as the sun sinks between these elevations (degrees), its
// bright middle, 16 of 512 texels across, is drawn as a disc this wide (degrees; the texture's
// own is 0.34 at 11), and the rest of the texture is dimmed by this factor so the disc shows
// against it.
const FAIR_SUN_LOW_FROM: f32 = 32.0;
const FAIR_SUN_LOW_TO: f32 = 14.0;
const FAIR_DISC_DEG: f32 = 1.5;
const FAIR_HALO: f32 = 0.6;

/// The sun over the fair volume sky [design]: the constants above, or what the debug aid
/// `NVF_PLAY_DEBUG_FAIR_SUN` says instead (pictures only): `size=<deg>,glare=<deg>,gain=<x>` for
/// the high sun and, where `from` is above `to`, `lowsize=`, `lowglare=`, `lowgain=` for a sun at
/// or below `to` degrees of elevation, eased in from `from` degrees; `disc=<deg>` (0: the
/// texture's own) and `halo=<x>`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FairSun {
    pub high: [f32; 3],
    pub low: [f32; 3],
    pub from: f32,
    pub to: f32,
    /// The bright middle's width in degrees, 0 for the texture's own; and the factor on the
    /// sun texture outside it.
    pub disc: f32,
    pub halo: f32,
}

/// Radius of the bright middle of the game's sun texture, in uv: it ends 8 texels from the
/// centre of 512 [observed, 2026-11-24: `textures\sky\sun.dds` of the Steam game's `Fallout -
/// Textures2.bsa`, extracted with `fnvtool bsa extract` and decoded, the mean of alpha over rings of one
/// texel around the centre: 255 to 4 texels, 135 at 8, 109 at 12, falling to 0 at 252].
const SUN_MIDDLE_UV: f32 = 8.0 / 512.0;

impl FairSun {
    pub const DEFAULT: FairSun = {
        let v = [FAIR_SUN_SIZE_DEG, FAIR_GLARE_SIZE_DEG, FAIR_GLARE_GAIN];
        FairSun { high: v, low: [SUN_SIZE_DEG, v[1], v[2]], from: FAIR_SUN_LOW_FROM, to: FAIR_SUN_LOW_TO, disc: FAIR_DISC_DEG, halo: FAIR_HALO }
    };

    /// The aid's value; a key it does not name, or one that is no finite number, keeps its
    /// default (the low glare the high one's value).
    #[cfg(any(test, debug_assertions, feature = "dev-aids"))]
    pub fn parse(text: &str) -> FairSun {
        let mut f = Self::DEFAULT;
        let mut low = [None; 3];
        for part in text.split(',') {
            let Some((k, v)) = part.split_once('=') else { continue };
            let Some(v) = v.trim().parse::<f32>().ok().filter(|v| v.is_finite() && *v >= 0.0) else { continue };
            match k.trim() {
                "size" => f.high[0] = v.clamp(1.0, 90.0),
                "glare" => f.high[1] = v.clamp(1.0, 160.0),
                "gain" => f.high[2] = v.min(8.0),
                "lowsize" => low[0] = Some(v.clamp(1.0, 90.0)),
                "lowglare" => low[1] = Some(v.clamp(1.0, 160.0)),
                "lowgain" => low[2] = Some(v.min(8.0)),
                "from" => f.from = v,
                "to" => f.to = v,
                "disc" => f.disc = v.min(20.0),
                "halo" => f.halo = v.min(8.0),
                _ => {}
            }
        }
        let default = [f.low[0], f.high[1], f.high[2]];
        f.low = std::array::from_fn(|i| low[i].unwrap_or(default[i]));
        f
    }

    /// [`FairSun::DEFAULT`], which a build without the developer aids (dev_aids.rs) always has.
    #[cfg(not(any(test, debug_assertions, feature = "dev-aids")))]
    #[inline]
    pub const fn get() -> FairSun {
        Self::DEFAULT
    }

    /// The aid, read once; its absence is [`FairSun::DEFAULT`].
    #[cfg(any(test, debug_assertions, feature = "dev-aids"))]
    pub fn get() -> FairSun {
        static AID: std::sync::OnceLock<FairSun> = std::sync::OnceLock::new();
        *AID.get_or_init(|| {
            let Some(text) = crate::dev_aids::var("NVF_PLAY_DEBUG_FAIR_SUN") else { return Self::DEFAULT };
            let f = Self::parse(&text);
            info!("sky: fair sun aid: {f:?}");
            f
        })
    }

    /// [`SkyLight::disc`] for a sun texture spread over `size` degrees, the disc drawn at
    /// `weight` (0..=1).
    pub fn disc_light(&self, size: f32, weight: f32) -> Vec4 {
        if self.disc <= 0.0 || weight <= 0.0 {
            return Vec4::ZERO;
        }
        // The texture lies on a plane facing the sun (sky.wesl `sun_texel`), hence the tangents.
        let half_tan = |deg: f32| (deg / 2.0).to_radians().tan();
        let k = 1.0 + (half_tan(self.disc) / (2.0 * SUN_MIDDLE_UV * half_tan(size)) - 1.0) * weight;
        Vec4::new(k.clamp(1.001, 0.2 / SUN_MIDDLE_UV), SUN_MIDDLE_UV, 1.0 + (self.halo - 1.0) * weight, 0.0)
    }

    /// Size and glare size (degrees) and glare gain at a sun elevation (degrees).
    pub fn at(&self, elevation: f32) -> [f32; 3] {
        let low = if self.from > self.to { 1.0 - smoothstep(self.to, self.from, elevation) } else { 0.0 };
        std::array::from_fn(|i| self.high[i] + (self.low[i] - self.high[i]) * low)
    }
}
/// Moon quad size at SUN_DISTANCE; the disc fills about 30% of the masser textures
/// [observed], so this draws it about 3.6 degrees across [tuned by eye].
pub const MOON_SIZE: f32 = 2.4 * SUN_SIZE;
/// Sun elevations (degrees) over which the stars and the moon fade in [hypothesis].
pub const STARS_FADE: (f32, f32) = (0.0, -12.0);
pub const MOON_FADE: (f32, f32) = (5.0, -6.0);
/// The moon disc is hidden while its direction's height (Bevy y) is below this
/// (`update_night_sky`; night_sky.rs follows the same rule).
pub const MOON_HIDDEN_Y: f32 = -0.1;
/// The weather's (or the interior's) direct and ambient light in display values, as the
/// display-value lighting gives them to the `Sun` light and `GlobalAmbientLight`: published by
/// [`update_sky`] where it writes those lights, under both lighting modes
/// ([`SkyState::display_lights`]). Under display lighting each field is bit for bit the
/// light's own; under Physical lighting the sun light takes a linear colour and the physical
/// gain, these do not. The light in the air's sunlit share is taken of them
/// (medium_air_light.rs `light_share`; medium_air.rs module doc, "What scaled_share's caller
/// passes"), because the air's constants were fitted to the display values [design].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplayLights {
    /// The direct light's colour (its RGB display values: `lights::display_color`).
    pub sun_color: Color,
    /// The direct light's illuminance as display lighting sets it (lux, [`sun_illuminance`]
    /// without the physical gain).
    pub sun_illuminance: f32,
    /// The ambient colour (display values, the lightning flash added: `lights::display_ambient`).
    pub ambient_color: Color,
    /// The ambient brightness (`light_unit()` times the ambient share).
    pub ambient_brightness: f32,
}

impl Default for DisplayLights {
    /// No light yet (before [`update_sky`] first ran): black, 0.
    fn default() -> Self {
        Self { sun_color: Color::BLACK, sun_illuminance: 0.0, ambient_color: Color::BLACK, ambient_brightness: 0.0 }
    }
}

/// The volumetric clouds' daylight under Physical lighting ([`SkyState::physical_cloud_light`]):
/// linear RGB, in the physical dome's units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CloudDaylight {
    pub sun: [f32; 3],
    pub upper: [f32; 3],
    pub horizon: [f32; 3],
    /// The sky light the ground under the clouds takes (their light from below): the dome's
    /// mean of overhead and horizon, in place of the weather's Ambient.
    pub ground: [f32; 3],
}

/// How far south of the east-west line the sun's path runs, in radians (9°) [hypothesis,
/// fitted to the original game's sun positions; fnv_world::sky::sun_direction].
pub const SUN_SOUTH: f32 = 9.0 * PI / 180.0;
/// Elevation (radians) below which the directional light fades out towards the horizon.
pub const HORIZON_FADE: f32 = 0.1;
/// Game hours per real second at the default TimeScale of 30 [documented: GECK wiki
/// TimeScale]: a transition-time override, given in real seconds
/// (SetWeatherTransitionTimeOverride), fades over that many game hours. A weather's own
/// transition is in game hours already (`Weather::transition_hours`).
const GAME_HOURS_PER_SECOND: f32 = 30.0 / 3600.0;
/// The default TimeScale, game seconds per real second [documented: GECK wiki TimeScale]:
/// [`SkyState::time_scale_now`] without a game's own.
pub const DEFAULT_TIME_SCALE: f32 = 30.0;
/// Real seconds a faded weather change takes on top of the weather's own
/// (`Weather::transition_hours`, which follows game time) while the archetype clouds are drawn
/// ([`Look::stretched`]; the drawn fade alone, the game's keeps the record's): a change whose
/// record asks for L seconds at the TimeScale in force (1.2 to 30 at the default 30) takes
/// L + 90 s on screen, 91 to 120 s at TimeScale 30, and
/// at TimeScale 5 (some mods) 180 s + 90 s for a Trans Delta of 255, not twelve minutes [design,
/// #5492: decided from stills of a fair-to-rain fade, 13 Dec 2026; the whole sky (colours, fog,
/// light, wind, flat layers, precipitation thresholds) and the clouds change together, so the
/// light does not dim before the clouds have gathered; the 90 s are real seconds, decided
/// 13 Dec 2026]. With the volume not drawn (Volumetric clouds off, the default) a fade keeps the
/// original's length; a script's `SetWeatherTransitionTimeOverride` is taken as given either
/// way ([`fade_length_hours`]).
pub const VOLUME_FADE_EXTRA_SECS: f32 = 90.0;
/// A step of the game clock of at least this many game hours (3 game minutes, 6 real seconds
/// at TimeScale 30, in one frame: a wait, a sleep, a fast travel) is time skipped, not watched:
/// it moves a fade at the weather's own rate, without the [`VOLUME_FADE_EXTRA_SECS`], as it did
/// before (the threshold the clouds take a time jump at, cloud_archetypes.rs
/// `GAME_TIME_JUMP_HOURS`) [design, #5492].
pub const FADE_SKIP_HOURS: f32 = 0.05;

/// The least step of the game clock that counts as time skipped at TimeScale `time_scale`:
/// [`FADE_SKIP_HOURS`] up to the default TimeScale, and above it as many game hours as 6 real
/// seconds are (0.2 at TimeScale 120), so a hitch of a second and a half at a fast TimeScale is
/// watched time, not a wait that would move a stretched fade at the record's rate (a fifth of a
/// quarter-hour fade in one frame). Never less: below the default the half-minute steps of play
/// (1/120 game hours) must stay under it [design, #5492].
pub fn fade_skip_hours(time_scale: f32) -> f32 {
    if time_scale.is_finite() && time_scale > DEFAULT_TIME_SCALE { FADE_SKIP_HOURS * time_scale / DEFAULT_TIME_SCALE } else { FADE_SKIP_HOURS }
}

/// The game hours a fade to `w` takes at TimeScale `time_scale` (game seconds per real second):
/// a script's transition time `override_secs` (SetWeatherTransitionTimeOverride, real seconds
/// at TimeScale 30) as it asked, since a mod chose that time; otherwise the weather's own, with
/// [`VOLUME_FADE_EXTRA_SECS`] turned into game hours at `time_scale` added when `stretched` (the
/// archetype clouds are drawn, [`fade_cadence`]) [design, #5492]. A TimeScale that is not a positive number adds
/// nothing (game time then does not move the fade at all).
pub fn fade_length_hours(w: &Weather, override_secs: Option<f32>, stretched: bool, time_scale: f32) -> f32 {
    match override_secs {
        Some(secs) => secs * GAME_HOURS_PER_SECOND,
        None if stretched => {
            let scale = if time_scale.is_finite() && time_scale > 0.0 { time_scale } else { 0.0 };
            w.transition_hours() + VOLUME_FADE_EXTRA_SECS * scale / 3600.0
        }
        None => w.transition_hours(),
    }
}

/// The log's words for the real time a fade of `length` game hours takes at `time_scale` (game
/// seconds per real second): its seconds, or with the game's clock stopped (TimeScale 0, which
/// the game allows) that it waits for the clock, not an infinite or not-a-number count of seconds
/// (`fade_length_hours` holds the length itself finite there) [design, #5492].
fn fade_length_words(length: f32, time_scale: f32) -> String {
    if time_scale.is_finite() && time_scale > 0.0 {
        format!("{:.1} s at TimeScale {time_scale:.0}", length * 3600.0 / time_scale)
    } else {
        "waiting while the game's clock is stopped (TimeScale not above 0)".to_string()
    }
}

/// Transparent sky parts are drawn before everything else. Bevy sorts transparent meshes
/// by view-space z plus depth bias, ascending, and that value grows towards the camera
/// [documented: bevy_core_pipeline 0.19 Transparent3d], so a large negative bias draws the
/// sky (centred on the camera) first; blended world meshes write no depth and would
/// otherwise be painted over. Within the sky, lower biases are drawn first. Sort only: the
/// pipeline's depth bias, which `StandardMaterial` sets from the same number, is taken out
/// again (`SkyDisplay::specialize`, #8371).
pub const SKY_SORT_BIAS: f32 = -1.0e6;
/// The cloud shapes' size against the atmosphere dome's. The dome is opaque and writes
/// depth, and the clouds pass the depth test in front of it by their place alone: they have
/// no depth bias (`SkyDisplay::specialize`). `clouds.nif`'s low shape (100 to 320 units from
/// the centre) and its horizon shapes (411 to 445) are well inside the dome (250 to 490); its
/// first shape, `CloudDome`, is 0 to 6 % *outside* the dome (461 to 446 units at 10 degrees
/// up, 300 to 284 at 50, 250 to 250 at the top) [observed: `fnvtool nif decode`], so at its
/// own size it would be behind it. At 0.75 every cloud shape is under 0.8 of the dome's
/// distance. The sky is centred on the camera, so the size changes nothing else on the sky.
///
/// The figure was chosen while [`SKY_SORT_BIAS`] was also the pipeline's depth bias: with
/// reversed depth that moved a part 6 to 14 % farther off where its triangles' corners are
/// about equally deep (10^6 steps of a 2^-23 mantissa), and `CloudDome` was not drawn at 0.97
/// or 0.9 either, so the urban weathers' clouds (NVUrbanClear, NVTheStripWeather: cloud layer
/// 0, `NV_WastelandUpperSky2.dds`) were missing [observed 2026-11-16/17 against the original
/// in Freeside]. The step's size comes from the largest depth in the triangle [documented:
/// Vulkan specification, Depth Bias], so no size was enough for the triangles that reach from
/// overhead, almost beside the camera's plane, to far in front of it: they went behind the
/// dome at a high field of view (#8371) [hypothesis: from the models and the bias rule].
pub const CLOUD_INSET: f32 = 0.75;

/// Whether a transparent item's sort key (view distance plus depth bias, as Bevy sorts
/// them) is one of the sky's blended or additive parts ([`SKY_SORT_BIAS`]: the cloud
/// layers, the night's starfield layer, the stars, the moon): above half again the bias and
/// up to the terrain layers' band (`nif_material::sorts_first`), which leaves room for
/// every view distance in the world (the stars sit at the world's origin, the moon
/// [`SUN_DISTANCE`] out). FSR draws these into its reactive reference (fsr.rs).
pub fn sorts_with_sky(sort_key: f32) -> bool {
    sort_key > SKY_SORT_BIAS * 1.5 && sort_key <= nvf_assets::nif_material::SORT_FIRST_BIAS * 1.5
}
/// How far the sun's shadows reach when they are switched on in a run started without
/// them (game units): the default of `--shadow-distance`. With the default cascades
/// [engineering choice, 2026-10-12, owner's playtest "shadow rendering seriously affects
/// performance"]: every cascade is a pass over its casters, and at Goodsprings by day the
/// earlier 16,000 in 4 cascades took the frame from about 7.6 ms without sun shadows to
/// 19.7 ms; 8,000 in 3 takes it to about 14.4 ms (docs/design/graphics-enhanced.md §2).
/// The original casts no sun shadows from the world, so shadows ending nearer are no
/// further from its look.
pub const DEFAULT_SHADOW_DISTANCE: f32 = 8_000.0;
/// How the sun's shadow cascades are laid out ([`shadow_cascade_layout`]): the Sun shadows
/// mode picks Quality or Performance (shadow_rate.rs `set_performance`); the test aid
/// `--graphics-cycle cascades=<n>` asks for a count spaced as before #2843.
///
/// The default, Quality's (see [`DEFAULT_SHADOW_DISTANCE`]): 4 cascades, laid out by [`shadow_cascade_layout`] [engineering choice: the contributor's proposal in
/// #2843, for the maintainer to decide; 3 from 2026-10-12 until then]. The 4 cascades of
/// before 2026-10-12 reached 16,000 units, and every cascade was drawn every frame (8,000 in
/// 4 then took 15.0-16.8 ms against 13.7-15.2 for 3: graphics-enhanced.md §5.3); now the
/// reach stays 8,000, the casters are culled to each cascade's slice
/// ([`sun_casters_over_slice`]) and the cascades are staggered (shadow_rate.rs
/// `STAGGERED_SCHEDULE`: two drawn in a frame while they are staggered, all four in the
/// frame after a change of bounds, map size or texture; 2 of 4 on average against
/// 1.75 of 3). [observed 2026-11-16: Goodsprings' start view at 09:00 standing still,
/// 2560 × 1440, RTX 5070 Ti, ambient occlusion, longer shadows (reach 12,000), light glow,
/// 16x anisotropic filtering, sun shafts, `--no-actors`; sun shadows off 2.81-2.85 ms a
/// frame] with 2048² maps, 3 cascades with far bounds 667, 2,828, 12,000 (texels 0.77,
/// 3.2, 13.8 units) 3.15-3.16 ms; 4 with 700, 2,000, 5,000, 12,000 (texels 0.80, 2.3, 5.7,
/// 13.8) 3.22 ms. With 4096² maps 4 with 1,500, 3,500, 7,000, 12,000 and a blend band of
/// 0.4 (texels 0.86, 2.0, 4.0, 6.9) 3.43-3.48 ms (docs/design/frame-rate-audit.md §12).
/// Without Longer shadows the 4096² layout is 1,500, 2,400, 4,800, 8,000, derived by
/// [`SHADOW_CAPS_QUALITY_WIDE`]'s rule; its cost was not measured.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum CascadeLayout {
    /// Quality's 4 cascades (the default), their bounds following the shadow maps' size.
    #[default]
    Quality,
    /// Performance's 3 cascades (shadow_rate.rs, the Sun shadows row's middle choice).
    Performance,
    /// This many cascades in Bevy's geometric spacing from a first bound of a twelfth of
    /// the distance, as every count had it before #2843 (`--graphics-cycle cascades=<n>`,
    /// so that measurements of then still compare; 1 is the moon's single cascade).
    Spaced(usize),
}

impl CascadeLayout {
    /// The number of cascades.
    pub const fn count(self) -> usize {
        match self {
            CascadeLayout::Quality => SHADOW_SHARES_QUALITY.len() + 1,
            CascadeLayout::Performance => SHADOW_SHARES_PERFORMANCE.len() + 1,
            CascadeLayout::Spaced(n) => if n == 0 { 1 } else { n },
        }
    }
}

/// Shares of the weather's and the interior's light colours (display values) in the
/// display-value lighting sum (lights.rs `DISPLAY_HELPERS`; world.md §8 "Light on
/// surfaces in display values") [fitted to the original's frames: the lab's 15 L3 frames,
/// the effects audit's night frames and Dead Money's lantern]. Outdoors: the weather's
/// ambient colour, its sunlight by day (before the Sunlight Dimmer's scale) and its
/// night "sunlight" as moonlight. Interiors: XCLL's ambient and directional colours as
/// stored.
pub const AMBIENT_SHARE: f32 = 0.9;
pub const SUN_SHARE: f32 = 0.75;
pub const MOON_SHARE: f32 = 0.5;
pub const INTERIOR_AMBIENT_SHARE: f32 = 1.0;
pub const INTERIOR_DIRECTIONAL_SHARE: f32 = 1.0;
const PHYSICAL_SUN_GAIN: f32 = 6.8;
const PHYSICAL_MOON_GAIN: f32 = 1.2;
const PHYSICAL_INTERIOR_DIR_GAIN: f32 = 0.85;

/// The gain Physical lighting puts on the directional light's illuminance over the
/// display-value sum's (which has none): indoors `PHYSICAL_INTERIOR_DIR_GAIN`, outdoors
/// `PHYSICAL_SUN_GAIN` by day and `PHYSICAL_MOON_GAIN` by night. The one source of the gain
/// for [`aim_sun`] and the interior light (`update_sky`), and for reflection_sky.rs, which
/// divides it out again since its cube takes the light in display values (#5133).
pub fn physical_directional_gain(interior: bool, sun_up: bool) -> f32 {
    match (interior, sun_up) {
        (true, _) => PHYSICAL_INTERIOR_DIR_GAIN,
        (false, true) => PHYSICAL_SUN_GAIN,
        (false, false) => PHYSICAL_MOON_GAIN,
    }
}

/// Earth atmosphere constants (Hillaire EGSR 2020, km) shared with `atmo_luts.rs`.
const ATMO_RE: f32 = crate::atmo_luts::ATMO_RE;
const ATMO_RA: f32 = crate::atmo_luts::ATMO_RA;
const ATMO_H0: f32 = crate::atmo_luts::ATMO_H0;

/// Mojave aerosol Mie scattering coefficient (`/km`) modulated by weather clearness `[0, 1]`.
pub fn physical_mie_coeff(clearness: f32) -> f32 {
    crate::atmo_luts::mie_scattering(clearness)
}

/// Spherical Rayleigh + Mie + Chappuis ozone transmittance from radial altitude `r` (km) toward sun cosine `mu_s`.
pub fn physical_sun_transmittance(r: f32, mu_s: f32, beta_m_ext: f32) -> Vec3 {
    let mut earth_vis = 1.0f32;
    if mu_s < 0.0 {
        let min_r = r * (1.0 - mu_s * mu_s).max(0.0).sqrt();
        earth_vis = smoothstep(ATMO_RE - 6.0, ATMO_RE + 1.0, min_r);
        if earth_vis <= 1e-4 {
            return Vec3::ZERO;
        }
    }
    let t_max = crate::atmo_luts::ray_sphere_exit(r, mu_s, ATMO_RA);
    let steps = 16usize;
    let dt = t_max / steps as f32;
    let (mut od_r, mut od_m, mut od_o) = (0.0f32, 0.0f32, 0.0f32);
    for j in 0..steps {
        let mid_t = (j as f32 + 0.5) * dt;
        let h = ((r * r + mid_t * mid_t + 2.0 * r * mid_t * mu_s).max(0.0).sqrt() - ATMO_RE).max(0.0);
        let (rho_r, rho_m, rho_o) = crate::atmo_luts::medium_densities(h);
        od_r += rho_r * dt;
        od_m += rho_m * dt;
        od_o += rho_o * dt;
    }
    let tau = crate::atmo_luts::BETA_R * od_r + Vec3::splat(beta_m_ext * od_m) + crate::atmo_luts::BETA_O * od_o;
    Vec3::new((-tau.x).exp(), (-tau.y).exp(), (-tau.z).exp()) * earth_vis
}

/// 16-step Hillaire 2020 multi-scattering spherical sky radiance matching `sky.wesl` `eval_physical_sky`.
pub fn eval_physical_sky(dir: Vec3, sun_dir: Vec3, clearness: f32) -> Vec3 {
    crate::atmo_luts::eval_physical_sky(dir, sun_dir, clearness)
}

/// Developer aid (#8403; docs/design/graphics-enhanced.md, "The glow's timing at dawn and
/// dusk"), read once:
/// - `NVF_PLAY_DEBUG_SKY_STEPS=old`: the Physical sky's dawn and dusk terms that #8403 changed
///   are as before #8403 again, every CPU term bit for bit (the dawn hold on the clock, the
///   twilight gate's lower edge, the archetype clouds' turn to the moon, its fade and the
///   graze, and the horizon colour's night clause), so one executable shows before and after;
/// - `NVF_PLAY_DEBUG_SKY_STEPS=rise=<y>`: the #8403 terms with the dawn hold's rise
///   ([`DAWN_GLOW_RISE_Y`]) set to `<y>` for the run (a sun elevation sine from
///   [`DAWN_GLOW_RISE_RANGE`]), for comparison stills without a rebuild.
///
/// Unset, and in every build without the developer aids ([`crate::dev_aids`]), the #8403
/// terms with the shipped rise. Anything else warns and keeps the defaults.
pub const SKY_STEPS_AID: &str = "NVF_PLAY_DEBUG_SKY_STEPS";

/// The rises the developer aid's `rise=<y>` accepts ([`SKY_STEPS_AID`]).
pub const DAWN_GLOW_RISE_RANGE: std::ops::RangeInclusive<f32> = 0.005..=0.3;

/// Which of the two sets of dawn and dusk terms the Physical sky takes ([`SKY_STEPS_AID`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkySteps {
    /// The terms as #8403 left them: the default.
    Smooth,
    /// The terms as they were before #8403 (the developer aid's `old`).
    Old,
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    /// A test's own choice of the aid ([`SkySteps::scoped`], [`SkyStepsAid::scoped`]), on its
    /// thread alone.
    static TEST_SKY_STEPS: std::cell::Cell<Option<SkyStepsAid>> = const { std::cell::Cell::new(None) };
}

/// What the developer aid [`SKY_STEPS_AID`] asked for: the set of terms and the dawn rise.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SkyStepsAid {
    pub steps: SkySteps,
    pub rise: f32,
}

impl SkyStepsAid {
    /// The defaults: the #8403 terms with the shipped rise.
    pub const DEFAULT: Self = Self { steps: SkySteps::Smooth, rise: DAWN_GLOW_RISE_Y };

    /// The aid's text, strictly: `old` (any case, spaces round it trimmed), or `rise=` and a
    /// number within [`DAWN_GLOW_RISE_RANGE`] (nothing else after it); `Err` with the reason
    /// for anything else. Unset or empty is the default.
    pub fn parse(text: Option<&str>) -> Result<Self, String> {
        let Some(t) = text.map(str::trim).filter(|t| !t.is_empty()) else { return Ok(Self::DEFAULT) };
        if t.eq_ignore_ascii_case("old") {
            return Ok(Self { steps: SkySteps::Old, ..Self::DEFAULT });
        }
        let Some(number) = t.strip_prefix("rise=") else {
            return Err("only \"old\" and \"rise=<y>\" are known".to_string());
        };
        match number.parse::<f32>() {
            Ok(rise) if rise.is_finite() && DAWN_GLOW_RISE_RANGE.contains(&rise) => Ok(Self { rise, ..Self::DEFAULT }),
            Ok(_) => Err(format!("the rise is outside {DAWN_GLOW_RISE_RANGE:?}")),
            Err(e) => Err(format!("the rise is not a number ({e})")),
        }
    }

    /// The run's aid, read once from [`SKY_STEPS_AID`]. In tests the test's own
    /// ([`SkyStepsAid::scoped`], [`SkySteps::scoped`]) or the defaults, whatever the environment
    /// says.
    pub fn get() -> Self {
        #[cfg(any(test, feature = "test-support"))]
        {
            TEST_SKY_STEPS.with(std::cell::Cell::get).unwrap_or(Self::DEFAULT)
        }
        #[cfg(not(any(test, feature = "test-support")))]
        {
            static AID: std::sync::OnceLock<SkyStepsAid> = std::sync::OnceLock::new();
            *AID.get_or_init(|| {
                let text = crate::dev_aids::var(SKY_STEPS_AID);
                match Self::parse(text.as_deref()) {
                    Ok(aid) => {
                        if aid.steps == SkySteps::Old {
                            info!("{SKY_STEPS_AID}=old: the Physical sky's dawn and dusk terms as before #8403");
                        } else if aid.rise != DAWN_GLOW_RISE_Y {
                            info!("{SKY_STEPS_AID}: the dawn glow rises over a sun height of {} (shipped {DAWN_GLOW_RISE_Y})", aid.rise);
                        }
                        aid
                    }
                    Err(why) => {
                        warn!("{SKY_STEPS_AID}={:?}: {why}; the defaults are used", text.unwrap_or_default());
                        Self::DEFAULT
                    }
                }
            })
        }
    }
}

impl SkyStepsAid {
    /// `f` run with `aid` as this thread's aid.
    #[cfg(any(test, feature = "test-support"))]
    pub fn scoped<R>(aid: Self, f: impl FnOnce() -> R) -> R {
        let before = TEST_SKY_STEPS.with(|c| c.replace(Some(aid)));
        let out = f();
        TEST_SKY_STEPS.with(|c| c.set(before));
        out
    }
}

impl SkySteps {
    /// The set this run takes ([`SkyStepsAid::get`]).
    pub fn get() -> Self {
        SkyStepsAid::get().steps
    }

    /// `f` run with `steps` as this thread's set, the rest of the aid at its defaults (tests
    /// compare both sets in one test).
    #[cfg(any(test, feature = "test-support"))]
    pub fn scoped<R>(steps: Self, f: impl FnOnce() -> R) -> R {
        SkyStepsAid::scoped(SkyStepsAid { steps, ..SkyStepsAid::DEFAULT }, f)
    }
}

/// Game hours after the climate's sunrise begin over which the dawn glow came in before #8403
/// ([`dawn_glow_share`] with [`SkySteps::Old`]): a few minutes, so it did not switch on in one
/// sky step [design]. Kept for the developer aid [`SKY_STEPS_AID`] only.
pub const DAWN_GLOW_RAMP_HOURS: f32 = 0.05;

/// The sun's height (the Bevy y of the unit direction toward it) over which the morning glow
/// comes in after the climate's sunrise begins ([`dawn_hold`], a smoothstep from the sun's
/// height at sunrise begin, 0 there): about 3.4°, 06:00 to 06:16 in the Mojave [design,
/// #8403]. With the gate's own fall (atmo_luts.rs `TWILIGHT_GATE`) the glow then peaks at 0.647
/// of its full near 06:12:45 and moves at most 0.040 of it per half game minute.
///
/// The trade-off [design, #8403]: the sunrise glow is weaker than before #8403 in exchange for no
/// step. The clock hold before #8403 gave the full glow from 06:03 to about 06:06; over 05:30-07:00
/// the glow's time integral (gate times hold) falls from 0.257 to 0.152 gate-hours, 41 % less (the
/// curves' arithmetic in the Mojave sampled every 1/1200 h, as the test `sky_steps_table_8403`
/// prints them; the largest change per half game minute from samples half a minute apart). Smaller
/// rises keep more of it at the cost of a steeper rise (0.03: peak 0.938, 0.215 gate-hours, 0.092 a
/// step; 0.04: 0.851, 0.193, 0.067; 0.05: 0.749, 0.172, 0.051; the clock hold before #8403: 1.0,
/// 0.257, 0.167); the developer aid's `rise=<y>` ([`SKY_STEPS_AID`]) sets another for a run. For
/// timing, the original's red overtakes its blue only between 06:10 and 06:30 [observed in the
/// original, #8279, observer job o45x3_dawn_horizon_5857].
pub const DAWN_GLOW_RISE_Y: f32 = 0.06;

/// The sun's height (the Bevy y of the unit direction toward it) on the climate's own path at
/// `hour` ([`fnv_world::sky::sun_direction`], as [`SkyState::sun_dir`] gives it without a code
/// mod's override).
pub fn climate_sun_y(c: &fnv_world::sky::Climate, hour: f32) -> f32 {
    (game_to_bevy().rotation * Vec3::from_array(sun_direction(c, hour, SUN_SOUTH))).normalize_or(Vec3::Y).y
}

/// Whether `hour` lies in the half of the climate's sun path in which the sun climbs: from its
/// lowest point in the night to its highest at midday ([`fnv_world::sky::sun_direction`]'s
/// angle from 3π/2 round through 0 to π/2). The morning half: the dawn hold
/// ([`dawn_glow_share`]), the glow's sunrise colours and the gate's dawn edge
/// (`SkyState::twilight_colours`) belong to it, the rest to the evening [design, #8403]. At
/// both ends the sun stands 81° from the horizon for every climate (the path's tilt is 9°), so
/// the glow's gate is 0 there with either edge and the switch shows nothing for the climate's
/// own sun, whatever the climate's hours (until #8403 the switch was at 00:00 and 12:00,
/// inside the gate for a climate whose sunrise is near noon). Known limit: a code mod that
/// sets the sun's direction moves the gate's sun but not the halves, so a sun pinned between
/// heights -0.15 and -0.11 sees the gate step at the turning points (13:00 and 01:00 in the
/// Mojave), where it was 0 before #8403; such a sun stepped at 00:00 and 12:00 before #8403
/// already (the hold).
pub fn sun_climbing(c: &fnv_world::sky::Climate, hour: f32) -> bool {
    let (rise, set) = (c.sunrise.0, c.sunset.1);
    let day = (set - rise).clamp(1e-3, 24.0 - 1e-3);
    let t = (hour - rise).rem_euclid(24.0);
    t < 0.5 * day || t >= day + 0.5 * (24.0 - day)
}

/// The share of the physical sky's twilight glow shown at `hour` (`SkyState::twilight_colours`)
/// with the developer aid's set ([`SkySteps::get`]): [`dawn_hold`] with the run's rise, or with
/// `old` the share before #8403 (0 until the climate's sunrise begins, then rising on the clock
/// over [`DAWN_GLOW_RAMP_HOURS`]; 1 from noon).
pub fn dawn_glow_share(c: &fnv_world::sky::Climate, hour: f32) -> f32 {
    let aid = SkyStepsAid::get();
    match aid.steps {
        SkySteps::Smooth => dawn_hold(c, hour, aid.rise),
        SkySteps::Old => {
            let h = hour.rem_euclid(24.0);
            if h >= 12.0 || !h.is_finite() {
                return 1.0;
            }
            let begin = c.sunrise.0;
            if h < begin {
                return 0.0;
            }
            ((h - begin) / DAWN_GLOW_RAMP_HOURS).clamp(0.0, 1.0)
        }
    }
}

/// The dawn hold of the twilight glow at `hour` under climate `c`, the sun rising over the
/// height `rise` ([`DAWN_GLOW_RISE_Y`]): in the morning half of the sun's path
/// ([`sun_climbing`]) 0 until the climate's sunrise begins, then a smoothstep of the sun's
/// height on the climate's own path ([`climate_sun_y`]) from its height at sunrise begin up to
/// `rise`; 1 in the evening half, so the evening glow after sunset end is kept.
///
/// Continuous everywhere the glow can show: at sunrise begin it is 0 (the smoothstep starts
/// at the sun's height there, 0 in exact arithmetic for every climate and in f32 0 or within a
/// few 1e-8 of it after the turn into Bevy's axes); at the top of the sun's path, where the
/// evening half begins, the sun is 81° up, far above `rise`, so it is already 1; and where the
/// morning half begins, at the bottom of the path, it drops from 1 to 0 with the gate 0 there.
/// The sun's height is the climate's, not [`SkyState::sun_dir`]'s: a code mod that sets the
/// sun's direction does not move the hold (it would hold the glow at 0 all morning with the
/// sun pinned under the horizon).
///
/// Why a hold [documented: FalloutNV.esm CLMT NVDefaultClimate TNAM, sunrise begin 36 = 06:00;
/// observed: observer job o35_uw_dawn, world.md §6 "Night key beyond sunrise and sunset":
/// the original's sky 45° up over Lake Mead is (5, 6, 11) at night, (9, 10, 17) at 05:32 and
/// (66, 60, 77) at 06:02, while at dusk it is still (59, 51, 59) at 20:06, after sunset end].
/// The glow's gate (atmo_luts.rs `TWILIGHT_GATE`) opens with the sun well under the horizon,
/// and at 05:53 it drew a bright sunrise band along the whole horizon while the climate still
/// says night (#5857). Whether the original shows any glow in the minutes just before 06:00
/// is an observer check (docs/handoff/observer-checks/5857-dawn-horizon-before-sunrise.md)
/// [hypothesis: none].
///
/// Why on the sun's height and not the clock (#8403): the clock ramp put the whole glow in
/// over 06:00-06:03 while its gate was already fully open, a sixth of it per half game minute,
/// with the slope switching on and off at once; a developer build's time-lapse measured the
/// dawn sky's step starting at exactly 06:00 [observed, docs/design/graphics-enhanced.md].
pub fn dawn_hold(c: &fnv_world::sky::Climate, hour: f32, rise: f32) -> f32 {
    if !hour.is_finite() || !sun_climbing(c, hour) {
        return 1.0;
    }
    let begin = c.sunrise.0;
    let day = (c.sunset.1 - begin).clamp(1e-3, 24.0 - 1e-3);
    if (hour - begin).rem_euclid(24.0) >= day {
        // The climbing part of the night: before sunrise begins.
        return 0.0;
    }
    let at_begin = climate_sun_y(c, begin);
    let from = if at_begin.is_finite() { at_begin.clamp(0.0, rise * 0.5) } else { 0.0 };
    smoothstep(from, rise, climate_sun_y(c, hour))
}

/// How much of the night's floor ([`SkyState::physical_horizon_color`] kept at least the
/// weather's Fog colour) applies with the sun at height `sun_y`: none above
/// [`HORIZON_NIGHT_FLOOR_Y`]`[0]`, all below `[1]`, a smoothstep between, so the horizon colour
/// is continuous in value and slope where the floor comes and goes [design, #8403].
pub fn horizon_night_floor(sun_y: f32) -> f32 {
    let [from, to] = HORIZON_NIGHT_FLOOR_Y;
    smoothstep(from, to, sun_y)
}

/// The sun heights over which the horizon colour's night floor comes in ([`horizon_night_floor`]):
/// from -0.03 (none) to -0.08 (all), about 05:44-05:54 at dawn and 20:06-20:16 at dusk in the
/// Mojave, around the switch at -0.05 before #8403 (05:50, 20:10), which put the floor in or out in
/// one sky step [design, #8403].
pub const HORIZON_NIGHT_FLOOR_Y: [f32; 2] = [-0.03, -0.08];

/// The physical sky's twilight glow in the weather's colours (`atmo_luts::twilight_glow`,
/// sky.wesl `twilight_glow`), added to [`eval_physical_sky`].
pub fn twilight_glow(dir: Vec3, sun_dir: Vec3, clearness: f32, colours: crate::atmo_luts::TwilightColours) -> Vec3 {
    crate::atmo_luts::twilight_glow(dir, sun_dir, clearness, colours)
}

/// Light level that makes a colour of 1.0 light a white surface to 1.0 on screen: the
/// inverse of the camera's exposure (Bevy's default, EV100 9.7). The game's lighting is
/// treated as texture × (ambient + sunlight · N·L) in display units [hypothesis], so the
/// sun gets π times this (Lambert's 1/π) and ambient light this.
pub fn light_unit() -> f32 {
    1.0 / bevy::camera::Exposure::default().exposure()
}

/// Material of every sky part: unlit, with the colour mapped through the inverse of the
/// camera's tonemapper so the display value reaches the image-space grade (sky.wesl).
pub type SkyMaterial = ExtendedMaterial<StandardMaterial, SkyDisplay>;

/// Shared storage buffer carrying the live per-frame sun direction (`xyz`, `w = 1` active)
/// for every sky part (`SkyDisplay::smooth_sun`). Updated in place via `ShaderBuffer`
/// (`queue.write_buffer`) so the visible sun disc, glare, and moon glow glide every frame
/// without mutating `Assets<SkyMaterial>` or recreating GPU bind groups (#897, #6175).
#[derive(Resource, Clone)]
pub struct SmoothSkySun(pub Handle<ShaderBuffer>);

/// Pack a Bevy-space sun direction into the `smooth_sun` `vec4<f32>` (`w = 1` when valid).
pub fn smooth_sun_value(dir: Vec3) -> [f32; 4] {
    let d = dir.normalize_or_zero();
    if d == Vec3::ZERO { [0.0; 4] } else { [d.x, d.y, d.z, 1.0] }
}

#[derive(Asset, AsBindGroup, Reflect, Debug, Clone, Default)]
pub struct SkyDisplay {
    #[uniform(100)]
    pub light: SkyLight,
    /// The climate's sun texture (drawn on the dome only, so clouds pass in front).
    #[texture(101)]
    #[sampler(102)]
    pub sun_texture: Option<Handle<Image>>,
    /// The climate's sun glare texture (dome and clouds). No sampler of its own: sky.wesl reads
    /// it with the sun texture's (102), so the material keeps within 16 fragment samplers with
    /// the view's (Metal's and WebGPU's limit) [design]. On the dome that is the same descriptor
    /// (`TextureCache::get` with clamp: linear, clamp-to-edge). The cloud layers carry no sun
    /// texture, so theirs is the fallback image's (linear, repeat); `sun_texel` reads at level 0
    /// inside [0, 1], so only the bilinear taps at the outermost texels differ [observed].
    #[texture(103)]
    pub glare_texture: Option<Handle<Image>>,
    /// Packed 256×96 Rgba16Float Hillaire 2020 transmittance + multi-scattering LUT (atmo_luts.rs).
    #[texture(105)]
    #[sampler(106)]
    pub atmo_lut: Option<Handle<Image>>,
    /// Live per-frame sun direction (`xyz`, `w > 0.5` when active; [`SmoothSkySun`]).
    #[storage(107, read_only, visibility(fragment))]
    pub smooth_sun: Handle<ShaderBuffer>,
    /// Draw this part before the water copies the scene, so that the surface seen from below
    /// shows it (#2916): the clouds, stars and moon while the camera is under water
    /// ([`sky_behind_the_surface`]). Off, a blended part is drawn after the water and loses
    /// the depth test to it. Not in the bind group.
    pub before_water: bool,
}

/// The sky's blended and additive parts.
type OverTheDome = Or<(With<CloudLayer>, With<Stars>, With<MoonDisc>)>;

/// Set [`SkyDisplay::before_water`] on the sky's blended and additive parts (the clouds, stars
/// and moon) while the camera is under water, and clear it again above. A material is touched only when its value changes.
pub fn sky_behind_the_surface(
    submerged: Option<Res<crate::seams::CameraSubmerged>>,
    parts: Query<&MeshMaterial3d<SkyMaterial>, OverTheDome>,
    materials: Option<ResMut<Assets<SkyMaterial>>>,
) {
    let Some(mut materials) = materials else { return };
    let under = submerged.is_some_and(|s| s.0);
    for part in &parts {
        if materials.get(&part.0).is_some_and(|m| m.extension.before_water != under) {
            if let Some(mut m) = materials.get_mut(&part.0) {
                m.extension.before_water = under;
            }
        }
    }
}

/// What the sky's parts take besides their own colour (sky.wesl): the sky level, linear
/// colour × `scale` ([`SkyState::sky_scale`]: the image space's "LUM Ramp No Tex")
/// [hypothesis, fitted to two worldspaces, docs/spec-notes/world.md §6 "Sky level"], and
/// the sun. `glow` adds nothing to the colour now (its fourth figure is still read).
///
/// The sun is drawn into the same colours, before the tonemapper inverse: the sun texture
/// and the glare texture spread over angular squares centred on the sun (SUN_SIZE_DEG,
/// GLARE_SIZE_DEG), added as colour × alpha (the textures' blend in the sky meshes) times
/// the weather's sun colour and a strength [hypothesis, fitted]. Adding them as separate
/// additive quads after the inverse could not reproduce the game's glow over a bright sky.
#[derive(Clone, Copy, Debug, ShaderType, Reflect)]
pub struct SkyLight {
    /// x: scale (`sky_scale`); y: `1` for additive parts weighted by texture alpha
    /// (`Alpha_Texture`) and `1` for the moon disc (`AlphaMode::Blend`, linearizing its
    /// sRGB-authored alpha halo and emitting direct HDR radiance under Tony McMapface),
    /// `0` otherwise; z: `1` for parts sky daylight applies to (the dome and clouds),
    /// `0` for stars and moon; w: `2` to draw the sun disc and glare (the dome), `1` the
    /// glare only (clouds), `0` neither.
    pub params: Vec4,
    /// Linear RGB added; w 1 when the view's tonemapper is the clip (lights.rs
    /// `display_clip`), 0 for Tony McMapface.
    pub glow: Vec4,
    /// xyz: direction to the sun (Bevy world space); w: physical sky clearness (`> 0` under
    /// physical PBR without `clip` tonemap override, `0` otherwise).
    pub sun_dir: Vec4,
    /// rgb: sun colour × strength (linear); w: tan of half the disc's angular size.
    pub sun: Vec4,
    /// rgb: sun colour × glare strength (linear); w: tan of half the glare's size.
    pub glare: Vec4,
    /// Night sky detail (night_sky.rs; zero with its switch off, and on every part it does not
    /// touch): xyz where the moon disc is drawn from the sky's centre (the main camera, which
    /// every sky part follows: the direction × [`SUN_DISTANCE`]), w the Henyey-Greenstein g of
    /// the moon's lobe (the dome's glow, the clouds' moonlight).
    pub moon: Vec4,
    /// Night sky detail, by part: on the stars x the twinkle's amplitude and y its lattice
    /// cells per unit of direction; on the dome and clouds rgb the moon term's gain and w its
    /// cap (0: none).
    pub night: Vec4,
    /// The sun's disc enlarged (the fair sun aid): x the magnification of the sun texture's
    /// middle (0: none), y that middle's radius in the texture (uv), z the factor on the rest.
    pub disc: Vec4,
    /// Physical lighting only (zero otherwise): rgb the twilight glow's horizon band colour
    /// ([`SkyState::twilight_colours`] `horizon`, sky.wesl `twilight_glow`); w the physical
    /// night's lunar scatter strength (`update_sky`; 0 by day and without a moon).
    pub twilight: Vec4,
    /// Physical lighting only (zero otherwise): rgb the twilight glow's arch colour
    /// ([`SkyState::twilight_colours`] `upper`); w the twilight gate's lower edge for the half of
    /// the day ([`SkyState::twilight_gate_low`], sky.wesl `twilight_glow`'s `gate_low`; #8403).
    pub twilight_upper: Vec4,
    /// Visual preset sky overrides (`tone_presets.rs`): x sky brightness scale (1 unchanged),
    /// y sky saturation multiplier (1 unchanged).
    pub preset: Vec4,
}

impl Default for SkyLight {
    fn default() -> Self {
        Self {
            params: Vec4::ZERO,
            glow: Vec4::ZERO,
            sun_dir: Vec4::ZERO,
            sun: Vec4::ZERO,
            glare: Vec4::ZERO,
            moon: Vec4::ZERO,
            night: Vec4::ZERO,
            disc: Vec4::ZERO,
            twilight: Vec4::ZERO,
            twilight_upper: Vec4::ZERO,
            preset: Vec4::new(1.0, 1.0, 0.0, 0.0),
        }
    }
}

impl MaterialExtension for SkyDisplay {
    fn fragment_shader() -> ShaderRef {
        "embedded://nvforever/sky.wesl".into()
    }

    fn render_before_transmission(&self) -> bool {
        self.before_water
    }

    /// [`SKY_SORT_BIAS`] orders the draws only: `StandardMaterial`, whose `specialize` runs
    /// first, has made the material's depth bias the rasteriser's too, and that is taken out
    /// here (as `nif_material::raster_bias` does for the terrain layers). Every sky part stands
    /// in front of the dome without it: the clouds by [`CLOUD_INSET`], the stars at 0.9 and the
    /// moon at 0.8 ([`SUN_DISTANCE`]) of [`SKY_INNER`], the dome's height overhead, where it is
    /// nearest. The dome itself has no bias.
    fn specialize(
        _: &MaterialExtensionPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _: &MeshVertexBufferLayoutRef,
        _: MaterialExtensionKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        if let Some(depth_stencil) = descriptor.depth_stencil.as_mut() {
            depth_stencil.bias.constant = 0;
        }
        Ok(())
    }
}

/// Daylight (`SkyLight`) applies to every part but the additive ones; `sun` is the
/// `SkyLight::params.w` mode.
pub fn sky_material(base: StandardMaterial, sun: f32) -> SkyMaterial {
    let applies = if matches!(base.alpha_mode, AlphaMode::Add) { 0.0 } else { 1.0 };
    let light = SkyLight { params: Vec4::new(1.0, 0.0, applies, sun), ..default() };
    ExtendedMaterial {
        base: StandardMaterial { unlit: true, fog_enabled: false, cull_mode: None, ..base },
        extension: SkyDisplay { light, ..default() },
    }
}

/// Material for the moon disc: alpha-blended (`params.y = 1`) and unscaled by daytime
/// sky brightness (`params.z = 0`), so `sky.wesl` linearizes its sRGB-authored alpha halo
/// without amplifying DXT5 noise or shifting low-alpha colour through `tony_inverse`.
pub fn moon_material() -> SkyMaterial {
    let mut m = sky_material(
        StandardMaterial {
            alpha_mode: AlphaMode::Blend,
            depth_bias: SKY_SORT_BIAS - 20.0,
            ..default()
        },
        0.0,
    );
    m.extension.light.params.y = 1.0;
    m.extension.light.params.z = 0.0;
    m
}

/// Live session weather visual overrides synced from `fnv_game::Game` by
/// [`sync_weather_visuals`]: `SetWeatherRGBColor` (`NAM0` and `PNAM`),
/// `SetWeatherImageSpaceMod` (`0IAD..5IAD`), and `SetWeatherTransitionTimeOverride`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WeatherVisualOverrides {
    /// `SetWeatherRGBColor` (`NAM0` colour types `0..=9`, excluding type 2) by weather FormID.
    pub colors: HashMap<u32, [[Option<[u8; 3]>; 6]; fnv_world::sky::COLOR_TYPES]>,
    /// `SetWeatherRGBColor` type-2 (`PNAM` lower cloud layers `0..=3`) by weather FormID.
    pub cloud_colors: HashMap<u32, [[Option<[u8; 3]>; 6]; 4]>,
    /// `SetWeatherImageSpaceMod` (`0IAD..5IAD`) resolved adapters by weather FormID.
    /// Outer `Some` overrides the authored slot; inner `None` explicitly clears it.
    pub adapters: HashMap<u32, [Option<Option<Adapter>>; 6]>,
    /// `SetWeatherTransitionTimeOverride` transition length in real seconds (`None`: weather's own).
    pub transition_seconds: Option<f32>,
}

/// The game calendar's date (GameYear, GameMonth from 0, GameDay from 1) as a count of days
/// from year 0: 365 a year and the months of `fnv_sim::clock::days_in_month`, so it goes up by
/// one at each day the simulation rolls (`Calendar::roll_days`), the ends of months and years
/// included [design, #7797]. The parts are read as the roll reads them (`as i64`), and a date a
/// script wrote that is not one counts as the roll goes on from it: a day past its month's end
/// as the month's last day, a month past 11 as December, a month below 0 as 31-day months.
pub fn calendar_day_count(year: i64, month: i64, day: i64) -> f64 {
    use fnv_sim::clock::days_in_month;
    let m = month.min(11);
    let before: i64 = if m < 0 { m.saturating_mul(31) } else { (0..m).map(|k| days_in_month(year, k)).sum() };
    year as f64 * 365.0 + before as f64 + day.min(days_in_month(year, m)) as f64 - 1.0
}

/// The game clock the clouds' time jumps read ([`SkyState::note_calendar`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DayClock {
    /// `fnv_sim::World::instance_id` of the simulation's world it was read from.
    pub world: u64,
    /// [`calendar_day_count`] * 24 plus the hour.
    pub hours: f64,
}

/// What a change of the weather shown did to one fade ([`fade_change`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FadeChange {
    /// At once (ForceWeather, a jump): no fade.
    AtOnce,
    /// Back to the weather fading out: the fade turned round where it stood, keeping its stretch.
    TurnedRound,
    /// A fade from the start (from whichever of the two weathers shows more): it takes the stretch
    /// in force now.
    Started,
}

/// The rules of a change of the weather shown to the weather of FormID `to`, for one fade: the
/// fade's outgoing weather `prev` and fraction `fade` before it, and `old`, the weather that was
/// shown (fading in). At once: no fade. Back to the weather fading out: the fade turns round where
/// it stands. To a third weather: it fades from whichever of the two shows more (the one fading
/// out while the fade is under one half; crossing a region's edge and back mid-fade jumped the
/// whole way). Pure: the game's fade ([`SkyState::prev`], [`SkyState::fade`]) and the drawn one
/// ([`Look`]) take every change through it, so the two keep one set of rules [design, #5492].
pub fn fade_change(prev: Option<Weather>, fade: f32, old: &Weather, to: u32, instant: bool) -> (Option<Weather>, f32, FadeChange) {
    if instant {
        return (None, 1.0, FadeChange::AtOnce);
    }
    match prev {
        Some(p) if p.form_id == to => (Some(old.clone()), 1.0 - fade.clamp(0.0, 1.0), FadeChange::TurnedRound),
        Some(p) if fade < 0.5 => (Some(p), 0.0, FadeChange::Started),
        _ => (Some(old.clone()), 0.0, FadeChange::Started),
    }
}

/// The seconds in which the drawn fade eases to the game's when the Volumetric clouds row is
/// switched off in a stretched fade ([`Look::catch_up`]) [design, #5492: the pull request author's decisions, 15 Dec 2026, after the maintainer's decision on #8079].
pub const LOOK_CATCH_UP_SECS: f32 = 1.0;

/// The weather fade as drawn (#5492): the same target as the game's ([`SkyState::weather`]), its
/// own outgoing weather and fraction. It takes every change the game's fade takes, at the same
/// moments and by the same rules ([`fade_change`]), each fade applying them to its own fraction.
/// While the archetype clouds are drawn it is the one stretched: 90 real seconds longer
/// ([`VOLUME_FADE_EXTRA_SECS`]), moved with every clock reading ([`SkyState::smooth_fade`]), its
/// rain's moment latched. The game's fade ([`SkyState::prev`], [`SkyState::fade`]) keeps the
/// record's length and the half-minute steps whatever the graphics settings, so what scripts and
/// Code Mods see does not change with them [design, #5492: a graphics setting does not change
/// what scripts see, the maintainer's decision of 15 Dec 2026]. The picture, the precipitation,
/// its sound and the lightning drawn, and the wind of the foliage, the grass and the dust follow
/// this fade; IsRaining and the rest of the scripts' view, the stealth light, GetCurrentSkyColor,
/// the tumbleweeds and the Code Mods' wind and snapshot follow the game's [design, #5492: the pull request author's decisions, 15 Dec 2026, after the maintainer's decision on #8079].
/// Not saved: a load starts it settled with the game's. With the row off the two are the same
/// to the bit.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    /// The weather being faded out on screen, while the drawn fade is under way.
    pub prev: Option<Weather>,
    /// Progress of the drawn fade from `prev` to the weather shown (1 = done).
    pub fade: f32,
    /// The drawn fade under way (or the last one) takes [`VOLUME_FADE_EXTRA_SECS`] longer and its
    /// cloud terms the shaped path (cloud_archetypes.rs `fade_curve_for`): decided once, when the
    /// fade starts ([`SkyState::fade_to`]), from [`SkyState::stretch_ready`]; a fade turned round
    /// keeps it, and only the Volumetric clouds row switched off ends it in a fade
    /// ([`fade_cadence`], which starts [`Look::catch_up`]) [design, #5492]. Never from the march
    /// drawn or the cloud amount: the stretch moves the amount, and the march follows it.
    pub stretched: bool,
    /// The shown weather's precipitation has begun in the lengthened drawn fade under way
    /// ([`Look::precipitation_begun`]): set once the fade crosses the weather's share, cleared
    /// when a fade starts or turns, so the drawn rain never turns back in a fade [design, #5492].
    pub latched: bool,
    /// The hours since the last half-minute step that smooth readings have given the drawn fade
    /// already; the next step gives it the rest, so switching [`SkyState::smooth_fade`] between
    /// two steps moves nothing by itself and counts no time twice or not at all.
    pub fade_given: f32,
    /// The drawn fade's length last logged ([`SkyState::advance_look`]); `None` until a new
    /// fade's first step.
    pub length_logged: Option<f32>,
    /// The Volumetric clouds row was switched off in a stretched fade: the seconds left in which
    /// the drawn fade eases to the game's ([`SkyState::catch_up_look`], [`LOOK_CATCH_UP_SECS`]),
    /// not moved by the clock meanwhile; no snap, and not counted as a change at once [design, #5492: the pull request author's decisions, 15 Dec 2026, after the maintainer's decision on #8079].
    pub catch_up: Option<f32>,
}

impl Default for Look {
    /// No fade under way.
    fn default() -> Self {
        Look { prev: None, fade: 1.0, stretched: false, latched: false, fade_given: 0.0, length_logged: None, catch_up: None }
    }
}

impl Look {
    /// Take a change of the weather shown from `old` to FormID `to` ([`fade_change`]): a fade from
    /// the start takes the stretch `stretch_ready`, a turned one keeps its own, a change at once
    /// leaves none. The caller ends a catch-up first ([`SkyState::end_catch_up`]).
    fn change(&mut self, old: &Weather, to: u32, instant: bool, stretch_ready: bool) {
        let (prev, fade, change) = fade_change(self.prev.take(), self.fade, old, to, instant);
        (self.prev, self.fade) = (prev, fade);
        match change {
            FadeChange::Started => self.stretched = stretch_ready,
            FadeChange::AtOnce => self.stretched = false,
            FadeChange::TurnedRound => {}
        }
        if !instant {
            self.length_logged = None;
            self.latched = false;
        }
    }

    /// The drawn fade is lengthened: stretched, with no script's transition time `override_secs`
    /// ([`SkyState::look_lengthened`]).
    fn lengthened(&self, override_secs: Option<f32>) -> bool {
        self.stretched && override_secs.is_none()
    }

    /// Move the drawn fade by `hours` over a fade of `length` game hours: the game's rule
    /// ([`SkyState::advance_fade`]) on the drawn fraction.
    fn advance_over(&mut self, hours: f32, length: f32) {
        self.fade = if length > 0.0 { (self.fade + hours / length).min(1.0) } else { 1.0 };
        if self.fade >= 1.0 {
            self.prev = None;
        }
    }

    /// Latch the shown weather's precipitation once a lengthened drawn fade has crossed its share
    /// `share`.
    fn note_precipitation(&mut self, share: f32, override_secs: Option<f32>) {
        if self.prev.is_some() && self.lengthened(override_secs) && self.fade >= share {
            self.latched = true;
        }
    }

    /// End the drawn fade at once; whether one was under way. No stretch is left on it, so the row
    /// switched off later eases nothing back ([`fade_cadence`]).
    fn finish(&mut self) -> bool {
        let fading = self.prev.take().is_some();
        if fading {
            self.fade = 1.0;
        }
        (self.stretched, self.catch_up) = (false, None);
        fading
    }

    /// The shown weather's precipitation has begun on screen: the drawn fade over, or under the
    /// stretch from the weather's precipitation "begin fade in" share, where `weather_fx` starts
    /// it, so the drawn rain and the ripples begin at one moment [design, #5492]. Once begun in a
    /// fade it stays begun to the fade's end.
    pub fn precipitation_begun(&self) -> bool {
        self.prev.is_none() || self.latched
    }
}

#[derive(Resource, Clone)]
#[cfg_attr(any(test, feature = "test-support"), derive(Default))]
pub struct SkyState {
    pub climate: Climate,
    pub weather: Weather,
    pub hour: f32,
    /// Fog distances from the weather are used as stored unless this is set.
    pub fog_override: Option<(f32, f32)>,
    /// Interior mode: the cell's own lighting replaces sky, sun and weather.
    pub interior: Option<fnv_world::lighting::CellLighting>,
    /// Interior mode: the cell's own image space (CELL XCIM) grades the picture.
    pub interior_grade: Option<Cinematic>,
    /// The sun casts shadows (`--sun-shadows` with `--shadow-distance` above 0; the settings page:
    /// [`set_shadows`]).
    pub shadows: bool,
    /// Sun shadows reach this far from the camera (game units).
    pub shadow_distance: f32,
    /// The cascades reach this many times `shadow_distance` (1; more with the finer
    /// shadows of `graphics.rs`), the first cascade as near as without.
    pub shadow_reach: f32,
    /// How the sun's shadow cascades are laid out (their number and far bounds).
    pub shadow_layout: CascadeLayout,
    /// The picture is graded by the image space (`--no-grade` and the settings page turn
    /// it off).
    pub grade: bool,
    /// The settings page's No sun shadows indoors row ([`NO_INTERIOR_SUN_SHADOWS_KEY`],
    /// #5246): in an interior with lighting of its own the sun (the cell's directional
    /// light) casts no shadow maps. Off by default, the look before #5246 [design:
    /// maintainer 2026-12-13, until observer check #101 says what the original does].
    pub no_interior_sun_shadows: bool,
    /// Test aid: game hours per real second (0: time stands still).
    pub time_scale: f32,
    /// The time-lapse clock runs (set once the cells around the start are loaded).
    pub clock_running: bool,
    /// Game days passed at midnight of the current day (moon phase).
    pub days_passed: f32,
    /// The next change the sky would make is skipped (a short fast travel under the
    /// player's Improved Weather tweak, [`SkyState::keep_weather_once`]).
    pub keep_once: bool,
    /// The weather being faded out, while a change is in progress: the game's fade, the one
    /// scripts and Code Mods see (GetCurrentWeatherPercent, IsRaining, GetOutgoingWeather, the
    /// stealth light), at the record's length and the clock's half-minute steps whatever the
    /// graphics settings, as main. The picture follows [`Self::look`] [design, #5492].
    pub prev: Option<Weather>,
    /// Progress of the game's fade from `prev` to `weather` (1 = done).
    pub fade: f32,
    /// The fade as drawn ([`Look`]): the game's, stretched while the archetype clouds are drawn.
    pub look: Look,
    /// The climate's weathers with their gates, when the weather follows the climate
    /// (no --weather).
    pub choices: Vec<Choice>,
    /// The worldspace's base image space (WRLD INAM); without one there is no grade.
    pub image_space: Option<Cinematic>,
    /// The FormID of the worldspace's base image space (WRLD INAM or parent's), so live
    /// `SetImageSpaceTrait` edits can re-evaluate [`Self::image_space`].
    pub world_image_space_id: Option<u32>,
    /// Session `SetWeatherTraitNumeric` fog overrides (`15..=20`: day near/far, night
    /// near/far, day/night power) keyed by weather FormID, synced by [`sync_weather_fog`].
    pub weather_fog_overrides: HashMap<u32, [Option<f32>; 6]>,
    /// Session `SetWeatherRGBColor`, `SetWeatherImageSpaceMod`, and
    /// `SetWeatherTransitionTimeOverride` overrides synced by [`sync_weather_visuals`].
    pub weather_visual_overrides: WeatherVisualOverrides,
    /// Each weather's image space adapters per time of day, by weather form ID.
    pub adapters: HashMap<u32, [Option<Adapter>; 6]>,
    pub changed: bool,
    /// A script's weather (SetWeather, ForceWeather), while it lasts.
    pub script: Option<ScriptWeather>,
    /// The weather was given (`--weather`): it never changes by itself (the parity lab's
    /// frames and the reference views pass it).
    pub pinned: bool,
    /// The worldspace's overriding weather regions with their weathers.
    pub regions: Vec<RegionList>,
    /// The region whose list the weather follows (index into `regions`); `None`: the
    /// climate's.
    pub source: Option<usize>,
    /// The camera's place has been looked at once ([`weather_region`]); until then the
    /// weather is the one the start chose and no roll is made.
    pub placed: bool,
    /// Last sampled worldspace and exterior cell [design, #2531; `Self::place_outdoors`].
    pub region_cell: Option<(u32, (i32, i32))>,
    /// The game clock has moved the sky (fades take game time; without a clock a change
    /// is at once).
    pub clock_seen: bool,
    /// The game clock's hour as it is this frame (`--play`), which the sun light's
    /// direction follows; `hour` follows it in half-game-minute steps
    /// ([`Self::follow_game_clock`]), and turning the light by each step made every sun
    /// shadow jump about once a real second. `None` until the clock is seen, and again
    /// after the hour is set another way. [engineering choice]
    pub sun_hour: Option<f32>,
    /// `--play`: the game's clock from the calendar's date, which turns at midnight, and the
    /// hour ([`Self::note_calendar`], [`Self::clock_hours`]). `days_passed` is the whole part
    /// of GameDaysPassed there, which turns at whatever hour the game began (noon in a new
    /// game) [design, #7797]. `None` until the calendar is noted.
    pub day_clock: Option<DayClock>,
    /// The drawn weather fade ([`Look`]) moves with every clock reading, not with the half-minute
    /// steps: the volumetric clouds are drawn ([`fade_cadence`]). Off, the steps' cadence. The
    /// game's fade always takes the steps, so GetCurrentWeatherPercent reads the same with the rows
    /// on and off (on main it took this cadence too) [design, #5492: the pull request author's decisions, 15 Dec 2026, after the maintainer's decision on #8079].
    pub smooth_fade: bool,
    /// A drawn fade starting now would be stretched: the Volumetric clouds row on and the archetype
    /// march able to draw whatever the amount (cloud_archetypes.rs `CloudArchetypeReady`, last
    /// frame's), set by [`fade_cadence`] [design, #5492].
    pub stretch_ready: bool,
    /// The game's TimeScale as `sky_follows_game` last read it (`--play`); `None`: the default
    /// ([`Self::time_scale_now`]).
    pub game_time_scale: Option<f32>,
    /// Changes the drawn fade made at once (ForceWeather, also to the weather fading in under a
    /// lengthened drawn fade): counted so that the clouds snap with the sky
    /// (cloud_archetypes.rs `CloudAtmosphereState::step`).
    pub instant_changes: u64,
    /// The hours since the last half-minute step of the last clock reading, smooth or not.
    pub clock_ahead: f32,
    /// The list (region FormID, `None` for the climate) and its eligible weathers the
    /// last roll was made for.
    pub rolled_for: Option<(Option<u32>, Vec<u32>)>,
    /// The weather the last roll chose: shown unless a script's weather is.
    pub pick: u32,
    /// Rolls made so far.
    pub rolls: u64,
    /// The weather rolls' random state (splitmix64; `--weather-seed`, kept in saves).
    pub rng: u64,
    /// The whole game hour of the last volatility check on [`Self::clock_hours`], with the
    /// clock's source ([`Self::clock_source`]): hours of two sources are not compared
    /// [design, #7924].
    pub hour_index: Option<(Option<u64>, i64)>,
    /// `--play`: GameDaysPassed as it stood when [`Self::follow_game_clock`] last moved the
    /// sky's hour, for the whole-day wait. It runs on with the hours, so the turn of its whole
    /// part (`days_passed`, at the hour the game began) is no day passing [design, #7924].
    /// `None` until then, and while it is `days_passed` with the hour reads as before.
    pub days_at_step: Option<f32>,
    /// Gating globals' values as the simulation has them (`--play`).
    pub live_globals: HashMap<u32, f32>,
    /// A loaded game's weather: kept, without a roll, by the first list it is eligible in.
    pub resume: Option<u32>,
    /// A lightning flash's light now (linear RGB, added to the ambient light and the
    /// sky's glow; `crate::weather_fx`).
    pub flash: [f32; 3],
    /// The scripts' wind (SetWindDirection, `fnv_extender::nvse_jip12`): degrees from the
    /// game's +x toward +y; `None` leaves `crate::tree`'s fixed direction.
    pub script_wind: Option<f32>,
    /// The scripts' moon textures by phase (SetMoonTexture), under `textures\`; `None`
    /// leaves the phase's own.
    pub moon_textures: [Option<String>; 8],
    /// A script asked for a lightning flash (TriggerLightningFX); `crate::weather_fx`
    /// draws it.
    pub lightning_request: bool,
    /// Optional `Data\NVSE\Plugins\MoonlightNVSE.ini` configuration (`None` when absent,
    /// leaving nighttime directional light bit-for-bit unchanged).
    pub moonlight: Option<MoonlightConfig>,
    /// Optional `Data\NVSE\Plugins\CloudUpgrade.ini` configuration (`None` when absent,
    /// leaving cloud layer scrolling bit-for-bit unchanged).
    pub cloud_upgrade: Option<CloudUpgradeConfig>,
    /// The direct and ambient light in display values, as [`update_sky`] last wrote the lights
    /// (both lighting modes; [`DisplayLights`]).
    pub display_lights: DisplayLights,
    /// Active Code Mods 0.2 `weather-sky` folded override (`None` = empty-layer fast path).
    pub codemod_override: Option<Box<crate::sky::CodemodSkyOverride>>,
    /// Saved game clock while a live tool (the Visual Preset Editor) previews another time
    /// of day (`set_preview_hour` / `clear_preview_hour`) [design, #7524]. Never written back
    /// to the game simulation (`sky_follows_game`) or saves.
    pub preview_clock: Option<PreviewClock>,
}

/// Saved clock state during a live tool's temporary time-of-day preview [design, #7524].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PreviewClock {
    pub hour: f32,
    pub sun_hour: Option<f32>,
    pub clock_running: bool,
}

/// An overriding weather region of the worldspace and its weathers.
#[derive(Clone)]
pub struct RegionList {
    pub region: RegionWeather,
    pub choices: Vec<Choice>,
}

/// The weather rolls' seed when `--weather-seed` is not given [engineering choice: a
/// fixed seed keeps every run the same, the smoke tests' included; a save keeps the state].
pub const DEFAULT_WEATHER_SEED: u64 = 0x4E56_5745_4154_4852;

/// A weather a script set: held until ReleaseWeatherOverride, or kept until the
/// weather system's next roll after the one it was set under [documented: GECK wiki
/// SetWeather, "the weather will change back in the normal fashion according to the
/// weather system"; hypothesis: "in the normal fashion" is the next roll].
#[derive(Debug, Clone, Copy)]
pub struct ScriptWeather {
    pub hold: bool,
    /// [`SkyState::rolls`] when the script set it.
    pub roll: u64,
}

/// A weather list entry (climate or region) with its weather and gating global.
#[derive(Clone)]
pub struct Choice {
    pub weather: Weather,
    pub chance: i32,
    pub global: Option<Gate>,
}

/// A gating global: FormID, Editor ID and stored value.
#[derive(Clone)]
pub struct Gate {
    pub id: u32,
    pub edid: Option<String>,
    pub stored: Option<f32>,
}

impl Choice {
    pub fn entry(&self) -> WeatherChoice {
        WeatherChoice { weather: self.weather.form_id, chance: self.chance, global: self.global.as_ref().map(|g| g.id) }
    }
}

/// One weather's part of the fog the sky draws ([`SkyState::weather_fogs`]): near, far, power
/// and strength (0..1, the share of the drawn fog colour's alpha it carries).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WeatherFog {
    pub near: f32,
    pub far: f32,
    pub power: f32,
    pub strength: f32,
}

impl SkyState {
    /// The worldspace's climate (or its parent's) and the weather: `pinned` (`--weather`)
    /// for good, else `start` (a loaded game's) or the climate's most likely, followed by
    /// the rolls from the first frame on ([`weather_region`]).
    pub fn new(world: &WorldData, pinned: Option<&str>, start: Option<&str>, hour: f32, seed: u64) -> Result<SkyState, String> {
        let ws = world.index.worldspaces.get(&world.world).ok_or("worldspace not in the world index")?;
        let clim_id = ws
            .climate
            .or_else(|| ws.parent.and_then(|p| world.index.worldspaces.get(&p)).and_then(|p| p.climate))
            .ok_or("worldspace has no climate")?;
        SkyState::with_climate(world, clim_id, pinned, start, hour, seed)
    }

    /// The sky of the start, when the start worldspace's own cannot be made (no climate,
    /// or one that is unreadable or lists no weather: a broken mod). Travel keeps the
    /// previous worldspace's sky then (worldspace.rs); at the start there is none, so the
    /// climate of another worldspace stands in: WastelandNV's, else the first (by FormID)
    /// that works [hypothesis: our fallback, not the original's behaviour].
    pub fn fallback(world: &WorldData, pinned: Option<&str>, start: Option<&str>, hour: f32, seed: u64) -> Result<SkyState, String> {
        let mut spaces: Vec<_> = world.index.worldspaces.values().filter_map(|w| Some((w.form_id, w.climate?, w.edid.as_deref()))).collect();
        spaces.sort_by_key(|&(id, _, edid)| (!edid.is_some_and(|e| e.eq_ignore_ascii_case("WastelandNV")), id));
        for (id, clim, _) in spaces {
            if let Ok(s) = SkyState::with_climate(world, clim, pinned, start, hour, seed) {
                info!("sky: the start uses worldspace {id:08X}'s climate");
                return Ok(s);
            }
        }
        Err("no worldspace in the load order has a usable climate".into())
    }

    /// [`SkyState::new`] with climate `clim_id`.
    pub fn with_climate(world: &WorldData, clim_id: u32, pinned: Option<&str>, start: Option<&str>, hour: f32, seed: u64) -> Result<SkyState, String> {
        let clim = climate(world.lo, world.schema, clim_id).ok_or("climate unreadable")?;
        let most_likely = || default_weather(&clim, |g| global_value(world.lo, world.schema, g)).ok_or("climate lists no weather");
        let wid = match (pinned, start) {
            (Some(n), _) => find_weather(world, n).ok_or_else(|| format!("no weather {n}"))?,
            (None, Some(n)) => match find_weather(world, n) {
                Some(id) => id,
                None => {
                    warn!("weather: the saved weather {n} is not in the load order; the climate's instead");
                    most_likely()?
                }
            },
            (None, None) => most_likely()?,
        };
        let load = |list: &[WeatherChoice]| -> Vec<Choice> {
            list.iter()
                .filter_map(|c| {
                    let global = c.global.map(|g| Gate { id: g, edid: global_edid(world, g), stored: global_value(world.lo, world.schema, g) });
                    Some(Choice { weather: weather(world.lo, world.schema, c.weather)?, chance: c.chance, global })
                })
                .collect()
        };
        let (choices, regions) = if pinned.is_some() {
            (Vec::new(), Vec::new())
        } else {
            let regions: Vec<RegionList> = world
                .weather_regions
                .iter()
                .filter(|r| r.overrides() && r.world == Some(world.world))
                .map(|r| RegionList { choices: load(&r.weathers), region: r.clone() })
                .filter(|r| !r.choices.is_empty())
                .collect();
            (load(&clim.weathers), regions)
        };
        let w = weather(world.lo, world.schema, wid).ok_or("weather unreadable")?;
        let world_image_space_id = worldspace_image_space_id(world);
        let image_space = world_image_space_id.and_then(|id| {
            let c = image_space(world.lo, world.schema, id);
            info!("image space {id:#010x}: {c:?}");
            c
        });
        let adapters = choices
            .iter()
            .chain(regions.iter().flat_map(|r| &r.choices))
            .map(|c| &c.weather)
            .chain(std::iter::once(&w))
            .map(|w| {
                let ids = weather_adapters(world.lo, world.schema, w);
                (w.form_id, ids.map(|id| id.and_then(|id| adapter(world.lo, world.schema, id))))
            })
            .collect();
        Ok(SkyState {
            climate: clim,
            weather: w,
            hour,
            fog_override: None,
            interior: None,
            interior_grade: None,
            shadows: false,
            shadow_distance: DEFAULT_SHADOW_DISTANCE,
            shadow_reach: 1.0,
            shadow_layout: CascadeLayout::Quality,
            no_interior_sun_shadows: false,
            grade: true,
            time_scale: 0.0,
            clock_running: false,
            days_passed: 0.0,
            keep_once: false,
            prev: None,
            fade: 1.0,
            look: Look::default(),
            choices,
            image_space,
            world_image_space_id,
            weather_fog_overrides: HashMap::new(),
            weather_visual_overrides: WeatherVisualOverrides::default(),
            adapters,
            changed: true,
            script: None,
            pinned: pinned.is_some(),
            regions,
            source: None,
            placed: false,
            region_cell: None,
            clock_seen: false,
            sun_hour: None,
            day_clock: None,
            smooth_fade: false,
            stretch_ready: false,
            game_time_scale: None,
            instant_changes: 0,
            clock_ahead: 0.0,
            rolled_for: None,
            pick: wid,
            rolls: 0,
            rng: seed,
            hour_index: None,
            days_at_step: None,
            live_globals: HashMap::new(),
            resume: start.map(|_| wid),
            flash: [0.0; 3],
            script_wind: None,
            moon_textures: Default::default(),
            lightning_request: false,
            moonlight: None,
            cloud_upgrade: None,
            display_lights: DisplayLights::default(),
            codemod_override: None,
            preview_clock: None,
        })
    }

    /// [documented: GECK wiki ForceWeather / SetWeather / ReleaseWeatherOverride]
    /// An override lasts until released. [hypothesis, #1997; observer check 209 in
    /// docs/handoff/observer-checks.md] This also holds across worldspace doors.
    /// [design: worldspace.rs::carry_sky] Keep override visuals and their adapters,
    /// including an unfinished fade, without importing the old climate's roll lists.
    pub fn carry_weather_from(&mut self, from: &SkyState) {
        // The clock goes on in the same step: what it has read of it, and given the fade.
        if self.hour == from.real_hour() {
            (self.clock_ahead, self.look.fade_given) = (from.clock_ahead, from.look.fade_given);
        }
        // What the renderer and the game's clock are doing goes on too: the fade's cadence (the
        // volume is still drawn: no false turn of the stretch), the TimeScale, and the count of
        // instant changes (a new count would snap the clouds) [design, #5492]. The drawn fade's
        // stretch goes on with it, below.
        (self.smooth_fade, self.stretch_ready, self.game_time_scale, self.instant_changes) = (from.smooth_fade, from.stretch_ready, from.game_time_scale, from.instant_changes);
        // A script's weather not held is the weather system's to change: into a worldspace
        // of another climate it does not come (#6097: Lonesome Road's forced weather
        // went on into the Mojave, whose volatility of 0 never rolls it away) [hypothesis].
        let unheld_elsewhere = from.script.is_some_and(|sw| !sw.hold) && from.climate.form_id != self.climate.form_id && !from.pinned;
        if unheld_elsewhere {
            info!("weather: {} ({:08X}), a script's and not held, stays behind in the other climate", from.weather.edid.as_deref().unwrap_or("?"), from.weather.form_id);
        }
        if (from.script.is_none() && !from.pinned) || unheld_elsewhere {
            // A fade under way is not carried: this sky shows its own weather at once, so a drawn
            // fade left behind is counted as a change at once and the clouds snap with it (a weather
            // of the same FormID as the fade's target would otherwise leave them easing from the
            // fade's blend), and no stretch is left on a sky that is not fading [design, #5492].
            if from.look.prev.is_some() {
                self.instant_changes = from.instant_changes.wrapping_add(1);
            }
            return;
        }
        self.pinned = from.pinned;
        self.resume = from.resume;
        self.script = from.script.map(|sw| ScriptWeather { roll: self.rolls, ..sw });
        self.weather = from.weather.clone();
        self.prev = from.prev.clone();
        self.fade = from.fade;
        // The drawn fade goes on with it; the clock's share given goes on only in the same step
        // (above).
        self.look = Look { fade_given: self.look.fade_given, ..from.look.clone() };
        for w in std::iter::once(&self.weather).chain(self.prev.iter()).chain(self.look.prev.iter()) {
            if let Some(a) = from.adapters.get(&w.form_id) {
                self.adapters.insert(w.form_id, *a);
            }
        }
        self.changed = true;
        if self.script.is_some_and(|sw| sw.hold) {
            info!("weather: {} ({:08X}) held after sky replacement", self.weather.edid.as_deref().unwrap_or("?"), self.weather.form_id);
        }
    }

    /// Preserve the sampled cell and region across a climate-only rebuild [design,
    /// #2531; `worldspace::script_sky`]. Rebind the source by FormID into the new list.
    /// An invalidated travel placement stays invalidated (`Self::set_interior`).
    /// The caller seeds current live gates before this selects weather [design, #2531;
    /// `worldspace::carry_climate_sky`].
    pub fn carry_region_placement(&mut self, from: &Self) {
        self.region_cell = from.region_cell;
        self.source = from.source.and_then(|i| self.regions.iter().position(|r| r.region.form_id == from.regions[i].region.form_id));
        self.placed = from.placed;
        if self.region_cell.is_some() {
            self.follow_climate(true);
        }
    }

    /// A loaded game's part of the sky ([`SAVE_HOOK`]), before the first look at the weather
    /// lists ([`SkyState::place`]): a hold set after that look would hold what its roll
    /// chose. Only the weather the save holds is held: the sky starts on another when that
    /// one is gone from the load order or `--weather` names one, and nothing asked to hold
    /// those.
    pub fn restore_saved(&mut self, saved: &serde_json::Value) {
        if let Some(r) = saved.get("rng").and_then(serde_json::Value::as_str).and_then(|r| r.parse().ok()) {
            self.rng = r;
        }
        let held = saved.get("held").and_then(serde_json::Value::as_bool) == Some(true);
        let showing = saved.get("weather").and_then(serde_json::Value::as_str).is_some_and(|w| self.weather.edid.as_deref().is_some_and(|e| e.eq_ignore_ascii_case(w)));
        if held && showing {
            self.script = Some(ScriptWeather { hold: true, roll: self.rolls });
        }
    }

    /// Use the same unplaced sky and saved weather as a cold load. The display
    /// settings have already been applied to this worker's live sky.
    pub fn restore_pilot_start(&mut self, start: &Self, saved: Option<&serde_json::Value>) {
        let mut fresh = start.clone();
        fresh.shadows = self.shadows;
        fresh.shadow_distance = self.shadow_distance;
        fresh.shadow_reach = self.shadow_reach;
        fresh.shadow_layout = self.shadow_layout;
        fresh.grade = self.grade;
        if let Some(saved) = saved {
            fresh.restore_saved(saved);
        }
        // A cold load starts the clouds afresh; this sky replaces the live one in place, so its
        // change is counted as one at once and the clouds snap to it (`CloudAtmosphereState`
        // goes on) [design, #5492].
        fresh.instant_changes = self.instant_changes.wrapping_add(1);
        *self = fresh;
    }

    /// Follow the sampled region (FormID; `Some(None)`: climate), or keep the list
    /// indoors (`None`). Placement can snap without repeating startup [design, #2531].
    pub fn place(&mut self, at: Option<Option<u32>>, instant: bool) {
        let first = !self.placed;
        self.placed = true;
        // Said here, not in `new`, which runs before the log is set up.
        if first {
            let real_hour = self.real_hour();
            info!("weather: the sky starts on day {:.0} at {:02}:{:02}", self.days_passed, real_hour as u32 % 24, (real_hour.fract() * 60.0) as u32);
        }
        if first && !self.regions.is_empty() {
            let names: Vec<String> = self
                .regions
                .iter()
                .map(|r| format!("{} (priority {}, {} weathers)", r.region.edid.as_deref().unwrap_or("?"), r.region.priority, r.choices.len()))
                .collect();
            info!("weather: {} region(s) override the climate here: {}", self.regions.len(), names.join(", "));
        }
        if first && self.script.is_some_and(|sw| sw.hold) {
            info!("load: the weather stays held as a script left it");
        }
        if first {
            if let Some(ml) = self.moonlight {
                info!(
                    "sky: loaded {MOONLIGHT_INI_PATH} (bMoonPhaseBrightness={}, mults={:?})",
                    ml.phase_brightness, ml.phase_mults
                );
            }
            if let Some(cu) = self.cloud_upgrade {
                info!(
                    "sky: loaded {CLOUD_UPGRADE_INI_PATH} (Speed={}, MaxSpeed={}, Volatility={})",
                    cu.speed, cu.max_speed, cu.volatility
                );
            }
        }
        if let Some(region) = at {
            self.source = region.and_then(|f| self.regions.iter().position(|r| r.region.form_id == f));
        }
        self.follow_climate(instant || first || !self.clock_seen);
        // A release waits for the roll after this one, not for the start's own.
        if let Some(sw) = self.script.as_mut().filter(|_| first) {
            sw.roll = self.rolls;
        }
    }

    /// Sample the outline on exterior cell entry, holding the result within that cell
    /// [observed: captures run15b_w and run15b_w2, 2026-11-15; world.md §6, #2531].
    /// A fresh or invalidated placement snaps; walking across a cell border fades
    /// [observed: same captures, script MoveTo versus walking; hypothesis: other Travel].
    pub fn place_outdoors(&mut self, regions: &[RegionWeather], world: u32, x: f32, y: f32) {
        let cell = (world, fnv_world::cell_of(x, y));
        if self.region_cell == Some(cell) {
            return;
        }
        let instant = self.region_cell.is_none_or(|(previous_world, _)| previous_world != world);
        self.region_cell = Some(cell);
        let inside = fnv_world::sky::region_at(regions, world, x, y)
            .map(|r| r.form_id)
            .filter(|f| self.regions.iter().any(|r| r.region.form_id == *f));
        let now = self.source.map(|i| self.regions[i].region.form_id);
        if instant || !self.placed || inside != now {
            self.place(Some(inside), instant);
        }
    }

    /// The camera's region, if the place has been looked at.
    pub fn region(&self) -> Option<&str> {
        self.source.map(|i| self.regions[i].region.edid.as_deref().unwrap_or("?"))
    }

    /// The gating globals of the lists, to read from the simulation.
    pub fn gate_globals(&self) -> Vec<u32> {
        let mut ids: Vec<u32> = self.choices.iter().chain(self.regions.iter().flat_map(|r| &r.choices)).filter_map(|c| c.global.as_ref().map(|g| g.id)).collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    /// A gating global's value as the simulation has it; a change looks at the lists again.
    pub fn set_live_global(&mut self, id: u32, v: f32) {
        if self.live_globals.insert(id, v) != Some(v) {
            self.follow_climate(!self.clock_seen);
        }
    }

    /// The list followed now: the region's or the climate's, and its name.
    fn list(&self) -> (&[Choice], String) {
        match self.followed_source() {
            Some(i) => {
                let r = &self.regions[i].region;
                (&self.regions[i].choices, format!("region {} (priority {})", r.edid.as_deref().unwrap_or("?"), r.priority))
            }
            None => (&self.choices, format!("climate {}", self.climate.edid.as_deref().unwrap_or("?"))),
        }
    }

    /// The region whose list is followed: the overriding region here, unless none of its
    /// weathers is open now (each gated by a global that is 0), when the climate's list is
    /// followed instead [design]. [hypothesis: Desert Natural Weathers' `WeatherMegaton` in
    /// the Forever-Sunset author's modlist; exact mod version and reader tool not recorded
    /// here] lists only `MegatonFalloutDecay`, gated by `MegatonDestroyedWeatherChance` (0
    /// until Megaton is destroyed); followed regardless, nothing could be rolled and the
    /// weather the save held stayed for good.
    fn followed_source(&self) -> Option<usize> {
        let i = self.source?;
        (!self.eligible_in(&self.regions[i].choices).is_empty()).then_some(i)
    }

    /// The entries of the list followed that a roll draws from now.
    fn eligible_now(&self) -> Vec<WeatherChoice> {
        self.eligible_in(self.list().0)
    }

    /// The entries of `list` a roll draws from now ([`eligible`]).
    fn eligible_in(&self, list: &[Choice]) -> Vec<WeatherChoice> {
        let h = self.real_hour();
        let entries: Vec<WeatherChoice> = list.iter().map(Choice::entry).collect();
        eligible(&entries, |g| {
            let gate = list.iter().find_map(|c| c.global.as_ref().filter(|x| x.id == g))?;
            gate_value(gate.edid.as_deref(), self.live_globals.get(&g).copied().or(gate.stored), h)
        })
    }

    /// Follow the weather system (docs/spec-notes/world.md §6 "Choosing a weather"): roll
    /// again when the list followed or its eligible weathers change, or when the
    /// climate's volatility calls for it at a whole game hour; show the pick unless a
    /// script's weather holds. A change fades, or is at once with `instant`.
    fn follow_climate(&mut self, instant: bool) {
        if self.pinned || !self.placed {
            return;
        }
        let real_hour = self.real_hour();
        let src = self.followed_source().map(|i| self.regions[i].region.form_id);
        let el = self.eligible_now();
        let key = (src, el.iter().map(|w| w.weather).collect::<Vec<u32>>());
        // The player's Improved Weather tweak: after a short fast travel nothing rolls,
        // the hours it took and a new region alike, and the weather shown stays
        // [design: docs/design/tweaks.md].
        if self.keep_once && self.clock_seen {
            self.keep_once = false;
            self.rolled_for = Some(key);
            self.hour_index = Some(self.hour_index_now());
            self.pick = self.weather.form_id;
            info!("weather: kept through a short fast travel (tweak)");
            return;
        }
        let mut why = None;
        if self.rolled_for.as_ref() != Some(&key) {
            why = Some(match &self.rolled_for {
                None => "at the start",
                Some((s, _)) if *s != src && src.is_some() => "on entering the region",
                Some((s, _)) if *s != src => "on leaving a weather region",
                _ => "as the weathers open to it changed",
            });
            if let Some(p) = self.resume.take().filter(|p| key.1.contains(p)) {
                self.pick = p;
                self.rolled_for = Some(key.clone());
                why = None;
                info!("weather: {} kept from the saved game ({})", self.name_of(p), self.list().1);
            }
        }
        let (source, idx) = self.hour_index_now();
        if why.is_none() && self.climate.volatility > 0 {
            if let Some((_, prev)) = self.hour_index.filter(|&(s, p)| s == source && idx > p) {
                for _ in prev..idx.min(prev + 24) {
                    if roll_due(self.climate.volatility, next_unit(&mut self.rng)) {
                        why = Some("by the climate's volatility");
                        break;
                    }
                }
            }
        }
        self.hour_index = Some((source, idx));
        if let Some(why) = why {
            let u = next_unit(&mut self.rng);
            if let Some(p) = roll(&el, u) {
                self.pick = p;
                self.rolls += 1;
                let total: i32 = el.iter().map(|w| w.chance.max(0)).sum();
                let chance = el.iter().find(|w| w.weather == p).map_or(0, |w| w.chance);
                info!(
                    "weather roll: {} ({chance} of {total} among {} eligible) from {} {why}, at {:02}:{:02}",
                    self.name_of(p),
                    el.len(),
                    self.list().1,
                    real_hour as u32 % 24,
                    (real_hour.fract() * 60.0) as u32
                );
            }
            self.rolled_for = Some(key);
        }
        if let Some(sw) = self.script {
            if sw.hold || sw.roll == self.rolls {
                return;
            }
            self.script = None;
            info!("weather: the climate takes over from the script's weather");
        }
        let pick = self.pick;
        if pick == self.weather.form_id {
            if instant {
                // A fade to the pick ended at once: the game's as main; the drawn one's end is
                // counted as a change at once, so the clouds snap with the sky
                // ([`Self::finish_look_fade`], #5492).
                self.prev = None;
                self.fade = 1.0;
                self.finish_look_fade();
                self.look.fade = 1.0;
            }
            return;
        }
        if let Some(next) = self.weather_by_id(pick) {
            self.switch_to(next, instant);
        }
    }

    /// A weather of the lists by FormID.
    fn weather_by_id(&self, id: u32) -> Option<Weather> {
        self.choices.iter().chain(self.regions.iter().flat_map(|r| &r.choices)).find(|c| c.weather.form_id == id).map(|c| c.weather.clone())
    }

    fn name_of(&self, id: u32) -> String {
        match self.choices.iter().chain(self.regions.iter().flat_map(|r| &r.choices)).find(|c| c.weather.form_id == id) {
            Some(c) => c.weather.edid.clone().unwrap_or_else(|| format!("{id:08X}")),
            None => format!("{id:08X}"),
        }
    }

    /// Show `w`: a fade from the weather shown, or at once. A change while a fade is under
    /// way starts from what the screen shows: back to the weather fading out, the fade
    /// turns round where it stands; to a third one, it fades from whichever of the two
    /// shows more (crossing a region's edge and back mid-fade jumped the whole way).
    fn switch_to(&mut self, w: Weather, instant: bool) {
        let h = self.real_hour();
        self.fade_to(w, instant);
        info!("weather: {} at {:02}:{:02}", self.weather.edid.as_deref().unwrap_or("?"), h as u32, (h.fract() * 60.0) as u32);
        self.changed = true;
    }

    /// Make `w` the weather and set the fade to it ([`SkyState::switch_to`]). The game's fade and
    /// the drawn one ([`Look`]) take the change by the same rules ([`fade_change`]), each on its
    /// own fraction: in a stretched fade the two stand apart, so a third weather may take a
    /// different outgoing weather for each, and the picture jump as on main [design, #5492: the pull request author's decisions, 15 Dec 2026, after the maintainer's decision on #8079].
    /// The game's fade is never stretched.
    fn fade_to(&mut self, w: Weather, instant: bool) {
        // A change in the second the drawn fade eases to the game's ends the ease: the drawn fade
        // takes the game's first, so with the row off the two stay the same [design, #5492: the pull request author's decisions, 15 Dec 2026, after the maintainer's decision on #8079].
        self.end_catch_up();
        let old = std::mem::replace(&mut self.weather, w);
        let to = self.weather.form_id;
        (self.prev, self.fade, _) = fade_change(self.prev.take(), self.fade, &old, to, instant);
        // A drawn fade turned round where it stands keeps its stretch (and so its curve, which a
        // turn leaves continuous); one from the start takes the stretch in force now, and keeps it
        // to its end ([`Look::stretched`]).
        self.look.change(&old, to, instant, self.stretch_ready);
        if instant {
            self.instant_changes = self.instant_changes.wrapping_add(1);
        } else {
            // The drawn rain's moment is the new fade's (or the turned one's) to find again.
            self.note_look_precipitation();
        }
    }

    /// End the drawn fade under way at once (ForceWeather to the weather fading in under a
    /// lengthened drawn fade, a jump of the clock), counted as an instant change so the clouds
    /// snap with the sky. The game's fade is the caller's.
    fn finish_look_fade(&mut self) {
        if self.look.finish() {
            self.changed = true;
            self.instant_changes = self.instant_changes.wrapping_add(1);
        }
    }

    #[cfg(feature = "test-support")]
    pub fn fade_to_for_test(&mut self, weather: Weather, instant: bool) {
        self.fade_to(weather, instant);
    }

    /// Test aid: put the game's fade and the drawn one at `prev` and `fade` together, as a fixture
    /// that sets `prev` and `fade` would have before the two were split (#5492).
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_fade_both(&mut self, prev: Option<Weather>, fade: f32) {
        (self.look.prev, self.look.fade) = (prev.clone(), fade);
        (self.prev, self.fade) = (prev, fade);
    }

    /// The game's TimeScale in force (game seconds per real second): the game's own under
    /// `--play`, else [`DEFAULT_TIME_SCALE`]. The time-lapse (`--time-scale`) keeps it too: its
    /// fast clock is game time, and the 90 real seconds of a stretched fade would be many game
    /// hours of it, a fade spanning days of a recording [design, #5492].
    pub fn time_scale_now(&self) -> f32 {
        self.game_time_scale.unwrap_or(DEFAULT_TIME_SCALE)
    }

    /// The game hours the drawn fade to the weather shown takes ([`fade_length_hours`]): a
    /// script's override, else the weather's own, lengthened by 90 real seconds at
    /// [`Self::time_scale_now`] while [`Look::stretched`]. The game's fade takes the same
    /// without the stretch ([`Self::advance_fade`]).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn look_fade_length_hours(&self) -> f32 {
        fade_length_hours(&self.weather, self.weather_visual_overrides.transition_seconds, self.look.stretched, self.time_scale_now())
    }

    /// The drawn fade under way is lengthened: stretched ([`Look::stretched`]) and with no
    /// script's transition time, which is taken as asked ([`fade_length_hours`]). The cloud terms
    /// take the shaped path only then (cloud_archetypes.rs `fade_curve_for`): on a script's 10 s
    /// fade the shaped clouds trailed the sky [design, #5492]. So too the drawn rain's one moment
    /// (the precipitation, the ripples, the outgoing rain), the lightning drawn waiting for the
    /// rain, the ground haze's blend and ForceWeather ending the drawn fade: a fade of a script's
    /// length keeps main's rules. The game's fade is never lengthened.
    pub fn look_lengthened(&self) -> bool {
        self.look.lengthened(self.weather_visual_overrides.transition_seconds)
    }

    /// The log's words for where [`Self::look_fade_length_hours`] comes from.
    fn fade_length_reason(&self) -> String {
        match (self.weather_visual_overrides.transition_seconds, self.look.stretched) {
            (Some(_), _) => "a script's transition time".to_string(),
            (None, true) => format!("the weather's own {:.4}, lengthened by 90 real seconds while the archetype clouds are drawn", self.weather.transition_hours()),
            (None, false) => "the weather's own".to_string(),
        }
    }

    /// A script's weather (SetWeather fades to it, ForceWeather is `instant`), held
    /// against the weather system with `hold` until [`SkyState::release_script_weather`].
    pub fn script_weather(&mut self, w: Weather, adapters: [Option<Adapter>; 6], instant: bool, hold: bool) {
        self.adapters.entry(w.form_id).or_insert(adapters);
        self.script = Some(ScriptWeather { hold, roll: self.rolls });
        info!(
            "weather: {} by a script ({}{})",
            w.edid.as_deref().unwrap_or("?"),
            if instant { "at once" } else { "fading in" },
            if hold { ", held until released" } else { "" }
        );
        if w.form_id == self.weather.form_id {
            // ForceWeather to the weather already fading in: the game's fade goes on, as main
            // (which returned here). A lengthened drawn fade ends at once (a minute and a half of it
            // left running would be no ForceWeather), counted so the clouds snap with it; a drawn
            // fade not lengthened goes on with the game's [design, #5492: the pull request author's decisions, 15 Dec 2026, after the maintainer's decision on #8079].
            if instant && self.look_lengthened() {
                self.finish_look_fade();
            }
            return;
        }
        self.fade_to(w, instant);
        self.changed = true;
    }

    /// ReleaseWeatherOverride: a weather a script holds (the override flag) ends, and the
    /// climate's (or region's) pick shows again, fading in [documented: GECK wiki
    /// ReleaseWeatherOverride, "resume normal dynamic operation"; observed: the original
    /// changed back within 30 loops, capture o36f_weather2_6097]. A script's weather that
    /// was never held is left as it is: the original kept NVHooverDamWeather, forced
    /// without the flag, 2.3 game hours after a release; it gives way at the weather
    /// system's next roll (a MoveTo into another region ended it) [observed: same capture,
    /// world.md §6 "Choosing a weather", #6097].
    pub fn release_script_weather(&mut self) {
        match self.script {
            Some(sw) if !sw.hold => {
                info!("weather: a script releases the weather, which is not held: it stays until the next roll");
                return;
            }
            Some(_) => {
                self.script = None;
                info!("weather: a script releases its weather");
            }
            None => {}
        }
        self.follow_climate(false);
    }

    /// Light a lightning flash adds now (linear RGB; zero when none).
    pub fn set_flash(&mut self, flash: [f32; 3]) {
        if flash != self.flash {
            self.flash = flash;
            self.changed = true;
        }
    }

    /// The weather shown is rainy (WTHR DATA) and its change is over (IsRaining): the game's fade,
    /// as main, whatever is drawn; under a stretched drawn fade scripts may say rain up to 90 s
    /// before the picture shows it [design, #5492: the pull request author's decisions, 15 Dec 2026, after the maintainer's decision on #8079].
    pub fn raining(&self) -> bool {
        self.weather.rainy && self.prev.is_none()
    }

    /// Under a lengthened drawn fade, the weather fading out on screen is rainy and its rain still
    /// falls: the drawn fade is short of its precipitation "end fade out" share, where `weather_fx`
    /// stops that rain (`fade_share_on`, `Role::Outgoing`). So under the stretch the drawn rain's
    /// end is one moment: the rain and the ripples stop together; not lengthened, the ripples stop
    /// from the fade's start, as before. The scripts' IsRaining keeps main's rule ([`Self::raining`])
    /// [design, #5492].
    pub fn look_outgoing_rain_falls(&self) -> bool {
        self.look_lengthened() && self.look.prev.as_ref().is_some_and(|p| p.rainy && self.look.fade < f32::from(p.precipitation_fade.1) / 255.0)
    }

    /// Latch [`Look::precipitation_begun`] once a lengthened drawn fade has crossed the shown
    /// weather's precipitation share (after every move of the drawn fade and at its start).
    fn note_look_precipitation(&mut self) {
        let share = self.precipitation_share();
        self.look.note_precipitation(share, self.weather_visual_overrides.transition_seconds);
    }

    /// The share of the fade at which the shown weather's precipitation begins (its WTHR
    /// "precipitation begin fade in" byte over 255; `weather_fx::fade_share_on`).
    pub fn precipitation_share(&self) -> f32 {
        f32::from(self.weather.precipitation_fade.0) / 255.0
    }

    /// Rain falls on the water now (ripples.rs), by the drawn fade: the shown weather is rainy, from
    /// the fade's start as before, or under the stretch from [`Look::precipitation_begun`]. Under
    /// the stretch also while the outgoing weather's rain falls ([`Self::look_outgoing_rain_falls`])
    /// [design, #5492].
    pub fn rain_on_water(&self) -> bool {
        (self.weather.rainy && (!self.look_lengthened() || self.look.precipitation_begun())) || self.look_outgoing_rain_falls()
    }

    /// Set the hour; `instant` skips weather fades (a jump rather than time passing).
    pub fn set_hour(&mut self, hour: f32, instant: bool) {
        self.hour = hour.rem_euclid(24.0);
        self.sun_hour = None;
        (self.clock_ahead, self.look.fade_given) = (0.0, 0.0);
        self.follow_climate(instant);
        self.changed = true;
    }

    /// Whether a temporary live-tool time-of-day preview override is active [design, #7524].
    pub fn is_previewing_hour(&self) -> bool {
        self.preview_clock.is_some()
    }

    /// The original outdoor hour saved when the active temporary preview began, if any.
    pub fn preview_saved_hour(&self) -> Option<f32> {
        self.preview_clock.map(|c| c.hour)
    }

    /// The real (non-preview) game hour: the saved clock hour while a live tool previews
    /// another time of day, or [`Self::hour`] otherwise [design, #7524]. Non-visual
    /// observers (Code Mods weather ticks, cloud atmosphere jump tracking, worldspace
    /// rebuilds) read this so preview scrubbing never perturbs simulation state.
    pub fn real_hour(&self) -> f32 {
        self.preview_clock.map_or(self.hour, |c| c.hour)
    }

    /// Carry the real (non-preview) clock state from `from` onto a rebuilt [`SkyState`]
    /// (`worldspace.rs::carry_sky`) [design, #7524].
    pub fn carry_clock_from(&mut self, from: &SkyState) {
        self.clock_running = from.preview_clock.map_or(from.clock_running, |c| c.clock_running);
        if self.hour == from.real_hour() {
            self.sun_hour = from.preview_clock.map_or(from.sun_hour, |c| c.sun_hour);
        }
        // The game's clock as it stood, so a rebuild moves it by nothing [design, #7797].
        self.day_clock = from.day_clock;
        self.days_at_step = from.days_at_step;
    }

    /// `--play` (`sky_follows_game`): note the game's calendar, read from the simulation's
    /// world `world` (`fnv_sim::World::instance_id`), for [`Self::clock_hours`]: the date's
    /// [`calendar_day_count`] * 24 plus GameHour, so the same moment of a game gives the same
    /// clock in any session [design, #7797]. GameHour is taken as `FineClock::advance` (the
    /// clock of every frame) takes it: as stored, also outside 0..24 (a script can write 25 at
    /// 23:00, and the date rolls only at the next advance; -1 counts up to 0 with no roll), so
    /// the clock runs on through both; a GameHour that is not finite counts as 0, as there. A
    /// part beyond ±1e7 (only an absurd value a script wrote) is not noted, and the clock holds.
    pub fn note_calendar(&mut self, c: &fnv_sim::clock::Calendar, world: u64) {
        const LIMIT: i64 = 10_000_000;
        let (year, month, day) = (c.year as i64, c.month as i64, c.day as i64);
        let hour = if c.hour.is_finite() { f64::from(c.hour) } else { 0.0 };
        if [year, month, day].iter().any(|v| v.unsigned_abs() > LIMIT as u64) || hour.abs() > LIMIT as f64 {
            return;
        }
        self.day_clock = Some(DayClock { world, hours: calendar_day_count(year, month, day) * 24.0 + hour });
    }

    /// The game clock in hours for the clouds' time jumps (cloud_archetypes.rs
    /// `advance_cloud_atmosphere`), the climate's volatility hour ([`Self::follow_climate`])
    /// and the code mods' weather tick (codemod_anim.rs `weather_clock_quantum`): continuous through noon and midnight in ordinary play, a
    /// step for a wait, a sleep, a fast travel or a script setting the clock. From the noted
    /// calendar ([`Self::note_calendar`]); before any note (and in the time-lapse, whose clock,
    /// `update_sky`, turns `days_passed` at midnight itself) `days_passed` * 24 plus the hour
    /// [design, #7797].
    pub fn clock_hours(&self) -> f64 {
        self.day_clock.map_or_else(|| f64::from(self.days_passed) * 24.0 + f64::from(self.real_hour()), |d| d.hours)
    }

    /// Which clock [`Self::clock_hours`] reads: `None` for `days_passed` * 24 plus the hour,
    /// else the simulation world the calendar was noted from. Clocks of two sources are not
    /// compared (cloud_archetypes.rs `CloudAtmosphereState::follow_clock_source`): the first
    /// note, and a restored save, whose globals arrive in a new world under the loading screen
    /// (nvf-play script.rs `restore_save`), are no time jump [design, #7797].
    pub fn clock_source(&self) -> Option<u64> {
        self.day_clock.map(|d| d.world)
    }

    /// The clock the clouds' day keys follow (cloud_archetypes.rs `sky_cloud_day`), in days: once
    /// the calendar is noted ([`Self::note_calendar`]), [`Self::clock_hours`] over 24, the date's
    /// [`calendar_day_count`] plus the hour over 24, so a date is given the same number in any
    /// session and save; otherwise the whole part of `days_passed` plus the real hour over 24 (not a
    /// time-of-day preview), as [`Self::clock_hours`] reads it,
    /// which the time-lapse clock (`update_sky`) turns at midnight itself [design]. Continuous
    /// where [`Self::clock_hours`] is (an hour a script wrote outside 0..24 included).
    pub fn cloud_day_clock(&self) -> f64 {
        match self.day_clock {
            Some(_) => self.clock_hours() / 24.0,
            None => f64::from(self.days_passed).floor() + f64::from(self.real_hour()) / 24.0,
        }
    }

    /// The whole game hour the climate's volatility counts ([`Self::clock_hours`], which runs
    /// on through noon and midnight) and the clock's source [design, #7924].
    fn hour_index_now(&self) -> (Option<u64>, i64) {
        (self.clock_source(), self.clock_hours().floor() as i64)
    }

    /// Temporarily preview `hour` outdoors without rolling weather, advancing `days_passed`,
    /// or mutating the game simulation clock (`sky_follows_game` skips syncing while active)
    /// [design, #7524]. Returns `false` indoors or on non-finite input.
    pub fn set_preview_hour(&mut self, hour: f32) -> bool {
        if self.interior.is_some() || !hour.is_finite() {
            return false;
        }
        if self.preview_clock.is_none() {
            self.preview_clock = Some(PreviewClock { hour: self.hour, sun_hour: self.sun_hour, clock_running: self.clock_running });
            self.clock_running = false;
        }
        self.hour = hour.rem_euclid(24.0);
        self.sun_hour = None;
        self.changed = true;
        true
    }

    /// End any temporary time-of-day preview and restore the saved `(hour, sun_hour,
    /// clock_running)` [design, #7524]. Returns the restored hour if a preview was active.
    pub fn clear_preview_hour(&mut self) -> Option<f32> {
        let saved = self.preview_clock.take()?;
        self.hour = saved.hour;
        self.sun_hour = saved.sun_hour;
        self.clock_running = saved.clock_running;
        self.changed = true;
        Some(saved.hour)
    }

    /// Keep the weather through the next change the sky would make (the Improved Weather
    /// tweak's short trip).
    pub fn keep_weather_once(&mut self) {
        self.keep_once = true;
    }

    /// `--play`: the sky shows the game's time of day (GameHour, which the simulation
    /// advances at TimeScale). Steps of half a game minute, so the weather is not
    /// re-evaluated every frame. The fades' clock steps take the transition time in the sky now
    /// ([`Self::follow_game_clock_with`]). The play loop calls that one; this is the tests' and the
    /// tools' way.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn follow_game_clock(&mut self, hour: f32, days_passed: f32) {
        self.follow_game_clock_with(hour, days_passed, self.weather_visual_overrides.transition_seconds);
    }

    /// [`Self::follow_game_clock`], the clock's steps of both fades at the transition time
    /// `step_transition` (a script's SetWeatherTransitionTimeOverride, real seconds; `None`: the
    /// weathers' own). The play loop passes the one synced before this frame's chain, as main's
    /// chain order gave the clock (main.rs `sky_follows_game`), so a script pass that sets or
    /// clears a transition time times the fades from the next frame, as on main; the decisions
    /// taken when a weather changes (the drawn fade lengthened, its rain latched, ForceWeather) read
    /// the time in the sky now [design, #5492].
    pub fn follow_game_clock_with(&mut self, hour: f32, days_passed: f32, step_transition: Option<f32>) {
        self.clock_seen = true;
        let h_now = hour.rem_euclid(24.0);
        let day = days_passed.floor();
        let ahead = (hour - self.hour).rem_euclid(24.0);
        // The hours GameDaysPassed moved since the sky's last step: its whole part turns at
        // the hour the game began while the hour wraps at midnight, so without the last
        // step's GameDaysPassed (`days_at_step`) the two are added [design, #7924].
        let total_forward = self.days_at_step.map_or((day - self.days_passed) * 24.0 + (h_now - self.hour), |at| (days_passed - at) * 24.0);
        // An exact whole-day wait (24h, 48h, ...) repeats `GameHour` so `ahead < 1/120`
        // even though GameDaysPassed advanced by >= 1 full day [design, #5483].
        let whole_day_wait = ahead < 1.0 / 120.0 && total_forward >= 24.0 - 1.0 / 120.0;
        // While the volume is drawn the drawn fade ([`Look`]) also moves between the steps, by the
        // interval since the last clock reading, so the cloud field and its cached sunlight move
        // together. The game's fade takes the steps alone, as with the volume off, so
        // GetCurrentWeatherPercent reads the same with the rows on and off (main moved the game's
        // fade between the steps too) [design, #5492: the pull request author's decisions, 15 Dec 2026, after the maintainer's decision on #8079].
        if ahead < 1.0 / 120.0 && !whole_day_wait {
            let give = (ahead - self.clock_ahead).min(ahead - self.look.fade_given);
            if self.smooth_fade && give > 0.0 && self.look.catch_up.is_none() {
                self.look.fade_given += give;
                self.advance_look_with(give, step_transition);
            }
            self.clock_ahead = ahead;
        }
        if whole_day_wait {
            self.days_passed = day;
            self.days_at_step = Some(days_passed);
            self.advance_fade_with(total_forward.max(0.0), step_transition);
            self.advance_look_skipped((total_forward - self.look.fade_given).max(0.0), step_transition);
            self.set_hour(hour, true);
        } else if (1.0 / 120.0..12.0).contains(&ahead) {
            self.days_passed = day;
            self.days_at_step = Some(days_passed);
            // The game's fade at its own rate, as main. The drawn one: a wait, a sleep or a fast
            // travel skips time at the weather's own rate; the half-minute steps of play are
            // watched, at the stretched one.
            self.advance_fade_with(ahead, step_transition);
            // Skipped or watched by the clock's step itself, not by what smooth readings left of it.
            let hours = (ahead - self.look.fade_given).max(0.0);
            if ahead >= fade_skip_hours(self.time_scale_now()) {
                self.advance_look_skipped(hours, step_transition);
            } else {
                self.advance_look_with(hours, step_transition);
            }
            self.set_hour(hour, false);
        } else if ahead >= 12.0 {
            // The game's clock was set back (or far on): a jump, not time passing.
            self.days_passed = day;
            self.days_at_step = Some(days_passed);
            self.set_hour(hour, true);
        }
        // Between the steps the sun light still moves with the clock (`sun_hour`).
        let ahead = (hour - self.hour).rem_euclid(24.0);
        self.sun_hour = (ahead < 1.0 / 120.0).then_some(h_now);
    }

    /// The hour the sun light's direction is taken from: the game clock's own between the
    /// sky's half-minute steps, otherwise the sky's.
    pub fn sun_light_hour(&self) -> f32 {
        self.sun_hour.unwrap_or(self.hour)
    }

    /// Direction towards the sun light, in Bevy's axes (also below the horizon), from
    /// [`Self::sun_light_hour`]: what `update_sky` hands [`aim_sun`].
    pub fn sun_light_dir(&self) -> Vec3 {
        if let Some(dir) = self.codemod_override.as_deref().and_then(|o| o.sun_direction_game) {
            return game_to_bevy().rotation * Vec3::from_array(dir);
        }
        game_to_bevy().rotation * Vec3::from_array(sun_direction(&self.climate, self.sun_light_hour(), SUN_SOUTH))
    }

    /// Sun elevation above the horizon in degrees at [`Self::sun_light_hour`].
    pub fn sun_light_elevation(&self) -> f32 {
        self.sun_elevation_at(self.sun_light_hour())
    }

    /// Physical lighting's gain on the directional light as `update_sky` sets it now
    /// ([`physical_directional_gain`]): the interior's, else the sun's or the moon's by
    /// whether [`Self::sun_light_dir`] is above the horizon, the test [`aim_sun`] makes.
    pub fn physical_directional_gain(&self) -> f32 {
        physical_directional_gain(self.interior.is_some(), self.sun_light_dir().y >= 0.0)
    }

    /// Advance the game's weather fade by `hours` of game time at the weather's own rate or a
    /// script's transition time, as main: never stretched, whatever is drawn [design, #5492].
    pub fn advance_fade(&mut self, hours: f32) {
        self.advance_fade_with(hours, self.weather_visual_overrides.transition_seconds);
    }

    /// [`Self::advance_fade`] at the transition time `transition` ([`Self::follow_game_clock_with`]).
    fn advance_fade_with(&mut self, hours: f32, transition: Option<f32>) {
        if self.prev.is_some() {
            let length = fade_length_hours(&self.weather, transition, false, self.time_scale_now());
            self.fade = if length > 0.0 { (self.fade + hours / length).min(1.0) } else { 1.0 };
            if self.fade >= 1.0 {
                self.prev = None;
            }
            self.changed = true;
        }
    }

    /// Advance the drawn weather fade ([`Look`]) by `hours` of game time that were watched, at the
    /// rate of [`Self::look_fade_length_hours`] now: a turn of [`Look::stretched`], a script's
    /// override or a TimeScale change keeps the fraction and changes only the rate. A stretched
    /// fade's length is logged at its first step and again whenever it changes, so the line names
    /// the length really applied (a script setting an override and a weather in one frame
    /// included); a fade never stretched logs nothing, as before [design, #5492]. Still while it
    /// catches up with the game's ([`Look::catch_up`]).
    pub fn advance_look(&mut self, hours: f32) {
        self.advance_look_with(hours, self.weather_visual_overrides.transition_seconds);
    }

    /// [`Self::advance_look`] at the transition time `transition` ([`Self::follow_game_clock_with`]).
    fn advance_look_with(&mut self, hours: f32, transition: Option<f32>) {
        if self.look.prev.is_none() || self.look.catch_up.is_some() {
            return;
        }
        let length = fade_length_hours(&self.weather, transition, self.look.stretched, self.time_scale_now());
        if self.look.length_logged != Some(length) && (self.look.stretched || self.look.length_logged.is_some()) {
            let real = fade_length_words(length, self.time_scale_now());
            match self.look.length_logged {
                None => info!("weather: the drawn fade takes {length:.4} game hours, {real} ({})", self.fade_length_reason()),
                Some(_) => info!("weather: the drawn fade under way, {:.0} % done, now takes {length:.4} game hours, {real} ({})", self.look.fade * 100.0, self.fade_length_reason()),
            }
            self.look.length_logged = Some(length);
        }
        self.advance_look_over(hours, length);
    }

    /// Advance the drawn fade by `hours` of game time skipped (a wait, a sleep, a fast travel:
    /// [`fade_skip_hours`] or more in one step) at the weather's own rate, as the game's: the 90 s
    /// of the stretch are for watching, so a wait or a trip longer than the record's fade still
    /// ends it [design, #5492].
    /// A skip in the second the drawn fade eases to the game's ([`Look::catch_up`]) ends the ease
    /// instead: the screen is away for a wait, a sleep or a trip, and the drawn fade takes the
    /// game's, which the skip has moved already [design, #5492: the pull request author's decisions, 15 Dec 2026, after the maintainer's decision on #8079].
    fn advance_look_skipped(&mut self, hours: f32, transition: Option<f32>) {
        if self.look.catch_up.is_some() {
            self.end_catch_up();
        } else if self.look.prev.is_some() {
            let length = fade_length_hours(&self.weather, transition, false, self.time_scale_now());
            self.advance_look_over(hours, length);
        }
    }

    fn advance_look_over(&mut self, hours: f32, length: f32) {
        let name = |w: &Weather| w.edid.clone().unwrap_or_else(|| format!("{:08X}", w.form_id));
        // The outgoing weather's release, for placing what the clouds do at a stretched fade's
        // end (#5492).
        let released = self.look.prev.as_ref().filter(|_| self.look.stretched).map(name);
        self.look.advance_over(hours, length);
        if let (None, Some(p)) = (&self.look.prev, released) {
            info!("weather: the stretched drawn fade to {} is over, {p} released", name(&self.weather));
        }
        self.note_look_precipitation();
        self.changed = true;
    }

    /// The time-lapse clock's step (`update_sky`, `--time-scale`): `real_secs` of real time at
    /// [`Self::time_scale`] game hours a second moves the hour and both fades.
    pub fn time_lapse_step(&mut self, real_secs: f32) {
        self.clock_seen = true;
        let dt = real_secs * self.time_scale;
        let h = self.hour + dt;
        if h >= 24.0 {
            self.days_passed += (h / 24.0).floor();
        }
        self.advance_fade(dt);
        self.advance_look(dt);
        self.set_hour(h, false);
    }

    /// End a catch-up under way ([`Look::catch_up`]) at once: the drawn fade takes the game's to the
    /// bit. Nothing when none is under way.
    fn end_catch_up(&mut self) {
        if self.look.catch_up.is_some() {
            (self.look.prev, self.look.fade) = (self.prev.clone(), self.fade);
            (self.look.latched, self.look.length_logged, self.look.fade_given, self.look.catch_up) = (false, None, 0.0, None);
            self.changed = true;
        }
    }

    /// The Volumetric clouds row is off and the drawn fade differs from the game's ([`fade_cadence`]):
    /// ease the drawn fade to the game's over [`LOOK_CATCH_UP_SECS`], `dt` real seconds at a time,
    /// with no snap and no change counted at once [design, #5492: the pull request author's decisions, 15 Dec 2026, after the maintainer's decision on #8079].
    /// Possible without a jump while both fade from the same weather (the drawn fraction eases to
    /// the game's) and while only the drawn one fades (to 1); a drawn fade already over is left
    /// settled, never eased back towards the game's outgoing weather. When they fade from different weathers
    /// (a third weather taken in a stretched fade, each by its own fraction) no single drawn fade
    /// leads from one to the other without a jump: the drawn fade then goes on by itself at the
    /// weather's own rate, and the two meet when both are over [design, #5492: the pull request
    /// author's decision, 15 Dec 2026].
    pub fn catch_up_look(&mut self, dt: f32) {
        let Some(left) = self.look.catch_up else { return };
        let target = match (&self.look.prev, &self.prev) {
            (Some(l), Some(g)) if l.form_id == g.form_id => self.fade,
            (Some(_), None) => 1.0,
            // The drawn fade over (a skip, ForceWeather): settled, nothing to ease back.
            (None, _) => {
                self.look.catch_up = None;
                return;
            }
            (Some(_), Some(_)) => {
                info!("weather: the row is off and the drawn fade, from another weather than the game's, goes on by itself");
                self.look.catch_up = None;
                return;
            }
        };
        if dt >= left || left <= 0.0 || !dt.is_finite() {
            // Caught up: the game's fade to the bit from here on.
            self.end_catch_up();
        } else {
            let step = if dt > 0.0 { dt / left } else { 0.0 };
            self.look.fade += (target - self.look.fade) * step;
            self.look.catch_up = Some(left - dt);
        }
        self.changed = true;
    }

    /// Every colour type now as stored (0..255), for GetCurrentSkyColor
    /// (`fnv_extender::nvse_jg9`).
    pub fn all_color_bytes(&self) -> [[f32; 3]; 10] {
        use fnv_world::sky::ColorType::*;
        [SkyUpper, Fog, Unused, Ambient, Sunlight, Sun, Stars, SkyLower, Horizon, EffectLighting].map(|t| self.color_bytes(t))
    }

    /// A weather colour at the current hour, blended across a weather fade, with any
    /// live session `SetWeatherRGBColor` overrides applied.
    pub fn color(&self, ty: ColorType) -> [f32; 3] {
        if let Some(ov) = self.codemod_override.as_deref() {
            let overridden = match ty {
                ColorType::SkyUpper => ov.sky_zenith,
                ColorType::Horizon => ov.sky_horizon,
                ColorType::SkyLower => ov.sky_lower,
                ColorType::Sun => ov.sun_color,
                ColorType::Ambient => ov.ambient_color,
                ColorType::Sunlight => ov.directional_color,
                ColorType::Fog => ov.fog_color,
                _ => None,
            };
            if let Some(rgb) = overridden {
                return rgb;
            }
        }
        self.color_at(ty, self.hour)
    }

    /// Weather color at `hour` as drawn (the drawn fade, [`Look`]), including weather session
    /// overrides but excluding the current Code Mod layer. This also supplies the time-sampled sky
    /// lookup.
    pub fn color_at(&self, ty: ColorType, hour: f32) -> [f32; 3] {
        self.color_at_by(ty, hour, self.look.prev.as_ref(), self.look.fade)
    }

    /// The weather colour now by the game's fade, with no Code Mod layer: the Code Mods' fold
    /// starts from it, as from what a mod reads (codemod_weather.rs `VanillaWeatherBase`) [design, #5492: the pull request author's decisions, 15 Dec 2026, after the maintainer's decision on #8079].
    pub fn game_color(&self, ty: ColorType) -> [f32; 3] {
        self.color_at_by(ty, self.hour, self.prev.as_ref(), self.fade)
    }

    /// [`Self::color_at`] across the fade from `prev` at `fade`.
    fn color_at_by(&self, ty: ColorType, hour: f32, prev: Option<&Weather>, fade: f32) -> [f32; 3] {
        let of = |w: &Weather| w.color_with(&self.climate, ty, hour, self.weather_visual_overrides.colors.get(&w.form_id));
        let cur = of(&self.weather);
        match prev {
            Some(p) => {
                let old = of(p);
                std::array::from_fn(|i| old[i] + (cur[i] - old[i]) * fade)
            }
            None => cur,
        }
    }

    /// A colour type now as stored (0..255 per channel, blended on the bytes;
    /// `fnv_world::sky::Weather::color_bytes`), blended across the game's weather fade (never the
    /// drawn one: the stealth light and GetCurrentSkyColor are the game's, and may run up to 90 s
    /// ahead of the stretched picture [design, #5492: the pull request author's decisions, 15 Dec 2026, after the maintainer's decision on #8079]), with any
    /// live session `SetWeatherRGBColor` overrides applied. Reads [`Self::real_hour`] so
    /// gameplay stealth detection and script `GetCurrentSkyColor` queries stay isolated from
    /// a live tool's temporary time-of-day preview [design, #7524].
    pub fn color_bytes(&self, ty: ColorType) -> [f32; 3] {
        let hour = self.real_hour();
        let of = |w: &Weather| w.color_bytes_with(&self.climate, ty, hour, self.weather_visual_overrides.colors.get(&w.form_id));
        let cur = of(&self.weather);
        match &self.prev {
            Some(p) => {
                let old = of(p);
                std::array::from_fn(|i| old[i] + (cur[i] - old[i]) * self.fade)
            }
            None => cur,
        }
    }

    /// Cloud layer `layer`'s colour for `w` at the current hour, with any live session
    /// `SetWeatherRGBColor` type-2 (`PNAM`) overrides applied.
    pub fn cloud_color_for(&self, w: &Weather, layer: usize) -> [f32; 3] {
        if let Some(tint) = self.codemod_override.as_deref().and_then(|o| o.cloud_tint) {
            return tint;
        }
        w.cloud_color_with(&self.climate, layer, self.hour, self.weather_visual_overrides.cloud_colors.get(&w.form_id))
    }

    /// Effective per-time-of-day image-space adapters for weather `weather_id`: authored
    /// `0IAD..5IAD` overlaid with any live session `SetWeatherImageSpaceMod` overrides.
    fn adapters_for(&self, weather_id: u32) -> [Option<Adapter>; 6] {
        let mut out = self.adapters.get(&weather_id).copied().unwrap_or([None; 6]);
        if let Some(ov) = self.weather_visual_overrides.adapters.get(&weather_id) {
            for (dst, val) in out.iter_mut().zip(ov) {
                if let Some(adapter) = val {
                    *dst = *adapter;
                }
            }
        }
        out
    }

    /// The image-space grade now: the base image space with the weather's adapters for
    /// the time of day, blended across a weather fade; none indoors yet [interim].
    pub fn cinematic(&self) -> Cinematic {
        if !self.grade {
            return Cinematic::default();
        }
        if self.interior.is_some() {
            return self.interior_grade.unwrap_or_default();
        }
        let Some(base) = self.image_space else { return Cinematic::default() };
        let at = |w: &Weather| {
            let adapters = self.adapters_for(w.form_id);
            cinematic_at(&base, &adapters, &self.climate, self.hour)
        };
        let cur = at(&self.weather);
        match &self.look.prev {
            Some(p) => at(p).lerp(&cur, self.look.fade),
            None => cur,
        }
    }

    /// How strong the outdoor sun and moon are against the Mojave's at this hour: the
    /// image space's Sunlight Dimmer with the weather's adapters, blended like the grade
    /// and across a weather fade, over the dimmer the Mojave's lighting was fitted under
    /// (`fnv_world::imagespace::sun_scale`; world.md §6). 1 without an image space. Kept
    /// when the grade is switched off: it is light, not a colour grade.
    pub fn sun_scale(&self) -> f32 {
        let Some(base) = self.image_space else { return 1.0 };
        let at = |w: &Weather| {
            let adapters = self.adapters_for(w.form_id);
            cinematic_at(&base, &adapters, &self.climate, self.hour).hdr.v[fnv_world::imagespace::HDR_SUNLIGHT_DIMMER]
        };
        let cur = at(&self.weather);
        let dimmer = match &self.look.prev {
            Some(p) => at(p) + (cur - at(p)) * self.look.fade,
            None => cur,
        };
        fnv_world::imagespace::sun_scale(dimmer, &self.climate, self.hour)
    }

    /// Fog near, far and strength (0..1) as drawn: [`Self::fog_by`] across the drawn fade
    /// ([`Look`]).
    pub fn fog(&self) -> Option<(f32, f32, f32)> {
        self.fog_by(self.look.prev.as_ref(), self.look.fade)
    }

    /// [`Self::fog`] across the game's fade: what a Code Mod reads (the weather snapshot's fog,
    /// the fold's base; codemod_weather.rs) [design, #5492: the pull request author's decisions, 15 Dec 2026, after the maintainer's decision on #8079].
    pub fn game_fog(&self) -> Option<(f32, f32, f32)> {
        self.fog_by(self.prev.as_ref(), self.fade)
    }

    /// Fog near, far and strength (0..1), blended across the fade from `prev` at `fade`; `None`
    /// when neither weather has fog. Fading to or from a weather without fog fades the
    /// strength and keeps the other weather's distances. Applies any live session
    /// `SetWeatherTraitNumeric` (`15..=20`) overrides stored in [`Self::weather_fog_overrides`],
    /// and the Code Mods' fog over it.
    fn fog_by(&self, prev: Option<&Weather>, fade: f32) -> Option<(f32, f32, f32)> {
        let fog_of = |w: &Weather| w.fog_at_with(&self.climate, self.hour, self.weather_fog_overrides.get(&w.form_id).copied());
        let cur = fog_of(&self.weather);
        let base = match prev {
            Some(p) => {
                let prev = fog_of(p);
                let t = fade;
                match (prev, cur) {
                    (Some((pn, pf)), Some((n, f))) => Some((pn + (n - pn) * t, pf + (f - pf) * t, 1.0)),
                    (Some((n, f)), None) => Some((n, f, 1.0 - t)),
                    (None, Some((n, f))) => Some((n, f, t)),
                    (None, None) => None,
                }
            }
            None => cur.map(|(n, f)| (n, f, 1.0)),
        };
        self.codemod_fog(base).or(base)
    }

    /// A code mod's fog (`fog_start`, `fog_end`, `fog_density`) laid over a fog's near, far
    /// and strength, `base` (500..10,000 at full strength when `None`); `None` when the code
    /// mod sets none of the three. The last step of [`Self::fog`].
    fn codemod_fog(&self, base: Option<(f32, f32, f32)>) -> Option<(f32, f32, f32)> {
        let ov = self.codemod_override.as_deref().filter(|ov| ov.fog_start.is_some() || ov.fog_end.is_some() || ov.fog_density.is_some())?;
        let (bn, bf, bs) = base.unwrap_or((500.0, 10_000.0, 1.0));
        let near = ov.fog_start.unwrap_or(bn);
        let far = ov.fog_end.unwrap_or(bf).max(near + 1.0);
        let strength = ov.fog_density.map_or(bs, |d| d.clamp(0.0, 1.0));
        Some((near, far, strength))
    }

    /// Each weather's fog as [`Self::fog`] and [`Self::fog_power`] draw it, for the readers
    /// that take a term per weather and blend the terms by the drawn fade, [`Look`] (heat haze's `sky_heat`, the
    /// physical sky's clearness): `(current, previous)`, the previous `None` outside a fade, a
    /// weather's `None` when it has no fog. `--fog` is not read here (each reader keeps its
    /// own rule for it). Each weather is read with its own session `SetWeatherTraitNumeric`
    /// fog values ([`Self::weather_fog_overrides`]), as [`Self::fog`] reads it.
    ///
    /// [design, #8598] A code mod's fog replaces the blended fog as a whole in [`Self::fog`];
    /// here it is laid over each weather's fog in turn, so that outside a fade the one term is
    /// exactly the drawn fog (near, far, strength; the power is [`Self::fog_power`]'s), and in
    /// a fade the two terms are the drawn fog at the fade's two ends, which the readers blend
    /// as they blend every other term. A distance or the density the code mod sets is then the
    /// same in both terms, as it is in the drawn fog all through the fade. A weather without
    /// fog of its own takes what [`Self::fog`]'s blend keeps for it: the other weather's range
    /// and power at strength 0 (the drawn strength fades to it), or with neither weather fogged
    /// the code mod's default range, at the power [`Self::fog_power`] then draws.
    pub fn weather_fogs(&self) -> (Option<WeatherFog>, Option<WeatherFog>) {
        let session = |w: &Weather| self.weather_fog_overrides.get(&w.form_id).copied();
        let power = |w: &Weather| w.fog_power_at_with(&self.climate, self.hour, session(w));
        let own = |w: &Weather| w.fog_at_with(&self.climate, self.hour, session(w)).map(|(near, far)| WeatherFog { near, far, power: power(w), strength: 1.0 });
        let cur = own(&self.weather);
        let prev = self.look.prev.as_ref().and_then(own);
        if self.codemod_fog(None).is_none() {
            return (cur, prev);
        }
        let unfogged_power = power(self.look.prev.as_ref().unwrap_or(&self.weather));
        let laid = |mine: Option<WeatherFog>, other: Option<WeatherFog>| {
            let (base, power) = match (mine, other) {
                (Some(f), _) => (Some((f.near, f.far, 1.0)), f.power),
                (None, Some(o)) => (Some((o.near, o.far, 0.0)), o.power),
                (None, None) => (None, unfogged_power),
            };
            self.codemod_fog(base).map(|(near, far, strength)| WeatherFog { near, far, power, strength })
        };
        (laid(cur, prev), self.look.prev.as_ref().and_then(|_| laid(prev, cur)))
    }

    /// Fog power now (the weather's FNAM day/night power, blended across a weather fade;
    /// see `fnv_world::sky::Weather::fog_power_at`). An overridden fog (`--fog`) is linear.
    pub fn fog_power(&self) -> f32 {
        if self.fog_override.is_some() {
            return 1.0;
        }
        let fog_of = |w: &Weather| w.fog_at_with(&self.climate, self.hour, self.weather_fog_overrides.get(&w.form_id).copied());
        let power_of = |w: &Weather| w.fog_power_at_with(&self.climate, self.hour, self.weather_fog_overrides.get(&w.form_id).copied());
        let cur = power_of(&self.weather);
        match &self.look.prev {
            Some(p) if fog_of(p).is_some() && fog_of(&self.weather).is_some() => {
                let prev = power_of(p);
                prev + (cur - prev) * self.look.fade
            }
            Some(p) if fog_of(&self.weather).is_none() => power_of(p),
            _ => cur,
        }
    }

    /// How much brighter emitted light is drawn under the image space now: its adapted
    /// Emissive Mult ("multiplier applied to the emittance of an object" [documented:
    /// GECK wiki ImageSpace, HDR tab]) over the worldspace base image space's own
    /// [hypothesis: the renderer's emissive light was judged under the Mojave's base
    /// value, 1.5, which its adapters leave alone; Dead Money's Villa adapter multiplies
    /// it by 3.5 and Puesta del Sol's by 2, and there the lanterns' glass burns near
    /// white in the original. world.md §6 "Emissive mult"]. 1 indoors and without a base.
    pub fn emissive_scale(&self) -> f32 {
        use fnv_world::imagespace::HDR_EMISSIVE_MULT;
        if self.interior.is_some() {
            return 1.0;
        }
        let Some(base) = self.image_space.as_ref().map(|c| c.hdr.v[HDR_EMISSIVE_MULT]).filter(|&v| v > 0.0) else { return 1.0 };
        let now = self.cinematic().hdr.v[HDR_EMISSIVE_MULT];
        if now > 0.0 { now / base } else { 1.0 }
    }

    /// Recompute sky, light and fog next frame (e.g. after something else changed the fog).
    pub fn refresh(&mut self) {
        self.changed = true;
    }

    /// The image-space grade of an interior cell (CELL XCIM), if it names one.
    pub fn cell_grade(lo: &fnv_esm::LoadOrder, schema: &fnv_esm::Schema, cell: u32) -> Option<Cinematic> {
        fnv_world::lighting::cell_image_space(lo, schema, cell).and_then(|f| fnv_world::imagespace::image_space(lo, schema, f))
    }

    /// Switch between interior lighting (`Some`) and the worldspace's sky (`None`).
    pub fn set_interior(&mut self, lighting: Option<fnv_world::lighting::CellLighting>) {
        if lighting.is_some() {
            self.clear_preview_hour();
        }
        self.interior = lighting;
        // Every Travel calls this, including same-cell exterior moves [design, #2531;
        // world.rs::travel]. Recheck the destination without repeating startup logs.
        self.region_cell = None;
        self.changed = true;
    }

    /// Clearness factor (`0.05..=1.0`) driving the physical Rayleigh/Mie desert sky model
    /// across weather classes, fog range, and non-blue stylized skies (e.g. Dead Money).
    /// Each weather's fog is the fog the sky draws for it ([`Self::weather_fogs`]: the
    /// session's fog values and a code mod's fog, #8598); `--fog` is not read here.
    pub fn physical_sky_clearness(&self) -> f32 {
        let sun_y = self.sun_dir().y;
        let (cur_fog, prev_fog) = self.weather_fogs();
        let weather_clearness = |w: &Weather, fog: Option<WeatherFog>| -> f32 {
            let class_factor = if w.rainy || (w.classification & 4) != 0 {
                0.25
            } else if (w.classification & 2) != 0 {
                0.55
            } else {
                1.0
            };
            // A fog drawn at part strength (a code mod's density, or the strength-0 side of a
            // fade under a code mod's fog) clears it that much toward none [design, #8598].
            let fog_factor = fog.map_or(1.0, |f| {
                let thick = smoothstep(4_000.0, 28_000.0, f.far).clamp(0.25, 1.0);
                let strength = if f.strength.is_finite() { f.strength.clamp(0.0, 1.0) } else { 1.0 };
                if strength == 1.0 { thick } else { 1.0 + (thick - 1.0) * strength }
            });
            let blueness = if sun_y > 0.08 {
                let u = w.color(&self.climate, ColorType::SkyUpper, self.hour);
                let sum = u[0] + u[1] + u[2];
                if sum > 1e-4 {
                    (((u[2] - u[0] * 0.8) / sum) * 3.0 + 0.5).clamp(0.15, 1.0)
                } else {
                    1.0
                }
            } else {
                1.0
            };
            class_factor * fog_factor * blueness
        };
        let cur = weather_clearness(&self.weather, cur_fog);
        let blended = match &self.look.prev {
            Some(p) => {
                let old = weather_clearness(p, prev_fog);
                old + (cur - old) * self.look.fade
            }
            None => cur,
        };
        blended.clamp(0.05, 1.0)
    }

    /// Physical solar spectral transmittance blended with weather sunlight attenuation.
    pub fn physical_sun_color(&self) -> [f32; 3] {
        let w_sun = Vec3::from_array(self.color(ColorType::Sunlight));
        let sun_dir = self.sun_dir().normalize_or(Vec3::Y);
        if sun_dir.y < 0.0 {
            return w_sun.to_array();
        }
        let clearness = self.physical_sky_clearness();
        let phys_weight = smoothstep(0.10, 0.85, clearness);
        let t_sun = physical_sun_transmittance(ATMO_RE + ATMO_H0, sun_dir.y, physical_mie_coeff(clearness) * 1.11);
        let w_luma = w_sun.dot(Vec3::new(0.2126, 0.7152, 0.0722));
        let weather_atten = (w_luma / 0.75).clamp(0.20, 1.15);
        w_sun.lerp(t_sun * weather_atten, phys_weight).to_array()
    }

    /// The daylight the volumetric clouds take under Physical lighting (volumetric_clouds.rs
    /// `inputs`), in the physical dome's own units (linear light, no tonemapper inverse): the
    /// sun colour the surfaces' sun light has ([`Self::physical_sun_color`]), and the sky's
    /// colour overhead and at the horizon as sky.wesl draws the dome (the weather's, times its
    /// day level, blended toward `eval_physical_sky` by the clearness, as physical_ibl.rs does
    /// too). The sky colours are divided by the sky's display scale, which the clouds apply
    /// themselves, so the product is the dome's [design].
    ///
    /// The sun carries the surfaces' physical gain (`PHYSICAL_SUN_GAIN`, by night
    /// `PHYSICAL_MOON_GAIN`, as [`aim_sun`] gives the ground): without it the clouds were lit by
    /// about a seventh of the ground's sun and came out grey against the sky behind them, once
    /// the exposure followed the brighter ground [observed: Goodsprings at 17:30, 2026-11-26].
    pub fn physical_cloud_light(&self) -> CloudDaylight {
        let sun_dir = self.sun_dir().normalize_or(Vec3::Y);
        let horizon_ray = (Self::across_sun(sun_dir) * 0.9975 + Vec3::Y * 0.07).normalize();
        let gain = physical_directional_gain(false, sun_dir.y >= 0.0);
        let upper = self.physical_dome(self.color(ColorType::SkyUpper), Vec3::Y);
        let horizon = self.physical_dome(self.color(ColorType::Horizon), horizon_ray);
        CloudDaylight {
            sun: (Vec3::from_array(self.physical_sun_color()) * gain).to_array(),
            upper,
            horizon,
            ground: ((Vec3::from_array(upper) + Vec3::from_array(horizon)) * 0.5).to_array(),
        }
    }

    /// The dome's colour toward `dir` (Bevy axes) under Physical lighting, over the sky's display
    /// scale: `weather`, the weather's linear colour the dome mesh holds there (sky.rs `dome_color`
    /// of SkyLower, Horizon and SkyUpper by elevation), times its day level, blended toward
    /// `eval_physical_sky` over the scale by the clearness. Times [`Self::sky_scale`] it is the
    /// dome sky.wesl draws there (its sun-disc part, `sky.params.w > 1.5`, with the daylight
    /// scale on) in linear light, without the lightning flash's glow and the sun's disc and glare
    /// [design]. The clouds' daylight ([`Self::physical_cloud_light`]) and the haze toward which
    /// distant clouds fade (volumetric_clouds_air.rs `Dome::write`) are taken of it.
    pub fn physical_dome(&self, weather: [f32; 3], dir: Vec3) -> [f32; 3] {
        let sun_dir = self.sun_dir().normalize_or(Vec3::Y);
        let clearness = self.physical_sky_clearness();
        let phys_weight = smoothstep(0.10, 0.85, clearness);
        let day_vis = smoothstep(-0.04, 0.25, sun_dir.y);
        let scale = self.sky_scale().max(1e-6);
        let level = 0.45 + (1.35 - 0.45) * day_vis;
        let weather = Vec3::from_array(weather) * level;
        let phys = eval_physical_sky(dir, sun_dir, clearness) + twilight_glow(dir, sun_dir, clearness, self.twilight_colours());
        weather.lerp(phys / scale, phys_weight).to_array()
    }

    /// The colours of the physical sky's twilight glow (atmo_luts.rs `twilight_glow`; sky.wesl
    /// through [`SkyLight::twilight`] and [`SkyLight::twilight_upper`]; the IBL), each times
    /// the sky's display scale ([`Self::sky_scale`]) as the dome shows the weather's colours:
    /// the weather's own colours at its sunset key (mid-sunset) after noon, at its sunrise key
    /// (mid-sunrise) before, blended across a weather fade; `horizon` its Horizon colour,
    /// `upper` its Fog colour [design].
    ///
    /// Why the keys and not the colours now: the glow's gate peaks with the sun within a
    /// degree of the horizon (19:56-20:01 in the Mojave), when the weather's colours are
    /// already more than half way to their night key (20:40), so the glow took a pink-grey
    /// instead of the weather's sunset colours. Why Fog for the arch: NVWastelandClear's
    /// sunset colours (FalloutNV.esm WTHR NAM0, read 2026-12-04) are SkyUpper (73, 73, 122),
    /// SkyLower (94, 112, 174), Horizon (219, 192, 174), Fog (175, 163, 184); in a CPU
    /// simulation (AgX, preset sky 1.7, saturation 1.32) SkyUpper or SkyLower in the arch
    /// gives a blue upper sky (hue 226-242, saturation 0.26-0.39) and Fog a pale lilac one
    /// (hue 262-272, saturation 0.09-0.13) [hypothesis: worked from that simulation of our
    /// own shader].
    ///
    /// Before the climate's sunrise begins the glow is held off ([`dawn_glow_share`]), so the
    /// dawn sky shows no sunrise colours while the climate still says night (#5857); after it
    /// the glow comes in with the sun's height (#8403).
    ///
    /// Morning and evening are the halves of the sun's path ([`sun_climbing`]; until #8403 the
    /// split was at 00:00 and 12:00, which the developer aid's `old` keeps): the sunrise key, the
    /// hold and the gate's dawn edge in the half in which the sun climbs, the sunset key and the
    /// gate's evening edge in the other ([`Self::twilight_gate_low`]) [design, #8403].
    pub fn twilight_colours(&self) -> crate::atmo_luts::TwilightColours {
        let c = &self.climate;
        let morning = match SkySteps::get() {
            SkySteps::Smooth => sun_climbing(c, self.hour),
            SkySteps::Old => self.hour.rem_euclid(24.0) < 12.0,
        };
        let key = if morning { (c.sunrise.0 + c.sunrise.1) * 0.5 } else { (c.sunset.0 + c.sunset.1) * 0.5 };
        let scale = self.sky_scale() * dawn_glow_share(c, self.hour);
        crate::atmo_luts::TwilightColours {
            horizon: Vec3::from_array(self.color_at(ColorType::Horizon, key)) * scale,
            upper: Vec3::from_array(self.color_at(ColorType::Fog, key)) * scale,
            gate_low: self.twilight_gate_low(),
        }
    }

    /// The twilight gate's lower edge now (atmo_luts.rs `twilight_gate`; the dome, the aerial
    /// perspective, the image-based light, the clouds' sky light and the log take it): in the
    /// evening half of the sun's path ([`sun_climbing`] false) `TWILIGHT_GATE[0]` (-0.15), so the
    /// dusk glow lasts to about 20:29 in the Mojave; in the morning half `TWILIGHT_GATE_LOW_DAWN`
    /// (-0.11, as before #8403), so the gate of the air's lean before sunrise is unchanged (the
    /// colour it leans toward, [`Self::physical_horizon_color`], still takes the night floor's
    /// blend over 05:44-05:54 and, from 06:00, the dawn hold's glow); with the developer aid's
    /// `old` -0.11 in both [design, #8403]. The switch falls where the climate's sun is 81° from
    /// the horizon, so the gate is 0 there with either edge (not for a code mod's pinned sun:
    /// [`sun_climbing`]).
    pub fn twilight_gate_low(&self) -> f32 {
        match SkySteps::get() {
            SkySteps::Old => crate::atmo_luts::TWILIGHT_GATE_LOW_BEFORE_8403,
            SkySteps::Smooth if sun_climbing(&self.climate, self.hour) => crate::atmo_luts::TWILIGHT_GATE_LOW_DAWN,
            SkySteps::Smooth => crate::atmo_luts::TWILIGHT_GATE[0],
        }
    }

    /// The physical sky's twilight glow at this hour, for the log (Physical lighting,
    /// outdoors): `twilight glow x<g> (gate <a> with the sun at <e>°, dawn hold <d>, sunrise
    /// begins hh:mm)`, g = a × d × the sky's clearness, the gate atmo_luts.rs
    /// `twilight_gate` and the hold [`dawn_glow_share`] (#5857).
    pub fn twilight_line(&self) -> String {
        let sun_y = self.sun_dir().normalize_or(Vec3::Y).y;
        let clearness = self.physical_sky_clearness();
        let gate = crate::atmo_luts::twilight_gate(self.twilight_gate_low(), sun_y, 1.0);
        let hold = dawn_glow_share(&self.climate, self.hour);
        let begin = self.climate.sunrise.0.rem_euclid(24.0);
        format!(
            "twilight glow x{:.2} (gate {gate:.2} with the sun at {:.1}°, dawn hold {hold:.2}, sunrise begins {:02}:{:02})",
            gate * hold * clearness.clamp(0.0, 1.0),
            self.sun_elevation(),
            begin as u32,
            (begin.fract() * 60.0).round() as u32 % 60
        )
    }

    /// The level direction at right angles to the sun's azimuth (Bevy axes; `sun_dir` the
    /// normalised direction toward the sun): where [`Self::physical_cloud_light`] and
    /// [`Self::physical_dome_at`] look at the physical sky, away from the sun's glow and its
    /// opposite side alike [design].
    fn across_sun(sun_dir: Vec3) -> Vec3 {
        Vec3::new(-sun_dir.z, 0.0, sun_dir.x).normalize_or(Vec3::X)
    }

    /// [`Self::physical_dome`] at the elevation whose sine is `sin_e`, across the sun
    /// ([`Self::across_sun`]): the dome's colour at one of its rings, whose `weather` colour is
    /// the same all round [design].
    pub fn physical_dome_at(&self, weather: [f32; 3], sin_e: f32) -> [f32; 3] {
        let sin_e = if sin_e.is_finite() { sin_e.clamp(-1.0, 1.0) } else { 0.0 };
        let across = Self::across_sun(self.sun_dir().normalize_or(Vec3::Y));
        self.physical_dome(weather, across * (1.0 - sin_e * sin_e).sqrt() + Vec3::Y * sin_e)
    }

    /// Horizon scattering colour matched to `eval_physical_sky` at 4° elevation so aerial
    /// perspective fog and the physical sky dome meet seamlessly at distant ridges.
    pub fn physical_horizon_color(&self) -> [f32; 3] {
        let sun_dir = self.sun_dir().normalize_or(Vec3::Y);
        let clearness = self.physical_sky_clearness();
        let phys_weight = smoothstep(0.10, 0.85, clearness);
        let perp = Vec3::new(-sun_dir.z, 0.0, sun_dir.x).normalize_or(Vec3::X);
        let horizon_ray = (perp * 0.9975 + Vec3::Y * 0.07).normalize();
        let phys_horizon = eval_physical_sky(horizon_ray, sun_dir, clearness) + twilight_glow(horizon_ray, sun_dir, clearness, self.twilight_colours());
        let weather_fog = Vec3::from_array(self.color(ColorType::Fog));
        let mut col = weather_fog.lerp(phys_horizon, phys_weight);
        match SkySteps::get() {
            // Before #8403: the night's floor switched on at once at a sun height of -0.05.
            SkySteps::Old => {
                if sun_dir.y < -0.05 {
                    col = col.max(weather_fog);
                }
            }
            SkySteps::Smooth => {
                let night = horizon_night_floor(sun_dir.y);
                if night > 0.0 {
                    col = col.lerp(col.max(weather_fog), night);
                }
            }
        }
        col.to_array()
    }

    /// How daylight changes the sky's display colours now (see [`SkyLight`]).
    pub fn light(&self, fair_sun: f32, fair_disc: f32) -> SkyLight {
        // The disc and glare fade out as the sun sets [hypothesis: the game shows no glare
        // once the sun is down].
        let fade = if self.interior.is_some() { 0.0 } else { smoothstep(-2.0, 3.0, self.sun_elevation()) };
        let sun_col = Vec3::from_array(self.color(ColorType::Sun)) * fade;
        let south = SUN_SOUTH;
        let dir = game_to_bevy().rotation * Vec3::from_array(sun_direction(&self.climate, self.hour, south));
        let half_tan = |deg: f32| (deg / 2.0).to_radians().tan();
        let fair_value = |base: f32, fair: f32| base + (fair - base) * fair_sun;
        let [fair_size, fair_glare, fair_gain] = FairSun::get().at(self.sun_elevation());
        // The weather's Sun Glare, blended across a weather fade.
        let glare = self.weather.glare_scale();
        let glare = self.look.prev.as_ref().map_or(glare, |p| p.glare_scale() + (glare - p.glare_scale()) * self.look.fade);
        let clearness = if nvf_assets::authored::physical_pbr() && !crate::lights::display_clip() {
            self.physical_sky_clearness()
        } else {
            0.0
        };
        let twilight = self.twilight_colours();
        SkyLight {
            params: Vec4::new(self.sky_scale(), 0.0, 1.0, 0.0),
            // w: the main view's tonemapper curve (lights.rs `ToneCurve::code`, 1 display
            // values clipped), which the sky maps its display values for (tone_input.wesl).
            glow: Vec3::ZERO.extend(crate::lights::tone_curve().code()),
            // w: the physical sky's clearness (sky.wesl, physical lighting; 0 otherwise).
            sun_dir: dir.extend(clearness),
            sun: (sun_col * SUN_STRENGTH).extend(half_tan(fair_value(SUN_SIZE_DEG, fair_size))),
            glare: (sun_col * GLARE_STRENGTH * glare * fair_value(1.0, fair_gain)).extend(half_tan(fair_value(GLARE_SIZE_DEG, fair_glare))),
            disc: FairSun::get().disc_light(fair_value(SUN_SIZE_DEG, fair_size), fair_disc),
            // Written by night_sky.rs alone (update_sky keeps them).
            moon: Vec4::ZERO,
            night: Vec4::ZERO,
            // The twilight glow's colours, only where the physical sky is drawn.
            twilight: if clearness > 0.0 { twilight.horizon.extend(0.0) } else { Vec4::ZERO },
            // w: the gate's lower edge, which the shader takes as a value (#8403).
            twilight_upper: if clearness > 0.0 { twilight.upper.extend(twilight.gate_low) } else { Vec4::ZERO },
            preset: Vec4::new(1.0, 1.0, 0.0, 0.0),
        }
    }

    /// What the sky's display colours are scaled by: the image space's "LUM Ramp No Tex"
    /// with the weather's adapter on it (1 indoors and where it is not over 0) [hypothesis,
    /// fitted 2026-11-16 to the original's sky in two worldspaces, world.md §6 "Sky
    /// level": the sky is 0.88 of the weather's colours by day in the Mojave
    /// (NVDefaultExterior 1.1 × NVWastelandIS 0.8) and 1.55 in the Capital Wasteland
    /// (WastelandDayISFXDC sets it); the emissive mult, 1.5 and 1.4 there, does not fit].
    pub fn sky_scale(&self) -> f32 {
        if self.interior.is_some() {
            return 1.0;
        }
        let v = self.cinematic().hdr.v[fnv_world::imagespace::HDR_LUM_RAMP_NO_TEX];
        if v > 0.0 && v.is_finite() { v } else { 1.0 }
    }

    /// Direction towards the sun, in Bevy's axes (also below the horizon).
    pub fn sun_dir(&self) -> Vec3 {
        if let Some(dir) = self.codemod_override.as_deref().and_then(|o| o.sun_direction_game) {
            return game_to_bevy().rotation * Vec3::from_array(dir);
        }
        game_to_bevy().rotation * Vec3::from_array(sun_direction(&self.climate, self.hour, SUN_SOUTH))
    }

    /// Direction towards the sun, in game axes (also below the horizon).
    pub fn sun_dir_game(&self) -> [f32; 3] {
        if let Some(dir) = self.codemod_override.as_deref().and_then(|o| o.sun_direction_game) {
            return dir;
        }
        sun_direction(&self.climate, self.hour, SUN_SOUTH)
    }

    /// Direction towards the sun at [`Self::real_hour`], in game axes, so non-visual
    /// gameplay checks (`detection.rs`) stay isolated from a live tool's temporary
    /// time-of-day preview [design, #7524].
    pub fn real_sun_dir_game(&self) -> [f32; 3] {
        if let Some(dir) = self.codemod_override.as_deref().and_then(|o| o.sun_direction_game) {
            return dir;
        }
        sun_direction(&self.climate, self.real_hour(), SUN_SOUTH)
    }

    /// Compass heading of the sun in degrees (0 north, 90 east).
    pub fn sun_heading(&self) -> f32 {
        let d = sun_direction(&self.climate, self.hour, SUN_SOUTH);
        d[0].atan2(d[1]).to_degrees().rem_euclid(360.0)
    }

    /// Sun elevation above the horizon in degrees.
    pub fn sun_elevation(&self) -> f32 {
        sun_direction(&self.climate, self.hour, SUN_SOUTH)[2].clamp(-1.0, 1.0).asin().to_degrees()
    }

    /// Sun elevation in degrees at another `hour` of the same climate (any value; the
    /// heat haze's afternoon lag, `heat_haze.rs`).
    pub fn sun_elevation_at(&self, hour: f32) -> f32 {
        sun_direction(&self.climate, hour, SUN_SOUTH)[2].clamp(-1.0, 1.0).asin().to_degrees()
    }

    /// Star and moon visibility (0..1) at this hour.
    pub fn night_visibility(&self) -> (f32, f32) {
        let e = self.sun_elevation();
        (smoothstep(STARS_FADE.0, STARS_FADE.1, e), smoothstep(MOON_FADE.0, MOON_FADE.1, e))
    }

    /// Index into MOON_PHASES for the current day.
    pub fn moon_phase(&self) -> usize {
        moon_phase(self.days_passed + self.hour / 24.0, self.climate.moon_phase_length())
    }

    /// Load optional `Data\NVSE\Plugins\MoonlightNVSE.ini` and
    /// `Data\NVSE\Plugins\CloudUpgrade.ini` configurations from `vfs` (case-insensitive).
    /// Absent files leave both fields `None` and vanilla sky behaviour unchanged.
    pub fn load_plugin_inis(&mut self, vfs: &fnv_vfs::Vfs) {
        self.moonlight = MoonlightConfig::load_from_vfs(vfs);
        self.cloud_upgrade = CloudUpgradeConfig::load_from_vfs(vfs);
    }

    /// Nighttime directional moonlight intensity multiplier from `MoonlightNVSE.ini`:
    /// returns `1.0` when the INI is absent, disabled (`bMoonPhaseBrightness=0`), indoors,
    /// or when the active climate has no moon [design].
    pub fn moon_brightness_multiplier(&self) -> f32 {
        if self.interior.is_some() || !self.climate.has_moon() {
            return 1.0;
        }
        match self.moonlight {
            Some(cfg) => cfg.multiplier_for_phase(self.moon_phase()),
            None => 1.0,
        }
    }

    /// Cloud layer scroll rate (texture repeats per real second): exact vanilla
    /// `Weather::cloud_scroll` when `CloudUpgrade.ini` is absent, otherwise modulated
    /// by `CloudUpgradeConfig`.
    pub fn cloud_scroll(&self, weather: &Weather, layer: usize) -> f32 {
        match self.cloud_upgrade {
            Some(cfg) => cfg.cloud_scroll(weather, layer),
            None => weather.cloud_scroll(layer),
        }
    }

    /// Cloud layer UV scroll offset (`0..1` repeats) at `secs` real seconds: exact vanilla
    /// `Weather::cloud_offset` when `CloudUpgrade.ini` is absent, otherwise modulated
    /// by `CloudUpgradeConfig`.
    pub fn cloud_offset(&self, weather: &Weather, layer: usize, secs: f64) -> f32 {
        if let Some(ov) = self.codemod_override.as_deref() {
            if ov.cloud_speed.is_some() {
                return ov.cloud_phase;
            }
        }
        match self.cloud_upgrade {
            Some(cfg) => cfg.cloud_offset(weather, layer, secs),
            None => weather.cloud_offset(layer, secs),
        }
    }

    /// The time, sun elevation and the luminance of the light and sky colours at this
    /// hour (for the time-lapse log).
    pub fn sample(&self) -> String {
        let h = self.hour;
        let lum = |ty| {
            let v = self.color(ty);
            0.2126 * v[0] + 0.7152 * v[1] + 0.0722 * v[2]
        };
        let elevation = self.sun_elevation();
        let (stars, moon) = self.night_visibility();
        format!(
            "day {:.0} {:02}:{:02}  {}  sun elevation {elevation:6.1}°  stars {stars:.2} moon {moon:.2} ({})  luminance: sunlight {:.3} ambient {:.3} sky-upper {:.3} horizon {:.3} fog {:.3}",
            self.days_passed,
            h as u32 % 24,
            (h.fract() * 60.0) as u32,
            self.weather.edid.as_deref().unwrap_or("?"),
            MOON_PHASES[self.moon_phase()],
            lum(ColorType::Sunlight),
            lum(ColorType::Ambient),
            lum(ColorType::SkyUpper),
            lum(ColorType::Horizon),
            lum(ColorType::Fog)
        )
    }

    pub fn describe(&self) -> String {
        if self.interior.is_some() {
            return "interior lighting (XCLL / template)".into();
        }
        format!(
            "{:02}:{:02}  climate {}  weather {}{}",
            self.hour as u32 % 24,
            ((self.hour.fract()) * 60.0) as u32,
            self.climate.edid.as_deref().unwrap_or("?"),
            self.weather.edid.as_deref().unwrap_or("?"),
            self.region().map_or(String::new(), |r| format!("  region {r}"))
        )
    }
}

/// The atmosphere dome, with each vertex's weights of the horizon, sky-lower and sky-upper
/// colours (the mesh's vertex colour: red, green, blue) kept from creation: the colours
/// are recomputed from these ([`dome_color`]).
#[derive(Component)]
pub struct SkyDome(pub Vec<[f32; 3]>);

impl SkyDome {
    /// The weights per vertex, in the mesh's vertex order (aerial.rs reads the dome's own
    /// weights by elevation).
    pub fn weights(&self) -> &[[f32; 3]] {
        &self.0
    }
}

#[cfg(any(test, feature = "test-support"))]
impl SkyDome {
    /// A dome without vertex weights (other modules' tests: night_sky.rs, the volumetric clouds).
    pub fn for_test() -> Self {
        SkyDome(Vec::new())
    }
}

/// One of the four cloud layers (WTHR layer index) in one of two sets: the set showing
/// the current weather and the one fading out the previous weather.
#[derive(Component)]
pub struct CloudLayer {
    pub layer: usize,
    pub set: usize,
    /// Form ID of the weather whose texture this layer shows.
    pub shows: Option<u32>,
}

impl CloudLayer {
    /// The WTHR cloud layer (0-3) this dome shape draws (cloud_shadows.rs).
    pub fn layer(&self) -> usize {
        self.layer
    }

    /// The texture this shape shows now: set 0 the current weather's layer, set 1 the layer of
    /// the weather fading out, as [`update_clouds`] picks them (volumetric_clouds.rs keeps a
    /// backdrop the volume's cover left out on the main view by it).
    pub fn texture<'a>(&self, sky: &'a SkyState) -> Option<&'a str> {
        let w = if self.set == 0 { Some(&sky.weather) } else { sky.look.prev.as_ref() }?;
        w.cloud_textures.get(self.layer)?.as_deref()
    }

    /// A layer of set 0 showing nothing yet, for other modules' tests.
    #[cfg(any(test, feature = "test-support"))]
    pub fn for_test(layer: usize) -> Self {
        CloudLayer { layer, set: 0, shows: None }
    }

    /// A layer of the given set showing nothing yet, for other modules' tests.
    #[cfg(any(test, feature = "test-support"))]
    pub fn for_test_in(layer: usize, set: usize) -> Self {
        CloudLayer { layer, set, shows: None }
    }
}

#[derive(Component)]
pub struct Sun;

/// Render layer of what casts a sun shadow without being seen: the sun casts from it and
/// from the world's layer 0, and no camera draws it (the player's body in first person,
/// `player_body.rs`). Layer 1 is the water's (`reflection::WATER_LAYER`).
pub const SHADOW_LAYER: usize = 2;

/// Render layer of the player's first-person arms and their weapon: seen by the cameras,
/// and the sun does not cast from it (`player_body.rs`).
pub const ARMS_LAYER: usize = 3;

/// Render layer of what the cameras see of the player's third-person body and its weapon:
/// the sun casts from it, the flashlight does not (`flashlight.rs`; owner 2026-10-22: the
/// player casts no flashlight shadow, as the arms did aiming in third person).
pub const BODY_LAYER: usize = 4;

/// Alpha_Texture in a BSShaderProperty's shader flags (bit 8) [documented: nif.xml BSShaderFlags].
pub const ALPHA_TEXTURE: i64 = 1 << 8;

/// What a star dome adds, as a share of its texture's display value × the weather's
/// stars colour [hypothesis, fitted 2026-10-23 to the original's clear Mojave night at
/// 23:00 (star peaks p50 39, p90 69, max 143 grey in a 1280 × 720 frame at FOV 75; this
/// value gives 40, 76, 130); the same value leaves the Big MT's stars about 1.7 × the
/// original's, as much as our grade lifts that sky's background (world.md §6 "Star
/// domes")]. The material's emissive multiplier (× 1 Mojave, × 10 Big MT) is not used.
pub const STAR_STRENGTH: f32 = 0.25;

/// The climate's star model.
#[derive(Component)]
pub struct Stars;

/// The moon disc with one texture per phase (MOON_PHASES order).
#[derive(Component)]
pub struct MoonDisc {
    pub phases: Vec<Option<Handle<Image>>>,
    pub shown: Option<usize>,
}


/// The camera's far plane outdoors (and indoors without a clip distance), game units.
pub const OUTDOOR_FAR: f32 = 400_000.0;

pub fn dome_color(w: [f32; 3], lower: [f32; 3], horizon: [f32; 3], upper: [f32; 3]) -> [f32; 3] {
    use crate::lodgen::{linear_to_srgb as d, srgb_to_linear as l};
    std::array::from_fn(|i| l(w[0] * d(horizon[i]) + w[1] * d(lower[i]) + w[2] * d(upper[i])))
}


pub fn apply_sky_color_preset(rgb: [f32; 3], sky_scale: f32, saturation: f32) -> [f32; 3] {
    if sky_scale == 1.0 && saturation == 1.0 {
        return rgb;
    }
    let luma = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
    [
        ((luma + (rgb[0] - luma) * saturation).max(0.0)) * sky_scale,
        ((luma + (rgb[1] - luma) * saturation).max(0.0)) * sky_scale,
        ((luma + (rgb[2] - luma) * saturation).max(0.0)) * sky_scale,
    ]
}


pub fn map_side(map: Option<&bevy::light::DirectionalLightShadowMap>) -> usize {
    map.map_or_else(|| bevy::light::DirectionalLightShadowMap::default().size, |m| m.size)
}


/// Whether the camera is indoors, using `RenderWorldView` (for `nvf-render` consumers).
pub fn indoors_view(view: Option<&crate::world::RenderWorldView>, sky: Option<&SkyState>) -> bool {
    view.is_some_and(|v| v.interior.is_some()) || sky.is_some_and(|s| s.interior.is_some())
}

pub const SHADOW_SHARES_QUALITY: [f32; 3] = [0.0875, 0.25, 0.625];
pub const SHADOW_SHARES_PERFORMANCE: [f32; 2] = [0.15, 0.5];

/// Pure precipitation kind for `CodemodSkyOverride` (mirrors `fnv_codemod::PrecipitationKind`
/// without depending on `fnv-codemod`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SkyPrecipitationKind {
    #[default]
    None,
    Rain,
    Snow,
    Ash,
    Sandstorm,
    RadStorm,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SkyPrecipitation {
    pub kind: SkyPrecipitationKind,
    pub density: f32,
    pub speed: f32,
    pub tint: [f32; 3],
}

/// Codemod sky/weather visual override data (`nvforever::codemod_weather::CodemodSkyOverride`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CodemodSkyOverride {
    pub sky_zenith: Option<[f32; 3]>,
    pub sky_horizon: Option<[f32; 3]>,
    pub sky_lower: Option<[f32; 3]>,
    pub sun_color: Option<[f32; 3]>,
    pub sun_direction_game: Option<[f32; 3]>,
    pub ambient_color: Option<[f32; 3]>,
    pub ambient_intensity: Option<f32>,
    pub directional_color: Option<[f32; 3]>,
    pub directional_intensity: Option<f32>,
    pub rtgi_tint: Option<[f32; 3]>,
    pub rtgi_bounce_multiplier: Option<f32>,
    pub fog_start: Option<f32>,
    pub fog_end: Option<f32>,
    pub fog_density: Option<f32>,
    pub fog_color: Option<[f32; 3]>,
    pub cloud_speed: Option<f32>,
    pub cloud_phase: f32,
    pub cloud_coverage: Option<f32>,
    pub cloud_opacity: Option<f32>,
    pub cloud_tint: Option<[f32; 3]>,
    pub wind_vector_game: Option<[f32; 3]>,
    pub wind_turbulence: Option<f32>,
    pub precipitation: Option<SkyPrecipitation>,
    pub lightning_flash: [f32; 3],
}

pub fn gate_value(edid: Option<&str>, value: Option<f32>, hour: f32) -> Option<f32> {
    match edid {
        Some(e) if e.eq_ignore_ascii_case("VNight") => Some(if !(4.3..21.0).contains(&hour) { 1.0 } else { 0.0 }),
        _ => value,
    }
}

pub fn next_unit(state: &mut u64) -> f32 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    (z >> 40) as f32 / (1u64 << 24) as f32
}

pub fn global_edid(world: &WorldData, fid: u32) -> Option<String> {
    let (pi, r) = fnv_world::fields::winner(world.lo, fid)?;
    fnv_world::fields::Fields::new(r, pi, world.schema).ok()?.string(b"EDID")
}

pub fn find_weather(world: &WorldData, name: &str) -> Option<u32> {
    if let Some(hex) = name.strip_prefix("0x") {
        return u32::from_str_radix(hex, 16).ok();
    }
    world.lo.records.iter().enumerate().find_map(|(pi, recs)| {
        recs.iter().filter(|r| &r.header.sig == b"WTHR").find_map(|r| {
            let f = fnv_world::fields::Fields::new(r, pi, world.schema).ok()?;
            let e = f.string(b"EDID")?;
            e.eq_ignore_ascii_case(name).then(|| world.lo.to_global(pi, r.header.form_id)).flatten()
        })
    })
}

pub fn worldspace_image_space_id(world: &WorldData) -> Option<u32> {
    let inam = |id: u32| {
        let (pi, r) = fnv_world::fields::winner(world.lo, id)?;
        let f = fnv_world::fields::Fields::new(r, pi, world.schema).ok()?;
        fnv_world::fields::global(world.lo, pi, fnv_world::fields::formid_of(&f.get(b"INAM")?)?)
    };
    let ws = world.index.worldspaces.get(&world.world)?;
    inam(world.world).or_else(|| ws.parent.and_then(inam))
}

pub fn initial_fog() -> bevy::pbr::DistanceFog {
    bevy::pbr::DistanceFog {
        color: Color::WHITE,
        falloff: bevy::pbr::FogFalloff::Linear { start: 8_000.0, end: 20_000.0 },
        ..default()
    }
}

pub fn sun_illuminance(sun_y: f32, full: f32, moon_mult: f32, physical: bool) -> f32 {
    let gain = if physical { physical_directional_gain(false, sun_y >= 0.0) } else { 1.0 };
    let share = if sun_y >= 0.0 {
        SUN_SHARE * gain
    } else {
        let moon = MOON_SHARE * gain;
        if moon_mult == 1.0 { moon } else { moon * moon_mult }
    };
    full * (sun_y.abs() / HORIZON_FADE.sin()).min(1.0) * share
}

#[cfg(any(test, feature = "test-support"))]
pub fn authored_session_sky() -> SkyState {
    SkyState {
        climate: Climate::default(),
        weather: Weather::default(),
        hour: 12.0,
        fog_override: None,
        interior: None,
        interior_grade: None,
        shadows: false,
        shadow_distance: DEFAULT_SHADOW_DISTANCE,
        shadow_reach: 1.0,
        shadow_layout: CascadeLayout::Quality,
        no_interior_sun_shadows: false,
        grade: true,
        time_scale: 0.0,
        clock_running: false,
        days_passed: 0.0,
        keep_once: false,
        prev: None,
        fade: 1.0,
        look: Look::default(),
        choices: Vec::new(),
        image_space: None,
        world_image_space_id: None,
        weather_fog_overrides: HashMap::new(),
        weather_visual_overrides: WeatherVisualOverrides::default(),
        adapters: HashMap::new(),
        changed: true,
        script: None,
        pinned: false,
        regions: Vec::new(),
        source: None,
        placed: false,
        region_cell: None,
        clock_seen: false,
        sun_hour: None,
        day_clock: None,
        smooth_fade: false,
        stretch_ready: false,
        game_time_scale: None,
        instant_changes: 0,
        clock_ahead: 0.0,
        rolled_for: None,
        pick: 0,
        rolls: 0,
        rng: DEFAULT_WEATHER_SEED,
        hour_index: None,
        days_at_step: None,
        live_globals: HashMap::new(),
        resume: None,
        flash: [0.0; 3],
        script_wind: None,
        moon_textures: Default::default(),
        lightning_request: false,
        moonlight: None,
        cloud_upgrade: None,
        display_lights: DisplayLights::default(),
        codemod_override: None,
        preview_clock: None,
    }
}

#[cfg(any(test, feature = "test-support"))]
pub mod cartographer_live_tests {
    pub fn test_streamer(interior: Option<u32>) -> crate::world::RenderWorldView {
        crate::world::RenderWorldView { interior, ..Default::default() }
    }
}

/// Reference values for sky parity tests in the game crate.
#[cfg(feature = "test-support")]
pub mod test_support {
    pub fn fade_length_words(length: f32, time_scale: f32) -> String {
        super::fade_length_words(length, time_scale)
    }

    pub const FAIR_DISC_DEG: f32 = super::FAIR_DISC_DEG;
    pub const FAIR_GLARE_GAIN: f32 = super::FAIR_GLARE_GAIN;
    pub const FAIR_GLARE_SIZE_DEG: f32 = super::FAIR_GLARE_SIZE_DEG;
    pub const FAIR_HALO: f32 = super::FAIR_HALO;
    pub const FAIR_SUN_LOW_FROM: f32 = super::FAIR_SUN_LOW_FROM;
    pub const FAIR_SUN_LOW_TO: f32 = super::FAIR_SUN_LOW_TO;
    pub const FAIR_SUN_SIZE_DEG: f32 = super::FAIR_SUN_SIZE_DEG;
    pub const GAME_HOURS_PER_SECOND: f32 = super::GAME_HOURS_PER_SECOND;
    pub const PHYSICAL_MOON_GAIN: f32 = super::PHYSICAL_MOON_GAIN;
    pub const PHYSICAL_SUN_GAIN: f32 = super::PHYSICAL_SUN_GAIN;
    pub const SUN_MIDDLE_UV: f32 = super::SUN_MIDDLE_UV;
}
