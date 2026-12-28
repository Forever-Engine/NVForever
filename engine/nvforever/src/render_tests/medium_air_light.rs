use crate::fly::FlyCam;
use crate::medium_air::{self, AirSource, AirTune};
use crate::medium_air_demand::{AirDraws, AirOpen, AirStrengthSetting};
use crate::medium_air_grid::AirCamera;
use crate::medium_air_light::test_support::*;
use crate::sky::DisplayLights;
use bevy::prelude::*;
use std::f32::consts::PI;

/// The solid cores under the real schedule: in the first frame the gate is closed (the frame
/// the composite stops) a core is hidden before the visibility check and still there, it
/// comes back in the first open one, and it goes once the reason held.
#[test]
fn the_cores_are_hidden_in_the_frame_the_gate_closes() {
    use crate::solid_cores::tests as cores;
    let mut app = cores::app(Some(true));
    app.insert_resource(AirDraws(false));
    open_gate(&mut app);
    let m = cores::add(&mut app, cores::tank());
    let shape = cores::place(&mut app, &m);
    app.world_mut().entity_mut(shape).insert(InheritedVisibility::VISIBLE);
    let step = |app: &mut App, secs: f32| {
        app.world_mut().resource_mut::<Time<Real>>().advance_by(std::time::Duration::from_secs_f32(secs));
        app.update();
        let cores = cores::cores(app);
        cores.iter().map(|&c| (c, app.world().get::<InheritedVisibility>(c).is_some_and(|v| v.get()))).collect::<Vec<_>>()
    };
    let first = step(&mut app, 0.1);
    assert!(matches!(first[..], [(_, true)]), "the first open frame has the core: {first:?}");
    let core = first[0].0;
    let no_strength = |app: &mut App, on: bool| {
        app.insert_resource(AirStrengthSetting(if on { 0.0 } else { 1.0 }));
    };
    for (what, close) in CLOSED.into_iter().chain([("0 %", no_strength as fn(&mut App, bool))]) {
        close(&mut app, true);
        assert_eq!(step(&mut app, 0.1), [(core, false)], "{what}: hidden in the first closed frame, the same core");
        close(&mut app, false);
        assert_eq!(step(&mut app, 0.1), [(core, true)], "{what}: back in the first open one");
    }
    no_strength(&mut app, true);
    step(&mut app, 0.1);
    assert_eq!(step(&mut app, 0.6), [], "gone once the reason held");
    no_strength(&mut app, false);
    assert!(matches!(step(&mut app, 0.1)[..], [(_, true)]), "and made anew in the first open frame");
}

/// By night the light is the moon's where the climate has one: the gate stays open and its draws stay
/// (the cores' too), with the moon's values; without a moon it closes. MoonlightNVSE.ini's factor is in the
/// display illuminance sky.rs publishes (`sun_illuminance`), so the share takes it there, once, and from
/// nowhere else.
#[test]
fn by_night_the_air_is_lit_by_the_moon() {
    use crate::solid_cores::tests as cores;
    let mut app = cores::app(Some(true));
    app.insert_resource(AirDraws(false));
    open_gate(&mut app);
    let m = cores::add(&mut app, cores::tank());
    let shape = cores::place(&mut app, &m);
    app.world_mut().entity_mut(shape).insert(InheritedVisibility::VISIBLE);
    let step = |app: &mut App| {
        app.world_mut().resource_mut::<Time<Real>>().advance_by(std::time::Duration::from_secs_f32(0.7));
        app.update();
        let mut cams = app.world_mut().query::<&AirCamera>();
        *cams.single(app.world()).expect("one camera")
    };
    let by_day = step(&mut app);
    assert!(by_day.draws && by_day.share > 0.0);
    let night = |app: &mut App, moons: u8| {
        let mut sky = app.world_mut().resource_mut::<crate::sky::SkyState>();
        sky.hour = 1.0;
        sky.climate.moons = moons;
    };
    night(&mut app, 0x83);
    for _ in 0..3 {
        let moonlit = step(&mut app);
        assert!(moonlit.draws && app.world().resource::<AirOpen>().0 && app.world().resource::<AirDraws>().0);
        assert_eq!((moonlit.tune, moonlit.share), (AirTune { moon: medium_air::MoonTune::START, ..by_day.tune }.lit_by(AirSource::Moon, 1.0), by_day.share));
        assert_eq!(cores::cores(&mut app).len(), 1, "the cores stay");
    }
    // The moon's phase (a phase length of 3 days: day 0 full, day 9 a crescent, day 12 new): the strength
    // follows the lit share, the share is the light's own; a new moon closes the gate (#8725).
    let full = step(&mut app).tune.strength;
    app.world_mut().resource_mut::<crate::sky::SkyState>().days_passed = 9.0;
    let crescent = step(&mut app);
    assert!(crescent.draws && crescent.share == by_day.share, "{crescent:?}");
    assert!((crescent.tune.strength - 0.25 * full).abs() < 1e-6, "{} against {full}", crescent.tune.strength);
    app.world_mut().resource_mut::<crate::sky::SkyState>().days_passed = 12.0;
    assert!(!step(&mut app).draws && !app.world().resource::<AirOpen>().0, "a new moon lights nothing");
    app.world_mut().resource_mut::<crate::sky::SkyState>().days_passed = 0.0;
    assert!(step(&mut app).draws);
    // The ini's factor: not applied to the share here, but in the illuminance (sky.rs `sun_illuminance`).
    app.world_mut().resource_mut::<crate::sky::SkyState>().moonlight = Some(crate::sky::MoonlightConfig { phase_brightness: true, phase_mults: [0.5; 5] });
    assert_eq!(step(&mut app).share, by_day.share);
    app.world_mut().resource_mut::<crate::sky::SkyState>().display_lights.sun_illuminance *= 1e-6;
    let dim = step(&mut app).share;
    assert!(dim > 0.0 && dim < by_day.share, "{dim} against {}", by_day.share);
    // No moon: closed at once, the draws gone once the reason held.
    night(&mut app, 0x03);
    assert!(!step(&mut app).draws && !app.world().resource::<AirOpen>().0);
    assert!(!step(&mut app).draws && !app.world().resource::<AirDraws>().0);
    assert_eq!(cores::cores(&mut app).len(), 0);
    night(&mut app, 0x40);
    assert!(step(&mut app).draws, "back at once");
}

/// The share as it was taken before LootJunkieAzza/NVForever#5080: of the `Sun` light and the
/// `GlobalAmbientLight` as sky.rs set them.
fn lights_share(sun: &DirectionalLight, ambient: &GlobalAmbientLight) -> f32 {
    let unit = crate::sky::light_unit();
    let rgb = |c: Color| {
        let l = c.to_linear();
        Vec3::new(l.red, l.green, l.blue)
    };
    medium_air::scaled_share(medium_air::display_luma(rgb(sun.color)), sun.illuminance / (PI * unit), medium_air::display_luma(rgb(ambient.color)), ambient.brightness / unit)
}

/// A sky at `hour` in a climate with a moon, its weather of the classification with the
/// sunlight and ambient colours given (records' bytes).
fn weather_sky(hour: f32, classification: u8, sunlight: [u8; 3], ambient: [u8; 3]) -> crate::sky::SkyState {
    use fnv_world::sky::{ColorType, Weather};
    let mut sky = crate::sky::authored_session_sky();
    sky.climate.sunrise = (6.0, 7.0);
    sky.climate.sunset = (18.0, 19.0);
    sky.climate.moons = 0x83;
    sky.hour = hour;
    let mut cols = vec![vec![[0u8; 3]; 4]; 10];
    cols[ColorType::SkyUpper as usize] = vec![[40, 46, 255]; 4];
    cols[ColorType::Horizon as usize] = vec![[200, 180, 160]; 4];
    cols[ColorType::Sunlight as usize] = vec![sunlight; 4];
    cols[ColorType::Ambient as usize] = vec![ambient; 4];
    sky.weather = Weather { classification, colors: cols, ..Default::default() };
    sky
}

/// One frame of sky.rs `update_sky` over `sky` (no screen modifiers): the lights it set and the
/// display lights it published.
fn run_sky(sky: crate::sky::SkyState) -> (DirectionalLight, GlobalAmbientLight, DisplayLights) {
    let mut app = App::new();
    app.insert_resource(Time::<()>::default())
        .insert_resource(Assets::<Mesh>::default())
        .insert_resource(Assets::<crate::sky::SkyMaterial>::default())
        .insert_resource(ClearColor::default())
        .insert_resource(GlobalAmbientLight::default())
        .insert_resource(sky)
        .add_systems(Update, crate::sky::update_sky);
    app.world_mut().spawn((Transform::default(), bevy::pbr::DistanceFog::default(), FlyCam { yaw: 0.0, pitch: 0.0, speed: 0.0 }));
    let sun = app.world_mut().spawn((crate::sky::Sun, DirectionalLight::default(), Transform::IDENTITY)).id();
    app.update();
    let light = *app.world().get::<DirectionalLight>(sun).expect("the sun");
    let ambient = app.world().resource::<GlobalAmbientLight>().clone();
    (light, ambient, app.world().resource::<crate::sky::SkyState>().display_lights)
}

/// The skies the share is checked over: clear, cloudy and rain by day, clear at 17:30, at
/// dawn, by night with the moon (also with MoonlightNVSE.ini's factor), in a lightning
/// flash, and indoors.
fn checked_skies() -> Vec<(&'static str, crate::sky::SkyState)> {
    let mut skies = vec![
        ("clear noon", weather_sky(12.0, 1, [255, 240, 220], [120, 110, 100])),
        ("clear 17:30", weather_sky(17.5, 1, [255, 200, 150], [110, 95, 90])),
        ("dawn", weather_sky(6.6, 1, [240, 170, 120], [70, 70, 80])),
        ("cloudy", weather_sky(13.0, 2, [180, 175, 170], [130, 130, 135])),
        ("rain", weather_sky(15.0, 4, [120, 120, 125], [90, 92, 98])),
        ("night", weather_sky(1.0, 1, [70, 80, 120], [30, 35, 50])),
    ];
    let mut ini = weather_sky(23.0, 1, [70, 80, 120], [30, 35, 50]);
    ini.moonlight = Some(crate::sky::MoonlightConfig { phase_brightness: true, phase_mults: [0.5; 5] });
    skies.push(("night with the ini", ini));
    let mut flash = weather_sky(14.0, 8, [150, 150, 160], [80, 80, 90]);
    flash.flash = [0.6, 0.6, 0.7];
    skies.push(("lightning", flash));
    let mut inside = weather_sky(12.0, 1, [255, 240, 220], [120, 110, 100]);
    inside.interior = Some(fnv_world::lighting::CellLighting { ambient: [60, 50, 40], directional: [200, 180, 150], directional_fade: 0.7, ..Default::default() });
    skies.push(("indoors", inside));
    skies
}

/// Under display lighting (as tests run) the display lights sky.rs publishes are bit for bit the
/// lights it set, so the share is the one taken of the lights before #5080, by day, at dusk, by
/// night, in a flash and indoors.
#[test]
fn display_lighting_keeps_the_share_bit_for_bit() {
    assert!(!nvf_assets::authored::physical_pbr(), "tests run under display lighting");
    for (what, sky) in checked_skies() {
        let (light, ambient, published) = run_sky(sky);
        assert_eq!((published.sun_color, published.sun_illuminance.to_bits()), (light.color, light.illuminance.to_bits()), "{what}: the direct light");
        assert_eq!((published.ambient_color, published.ambient_brightness.to_bits()), (ambient.color, ambient.brightness.to_bits()), "{what}: the ambient");
        let (now, was) = (light_share(Some(&published)), lights_share(&light, &ambient));
        assert_eq!(now.to_bits(), was.to_bits(), "{what}: {now} against {was}");
        assert!(now > 0.0 && now < 1.0, "{what}: {now}");
    }
}

/// Under Physical lighting sky.rs gives the sun light the physical colour and gain, and the
/// share once taken of it rose (clear noon from about 0.6 to about 0.9); the display lights it
/// publishes are those of display lighting (the display colour, `sun_illuminance` without the
/// gain), so the share is the display lighting's for the same weather.
#[test]
fn physical_lighting_takes_the_display_lightings_share() {
    let unit = crate::sky::light_unit();
    for (what, sky) in checked_skies().into_iter().filter(|(_, s)| s.interior.is_none()) {
        let (sunlight, y, full, moon) = (sky.color(fnv_world::sky::ColorType::Sunlight), sky.sun_dir().y, PI * unit * sky.sun_scale(), sky.moon_brightness_multiplier());
        let physical_colour = sky.physical_sun_color();
        let (light, ambient, published) = run_sky(sky);
        let display = light_share(Some(&published));
        assert_eq!(published.sun_color, crate::lights::display_color(sunlight.map(crate::lights::linear_to_display)), "{what}");
        assert_eq!(published.sun_illuminance.to_bits(), crate::sky::sun_illuminance(y, full, moon, false).to_bits(), "{what}");
        // The physical light as sky.rs would set it, and the share once taken of it.
        let c = physical_colour;
        let physical = DirectionalLight { color: Color::LinearRgba(LinearRgba::rgb(c[0], c[1], c[2])), illuminance: crate::sky::sun_illuminance(y, full, moon, true), ..light };
        let raised = lights_share(&physical, &ambient);
        if what == "clear noon" {
            assert!(raised > display + 0.15, "the physical light's share rose: {raised} against {display}");
        }
        assert_ne!(raised.to_bits(), display.to_bits(), "{what}: the mode changed the lights");
    }
}
