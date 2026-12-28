/// `--sun-shadows=<mode>`: the mode the sun's shadows start in.
#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum SunShadowMode {
    Performance,
    Quality,
}

/// Whether the sun's shadows start on, before the shadow distance and the INI (`main`): a
/// mode given (`--sun-shadows`), or a `--play` run without `--no-sun-shadows`.
pub fn sun_shadows_start(mode_given: bool, play: bool, no_sun_shadows: bool) -> bool {
    mode_given || (play && !no_sun_shadows)
}
