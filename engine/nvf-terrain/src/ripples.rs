//! Ripples on water: rain drops (while the weather is "Rainy") and things moving through
//! the surface (the camera, or the player with `--play`), as a height field around the
//! camera that the water shader adds to its wave normal.
//!
//! WATR DNAM has two sets of ripple settings, "rain" and "displacement" (starting size,
//! force, velocity, falloff, dampner) [documented: names]. Read here as [hypothesis]:
//! a damped wave simulation per set, with `force` the height a drop or a moving body
//! pushes down, `velocity` the wave-equation coefficient (c², kept at the 2-D stability
//! limit 0.5: NVCleanWater stores 0.6 for both) and `falloff` the damping per step (0.985
//! for both). Starting size and dampner are not used (unknown); the drop and wake radii,
//! rain rate and ripple height are tuned by eye. The game's own simulation (grid size,
//! step rate) is not known.
//!
//! The heights reach the GPU by a write into the ripple image's one texture in the render
//! world (`write_ripples`), not by changing the image asset: a changed image waits behind
//! the render world's upload budget (`RenderAssetBytesPerFrame`, limited in play,
//! world.rs), and Bevy drops the image's old texture before it waits and makes a new one
//! after, which the water materials' bind groups (not bindless) did not see until each
//! material was written again. With the one texture the GPU holds the heights of the frame
//! drawn, every frame, whatever the budget [design]. So the profile aid's image totals
//! (`profile changes:` images changed and MB of pixels, profile.rs) no longer count the
//! ripple uploads: they do not go through the image asset.

use bevy::asset::RenderAssetUsages;
use bevy::prelude::*;
use bevy::render::render_asset::RenderAssets;
use bevy::render::render_resource::{Extent3d, TexelCopyBufferLayout, TextureDimension, TextureFormat};
use bevy::render::renderer::RenderQueue;
use bevy::render::texture::GpuImage;
use bevy::render::Extract;
use bevy::render::RenderSystems;
use fnv_world::sky::{RippleParams, Water};
use std::collections::HashMap;

/// Grid cells per side.
pub const N: usize = 256;
/// Game units per grid cell [tuned].
pub const TEXEL: f32 = 4.0;
/// Simulation steps per second [hypothesis].
pub const STEP: f32 = 1.0 / 60.0;
/// Game units of surface height per unit of simulated height [tuned by eye].
const HEIGHT: f32 = 16.0;
/// Rain drops per second over the grid (1024 × 1024 units) [tuned].
pub const DROPS_PER_SECOND: f32 = 240.0;
/// Radii (game units) of a rain drop and of a body moving through the water [tuned].
pub const DROP_RADIUS: f32 = 5.0;
pub const WAKE_RADIUS: f32 = 24.0;
/// A body makes ripples while its reference point is this far below / above the surface:
/// the player's feet, or the free camera [tuned].
pub const WAKE_BELOW: f32 = 150.0;
pub const WAKE_ABOVE: f32 = 40.0;
/// Share of the displacement force a moving body applies per step at full speed
/// (300 units/s), and that a body crossing the surface applies once [tuned].
pub const WAKE_PER_STEP: f32 = 0.03;
pub const SPLASH: f32 = 1.0;

/// Where the body is followed: the worldspace (FormID), the interior cell and
/// [`Streamer::travels`] (door travels so far). Loading a save starts nvforever again
/// (nvf_play `save.rs`), so it needs no key here.
pub type Place = (u32, Option<u32>, u64);

/// One damped wave simulation on the grid.
pub struct Sim {
    pub cur: Vec<f32>,
    pub prev: Vec<f32>,
    pub c2: f32,
    pub falloff: f32,
    pub at_rest: bool,
}

impl Default for Sim {
    fn default() -> Self {
        Self::new()
    }
}

impl Sim {
    pub fn new() -> Sim {
        Sim { cur: vec![0.0; N * N], prev: vec![0.0; N * N], c2: 0.5, falloff: 0.985, at_rest: true }
    }

    pub fn configure(&mut self, p: &RippleParams) {
        self.c2 = p.velocity.clamp(0.0, 0.5);
        self.falloff = p.falloff.clamp(0.0, 1.0);
    }

    /// h' = (2h − h_prev + c²·∇²h) · falloff, edges held at 0.
    /// Returns whether the texture needs updating, including the last step to rest.
    pub fn step(&mut self) -> bool {
        if self.at_rest {
            return false;
        }
        let (c2, k) = (self.c2, self.falloff);
        for y in 1..N - 1 {
            for x in 1..N - 1 {
                let i = y * N + x;
                let h = self.cur[i];
                let lap = self.cur[i - 1] + self.cur[i + 1] + self.cur[i - N] + self.cur[i + N] - 4.0 * h;
                self.prev[i] = (2.0 * h - self.prev[i] + c2 * lap) * k;
            }
        }
        std::mem::swap(&mut self.cur, &mut self.prev);
        self.settle();
        true
    }

    /// [documented: f32::MIN_POSITIVE] Subnormal values can round back to themselves
    /// under damping. Once BOTH time buffers contain only magnitudes below the
    /// smallest normal f32 (2^-126), clear them together. Above this cutoff the
    /// recurrence is unchanged; zeroing cur alone could revive a wave from prev.
    pub fn settle(&mut self) {
        self.at_rest = self.cur.iter().chain(&self.prev).all(|h| h.abs() < f32::MIN_POSITIVE);
        if self.at_rest {
            self.cur.fill(0.0);
            self.prev.fill(0.0);
        }
    }

    /// Move the contents by (−dx, −dy) cells (the grid moved by (dx, dy)).
    pub fn shift(&mut self, dx: i32, dy: i32) {
        if self.at_rest {
            return;
        }
        for buf in [&mut self.cur, &mut self.prev] {
            let old = std::mem::replace(buf, vec![0.0; N * N]);
            for y in 0..N as i32 {
                let sy = y + dy;
                if !(0..N as i32).contains(&sy) {
                    continue;
                }
                for x in 0..N as i32 {
                    let sx = x + dx;
                    if (0..N as i32).contains(&sx) {
                        buf[(y as usize) * N + x as usize] = old[(sy as usize) * N + sx as usize];
                    }
                }
            }
            clear_border(buf);
        }
        self.settle();
    }

    /// Push the surface down by `amount` (cone of `radius` cells) at grid point (x, y),
    /// raising a ring out to twice the radius by the same volume (so rain does not
    /// lower the water on average).
    pub fn impulse(&mut self, x: f32, y: f32, radius: f32, amount: f32) -> bool {
        let r = radius.max(1.0);
        let (x0, x1) = ((x - 2.0 * r).floor().max(1.0) as usize, ((x + 2.0 * r).ceil() as usize).min(N - 2));
        let (y0, y1) = ((y - 2.0 * r).floor().max(1.0) as usize, ((y + 2.0 * r).ceil() as usize).min(N - 2));
        let shape = |d: f32| {
            if d < r {
                -(1.0 - d / r)
            } else if d < 2.0 * r {
                1.0 - (d - 1.5 * r).abs() / (0.5 * r)
            } else {
                0.0
            }
        };
        let cells = || (y0..=y1).flat_map(move |gy| (x0..=x1).map(move |gx| (gx, gy)));
        let dist = |gx: usize, gy: usize| ((gx as f32 - x).powi(2) + (gy as f32 - y).powi(2)).sqrt();
        let (mut down, mut up) = (0.0, 0.0);
        for (gx, gy) in cells() {
            let s = shape(dist(gx, gy));
            if s < 0.0 { down -= s } else { up += s }
        }
        let ring = if up > 0.0 { down / up } else { 0.0 };
        let mut changed = false;
        for (gx, gy) in cells() {
            let s = shape(dist(gx, gy));
            let h = &mut self.cur[gy * N + gx];
            let old = *h;
            *h += amount * if s < 0.0 { s } else { s * ring };
            changed |= *h != old;
        }
        if changed {
            self.at_rest = false;
        }
        changed
    }
}

/// [design] Zero the one-cell border of a grid buffer. `Sim::step` updates only the
/// interior and reads the border as the fixed 0 edge, so the border is not simulated: a
/// value `Sim::shift` moved into it would stay there forever (across every buffer swap),
/// show as a frozen value at the edge of the texture and keep the grid from coming to rest.
fn clear_border(buf: &mut [f32]) {
    buf[..N].fill(0.0);
    buf[(N - 1) * N..].fill(0.0);
    for y in 1..N - 1 {
        buf[y * N] = 0.0;
        buf[y * N + N - 1] = 0.0;
    }
}

#[derive(Resource)]
pub struct Ripples {
    /// Made once (zeros) and never changed as an asset: the heights are written into its
    /// texture in the render world (module notes).
    pub image: Handle<Image>,
    /// The heights last uploaded (R32Float, little-endian), and how many uploads so far:
    /// the render world writes the bytes into the texture when the count moves.
    pub bytes: Vec<u8>,
    pub sent: u64,
    pub rain: Sim,
    pub wake: Sim,
    /// Game-space grid cell of index (0, 0).
    pub origin: IVec2,
    pub acc: f32,
    pub drops: f32,
    rng: u64,
    /// The body's last position and its height relative to the water.
    pub last: Option<(Vec3, f32)>,
    /// Where the body was last followed ([`Place`]).
    pub place: Option<Place>,
    pub types: HashMap<u32, Option<Water>>,
    pub configured: Option<u32>,
    pub texture_dirty: bool,
}

impl Ripples {
    pub fn new(image: Handle<Image>) -> Self {
        Self {
            image,
            bytes: vec![0; N * N * 4],
            sent: 0,
            rain: Sim::new(),
            wake: Sim::new(),
            origin: IVec2::ZERO,
            acc: 0.0,
            drops: 0.0,
            rng: 0x9E37_79B9_7F4A_7C15,
            last: None,
            place: None,
            types: HashMap::new(),
            configured: None,
            texture_dirty: false,
        }
    }

    pub fn follow(&mut self, want: IVec2) {
        let d = want - self.origin;
        if d == IVec2::ZERO {
            return;
        }
        let was_active = !self.rain.at_rest || !self.wake.at_rest;
        if d.x.abs() >= N as i32 || d.y.abs() >= N as i32 {
            self.rain = Sim::new();
            self.wake = Sim::new();
            self.configured = None;
        } else {
            self.rain.shift(d.x, d.y);
            self.wake.shift(d.x, d.y);
        }
        self.origin = want;
        // Active waves retain the existing upload timing (the next fixed step).
        // If moving the grid removed the last wave, no step will dirty it again.
        self.texture_dirty |= was_active && self.rain.at_rest && self.wake.at_rest;
    }

    /// Start over in `place` when it is not the last one: a door travel, a fast travel,
    /// `coc` or a worldspace switch moved the body without crossing the space between,
    /// so its last position is not where it came from and the waves are another place's.
    /// The body's last position goes (no splash from the jump) and both grids come to rest
    /// (their zeros uploaded, when they held waves). Returns whether it started over.
    pub fn arrive(&mut self, place: Place) -> bool {
        if self.place == Some(place) {
            return false;
        }
        self.place = Some(place);
        self.last = None;
        let was_active = !self.rain.at_rest || !self.wake.at_rest;
        if was_active {
            self.rain = Sim::new();
            self.wake = Sim::new();
            self.texture_dirty = true;
        }
        // Read the new place's water type's settings again.
        self.configured = None;
        self.acc = 0.0;
        self.drops = 0.0;
        true
    }

    pub fn step(&mut self) {
        let rain = self.rain.step();
        let wake = self.wake.step();
        self.texture_dirty |= rain || wake;
    }

    /// Put the grids' heights in [`Self::bytes`] for the render world, when they changed.
    pub fn upload(&mut self) -> bool {
        if !self.texture_dirty {
            return false;
        }
        for ((a, b), pixel) in self.rain.cur.iter().zip(&self.wake.cur).zip(self.bytes.as_chunks_mut::<4>().0) {
            pixel.copy_from_slice(&(a + b).to_le_bytes());
        }
        self.sent += 1;
        self.texture_dirty = false;
        true
    }

    /// Both grids at rest and their final clear uploaded: the bytes are all zeros, and
    /// the render world writes them into the texture in the frame they are extracted, so
    /// the texture the frame draws with holds only zeros ([`RippleUpload`]). The shader's
    /// ripple slope is then exactly 0 wherever the grid lies and whatever the height scale
    /// (`ripple_slope`, water.wesl: the differences of zero heights), so the uniform need
    /// not follow the camera.
    pub fn quiet(&self) -> bool {
        self.rain.at_rest && self.wake.at_rest && !self.texture_dirty
    }

    /// Shader uniform: game x, y of the grid's corner, units per cell, height scale (0:
    /// no ripples).
    pub fn uniform(&self, active: bool) -> Vec4 {
        let o = self.origin.as_vec2() * TEXEL;
        Vec4::new(o.x, o.y, TEXEL, if active { HEIGHT } else { 0.0 })
    }

    pub fn random(&mut self) -> f32 {
        // xorshift64*
        self.rng ^= self.rng >> 12;
        self.rng ^= self.rng << 25;
        self.rng ^= self.rng >> 27;
        ((self.rng.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 40) as f32) / (1u64 << 24) as f32
    }
}

/// The ripples' render-world system and its place: after the render assets are prepared
/// (`PrepareResources` follows `PrepareAssets`; the write reads the image's GPU copy,
/// which `prepare_assets::<GpuImage>` writes, so the order holds), before the frame draws.
pub fn render_systems() -> bevy::ecs::schedule::ScheduleConfigs<bevy::ecs::system::ScheduleSystem> {
    write_ripples.in_set(RenderSystems::PrepareResources)
}

/// The render world's copy of the heights to write into the ripple texture.
#[derive(Resource, Default)]
pub struct RippleUpload {
    image: Option<AssetId<Image>>,
    /// [`Ripples::sent`] of the bytes held.
    pub seen: u64,
    pub bytes: Vec<u8>,
    /// Not yet written into the texture.
    pub pending: bool,
}

impl RippleUpload {
    /// Take the main world's heights when they changed since the last extraction.
    pub fn receive(&mut self, rp: &Ripples) {
        self.image = Some(rp.image.id());
        if rp.sent != self.seen {
            self.seen = rp.sent;
            self.bytes.clone_from(&rp.bytes);
            self.pending = true;
        }
    }

    /// The bytes to write into the texture now: the newest received, once the image's
    /// texture exists (`texture_ready`); until then they stay pending.
    pub fn take_write(&mut self, texture_ready: bool) -> Option<&[u8]> {
        if !self.pending || !texture_ready {
            return None;
        }
        self.pending = false;
        (self.bytes.len() == N * N * 4).then_some(self.bytes.as_slice())
    }
}

pub fn extract_ripples(ripples: Extract<Option<Res<Ripples>>>, mut upload: ResMut<RippleUpload>) {
    if let Some(rp) = ripples.as_deref() {
        upload.receive(rp);
    }
}

/// Write the extracted heights into the ripple image's texture, after the render assets
/// are prepared and before the frame is drawn (the queue's writes go ahead of the frame's
/// command buffers). The image asset never changes after it is made, so its texture is
/// never made again and every water material's bind group keeps pointing at it. Until the
/// image's first preparation (start-up) the write waits ([`RippleUpload::take_write`]).
/// The unit tests cover what is written when and where the system runs; the GPU write
/// itself needs a device, and is covered by the smoke scenarios with rain and water
/// (tools/smoke/scenarios/, those that list ripples.rs) [design].
pub fn write_ripples(mut upload: ResMut<RippleUpload>, images: Res<RenderAssets<GpuImage>>, queue: Res<RenderQueue>) {
    let gpu = upload.image.and_then(|id| images.get(id));
    let Some(bytes) = upload.take_write(gpu.is_some()) else { return };
    let Some(gpu) = gpu else { return };
    queue.write_texture(
        gpu.texture.as_image_copy(),
        bytes,
        TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(N as u32 * 4), rows_per_image: Some(N as u32) },
        Extent3d { width: N as u32, height: N as u32, depth_or_array_layers: 1 },
    );
}

pub fn setup_ripples(mut commands: Commands, mut images: ResMut<Assets<Image>>) {
    let image = Image::new(
        Extent3d { width: N as u32, height: N as u32, depth_or_array_layers: 1 },
        TextureDimension::D2,
        vec![0; N * N * 4],
        TextureFormat::R32Float,
        RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
    );
    commands.insert_resource(Ripples::new(images.add(image)));
}
