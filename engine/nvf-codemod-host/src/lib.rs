//! Host-side Code Mods engine adapters for NVForever.
//!
//! Sits in parallel above `nvf-play` and `nvf-assets`
//! with zero dependency on `nvforever` (`tests/no_host.rs` enforces that with
//! Cargo’s dependency tree).

#![recursion_limit = "256"]

use bevy::prelude::*;

pub mod seams;

pub mod codemod_anim;
pub mod codemod_anim_ik;
pub mod codemod_content;
pub mod codemod_destruct;
pub mod codemod_devtools;
pub mod codemod_gltf;
pub mod codemod_gltf_pbr;
pub mod codemod_gltf_prep;
pub mod codemod_hud;
pub mod codemod_motion;
pub mod codemod_motion_debug;
pub mod codemod_probe;
pub mod codemod_procedural;
pub mod codemod_projectiles;
pub mod codemod_render_fx;
pub mod codemod_rig;
pub mod codemod_ui_menus;
pub mod codemod_vehicles;
pub mod codemod_vfx;
pub mod codemod_visual;
pub mod codemod_weather;
pub mod codemod_world_builder;
pub mod codemod_world_sim;

/// Register the Update-schedule Code Mods asset consumers (`drive_vfx`, `drive_codemod_hud`,
/// `drive_codemod_projectiles`, `attach_form_models`, `drive_codemod_content`, `drive_vehicles`).
pub fn register_codemod_asset_consumers(app: &mut App) {
    app.init_resource::<seams::PendingCodemodAi>()
        .add_systems(
            Update,
            codemod_vfx::drive_vfx
                .after(nvf_play::PlaySet::Scripts)
                .after(codemod_devtools::CodemodHotReloadEvictSet)
                .before(crate::seams::RenderSet::ImageSpaceGrade)
                .run_if(nvf_play::codemods::host_active),
        )
        .add_systems(
            Update,
            (
                codemod_hud::drive_codemod_hud,
                (
                    codemod_projectiles::drive_codemod_projectiles,
                    codemod_projectiles::attach_form_models
                        .run_if(resource_exists::<nvf_assets::GameData>),
                )
                    .chain()
                    .after(codemod_devtools::CodemodHotReloadEvictSet),
                codemod_content::drive_codemod_content
                    .after(codemod_devtools::CodemodHotReloadEvictSet),
                codemod_vehicles::drive_vehicles.after(codemod_devtools::CodemodHotReloadEvictSet),
            )
                .after(nvf_play::PlaySet::Scripts)
                .run_if(nvf_play::codemods::host_active),
        );
}

/// Register the Code Mod DevTools bridge and (when `dev_cfg.dev_mode`) plugin.
pub fn register_codemod_devtools(app: &mut App, dev_cfg: codemod_devtools::CodemodDevToolsConfig) {
    let bridge3g = app
        .world()
        .get_resource::<nvf_play::codemod_p3g::Phase3gBridge>()
        .cloned()
        .unwrap_or_default();
    bridge3g.set_dev_mode(dev_cfg.dev_mode);
    app.insert_resource(bridge3g);
    if dev_cfg.dev_mode {
        app.add_plugins(codemod_devtools::CodemodDevToolsPlugin { config: dev_cfg });
    }
}
