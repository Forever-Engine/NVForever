//! The glint of characters' eyes (nvf-assets env_map.rs `eye_glint_uniforms`, #10669): the NIF
//! material with `NVF_EYE_GLINT` composed and validated by Naga under the default and Physical
//! lighting, with subsurface scattering's eye shading (`NVF_EYE`) and without, bindless or not.
//! No fragment is run: the CPU mirror is tested in nvf-assets.

use crate::support;
use support::{Compiled, Compiler};

const NIF: &str = "nvf_assets/nif_material.wesl";

fn has_fn(compiled: &Compiled, needle: &str) -> bool {
    compiled.module.functions.iter().any(|(_, f)| f.name.as_deref().is_some_and(|n| n.contains(needle)))
}

#[test]
fn the_eye_glint_compiles_in_every_lighting() {
    for physical_pbr in [false, true] {
        let mut compiler = Compiler::with_sss(physical_pbr);
        for scattering in [false, true] {
            let mut defs = Vec::new();
            if physical_pbr {
                defs.push("NVF_PHYSICAL_PBR");
            }
            if scattering {
                defs.extend(["NVF_EYE", "STANDARD_MATERIAL_CLEARCOAT"]);
            }
            let without = compiler.compile(NIF, &defs);
            assert!(!has_fn(&without, "eye_glint"), "{defs:?}");
            for extra in [&[][..], &["FACEGEN_TINT"][..], &["BINDLESS"][..]] {
                let mut defs = defs.clone();
                defs.push("NVF_EYE_GLINT");
                defs.extend(extra);
                let with = compiler.compile(NIF, &defs);
                for f in ["eye_glint_uv", "eye_glint_texel", "env_scene_light", "add_display"] {
                    assert!(has_fn(&with, f), "{defs:?}: {f}");
                }
            }
        }
    }
}
