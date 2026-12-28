//! GPU passes and ray-tracing work plans. The host supplies scene queries and ordering.
#![recursion_limit = "256"]

use bevy::prelude::*;

// Keep the logical asset names used by the WESL imports and existing pipelines.
macro_rules! embed {
    ($app:expr, $file:literal) => {
        $app.world().resource::<bevy::asset::io::embedded::EmbeddedAssetRegistry>().insert_asset(
            bevy::asset::io::embedded::watched_path(file!(), $file),
            std::path::Path::new(concat!("nvforever/", $file)),
            include_bytes!($file).as_slice(),
        )
    };
}

pub mod lamp_probe;
pub mod rtgi_collect {
    pub mod assemble;
    pub mod worker;
}
pub mod room_beam_pass;
pub mod rt_shadows;
pub mod rtgi_volume;
pub mod rtgi_window {
    pub mod schedule;
}
pub mod surface_buffer;

pub fn register_shadows(app: &mut App, handle: Handle<Shader>) {
    bevy::asset::load_internal_asset!(app, handle, "rt_shadows.wesl", |s, _| Shader::from_wesl(s, "embedded://nvforever/rt_shadows.wesl"));
}

pub fn register_volume(app: &mut App, handle: Handle<Shader>) {
    bevy::asset::load_internal_asset!(app, handle, "rtgi_volume.wesl", |s, _| Shader::from_wesl(s, "embedded://nvforever/rtgi_volume.wesl"));
}

pub fn register_readback(app: &mut App, handle: Handle<Shader>) {
    bevy::asset::load_internal_asset!(app, handle, "rtgi_readback.wesl", |s, _| Shader::from_wesl(s, "embedded://nvforever/rtgi_readback.wesl"));
}
