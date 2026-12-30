//! Antialiased vector chart, diagram, and HUD bar builders for Quick View [design].
//!
//! Each helper emits [`VectorLayer`] entries (a `vector_menu::Drawing` tinted with a single
//! `Color`), which `quick_loot::spawn_panel` renders via `vector_menu::spawn`.

use super::model::WeaponCalc;
use crate::vector_hud;
use crate::vector_menu::Drawing;
use bevy::prelude::{Alpha, Color};
use std::f32::consts::TAU;

/// Quick View semantic palette (matching the finalized v28 mock-up) [design].
pub const AMBER: Color = Color::srgb(1.0, 183.0 / 255.0, 73.0 / 255.0);
pub const LIGHT: Color = Color::srgb(1.0, 202.0 / 255.0, 113.0 / 255.0);
pub const DIM: Color = Color::srgb(230.0 / 255.0, 170.0 / 255.0, 88.0 / 255.0);
pub const GOOD: Color = Color::srgb(178.0 / 255.0, 228.0 / 255.0, 129.0 / 255.0);
pub const BAD: Color = Color::srgb(1.0, 135.0 / 255.0, 101.0 / 255.0);
pub const ICE: Color = Color::srgb(144.0 / 255.0, 224.0 / 255.0, 235.0 / 255.0);
pub const TRACK: Color = Color::srgb(83.0 / 255.0, 59.0 / 255.0, 27.0 / 255.0);

/// One colored vector layer positioned at `(x, y)` in Quick View layout units.
#[derive(Clone, Debug, PartialEq)]
pub struct VectorLayer {
    pub x: f32,
    pub y: f32,
    pub color: Color,
    pub drawing: Drawing,
}

/// Add a stroked line segment `(x0, y0) -> (x1, y1)` of thickness `w` to `d`.
fn push_segment(d: &mut Drawing, x0: f32, y0: f32, x1: f32, y1: f32, w: f32) {
    let dx = x1 - x0;
    let dy = y1 - y0;
    let len = (dx * dx + dy * dy).sqrt();
    if len < 1e-4 {
        return;
    }
    let hw = w * 0.5;
    let nx = -dy / len * hw;
    let ny = dx / len * hw;
    d.parts.push(vector_hud::poly(&[
        (x0 + nx, y0 + ny),
        (x1 + nx, y1 + ny),
        (x1 - nx, y1 - ny),
        (x0 - nx, y0 - ny),
    ]));
}

/// Add a dashed line segment `(x0, y0) -> (x1, y1)` to `d`.
#[allow(clippy::too_many_arguments)]
fn push_dashed(d: &mut Drawing, x0: f32, y0: f32, x1: f32, y1: f32, w: f32, dash: f32, gap: f32) {
    let dx = x1 - x0;
    let dy = y1 - y0;
    let len = (dx * dx + dy * dy).sqrt();
    if len < 1e-4 {
        return;
    }
    let ux = dx / len;
    let uy = dy / len;
    let mut t = 0.0;
    while t < len {
        let end = (t + dash).min(len);
        push_segment(d, x0 + ux * t, y0 + uy * t, x0 + ux * end, y0 + uy * end, w);
        t += dash + gap;
    }
}

/// Add a filled circle (regular polygon) centered at `(cx, cy)` with radius `r`.
fn push_disc(d: &mut Drawing, cx: f32, cy: f32, r: f32, segs: usize) {
    let pts: Vec<(f32, f32)> = (0..segs)
        .map(|i| {
            let a = TAU * (i as f32) / (segs as f32);
            (cx + r * a.cos(), cy + r * a.sin())
        })
        .collect();
    d.parts.push(vector_hud::poly(&pts));
}

/// Add a circle outline (ring) centered at `(cx, cy)` with radius `r` and stroke `w`.
fn push_ring(d: &mut Drawing, cx: f32, cy: f32, r: f32, w: f32, segs: usize, dashed: bool) {
    for i in 0..segs {
        if dashed && i % 2 == 1 {
            continue;
        }
        let a0 = TAU * (i as f32) / (segs as f32);
        let a1 = TAU * ((i + 1) as f32) / (segs as f32);
        push_segment(d, cx + r * a0.cos(), cy + r * a0.sin(), cx + r * a1.cos(), cy + r * a1.sin(), w);
    }
}

/// Right-pointing `Before → After` arrow layer for Shift preview.
pub fn arrow_layer(x: f32, y: f32, w: f32, h: f32, color: Color) -> VectorLayer {
    let mut d = Drawing::new(w, h);
    let cy = h * 0.5;
    let shaft_h = (h * 0.28).max(1.5);
    let head_w = (w * 0.34).max(4.0);
    let shaft_x = (w - head_w).max(2.0);
    d.parts.push(vector_hud::poly(&[
        (0.0, cy - shaft_h * 0.5),
        (shaft_x, cy - shaft_h * 0.5),
        (shaft_x, 0.0),
        (w, cy),
        (shaft_x, h),
        (shaft_x, cy + shaft_h * 0.5),
        (0.0, cy + shaft_h * 0.5),
    ]));
    VectorLayer { x, y, color, drawing: d }
}

/// Passive 10-second cumulative damage-over-time graph with `2s / 5s / 10s` milestone markers [design].
///
/// Returns `(layers, y_step)` where the Y-axis ticks are `0, y_step, 2*y_step, 3*y_step`.
pub fn damage_over_time_chart(
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    from: &WeaponCalc,
    to: Option<&WeaponCalc>,
) -> (Vec<VectorLayer>, i32) {
    let hi = from.damage_at(10.0).max(to.map_or(0.0, |v| v.damage_at(10.0))).max(30.0);
    let step = ((hi / 150.0).ceil().max(1.0) as i32) * 50;
    let y_max = (3 * step) as f32;
    let px = |sec: f32| w * (sec / 10.0).clamp(0.0, 1.0);
    let py = |dmg: f32| h - h * (dmg / y_max).clamp(0.0, 1.0);

    let mut grid = Drawing::new(w, h);
    let mut guides = Drawing::new(w, h);
    for i in 0..=3 {
        let yy = py((i * step) as f32);
        let thick = if i == 0 { 1.6 } else { 1.0 };
        grid.parts.push(vector_hud::rect(0.0, yy - thick * 0.5, w, yy + thick * 0.5));
    }
    guides.parts.push(vector_hud::rect(0.0, 0.0, 1.2, h));
    for sec in [2.0f32, 5.0, 10.0] {
        let cx = px(sec);
        push_dashed(&mut guides, cx, 0.0, cx, h, 1.2, 4.0, 4.0);
    }

    let trace = |v: &WeaponCalc| -> Drawing {
        let mut d = Drawing::new(w, h);
        let n = v.shots_at(10.0).min(240);
        let mut cur_x = 0.0f32;
        let mut cur_y = h;
        for i in 0..n {
            let sx = px(v.shot_time(i));
            let sy = py((i + 1) as f32 * v.mean_shot);
            if sx > cur_x + 0.1 {
                push_segment(&mut d, cur_x, cur_y, sx, cur_y, 2.8);
            }
            push_segment(&mut d, sx, cur_y, sx, sy, 2.8);
            cur_x = sx;
            cur_y = sy;
        }
        if cur_x < w {
            push_segment(&mut d, cur_x, cur_y, w, cur_y, 2.8);
        }
        for sec in [2.0f32, 5.0, 10.0] {
            push_disc(&mut d, px(sec), py(v.damage_at(sec)), 4.2, 14);
        }
        d
    };

    let mut layers = vec![
        VectorLayer { x, y, color: DIM.with_alpha(0.28), drawing: grid },
        VectorLayer { x, y, color: LIGHT.with_alpha(0.45), drawing: guides },
        VectorLayer { x, y, color: AMBER, drawing: trace(from) },
    ];
    if let Some(cand) = to {
        layers.push(VectorLayer { x, y, color: ICE, drawing: trace(cand) });
    }
    (layers, step)
}

/// Passive two-line `Damage blocked per hit` armor comparison (`0..40` incoming hit) [design].
///
/// Amber = equipped total DT (`old_dt`), Ice = prospective total DT (`new_dt`), shaded green/red
/// between the two plateaus, with knee markers and dashed drop lines at `start` and `full`.
pub fn armor_blocked_chart(
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    old_dt: f32,
    new_dt: f32,
) -> (Vec<VectorLayer>, f32) {
    let max_dt = old_dt.max(new_dt);
    let y_max = ((max_dt / 5.0).ceil().max(4.0)) * 5.0;
    let x_max = (y_max / 0.8).max(40.0);
    let px = |hit: f32| w * (hit / x_max).clamp(0.0, 1.0);
    let py = |blk: f32| h - h * (blk / y_max).clamp(0.0, 1.0);

    let mut grid = Drawing::new(w, h);
    let ticks = (y_max / 5.0).round() as i32;
    for i in 0..=ticks {
        let yy = py((i * 5) as f32);
        let thick = if i == 0 { 1.6 } else { 1.0 };
        grid.parts.push(vector_hud::rect(0.0, yy - thick * 0.5, w, yy + thick * 0.5));
    }
    for hit in [0.0f32, 10.0, 20.0, 30.0, 40.0] {
        if hit <= x_max {
            let cx = px(hit);
            grid.parts.push(vector_hud::rect(cx - 0.6, 0.0, cx + 0.6, h));
        }
    }

    let old_knee = (old_dt / 0.8).min(x_max);
    let new_knee = (new_dt / 0.8).min(x_max);
    let diff = new_dt - old_dt;
    let shade_color = if diff > 0.01 { GOOD } else if diff < -0.01 { BAD } else { AMBER };

    let mut layers = vec![VectorLayer { x, y, color: DIM.with_alpha(0.28), drawing: grid }];

    // Shaded delta band between the two curves
    if diff.abs() > 0.01 {
        let low_dt = old_dt.min(new_dt);
        let high_dt = old_dt.max(new_dt);
        let start = (low_dt / 0.8).min(x_max);
        let full = (high_dt / 0.8).min(x_max);
        let mut band = Drawing::new(w, h);
        band.parts.push(vector_hud::poly(&[
            (px(start), py(low_dt)),
            (px(full), py(high_dt)),
            (w, py(high_dt)),
            (w, py(low_dt)),
        ]));
        layers.push(VectorLayer { x, y, color: shade_color.with_alpha(0.22), drawing: band });
    }

    // Equipped (amber) curve + knee marker + drop line
    let mut old_draw = Drawing::new(w, h);
    push_segment(&mut old_draw, px(0.0), py(0.0), px(old_knee), py(old_dt), 2.8);
    push_segment(&mut old_draw, px(old_knee), py(old_dt), w, py(old_dt), 2.8);
    if diff.abs() > 0.01 {
        push_dashed(&mut old_draw, px(old_knee), py(old_dt), px(old_knee), h, 1.2, 4.0, 4.0);
        push_disc(&mut old_draw, px(old_knee), py(old_dt), 4.0, 14);
    }
    layers.push(VectorLayer { x, y, color: AMBER, drawing: old_draw });

    // Prospective (ice) curve + knee marker + drop line
    let mut new_draw = Drawing::new(w, h);
    push_segment(&mut new_draw, px(0.0), py(0.0), px(new_knee), py(new_dt), 2.8);
    push_segment(&mut new_draw, px(new_knee), py(new_dt), w, py(new_dt), 2.8);
    if diff.abs() > 0.01 {
        push_dashed(&mut new_draw, px(new_knee), py(new_dt), px(new_knee), h, 1.2, 4.0, 4.0);
        push_disc(&mut new_draw, px(new_knee), py(new_dt), 4.0, 14);
    }
    layers.push(VectorLayer { x, y, color: ICE, drawing: new_draw });

    (layers, y_max)
}

/// Steady `Before → After` accuracy circles diagram [design].
pub fn accuracy_circles_diagram(
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    spread_before: f32,
    spread_after: f32,
) -> Vec<VectorLayer> {
    let r_max = (h * 0.42).min(w * 0.19);
    let ratio = (spread_after / spread_before.max(0.01)).clamp(0.08, 1.0);
    let r_after = (r_max * ratio).max(3.5);
    let cy = h * 0.5;
    let cx_left = w * 0.25;
    let cx_right = w * 0.75;

    let mut ref_rings = Drawing::new(w, h);
    push_ring(&mut ref_rings, cx_left, cy, r_max, 1.4, 36, true);
    push_ring(&mut ref_rings, cx_right, cy, r_max, 1.4, 36, true);

    let build_target = |cx: f32, r: f32| -> Drawing {
        let mut d = Drawing::new(w, h);
        push_ring(&mut d, cx, cy, r, (r * 0.08).clamp(1.5, 2.4), 36, false);
        let tick_out = r * 1.22;
        let tick_in = r * 0.80;
        let tw = (r * 0.07).clamp(1.4, 2.2);
        push_segment(&mut d, cx - tick_out, cy, cx - tick_in, cy, tw);
        push_segment(&mut d, cx + tick_in, cy, cx + tick_out, cy, tw);
        push_segment(&mut d, cx, cy - tick_out, cx, cy - tick_in, tw);
        push_segment(&mut d, cx, cy + tick_in, cx, cy + tick_out, tw);
        push_disc(&mut d, cx, cy, (r * 0.08).clamp(1.5, 2.8), 12);
        d
    };

    let mut fill_left = Drawing::new(w, h);
    push_disc(&mut fill_left, cx_left, cy, r_max, 36);
    let mut fill_right = Drawing::new(w, h);
    push_disc(&mut fill_right, cx_right, cy, r_after, 36);

    let arrow_w = 24.0;
    let arrow_h = 14.0;
    vec![
        VectorLayer { x, y, color: DIM.with_alpha(0.65), drawing: ref_rings },
        VectorLayer { x, y, color: AMBER.with_alpha(0.14), drawing: fill_left },
        VectorLayer { x, y, color: AMBER, drawing: build_target(cx_left, r_max) },
        VectorLayer { x, y, color: GOOD.with_alpha(0.16), drawing: fill_right },
        VectorLayer { x, y, color: GOOD, drawing: build_target(cx_right, r_after) },
        arrow_layer(x + w * 0.5 - arrow_w * 0.5, y + cy - arrow_h * 0.5, arrow_w, arrow_h, DIM),
    ]
}

/// 24-segment HUD bar (amber base + green/red delta + optional threshold triangle marker) [design].
#[allow(clippy::too_many_arguments)]
pub fn segmented_bar(
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    base: f32,
    after: f32,
    max: f32,
    delta_color: Color,
    threshold: Option<f32>,
) -> Vec<VectorLayer> {
    let max = max.max(1e-4);
    let a = (base / max).clamp(0.0, 1.0) * w;
    let b = (after / max).clamp(0.0, 1.0) * w;

    let mut track = Drawing::new(w, h);
    track.parts.push(vector_hud::rect(0.0, 0.0, w, h));

    let mut base_d = Drawing::new(w, h);
    if a > 0.5 {
        base_d.parts.push(vector_hud::rect(0.0, 0.0, a, h));
    }

    let mut gain_d = Drawing::new(w, h);
    if b > a + 0.5 {
        gain_d.parts.push(vector_hud::rect(a, 0.0, b, h));
    }

    // Dark notch dividers across 24 segments
    let mut notches = Drawing::new(w, h);
    for i in 1..24 {
        let nx = w * (i as f32) / 24.0;
        notches.parts.push(vector_hud::rect(nx - 0.7, 0.0, nx + 0.7, h));
    }

    let mut layers = vec![
        VectorLayer { x, y, color: TRACK, drawing: track },
        VectorLayer { x, y, color: AMBER, drawing: base_d },
        VectorLayer { x, y, color: delta_color, drawing: gain_d },
        VectorLayer { x, y, color: Color::srgba(0.08, 0.06, 0.03, 0.9), drawing: notches },
    ];

    if let Some(th) = threshold {
        let tx = (th / max).clamp(0.0, 1.0) * w;
        let mut mark = Drawing::new(10.0, 7.0);
        mark.parts.push(vector_hud::poly(&[(0.0, 0.0), (10.0, 0.0), (5.0, 7.0)]));
        layers.push(VectorLayer { x: x + tx - 5.0, y: y - 5.0, color: LIGHT, drawing: mark });
    }
    layers
}
