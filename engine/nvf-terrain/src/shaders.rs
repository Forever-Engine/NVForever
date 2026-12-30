//! Preserve the virtual package used by existing WESL imports and material paths.
use bevy::asset::io::embedded::EmbeddedAssetRegistry;
use bevy::prelude::*;
use bevy::shader::Shader;
use std::path::{Path, PathBuf};

// Bevy's embedded_asset! would derive the new crate's name instead of nvforever.
macro_rules! embed_nvforever_asset {
    ($name:ident, $file:literal) => {
        pub fn $name(app: &mut App) {
            let registry = app.world_mut().resource_mut::<EmbeddedAssetRegistry>();
            registry.insert_asset(
                PathBuf::from(file!()).with_file_name($file),
                Path::new(concat!("nvforever/", $file)),
                include_bytes!($file),
            );
        }
    };
}

embed_nvforever_asset!(terrain, "terrain.wesl");
embed_nvforever_asset!(terrain_capture, "terrain_capture.wesl");
embed_nvforever_asset!(water, "water.wesl");
embed_nvforever_asset!(underwater_caustics, "underwater_caustics.wesl");
embed_nvforever_asset!(grass, "grass.wesl");
embed_nvforever_asset!(tree, "tree.wesl");
embed_nvforever_asset!(distant_lights, "distant_lights.wesl");

// These imports are loaded by stable handle. The mip compute shader is raw WGSL
// consumed directly by terrain_surface::MIP_SHADER.
macro_rules! internal_shader {
    ($name:ident, $file:literal) => {
        pub fn $name(app: &mut App, handle: Handle<Shader>) {
            bevy::asset::load_internal_asset!(app, handle, $file, |s, _| {
                Shader::from_wesl(s, concat!("embedded://nvforever/", $file))
            });
        }
    };
}

internal_shader!(caustics, "caustics.wesl");
internal_shader!(terrain_surface, "terrain_surface.wesl");
internal_shader!(terrain_weights, "terrain_weights.wesl");
