//! Which placed references draw a shape with External Emittance (BSShaderFlags bit 29), and
//! whether they name an emittance source (REFR XEMI): the reach of the rule for references
//! without one (docs/spec-notes/world.md §8 "External emittance", #10626).
//!
//! cargo run --release -p fnv-world --example emittance_survey -- <Data dir> <esm schema dir> <nif schema dir> [plugin...]
//!     per model with such a shape: placed references with / without XEMI, split into
//!     exterior and interior, then its flagged shapes (lit or unlit, emissive colour and
//!     multiplier, blend, glow map). Without plugins: the base game and its DLC.

use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_nif::scene::{scene_objects, Decoded};
use fnv_nif::{NifFile, Value};
use fnv_world::index::WorldIndex;
use fnv_world::placed::{base_object, placement};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

const MASTERS: [&str; 10] = [
    "FalloutNV.esm", "DeadMoney.esm", "HonestHearts.esm", "OldWorldBlues.esm", "LonesomeRoad.esm",
    "GunRunnersArsenal.esm", "ClassicPack.esm", "MercenaryPack.esm", "TribalPack.esm", "CaravanPack.esm",
];

/// References by [exterior with XEMI, exterior without, interior with, interior without].
type Counts = [u32; 4];

/// The visible flagged shapes of a model, one line each.
fn flagged(bytes: &[u8], schema: &fnv_nif::Schema) -> Option<Vec<String>> {
    let file = NifFile::parse(bytes, Some(schema)).ok()?;
    let dec = Decoded::new(&file, bytes, schema);
    let objects = scene_objects(&file, &dec);
    let by_block: HashMap<usize, _> = objects.iter().map(|o| (o.block, o)).collect();
    let mut out = Vec::new();
    for o in objects.iter().filter(|o| !o.is_node) {
        let mut chain = vec![o.block];
        let mut cur = o.parent;
        while let Some(p) = cur.filter(|_| chain.len() <= 512) {
            chain.push(p);
            cur = by_block.get(&p).and_then(|x| x.parent);
        }
        let hidden = chain.iter().any(|&b| {
            let s = dec.blocks[b].as_ref().ok();
            let name = s.and_then(|s| s.text("name")).unwrap_or("").to_ascii_lowercase();
            s.and_then(|s| s.int("flags")).unwrap_or(0) & 1 != 0 || name.starts_with("editormarker")
        });
        if hidden {
            continue;
        }
        // Ancestors first, the shape's own properties last (they win).
        let (mut shader, mut emissive, mut mult, mut alpha) = (None, None, None, None);
        for &b in chain.iter().rev() {
            for &r in dec.blocks[b].as_ref().ok().and_then(|s| s.refs("properties")).unwrap_or_default() {
                let Ok(r) = usize::try_from(r) else { continue };
                let Some(s) = dec.blocks.get(r).and_then(|x| x.as_ref().ok()) else { continue };
                match file.blocks[r].type_name.as_str() {
                    "NiMaterialProperty" => (emissive, mult) = (s.floats("emissive_color"), s.float("emissive_mult")),
                    "NiAlphaProperty" => alpha = s.int("flags"),
                    t if dec.is_a(r, "BSShaderProperty") => shader = Some((t.to_string(), r)),
                    _ => {}
                }
            }
        }
        let Some((ty, r)) = shader else { continue };
        let s = dec.blocks[r].as_ref().ok()?;
        if s.int("shader_flags").unwrap_or(0) & (1 << 29) == 0 {
            continue;
        }
        let glow = s
            .block_ref("texture_set")
            .and_then(|t| dec.get(t))
            .and_then(|ts| ts.list("textures"))
            .and_then(|l| l.get(2).cloned())
            .is_some_and(|v| matches!(v, Value::Str { text: Some(t), .. } if !t.is_empty()));
        let kind = if ty == "BSShaderNoLightingProperty" { "unlit" } else { "lit" };
        let blend = match alpha {
            Some(a) if a & 1 != 0 => format!("blend {}/{}", (a >> 1) & 15, (a >> 5) & 15),
            _ => "opaque".into(),
        };
        out.push(format!("{kind} {:?} emissive {:.2?} x{:.2} {blend}{}", o.name, emissive.unwrap_or_default(), mult.unwrap_or(1.0), if glow { " glow map" } else { "" }));
    }
    Some(out)
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let data = Path::new(&a[1]);
    let schema = Schema::load_dir(Path::new(&a[2])).unwrap();
    let nif_schema = fnv_nif::Schema::load_dir(Path::new(&a[3])).unwrap();
    let names: Vec<&str> = if a.len() > 4 { a[4..].iter().map(String::as_str).collect() } else { MASTERS.to_vec() };
    let plugins: Vec<Plugin> = names.iter().map(|m| Plugin::open(data.join(m)).unwrap()).collect();
    let lo = LoadOrder::new(&plugins).unwrap();
    let index = WorldIndex::build(&lo, &schema);
    let vfs = fnv_vfs::Vfs::open_default(data).unwrap();

    // Model -> references; a model is read once.
    let mut models: BTreeMap<String, (Counts, Vec<u32>)> = BTreeMap::new();
    let mut paths: HashMap<u32, Option<String>> = HashMap::new();
    for c in index.cells.values() {
        for &rf in &c.refs {
            let Some(p) = placement(&lo, &schema, rf).filter(|p| !p.deleted()) else { continue };
            let Some(b) = p.base else { continue };
            let Some(path) = paths.entry(b).or_insert_with(|| base_object(&lo, &schema, b)?.model_path()).clone() else { continue };
            let e = models.entry(path).or_default();
            e.0[usize::from(c.is_interior()) * 2 + usize::from(p.emittance.is_none())] += 1;
            if p.emittance.is_none() && e.1.len() < 3 {
                e.1.push(rf);
            }
        }
    }
    let mut total: BTreeMap<&str, (u32, Counts)> = BTreeMap::new();
    let mut lines = Vec::new();
    for (path, (n, examples)) in &models {
        let Some(Ok(bytes)) = vfs.read(path) else { continue };
        let Some(shapes) = flagged(&bytes, &nif_schema).filter(|s| !s.is_empty()) else { continue };
        let kind = match (shapes.iter().any(|s| s.starts_with("lit")), shapes.iter().any(|s| s.starts_with("unlit"))) {
            (true, true) => "lit and unlit",
            (true, false) => "lit",
            _ => "unlit",
        };
        let t = total.entry(kind).or_default();
        t.0 += 1;
        (0..4).for_each(|i| t.1[i] += n[i]);
        lines.push((n[1] + n[3], format!("{path}: exterior {} with, {} without; interior {} with, {} without {examples:08X?}\n    {}", n[0], n[1], n[2], n[3], shapes.join("\n    "))));
    }
    for (k, (m, n)) in total {
        println!("{k}: {m} models; exterior {} with XEMI, {} without; interior {} with, {} without", n[0], n[1], n[2], n[3]);
    }
    lines.sort_by_key(|l| std::cmp::Reverse(l.0));
    for (_, l) in lines {
        println!("{l}");
    }
}
