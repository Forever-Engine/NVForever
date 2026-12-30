//! Wind-blown dust: the rules (docs/design/volumetric-medium.md, "Wind-blown dust: the
//! rules"; #3032 stage 4). [design] An addition of NVForever's own, not a fact about the
//! original game, never a parity item and never used to explain a difference from it.
//!
//! **Nothing is drawn by this module and nothing runs it yet**: it is the first slice, the
//! rules and their small state, tested here. The next slice puts [`WindDust`] in a resource
//! and gives its [`DustFrame`] to the air's grid. Until then only the tests use it, so the
//! dead code lint is off outside them (the attribute below goes with the first caller).
//!
//! The amount from the weather's wind ([`strength_from_wind`]), none while drops fall
//! ([`asked`], [`Precipitation`]), no jump back ([`Follow`]), the way it goes ([`Drift`]) and
//! its colour ([`dust_colour`]): weather values only, no form IDs, editor IDs or file names. A
//! number that is not finite counts as 0 (none); a wind direction that is not leaves the dust
//! its velocity.
//!
//! **What the next slice must do for [`Precipitation`]** (nothing here knows a particle): tag
//! every birth that comes from a weather's precipitation in particles.rs, the model's own
//! systems' and its add-on nodes', whichever model it was; count the tagged ones alive after
//! the frame's simulation; and say whether weather_fx.rs has a model placed (a holder entity that exists: a model that failed to
//! load leaves `Entity::PLACEHOLDER`, which is not placed). A caller without
//! the count passes 0 and `false`, and gets the weather's own rule only (the dust then begins
//! to come back while the last drops fall).

use bevy::math::DVec2;
use bevy::prelude::*;
use fnv_world::sky::Weather;

/// The strength from the wind speed byte: straight lines through these knots, the last held
/// above its byte [design, start values: the common 50 is 1 and 127 is 3, the ends of the
/// useful range in the prototype's stills, where 1 was barely seen, 3 was clearly dust and 8
/// heavy [observed: our own frames, 2026-11-25]. Most weathers store 50, HVDustStorm 127 and
/// NVHooverFinalBattle 130 [observed: `fnv_world::sky::Weather::wind_speed`]; the calm end
/// (none to 20) is chosen].
pub const STRENGTH_KNOTS: [(f32, f32); 4] = [(0.0, 0.0), (20.0, 0.0), (50.0, 1.0), (127.0, 3.0)];
/// The most the amount can be: the last knot.
pub const MOST: f32 = STRENGTH_KNOTS[STRENGTH_KNOTS.len() - 1].1;
/// How fast the amount may rise, a second: an ordinary day's dust is back 10 s after the last
/// drop, a strong wind's after 30 [design, start value].
pub const RISE_RATE: f32 = 0.1;
/// How fast the amount may fall, a second, when nothing cuts it to 0 at once: the whole range
/// in a second, quicker than an ordinary fade into rain asks for [design, start value].
pub const FALL_RATE: f32 = 3.0;
/// A longer frame counts as this many seconds for the amount, so a hitch is no jump [design].
/// The drift takes the whole time: the wind blew for all of it.
pub const LONGEST_STEP: f32 = 0.25;
/// How fast the dust goes in a wind of byte 255, units a second: 118 at the common 50
/// [design, start value: about 1.7 m/s at 70 units a metre].
pub const SPEED_AT_FULL: f32 = 600.0;
/// The time constant with which the dust's velocity follows the wind's, seconds [design: a
/// script's SetWindDirection is instant].
pub const TURN_SECONDS: f64 = 2.0;
/// [`Drift`] wraps after this many units: 48 cells of 2,000 and 160 cells of 600, the patches'
/// two octaves [design; the cells are the next slice's start values]. The wrap is seamless
/// only if the next slice's shader hashes both lattices periodically, every 48 and every 160
/// cells on each axis.
pub const DRIFT_PERIOD: f64 = 96_000.0;
/// WTHR DATA classification bits [documented: xEdit; `fnv_world::sky::Weather`].
pub const RAINY: u8 = 4;
pub const SNOW: u8 = 8;

/// `x` held to `lo..hi`; `lo` when it is not a finite number.
pub fn held(x: f32, lo: f32, hi: f32) -> f32 {
    if x.is_finite() { x.clamp(lo, hi) } else { lo }
}

/// A frame's length as the rules take it: 0 (nothing moves) when it is not a finite number.
pub fn step(dt: f32) -> f32 {
    held(dt, 0.0, LONGEST_STEP)
}

/// The strength (0..[`MOST`]) a wind speed byte asks for; it need not be whole (two weathers'
/// blended through a fade).
pub fn strength_from_wind(byte: f32) -> f32 {
    let byte = held(byte, 0.0, 255.0);
    for pair in STRENGTH_KNOTS.windows(2) {
        let ((x0, y0), (x1, y1)) = (pair[0], pair[1]);
        if byte <= x1 {
            return y0 + (y1 - y0) * (byte - x0) / (x1 - x0);
        }
    }
    MOST
}

/// A weather's share of the dust (0 or 1): none with the Rainy flag, classified Rainy or Snow,
/// or with a precipitation model. The flag and the classes cut it without a model too: Honest
/// Hearts' rain has none and is drawn by a script [documented: docs/spec-notes/world.md §6].
pub fn dry_share(w: &Weather) -> f32 {
    if w.rainy || w.classification & (RAINY | SNOW) != 0 || w.precipitation_model.is_some() {
        0.0
    } else {
        1.0
    }
}

/// What the weather asks for this frame, before anything follows it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Asked {
    /// [`strength_from_wind`] of [`wind_byte`], 0..[`MOST`].
    pub strength: f32,
    /// [`dry_through_fade`], 0..1.
    pub dry: f32,
    /// No dust at all, at once: precipitation falls, or a wet weather is shown with no fade
    /// left (a script's ForceWeather is instant).
    pub cut: bool,
}

/// The weather's precipitation in the world this frame, from whoever draws it (the module
/// notes: what the next slice must do).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Precipitation {
    /// A precipitation model is placed now, also one that has given no drop yet.
    pub placed: bool,
    /// Drops alive after this frame's simulation that any precipitation gave, whichever model
    /// and whether it still stands.
    pub alive: usize,
}

impl Precipitation {
    /// No dust while it lasts.
    pub fn here(self) -> bool {
        self.placed || self.alive > 0
    }
}

/// How far the wind has carried the dust: its velocity summed exactly over the game's clock for a wind held through each frame,
/// so the frames a held wind is cut into change nothing (a wind that changes within a frame is taken at
/// its end); in f64, kept within one [`DRIFT_PERIOD`] on each
/// axis.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Drift {
    /// Bevy world x and z, 0..[`DRIFT_PERIOD`].
    pub at: DVec2,
    /// The dust's velocity, which follows the wind's; `None` before the first wind.
    pub velocity: Option<DVec2>,
}

impl Drift {
    /// `dt` seconds of `wind` (all of them: a hitch does not hold the dust still). The velocity
    /// goes toward the wind with the time constant T = [`TURN_SECONDS`], v(t) = w + (v0 - w)
    /// e^(-t/T), and the place by its integral, w t + (v0 - w) T (1 - e^(-t/T)). The first
    /// wind is taken whole; without one (`None`, or not finite) the velocity stays as it is. A frame of no
    /// time (a pause, a broken clock) changes nothing, a first wind included.
    pub fn advance(&mut self, wind: Option<Vec2>, dt: f32) {
        let t = if dt.is_finite() { f64::from(dt.max(0.0)) } else { 0.0 };
        if t <= 0.0 {
            return;
        }
        let wind = wind.filter(|w| w.is_finite()).map(|w| w.as_dvec2());
        let Some(from) = self.velocity.or(wind) else { return };
        let to = wind.unwrap_or(from);
        let share = -(-t / TURN_SECONDS).exp_m1();
        self.velocity = Some(from + (to - from) * share);
        self.at = wrapped(self.at + to * t + (from - to) * (TURN_SECONDS * share));
    }

    /// The patches' phase at `camera` (Bevy world x and z): (camera - drift) within
    /// 0..[`DRIFT_PERIOD`], to which a shader adds a place relative to the camera. In f64, so
    /// a camera far from the origin keeps its fraction.
    pub fn phase(&self, camera: DVec2) -> Vec2 {
        let p = wrapped(camera - self.at).as_vec2();
        // The f32 nearest to a number just under the period is the period.
        Vec2::from(p.to_array().map(|p| if p < DRIFT_PERIOD as f32 { p } else { 0.0 }))
    }

    /// The dust's velocity now (Bevy world x and z, units a second).
    pub fn velocity(&self) -> Vec2 {
        self.velocity.unwrap_or(DVec2::ZERO).as_vec2()
    }
}

/// Each axis within 0..[`DRIFT_PERIOD`]; 0 where it is not a finite number.
pub fn wrapped(x: DVec2) -> DVec2 {
    DVec2::from(x.to_array().map(|x| {
        let p = x.rem_euclid(DRIFT_PERIOD);
        // A tiny negative number's remainder rounds up to the period itself.
        if p.is_finite() && p < DRIFT_PERIOD { p } else { 0.0 }
    }))
}

/// The dust's colour (linear): the fog's, tinted by the hue of the light on it, its ambient
/// plus its sunlight (divided by the sum's Rec. 709 luminance, each channel held to 0..2; no
/// tint without light). Never a colour of ours: a black fog's dust is black [design].
pub fn dust_colour(fog: [f32; 3], ambient: [f32; 3], sunlight: [f32; 3]) -> [f32; 3] {
    let light: [f32; 3] = std::array::from_fn(|i| held(ambient[i], 0.0, 1e3) + held(sunlight[i], 0.0, 1e3));
    let luminance = 0.2126 * light[0] + 0.7152 * light[1] + 0.0722 * light[2];
    std::array::from_fn(|i| {
        let hue = if luminance > 1e-4 { held(light[i] / luminance, 0.0, 2.0) } else { 1.0 };
        held(fog[i], 0.0, 1.0) * hue
    })
}

/// What the frame's dust is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DustFrame {
    /// 0..[`MOST`]; 0 in an interior.
    pub amount: f32,
    /// Linear, each channel 0..2.
    pub colour: [f32; 3],
    /// Cut to 0 by rain, snow or drops in the air (a log line, a debug view).
    pub wet: bool,
    /// In an interior.
    pub indoors: bool,
}
