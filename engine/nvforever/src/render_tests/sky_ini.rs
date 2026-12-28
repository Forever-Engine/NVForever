use crate::sky::{authored_session_sky, light_unit, update_sky, SkyState, MoonlightConfig, CloudUpgradeConfig};
use bevy::prelude::*;
use fnv_world::sky::{Climate, Weather};

fn run_sky_illuminance(sky: SkyState) -> f32 {
    let mut app = App::new();
    app.insert_resource(Time::<()>::default())
        .insert_resource(Assets::<Mesh>::default())
        .insert_resource(Assets::<crate::sky::SkyMaterial>::default())
        .insert_resource(ClearColor::default())
        .insert_resource(GlobalAmbientLight::default())
        .insert_resource(sky)
        .add_systems(Update, update_sky);
    app.world_mut().spawn((
        Transform::default(),
        bevy::pbr::DistanceFog::default(),
        crate::fly::FlyCam { yaw: 0.0, pitch: 0.0, speed: 0.0 },
    ));
    let sun = app
        .world_mut()
        .spawn((
            crate::sky::Sun,
            DirectionalLight { illuminance: std::f32::consts::PI * light_unit(), ..default() },
            Transform::IDENTITY,
        ))
        .id();
    app.update();
    app.world().get::<DirectionalLight>(sun).unwrap().illuminance
}

fn night_or_day_sky(hour: f32, days_passed: f32, moons: u8, moonlight: Option<MoonlightConfig>) -> SkyState {
    let mut sky = authored_session_sky();
    sky.climate = Climate {
        sunrise: (6.0, 7.0),
        sunset: (18.0, 19.0),
        moons,
        ..Default::default()
    };
    sky.hour = hour;
    sky.days_passed = days_passed;
    sky.moonlight = moonlight;
    sky
}

#[test]
fn update_sky_scales_night_directional_illuminance_by_moon_phase_and_leaves_day_unchanged() {
    let cfg = MoonlightConfig::parse(
        "[Main]\nbMoonPhaseBrightness=1\nfMoonMult0=0.25\nfMoonMult1=0.5\nfMoonMult2=0.7\nfMoonMult3=0.9\nfMoonMult4=1.2\n",
    );

    // Daytime (12:00): bit-for-bit identical with or without MoonlightNVSE.ini.
    let day_vanilla = run_sky_illuminance(night_or_day_sky(12.0, 12.0, 0x83, None));
    let day_mod = run_sky_illuminance(night_or_day_sky(12.0, 12.0, 0x83, Some(cfg)));
    assert_eq!(day_mod.to_bits(), day_vanilla.to_bits());
    assert!(day_vanilla > 0.0);

    // Nighttime (23:00): vanilla baseline.
    let night_vanilla = run_sky_illuminance(night_or_day_sky(23.0, 12.0, 0x83, None));
    assert!(night_vanilla > 0.0);
    assert!(day_vanilla > night_vanilla);

    // Phase length = 3 days: day 0 -> full (1.2), day 3 -> three_wan (0.9),
    // day 6 -> half_wan (0.7), day 9 -> one_wan (0.5), day 12 -> new (0.25).
    for (day, expected_mult) in [(0.0, 1.2), (3.0, 0.9), (6.0, 0.7), (9.0, 0.5), (12.0, 0.25)] {
        let got = run_sky_illuminance(night_or_day_sky(23.0, day, 0x83, Some(cfg)));
        let ratio = got / night_vanilla;
        assert!((ratio - expected_mult).abs() < 1e-5, "day {day}: ratio {ratio} != {expected_mult}");
    }

    // Disabled bMoonPhaseBrightness=0: bit-for-bit equal to vanilla.
    let off_cfg = MoonlightConfig { phase_brightness: false, ..cfg };
    let night_off = run_sky_illuminance(night_or_day_sky(23.0, 12.0, 0x83, Some(off_cfg)));
    assert_eq!(night_off.to_bits(), night_vanilla.to_bits());

    // Climate with no moon (moons=0): bit-for-bit equal to vanilla.
    let no_moon_vanilla = run_sky_illuminance(night_or_day_sky(23.0, 12.0, 0, None));
    let no_moon_mod = run_sky_illuminance(night_or_day_sky(23.0, 12.0, 0, Some(cfg)));
    assert_eq!(no_moon_mod.to_bits(), no_moon_vanilla.to_bits());

    // Interior cell: completely unaffected by MoonlightNVSE.ini.
    let cell = fnv_world::lighting::CellLighting {
        directional: [100, 100, 100],
        directional_fade: 0.75,
        ..Default::default()
    };
    let mut int_vanilla = night_or_day_sky(23.0, 12.0, 0x83, None);
    int_vanilla.set_interior(Some(cell));
    let mut int_mod = night_or_day_sky(23.0, 12.0, 0x83, Some(cfg));
    int_mod.set_interior(Some(cell));
    assert_eq!(run_sky_illuminance(int_mod).to_bits(), run_sky_illuminance(int_vanilla).to_bits());
}

#[test]
fn sky_configs_survive_climate_carry_and_sync_cloud_shadows() {
    let mut from = authored_session_sky();
    from.moonlight = Some(MoonlightConfig::parse("[Main]\nbMoonPhaseBrightness=1\nfMoonMult0=0.15\n"));
    from.cloud_upgrade = Some(CloudUpgradeConfig::parse("[Global]\nSpeed=150.0\nVolatility=0.0\n[Layer 1]\nSubSpeed=0.4\n"));
    let mut to = authored_session_sky();
    crate::worldspace::carry_climate_sky(&from, &mut to, |_| None);
    assert_eq!(to.moonlight, from.moonlight);
    assert_eq!(to.cloud_upgrade, from.cloud_upgrade);

    let w = Weather {
        cloud_textures: [Some("sky\\a.dds".into()), None, None, Some("sky\\d.dds".into())],
        cloud_speeds: [50, 0, 0, 100],
        ..Default::default()
    };
    let layers = crate::cloud_shadows::active_layers_with(&w, None, 1.0, [true; 4], |weather, layer| {
        f64::from(to.cloud_scroll(weather, layer))
    });
    assert_eq!(layers.len(), 2);
    assert!((layers[0].scroll - f64::from(to.cloud_scroll(&w, 0))).abs() < 1e-9);
    assert!((layers[1].scroll - f64::from(to.cloud_scroll(&w, 3))).abs() < 1e-9);
}
