use crate::graphics;
use nvf_play::settings::choice_part;
use bevy::prelude::Resource;
use std::path::{Path, PathBuf};
/// Test aid: the folder the preset files are read from instead of the game folder (smoke
/// scenarios use made-up files; a folder without them shows the row missing).
pub const PRESETS_ENV: &str = "NVF_PLAY_TEST_QUALITY_PRESETS";

/// The presets: the name the row shows (our own words: the load order has no game setting
/// for them [documented: FalloutNV.esm holds no "Very High" string, searched 2026-11-09])
/// and the file beside `Fallout_default.ini` [documented: the install's files].
pub const PRESETS: [(&str, &str); 4] = [("Low", "low.ini"), ("Medium", "medium.ini"), ("High", "high.ini"), ("Very High", "VeryHigh.ini")];

/// How a preset key's value becomes a row's value [design: #1966].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Map {
    /// A switch row: on when the number is not 0.
    Switch,
    /// A slider row's part: the number against the largest number the preset files found
    /// give that key (the fullest preset draws at 100%), brought onto the slider's range
    /// and steps by the row.
    Part,
    /// The Shadow filtering row: 0 is Fast, any other number Smooth (the vanilla filter);
    /// Temporal is NVForever's own and no preset takes it [design; what the original does
    /// with each number is not known: hypothesis].
    ShadowFilter,
}

/// A preset key and the row it sets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mapped {
    pub section: &'static str,
    pub key: &'static str,
    pub row: &'static str,
    pub map: Map,
}

const fn mapped(section: &'static str, key: &'static str, row: &'static str, map: Map) -> Mapped {
    Mapped { section, key, row, map }
}

/// The preset keys that set a row, in the files' order [design: #1966; which key means
/// what is read from its name, docs/spec-notes/quality-presets.md]. Anti-aliasing (the
/// files' multisampling) and FSR are left to their own rows until the maintainer says
/// otherwise (#1966's question), and the anisotropy to the enhanced effects.
pub const MAPPED: [Mapped; 9] = [
    mapped("Display", "fShadowLODStartFade", "shadow-distance", Map::Part),
    mapped("Display", "bDrawShadows", "sun-shadows", Map::Switch),
    mapped("Display", "iShadowFilter", "shadow-filter", Map::ShadowFilter),
    mapped("LOD", "fLODFadeOutMultActors", "actor-distance", Map::Part),
    mapped("LOD", "fLODFadeOutMultObjects", "object-distance", Map::Part),
    mapped("LOD", "fLODFadeOutMultItems", "item-distance", Map::Part),
    mapped("Grass", "fGrassStartFadeDistance", "grass-distance", Map::Part),
    mapped("Water", "bUseWaterReflections", "water-mirror", Map::Switch),
    mapped("BlurShaderHDR", "bDoHighDynamicRange", "glow", Map::Switch),
];

/// The preset files' other keys: no NVForever row counts for them, so a preset leaves them
/// unused (docs/spec-notes/quality-presets.md says why for each) [design: #1966].
pub const UNUSED: [(&str, &str); 32] = [
    ("Display", "iMultiSample"),
    ("Display", "iWaterMultisamples"),
    ("Display", "bTransparencyMultisampling"),
    ("Display", "iMaxDecalsPerFrame"),
    ("Display", "iMaxAnisotropy"),
    ("Display", "iTexMipMapSkip"),
    ("Display", "iTexMipMapMinimum"),
    ("Display", "fDecalLOD1"),
    ("Display", "fDecalLOD2"),
    ("Display", "iActorShadowCountInt"),
    ("Display", "iActorShadowCountExt"),
    ("Display", "fSpecularLODStartFade"),
    ("Display", "fLightLODStartFade"),
    ("Display", "iShadowMapResolution"),
    ("TerrainManager", "fTreeLoadDistance"),
    ("TerrainManager", "fBlockLoadDistanceLow"),
    ("TerrainManager", "fBlockLoadDistance"),
    ("TerrainManager", "fSplitDistanceMult"),
    ("TerrainManager", "fHighBlockLoadDistanceLow"),
    ("Grass", "b30GrassVS"),
    ("Imagespace", "bDoDepthOfField"),
    ("Imagespace", "iRadialBlurLevel"),
    ("Water", "bUseWaterRefractions"),
    ("Water", "bUseWaterReflectionBlur"),
    ("Water", "bUseWaterDisplacements"),
    ("Water", "bUseWaterDepth"),
    ("Water", "iWaterReflectWidth"),
    ("Water", "iWaterReflectHeight"),
    ("Water", "bReflectExplosions"),
    ("Water", "iWaterBlurAmount"),
    ("Water", "bAutoWaterSilhouetteReflections"),
    ("Water", "bForceHighDetailReflections"),
];

/// NVForever's own rows a preset sets beside the files' keys: (preset, row, the choice it
/// takes) [design, #2864]. Smooth terrain is not in the original, so no preset file names
/// it; on an integrated GPU (Intel N150, 1920x1080, the Low preset's rows, Goodsprings at
/// noon) 4 x 4 costs 9 ms of a 73 ms frame and 2 x 2 3 ms [observed: #2864], so the two
/// lower presets turn it off and the two upper ones keep the default. The row applies at
/// the next start (`nvf_play::smooth_terrain`), and so does a preset's change to it.
pub const OWN: [(&str, &str, &str); 5] = [
    ("Low", nvf_play::smooth_terrain::KEY, "Off"),
    ("Medium", nvf_play::smooth_terrain::KEY, "Off"),
    ("High", nvf_play::smooth_terrain::KEY, "4 x 4"),
    ("Very High", nvf_play::smooth_terrain::KEY, "4 x 4"),
    (STEAM_DECK, nvf_play::smooth_terrain::KEY, "Off"),
];

/// NVForever's own preset for the Steam Deck (#3909), our own name [design]: the install's
/// High (its file's rows, read as for the others, so no value of the file is here) with the
/// two additions of NVForever that cost the most on the Deck's GPU turned off, as the
/// original draws: no sun shadows (the original casts none from the world, docs/spec-notes/
/// world.md §6) and no smooth terrain (not in the original, [`OWN`]). Offered only while
/// High is: it is made from High's file.
pub const STEAM_DECK: &str = "Steam Deck";

/// The rows the Steam Deck preset takes from High with another value: (row, value as
/// `Setting::value` gives it) [design, #3909: measured on a Steam Deck LCD at 1280x800,
/// SMAA, Goodsprings, Novac and Primm at noon: sun shadows and smooth terrain off took 59.3,
/// 52.5 and 54.6 frames a second to 67.6, 62.3 and 68.1].
pub const STEAM_DECK_ROWS: [(&str, f32); 1] = [("sun-shadows", 0.0)];

/// The Steam Deck preset from High ([`STEAM_DECK`]): High's rows with [`STEAM_DECK_ROWS`]
/// in their place, and its own rows' choices ([`OWN`]).
pub fn steam_deck_from(high: &QualityPreset) -> QualityPreset {
    let rows = high.rows.iter().map(|&(k, v)| (k, STEAM_DECK_ROWS.iter().find(|(r, _)| *r == k).map_or(v, |(_, d)| *d))).collect();
    QualityPreset { label: STEAM_DECK, rows, choices: own_choices(STEAM_DECK) }
}

/// A preset as rows: its name, each mapped row's value, as `Setting::value` gives it
/// (a switch 1 or 0, a slider its part), and the choices of NVForever's own rows ([`OWN`]).
#[derive(Clone, Debug, PartialEq)]
pub struct QualityPreset {
    pub label: &'static str,
    pub rows: Vec<(&'static str, f32)>,
    pub choices: Vec<(&'static str, &'static str)>,
}

/// [`OWN`]'s rows for the preset named `label`.
pub fn own_choices(label: &str) -> Vec<(&'static str, &'static str)> {
    OWN.iter().filter(|(p, _, _)| *p == label).map(|(_, row, choice)| (*row, *choice)).collect()
}

/// The presets offered this run (those whose file was read), in [`PRESETS`]' order, and
/// the folder they came from.
#[derive(Resource, Clone, Debug, Default)]
pub struct QualityPresets {
    pub dir: PathBuf,
    pub presets: Vec<QualityPreset>,
}

/// Preset names, each with a text: a file's contents, or why it was not read.
pub type Named = Vec<(&'static str, String)>;

/// The preset files of `dir`: (name, text) for each read, (name, why) for each not.
pub fn read_files(dir: &Path) -> (Named, Named) {
    let mut found = Vec::new();
    let mut missing = Vec::new();
    for (label, file) in PRESETS {
        let Some(path) = fnv_install::child_ci(dir, file).filter(|p| p.is_file()) else {
            missing.push((label, format!("{file} not found")));
            continue;
        };
        match std::fs::read(&path) {
            Ok(bytes) => found.push((label, decode(&bytes))),
            Err(e) => missing.push((label, format!("{file} not read: {e}"))),
        }
    }
    (found, missing)
}

/// A preset file's text [design: #1966 review]. The install's files are plain 8-bit text,
/// keys and numbers ASCII [documented: the four files]; a file saved again by an editor may
/// carry a byte order mark, which would hide the first `[Display]` heading from the INI
/// reader. So: a UTF-8 mark is dropped; a UTF-16 mark (FF FE little end first, FE FF big
/// end first) decodes the rest as UTF-16; anything else is read as UTF-8, a byte that is
/// not (the code page's letters, only ever in comments or values) becoming U+FFFD, which no
/// key or number holds. A file in UTF-16 without its mark reads as no keys at all, and
/// [`build`] then says its preset sets no row.
pub fn decode(bytes: &[u8]) -> String {
    let utf16 = |rest: &[u8], le: bool| {
        let units: Vec<u16> = rest.as_chunks::<2>().0.iter().map(|&pair| if le { u16::from_le_bytes(pair) } else { u16::from_be_bytes(pair) }).collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        [0xFF, 0xFE, rest @ ..] => utf16(rest, true),
        [0xFE, 0xFF, rest @ ..] => utf16(rest, false),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// `[section] key` of `text` as a finite number.
fn number(text: &str, section: &str, key: &str) -> Option<f32> {
    fnv_install::ini_get(text, section, key)?.trim().parse::<f32>().ok().filter(|v| v.is_finite())
}

/// The Shadow filtering row's part for a preset's number ([`Map::ShadowFilter`]).
fn shadow_filter_part(v: f32) -> f32 {
    use bevy::light::ShadowFilteringMethod as M;
    let method = if v.round() == 0.0 { M::Hardware2x2 } else { M::Gaussian };
    let i = graphics::SHADOW_FILTERS.iter().position(|&(_, m)| m == method).unwrap_or(1);
    choice_part(i, graphics::SHADOW_FILTERS.len())
}

/// The presets of the files read (`files`: name and text, in [`PRESETS`]' order), and what
/// in them is not taken: a mapped key whose value is not a number, a scaled key no file
/// gives a number above 0, a key that is neither mapped nor known as unused. A key a file
/// lacks leaves its row out of that preset.
pub fn build(files: &[(&'static str, String)]) -> (Vec<QualityPreset>, Vec<String>) {
    let mut problems = Vec::new();
    // The largest number of each scaled key over the files.
    let most: Vec<Option<f32>> = MAPPED
        .iter()
        .map(|m| {
            (m.map == Map::Part).then(|| files.iter().filter_map(|(_, t)| number(t, m.section, m.key)).fold(f32::MIN, f32::max)).filter(|v| *v > 0.0)
        })
        .collect();
    for (m, top) in MAPPED.iter().zip(&most) {
        let given = files.iter().any(|(_, t)| fnv_install::ini_get(t, m.section, m.key).is_some());
        if m.map == Map::Part && top.is_none() && given {
            problems.push(format!("[{}] {} is above 0 in no preset file, so {} is not set by any", m.section, m.key, m.row));
        }
    }
    let presets = files
        .iter()
        .map(|(label, text)| {
            let mut rows = Vec::new();
            for (m, top) in MAPPED.iter().zip(&most) {
                let Some(raw) = fnv_install::ini_get(text, m.section, m.key) else { continue };
                let Some(v) = raw.trim().parse::<f32>().ok().filter(|v| v.is_finite()) else {
                    problems.push(format!("{label}: [{}] {}={} is not a number; {} is left out", m.section, m.key, raw.trim(), m.row));
                    continue;
                };
                let value = match m.map {
                    Map::Switch => f32::from(u8::from(v != 0.0)),
                    Map::ShadowFilter => shadow_filter_part(v),
                    Map::Part => match top {
                        Some(top) => (v / top).clamp(0.0, 1.0),
                        None => continue,
                    },
                };
                rows.push((m.row, value));
            }
            for (section, key) in keys(text) {
                let known = MAPPED.iter().any(|m| m.section.eq_ignore_ascii_case(&section) && m.key.eq_ignore_ascii_case(&key))
                    || UNUSED.iter().any(|(s, k)| s.eq_ignore_ascii_case(&section) && k.eq_ignore_ascii_case(&key));
                if !known {
                    problems.push(format!("{label}: [{section}] {key} is not a key the presets are known to set; not used"));
                }
            }
            if rows.is_empty() {
                problems.push(format!("{label}: none of the keys that set a row is in it (not an INI of the presets, or an encoding not read); it sets no row"));
            }
            QualityPreset { label, rows, choices: own_choices(label) }
        })
        .collect::<Vec<_>>();
    let mut presets = presets;
    if let Some(deck) = presets.iter().find(|p| p.label == "High").map(steam_deck_from) {
        presets.push(deck);
    }
    (presets, problems)
}

/// Every `[section] key` of an INI text, in order.
fn keys(text: &str) -> Vec<(String, String)> {
    let mut section = String::new();
    let mut out = Vec::new();
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with(';') || t.starts_with('#') {
            continue;
        }
        if let Some(s) = t.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            section = s.trim().to_string();
        } else if let Some((k, _)) = t.split_once('=') {
            out.push((section.clone(), k.trim().to_string()));
        }
    }
    out
}

/// The test aid's folder ([`PRESETS_ENV`]), when it is set.
pub fn aid_folder() -> Option<PathBuf> {
    std::env::var_os(PRESETS_ENV).filter(|d| !d.is_empty()).map(PathBuf::from)
}

/// The folder a benchmark's driver reads the presets from (`--benchmark-quality`): the test
/// aid's, else the game folder `root` (the install's root) [design: #5085].
pub fn preset_folder(root: &Path) -> PathBuf {
    aid_folder().unwrap_or_else(|| root.to_path_buf())
}
