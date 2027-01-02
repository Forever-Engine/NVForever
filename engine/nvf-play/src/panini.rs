//! Shared analytical Panini stereographic cylindrical projection math and camera
//! component used by both `nvforever`'s post-process pass (`panini.rs`, `imagespace.wesl`)
//! and `nvf-play`'s screen-space consumers (`activate::touch`, `location_markers`) [design].
//!
//! `PaniniWarp.0` packs the same parameters as `ImageSpaceGrade::panini`:
//! - `x`: compression distance `d` (`0.0` = inactive exact identity, up to `1.0`)
//! - `y`: `tan(hfov / 2) / scale`
//! - `z`: `1.0 / scale`, where `scale = 1.0 + d / cos(hfov / 2)`
//! - `w`: `0.0` (reserved)

use bevy::prelude::*;

/// Active Panini projection parameters written onto each graded 3D perspective camera by
/// `nvforever::panini::update_panini`. Absent or `x <= 0.0` means standard rectilinear
/// perspective (exact identity) [design].
#[derive(Component, Clone, Copy, Debug, Default, PartialEq)]
pub struct PaniniWarp(pub Vec4);

/// Inverse Panini mapping from output screen UV (`0..=1`) to source perspective UV
/// (`0..=1`). Exact CPU mirror of `imagespace.wesl::panini_uv`.
///
/// Returns `uv` unchanged when `params.x` is non-positive or non-finite.
pub fn panini_uv_to_rectilinear_uv(uv: Vec2, params: Vec4) -> Vec2 {
    let d = params.x;
    if !d.is_finite() || d <= 0.0 {
        return uv;
    }
    let ndc = uv * 2.0 - Vec2::ONE;
    let u = ndc.x * params.y;
    let u2 = u * u;
    let disc = (1.0 + (1.0 - d * d) * u2).max(0.0);
    let cos_phi = (-d * u2 + disc.sqrt()) / (1.0 + u2);
    let factor = ((cos_phi + d) / cos_phi.max(1e-4)) * params.z;
    (ndc * factor * 0.5 + Vec2::splat(0.5)).clamp(Vec2::ZERO, Vec2::ONE)
}

/// Forward Panini mapping from source perspective UV (`0..=1`) to output screen UV.
/// Exact analytical inverse of [`panini_uv_to_rectilinear_uv`] inside the visible frame.
///
/// Output coordinates are intentionally unclamped so callers can detect when Panini
/// shifts a point outside the viewport (e.g. near the top/bottom center of ultrawide
/// screens). Returns `uv` unchanged when `params` is inactive or invalid.
pub fn rectilinear_uv_to_panini_uv(uv: Vec2, params: Vec4) -> Vec2 {
    let d = params.x;
    if !d.is_finite() || d <= 0.0 || !params.y.is_finite() || !params.z.is_finite() || params.y <= 0.0 || params.z <= 0.0 {
        return uv;
    }
    let ndc = uv * 2.0 - Vec2::ONE;
    let tan_x = params.y / params.z;
    let tan_phi = ndc.x * tan_x;
    let cos_phi = 1.0 / (1.0 + tan_phi * tan_phi).sqrt();
    let inv_factor = (cos_phi / (cos_phi + d)) / params.z;
    ndc * inv_factor * 0.5 + Vec2::splat(0.5)
}

/// Maps a Panini-warped logical viewport position back to the unwarped rectilinear
/// viewport position expected by `Camera::viewport_to_world`.
pub fn panini_viewport_to_rectilinear(position: Vec2, viewport: Rect, params: Vec4) -> Vec2 {
    let size = viewport.size();
    if !params.x.is_finite() || params.x <= 0.0 || size.x <= 0.0 || size.y <= 0.0 {
        return position;
    }
    let uv = (position - viewport.min) / size;
    viewport.min + panini_uv_to_rectilinear_uv(uv, params) * size
}

/// Maps a rectilinear viewport position from `Camera::world_to_viewport` to the warped
/// Panini screen position where that 3D point is displayed.
pub fn rectilinear_viewport_to_panini(position: Vec2, viewport: Rect, params: Vec4) -> Vec2 {
    let size = viewport.size();
    if !params.x.is_finite() || params.x <= 0.0 || size.x <= 0.0 || size.y <= 0.0 {
        return position;
    }
    let uv = (position - viewport.min) / size;
    viewport.min + rectilinear_uv_to_panini_uv(uv, params) * size
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_params(vfov_deg: f32, aspect: f32, d: f32) -> Vec4 {
        if d <= 0.0 {
            return Vec4::ZERO;
        }
        let tan_x = (vfov_deg.to_radians() * 0.5).tan() * aspect;
        let cos_max = 1.0 / (1.0 + tan_x * tan_x).sqrt();
        let scale = 1.0 + d / cos_max;
        Vec4::new(d, tan_x / scale, 1.0 / scale, 0.0)
    }

    #[test]
    fn disabled_panini_is_exact_identity_for_uv_and_viewport() {
        let vp = Rect::from_corners(Vec2::new(120.0, 40.0), Vec2::new(3560.0, 1480.0));
        let uv = Vec2::new(0.18, 0.77);
        let pos = Vec2::new(912.5, 1140.25);
        for params in [Vec4::ZERO, Vec4::new(0.0, 1.0, 0.5, 0.0), Vec4::new(f32::NAN, 1.0, 0.5, 0.0)] {
            assert_eq!(panini_uv_to_rectilinear_uv(uv, params), uv);
            assert_eq!(rectilinear_uv_to_panini_uv(uv, params), uv);
            assert_eq!(panini_viewport_to_rectilinear(pos, vp, params), pos);
            assert_eq!(rectilinear_viewport_to_panini(pos, vp, params), pos);
        }
    }

    #[test]
    fn forward_and_inverse_round_trip_at_21_9_and_32_9_off_center() {
        let off_center = [
            Vec2::new(0.12, 0.38),
            Vec2::new(0.25, 0.62),
            Vec2::new(0.50, 0.50),
            Vec2::new(0.78, 0.34),
            Vec2::new(0.91, 0.68),
        ];
        for (aspect, vp) in [
            (21.0 / 9.0, Rect::from_corners(Vec2::ZERO, Vec2::new(3440.0, 1440.0))),
            (32.0 / 9.0, Rect::from_corners(Vec2::new(0.0, 72.0), Vec2::new(5120.0, 1512.0))),
        ] {
            for d in [0.25_f32, 0.5, 0.75, 1.0] {
                let params = test_params(60.0, aspect, d);
                for &screen_uv in &off_center {
                    let rect_uv = panini_uv_to_rectilinear_uv(screen_uv, params);
                    let back_uv = rectilinear_uv_to_panini_uv(rect_uv, params);
                    assert!(
                        (back_uv - screen_uv).length() < 1e-5,
                        "aspect={aspect} d={d} uv={screen_uv} -> rect={rect_uv} -> back={back_uv}"
                    );
                    let screen_px = vp.min + screen_uv * vp.size();
                    let rect_px = panini_viewport_to_rectilinear(screen_px, vp, params);
                    let back_px = rectilinear_viewport_to_panini(rect_px, vp, params);
                    assert!(
                        (back_px - screen_px).length() < 1e-2,
                        "aspect={aspect} d={d} px={screen_px} -> rect={rect_px} -> back={back_px}"
                    );
                }
            }
        }
    }
}
