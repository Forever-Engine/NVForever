//! Volume admission, visits and live update scheduling.
pub mod plan;
pub mod entry {
    pub mod visit;
    pub mod live {
        pub mod check;
        pub mod guard;
        pub mod rounds;
        pub mod stamps;
    }
}

/// Whether lights.rs has put the hook into `pbr_functions`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HookState {
    /// Bevy's `pbr_functions` has not loaded yet.
    Pending,
    Installed,
    /// The source was not as expected: no view may get a volume.
    Failed,
}

/// A visit of an interior, or of the exterior (the window's, `exterior_place`): what a volume is
/// for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    /// The interior cell's FormID; outdoors the worldspace's, which no cell has [design]: the two
    /// kinds of visit never meet.
    pub cell: u32,
    /// `Streamer::travels`: a travel into the same cell is another visit.
    pub travels: u64,
    /// The running game's instance, another after a load; none before the scripts run.
    pub game: Option<u64>,
}

/// How a room's bounce light is solved ([design], docs/design/rtgi-solver.md "The physical source"): under the
/// Physical lighting row (`nvf_assets::authored::physical_pbr`, what lights.rs patches the light loop by) the lamps
/// and the directional are lit as the physical light loop draws them, the light the physical hook
/// (`nvf_rtgi_physical`) adds at gain 1; else the display-value sum's, which the display hook's fit scales. The
/// entry's light and the live updates' take it alike (rtgi_collect/assemble.rs `light_of`).
pub fn light_source() -> nvf_rtgi::Source {
    if nvf_assets::authored::physical_pbr() {
        nvf_rtgi::Source::Physical
    } else {
        nvf_rtgi::Source::Display
    }
}
