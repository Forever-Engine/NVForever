use bevy::prelude::Resource;
use std::sync::atomic::AtomicU64;

/// Which frame generation the Frame generation row (`--frame-generation`) asks for: none, FSR
/// 3.1's (this module) or NVIDIA's DLSS Frame Generation through Streamline (`dlss/frame_gen.rs`,
/// #2317).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FrameGenKind {
    #[default]
    Off,
    Fsr,
    Dlss,
}

impl FrameGenKind {
    /// The row's choices, in order.
    pub const ALL: [FrameGenKind; 3] = [FrameGenKind::Off, FrameGenKind::Fsr, FrameGenKind::Dlss];

    /// The name the row shows.
    pub fn name(self) -> &'static str {
        match self {
            FrameGenKind::Off => "Off",
            FrameGenKind::Fsr => "FSR 3.1",
            FrameGenKind::Dlss => "DLSS",
        }
    }

    /// As kept in `NVForever.ini` (`frame-generation=`).
    pub fn stored(self) -> &'static str {
        match self {
            FrameGenKind::Off => "off",
            FrameGenKind::Fsr => "fsr",
            FrameGenKind::Dlss => "dlss",
        }
    }

    /// From the row's name, the INI's text or the command line's value, any case; also the
    /// switch the row was before (#2317): on (`true`, `1`, `yes`) is FSR 3.1's, off is Off.
    pub fn parse(text: &str) -> Option<FrameGenKind> {
        let t = text.trim().to_ascii_lowercase();
        FrameGenKind::ALL.into_iter().find(|k| k.stored() == t || k.name().to_ascii_lowercase() == t).or(match t.as_str() {
            "true" | "on" | "1" | "yes" | "fsr 3" | "fsr3" => Some(FrameGenKind::Fsr),
            "false" | "0" | "no" => Some(FrameGenKind::Off),
            _ => None,
        })
    }
}

/// Generated frames presented since the start, shared by the render world (which counts them)
/// and the main world's performance overlay (`perf_overlay/`, whose FPS row shows frames
/// presented and real frames apart).
#[derive(Resource, Clone, Default)]
pub struct GeneratedFrames(pub std::sync::Arc<AtomicU64>);
