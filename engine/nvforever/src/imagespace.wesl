// Image-space grade (imagespace.rs): saturation, tint, brightness and contrast on the
// display (sRGB) values of the tonemapped picture [hypothesis, see imagespace.rs], with the
// screen effects of image space modifiers: double vision and radial blur on the picture
// read, the fade colour over the graded result (docs/spec-notes/image-modifiers.md §5).

import bevy_core_pipeline::fullscreen_vertex_shader::FullscreenVertexOutput;

struct Grade {
    tint: vec4<f32>,
    fade: vec4<f32>,
    // Radial blur: strength, ramp up, start, ramp down.
    radial: vec4<f32>,
    // Radial blur down start, centre x, centre y; double vision strength.
    radial2: vec4<f32>,
    saturation: f32,
    contrast: f32,
    contrast_avg_lum: f32,
    brightness: f32,
    blur: f32,
    time: f32,
    sharp: f32,
    // VATS mode: swipe edge, band, wash, grade (imagespace.rs).
    vats: vec4<f32>,
    // VATS mode: the grade's colour, what a picture's lightness is multiplied by.
    vats_tint: vec4<f32>,
    // Depth of field: strength, distance, range, the target's distance (< 0: the screen
    // centre's); use target, flags, the camera's near plane (imagespace.rs).
    dof: vec4<f32>,
    dof_mode: vec4<f32>,
    // Motion blur: the exposure in frames (0: none), the sharp depth of the player's own
    // body, the longest smear (a part of the screen height); this frame's clip space to
    // the last one's (imagespace.rs).
    motion: vec4<f32>,
    reproject: mat4x4<f32>,
    // Photo mode: warmth, vignette, film grain, letterbox aspect (imagespace.rs).
    photo: vec4<f32>,
    // Photo mode's lens blur (bokeh.rs): the aperture (0: off), the focus (game units),
    // the largest disc (a part of the screen height).
    bokeh: vec4<f32>,
    // Code Mods 0.2 post-process overrides: x chromatic aberration (0..1),
    // y night-vision grade intensity (0..1).
    codemod: vec4<f32>,
    // Visual preset split-toning (tone_presets.rs, #7524): RGB tint and strength (0 off),
    // plus balance (-1..1 in split_params.x).
    split_shadows: vec4<f32>,
    split_highlights: vec4<f32>,
    split_params: vec4<f32>,
    // Visual preset lens and sensor effects (tone_presets.rs): x sensor noise (0..1),
    // y lens distortion (-1..1; >0 barrel, <0 pincushion), z chromatic aberration (0..1).
    lens_fx: vec4<f32>,
}

@group(0) @binding(0) var screen: texture_2d<f32>;
@group(0) @binding(1) var screen_sampler: sampler;
@group(0) @binding(2) var<uniform> grade: Grade;

// Radial blur: how far a point's samples reach towards the centre, as a part of its
// distance from the centre, per unit of strength [hypothesis: the wiki calls strength 2.5
// moderate and 5 strong].
const RADIAL_REACH: f32 = 0.02;
const RADIAL_TAPS: i32 = 12;

// VATS mode's look (docs/design/vats-mode.md §5) [design, after the owner's Dead Eye
// references]: luminance times this amber gives amber mid tones from mid grey; the creamy
// wash; the band's width behind the edge (vats_mode::BAND_WIDTH) and the edge's softness,
// as shares of the screen width; how much the corners darken.
const VATS_WASH: vec3<f32> = vec3<f32>(1.0, 0.95, 0.78);
const VATS_GRADE: f32 = 0.85;
const VATS_BAND: f32 = 0.22;
const VATS_SOFT: f32 = 0.02;
const VATS_VIGNETTE: f32 = 0.35;

// The alpha the Pip-Boy's screen writes (nvf_assets NifSurface::pipboy_screen): those pixels
// skip the scene's grade. The original's screen reads about the same indoors and at dusk
// [observed: playtest shots of the original, 2026-11-05, docs/spec-notes/pipboy.md §3], where
// this engine's grade would move it: clear weather at noon brightens by 1.3 [observed: this
// engine's log, `sky:`]. That it stays out at every hour is [hypothesis]. Screen effects (VATS,
// the fade) still cover it.
const SCREEN_MARK: f32 = 0.25;

fn to_srgb(c: vec3<f32>) -> vec3<f32> {
    return select(1.055 * pow(c, vec3(1.0 / 2.4)) - 0.055, c * 12.92, c <= vec3(0.0031308));
}

fn to_linear(c: vec3<f32>) -> vec3<f32> {
    return select(pow((c + 0.055) / 1.055, vec3(2.4)), c / 12.92, c <= vec3(0.04045));
}

// Bilinear sample of `screen` at `uv` when lens distortion warps coordinates:
// FullscreenMaterial's default sampler is nearest-neighbour, so RGB is interpolated
// across the four surrounding texels while alpha comes from the nearest texel so
// SCREEN_MARK (0.25) never bleeds.
fn sample_bilinear(uv: vec2<f32>) -> vec4<f32> {
    let dims_i = vec2<i32>(textureDimensions(screen));
    let dims = vec2<f32>(dims_i);
    let max_p = max(dims_i - vec2(1), vec2(0));
    let clamped = clamp(uv, vec2(0.0), vec2(1.0));
    let coord = clamped * dims - vec2(0.5);
    let p0 = vec2<i32>(floor(coord));
    let f = clamp(coord - vec2<f32>(p0), vec2(0.0), vec2(1.0));
    let s00 = textureLoad(screen, clamp(p0, vec2(0), max_p), 0);
    let s10 = textureLoad(screen, clamp(p0 + vec2(1, 0), vec2(0), max_p), 0);
    let s01 = textureLoad(screen, clamp(p0 + vec2(0, 1), vec2(0), max_p), 0);
    let s11 = textureLoad(screen, clamp(p0 + vec2(1, 1), vec2(0), max_p), 0);
    let top = mix(s00.rgb, s10.rgb, f.x);
    let bot = mix(s01.rgb, s11.rgb, f.x);
    let rgb = mix(top, bot, f.y);
    let a = select(select(s00.a, s10.a, f.x >= 0.5), select(s01.a, s11.a, f.x >= 0.5), f.y >= 0.5);
    return vec4(rgb, a);
}

fn scene(uv: vec2<f32>) -> vec3<f32> {
    if abs(grade.lens_fx.y) > 1.0e-5 {
        return sample_bilinear(uv).rgb;
    }
    return textureSampleLevel(screen, screen_sampler, clamp(uv, vec2(0.0), vec2(1.0)), 0.0).rgb;
}

// Smooth radial Brown-Conrady lens distortion with automatic zoom-to-fit edge scaling so
// every screen corner stays inside [0, 1] with no black borders or edge clamp streaks [design].
fn distort_uv(uv: vec2<f32>, strength: f32) -> vec2<f32> {
    let ndc = (uv - vec2<f32>(0.5)) * 2.0;
    let r2 = dot(ndc, ndc);
    if strength > 0.0 {
        // Barrel distortion: corners (r^2 = 2) reach the texture boundary.
        let k = strength * 0.25;
        return ndc * ((1.0 + k * r2) / (1.0 + 2.0 * k)) * 0.5 + vec2<f32>(0.5);
    }
    // Pincushion distortion: edge midpoints (r^2 = 1) reach the texture boundary.
    let k = -strength * 0.25;
    return ndc * ((1.0 + k) / (1.0 + k * r2)) * 0.5 + vec2<f32>(0.5);
}

// Fast 3-channel integer hash in [0, 1) from pixel coordinates and frame seed for digital
// camera sensor noise (avoids sine-hash striping at high resolutions) [design].
fn sensor_hash3(px: vec2<u32>, frame: u32) -> vec3<f32> {
    var v = vec3<u32>(px.x, px.y, frame);
    v = v * 1664525u + vec3<u32>(1013904223u);
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    v ^= v >> vec3<u32>(16u);
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    return vec3<f32>(v >> vec3<u32>(8u)) * (1.0 / 16777216.0);
}

// Lateral radial RGB separation around `uv`, composing Code Mods CA (linear 0.012 scale)
// with preset CA (smooth edge-weighted dispersion) [design]. Returns zero when both are 0.
fn ca_offset(uv: vec2<f32>) -> vec2<f32> {
    let ca_codemod = max(grade.codemod.x, 0.0);
    let ca_preset = max(grade.lens_fx.z, 0.0);
    if ca_codemod <= 0.0 && ca_preset <= 0.0 {
        return vec2<f32>(0.0);
    }
    let centered = uv - vec2<f32>(0.5);
    let r = length(centered) * 1.41421356;
    let offset_scale = min(0.012 * ca_codemod + 0.018 * ca_preset * r, 0.03);
    return centered * offset_scale;
}

// Scene sample at `uv` with combined lateral chromatic aberration preserved.
fn sample_scene_ca(uv: vec2<f32>) -> vec3<f32> {
    let base = scene(uv);
    let dir = ca_offset(uv);
    if all(dir == vec2<f32>(0.0)) {
        return base;
    }
    return vec3(
        scene(uv + dir).r,
        base.g,
        scene(uv - dir).b,
    );
}

// The picture at a point, doubled: two copies `half` apart to each side.
fn doubled(uv: vec2<f32>, half: f32) -> vec3<f32> {
    if half <= 0.0 {
        return sample_scene_ca(uv);
    }
    return 0.5 * (sample_scene_ca(uv + vec2(half, 0.0)) + sample_scene_ca(uv - vec2(half, 0.0)));
}

// How strongly a point is blurred: nothing inside `start` (a distance from the centre, 1
// at the far corner of a centred screen), rising at a rate set by ramp up (0 never, 1 at
// once), and falling again from `down start` at a rate set by ramp down.
fn radial_amount(uv: vec2<f32>, centre: vec2<f32>) -> f32 {
    let d = length((uv - centre) * 2.0) / 1.41421356;
    let up_rate = grade.radial.y;
    var up = 0.0;
    if up_rate >= 1.0 {
        up = step(grade.radial.z, d);
    } else if up_rate > 0.0 {
        up = clamp((d - grade.radial.z) * up_rate / (1.0 - up_rate), 0.0, 1.0);
    }
    let down_rate = grade.radial.w;
    var down = 1.0;
    if down_rate >= 1.0 {
        down = 1.0 - step(grade.radial2.x, d);
    } else if down_rate > 0.0 {
        down = 1.0 - clamp((d - grade.radial2.x) * down_rate / (1.0 - down_rate), 0.0, 1.0);
    }
    return grade.radial.x * up * down;
}

@fragment
fn fragment(in: FullscreenVertexOutput) -> @location(0) vec4<f32> {
    let distort_on = abs(grade.lens_fx.y) > 1.0e-5;
    var sample_uv = in.uv;
    var src: vec4<f32>;
    if distort_on {
        sample_uv = distort_uv(in.uv, grade.lens_fx.y);
        src = sample_bilinear(sample_uv);
    } else {
        src = textureSample(screen, screen_sampler, sample_uv);
    }
    var lin = src.rgb;
    let ca_dir = ca_offset(sample_uv);
    let has_ca = any(ca_dir != vec2<f32>(0.0));
    let double_vision = grade.radial2.w;
    if double_vision > 0.0 || grade.radial.x > 0.0 {
        // The two copies swing between 0.2 and 1 of the strength, as a part of the screen
        // width [hypothesis: the wiki says the effect animates by itself].
        let half = 0.5 * double_vision * (0.6 + 0.4 * sin(grade.time * 1.5));
        let centre = grade.radial2.yz;
        let amount = radial_amount(sample_uv, centre) * RADIAL_REACH;
        if amount > 0.0 {
            var acc = vec3(0.0);
            for (var i = 0; i < RADIAL_TAPS; i++) {
                let t = f32(i) / f32(RADIAL_TAPS - 1);
                acc += doubled(centre + (sample_uv - centre) * (1.0 - amount * t), half);
            }
            lin = acc / f32(RADIAL_TAPS);
        } else {
            // Outside the radial blur region: keep `src.rgb` (plus CA when active) if
            // double vision is off, and sample CA-aware copies when double vision is on.
            if half <= 0.0 {
                if has_ca {
                    lin = vec3(
                        scene(sample_uv + ca_dir).r,
                        lin.g,
                        scene(sample_uv - ca_dir).b,
                    );
                }
            } else {
                lin = doubled(sample_uv, half);
            }
        }
    } else if has_ca {
        lin = vec3(
            scene(sample_uv + ca_dir).r,
            lin.g,
            scene(sample_uv - ca_dir).b,
        );
    }
    var c = to_srgb(clamp(lin, vec3(0.0), vec3(1.0)));
    // HDR output (hdr.rs): light above 1, which an SDR screen clips, is graded apart and
    // added back to the graded picture. With SDR output the tonemapping pass has clipped
    // it already, so this part is zero, and its grade is skipped: of zero it gives zero.
    var excess = max(lin - vec3(1.0), vec3(0.0));
    let has_excess = any(excess > vec3(0.0));
    let marked = abs(src.a - SCREEN_MARK) < 0.02;
    if !marked {
        let lum = dot(c, vec3(0.2125, 0.7154, 0.0721));
        c = mix(vec3(lum), c, grade.saturation);
        c = mix(c, lum * grade.tint.rgb, grade.tint.a);
        c = c * grade.brightness;
        c = mix(vec3(grade.contrast_avg_lum), c, grade.contrast);
        if grade.split_shadows.a > 0.0 || grade.split_highlights.a > 0.0 {
            c = apply_split_tone(clamp(c, vec3(0.0), vec3(1.0)));
        }
        if grade.codemod.y > 0.0 {
            let nv_lum = clamp(dot(c, vec3(0.2125, 0.7154, 0.0721)) * 2.2 + 0.08, 0.0, 1.0);
            let nv_col = vec3(nv_lum * 0.25, nv_lum, nv_lum * 0.35);
            c = mix(c, nv_col, clamp(grade.codemod.y, 0.0, 1.0));
        }
        c = clamp(c, vec3(0.0), vec3(1.0));
        if has_excess {
            let le = dot(excess, vec3(0.2125, 0.7154, 0.0721));
            excess = mix(vec3(le), excess, grade.saturation);
            excess = mix(excess, le * grade.tint.rgb, grade.tint.a);
            excess = max(excess * grade.brightness, vec3(0.0));
        }
        if has_excess && grade.split_highlights.a > 0.0 {
            let t = grade.split_highlights.rgb;
            let tl = dot(t, vec3(0.2125, 0.7154, 0.0721));
            let factor = max(vec3(1.0) + 0.5 * (t - vec3(tl)) * grade.split_highlights.a, vec3(0.0));
            excess = excess * factor;
        }
    }
    // VATS mode: the amber grade left of the swipe's edge, the band riding the edge, the
    // wash over the whole screen.
    let vats = grade.vats;
    if grade.vats_tint.a > 0.0 {
        // The classic style: no colour over the picture, only less light, down to the
        // tint's fourth figure at full strength (imagespace.rs).
        c = c * mix(1.0, grade.vats_tint.a, clamp(vats.w, 0.0, 1.0));
        excess = excess * mix(1.0, grade.vats_tint.a, clamp(vats.w, 0.0, 1.0));
    } else if vats.y > 0.0 || vats.z > 0.0 || vats.w > 0.0 {
        let x = in.uv.x;
        let behind = 1.0 - smoothstep(vats.x - VATS_SOFT, vats.x + VATS_SOFT, x);
        let l = dot(c, vec3(0.2125, 0.7154, 0.0721));
        let corner = 1.0 - VATS_VIGNETTE * smoothstep(0.4, 1.35, length((in.uv - vec2(0.5)) * 2.0));
        let amber = clamp(vec3(l) * grade.vats_tint.rgb, vec3(0.0), vec3(1.0)) * corner;
        c = mix(c, amber, clamp(vats.w * VATS_GRADE * behind, 0.0, 1.0));
        excess = excess * (1.0 - clamp(vats.w * VATS_GRADE * behind, 0.0, 1.0));
        let band = vats.y * smoothstep(vats.x - VATS_BAND, vats.x, x) * behind;
        c = mix(c, VATS_WASH, clamp(band + vats.z, 0.0, 1.0));
        excess = excess * (1.0 - clamp(band + vats.z, 0.0, 1.0));
    }
    // The fade colour covers the graded picture [observed: the opening is white while a
    // modifier holds the brightness at zero, image-modifiers.md §5].
    c = mix(c, grade.fade.rgb, clamp(grade.fade.a, 0.0, 1.0));
    excess = excess * (1.0 - clamp(grade.fade.a, 0.0, 1.0));
    c = photo_look(c, in.uv);
    return vec4(to_linear(clamp(c, vec3(0.0), vec3(1.0))) + excess, select(src.a, 1.0, marked));
}

// Photo mode's look (nvf_play_photo::photo_mode) on the display values [design]: warmth leans
// the colours towards orange or blue, the vignette darkens towards the corners, film grain
// adds a fresh noise each frame, and letterbox bars cover what lies outside the aspect
// chosen. All off (0) outside photo mode.
fn photo_look(col: vec3<f32>, uv: vec2<f32>) -> vec3<f32> {
    let p = grade.photo;
    var c = col;
    if p.x != 0.0 {
        c = c * vec3(1.0 + 0.14 * p.x, 1.0 + 0.03 * p.x, 1.0 - 0.14 * p.x);
    }
    if p.y > 0.0 {
        let r = length(uv - vec2(0.5)) * 1.4142;
        c = c * (1.0 - p.y * smoothstep(0.35, 1.05, r));
    }
    if p.z > 0.0 {
        let dims = vec2<f32>(textureDimensions(screen));
        let px = floor(uv * dims);
        let n = fract(sin(dot(px + vec2(fract(grade.time * 7.13) * 431.0, fract(grade.time * 3.71) * 173.0), vec2(12.9898, 78.233))) * 43758.547);
        c = c + vec3((n - 0.5) * 0.22 * p.z);
    }
    if grade.lens_fx.x > 0.0 {
        let dims = vec2<f32>(textureDimensions(screen));
        let px = vec2<u32>(max(floor(uv * dims), vec2<f32>(0.0)));
        let frame = u32(fract(max(grade.time, 0.0) * (1.0 / 4096.0)) * 983040.0);
        let h1 = sensor_hash3(px, frame);
        let h2 = sensor_hash3(px, frame ^ 0x9e3779b9u);
        // Triangular zero-mean RGB noise split into luma shot noise and shadow-weighted
        // RGB chroma read noise (distinct from monochromatic film_grain) [design].
        let tri = h1 - h2;
        let lum = dot(c, vec3<f32>(0.2125, 0.7154, 0.0721));
        let shadow_w = mix(1.0, 0.22, smoothstep(0.0, 0.85, lum));
        let luma_n = dot(tri, vec3<f32>(0.299, 0.587, 0.114));
        let chroma_n = (tri - vec3<f32>(luma_n)) * vec3<f32>(1.15, 0.75, 1.25);
        c = c + (vec3<f32>(luma_n) * 0.45 + chroma_n * 0.85) * shadow_w * (0.26 * grade.lens_fx.x);
    }
    if p.w > 0.0 {
        let dims = vec2<f32>(textureDimensions(screen));
        let screen_aspect = dims.x / dims.y;
        if p.w > screen_aspect {
            // Bars above and below.
            let keep = screen_aspect / p.w;
            if abs(uv.y - 0.5) > 0.5 * keep {
                c = vec3(0.0);
            }
        } else if p.w < screen_aspect {
            // Bars at the sides.
            let keep = p.w / screen_aspect;
            if abs(uv.x - 0.5) > 0.5 * keep {
                c = vec3(0.0);
            }
        }
    }
    return clamp(c, vec3(0.0), vec3(1.0));
}

// Pegtop soft-light blend: exact identity at base 0, base 1, and neutral blend 0.5 [design].
fn soft_light(base: vec3<f32>, blend: vec3<f32>) -> vec3<f32> {
    return (vec3(1.0) - 2.0 * blend) * base * base + 2.0 * blend * base;
}

// Luminance-preserving shadow/highlight split-toning on sRGB display values (#7524) [design]:
// tints are centred around their own luminance so neutral grey/white is an exact no-op and
// pure black/white stay anchored. Runs inside `if !marked` so Pip-Boy screen pixels, VATS,
// IMAD fades and letterbox bars are untouched.
fn apply_split_tone(col: vec3<f32>) -> vec3<f32> {
    let sh_str = grade.split_shadows.a;
    let hi_str = grade.split_highlights.a;
    let lum = dot(col, vec3(0.2125, 0.7154, 0.0721));
    let pivot = clamp(0.5 + 0.35 * grade.split_params.x, 0.15, 0.85);
    let w_hi = smoothstep(max(pivot - 0.35, 0.0), min(pivot + 0.35, 1.0), lum);
    let w_sh = 1.0 - w_hi;
    var c = col;
    if sh_str > 0.0 {
        let t = grade.split_shadows.rgb;
        let tl = dot(t, vec3(0.2125, 0.7154, 0.0721));
        let chroma = clamp(vec3(0.5) + (t - vec3(tl)), vec3(0.0), vec3(1.0));
        c = mix(c, soft_light(c, chroma), clamp(sh_str * w_sh, 0.0, 1.0));
    }
    if hi_str > 0.0 {
        let t = grade.split_highlights.rgb;
        let tl = dot(t, vec3(0.2125, 0.7154, 0.0721));
        let chroma = clamp(vec3(0.5) + (t - vec3(tl)), vec3(0.0), vec3(1.0));
        c = mix(c, soft_light(c, chroma), clamp(hi_str * w_hi, 0.0, 1.0));
    }
    return clamp(c, vec3(0.0), vec3(1.0));
}
