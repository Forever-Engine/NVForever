//! The state every part of the game reads, below `nvf-play` (#9334): the play state and
//! the order of its system sets, where the player is, the simulation as a resource, the
//! pause clock, the Pip-Boy's labels.
//!
//! `nvf-play` shows each of these under the name it had there. What lives here must not
//! need `nvf-play`, and this crate must not depend on `fnv-codemod` (wasmtime): a crate
//! that needs only this state then builds beside `nvf-play`, not after it (#9331).
//! `tests/below.rs` holds that.

use bevy::prelude::*;

pub mod clock;
pub mod graphics_resume;
pub mod labels;
pub mod loading;
pub mod locks;
pub mod perf_probe;
pub mod player;
pub mod sim;
pub mod smooth_terrain;
pub mod space;

pub use clock::{Paused, PlayClock};
pub use sim::SimState;

/// Whether the player is in the world, in a menu (no movement or looking in menus), in
/// a conversation or behind a loading screen.
#[derive(States, Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum PlayState {
    #[default]
    Playing,
    Menu,
    /// Talking to an actor (`nvf_play::dialogue`): a pausing menu like `Menu` (the player, the
    /// world and the game clock stand still, the cursor is free) with the dialogue
    /// screen's own keys; the actor's lines go on in real time.
    Dialogue,
    /// Behind a loading screen (`nvf_play::loading`): nothing happens in the world until the
    /// destination is loaded.
    Loading,
}

/// Order of the play systems within `Update`.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PlaySet {
    /// Read input (keys, mouse).
    Input,
    /// Stream physics cells, step the world, move the player and the camera.
    Physics,
    /// Crosshair ray, prompt, activation.
    Activation,
    /// Layer 5 scripts: events, the frame's tick, their effects (`nvf_play::script`).
    Scripts,
    /// Menus.
    Ui,
    /// Bring render entities in line with the simulation.
    Sync,
}

/// Marks the `Camera3d` that is the player's eyes.
#[derive(Component)]
pub struct PlayerCamera;

/// Where the player is now: the worldspace, and the interior cell when inside one. Set
/// from `nvf_play::PlayData` at the start; physics changes it when it applies a `nvf_play::Travel`
/// (PlaySet::Physics), so later sets of the same frame see the destination.
#[derive(Resource, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Location {
    /// The worldspace (FormID): the one being played, or, inside an interior, the one
    /// the player last walked in.
    pub world: u32,
    pub interior: Option<u32>,
}

/// Move the player to another place: through a door into an interior (`interior:
/// Some(cell)`) or out into a worldspace (`interior: None`; `world` names it, and may
/// differ from the one being played). Render streaming and physics both follow it.
/// Activation and scripts ask for it with a `nvf_play::loading::TravelRequest`; it goes out once
/// the loading screen is up.
#[derive(Message, Clone, Copy, Debug, PartialEq)]
pub struct Travel {
    /// The destination worldspace (FormID) for travel outdoors; `None` into an interior,
    /// or outdoors meaning the current worldspace.
    pub world: Option<u32>,
    pub interior: Option<u32>,
    /// Destination feet position, game space.
    pub feet: [f32; 3],
    /// Compass heading in degrees on arrival.
    pub heading_deg: f32,
    /// The view's pitch in degrees on arrival (negative looks down, as `Player::pitch`);
    /// `None` keeps the pitch the player had. A script's MoveTo of the player sets it to
    /// the marker's (`fnv_game` `move_ref`): the add-ons' intro slides and the ending's
    /// slides are framed for a level view, and the player cannot look there (#2710).
    pub pitch_deg: Option<f32>,
}

impl Travel {
    /// Where the player is after this travel, leaving `from`. Into an interior the
    /// worldspace stays the one left.
    pub fn destination(&self, from: Location) -> Location {
        match self.interior {
            Some(_) => Location { world: from.world, interior: self.interior },
            None => Location { world: self.world.unwrap_or(from.world), interior: None },
        }
    }
}

/// Whether the character creator studio is open, synced by `nvforever` from
/// `nvf_play::creator::CreatorMenu::in_studio()` so `nvf-render` does not depend on
/// `nvf-play` (#9331).
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderStudioState(pub bool);

/// Seamless crossings so far: a camera cut for every temporal history.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct SwapCount(pub u32);

/// Whether a debug switch's value turns it on: anything but unset, empty, `0`, `off`,
/// `false` and `no`.
pub fn debug_switch(value: Option<&str>) -> bool {
    value.map(|v| v.trim().to_ascii_lowercase()).is_some_and(|v| !matches!(v.as_str(), "" | "0" | "off" | "false" | "no"))
}

/// The game's FOV setting (degrees across 4:3) as Bevy's vertical angle (radians), which
/// stays fixed at other aspects ("Hor+") [hypothesis; docs/spec-notes/camera.md].
pub fn vertical_fov(setting_deg: f32) -> f32 {
    2.0 * ((setting_deg.to_radians() / 2.0).tan() * 3.0 / 4.0).atan()
}

/// Match FPS's ceiling, before it is held to 60-160: the frame-rate cap
/// in effect (`cap`: the page's limit, variable refresh's and frame generation's
/// real-frame cap, the lowest of them; 0 for none); with vertical sync no more than the
/// refresh rate; with no cap the display's refresh rate (`refresh_mhz`, millihertz),
/// whether vsync holds the frames to it or not. `None`: no cap and no known refresh rate.
pub fn display_hz(cap: u32, vsync: bool, refresh_mhz: Option<u32>) -> Option<u32> {
    let refresh = refresh_mhz.filter(|&m| m > 0).map(|m| (m + 500) / 1000);
    match (cap, refresh) {
        (0, r) => r,
        (c, Some(r)) if vsync => Some(c.min(r)),
        (c, _) => Some(c),
    }
}

/// The display's pace, as the renderer (`frame_pace`) last told it: the frame
/// rate Match FPS goes up to at most ([`display_hz`]).
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisplayPace(pub Option<u32>);
