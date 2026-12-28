//! Rendering subsystems for NVForever, building beside `nvf-play` above `nvf-base` (#9331).
//!
//! Nothing here may depend on `nvf-play`, `nvforever`, `fnv-codemod` or `wasmtime`
//! (`tests/no_host.rs` enforces that against `engine/Cargo.lock`).

#![recursion_limit = "256"]

/// A line to stderr that never panics when stderr is a closed pipe (matching `nvf-play`).
#[allow(unused_macros)]
macro_rules! eprintln {
    ($($t:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), $($t)*);
    }};
}

/// Embed a shader or asset file under `embedded://nvforever/<path>` so every
/// `embedded://nvforever/...` load and WESL `import nvforever::...` resolves identically
/// after moving rendering modules from `nvforever` into `nvf-render` (#9331).
#[macro_export]
macro_rules! embed_nvforever_asset {
    ($app:expr, $path:expr) => {{
        let embedded = $app
            .world_mut()
            .resource_mut::<bevy::asset::io::embedded::EmbeddedAssetRegistry>();
        embedded.insert_asset(
            bevy::asset::io::embedded::watched_path(file!(), $path),
            std::path::Path::new(concat!("nvforever/", $path)),
            include_bytes!($path),
        );
    }};
}

pub mod aerial;
pub mod anti_lag;
#[cfg(apple_metal)]
pub mod apple;
pub mod atmo_luts;
pub mod blit_warm;
pub mod cloud_archetypes;
pub mod cloud_ground_carve;
pub mod cloud_height;
pub mod cloud_noise;
pub mod cloud_shadows;
#[cfg(not(target_os = "android"))]
pub mod deferred_present;
pub mod dev_aids;
pub mod dlss;
pub mod exit_wait;
pub mod eye_adapt;
pub mod ffx_api;
pub mod fg_presenter;
pub mod fg_ui_layer;
pub mod fly;
pub mod fog;
pub mod frame_gen;
pub mod frame_pace;
pub mod fsr;
pub mod gpu_poll;
pub mod graphics;
pub mod ground_dust;
pub mod haze;
pub mod lights;
pub mod lodgen;
pub mod lut;
pub mod medium;
pub mod medium_air;
pub mod medium_air_compose;
pub mod medium_air_demand;
pub mod medium_air_grid;
pub mod medium_air_light;
pub mod medium_air_local;
pub mod night_sky;
pub mod nv_low_latency;
pub mod physical_aerial;
pub mod physical_aerial_hook;
pub mod pipeline_gate;
pub mod place_layers;
pub mod post;
pub mod seams;
pub mod shadow_rate;
pub mod sky;
pub mod ssao;
pub mod ssao_lighting;
pub mod ssgi;
pub mod sss;
pub mod sun_heightfield;
pub mod sun_visibility;
pub mod surface_sim;
pub mod taa;
pub mod terrain_shadows;
pub mod tone_presets;
pub mod upscaler;
pub mod volumetric_clouds;
pub mod volumetric_clouds_light;
pub mod volumetric_clouds_lightvol;
pub mod volumetric_clouds_model2;
#[cfg(any(test, debug_assertions, feature = "dev-aids"))]
pub mod volumetric_clouds_tune;
pub mod volumetric_clouds_wisp;
pub mod wine;
pub mod world;
