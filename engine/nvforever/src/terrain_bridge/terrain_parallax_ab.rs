//! Host systems and integration tests for nvf_terrain::terrain_parallax_ab.

pub(crate) use nvf_terrain::terrain_parallax_ab::*;
use bevy::prelude::*;
use bevy::render::view::screenshot::{save_to_disk, Screenshot, ScreenshotCaptured};
use nvf_play::pause::AidTime;
use nvf_play::phys::PhysState;
use nvf_play::player::Player;
use std::path::PathBuf;

/// Installed when the variable is set (`--play` only: the aids' clock).
pub fn install(app: &mut App) {
    let Ok(value) = std::env::var(ENV) else { return };
    match parse(&value) {
        Ok(specs) => {
            let listed: Vec<String> = specs
                .iter()
                .map(|s| {
                    let pose = match s.pose {
                        Pose::View => "",
                        Pose::Grazing => ", grazing",
                        Pose::HeadOn => ", head-on",
                    };
                    format!("{} s ({}{pose})", s.at, if s.hold { "hold" } else { "flip" })
                })
                .collect();
            info!("test aid {ENV}: {} sequences of three shots: {}", specs.len(), listed.join(", "));
            let dir = std::env::var_os("NVF_PLAY_TEST_SHOT_DIR").map_or_else(|| PathBuf::from("."), PathBuf::from);
            app.insert_resource(Ab { queue: specs.into(), run: None, captured: [None, None, None], dir, spot: None }).add_systems(Update, tick);
        }
        Err(e) => error!("test aid {ENV}: FAIL {e}"),
    }
}

fn set_switch(graphics: Option<&mut crate::graphics::Graphics>, on: bool, at: f32) {
    match graphics {
        Some(g) if g.terrain_parallax != on => {
            g.terrain_parallax = on;
            info!("terrain parallax ab at {at} s: switch {}", if on { "on" } else { "off" });
        }
        Some(_) => {}
        None => warn!("terrain parallax ab at {at} s: no graphics settings to switch"),
    }
}

fn tick(
    time: AidTime,
    mut ab: ResMut<Ab>,
    (mut graphics, gate): (Option<ResMut<crate::graphics::Graphics>>, Option<Res<crate::pipeline_gate::PipelineGate>>),
    (mut phys, mut player): (Option<ResMut<PhysState>>, Option<ResMut<Player>>),
    land: Land,
    mut commands: Commands,
) {
    let Some(now) = time.world_secs() else { return };
    let ab = &mut *ab;
    if ab.run.is_none() {
        let Some(&spec) = ab.queue.front().filter(|s| s.at <= now) else { return };
        ab.queue.pop_front();
        if spec.pose != Pose::View {
            let placed = match (phys.as_deref_mut(), player.as_deref_mut()) {
                (Some(phys), Some(player)) => pose_player(ab, spec.pose, spec.base, spec.at, &land, phys, player),
                _ => {
                    warn!("terrain parallax ab at {} s: FAIL no physics or player to pose", spec.at);
                    false
                }
            };
            if !placed {
                warn!("terrain parallax ab at {} s: FAIL sequence skipped (no pose)", spec.at);
                return;
            }
        }
        let restore = graphics.as_deref().is_some_and(|g| g.terrain_parallax);
        if !spec.hold {
            set_switch(graphics.as_deref_mut(), FLIP[0], spec.at);
        }
        ab.captured = [None, None, None];
        ab.run = Some(Run { spec, phase: 0, since: now, waiting: false, unsettled: false, restore, shifted: None });
        return;
    }
    let run = ab.run.as_mut().expect("a sequence runs");
    let at = run.spec.at;
    if run.waiting {
        if ab.captured[run.phase].is_none() {
            return;
        }
        run.waiting = false;
        run.phase += 1;
        run.since = now;
        if run.phase < 3 {
            if !run.spec.hold {
                set_switch(graphics.as_deref_mut(), FLIP[run.phase], at);
            }
            return;
        }
        // All three received.
        // With the aid's own pose an unknown cover counts as none: the pose is there to look at
        // ground the march moves, so not knowing that is no pass.
        let shifted = match (run.spec.pose, run.shifted.flatten()) {
            (Pose::View, s) => s,
            (_, s) => Some(s.unwrap_or(0.0)),
        };
        let (hold, unsettled, restore) = (run.spec.hold, run.unsettled, run.restore);
        ab.run = None;
        if !hold {
            set_switch(graphics.as_deref_mut(), restore, at);
        }
        let mode = if hold { "hold" } else { "flip" };
        let [Some(a), Some(b), Some(c)] = std::mem::take(&mut ab.captured) else { unreachable!("every shot received") };
        match measure(&a, &b, &c) {
            Ok(m) => {
                let verdict = match judge(&m, shifted) {
                    "bare" => "bare",
                    _ if unsettled => "unsettled",
                    v => v,
                };
                info!("terrain parallax ab at {at} s ({mode}): {}; {verdict}", describe(&m));
            }
            Err(e) => warn!("terrain parallax ab at {at} s ({mode}): FAIL {e}"),
        }
        return;
    }
    let waited = now - run.since;
    let settle = if run.phase == 0 && run.spec.pose != Pose::View { POSE_SETTLE_SECS } else { SETTLE_SECS };
    let busy = gate.as_deref().map_or(0, |g| g.busy());
    if waited < settle || (busy > 0 && waited < CAP_SECS) {
        return;
    }
    // Told once, before shot A; again with the switch on when nothing there was to be moved
    // with it off: heights from diffuse alphas are held only while it is on (terrain.rs).
    let bare = |s: Option<f32>| s.unwrap_or(0.0) < BARE_SHARE;
    if run.shifted.is_none() || (run.phase == 1 && !run.spec.hold && run.shifted.is_some_and(bare)) {
        run.shifted = Some(under_centre(at, &land, phys.as_deref_mut(), player.as_deref()));
    }
    run.unsettled |= busy > 0;
    run.waiting = true;
    let phase = run.phase;
    let state = match (run.spec.hold, graphics.as_deref()) {
        (false, _) => {
            if FLIP[phase] {
                "on"
            } else {
                "off"
            }
        }
        (true, Some(g)) if g.terrain_parallax => "on (held)",
        (true, _) => "off (held)",
    };
    let path = ab.dir.join(format!("terrain_parallax_ab_{at}s_{}.png", NAMES[phase]));
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        let _ = std::fs::create_dir_all(dir);
    }
    info!("terrain parallax ab at {at} s: shot {} with the switch {state} (after {waited:.1} s, {busy} pipelines busy): {}", NAMES[phase], path.display());
    commands.spawn(Screenshot::primary_window()).observe(save_to_disk(path)).observe(move |ev: On<ScreenshotCaptured>, mut ab: ResMut<Ab>| {
        let size = ev.image.texture_descriptor.size;
        let luma = ev.image.data.as_deref().and_then(|d| Luma::from_pixels(d, size.width as usize, size.height as usize));
        if luma.is_none() {
            warn!("terrain parallax ab: shot {} not four bytes a pixel ({:?}); measured as empty", NAMES[phase], ev.image.texture_descriptor.format);
        }
        ab.captured[phase] = Some(luma.unwrap_or_default());
    });
}
