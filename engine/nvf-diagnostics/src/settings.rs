use bevy::prelude::World;
use crate::upscaler::Upscaler;
/// The Frame rate counter switch's command-line switch (`--fps`): it decides with the INI
/// whether the frame split takes GPU timestamps from the start
/// (`perf_overlay::split::timestamps_wanted`), as `nvf_play::settings::apply_stored` reads it.
pub const FPS_COUNTER_SWITCHES: &str = "--fps";

/// The frame split row's command-line switches: none, so the INI's state always applies.
pub const FPS_SPLIT_SWITCHES: &str = "";

/// The rows of the settings page's Graphics and Display tabs a benchmark run with
/// `--benchmark-settings stored` does not read, and why (docs/design/benchmark-mode.md,
/// "Stored settings"). Every other row of those two tabs it registers and reads.
pub const BENCHMARK_ABSENT: &[(&str, &str)] = &[
    ("quality", "it reads the rows it covers and sets none at the start; its Steam Deck first start writes the INI"),
    (QUALITY_GOVERNOR_KEY, "a benchmark measures fixed settings, which the governor would lower while it measures"),
    (TEXTURE_STREAMING_KEY, "a benchmark measures fixed settings, and streaming changes the textures loaded while it measures"),
    ("monitor", "the window is the benchmark's own (--size)"),
    (nvf_play::settings_layout::gpu::KEY, "not a row there: the start reads the saved GPU itself (gpu_choice.rs), as a play run does"),
    ("resolution", "the window is the benchmark's own (--size)"),
    ("borderless", "the window is the benchmark's own (--size)"),
    ("split-layout", "the window is the benchmark's own (--size)"),
    ("field-of-view", "a benchmark keeps the command line's (--fov)"),
    ("viewmodel-field-of-view", "a benchmark draws no weapon in the hands"),
    ("hdr-output", "the window's output is the benchmark's own"),
    ("display-sync", "every benchmark presents its frames uncapped"),
    ("frame-cap", "every benchmark presents its frames uncapped"),
    ("physics-rate", "the play mode's physics, which a benchmark does not run"),
    (FRAME_GENERATION_KEY, "every benchmark draws without generated frames"),
    (FRAMES_KEY, "every benchmark draws without generated frames"),
    ("language", "the game's interface, which a benchmark does not draw"),
    ("menu-font", "the game's interface, which a benchmark does not draw"),
    ("box-background", "the game's interface, which a benchmark does not draw"),
    ("dialogue-subtitles", "the game's interface, which a benchmark does not draw"),
    ("general-subtitles", "the game's interface, which a benchmark does not draw"),
    ("dialogue-goodbye-hint", "the game's interface, which a benchmark does not draw"),
    ("UsePipBoy", "the game's interface, which a benchmark does not draw"),
    ("quantity-select-short-keys", "the game's interface, which a benchmark does not draw"),
    ("restart-prompt", "the game's interface, which a benchmark does not draw"),
    ("subtitle-position", "the game's interface, which a benchmark does not draw"),
    ("settings-view", "the pause menu's settings page, which a benchmark does not draw"),
    ("sneak-gauges", "the game's interface, which a benchmark does not draw"),
    ("caravan-tips", "the game's interface, which a benchmark does not draw"),
    ("dynamic-crosshair", "the game's interface, which a benchmark does not draw"),
    ("crosshair-style", "the game's interface, which a benchmark does not draw"),
    ("crosshair-size", "the game's interface, which a benchmark does not draw"),
    ("crosshair-thickness", "the game's interface, which a benchmark does not draw"),
    ("crosshair-gap", "the game's interface, which a benchmark does not draw"),
    ("crosshair-colour", "the game's interface, which a benchmark does not draw"),
    ("crosshair-own-opacity", "the game's interface, which a benchmark does not draw"),
    ("crosshair-opacity", "the game's interface, which a benchmark does not draw"),
    ("crosshair-first-person", "the game's interface, which a benchmark does not draw"),
    ("crosshair-third-person", "the game's interface, which a benchmark does not draw"),
    ("crosshair-aim-first-person", "the game's interface, which a benchmark does not draw"),
    ("crosshair-aim-third-person", "the game's interface, which a benchmark does not draw"),
    ("crosshair-scoped", "the game's interface, which a benchmark does not draw"),
    ("crosshair-no-gun", "the game's interface, which a benchmark does not draw"),
    ("crosshair-spread-shows", "the game's interface, which a benchmark does not draw"),
    ("crosshair-spread-limit", "the game's interface, which a benchmark does not draw"),
    ("crosshair-spread-speed", "the game's interface, which a benchmark does not draw"),
    ("crosshair-spread-scale", "the game's interface, which a benchmark does not draw"),
    ("crosshair-shotguns", "the game's interface, which a benchmark does not draw"),
    ("crosshair-shotgun-style", "the game's interface, which a benchmark does not draw"),
    ("crosshair-outline", "the game's interface, which a benchmark does not draw"),
    ("crosshair-aim-no-sights", "the game's interface, which a benchmark does not draw"),
    ("location-load-screens", "the game's interface, which a benchmark does not draw"),
    ("ui-scale", "the game's interface, which a benchmark does not draw"),
    ("menu-scale", "the game's interface, which a benchmark does not draw"),
    ("hud-colour", "the game's interface, which a benchmark does not draw"),
    ("hud-red", "the game's interface, which a benchmark does not draw"),
    ("hud-green", "the game's interface, which a benchmark does not draw"),
    ("hud-blue", "the game's interface, which a benchmark does not draw"),
    ("pipboy-colour", "the game's interface, which a benchmark does not draw"),
    ("pipboy-red", "the game's interface, which a benchmark does not draw"),
    ("pipboy-green", "the game's interface, which a benchmark does not draw"),
    ("pipboy-blue", "the game's interface, which a benchmark does not draw"),
    ("fps-counter", "a benchmark draws its own performance overlay, whatever this row says"),
    ("fps-counter-fps", "a benchmark draws its own performance overlay, whatever this row says"),
    ("fps-counter-graph", "a benchmark draws its own performance overlay, whatever this row says"),
    ("fps-counter-split", "a benchmark draws its own performance overlay, whatever this row says"),
    ("fps-counter-cpu", "a benchmark draws its own performance overlay, whatever this row says"),
    ("fps-counter-gpu", "a benchmark draws its own performance overlay, whatever this row says"),
    ("fps-counter-vram", "a benchmark draws its own performance overlay, whatever this row says"),
    ("fps-counter-ram", "a benchmark draws its own performance overlay, whatever this row says"),
    ("fps-counter-loaded", "a benchmark draws its own performance overlay, whatever this row says"),
    ("fps-counter-upscaling", "a benchmark draws its own performance overlay, whatever this row says"),
    ("fps-counter-version", "a benchmark draws its own performance overlay, whatever this row says"),
    ("fps-counter-low", "a benchmark draws its own performance overlay, whatever this row says"),
];

/// The rows of another tab a benchmark with stored settings reads all the same: how its
/// frames reach the window, on Debug since #9746.
const BENCHMARK_ELSEWHERE: &[&str] = &[DEFERRED_PRESENT_KEY];

/// Whether a benchmark run with stored settings reads the row `key` (any case): a row the
/// settings page shows on its Graphics or Display tab (`nvf_play::settings_layout::SECTIONS`)
/// and not one of [`BENCHMARK_ABSENT`], or one of [`BENCHMARK_ELSEWHERE`].
pub fn benchmark_reads(key: &str) -> bool {
    let tab = nvf_play::settings_layout::SECTIONS.iter().find(|s| s.keys.iter().any(|k| k.eq_ignore_ascii_case(key))).map(|s| s.placement.tab);
    BENCHMARK_ELSEWHERE.iter().any(|k| k.eq_ignore_ascii_case(key)) || matches!(tab, Some("Graphics" | "Display")) && !BENCHMARK_ABSENT.iter().any(|(k, _)| k.eq_ignore_ascii_case(key))
}

/// How many of the rows a benchmark run reads ([`benchmark_rows_only`]'s lines) `text` holds:
/// 0 for no file (empty text), an empty one, or one without them, as a fresh install's.
pub fn benchmark_rows_stored(text: &str) -> usize {
    fnv_install::ini_pairs(&benchmark_rows_only(text), nvf_play::settings::SECTION).len()
}

/// The INI's text as a benchmark run reads it (an INI migration, run before the rows read
/// it): `[Settings]`'s lines of the rows it reads ([`benchmark_reads`]) and of the Upscaler
/// row's older key, in the file's order; nothing else, so no other row registered in the
/// run (the player reports' own, HDR output) takes a stored value.
pub fn benchmark_rows_only(text: &str) -> String {
    use std::fmt::Write as _;
    let section = nvf_play::settings::SECTION;
    fnv_install::ini_pairs(text, section).into_iter().filter(|(k, _)| k.eq_ignore_ascii_case(LEGACY_KEY) || benchmark_reads(k)).fold(format!("[{section}]\n"), |mut out, (k, v)| {
        let _ = writeln!(out, "{k}={v}");
        out
    })
}

/// The rows a benchmark run read ([`benchmark_reads`]) as the INI keeps them now, for its
/// report: key and text.
pub fn benchmark_texts(world: &World) -> std::collections::BTreeMap<String, String> {
    nvf_play::settings::texts_now(world).into_iter().filter(|(k, _)| benchmark_reads(k)).map(|(k, v)| (k.to_string(), v)).collect()
}

pub const UPSCALER_KEY: &str = "upscaler";

/// The one row the two took over from, under the name it had when FSR 3.1 was its only
/// upscaler: still read from an INI that lacks `upscaler` (`set_older_key`) and still taken by
/// the test aids (`set_list_alias`), by its eleven names (`graphics::FSR_UPSCALING_CHOICES`)
/// and the early slider build's numbers.
pub const LEGACY_KEY: &str = "fsr-upscaling";

/// The Upscaler row's choices by the names the INI, the log and the test aids use (the page
/// shows them by `upscaler_label`).
/// Bilinear (#2414, `upscaler/scale.rs`) is in reach on every GPU. MetalFX is listed last on every
/// platform; off macOS or off the Metal renderer it is held out of reach with its reason
/// (`upscaler_unavailable`), as DLSS and SGSR 2 are, and a Mac's INI still loads.
pub const UPSCALERS: [(&str, Upscaler); 6] = [("Off", Upscaler::Off), ("FSR 3.1", Upscaler::Fsr), ("DLSS", Upscaler::Dlss), ("SGSR 2", Upscaler::Sgsr2), ("Bilinear", Upscaler::Bilinear), ("MetalFX", Upscaler::MetalFx)];

/// The Upscaler row's choice of this name (any case).
pub fn upscaler_named(name: &str) -> Option<Upscaler> {
    UPSCALERS.iter().find(|(n, _)| n.eq_ignore_ascii_case(name.trim())).map(|(_, u)| *u)
}

pub const DEFERRED_PRESENT_KEY: &str = "deferred-present";
pub const QUALITY_GOVERNOR_KEY: &str = "adaptive-quality";
pub const TEXTURE_STREAMING_KEY: &str = "texture-streaming";
pub const FRAME_GENERATION_KEY: &str = "frame-generation";
pub const FRAMES_KEY: &str = "frame-generation-frames";
