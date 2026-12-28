#[test]
fn lut_shader_composes_cleanly() {
    let modules = vec![
        (
            "embedded://bevy_core_pipeline/fullscreen_vertex_shader.wesl".into(),
            "struct FullscreenVertexOutput { @builtin(position) position: vec4<f32>, @location(0) uv: vec2<f32> }".into(),
        ),
        ("embedded://nvforever/lut.wesl".into(), include_str!("../../../nvf-render/src/lut.wesl").into()),
    ];
    let wgsl = crate::mesh_blend_shader_tests::compose(&modules, "embedded://nvforever/lut.wesl", &[]);
    assert!(wgsl.contains("textureSampleLevel"), "composed lut.wesl missing textureSampleLevel");
}
