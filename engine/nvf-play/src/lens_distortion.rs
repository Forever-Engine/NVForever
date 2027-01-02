//! Shared radial Brown-Conrady lens distortion math and camera component used by both
//! `nvforever`'s post-process pass (`imagespace.rs`, `imagespace.wesl`) and `nvf-play`'s
//! screen-space consumers (`activate::touch`, `location_markers`, `world_marks`,
//! `nvf-coop-voice::icon`) [design].
//!
//! `LensDistortionWarp.0` mirrors `ImageSpaceGrade::lens_fx.y` (`-1.0..=1.0`, `> 0` barrel,
//! `< 0` pincushion, `0.0` = inactive exact identity).

use bevy::prelude::*;

/// Active radial lens distortion strength written onto each graded camera by
/// `nvforever::imagespace::update_grade`. Absent or `abs(strength) <= 1.0e-5` means exact
/// rectilinear perspective (identity) [design].
#[derive(Component, Clone, Copy, Debug, Default, PartialEq)]
pub struct LensDistortionWarp(pub f32);

/// Inverse mapping from output screen UV (`0..=1`) to source rectilinear UV (`0..=1`).
/// Exact CPU mirror of `imagespace.wesl::distort_uv`.
///
/// Returns `uv` unchanged when `strength` is non-finite or effectively zero.
pub fn distort_uv(uv: Vec2, strength: f32) -> Vec2 {
    if !strength.is_finite() || strength.abs() <= 1.0e-5 {
        return uv;
    }
    let s = strength.clamp(-1.0, 1.0);
    let ndc = (uv - Vec2::splat(0.5)) * 2.0;
    let r2 = ndc.length_squared();
    if s > 0.0 {
        let k = s * 0.25;
        ndc * ((1.0 + k * r2) / (1.0 + 2.0 * k)) * 0.5 + Vec2::splat(0.5)
    } else {
        let k = -s * 0.25;
        ndc * ((1.0 + k) / (1.0 + k * r2)) * 0.5 + Vec2::splat(0.5)
    }
}

/// Inverse lens-distortion mapping from output screen UV (`0..=1`) to source rectilinear UV
/// (`0..=1`), clamped to `[0, 1]` to match shader sampling.
pub fn lens_uv_to_rectilinear_uv(uv: Vec2, strength: f32) -> Vec2 {
    if !strength.is_finite() || strength.abs() <= 1.0e-5 {
        return uv;
    }
    distort_uv(uv, strength).clamp(Vec2::ZERO, Vec2::ONE)
}

/// Forward lens-distortion mapping from source rectilinear UV (`0..=1`) to output screen UV.
/// Exact inverse of [`distort_uv`] on the visible image.
///
/// Returns `None` when pincushion distortion cannot reach the requested rectilinear point
/// (beyond the radial maximum `(1 + k) / (2 * sqrt(k))`). Output coordinates are
/// intentionally unclamped so callers can hide marks shifted outside the viewport.
pub fn rectilinear_uv_to_lens_uv(uv: Vec2, strength: f32) -> Option<Vec2> {
    if !strength.is_finite() || strength.abs() <= 1.0e-5 {
        return Some(uv);
    }
    let s = strength.clamp(-1.0, 1.0);
    let src_ndc = (uv - Vec2::splat(0.5)) * 2.0;
    let r_src_sq = src_ndc.length_squared();
    if r_src_sq <= 1.0e-12 {
        return Some(uv);
    }
    let r_src = r_src_sq.sqrt();
    let ratio = if s > 0.0 {
        // Barrel: k * r^3 + r = r_src * (1 + 2 * k). Strictly increasing; Newton converges
        // to f32 precision in a few iterations.
        let k = s * 0.25;
        let c = r_src * (1.0 + 2.0 * k);
        let mut r = r_src;
        for _ in 0..8 {
            let f = k * r * r * r + r - c;
            let df = 3.0 * k * r * r + 1.0;
            let step = f / df;
            r -= step;
            if step.abs() <= 1.0e-7 {
                break;
            }
        }
        r / r_src
    } else {
        // Pincushion: r * (1 + k) / (1 + k * r^2) = r_src => (k*r_src) r^2 - (1+k) r + r_src = 0.
        let k = -s * 0.25;
        let one_plus_k = 1.0 + k;
        let disc = one_plus_k * one_plus_k - 4.0 * k * r_src_sq;
        if disc < 0.0 {
            return None;
        }
        2.0 / (one_plus_k + disc.sqrt())
    };
    Some(src_ndc * ratio * 0.5 + Vec2::splat(0.5))
}

/// Maps a lens-distorted logical viewport position back to the unwarped rectilinear
/// viewport position expected by `Camera::viewport_to_world`.
pub fn lens_viewport_to_rectilinear(position: Vec2, viewport: Rect, strength: f32) -> Vec2 {
    let size = viewport.size();
    if !strength.is_finite() || strength.abs() <= 1.0e-5 || size.x <= 0.0 || size.y <= 0.0 {
        return position;
    }
    let uv = (position - viewport.min) / size;
    viewport.min + lens_uv_to_rectilinear_uv(uv, strength) * size
}

/// Maps a rectilinear viewport position from `Camera::world_to_viewport` to the warped
/// lens-distorted screen position where that 3D point is displayed.
///
/// Returns `None` if the point lies outside the image reachable under pincushion distortion.
pub fn rectilinear_viewport_to_lens(position: Vec2, viewport: Rect, strength: f32) -> Option<Vec2> {
    let size = viewport.size();
    if !strength.is_finite() || strength.abs() <= 1.0e-5 || size.x <= 0.0 || size.y <= 0.0 {
        return Some(position);
    }
    let uv = (position - viewport.min) / size;
    rectilinear_uv_to_lens_uv(uv, strength).map(|w| viewport.min + w * size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_lens_distortion_is_exact_identity() {
        let vp = Rect::from_corners(Vec2::new(60.0, 40.0), Vec2::new(1980.0, 1120.0));
        let uv = Vec2::new(0.21, 0.78);
        let pos = Vec2::new(480.0, 880.0);
        for s in [0.0_f32, 1.0e-6, -1.0e-6, f32::NAN, f32::INFINITY] {
            assert_eq!(distort_uv(uv, s), uv);
            assert_eq!(lens_uv_to_rectilinear_uv(uv, s), uv);
            assert_eq!(rectilinear_uv_to_lens_uv(uv, s), Some(uv));
            assert_eq!(lens_viewport_to_rectilinear(pos, vp, s), pos);
            assert_eq!(rectilinear_viewport_to_lens(pos, vp, s), Some(pos));
        }
    }

    #[test]
    fn barrel_and_pincushion_round_trip_accurately() {
        let vp = Rect::from_corners(Vec2::ZERO, Vec2::new(2560.0, 1440.0));
        let uvs = [
            Vec2::new(0.0, 0.0),
            Vec2::new(0.15, 0.28),
            Vec2::new(0.5, 0.5),
            Vec2::new(0.82, 0.31),
            Vec2::new(0.95, 0.88),
            Vec2::new(1.0, 1.0),
        ];
        for s in [-1.0_f32, -0.6, -0.25, 0.25, 0.6, 1.0] {
            for &screen_uv in &uvs {
                let rect_uv = lens_uv_to_rectilinear_uv(screen_uv, s);
                let back_uv = rectilinear_uv_to_lens_uv(rect_uv, s).unwrap();
                assert!(
                    (back_uv - screen_uv).length() < 1.0e-5,
                    "s={s} uv={screen_uv} -> rect={rect_uv} -> back={back_uv}"
                );
                let screen_px = vp.min + screen_uv * vp.size();
                let rect_px = lens_viewport_to_rectilinear(screen_px, vp, s);
                let back_px = rectilinear_viewport_to_lens(rect_px, vp, s).unwrap();
                assert!(
                    (back_px - screen_px).length() < 1.0e-2,
                    "s={s} px={screen_px} -> rect={rect_px} -> back={back_px}"
                );
            }
        }
    }

    #[test]
    fn extreme_pincushion_returns_none_for_unreachable_rectilinear_corner() {
        // At s = -1.0 (k = 0.25), max reachable radius is 1.25; corner (0, 0) has R = sqrt(2) > 1.25.
        assert_eq!(rectilinear_uv_to_lens_uv(Vec2::ZERO, -1.0), None);
        assert_eq!(rectilinear_uv_to_lens_uv(Vec2::ONE, -1.0), None);
        let vp = Rect::from_corners(Vec2::ZERO, Vec2::new(1920.0, 1080.0));
        assert_eq!(rectilinear_viewport_to_lens(Vec2::ZERO, vp, -1.0), None);
    }
}
