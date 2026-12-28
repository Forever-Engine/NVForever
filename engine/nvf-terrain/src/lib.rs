//! Landscape, distant scenery, vegetation and water rendering.
//! Host systems supply streaming, camera and graphics policy via the shared inputs.

#![recursion_limit = "256"]

/// A line to stderr that never panics when stderr is a closed pipe.
#[allow(unused_macros)]
macro_rules! eprintln {
    ($($t:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), $($t)*);
    }};
}

pub mod distant_lights;
pub mod distant_objects;
pub mod grass;
pub mod lod;
pub mod lodgen;
pub mod mesh_terrain_blend;
pub mod ripples;
pub mod river_flow;
pub mod seams;
pub(crate) use seams as world;
pub mod shaders;
pub mod terrain;
pub mod terrain_lod;
pub mod terrain_parallax_ab;
pub mod terrain_surface;
pub mod terrain_wireframe;
pub mod tree;
pub mod treelod;
pub mod underwater;
pub mod underwater_caustics;
pub mod water;
pub mod wind_dust;

#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
