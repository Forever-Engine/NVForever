#[test]
fn composes_via_bevy_wesl_for_both_depth_modes() {
    use crate::mesh_blend_shader_tests::{compose, vendored_modules};
    use bevy::shader::ShaderDefVal;
    let mut modules = vendored_modules();
    for (name, source) in [
        ("nvforever/ssgi", include_str!("../../../nvf-render/src/ssgi.wesl")),
        ("nvf_assets/first_person_depth", include_str!("../../../nvf-assets/src/first_person_depth.wesl")),
    ] {
        modules.push((format!("embedded://{name}.wesl"), source.into()));
    }
    for multi in [false, true] {
        let defs = vec![ShaderDefVal::Bool("MULTISAMPLED".into(), multi)];
        let source = compose(&modules, "embedded://nvforever/ssgi.wesl", &defs);
        assert!(source.contains("trace") && source.contains("composite"), "multi {multi}");
    }
}
