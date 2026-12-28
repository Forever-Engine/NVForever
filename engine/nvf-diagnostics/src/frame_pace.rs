use bevy::prelude::*;

/// How frames meet the display's refresh.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum DisplaySync {
    /// Shown as soon as drawn (may tear).
    Off,
    /// Each frame waits for the refresh.
    #[default]
    Vsync,
    /// Vsync, and the frame rate capped below the refresh rate for a G-Sync / FreeSync
    /// screen (`vrr_cap`).
    Variable,
}

impl DisplaySync {
    /// The settings page's choices, in order.
    pub const ALL: [DisplaySync; 3] = [DisplaySync::Off, DisplaySync::Vsync, DisplaySync::Variable];

    /// The name the page shows.
    pub fn name(self) -> &'static str {
        match self {
            DisplaySync::Off => "Off",
            DisplaySync::Vsync => "Vertical sync",
            DisplaySync::Variable => "Variable refresh",
        }
    }

    /// As kept in `NVForever.ini` (`display-sync=`).
    pub fn stored(self) -> &'static str {
        match self {
            DisplaySync::Off => "off",
            DisplaySync::Vsync => "vsync",
            DisplaySync::Variable => "variable",
        }
    }

    /// From the page's name or the INI's text, any case; also the old `vsync=` switch's
    /// values (1/0, on/off, true/false, yes/no) so an INI written before keeps working.
    pub fn parse(t: &str) -> Option<DisplaySync> {
        let t = t.trim().to_ascii_lowercase();
        DisplaySync::ALL.into_iter().find(|d| d.stored() == t || d.name().to_ascii_lowercase() == t).or(match t.as_str() {
            "1" | "on" | "true" | "yes" => Some(DisplaySync::Vsync),
            "0" | "false" | "no" => Some(DisplaySync::Off),
            "vrr" | "g-sync" | "gsync" | "freesync" => Some(DisplaySync::Variable),
            _ => None,
        })
    }

    /// Whether frames wait for the refresh.
    pub fn vsync(self) -> bool {
        self != DisplaySync::Off
    }
}

/// The display sync and the frame-rate cap.
#[derive(Resource, Clone, Copy, Debug, PartialEq, Eq)]
pub struct FramePace {
    pub sync: DisplaySync,
    /// Frames per second at most, as chosen on the page; 0: no cap.
    pub cap: u32,
}

impl FramePace {
    /// Whether the window presents with vsync, `dlssg` whether DLSS Frame Generation is asked
    /// for (`frame_gen::DlssgRequest`): as the display sync says, except that Variable refresh
    /// presents with vsync off while DLSS-G is asked for. DLSS-G needs vsync off on Vulkan
    /// (`frame_gen::dlss_unavailable_reason`); its frames are held under the refresh rate by
    /// variable refresh's cap, handed to Reflex (`wait_for_cap`), so a G-Sync screen still
    /// shows each one as it comes, without tearing [design: the vsync-off-and-cap setup VRR
    /// screens are run with; docs/spec-notes/display-sync.md].
    pub fn presents_vsync(&self, dlssg: bool) -> bool {
        match self.sync {
            DisplaySync::Off => false,
            DisplaySync::Vsync => true,
            DisplaySync::Variable => !dlssg,
        }
    }
}

/// The window's monitor's refresh rate in millihertz (`None`: not known yet), and the cap
/// variable refresh adds (0: none).
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Refresh {
    pub millihertz: Option<u32>,
    pub vrr_cap: u32,
}

/// Apply presentation settings and observe the monitor before telemetry snapshots them.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ApplyFramePace;

/// The cap the limiter keeps: the page's and variable refresh's, the lower when both.
pub fn effective_cap(cap: u32, vrr: u32) -> u32 {
    match (cap, vrr) {
        (0, v) => v,
        (c, 0) => c,
        (c, v) => c.min(v),
    }
}
