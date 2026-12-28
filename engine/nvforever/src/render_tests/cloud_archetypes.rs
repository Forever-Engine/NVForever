use crate::cloud_archetypes::*;
use crate::cloud_archetypes::test_support::*;
use bevy::prelude::*;

/// The day keys' number for a date does not hang on the hour a run first noted it, nor on a
/// sky rebuilt in the other half of the day (a script's climate, a worldspace door):
/// GameDaysPassed turns at noon in a new game, the date at midnight. The day-key clock reads
/// the calendar's own day count (`SkyState::clock_hours` over 24).
#[test]
fn cloud_day_of_a_date_holds_over_sky_rebuilds_and_start_hours() {
    use crate::sky::SkyState;
    use fnv_sim::clock::{Calendar, FineClock};
    let start = Calendar { year: 2281.0, month: 9.0, day: 18.0, hour: 12.0, days_passed: 5.0 };
    let fresh = |c: &Calendar| {
        let mut sky = SkyState::default();
        (sky.days_passed, sky.hour) = (c.days_passed.floor(), c.hour);
        sky
    };
    let day_of = |sky: &SkyState| split_cloud_day(sky.cloud_day_clock()).0;
    // The same game on 20 October at 09:00 and at 15:00 (GameDaysPassed turned at noon between).
    let at_9 = FineClock::default().advance(start, 24.0 + 21.0);
    let at_15 = FineClock::default().advance(start, 2.0 * 24.0 + 3.0);
    assert_eq!((at_9.day, at_9.hour, at_15.day, at_15.hour), (20.0, 9.0, 20.0, 15.0));
    assert_ne!(at_9.days_passed.floor(), at_15.days_passed.floor(), "the two halves of the day");
    let (mut a, mut b) = (fresh(&at_9), fresh(&at_15));
    note_played_clock(&mut a, &at_9);
    note_played_clock(&mut b, &at_15);
    assert_eq!(day_of(&a), day_of(&b), "two runs number the date the same");
    // Anchored after noon, rebuilt before the next noon (and the reverse): no step, carried or not.
    for (first, later) in [(at_15, FineClock::default().advance(at_15, 18.0)), (at_9, FineClock::default().advance(at_9, 6.0))] {
        let mut sky = fresh(&first);
        note_played_clock(&mut sky, &first);
        note_played_clock(&mut sky, &later);
        let t = sky.cloud_day_clock();
        let mut carried = fresh(&later);
        crate::worldspace::carry_climate_sky(&sky, &mut carried, |_| None);
        assert_eq!(carried.cloud_day_clock(), t, "carried as it stood");
        note_played_clock(&mut carried, &later);
        assert_eq!(carried.cloud_day_clock(), t, "the next note moves nothing");
        let mut unrelated = fresh(&later);
        note_played_clock(&mut unrelated, &later);
        assert_eq!(unrelated.cloud_day_clock(), t, "a fresh sky noting the same calendar reads the same day");
    }
}

/// #7797: a sky rebuilt in the other half of the day (a worldspace door, a script's
/// climate: worldspace.rs `carry_sky`) keeps the clouds' clock and its source, so it moves
/// the clock by nothing and a fast travel through a rebuild still counts as a jump; a sky
/// made afresh that notes the same calendar reads the same clock: it hangs on no session.
#[test]
fn played_clock_holds_over_sky_rebuilds() {
    use fnv_sim::clock::FineClock;
    // The same game on 20 October at 09:00 and at 15:00, GameDaysPassed turned at noon between.
    let at_9 = FineClock::default().advance(NEW_GAME, 24.0 + 21.0);
    let at_15 = FineClock::default().advance(NEW_GAME, 2.0 * 24.0 + 3.0);
    assert_eq!((at_9.day, at_9.hour, at_15.day, at_15.hour), (20.0, 9.0, 20.0, 15.0));
    assert_ne!(at_9.days_passed.floor(), at_15.days_passed.floor(), "the two halves of the day");
    // Noted after noon and rebuilt before the next noon (and the reverse): no jump.
    for (first, hours) in [(at_15, 18.0), (at_9, 6.0)] {
        let later = FineClock::default().advance(first, hours);
        let (date_turned, dp_turned) = (first.day != later.day, first.days_passed.floor() != later.days_passed.floor());
        assert!(date_turned != dp_turned, "the date or GameDaysPassed turned between, not both");
        let mut sky = fresh_played_sky(&first);
        note_played_clock(&mut sky, &first);
        note_played_clock(&mut sky, &later);
        let mut s = CloudAtmosphereState::default();
        let base = AtmosphereInput {
            real_secs: 0.0,
            dt_secs: 0.016,
            frozen_phase: None,
            game_hours: sky.clock_hours(),
            interior: false,
            weather_id: 1,
            prev_id: None,
            fade: 1.0,
            cur_classification: 1,
            prev_classification: None,
            target_amount: 0.3,
            instant_changes: 0,
            curve: 0.0,
        };
        s.follow_clock_source(sky.clock_source());
        s.step(base);
        let mut carried = fresh_played_sky(&later);
        crate::worldspace::carry_climate_sky(&sky, &mut carried, |_| None);
        assert_eq!(carried.clock_hours(), sky.clock_hours(), "carried as it stood");
        assert_eq!(carried.clock_source(), sky.clock_source(), "and its source with it");
        note_played_clock(&mut carried, &later);
        assert_eq!(carried.clock_hours(), sky.clock_hours(), "the next note moves nothing");
        s.follow_clock_source(carried.clock_source());
        s.step(AtmosphereInput { real_secs: 0.016, game_hours: carried.clock_hours(), ..base });
        assert_eq!(s.jump_offset_secs(), 0.0, "a rebuild is no time jump");
        // A 6-hour fast travel into another worldspace: the sky is rebuilt there and the
        // clouds count the hours as a jump, no re-seed hiding them.
        let arrived = FineClock::default().advance(later, 6.0);
        let mut there = fresh_played_sky(&arrived);
        crate::worldspace::carry_climate_sky(&carried, &mut there, |_| None);
        note_played_clock(&mut there, &arrived);
        assert!((there.clock_hours() - carried.clock_hours() - 6.0).abs() < 1e-3);
        s.follow_clock_source(there.clock_source());
        s.step(AtmosphereInput { real_secs: 0.032, game_hours: there.clock_hours(), ..base });
        assert!((s.jump_offset_secs() - 6.0 * GAME_HOUR_TO_CLOUD_SECS).abs() < 0.5, "a fast travel through a rebuild moves the drift: {}", s.jump_offset_secs());
        let mut fresh = fresh_played_sky(&later);
        note_played_clock(&mut fresh, &later);
        assert_eq!(fresh.clock_hours(), carried.clock_hours(), "a fresh sky noting the same calendar reads the same clock");
    }
}

/// A simulation world holding only the calendar `c` in the time globals, as the masters or
/// a restored save leave it.
fn calendar_world(c: &fnv_sim::clock::Calendar) -> nvf_play::sim::SimState {
    use fnv_sim::clock::{GAME_DAY, GAME_DAYS_PASSED, GAME_HOUR, GAME_MONTH, GAME_YEAR};
    let mut forms = fnv_sim::FormStore::default();
    let values = [(GAME_YEAR, c.year), (GAME_MONTH, c.month), (GAME_DAY, c.day), (GAME_HOUR, c.hour), (GAME_DAYS_PASSED, c.days_passed)];
    for (id, (edid, value)) in (0x200u32..).zip(values) {
        forms.edids.insert(edid.to_ascii_lowercase(), fnv_sim::FormId(id));
        forms.globals.insert(fnv_sim::FormId(id), value);
    }
    let forms: &'static fnv_sim::FormStore = Box::leak(Box::new(forms));
    let refs: &'static fnv_sim::RefTable = Box::leak(Box::default());
    nvf_play::sim::SimState { forms, refs, world: fnv_sim::World::new(forms, refs, Default::default()) }
}

/// #7797: a `--load` in the order the game runs it, through the real systems
/// (main.rs `sky_follows_game`, then or before `advance_cloud_atmosphere`): the first frames
/// hold the masters' calendar (18 October, GameDaysPassed 5) with the save's hour set by hand,
/// the clock stands under the loading screen, and the save's calendar arrives later in a new
/// world (nvf-play script.rs `restore_save`). The clouds see no time jump for a save in
/// either half of the day; a 24-hour wait after it still is one.
#[test]
fn load_restores_under_the_loading_screen_without_a_time_jump() {
    use clap::Parser;
    use fnv_sim::clock::FineClock;
    let at_9 = FineClock::default().advance(NEW_GAME, 24.0 + 21.0);
    let at_15 = FineClock::default().advance(NEW_GAME, 2.0 * 24.0 + 3.0);
    for save in [at_9, at_15] {
        for clouds_first in [false, true] {
            let mut app = App::new();
            // The sky as startup makes it for a load: the save header's hour and days passed.
            let mut sky = crate::sky::SkyState::default();
            (sky.days_passed, sky.hour) = (save.days_passed.floor(), save.hour);
            app.insert_resource(calendar_world(&NEW_GAME))
                .insert_resource(sky)
                .insert_resource(crate::Args::try_parse_from(["nvforever", "--play"]).unwrap())
                .insert_resource(CloudAtmosphereState::default())
                .insert_resource(Time::<()>::default());
            if clouds_first {
                app.add_systems(Update, (advance_cloud_atmosphere, crate::sky_follows_game).chain());
            } else {
                app.add_systems(Update, (crate::sky_follows_game, advance_cloud_atmosphere).chain());
            }
            let jumped = |app: &App| app.world().resource::<CloudAtmosphereState>().jump_offset_secs();
            for _ in 0..4 {
                app.update();
            }
            let held = app.world().resource::<nvf_play::sim::SimState>().world.calendar().unwrap();
            assert_eq!((held.day, held.hour), (18.0, save.hour), "the masters' date with the save's hour");
            // The save lands, then the clock runs.
            app.world_mut().resource_mut::<nvf_play::sim::SimState>().world = calendar_world(&save).world;
            for _ in 0..8 {
                app.update();
                app.world_mut().resource_mut::<nvf_play::sim::SimState>().world.advance_hours(0.0005).unwrap();
            }
            assert_eq!(jumped(&app), 0.0, "a load at {} h (clouds first: {clouds_first}) is no time jump", save.hour);
            app.world_mut().resource_mut::<nvf_play::sim::SimState>().world.advance_hours(24.0).unwrap();
            app.update();
            app.update();
            assert!((jumped(&app) - 24.0 * GAME_HOUR_TO_CLOUD_SECS).abs() < 1.0, "a 24-hour wait after the load: {}", jumped(&app));
        }
    }
}

/// #5492, at the level the game runs: the real systems in order (`sky::fade_cadence`, which
/// reads the Volumetric clouds row and the archetype march's readiness, the fade taking the
/// stretch when SetWeather starts it, then `advance_cloud_atmosphere`, which takes the curve,
/// the cover and the fade) through 34.8 s of a 120 s fair-to-rain fade at 60 fps, the fade's
/// fraction 0.29 at the end. With the march ready (the shaped path, the default curve 1) the
/// deck holds back and the amount follows c^1.5; with it not (curve 0) the linear path: storm
/// about 0.16, amount about 0.45, as a run's log showed for both settings when the curve did
/// not take effect. The march drawn turning in the fade (the amount at the cut) moves nothing.
#[test]
fn the_running_systems_take_the_shaped_path_in_a_fade_started_stretched() {
    use crate::cloud_shadows::{CloudCoverOutput, CloudCoverPublished, WeatherCover};
    use crate::graphics::{Graphics, Preset};
    use crate::volumetric_clouds::CloudVolumeShown;
    use fnv_world::sky::Weather;
    const DT: f32 = 1.0 / 60.0;
    let own = |id: u32, mean: f32| Some(WeatherCover { id, mean, shares: [mean, 0.0, 0.0, 0.0] });
    let run = |ready: bool| -> (f32, [f32; 4], bool) {
        let sky = crate::sky::SkyState { weather: Weather { form_id: 10, classification: 1, ..Default::default() }, ..Default::default() };
        let mut app = App::new();
        app.insert_resource(Graphics { volumetric_clouds: true, ..Graphics::preset(Preset::Vanilla) })
            .insert_resource(CloudVolumeShown(true))
            .insert_resource(CloudArchetypeReady(ready))
            .insert_resource(sky)
            .insert_resource(Time::<()>::default())
            .insert_resource(CloudAtmosphereState::default())
            .insert_resource(CloudCoverPublished(Some(CloudCoverOutput {
                settling: None,
                uv_scale: Vec2::splat(1.0 / crate::cloud_shadows::REPEAT_UNITS),
                drift: [0.0; 2],
                plane_height: 20_000.0,
                mean_cover: 0.28,
                layer_cover: [[0.0; 4]; 2],
                layer_weathers: [Some(10), None],
                weathers: [own(10, 0.28), None],
                left_out: Vec::new(),
            })))
            .add_systems(Update, (crate::sky::fade_cadence, advance_cloud_atmosphere).chain());
        app.update();
        // SetWeather to the rain weather: the fade starts.
        app.world_mut().resource_mut::<crate::sky::SkyState>().script_weather(Weather { form_id: 20, classification: 4, ..Default::default() }, [None; 6], false, true);
        {
            let mut cover = app.world_mut().resource_mut::<CloudCoverPublished>();
            let c = cover.0.as_mut().unwrap();
            (c.weathers, c.layer_weathers) = ([own(20, 0.85), own(10, 0.28)], [Some(20), Some(10)]);
        }
        let frames = (34.8 / DT).round() as u32;
        for frame in 1..=frames {
            // The archetype march's readiness flickering in the fade does not turn the stretch.
            app.world_mut().resource_mut::<CloudArchetypeReady>().0 = ready && frame % 7 != 0;
            app.world_mut().resource_mut::<crate::sky::SkyState>().look.fade = frame as f32 * DT / 120.0;
            app.world_mut().resource_mut::<Time>().advance_by(std::time::Duration::from_secs_f32(DT));
            app.update();
        }
        let stretched = app.world().resource::<crate::sky::SkyState>().look.stretched;
        let s = app.world().resource::<CloudAtmosphereState>();
        (s.amount, s.weights, stretched)
    };
    let (shaped_amount, shaped_w, stretched) = run(true);
    assert!(stretched, "the march ready when the fade started: the fade stretched");
    let (linear_amount, linear_w, plain) = run(false);
    assert!(!plain);
    let deck = |w: [f32; 4]| w[2] + w[3];
    // The model at fade 0.29: shaped amount 0.28 + 0.57 * 0.29^1.5 = 0.369 and deck about 0.01;
    // linear amount 0.445 and storm about 0.16 (each a second behind its target).
    assert!(shaped_amount > 0.34 && shaped_amount < 0.385, "shaped amount: {shaped_amount}");
    assert!(deck(shaped_w) < 0.03, "shaped: the deck held back: {shaped_w:?}");
    assert!(linear_amount > 0.42 && linear_amount < 0.46, "linear amount: {linear_amount}");
    assert!(linear_w[3] > 0.12 && linear_w[3] < 0.2, "linear: the storm share as the run logged: {linear_w:?}");
}
