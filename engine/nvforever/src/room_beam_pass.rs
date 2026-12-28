//! Validate the production passes with the host shader test helpers.
use bevy::prelude::*;
use bevy::render::render_resource::ShaderType;
use nvf_render_rt::room_beam_pass::{beam_view_uniform, BeamViewUniform, GpuBeam, RoomBeamCamera};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::medium_air_grid::tests::{block, plain_wgsl, validate};

    const ACCUMULATE_SOURCE: &str = include_str!("../../nvf-render-rt/src/room_beam.wesl");
    const COMPOSE_SOURCE: &str = include_str!("../../nvf-render-rt/src/room_beam_compose.wesl");
    const FIRST_PERSON: &str = include_str!("../../nvf-assets/src/first_person_depth.wesl");

    #[test]
    fn both_shaders_are_valid_wgsl_with_either_depth() {
        let prelude = FIRST_PERSON.replace("\r\n", "\n");
        for multisampled in [false, true] {
            let defs: &[&str] = if multisampled { &["MULTISAMPLED"] } else { &[] };
            let source = plain_wgsl(ACCUMULATE_SOURCE, defs, &prelude);
            validate(&source, "beam_vertex", wgpu::naga::ShaderStage::Vertex, &format!("accumulate, multisampled {multisampled}"));
            validate(&source, "beam_fragment", wgpu::naga::ShaderStage::Fragment, &format!("accumulate, multisampled {multisampled}"));
            validate(&plain_wgsl(COMPOSE_SOURCE, defs, ""), "beam_compose", wgpu::naga::ShaderStage::Fragment, &format!("compose, defs {defs:?}"));
        }
    }

    #[test]
    fn the_shaders_view_is_the_uniform_field_for_field() {
        let fields = ["clip_from_world: mat4x4<f32>,", "world_from_view: mat4x4<f32>,", "proj: vec4<f32>,", "viewport: vec4<f32>,", "tune: vec4<f32>,", "flags: vec4<f32>,"];
        for source in [ACCUMULATE_SOURCE, COMPOSE_SOURCE] {
            let source = source.replace("\r\n", "\n");
            let view = block(&source, "struct BeamView {");
            let found: Vec<&str> = view.lines().map(str::trim).filter(|l| !l.starts_with("//") && l.ends_with(',')).collect();
            assert_eq!(found, fields);
        }
        assert_eq!(BeamViewUniform::min_size().get(), 2 * 64 + 4 * 16);
        let source = ACCUMULATE_SOURCE.replace("\r\n", "\n");
        let beam = block(&source, "struct Beam {");
        let found: Vec<&str> = beam.lines().map(str::trim).filter(|l| !l.starts_with("//") && l.ends_with(',')).collect();
        assert_eq!(found, ["a: vec4<f32>,", "u: vec4<f32>,", "v: vec4<f32>,", "axis: vec4<f32>,", "lean: vec4<f32>,", "colour: vec4<f32>,"]);
        assert_eq!(GpuBeam::min_size().get(), 96);
    }

    #[test]
    fn the_uniform_takes_only_a_reverse_infinite_perspective() {
        let cam = RoomBeamCamera { beams: vec![GpuBeam::default(); 3], tune: Vec4::ONE, ..default() };
        // Bevy's reverse infinite perspective: clip w = -view z, the near term in w_axis.z.
        let clip = Mat4::from_cols(Vec4::new(1.0, 0.0, 0.0, 0.0), Vec4::new(0.0, 1.6, 0.0, 0.0), Vec4::new(0.0, 0.0, 0.0, -1.0), Vec4::new(0.0, 0.0, 5.0, 0.0));
        let u = beam_view_uniform(Mat4::from_translation(Vec3::X), clip, UVec2::new(2, 4), UVec2::new(1280, 720), &cam).expect("a perspective");
        assert_eq!(u.proj.z, 5.0);
        assert_eq!(u.proj.w, 3.0);
        assert_eq!(u.viewport, Vec4::new(2.0, 4.0, 1280.0, 720.0));
        // The eye's own position projects to nothing finite; a point ahead lands in the middle.
        let ahead = u.clip_from_world * Vec4::new(1.0, 0.0, -100.0, 1.0);
        assert!((ahead.x / ahead.w).abs() < 1e-5 && (ahead.y / ahead.w).abs() < 1e-5);
        assert!(beam_view_uniform(Mat4::IDENTITY, Mat4::IDENTITY, UVec2::ZERO, UVec2::ONE, &cam).is_none());
    }
}
