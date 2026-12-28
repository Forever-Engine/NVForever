//! Screenshot classification for the ray tracing pipeline check.
use bevy::prelude::*;

/// Of the picture's pixels, the least share of each colour for a pass.
pub const LEAST_SHARE: f64 = 0.02;
/// How much more a colour's leading channels are than the others for its pixel to count, of 255
/// (the frame's tone mapping and grade change the values, not which channels lead).
const LEAD: i32 = 60;

/// The sizes a captured picture is judged by: those of the frames between its asking and its arrival,
/// where none changed in between (the render world counts each change, so a change and its reverse
/// are seen) and the picture is the output's width; none (ask again, no try counted) otherwise.
pub fn paired_sizes(asked: (Option<[UVec2; 2]>, u64), now: (Option<[UVec2; 2]>, u64), picture_width: u32) -> Option<Option<[UVec2; 2]>> {
    if asked.1 != now.1 || asked.0 != now.0 {
        return None;
    }
    match asked.0 {
        Some(a) if a[1].x == picture_width => Some(Some(a)),
        Some(_) => None,
        None => Some(None),
    }
}

/// The spike's squares, in pixels of the main pass (nif_material.wesl `nvf_rt_spike`): a ray aimed
/// at the triangle (a hit) where the square's column and row add up even, away (a miss) where odd.
pub const SQUARE: f32 = 64.0;
/// Pixels this near a square's edge are not judged (filtering, antialiasing and bloom mix there).
const MARGIN: f32 = 3.0;
/// Of the coloured pixels judged, the most that may sit in the other colour's squares.
const MOST_WRONG: f64 = 0.05;

/// A picture's pixels judged against the spike's checkerboard.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// Green in a square where a hit belongs, magenta where a miss belongs.
    pub hit: u64,
    pub miss: u64,
    /// Either colour in the other's square.
    pub wrong: u64,
    /// Pixels judged (away from the squares' edges).
    pub all: u64,
}

/// [`SQUARE`] in the picture's pixels: the main pass's squares scaled by the output over the main
/// pass (an upscaler), then by the picture over the output; as drawn where the sizes are unknown.
pub fn square_in_picture(picture_width: u32, frame: Option<[UVec2; 2]>) -> f32 {
    match frame {
        Some([main, output]) if main.x > 0 && output.x > 0 => SQUARE * (output.x as f32 / main.x as f32) * (picture_width as f32 / output.x as f32),
        _ => SQUARE,
    }
}

/// Whether the main pass's square at a pixel of the picture is a hit's; none near an edge. `square`
/// is [`SQUARE`] in the picture's pixels (the main pass may be drawn smaller and scaled up).
pub fn hit_square(x: u32, y: u32, square: f32) -> Option<bool> {
    let (fx, fy) = ((x as f32 + 0.5) / square, (y as f32 + 0.5) / square);
    let edge = |f: f32| {
        let d = (f - f.round()).abs() * square;
        d < MARGIN
    };
    (!edge(fx) && !edge(fy)).then(|| ((fx.floor() as u32 + fy.floor() as u32) & 1) == 0)
}

/// Each pixel of an 8-bit four-channel picture `width` pixels wide judged.
pub fn classify(bytes: &[u8], width: u32, bgra: bool, square: f32) -> Counts {
    let mut c = Counts::default();
    for (i, px) in bytes.as_chunks::<4>().0.iter().enumerate() {
        let (x, y) = (i as u32 % width.max(1), i as u32 / width.max(1));
        let Some(hit_here) = hit_square(x, y, square) else { continue };
        let (r, g, b) = if bgra { (px[2], px[1], px[0]) } else { (px[0], px[1], px[2]) };
        let (r, g, b) = (i32::from(r), i32::from(g), i32::from(b));
        c.all += 1;
        let green = g > r + LEAD && g > b + LEAD;
        let magenta = r > g + LEAD && b > g + LEAD;
        match (green, magenta, hit_here) {
            (true, _, true) => c.hit += 1,
            (_, true, false) => c.miss += 1,
            (true, _, false) | (_, true, true) => c.wrong += 1,
            _ => {}
        }
    }
    c
}

/// Whether the counts pass: each colour in its own squares over [`LEAST_SHARE`] of the pixels
/// judged, and at most [`MOST_WRONG`] of the coloured ones in the other's.
pub fn passes(c: Counts) -> bool {
    let all = c.all as f64;
    c.all > 0 && c.hit as f64 >= LEAST_SHARE * all && c.miss as f64 >= LEAST_SHARE * all && c.wrong as f64 <= MOST_WRONG * (c.hit + c.miss + c.wrong) as f64
}
