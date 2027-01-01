// SPDX-License-Identifier: GPL-3.0-or-later
//! The smoke scenario codemod-draw-clock: `draw_clock` read in `on_pose_finalize` of the
//! player for three seconds, logged every quarter of a second and summed up at the end.
//! Only a compiled mod has the motion tier, so this one is built first:
//! `cargo build --release --locked --target wasm32-wasip2` here, then copy
//! `target/wasm32-wasip2/release/draw_clock.wasm` as `mod.wasm` next to `codemod.toml`.

use std::sync::Mutex;

use nvforever_codemod::export_codemod_v04;
use nvforever_codemod::log::{self, Level};
use nvforever_codemod::v04::{
    motion_types, pose_control, ActorPost, ClaimBones, ClaimSpec, CodeModV04, PoseOut,
};

/// The player's reference.
const PLAYER: u32 = 0x14;
/// Seconds measured, and between two logged readings.
const MEASURED: f64 = 3.0;
const LOG_EVERY: f64 = 0.25;

struct Clock {
    /// The first and the last reading, once there is one.
    read: Option<(f64, f64)>,
    logged: f64,
    seconds: f64,
    next_log: f64,
    forward: u32,
    still: u32,
    back: u32,
    /// Readings that are not a whole step.
    between: u32,
    done: bool,
}

static CLOCK: Mutex<Clock> = Mutex::new(Clock {
    read: None,
    logged: 0.0,
    seconds: 0.0,
    next_log: LOG_EVERY,
    forward: 0,
    still: 0,
    back: 0,
    between: 0,
    done: false,
});

fn info(message: &str) {
    log::write(Level::Info, message);
}

struct DrawClock;

impl CodeModV04 for DrawClock {
    fn init() -> Result<(), String> {
        if motion_types::in_motion_tier() {
            return Ok(());
        }
        info(&format!(
            "outside the motion tier: {:.3}",
            motion_types::draw_clock()
        ));
        pose_control::claim_pose(
            PLAYER,
            &ClaimSpec {
                bones: ClaimBones::All,
                extra: Vec::new(),
                priority: 50,
                vanilla_as_input: false,
            },
        )
        .map_err(|e| e.message)?;
        Ok(())
    }

    fn on_pose_finalize(dt: f32, posts: Vec<ActorPost>) -> Vec<PoseOut> {
        let mut clock = CLOCK.lock().unwrap();
        if clock.done || !posts.iter().any(|p| p.actor == PLAYER) {
            return Vec::new();
        }
        let now = motion_types::draw_clock();
        let Some((first, last)) = clock.read else {
            info(&format!("first reading {now:.3}"));
            clock.read = Some((now, now));
            clock.logged = now;
            return Vec::new();
        };
        clock.read = Some((first, now));
        clock.seconds += f64::from(dt);
        if now > last {
            clock.forward += 1;
        } else if now < last {
            clock.back += 1;
        } else {
            clock.still += 1;
        }
        if now.fract() != 0.0 {
            clock.between += 1;
        }
        if clock.seconds >= clock.next_log {
            info(&format!("reading {now:.3} after {:.3}", clock.logged));
            clock.logged = now;
            clock.next_log += LOG_EVERY;
        }
        if clock.seconds >= MEASURED {
            clock.done = true;
            info(&format!(
                "{} forward, {} still, {} back, {} between steps, {:.1} steps a second",
                clock.forward,
                clock.still,
                clock.back,
                clock.between,
                (now - first) / clock.seconds
            ));
        }
        Vec::new()
    }
}

export_codemod_v04!(DrawClock);
