use crate::haze::*;
use crate::sky::SkyState;
use bevy::pbr::DistanceFog;
use bevy::pbr::FogFalloff;

const CLEAR: (f32, f32, f32) = (0.0, 200_000.0, 0.6);

/// A visual preset's `fog_density` moves the fog's far (`be.y`), never the haze: its reach
/// and optical depth stay what they are at 1 for every value in the preset's range, and
/// Default leaves the uniform's alpha at 0 (the shader's old path).
#[test]
fn a_preset_fog_density_leaves_the_haze_as_it_is() {
    let (near, far, power) = CLEAR;
    let sky = SkyState { fog_override: Some((near, far)), ..Default::default() };
    // The fog uniform's far as the sky writes it (sky.rs apply_cell_fog_scaled).
    let be_y = |fog_density: f32| {
        let mut fog = DistanceFog::default();
        crate::sky::apply_cell_fog_scaled(&sky, &mut fog, 1.0, false, fog_density, 1.0, 1.0);
        match fog.falloff {
            FogFalloff::Atmospheric { extinction, .. } => extinction.y,
            FogFalloff::Linear { end, .. } => end,
            other => panic!("{other:?}"),
        }
    };
    let reach_far = |fog_density: f32| shader_reach_far(be_y(fog_density), reach_far_alpha(near, far, fog_density));
    assert_eq!(reach_far_alpha(near, far, 1.0), 0.0, "Default: the alpha as before");
    let base = reach_far(1.0);
    assert_eq!(base, be_y(1.0));
    assert_eq!(base, effective_far(near, far));
    // The density is the weather's (update_haze reads the unscaled range): no fog_density in it.
    let d = density(near, far, power, 1.0, WIND_NORMAL, 1.0);
    assert!(d > 0.0);
    for fog_density in [0.0, 2e-4, 0.1, 0.5, 1.0, 2.0, 3.0] {
        assert_eq!(reach_far(fog_density), base, "fog_density {fog_density}: the reach's far");
        for distance in [1_000.0, 20_000.0, 60_000.0, 99_999.0, 150_000.0, 1e6] {
            for (camera_above, rise) in [(128.0, 0.0), (0.0, 2_000.0), (2_000.0, -3_000.0)] {
                assert_eq!(
                    share(d, reach_far(fog_density), distance, camera_above, rise),
                    share(d, base, distance, camera_above, rise),
                    "fog_density {fog_density}, distance {distance}"
                );
            }
        }
    }
    // The fog itself still follows the preset: farther below 1, nearer above.
    assert!(be_y(0.5) > base && be_y(0.1) > be_y(0.5) && be_y(2.0) < base && be_y(3.0) < be_y(2.0));
    // A far that is not finite gives no alpha (the fog's far then, as before).
    assert_eq!(reach_far_alpha(0.0, f32::INFINITY, 0.5), 0.0);
    assert_eq!(shader_reach_far(5_000.0, 0.0), 5_000.0);
}
