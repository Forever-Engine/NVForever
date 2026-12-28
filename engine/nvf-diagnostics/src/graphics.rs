use bevy::{light::ShadowFilteringMethod, prelude::*};

/// The look as a whole (`--graphics`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Preset {
    /// The picture the parity and picture checks compare: nothing of this module.
    Vanilla,
    /// Every improvement of this module on.
    Enhanced,
}

/// The settings page's shadow-filter choices, in its order.
pub const SHADOW_FILTERS: [(&str, ShadowFilteringMethod); 3] = [
    ("Fast", ShadowFilteringMethod::Hardware2x2),
    ("Smooth", ShadowFilteringMethod::Gaussian),
    ("Temporal", ShadowFilteringMethod::Temporal),
];

/// Marks a run whose measuring paths (the frame-time aid, frame telemetry's `gpu`, the span
/// profile) asked for the GPU diagnostics: they then record all the time, and the frame
/// split (`perf_overlay::split`) never takes the recorder out.
#[derive(Resource)]
pub struct MeasuringDiagnostics;

/// Add the shared GPU diagnostics once when a measuring path needs them, and mark the run
/// as measuring with them ([`MeasuringDiagnostics`]).
pub fn ensure_render_diagnostics(app: &mut App) {
    app.insert_resource(MeasuringDiagnostics);
    add_render_diagnostics(app);
}

/// Add the GPU diagnostics unless they are there (another path, or Bevy's own with Tracy);
/// true when this call added them.
pub fn add_render_diagnostics(app: &mut App) -> bool {
    if app.is_plugin_added::<bevy::render::diagnostic::RenderDiagnosticsPlugin>() {
        return false;
    }
    app.add_plugins(bevy::render::diagnostic::RenderDiagnosticsPlugin);
    true
}
