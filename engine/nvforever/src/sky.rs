//! SkyPlugin, `update_sky`, `setup_sky`, `SAVE_HOOK`, and script/codemod weather glue.
//! Core `SkyState`, sky materials, sun/moon math, and `sky_ini` live in `nvf_render::sky` (#9331).

use fnv_extender::traits::*;
use crate::fly::FlyCam;
use crate::world::{game_to_bevy, WorldData};
use bevy::asset::RenderAssetUsages;
use bevy::camera::visibility::RenderLayers;
use bevy::light::{CascadeShadowConfig, CascadeShadowConfigBuilder, NotShadowCaster, NotShadowReceiver};
use bevy::math::Affine2;
use bevy::mesh::{Indices, PrimitiveTopology, VertexAttributeValues};
use bevy::pbr::{DistanceFog, FogFalloff};
use bevy::prelude::*;
use bevy::render::storage::ShaderBuffer;
use fnv_nif::scene::{mesh_data, scene_objects, Decoded};
use fnv_nif::NifFile;
use fnv_world::imagespace::adapter;
use fnv_world::sky::{smoothstep, sun_direction, ColorType, MOON_PHASES};
#[cfg(test)]
use fnv_world::{imagespace::Adapter, sky::{Climate, RegionWeather, Weather}};
use nvf_assets::{GameData, TextureCache};
#[cfg(test)]
use std::collections::HashMap;
use std::f32::consts::PI;

pub use nvf_render::sky::*;
#[cfg(test)]
use nvf_render::{atmo_luts::{ATMO_H0, ATMO_RE}, sky::test_support::*};

pub struct SkyPlugin;

impl Plugin for SkyPlugin {
    fn build(&self, app: &mut App) {
        bevy::asset::embedded_asset!(app, "sky.wesl");
        app.add_plugins(MaterialPlugin::<SkyMaterial>::default());
        app.add_systems(Update, sync_smooth_sun.after(update_sky));
    }
}

/// Write the live per-frame sun direction into [`SmoothSkySun`] in place (zero material
/// mutation or bind-group recreation, #897, #6175), holding still indoors and while photo
/// mode holds the view.
pub fn sync_smooth_sun(
    sky: Option<Res<SkyState>>,
    smooth: Option<Res<SmoothSkySun>>,
    buffers: Option<ResMut<Assets<ShaderBuffer>>>,
    photo: Option<Res<nvf_play::photo_mode::PhotoMode>>,
    mut last: Local<Option<[f32; 4]>>,
) {
    if photo.as_deref().is_some_and(|p| p.holds_view()) {
        return;
    }
    let (Some(sky), Some(smooth), Some(mut buffers)) = (sky, smooth, buffers) else {
        return;
    };
    if sky.interior.is_some() {
        return;
    }
    let next = smooth_sun_value(sky.sun_light_dir());
    if *last == Some(next) {
        return;
    }
    if let Some(mut buf) = buffers.get_mut(&smooth.0) {
        buf.clear();
        buf.extend_from_slice(&[next]);
        *last = Some(next);
    };
}

/// The sky's part of a save (nvf_play::save): the weather shown (the start takes it from
/// the save's header), whether a script holds it against the climate and the rolls' random
/// state. All of it is taken as the sky is made ([`SkyState::restore_saved`]), so loading
/// the part later does nothing: by then the sky has rolled from that state and a load
/// script may have released or changed the weather.
pub const SAVE_HOOK: nvf_play::save::SaveHook = nvf_play::save::SaveHook {
    key: "sky",
    save: |w| {
        let s = w.get_resource::<SkyState>()?;
        Some(serde_json::json!({"weather": s.weather.edid, "held": s.script.is_some_and(|sw| sw.hold), "rng": s.rng.to_string()}))
    },
    load: |_, _| {},
    remap: None,
};

/// Whether the camera is indoors, the one rule of the outdoor sun's consumers (the sun visibility,
/// the cloud shadows, the volumetric clouds, the light in the air; #5077): the streamer holds an
/// interior cell, or the sky has interior lighting. world.rs sets `Streamer::interior` for every
/// interior but [`SkyState::interior`] only for a cell that brings lighting of its own, so the sky's
/// alone calls a cell without its own lighting outdoors [verified against the code]. Either
/// resource absent counts as not saying indoors; a caller that needs the sky to call it outdoors
/// checks that the sky is there.
pub fn indoors(streamer: Option<&crate::world::Streamer>, sky: Option<&SkyState>) -> bool {
    let streamer_vanilla_interior = streamer.is_some_and(|s| {
        s.interior.is_some_and(|id| {
            !(nvf_play::codemods::host_api::phase3b::CODEMOD_INTERIOR_CELL_FORM_BASE
                ..nvf_play::codemods::host_api::phase3b::CODEMOD_INTERIOR_CELL_FORM_END)
                .contains(&id)
        })
    });
    streamer_vanilla_interior || sky.is_some_and(|s| s.interior.is_some())
}

/// Sample weather regions at cell entry or placement, using the camera point
/// [design: `SkyState::place_outdoors`, #2531]. Indoors (checked via [`indoors`] so
/// interior cells without XCLL/template lighting do not sample exterior regions with
/// interior coordinates [design, #5483]) keep the list [hypothesis].
pub fn weather_region(
    world: Res<WorldData>,
    cam: Query<&Transform, With<FlyCam>>,
    mut sky: ResMut<SkyState>,
    streamer: Option<Res<crate::world::Streamer>>,
    start_sky: Option<Res<crate::pilot::batch::StartSky>>,
) {
    // A reused worker has restored the destination sky while the old world is
    // still drawn under the cover. Sample its region when that world switches.
    if start_sky.is_some_and(|start| start.awaiting_destination()) {
        return;
    }
    let Ok(t) = cam.single() else { return };
    if indoors(streamer.as_deref(), Some(&sky)) {
        if !sky.placed {
            sky.place(None, true);
        }
        return;
    }
    let g = crate::world::bevy_to_game(t.translation);
    sky.place_outdoors(world.weather_regions, world.world, g.x, g.y);
}

/// The FormID of the worldspace's image space (WRLD INAM), or its parent's.
pub(crate) fn worldspace_image_space_id(world: &WorldData) -> Option<u32> {
    let inam = |id: u32| {
        let (pi, r) = fnv_world::fields::winner(world.lo, id)?;
        let f = fnv_world::fields::Fields::new(r, pi, world.schema).ok()?;
        fnv_world::fields::global(world.lo, pi, fnv_world::fields::formid_of(&f.get(b"INAM")?)?)
    };
    let ws = world.index.worldspaces.get(&world.world)?;
    inam(world.world).or_else(|| ws.parent.and_then(inam))
}

/// Sync live session `SetWeatherTraitNumeric` fog overrides (`15..=20`) from `Game::traits`
/// into [`SkyState::weather_fog_overrides`]. Keyed on `(game_instance_id, weather_fog_revision)`
/// so unchanged frames do zero work and game-instance switches or runtime drops clear stale
/// session overrides cleanly. Explicit console/CLI `sky.fog_override` precedence stays
/// intact in [`apply_cell_fog`] and [`SkyState::fog_power`].
pub fn sync_weather_fog(
    script: Option<Res<nvf_play::script::ScriptState>>,
    mut sky: ResMut<SkyState>,
    mut seen: Local<Option<Option<(u64, u64)>>>,
) {
    let game = script.as_deref().and_then(|s| s.rt.as_ref()).map(|rt| &rt.game);
    let token = game.map(|g| g.weather_fog_sync_token());
    if *seen == Some(token) {
        return;
    }
    *seen = Some(token);
    let next = game.map(|g| g.weather_fog_overrides()).unwrap_or_default();
    if sky.weather_fog_overrides != next {
        sky.weather_fog_overrides = next;
        sky.refresh();
    }
}

/// Sync live session `SetWeatherRGBColor`, `SetWeatherImageSpaceMod`, and
/// `SetWeatherTransitionTimeOverride` overrides from `Game` into
/// [`SkyState::weather_visual_overrides`]. Keyed on `(game_instance_id,
/// weather_visual_revision)` so unchanged frames do zero work and game-instance switches
/// or runtime drops clear stale session overrides cleanly.
pub fn sync_weather_visuals(
    world: Res<WorldData>,
    script: Option<Res<nvf_play::script::ScriptState>>,
    mut sky: ResMut<SkyState>,
    mut seen: Local<Option<Option<(u64, u64)>>>,
) {
    let game = script.as_deref().and_then(|s| s.rt.as_ref()).map(|rt| &rt.game);
    let token = game.map(|g| g.weather_visual_sync_token());
    if *seen == Some(token) {
        return;
    }
    *seen = Some(token);
    let next = match game {
        Some(g) => {
            let adapters = g
                .weather_adapter_overrides()
                .into_iter()
                .map(|(wid, slots)| {
                    let resolved = slots.map(|slot| {
                        slot.map(|id| (id != 0).then(|| adapter(world.lo, world.schema, id)).flatten())
                    });
                    (wid, resolved)
                })
                .collect();
            WeatherVisualOverrides {
                colors: g.weather_color_overrides(),
                cloud_colors: g.weather_cloud_color_overrides(),
                adapters,
                transition_seconds: g.weather_transition_override().map(|s| s as f32).filter(|s| s.is_finite()),
            }
        }
        None => WeatherVisualOverrides::default(),
    };
    if sky.weather_visual_overrides != next {
        sky.weather_visual_overrides = next;
        sky.refresh();
    }
}

/// A global variable's value by Editor ID (e.g. `GameDaysPassed`).
pub fn find_global(world: &WorldData, edid: &str) -> Option<f32> {
    world.lo.records.iter().enumerate().find_map(|(pi, recs)| {
        recs.iter().filter(|r| &r.header.sig == b"GLOB").find_map(|r| {
            let f = fnv_world::fields::Fields::new(r, pi, world.schema).ok()?;
            f.string(b"EDID")?.eq_ignore_ascii_case(edid).then(|| f.get(b"FLTV")?.as_f64().map(|v| v as f32)).flatten()
        })
    })
}

/// Geometry of one shape of a sky mesh, in game space (z up).
struct SkyShape {
    /// The SkyShaderProperty's texture (file_name), if any.
    texture: Option<String>,
    /// The SkyShaderProperty's shader flags set Alpha_Texture (bit 8).
    alpha_texture: bool,
    positions: Vec<[f32; 3]>,
    colors: Vec<[f32; 4]>,
    uv: Vec<[f32; 2]>,
    indices: Vec<u32>,
}

/// The triangle shapes of a sky NIF in file order (their transforms are the identity in
/// the game's sky meshes [observed]).
fn sky_shapes(data: &GameData, path: &str) -> Vec<SkyShape> {
    let Some(bytes) = data.read(path) else {
        warn!("{path}: not found; using the fallback sky");
        return Vec::new();
    };
    // A panic reading a broken file counts as a file with no shapes (the fallback sky).
    let read = nvf_assets::guard::guarded(|| Ok(read_sky_shapes(data, &bytes)));
    read.unwrap_or_else(|e| {
        warn!("{path}: not read ({e}); using the fallback sky");
        Vec::new()
    })
}

fn read_sky_shapes(data: &GameData, bytes: &[u8]) -> Vec<SkyShape> {
    let Ok(file) = NifFile::parse(bytes, Some(&data.schema)) else { return Vec::new() };
    let dec = Decoded::new(&file, bytes, &data.schema);
    scene_objects(&file, &dec)
        .iter()
        .filter(|o| !o.is_node)
        .filter_map(|o| {
            let shape = dec.blocks[o.block].as_ref().ok()?;
            let md = mesh_data(dec.get(shape.block_ref("data")?)?);
            let n = md.positions.len();
            if n == 0 || md.triangles.is_empty() {
                return None;
            }
            let colors = if md.colors.len() == n { md.colors } else { vec![[1.0; 4]; n] };
            let uv = md.uv_sets.into_iter().next().filter(|u| u.len() == n).unwrap_or_else(|| vec![[0.0; 2]; n]);
            let indices = md.triangles.iter().filter(|t| t.iter().all(|&i| (i as usize) < n)).flatten().copied().collect();
            let props: Vec<_> = shape.refs("properties").unwrap_or_default().iter().filter_map(|&r| dec.get(r)).collect();
            let texture = props.iter().find_map(|p| p.text("file_name").filter(|t| !t.is_empty()).map(str::to_string));
            let alpha_texture = props.iter().filter_map(|p| p.int("shader_flags")).any(|f| f & ALPHA_TEXTURE != 0);
            Some(SkyShape { texture, alpha_texture, positions: md.positions, colors, uv, indices })
        })
        .collect()
}

fn sky_mesh(s: &SkyShape, colors: Vec<[f32; 4]>) -> Mesh {
    let mut m = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default());
    m.insert_attribute(Mesh::ATTRIBUTE_POSITION, s.positions.clone());
    m.insert_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0.0f32, 0.0, 1.0]; s.positions.len()]);
    m.insert_attribute(Mesh::ATTRIBUTE_UV_0, s.uv.clone());
    m.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
    m.insert_indices(Indices::U32(s.indices.clone()));
    m
}

/// A sky mesh for a blended or additive part, its bounds centred on its own origin.
/// Bevy sorts transparent meshes by the view depth of their bounding box's centre plus
/// the depth bias [documented: vendored bevy_pbr material.rs, `aabb_center`]. The sky
/// parts sit on the camera, but `clouds.nif`'s shapes have centres of their own, and at
/// the sky's scale (525 times for the clouds) those lie tens of thousands of units apart
/// in view depth: the camera's pitch, not the cloud layers' bias steps of 1, ordered the
/// blended layers, and a slight look up or down swapped them (the cloud flicker, #5340).
/// Bounds even about the origin put every such part at the camera's own depth, so only
/// [`SKY_SORT_BIAS`]'s steps order them. The box encloses the shape, so culling still
/// holds it (the vertices are not compressed, the only other use of these bounds).
fn sorted_sky_mesh(s: &SkyShape, colors: Vec<[f32; 4]>) -> Mesh {
    let mut m = sky_mesh(s, colors);
    let half = s.positions.iter().fold(bevy::math::Vec3A::ZERO, |h, p| h.max(bevy::math::Vec3A::from_array(*p).abs()));
    m.final_aabb = Some(bevy::shape::Aabb3d { min: -half, max: half });
    m
}

/// Fallback dome: a sphere (game space, z up) with weights from height, in the sky
/// mesh's channels (red horizon, green sky-lower, blue sky-upper): sky-lower to sky-upper
/// over the lower half of the upper hemisphere, sky-lower to the horizon colour just below
/// the horizon.
fn fallback_dome() -> SkyShape {
    let mut sphere = Sphere::new(NIF_SKY_RADIUS).mesh().uv(48, 24);
    let pos: Vec<[f32; 3]> = match sphere.attribute(Mesh::ATTRIBUTE_POSITION) {
        Some(VertexAttributeValues::Float32x3(p)) => p.iter().map(|v| [v[0], -v[2], v[1]]).collect(),
        _ => Vec::new(),
    };
    let colors = pos
        .iter()
        .map(|p| {
            let y = p[2] / NIF_SKY_RADIUS;
            if y >= 0.0 {
                let t = (y / 0.5).clamp(0.0, 1.0).sqrt();
                [0.0, 1.0 - t, t, 1.0]
            } else {
                // Sky-lower turns to the horizon colour over the first fifth below the horizon.
                let t = (-y / 0.2).clamp(0.0, 1.0);
                [t, 1.0 - t, 0.0, 1.0]
            }
        })
        .collect();
    let n = pos.len();
    let indices = match sphere.indices_mut() {
        Some(Indices::U32(i)) => i.clone(),
        Some(Indices::U16(i)) => i.iter().map(|&x| x as u32).collect(),
        None => Vec::new(),
    };
    SkyShape { texture: None, alpha_texture: false, positions: pos, colors, uv: vec![[0.0; 2]; n], indices }
}

/// Transform of a sky mesh around the camera: game space to Bevy, scaled to the dome.
fn sky_transform(at: Vec3) -> Transform {
    Transform { translation: at, rotation: game_to_bevy().rotation, scale: Vec3::splat(DOME_RADIUS / NIF_SKY_RADIUS) }
}

#[allow(clippy::too_many_arguments)]
pub fn setup_sky(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<SkyMaterial>>,
    mut images: ResMut<Assets<Image>>,
    mut buffers: ResMut<Assets<ShaderBuffer>>,
    mut textures: ResMut<TextureCache>,
    data: Res<GameData>,
    sky: Res<SkyState>,
    map: Option<Res<bevy::light::DirectionalLightShadowMap>>,
    existing_smooth: Option<Res<SmoothSkySun>>,
) {
    let smooth_sun = match existing_smooth {
        Some(existing) => existing.0.clone(),
        None => {
            let handle = buffers.add(ShaderBuffer::new(
                vec![smooth_sun_value(sky.sun_light_dir())],
                RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
            ));
            commands.insert_resource(SmoothSkySun(handle.clone()));
            handle
        }
    };
    let sun_tex = sky.climate.sun_texture.as_deref().and_then(|t| textures.get(t, true, &data, &mut images, None));
    let glare_tex = sky.climate.sun_glare_texture.as_deref().and_then(|t| textures.get(t, true, &data, &mut images, None));
    let atmosphere = sky_shapes(&data, "meshes\\sky\\atmosphere.nif").into_iter().next().unwrap_or_else(fallback_dome);
    let weights = atmosphere.colors.clone();
    // Per vertex: the weights of the horizon, sky-lower and sky-upper colours (red,
    // green, blue).
    let dome: Vec<[f32; 3]> = weights.iter().map(|w| [w[0], w[1], w[2]]).collect();
    // The same weights by height, for the reflection cube's sky (reflection_sky.rs).
    commands.insert_resource(crate::reflection_sky::DomeProfile::from_vertices(&atmosphere.positions, &atmosphere.colors));
    commands.spawn((
        Name::new("Sky"),
        SkyDome(dome),
        Mesh3d(meshes.add(sky_mesh(&atmosphere, weights))),
        // Opaque, so it is drawn before every transparent part of the world.
        MeshMaterial3d(materials.add({
            let mut m = sky_material(StandardMaterial::default(), 2.0);
            m.extension.sun_texture = sun_tex;
            m.extension.glare_texture = glare_tex.clone();
            m.extension.smooth_sun = smooth_sun.clone();
            m
        })),
        sky_transform(Vec3::ZERO),
        NotShadowCaster,
        NotShadowReceiver,
    ));
    for (layer, shape) in sky_shapes(&data, "meshes\\sky\\clouds.nif").iter().take(4).enumerate() {
        // Vertex alpha fades the layer out; the colour comes from the weather.
        let colors: Vec<[f32; 4]> = shape.colors.iter().map(|c| [1.0, 1.0, 1.0, c[3]]).collect();
        let mesh = meshes.add(sorted_sky_mesh(shape, colors));
        for set in 0..2 {
            commands.spawn((
                Name::new(format!("Cloud layer {layer}.{set}")),
                CloudLayer { layer, set, shows: None },
                Mesh3d(mesh.clone()),
                MeshMaterial3d(materials.add({
                    let mut m = sky_material(
                        StandardMaterial { alpha_mode: AlphaMode::Blend, depth_bias: SKY_SORT_BIAS + (2 * layer + set) as f32, ..default() },
                        1.0,
                    );
                    m.extension.glare_texture = glare_tex.clone();
                    m.extension.smooth_sun = smooth_sun.clone();
                    m
                })),
                // Inside the atmosphere dome, which writes depth ([`CLOUD_INSET`]).
                sky_transform(Vec3::ZERO).with_scale(Vec3::splat(DOME_RADIUS / NIF_SKY_RADIUS * CLOUD_INSET)),
                Visibility::Hidden,
                NotShadowCaster,
                NotShadowReceiver,
            ));
        }
    }
    // Stars: inside the atmosphere dome, drawn before the moon, sun and clouds.
    if let Some(model) = sky.climate.model.as_deref() {
        let shapes = sky_shapes(&data, &format!("meshes\\{model}"));
        // The star sphere is about 16 units in radius [observed: Sky\Stars.nif].
        let radius = shapes
            .iter()
            .flat_map(|s| s.positions.iter())
            .map(|p| Vec3::from_array(*p).length())
            .fold(0.0f32, f32::max)
            .max(1.0);
        for shape in &shapes {
            let tex = shape.texture.as_deref().and_then(|t| textures.get(t, true, &data, &mut images, None));
            commands.spawn((
                Name::new("Stars"),
                Stars,
                Mesh3d(meshes.add(sorted_sky_mesh(shape, vec![[1.0; 4]; shape.positions.len()]))),
                MeshMaterial3d(materials.add({
                    let mut m = sky_material(StandardMaterial {
                        base_color: Color::LinearRgba(LinearRgba::new(0.0, 0.0, 0.0, 1.0)),
                        base_color_texture: tex,
                        alpha_mode: AlphaMode::Add,
                        depth_bias: SKY_SORT_BIAS - 30.0,
                        ..default()
                    }, 0.0);
                    // Additive (NiAlphaProperty ONE/ONE): the texture's alpha weighs the
                    // colour only where the shader flags set Alpha_Texture (sky.wesl).
                    m.extension.light.params.y = if shape.alpha_texture { 1.0 } else { 0.0 };
                    m.extension.smooth_sun = smooth_sun.clone();
                    m
                })),
                Transform { rotation: game_to_bevy().rotation, scale: Vec3::splat(0.9 * SKY_INNER / radius), ..default() },
                NotShadowCaster,
                NotShadowReceiver,
            ));
        }
    }
    if sky.climate.has_moon() {
        // A script's texture for a phase in place of the phase's own (SetMoonTexture).
        let phases = MOON_PHASES
            .iter()
            .zip(&sky.moon_textures)
            .map(|(p, set)| match set {
                Some(t) => textures.get(t, true, &data, &mut images, None),
                None => textures.get(&format!("sky\\masser_{p}.dds"), true, &data, &mut images, None),
            })
            .collect();
        commands.spawn((
            Name::new("Moon disc"),
            MoonDisc { phases, shown: None },
            Mesh3d(meshes.add(Mesh::from(Rectangle::new(MOON_SIZE, MOON_SIZE)))),
            MeshMaterial3d(materials.add({
                let mut m = moon_material();
                m.extension.smooth_sun = smooth_sun.clone();
                m
            })),
            Transform::from_scale(Vec3::ZERO),
            NotShadowCaster,
            NotShadowReceiver,
        ));
    }
    // Spawned indoors with the No sun shadows indoors row on (a load into an interior), the
    // sun starts without maps or cascades rather than waiting for graphics.rs
    // `sun_shadow_quality` to take them off (#5246).
    let casts = sky.shadows && !interior_sun_unshadowed(&sky);
    let mut sun = commands.spawn((
        Name::new("Sun"),
        Sun,
        DirectionalLight {
            illuminance: PI * light_unit(),
            shadow_maps_enabled: casts,
            shadow_depth_bias: SUN_DEPTH_BIAS,
            ..default()
        },
        Transform::IDENTITY,
        // A light's shadow casters are the entities on its layers; it lights the views
        // whose layers meet its own, so the main and the reflection camera as before.
        RenderLayers::from_layers(&[0, SHADOW_LAYER, BODY_LAYER]),
        // On the current seamless doors place's slot (place_layers.rs).
        crate::place_layers::SlotAware,
    ));
    if casts {
        sun.insert(shadow_cascades(sky.shadow_distance, sky.shadow_reach, sky.shadow_layout, map_side(map.as_deref())));
    }
}

/// Depth bias for the sun's directional light, game units (#6216; the first-person arms shade has
/// its own finer `player_body::ARMS_SHADE_DEPTH_BIAS`):
/// Bevy's metre-scale default (`0.02` m) scaled by [`crate::flashlight::UNITS_PER_METRE`]
/// (`70.0` units/m = `1.4` game units), matching `flashlight.rs` (`SPOT_DEPTH_BIAS`) [design].
/// The normal bias (`1.8`) already scales by `cascade.texel_size` in Bevy's shader.
pub const SUN_DEPTH_BIAS: f32 = DirectionalLight::DEFAULT_SHADOW_DEPTH_BIAS * crate::flashlight::UNITS_PER_METRE;

/// How far toward the sun each of the sun's shadow cascades reaches before its casters
/// are squashed onto its near plane, past the nearest of the view's slice (game units).
/// Bevy puts a cascade's near plane at the slice's corner nearest the sun, which with the
/// sun behind the camera lies just in front of the eye: the player's unseen body and a
/// wall behind it would both land on that plane, and the arms' shadows from beyond the
/// body (nif_material.wesl `shadow_past_body`) could not tell them apart. Pushed back by
/// this much the body keeps its true depth [engineering choice: well past the body's
/// reach behind the eye, about 100 units].
pub const SUN_REACH_BACK: f32 = 256.0;

/// Move the near plane of a directional light's cascade `extra` units further toward the
/// light, keeping its far plane: the depth range (reverse Z, near 1, far 0) is stretched
/// over the longer box. Its projection and view-projection change alike.
pub fn reach_toward_light(cascade: &mut bevy::light::cascade::Cascade, extra: f32) {
    // Bevy's projection maps the light-space depth z (0 at the near plane, -range at the
    // far) to r z + 1 with r = 1 / range; wanted is r' (z - extra) + 1 with
    // r' = 1 / (range + extra), so NDC depth d becomes s d + 1 - s - r' extra, s = r' / r.
    let r = cascade.clip_from_cascade.z_axis.z;
    if r <= 0.0 || extra <= 0.0 {
        return;
    }
    let r_new = 1.0 / (1.0 / r + extra);
    let s = r_new / r;
    let remap = Mat4::from_cols(Vec4::X, Vec4::Y, Vec4::new(0.0, 0.0, s, 0.0), Vec4::new(0.0, 0.0, 1.0 - s - r_new * extra, 1.0));
    cascade.clip_from_cascade = remap * cascade.clip_from_cascade;
    cascade.clip_from_world = remap * cascade.clip_from_world;
}

/// Stretch the sun's shadow cascades [`SUN_REACH_BACK`] toward the sun (PostUpdate, after
/// Bevy builds them each frame and before their frusta and shadow views are made; after
/// they are anchored and before the held ones are given back: shadow_anchor.rs
/// `cascade_edits` says why).
pub fn reach_toward_sun(mut suns: Query<&mut bevy::light::Cascades, With<Sun>>) {
    for mut cascades in &mut suns {
        for view in cascades.cascades.values_mut() {
            for cascade in view.iter_mut() {
                reach_toward_light(cascade, SUN_REACH_BACK);
            }
        }
    }
}

/// Project a caster's local AABB onto the sun's light-space `(lx, ly)` axes, returning its
/// projected 2D centre and base half-extents (before adding any cascade-specific filter margin).
#[inline]
fn project_caster_bounds(
    aabb: &bevy::camera::primitives::Aabb,
    at: &GlobalTransform,
    lx: Vec3,
    ly: Vec3,
) -> (Vec2, Vec2) {
    let place = at.affine();
    let world_c = Vec3::from(place.transform_point3a(aabb.center));
    let centre = Vec2::new(lx.dot(world_c), ly.dot(world_c));
    let c0 = Vec3::from(place.matrix3.x_axis);
    let c1 = Vec3::from(place.matrix3.y_axis);
    let c2 = Vec3::from(place.matrix3.z_axis);
    let half = Vec3::from(aabb.half_extents);
    let base_reach = Vec2::new(
        Vec3::new(lx.dot(c0), lx.dot(c1), lx.dot(c2)).abs().dot(half),
        Vec3::new(ly.dot(c0), ly.dot(c1), ly.dot(c2)).abs().dot(half),
    );
    (centre, base_reach)
}

/// Precompute each active sun cascade's 2D light-space frustum-slice convex hull before
/// `SimulationLightSystems::CheckLightVisibility` so `check_dir_light_mesh_visibility`
/// rejects out-of-slice casters *before* marking them `ViewVisibility::VISIBLE` (preventing
/// ~5,500 trimmed meshes from flip-flopping visibility between drawn and held cascade
/// frames and churning GPU mesh instance buffers) [design].
#[allow(clippy::type_complexity)]
pub fn prepare_sun_slice_hulls(
    suns: Query<(Entity, &bevy::light::Cascades, &CascadeShadowConfig, &GlobalTransform), With<Sun>>,
    views: Query<(&GlobalTransform, &Projection)>,
    share: Option<Res<crate::shadow_rate::MirrorShadowShare>>,
    hold: Option<Res<bevy::pbr::HoldDirectionalShadowMaps>>,
    skip: Option<Res<bevy::light::NvfSkipDirLightShadowView>>,
    slice_hulls: Option<ResMut<bevy::light::NvfDirLightSliceHulls>>,
) {
    let Some(mut slice_hulls) = slice_hulls else { return };
    slice_hulls.entries.clear();
    let shared_mirror = share.as_ref().and_then(|s| s.0).map(|(_, mirror)| mirror);
    let held_mask = skip.as_ref().map_or(0, |s| s.held_mask) | hold.as_ref().map_or(0, |h| h.0);
    for (light_entity, cascades, config, light) in &suns {
        let light_from_world = Mat3::from_quat(light.rotation()).transpose();
        let lx = bevy::math::Vec3A::from(light_from_world.row(0));
        let ly = bevy::math::Vec3A::from(light_from_world.row(1));
        let lx3 = light_from_world.row(0);
        let ly3 = light_from_world.row(1);
        let near_bounds = std::iter::once(config.minimum_distance).chain(config.bounds.iter().map(|b| b * (1.0 - config.overlap_proportion)));
        let bounds: Vec<(f32, f32)> = near_bounds.zip(config.bounds.iter().copied()).collect();
        for (view, cs) in &cascades.cascades {
            if shared_mirror == Some(*view) || skip.as_ref().is_some_and(|s| s.skips(*view)) {
                continue;
            }
            let Ok((at, projection)) = views.get(*view) else { continue };
            let world_from_view = at.affine();
            let mut per_cascade = Vec::with_capacity(cs.len());
            for (cascade_idx, (c, &(near, far))) in cs.iter().zip(&bounds).enumerate() {
                if cascade_idx < 32 && (held_mask & (1u32 << cascade_idx)) != 0 {
                    per_cascade.push(None);
                    continue;
                }
                let outline = hull(projection.get_frustum_corners(-near, -far).map(|p| {
                    let wp = Vec3::from(world_from_view.transform_point3a(p));
                    Vec2::new(lx3.dot(wp), ly3.dot(wp))
                }));
                let edges = outline_edges(&outline);
                per_cascade.push(Some(bevy::light::NvfDirLightSliceHull {
                    lx,
                    ly,
                    margin: SLICE_MARGIN_TEXELS * c.texel_size,
                    edges,
                }));
            }
            slice_hulls.entries.push((light_entity, *view, per_cascade));
        }
    }
}

/// Drop the sun's casters that cannot shade anything a cascade covers. Seen from the sun,
/// a caster shades a receiver only if it covers it, and a cascade's receivers all lie in
/// the slice of the camera's view it was fitted to; Bevy draws everything in the square
/// around that slice's outline (`bevy_light` `calculate_cascade`), so the square's corners
/// hold casters for nothing. Kept: whatever comes within [`SLICE_MARGIN_TEXELS`] of the
/// outline, for the shadow filter's reach.
#[allow(clippy::type_complexity)]
pub fn sun_casters_over_slice(
    mut suns: Query<(Entity, &mut bevy::camera::visibility::CascadesVisibleEntities, &bevy::light::Cascades, &CascadeShadowConfig, &GlobalTransform), With<Sun>>,
    views: Query<(&GlobalTransform, &Projection)>,
    casters: Query<(&bevy::camera::primitives::Aabb, &GlobalTransform, Has<crate::grass::GrassChunk>)>,
    share: Option<Res<crate::shadow_rate::MirrorShadowShare>>,
    hold: Option<Res<bevy::pbr::HoldDirectionalShadowMaps>>,
    slice_hulls: Option<Res<bevy::light::NvfDirLightSliceHulls>>,
    mut projected_cache: Local<bevy::ecs::entity::EntityHashMap<Option<(Vec2, Vec2, bool)>>>,
) {
    let shared_mirror = share.as_ref().and_then(|s| s.0).map(|(_, mirror)| mirror);
    let held_mask = hold.as_ref().map_or(0, |h| h.0);
    let slice_hulls = slice_hulls.as_deref();
    for (light_entity, mut visible, cascades, config, light) in &mut suns {
        let light_from_world = Mat3::from_quat(light.rotation()).transpose();
        let lx = light_from_world.row(0);
        let ly = light_from_world.row(1);
        let near_bounds = std::iter::once(config.minimum_distance).chain(config.bounds.iter().map(|b| b * (1.0 - config.overlap_proportion)));
        let bounds: Vec<(f32, f32)> = near_bounds.zip(config.bounds.iter().copied()).collect();
        // Count active (non-shared, non-held, not already inline-culled) cascades so a
        // zero/single-cascade frame avoids hash table insertion overhead while multi-cascade
        // fallback frames reuse each caster's projected bounds across cascades [design].
        let active_cascades: usize = visible
            .entities
            .iter()
            .filter(|(view, _)| shared_mirror != Some(**view) && views.contains(**view))
            .filter_map(|(view, lists)| cascades.cascades.get(view).map(|cs| (view, lists, cs)))
            .map(|(view, lists, cs)| {
                let pre_culled = slice_hulls.and_then(|h| {
                    h.entries.iter().find(|(l, v, _)| *l == light_entity && *v == *view).map(|(_, _, list)| list.as_slice())
                });
                lists
                    .iter()
                    .zip(cs)
                    .zip(&bounds)
                    .enumerate()
                    .filter(|(idx, _)| {
                        !(*idx < 32 && (held_mask & (1u32 << *idx)) != 0)
                            && !pre_culled.and_then(|p| p.get(*idx)).is_some_and(Option::is_some)
                    })
                    .count()
            })
            .sum();
        let has_pre_culled_far = visible.entities.iter().any(|(view, lists)| {
            shared_mirror != Some(*view)
                && slice_hulls
                    .and_then(|h| h.entries.iter().find(|(l, v, _)| *l == light_entity && *v == *view))
                    .is_some_and(|(_, _, pre)| {
                        lists.iter().enumerate().skip(1).any(|(idx, list)| {
                            !list.entities.is_empty()
                                && !(idx < 32 && (held_mask & (1u32 << idx)) != 0)
                                && pre.get(idx).is_some_and(Option::is_some)
                        })
                    })
        });
        if active_cascades == 0 && !has_pre_culled_far {
            continue;
        }
        let use_cache = active_cascades > 1;
        if use_cache {
            projected_cache.clear();
        }
        for (view, lists) in visible.entities.iter_mut() {
            // `shadow_rate::share_mirror_casters` runs right after this system and replaces
            // the shared mirror's caster lists with the main camera's lists [design].
            if shared_mirror == Some(*view) {
                continue;
            }
            let pre_culled = slice_hulls.and_then(|h| {
                h.entries.iter().find(|(l, v, _)| *l == light_entity && *v == *view).map(|(_, _, list)| list.as_slice())
            });
            let (Ok((at, projection)), Some(cs)) = (views.get(*view), cascades.cascades.get(view)) else { continue };
            let world_from_view = at.affine();
            for (cascade_idx, ((list, c), (near, far))) in lists.iter_mut().zip(cs).zip(&bounds).enumerate() {
                // Held cascades are not redrawn this frame (`HoldDirectionalShadowMaps`) [design].
                if cascade_idx < 32 && (held_mask & (1u32 << cascade_idx)) != 0 {
                    continue;
                }
                // Already slice-culled inline during `check_dir_light_mesh_visibility` [design].
                // Still strip grass chunks from Cascade 1+ so foreground grass only casts in Cascade 0.
                if pre_culled.and_then(|p| p.get(cascade_idx)).is_some_and(Option::is_some) {
                    if cascade_idx > 0 {
                        list.entities.retain(|e| !casters.get(*e).is_ok_and(|(_, _, is_grass)| is_grass));
                    }
                    continue;
                }
                let outline = hull(projection.get_frustum_corners(-near, -far).map(|p| {
                    let wp = Vec3::from(world_from_view.transform_point3a(p));
                    Vec2::new(lx.dot(wp), ly.dot(wp))
                }));
                let edges = outline_edges(&outline);
                let margin = SLICE_MARGIN_TEXELS * c.texel_size;
                if use_cache {
                    list.entities.retain(|e| {
                        let projected = *projected_cache.entry(*e).or_insert_with(|| {
                            casters.get(*e).ok().map(|(aabb, at, is_grass)| {
                                let (centre, base_reach) = project_caster_bounds(aabb, at, lx, ly);
                                (centre, base_reach, is_grass)
                            })
                        });
                        let Some((centre, base_reach, is_grass)) = projected else { return true };
                        // Grass casts shadows only into near-field Cascade 0 (bounded shadow cost,
                        // crisp foreground tuft grounding under Physical lighting) [design, #6075].
                        if is_grass && cascade_idx > 0 {
                            return false;
                        }
                        overlaps_edges(&edges, centre, base_reach + Vec2::splat(margin))
                    });
                } else {
                    list.entities.retain(|e| {
                        let Ok((aabb, at, is_grass)) = casters.get(*e) else { return true };
                        // Grass casts shadows only into near-field Cascade 0 (bounded shadow cost,
                        // crisp foreground tuft grounding under Physical lighting) [design, #6075].
                        if is_grass && cascade_idx > 0 {
                            return false;
                        }
                        let (centre, base_reach) = project_caster_bounds(aabb, at, lx, ly);
                        overlaps_edges(&edges, centre, base_reach + Vec2::splat(margin))
                    });
                }
            }
        }
    }
}

/// How far past a slice's outline a caster still counts, in the cascade's shadow-map
/// texels [engineering choice: wider than the shadow filter's reach, a few texels].
const SLICE_MARGIN_TEXELS: f32 = 8.0;

/// Precomputed outward unit normal, its absolute value, and support offset `n · a` for
/// each edge of a convex hull so per-caster overlap tests avoid `sqrt` and division [design].
fn outline_edges(outline: &[Vec2]) -> Vec<(Vec2, Vec2, f32)> {
    (0..outline.len())
        .map(|i| {
            let (a, b) = (outline[i], outline[(i + 1) % outline.len()]);
            let n = (-(b - a).perp()).normalize_or_zero();
            (n, n.abs(), n.dot(a))
        })
        .collect()
}

fn overlaps_edges(edges: &[(Vec2, Vec2, f32)], centre: Vec2, reach: Vec2) -> bool {
    edges.iter().all(|&(n, n_abs, limit)| n.dot(centre) - n_abs.dot(reach) <= limit)
}

#[cfg(test)]
#[path = "sky_slice_culling_tests.rs"]
mod sky_slice_culling_tests;

/// The convex hull of `points`, counter-clockwise (monotone chain).
fn hull<const N: usize>(mut points: [Vec2; N]) -> Vec<Vec2> {
    points.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    let mut out: Vec<Vec2> = Vec::with_capacity(2 * N);
    for pass in 0..2 {
        let start = out.len();
        for i in 0..N {
            let p = if pass == 0 { points[i] } else { points[N - 1 - i] };
            while out.len() >= start + 2 && (out[out.len() - 1] - out[out.len() - 2]).perp_dot(p - out[out.len() - 2]) <= 0.0 {
                out.pop();
            }
            out.push(p);
        }
        out.pop();
    }
    out
}

/// Whether the rectangle `centre` ± `reach` overlaps the convex polygon `outline`
/// (counter-clockwise): separated only along one of the outline's edges (the rectangle's
/// own axes are the cascade's square, which Bevy has tested already).
#[cfg_attr(not(test), allow(dead_code))]
fn overlaps(outline: &[Vec2], centre: Vec2, reach: Vec2) -> bool {
    overlaps_edges(&outline_edges(outline), centre, reach)
}

/// Whether the sun casts shadows with its shadows switched `on` and a shadow distance of
/// `distance`: a distance of 0 (the Shadow distance row's 0%, the menu overhaul) casts none.
/// The one test for both [`set_shadows`] and graphics.rs `SunShadowKey::wanted`.
pub(crate) fn casts_sun_shadows(on: bool, distance: f32) -> bool {
    on && distance > 0.0
}

/// The settings page's No sun shadows indoors row (#5246; [`SkyState::no_interior_sun_shadows`]).
pub const NO_INTERIOR_SUN_SHADOWS_KEY: &str = "no-interior-sun-shadows";

/// Whether the sun (here the cell's directional light) casts no shadow maps because this is
/// an interior with lighting of its own and the No sun shadows indoors row is on (#5246).
/// With the row off (the default) the sun casts the day's shadows indoors, as before. The
/// one test for [`set_shadows`], the sun spawned in [`setup_sky`] and graphics.rs
/// `shadow_key_of`.
pub(crate) fn interior_sun_unshadowed(sky: &SkyState) -> bool {
    sky.no_interior_sun_shadows && sky.interior.is_some()
}

/// The sun's shadow cascades, in game units ([`shadow_cascade_layout`]), for shadow maps
/// `map` texels on a side.
pub(crate) fn shadow_cascades(distance: f32, reach: f32, layout: CascadeLayout, map: usize) -> CascadeShadowConfig {
    let (bounds, overlap_proportion) = shadow_cascade_layout(distance, reach, layout, map);
    CascadeShadowConfig { bounds, overlap_proportion, minimum_distance: SHADOW_MINIMUM_DISTANCE }
}

/// The side of the sun's shadow maps (texels): the resource's, or Bevy's default without
/// it (2048, graphics.rs `SHADOW_MAP` too).
/// Where the sun's cascades start (game units from the camera) and how far each overlaps
/// the one before it (a share of its far bound), as Bevy's builder was given them here
/// before; Quality with the larger maps blends over [`WIDE_SHADOW_OVERLAP`].
const SHADOW_MINIMUM_DISTANCE: f32 = 5.0;
const SHADOW_OVERLAP: f32 = 0.2;
/// The first cascade's far bound is no nearer than this (game units) at short shadow
/// distances, unless half the last bound is nearer still ([`shadow_cascade_layout`]).
const FIRST_CASCADE_FLOOR: f32 = 200.0;
/// The least step between two neighbouring far bounds, as a share of the room between the
/// first bound and the last ([`shadow_cascade_layout`]) [engineering choice: small enough
/// to leave every layout's shares alone at the usual distances; with at most 4
/// cascades the steps take at most 15 % of the room].
const MIN_CASCADE_STEP: f32 = 0.05;
/// The far bounds of all cascades but the last, as shares of the shadow distance
/// [engineering choice: the contributor's proposal in #2843, for the maintainer to decide.
/// The shadows were sharp only in a small radius around the player and coarse beyond,
/// worst on Performance, where everything past the first bound's 667 units lay on the last
/// cascade]. [observed 2026-11-16, the view and settings of [`CascadeLayout`]]
///
/// Performance's 3 cascades: at 8,000 units 1,500 and 4,500. With 2048² maps 3.09-3.11 ms
/// a frame against 3.05-3.10 for the 2 cascades of before (667, 12,000), and a telegraph
/// pole's crossarm past 667 units cast a clean shadow instead of a shapeless blob.
const SHADOW_SHARES_PERFORMANCE: [f32; 2] = [0.1875, 0.5625];
/// Quality's 4 cascades with maps smaller than [`WIDE_SHADOW_MAP`] (2048²): at 8,000 units
/// 700, 2,000, 5,000, 3.22 ms against 3.15-3.16 for the 3 of before. A farther first bound
/// costs sharpness at the player's feet with these maps (a wire's shadow crisp at 0.77
/// units a texel, soft at 1.15, blurred at 1.72), so their first bound stays near.
const SHADOW_SHARES_QUALITY: [f32; 3] = [0.0875, 0.25, 0.625];
/// Quality's 4 cascades with maps of [`WIDE_SHADOW_MAP`] or more (4096²): 0.1875, 0.4375
/// and 0.875 of the distance, the second and third capped at [`SHADOW_CAPS_QUALITY_WIDE`]
/// of the last bound, blended over [`WIDE_SHADOW_OVERLAP`]. With Longer shadows (reach
/// 1.5) at 8,000 units: 1,500, 3,500, 7,000, 12,000, the layout measured and pictured on
/// 2026-11-16: 3.43-3.48 ms against 3.38 for the 3 of before with these maps; the near
/// shadow stays crisp (0.86 units a texel) with the seams farther out.
const SHADOW_SHARES_QUALITY_WIDE: [f32; 3] = [0.1875, 0.4375, 0.875];
/// The caps of Quality's in-between bounds with the larger maps, as shares of the last
/// bound (none on the first) [engineering choice, #2843 review, for the maintainer to
/// decide: without Longer shadows (reach 1) the uncapped bounds end at 1,500, 3,500, 7,000
/// of 8,000, and with the 0.4 blend band the fourth cascade (4,200-8,000) would add almost
/// nothing beside the third (2,100-7,000) for a fourth draw]. At reach 1.5 they leave the
/// measured layout as it is (3,500 under 3,600, 7,000 under 7,200); at reach 1 they give
/// 1,500, 2,400, 4,800, 8,000, derived by this rule; its cost was not measured.
const SHADOW_CAPS_QUALITY_WIDE: [f32; 3] = [f32::INFINITY, 0.3, 0.6];
/// The shadow map side from which Quality takes [`SHADOW_SHARES_QUALITY_WIDE`].
const WIDE_SHADOW_MAP: usize = 4096;
/// The overlap (blend band) of Quality's cascades with the larger maps: seams farther out
/// are wider apart in texel size, and a wider band hides them [engineering choice, #2843].
const WIDE_SHADOW_OVERLAP: f32 = 0.4;

/// The far bounds of the sun's shadow cascades (game units from the camera, nearest
/// first) and their overlap, for `layout` and shadow maps `map` texels on a side. The last
/// bound is `distance` × `reach` (`reach` 1, or more with the longer shadows of
/// `graphics.rs`), so the Shadow distance slider and `--shadow-distance` move them all; the
/// others are not stretched by `reach`.
///
/// - Performance: the shares of `distance` in [`SHADOW_SHARES_PERFORMANCE`], whatever the
///   map size; overlap [`SHADOW_OVERLAP`].
/// - Quality: [`SHADOW_SHARES_QUALITY`] and [`SHADOW_OVERLAP`] with maps under
///   [`WIDE_SHADOW_MAP`]; from it [`SHADOW_SHARES_QUALITY_WIDE`], each in-between bound
///   capped at its [`SHADOW_CAPS_QUALITY_WIDE`] share of the last, and
///   [`WIDE_SHADOW_OVERLAP`].
/// - Spaced(n) (`--graphics-cycle cascades=<n>`): Bevy's geometric spacing from a first
///   bound of a twelfth of `distance`, as every count had it before #2843, so that
///   measurements of then still compare; overlap [`SHADOW_OVERLAP`].
/// - One cascade (the moon's, Spaced(1)): `distance` × `reach`.
///
/// At short distances (the Shadow distance row's least step above 0 % is a fifth of
/// `--shadow-distance`, and `--shadow-distance` itself may be short; at 0 the sun casts
/// none, [`casts_sun_shadows`], though the layout is still well formed there) the first bound stays at [`FIRST_CASCADE_FLOOR`] but under half the
/// last, and the last at four times the minimum distance at least. The floor on the first
/// bound (or a cap) can then push a share to or past its neighbour, so each in-between
/// bound `i` of `n` is its (capped) share held between `first + i × step` and
/// `last − (n − 1 − i) × step`, a step being [`MIN_CASCADE_STEP`] of the room between the
/// first bound and the last. Both limits rise by a step from one bound to the next and the
/// capped shares rise strictly (with a distance above 0; at 0 they are all 0 and the lower
/// limits decide), so the bounds always rise strictly, the first and the last included.
/// The limits only act when a share comes within a step of them: at 8,000 units, with or
/// without Longer shadows, every layout keeps its shares exactly (Quality with 4096² maps
/// at reach 1, for one, has its second bound 2,400 against a lower limit of 1,825 and its
/// third 4,800 against 2,150) [engineering choice].
pub(crate) fn shadow_cascade_layout(distance: f32, reach: f32, layout: CascadeLayout, map: usize) -> (Vec<f32>, f32) {
    let count = layout.count();
    let last = (distance * reach.max(1.0)).max(4.0 * SHADOW_MINIMUM_DISTANCE);
    let (shares, caps, overlap): (&[f32], &[f32], f32) = match layout {
        CascadeLayout::Performance => (&SHADOW_SHARES_PERFORMANCE[..], &[][..], SHADOW_OVERLAP),
        CascadeLayout::Quality if map >= WIDE_SHADOW_MAP => (&SHADOW_SHARES_QUALITY_WIDE[..], &SHADOW_CAPS_QUALITY_WIDE[..], WIDE_SHADOW_OVERLAP),
        CascadeLayout::Quality => (&SHADOW_SHARES_QUALITY[..], &[][..], SHADOW_OVERLAP),
        CascadeLayout::Spaced(_) => (&[][..], &[][..], SHADOW_OVERLAP),
    };
    if count == 1 {
        return (vec![last], overlap);
    }
    let first_share = shares.first().copied().unwrap_or(1.0 / 12.0);
    let first = (distance * first_share).max(FIRST_CASCADE_FLOOR).min(last / 2.0);
    if shares.is_empty() {
        let bounds = CascadeShadowConfigBuilder {
            num_cascades: count,
            minimum_distance: SHADOW_MINIMUM_DISTANCE,
            first_cascade_far_bound: first,
            maximum_distance: last,
            overlap_proportion: overlap,
        }
        .build()
        .bounds;
        return (bounds, overlap);
    }
    let step = MIN_CASCADE_STEP * (last - first);
    let bounds = std::iter::once(first)
        .chain(shares.iter().enumerate().skip(1).map(|(i, share)| {
            let cap = caps.get(i).map_or(f32::INFINITY, |c| c * last);
            let (low, high) = (first + i as f32 * step, last - (count - 1 - i) as f32 * step);
            (distance * share).min(cap).min(high).max(low)
        }))
        .chain(std::iter::once(last))
        .collect();
    (bounds, overlap)
}

/// Log the sun's cascades whenever their far bounds or the shadow maps' size change (the
/// first frame with cascades, the day's and the moon's, a change of mode, distance or
/// Shadow resolution): `sun shadows: cascades far bounds [..] texels [..] units`, with each
/// cascade's texel size as Bevy built it for the main camera. Runs after Bevy builds the
/// cascades and before the hold can give back a cascade of an earlier frame
/// (shadow_anchor.rs `cascade_edits`); a few floats compared a frame.
pub fn log_sun_cascades(
    suns: Query<(&DirectionalLight, &CascadeShadowConfig, &bevy::light::Cascades), With<Sun>>,
    cams: Query<Entity, With<FlyCam>>,
    map: Option<Res<bevy::light::DirectionalLightShadowMap>>,
    mut said: Local<(Vec<f32>, usize)>,
) {
    let Some(cam) = cams.iter().next() else { return };
    let side = map_side(map.as_deref());
    for (light, config, cascades) in &suns {
        if !light.shadow_maps_enabled || (config.bounds == said.0 && side == said.1) {
            continue;
        }
        // Wait for the cascades Bevy builds from this config.
        let Some(list) = cascades.cascades.get(&cam).filter(|l| l.len() == config.bounds.len()) else { continue };
        let bounds: Vec<String> = config.bounds.iter().map(|b| format!("{b:.0}")).collect();
        let texels: Vec<String> = list.iter().map(|c| format!("{:.3}", c.texel_size)).collect();
        info!("sun shadows: cascades far bounds [{}] texels [{}] units", bounds.join(", "), texels.join(", "));
        said.0.clone_from(&config.bounds);
        said.1 = side;
    }
}

/// Height of the sun's direction above the horizon (the sine of its elevation; below 0
/// the directional light is the moon, from the opposite side) and the share of its
/// strength the light has at that height (it fades out within [`HORIZON_FADE`]; [`update_sky`]).
pub fn sun_height_and_fade(sky: &SkyState) -> (f32, f32) {
    let y = (game_to_bevy().rotation * Vec3::from_array(sun_direction(&sky.climate, sky.hour, SUN_SOUTH))).y;
    (y, (y.abs() / HORIZON_FADE.sin()).min(1.0))
}

/// Switch the sun's shadows on or off now (the settings page); they reach
/// [`SkyState::shadow_distance`].
pub fn set_shadows(world: &mut World, on: bool) {
    if let Some(mut work) = world.get_resource_mut::<crate::quality_probe::Work>() {
        work.shadow_updates += 1;
    }
    let (distance, indoors) = {
        let mut sky = world.resource_mut::<SkyState>();
        sky.shadows = on;
        ((sky.shadow_distance, sky.shadow_reach, sky.shadow_layout), interior_sun_unshadowed(&sky))
    };
    let map = map_side(world.get_resource::<bevy::light::DirectionalLightShadowMap>());
    // A shadow distance of 0% (the menu overhaul) casts none, and indoors with the No sun
    // shadows indoors row on the sun (the cell's directional light) casts none either
    // (#5246, graphics.rs `SunShadows::at`): the row's change waits for the way out.
    let on = casts_sun_shadows(on, distance.0) && !indoors;
    let mut suns = world.query_filtered::<(Entity, &mut DirectionalLight), With<Sun>>();
    let lit: Vec<Entity> = suns
        .iter_mut(world)
        .map(|(e, mut light)| {
            light.shadow_maps_enabled = on;
            e
        })
        .collect();
    if on {
        for e in lit {
            world.entity_mut(e).insert(shadow_cascades(distance.0, distance.1, distance.2, map));
        }
    }
}

/// Cloud layers follow the camera and drift with their ONAM speeds; the current set shows
/// the current weather's textures and colours at the fade's alpha, the other set the
/// previous weather's at the remaining alpha.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn update_clouds(
    sky: Res<SkyState>,
    mut script: Option<ResMut<nvf_play::script::ScriptState>>,
    time: Res<Time>,
    data: Res<GameData>,
    mut textures: ResMut<TextureCache>,
    mut images: ResMut<Assets<Image>>,
    mut materials: ResMut<Assets<SkyMaterial>>,
    cam: Query<&Transform, (With<FlyCam>, Without<CloudLayer>)>,
    mut clouds: Query<(&mut CloudLayer, &MeshMaterial3d<SkyMaterial>, &mut Transform, &mut Visibility), Without<FlyCam>>,
    mut logged: Local<Option<u32>>,
    photo: Option<Res<nvf_play::photo_mode::PhotoMode>>,
) {
    let Ok(cam_t) = cam.single() else { return };
    // Photo mode holding the view (co-op): the clouds follow the camera and stand still.
    if photo.is_some_and(|p| p.holds_view()) {
        for (_, _, mut t, _) in &mut clouds {
            t.translation = cam_t.translation;
        }
        return;
    }
    // ResetClouds refreshes both sets without disturbing the shared shadow clock.
    let refresh = script.as_deref_mut().and_then(|s| s.rt.as_mut()).is_some_and(|rt| rt.game.take_cloud_resets());
    // Elapsed seconds, or the frozen phase of NVF_PLAY_DEBUG_CLOUD_PHASE (cloud_shadows.rs).
    let secs = crate::cloud_shadows::cloud_seconds(&time);
    // Set 0 shows the current weather while no fade runs; during a fade the set whose
    // texture already shows the new weather keeps it.
    for (mut cl, m, mut t, mut vis) in &mut clouds {
        if refresh {
            // Hidden layers refresh when they next appear.
            cl.shows = None;
        }
        t.translation = cam_t.translation;
        let (w, alpha) = match (&sky.look.prev, cl.set) {
            _ if sky.interior.is_some() => (None, 0.0),
            (None, 0) => (Some(&sky.weather), 1.0),
            (None, _) => (None, 0.0),
            (Some(_), 0) => (Some(&sky.weather), sky.look.fade),
            (Some(p), _) => (Some(p), 1.0 - sky.look.fade),
        };
        let Some(w) = w else {
            *vis = Visibility::Hidden;
            continue;
        };
        let new_texture = cl.shows != Some(w.form_id);
        let c = sky.cloud_color_for(w, cl.layer);
        let eff_alpha = if let Some(ov) = sky.codemod_override.as_deref() {
            let op = ov.cloud_opacity.unwrap_or(1.0);
            let cov = ov.cloud_coverage.unwrap_or(1.0);
            (alpha * op * cov).clamp(0.0, 1.0)
        } else {
            alpha
        };
        let color = LinearRgba::new(c[0], c[1], c[2], eff_alpha);
        // Each set scrolls at its own weather's ONAM speeds (modulated when
        // `CloudUpgrade.ini` is present), so a fade blends the two weathers' layers each
        // moving at its own rate (fnv_world::sky::Weather::cloud_scroll).
        let offset = sky.cloud_offset(w, cl.layer, secs);
        // The material is written only when it shows differently: a new texture, a colour
        // moved by more than a thousandth, or a scroll of more than 1/2048 of the texture
        // (under a texel; the scroll is a few thousandths of a repeat a second). Written
        // every frame, each cloud layer's material was made again on the GPU every frame,
        // GPU memory made and freed behind the night stalls (#897).
        let Some(was) = materials.get(&m.0) else { continue };
        let old = was.base.base_color.to_linear();
        let moved = (was.base.uv_transform.translation.x - offset).rem_euclid(1.0);
        let unchanged = !new_texture
            && [old.red - color.red, old.green - color.green, old.blue - color.blue, old.alpha - color.alpha].iter().all(|d| d.abs() <= 1e-3)
            && moved.min(1.0 - moved) <= 1.0 / 2048.0;
        let mut textured = was.base.base_color_texture.is_some();
        if !unchanged {
            let Some(mut mat) = materials.get_mut(&m.0) else { continue };
            if new_texture {
                mat.base.base_color_texture = w.cloud_textures[cl.layer].as_deref().and_then(|p| {
                    // A texture the base game's own weather names and no archive has is
                    // no fault to report (#2408): the layer stays without a texture.
                    let absent = official_plugin(w.plugin.as_deref()) && !data.vfs.exists(&nvf_assets::texture::resolved_path(p, |q| data.vfs.exists(q)));
                    if absent {
                        debug!("clouds: layer {} of {}: {p} is in no archive (named by {}): no texture", cl.layer, w.edid.as_deref().unwrap_or("?"), w.plugin.as_deref().unwrap_or("?"));
                        return None;
                    }
                    textures.get(p, true, &data, &mut images, None)
                });
                cl.shows = Some(w.form_id);
            }
            mat.base.base_color = Color::LinearRgba(color);
            mat.base.uv_transform = Affine2::from_translation(Vec2::new(offset, 0.0));
            textured = mat.base.base_color_texture.is_some();
        }
        *vis = if textured && alpha > 0.0 { Visibility::Inherited } else { Visibility::Hidden };
        if cl.set == 0 && cl.layer == 0 && *logged != Some(w.form_id) {
            *logged = Some(w.form_id);
            let rates = [0, 1, 2, 3].map(|i| format!("{:.5}", sky.cloud_scroll(w, i)));
            info!(
                "clouds: {} layer speeds {:?} (ONAM), scrolling {} texture repeats/s",
                w.edid.as_deref().unwrap_or("?"),
                w.cloud_speeds,
                rates.join(", ")
            );
        }
    }
}

/// Stars and moon follow the camera; their visibility, colour and the moon's phase and
/// position follow the hour.
#[allow(clippy::type_complexity)]
pub fn update_night_sky(
    sky: Res<SkyState>,
    cam: Query<&Transform, (With<FlyCam>, Without<Stars>, Without<MoonDisc>)>,
    mut stars: Query<(&mut Transform, &MeshMaterial3d<SkyMaterial>, &mut Visibility), (With<Stars>, Without<FlyCam>, Without<MoonDisc>)>,
    mut moon: Query<(&mut Transform, &MeshMaterial3d<SkyMaterial>, &mut MoonDisc), (Without<FlyCam>, Without<Stars>)>,
    mut materials: ResMut<Assets<SkyMaterial>>,
    mut last: Local<Option<(f32, f32)>>,
    (photo, mut last_cam): (Option<Res<nvf_play::photo_mode::PhotoMode>>, Local<Option<Vec3>>),
) {
    let Ok(cam_t) = cam.single() else { return };
    let cam_pos = cam_t.translation;
    let moved = cam_pos - last_cam.unwrap_or(cam_pos);
    *last_cam = Some(cam_pos);
    // Photo mode holding the view (co-op): the stars and the moon follow the camera where
    // they stood; the hour's changes show when the view goes live again.
    if photo.is_some_and(|p| p.holds_view()) {
        for (mut t, _, _) in &mut stars {
            t.translation = cam_pos;
        }
        for (mut t, _, _) in &mut moon {
            t.translation += moved;
        }
        return;
    }
    let indoors = sky.interior.is_some();
    // Move the moon disc smoothly every frame with the game clock (`sun_light_dir`),
    // while keeping its texture/alpha material refresh on the sky's half-minute cadence (#6175).
    let sun_dir = sky.sun_light_dir();
    let (star_vis, moon_vis) = if indoors { (0.0, 0.0) } else { sky.night_visibility() };
    let refresh = *last != Some((sky.hour, sky.days_passed));
    *last = Some((sky.hour, sky.days_passed));
    for (mut t, m, mut vis) in &mut stars {
        t.translation = cam_pos;
        *vis = if star_vis > 0.0 { Visibility::Inherited } else { Visibility::Hidden };
        if refresh {
            let c = sky.color(ColorType::Stars);
            let v = star_vis * STAR_STRENGTH;
            let color = Color::LinearRgba(LinearRgba::new(c[0] * v, c[1] * v, c[2] * v, 1.0));
            // Read first: taking the material mutably marks it changed, and by day (the
            // stars at 0) every half game minute wrote the same black again.
            if materials.get(&m.0).is_some_and(|mat| mat.base.base_color != color) {
                if let Some(mut mat) = materials.get_mut(&m.0) {
                    mat.base.base_color = color;
                }
            }
        }
    }
    for (mut t, m, mut disc) in &mut moon {
        let moon_dir = -sun_dir;
        if indoors || moon_vis <= 0.0 || moon_dir.y < MOON_HIDDEN_Y {
            t.scale = Vec3::ZERO;
            continue;
        }
        t.scale = Vec3::ONE;
        t.translation = cam_pos + moon_dir * SUN_DISTANCE;
        t.look_at(cam_pos, Vec3::Y);
        let phase = sky.moon_phase();
        if refresh || disc.shown != Some(phase) {
            let color = Color::LinearRgba(LinearRgba::new(1.0, 1.0, 1.0, moon_vis));
            // Read first, as the stars.
            if materials.get(&m.0).is_some_and(|mat| mat.base.base_color_texture != disc.phases[phase] || mat.base.base_color != color) {
                if let Some(mut mat) = materials.get_mut(&m.0) {
                    mat.base.base_color_texture = disc.phases[phase].clone();
                    mat.base.base_color = color;
                }
            }
            disc.shown = Some(phase);
        }
    }
}

/// The dome mesh last coloured and the sky colours it was coloured with.
type DomeShown = (AssetId<Mesh>, [f32; 9]);

/// Whether the dome mesh `mesh` needs colouring for the sky colours `now`: a new dome (a
/// worldspace change spawns one whose vertex colours are still the atmosphere's weights,
/// drawn as a green-to-red sky, #1395) or colours that moved noticeably since `shown`.
fn dome_needs_colour(shown: Option<DomeShown>, mesh: AssetId<Mesh>, now: [f32; 9]) -> bool {
    shown.is_none_or(|(was_mesh, was)| was_mesh != mesh || was.iter().zip(now).any(|(a, b)| (a - b).abs() > 1e-3))
}

/// Colour of an atmosphere vertex whose colour is `w`, linear RGB: horizon × red plus
/// sky-lower × green plus sky-upper × blue, mixed as display (sRGB) values [observed
/// 2026-11-16, base game, FalloutNV.esm's WastelandClear at 09:09 (upper (40, 46, 255),
/// lower (123, 156, 242), horizon (162, 194, 204)), looking away from the sun: with the
/// grade taken out the original's red and green at 46°, 31° and 25° up are (52, 59),
/// (74, 93) and (84, 105); green as sky-lower gives (53, 65), (76, 93) and (81, 101),
/// green as the horizon colour (91, 108) at 31°. world.md §6 "Dome weights"].
fn to_color(c: [f32; 3]) -> Color {
    Color::LinearRgba(LinearRgba::rgb(c[0], c[1], c[2]))
}

/// The explorer's `[` and `]`: the hour back or on (a quarter with left Shift). Not run
/// with `--play`: there they are the radio's stations, and the hour moved here became the
/// game's hour, schedules and timers shifted with it [#1988].
pub fn sky_keys(input: nvf_play::pad::ActionButtons<KeyCode>, mut sky: ResMut<SkyState>) {
    let input = input.snapshot();
    let step = if input.pressed(KeyCode::ShiftLeft) { 0.25 } else { 1.0 };
    if input.just_pressed(KeyCode::BracketRight) {
        let h = sky.hour + step;
        sky.set_hour(h, true);
    }
    if input.just_pressed(KeyCode::BracketLeft) {
        let h = sky.hour - step;
        sky.set_hour(h, true);
    }
}

/// Indoors the camera sees no farther than the cell's Fog Clip Distance (CELL XCLL, or
/// its lighting template's) [documented: GECK wiki SetClipDist, "overriding far clip
/// distance in interior cells"; GetInteriorLightingTraitNumeric "Fog clip distance";
/// docs/spec-notes/world.md §6 "Interior clip distance"]; 0 is no clip [hypothesis: 43
/// interiors store 0]. Outdoors, [`OUTDOOR_FAR`].
pub fn interior_clip(sky: Res<SkyState>, mut cam: Query<&mut Projection, With<FlyCam>>, mut last: Local<Option<f32>>) {
    let far = sky.interior.as_ref().map(|l| l.fog_clip_dist).filter(|&c| c > 0.0).unwrap_or(OUTDOOR_FAR);
    if *last == Some(far) {
        return;
    }
    for mut p in &mut cam {
        if let Projection::Perspective(pp) = &mut *p {
            pp.far = far;
            *last = Some(far);
            info!("sky: the camera's far plane at {far:.0} units{}", if sky.interior.is_some() && far < OUTDOOR_FAR { " (the cell's fog clip distance)" } else { "" });
        }
    }
}

/// Interior fog's far distance with the No Interior Fog tweak: farther than any room
/// [design: docs/design/tweaks.md].
const NO_FOG_FAR: f32 = 1_000_000.0;

/// Log where the outdoor light and grade come from (the climate, the weather, its adapters
/// and the worldspace's image space, each with the plugins that carry it) whenever one of
/// them changes outdoors: `sky: sources: ...` (`fnv_world::imagespace::grade_sources`). A
/// player's report (#6054) showed a mod's climate and a weather whose fog and grade were
/// not the record's, without the plugin that changed them.
pub fn tell_grade_sources(world: Option<Res<WorldData>>, sky: Option<Res<SkyState>>, mut told: Local<Option<(u32, u32, Option<u32>)>>) {
    let (Some(world), Some(sky)) = (world, sky) else { return };
    if sky.interior.is_some() {
        return;
    }
    let now = (sky.climate.form_id, sky.weather.form_id, sky.world_image_space_id);
    if *told == Some(now) {
        return;
    }
    *told = Some(now);
    let climate = Some(now.0).filter(|&c| c != 0);
    info!("sky: sources: {}", fnv_world::imagespace::grade_sources(world.lo, world.schema, climate, now.1, now.2));
}

/// The sky's colours now, for GetCurrentSkyColor (`fnv_extender::nvse_jg9`); populated in
/// interiors as well as exteriors [observed: `w6_t1_09_jg_sky_color_interior`,
/// `docs/spec-notes/ext-jg9.md` §6].
pub fn tell_sky_colors(sky: Res<SkyState>, mut script: Option<ResMut<nvf_play::script::ScriptState>>) {
    let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else { return };
    rt.game.other.jg9.sky_colors = Some(sky.all_color_bytes());
}

/// Whether an interior cell's fog range is active.
///
/// Cells whose effective fog range has `fog_far <= fog_near.max(0.0)` (most commonly
/// `0..0` with black fog colour in interiors without a lighting template) have no active
/// distance fog, matching how exterior weathers treat unset fog ranges
/// (`fnv_world::sky::Weather::fog_at`).
pub(crate) fn interior_fog_active(l: fnv_world::lighting::CellLighting) -> bool {
    l.fog_near.is_finite() && l.fog_far.is_finite() && l.fog_far > l.fog_near.max(0.0)
}

/// Adjust linear sky dome colour by a visual preset's sky brightness and saturation
/// multipliers (`tone_presets.rs`). Neutral `(1.0, 1.0)` returns `rgb` bit-identically.
/// Compose the current cell/weather fog for the main camera. Underwater fog uses
/// the same composition on exit, without waiting for the next weather refresh.
#[cfg(test)]
pub(crate) fn apply_cell_fog(sky: &SkyState, fog: &mut DistanceFog, emissive_mod: f32, no_interior_fog: bool) {
    apply_cell_fog_scaled(sky, fog, emissive_mod, no_interior_fog, 1.0, 1.0, 1.0);
}

/// [`apply_cell_fog`] with a visual preset's `fog_density` multiplier (`<= 1e-4` clears fog,
/// keeping the weather's near and far; `1.0` is bit-identical; otherwise near and far times
/// `1 / fog_density`, so `> 1.0` brings fog closer and denser) and physical horizon sky
/// scaling. The desert haze's reach does not follow the scaled far: haze.rs
/// `reach_far_alpha` hands the shader the weather's own far while `fog_density` is not 1.
/// Indoors a far scaled past the cell's fog clip distance (`interior_clip`) leaves the
/// clipped geometry's edge in view, as the No Interior Fog tweak does (not capped).
pub(crate) fn apply_cell_fog_scaled(
    sky: &SkyState,
    fog: &mut DistanceFog,
    emissive_mod: f32,
    no_interior_fog: bool,
    fog_density: f32,
    sky_scale: f32,
    sky_saturation: f32,
) {
    let cleared = !fog_density.is_finite() || fog_density <= 1e-4;
    let scale = if cleared || fog_density == 1.0 { 1.0 } else { 1.0 / fog_density };
    if let Some(l) = sky.interior {
        let color = to_color(l.fog_color.map(fnv_world::sky::srgb_to_linear));
        if interior_fog_active(l) && !cleared {
            fog.color = color;
            let near = if scale == 1.0 { l.fog_near.max(0.0) } else { l.fog_near.max(0.0) * scale };
            let far = if no_interior_fog {
                NO_FOG_FAR
            } else if scale == 1.0 {
                l.fog_far
            } else {
                (l.fog_far * scale).max(near + 1.0)
            };
            fog.falloff = crate::fog::falloff(near, far, crate::fog::interior_power(l.fog_power), false, 1.0);
        } else {
            // Unset interior fog range (e.g. 0..0) or preset cleared fog: disable fog via
            // alpha 0, matching exterior weathers (`Weather::fog_at`).
            fog.color = color.with_alpha(0.0);
            fog.falloff = crate::fog::falloff(0.0, NO_FOG_FAR, crate::fog::interior_power(l.fog_power), false, 1.0);
        }
    } else {
        let range = sky.fog_override.map(|(n, f)| (n, f, 1.0)).or_else(|| sky.fog());
        let (near, far, strength) = range.unwrap_or((0.0, 0.0, 0.0));
        // Under Physical lighting the game's fog fades far land into the physical dome's
        // horizon colour, the sky behind it (graphics-enhanced.md §3.25). Apply the active
        // preset's sky brightness and saturation to both physical and non-physical fog so the
        // horizon stays aligned with the scaled sky dome (exact no-op on Default).
        let fog_rgb = if nvf_assets::authored::physical_pbr() {
            apply_sky_color_preset(sky.physical_horizon_color(), sky_scale, sky_saturation)
        } else {
            apply_sky_color_preset(sky.color(ColorType::Fog), sky_scale, sky_saturation)
        };
        fog.color = to_color(fog_rgb).with_alpha(if cleared { 0.0 } else { strength });
        // Keep the weather's unscaled near/far when `cleared` (the fog's alpha 0 turns it off);
        // the desert haze takes its reach from the weather's far itself (haze.rs
        // `reach_far_alpha`), whatever `fog_density` does to `be.y` here.
        let near = if scale == 1.0 { near.max(0.0) } else { near.max(0.0) * scale };
        let far = if scale == 1.0 { far } else { (far * scale).max(near + 1.0) };
        fog.falloff = crate::fog::falloff(near, far, sky.fog_power(), true, sky.emissive_scale() * emissive_mod);
    }
}

/// Before the sky follows the game's clock (main.rs): a weather fade moves between the sky's
/// half-minute steps only while the volumetric clouds are on and drawn. `CloudVolumeShown` is last
/// frame's, so the row itself is asked too: switched off, not one more reading moves the fade.
/// Whether a fade starting now is lengthened ([`SkyState::stretch_ready`], #5492): the row on and
/// the archetype march able to draw (`cloud_archetypes::CloudArchetypeReady`, last frame's:
/// Physical lighting with its bake and the aerial LUT, outdoors), whatever the cover; the decision
/// named the archetype clouds, and the refined march (Physical lighting off, which no longer
/// needs a material pack to be on) keeps the original's lengths [design, 2026-12-13: played under the
/// refined march the stretched fade collapsed the frame rate; its cost peaks with a broken sky in
/// the fade's middle, which the stretch held four times longer, and at a frame rate that low the
/// light volume's sweeps, counted in frames, outlasted the sun's 3 degrees and its sets were
/// dropped to the legacy light, costlier still]. The fade takes it when it starts
/// ([`SkyState::fade_to`]) and keeps it: the march drawn and the cloud amount it is chosen by do
/// not turn it, since the stretch's curve moves that amount (a fade from or to a weather of
/// almost no cover had the marches and the rate take turns). The row switched off ends a stretch,
/// and while it is off a drawn fade under way that is behind the game's (the row switched off in a
/// stretched fade, also again after the row was on for a moment) eases to it over
/// [`LOOK_CATCH_UP_SECS`] of `Time` ([`SkyState::catch_up_look`]; at once without a clock); a
/// settled one is left as it is, and the row back on within that second ends the ease where it
/// stands; one ahead (the smooth cadence's lead between two steps) waits for the next step [design, #5492: the pull request author's decisions, 15 Dec 2026, after the maintainer's decision on #8079]. With the row off from the start the two fades are the same to the bit. After the
/// row is switched off in a fade the drawn one differs from the game's until both end in two
/// cases: a drawn fade ended by ForceWeather (to the weather fading in) while the game's still
/// runs, which is left settled; and fades from different outgoing weathers (a third weather taken
/// in a stretched fade), which are not eased. A SetWeather within the ease instead makes the drawn
/// fade take the game's at once (a jump), the same from there on.
/// The game's fade, the one scripts read, has no stretch and no cadence of its own here: it takes
/// the clock's half-minute steps. Run wherever the sky runs (main.rs: before a script's weather and the game's clock are
/// read under `--play`, so a fade started in the frame the row turns takes this frame's row,
/// before `update_sky` otherwise), so the time-lapse of `--explore` stretches as play does.
pub fn fade_cadence(
    mut sky: ResMut<SkyState>,
    graphics: Option<Res<crate::graphics::Graphics>>,
    shown: Option<Res<crate::volumetric_clouds::CloudVolumeShown>>,
    ready: Option<Res<crate::cloud_archetypes::CloudArchetypeReady>>,
    time: Option<Res<Time>>,
) {
    let row = graphics.is_some_and(|g| g.volumetric_clouds);
    let smooth = row && shown.is_some_and(|v| v.0);
    if sky.smooth_fade != smooth {
        sky.smooth_fade = smooth;
    }
    let stretch_ready = row && ready.is_some_and(|r| r.0);
    if sky.stretch_ready != stretch_ready {
        sky.stretch_ready = stretch_ready;
    }
    // The row off, the drawn fade under way and behind the game's (the row switched off in a
    // stretched fade, also again after it was on for a moment): the drawn fade eases to the game's
    // over a second ([`SkyState::catch_up_look`]). Only behind: a drawn fade ahead is the smooth
    // cadence's lead between two half-minute steps, which the next step settles by giving it only
    // the time it has not had (`Look::fade_given`); easing it would move the sky backwards. Only
    // where that has no jump: both fading from the
    // same weather, or the game's over; fades from different weathers are left to end by themselves
    // [design, #5492: the pull request author's decisions, 15 Dec 2026, after the maintainer's decision on #8079]. Without a clock (a test's world) it is caught up at once.
    if !row && sky.look.stretched {
        sky.look.stretched = false;
    }
    if !row && sky.look.catch_up.is_none() {
        let apart = match (&sky.look.prev, &sky.prev) {
            (Some(l), Some(g)) => l.form_id == g.form_id && sky.look.fade < sky.fade,
            (Some(_), None) => true,
            (None, _) => false,
        };
        if apart {
            sky.look.catch_up = Some(LOOK_CATCH_UP_SECS);
        }
    }
    if row && sky.look.catch_up.is_some() {
        sky.look.catch_up = None;
    }
    if sky.look.catch_up.is_some() {
        let dt = time.map_or(LOOK_CATCH_UP_SECS, |t| t.delta_secs());
        sky.catch_up_look(dt);
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn update_sky(
    mut sky: ResMut<SkyState>,
    time: Res<Time>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut clear: ResMut<ClearColor>,
    mut ambient: ResMut<GlobalAmbientLight>,
    cam: Query<(&Transform, &mut DistanceFog), (With<FlyCam>, Without<SkyDome>, Without<Sun>, Without<CloudLayer>)>,
    mut dome: Query<(&Mesh3d, &SkyDome, &mut Transform), (Without<FlyCam>, Without<Sun>, Without<CloudLayer>)>,
    mut sun: Query<(&mut DirectionalLight, &mut Transform), (With<Sun>, Without<FlyCam>, Without<SkyDome>, Without<CloudLayer>)>,
    mut materials: ResMut<Assets<SkyMaterial>>,
    mut flashed: Local<bool>,
    mut dome_shown: Local<Option<DomeShown>>,
    mut last_interior_fog: Local<Option<(f32, f32, f32)>>,
    screen: Option<Res<crate::imagespace::ScreenModifiers>>,
    tweaks: Option<Res<nvf_play::tweaks::TweakSettings>>,
    volume: (
        Option<Res<crate::volumetric_clouds::CloudVolumeShown>>,
        Option<Res<crate::cloud_shadows::CloudCoverPublished>>,
        Option<Res<crate::tone_presets::TonePresets>>,
        Option<Res<nvf_play::creator::CreatorMenu>>,
        Option<Res<nvf_play::photo_mode::PhotoMode>>,
    ),
    mut last_fair_sun: Local<([f32; 2], Option<[f32; 6]>)>,
) {
    let _timed = crate::codemod_probe::Timed::new(crate::codemod_probe::K::SkyNs);
    crate::codemod_probe::add(crate::codemod_probe::K::SkyPasses, 1);
    let mut cam = cam;
    // What the image space modifiers on the screen do to the Sunlight Dimmer and the
    // Emissive Mult (image-modifiers.md §11), on top of the image space's.
    let ratio = |i: usize| screen.as_deref().map_or(1.0, |s| s.hdr_ratio(i));
    let (sun_mod, emissive_mod) = (ratio(fnv_world::imagespace::HDR_SUNLIGHT_DIMMER), ratio(fnv_world::imagespace::HDR_EMISSIVE_MULT));
    let Ok((cam_t, mut fog)) = cam.single_mut() else { return };
    let cam_pos = cam_t.translation;
    let to_bevy = game_to_bevy();
    let unit = light_unit();
    if sky.time_scale > 0.0 && sky.clock_running && sky.interior.is_none() && !sky.is_previewing_hour() {
        sky.time_lapse_step(time.delta_secs());
    }
    // Photo mode holding the view (co-op): the hour and the weather go on, the sky drawn
    // stays as it was (it follows the camera), and what changed shows when the view goes
    // live again (`changed` is left set).
    if volume.4.as_deref().is_some_and(|p| p.holds_view()) {
        if let Ok((_, _, mut t)) = dome.single_mut() {
            if t.scale != Vec3::ZERO {
                t.translation = cam_pos;
            }
        }
        return;
    }
    let in_studio = volume.3.as_deref().is_some_and(nvf_play::creator::CreatorMenu::in_studio);
    let preset_vals = volume.2.as_deref().map_or_else(crate::tone_presets::SceneVisualValues::default, |t| t.effective_values(in_studio));
    let preset_light = preset_vals.lighting.resolve(sky.interior.is_some(), sky.sun_elevation());
    let preset_atmo = preset_vals.atmosphere.resolve(sky.interior.is_some(), sky.sun_elevation());
    let active_curve = crate::lights::active_tone_curve(volume.2.as_deref(), in_studio);
    // What the refresh below applies from the preset: sun (scales the exterior sun disc/glare
    // and the interior directional light), sky, ambient, fog_density, sky_saturation, and the
    // active tonemapping curve code (which selects the sky's inverse curve in `tone_input.wesl`).
    let preset_key = [preset_light.sun, preset_light.sky, preset_light.ambient, preset_atmo.fog_density, preset_atmo.sky_saturation, active_curve.code()];
    let preset_changed = last_fair_sun.1.is_none_or(|prev| {
        prev.iter().zip(preset_key.iter()).any(|(a, b)| (a - b).abs() > 1e-4 || (*a == 1.0) != (*b == 1.0))
    });
    if preset_changed {
        last_fair_sun.1 = Some(preset_key);
    }
    let changed = std::mem::take(&mut sky.changed) || preset_changed;
    if changed {
        crate::codemod_probe::add(crate::codemod_probe::K::SkyChanged, 1);
    }
    if let Some(l) = sky.interior {
        if !changed {
            return;
        }
        let c = |v: [u8; 3]| to_color(v.map(fnv_world::sky::srgb_to_linear));
        if let Ok((_, _, mut t)) = dome.single_mut() {
            t.scale = Vec3::ZERO;
        }
        clear.0 = c(l.fog_color);
        let shown = |v: [u8; 3]| v.map(|b| b as f32 / 255.0);
        ambient.color = crate::lights::display_ambient(shown(l.ambient));
        ambient.brightness = if preset_light.ambient == 1.0 { unit * INTERIOR_AMBIENT_SHARE } else { unit * INTERIOR_AMBIENT_SHARE * preset_light.ambient };
        (sky.display_lights.ambient_color, sky.display_lights.ambient_brightness) = (ambient.color, ambient.brightness);
        if let Ok((mut light, mut t)) = sun.single_mut() {
            let from = game_to_bevy().rotation * interior_light_from(l.directional_rotation_xy, l.directional_rotation_z);
            *t = Transform::IDENTITY.looking_to(-from, Vec3::Y);
            let physical = nvf_assets::authored::physical_pbr();
            let display_color = crate::lights::display_color(shown(l.directional));
            light.color = if physical { to_color(l.directional.map(fnv_world::sky::srgb_to_linear)) } else { display_color };
            let gain = if physical { physical_directional_gain(true, false) } else { 1.0 };
            let base_display = PI * unit * l.directional_fade.clamp(0.0, 1.0) * INTERIOR_DIRECTIONAL_SHARE;
            let display = if preset_light.sun == 1.0 { base_display } else { base_display * preset_light.sun };
            light.illuminance = display * gain;
            if light.soft_shadow_size.is_some() {
                light.soft_shadow_size = None;
            }
            (sky.display_lights.sun_color, sky.display_lights.sun_illuminance) = (display_color, display);
        }
        apply_cell_fog_scaled(&sky, &mut fog, emissive_mod, tweaks.as_ref().is_some_and(|t| t.no_interior_fog), preset_atmo.fog_density, 1.0, 1.0);
        let fog_key = (l.fog_near, l.fog_far, l.fog_power);
        if *last_interior_fog != Some(fog_key) {
            *last_interior_fog = Some(fog_key);
            if interior_fog_active(l) {
                info!("interior lighting: fog {:.0}..{:.0} power {:.2}", l.fog_near, l.fog_far, l.fog_power);
            } else {
                info!("interior lighting: fog none (stored {:.0}..{:.0} power {:.2})", l.fog_near, l.fog_far, l.fog_power);
            }
        }
        return;
    }
    *last_interior_fog = None;

    // Follow the camera every frame; clouds drift with their ONAM speeds. The dome is
    // shrunk to nothing in interiors: give it its size back (the sun disc and glare are
    // drawn on it, so after the first interior, e.g. a new game's Doc Mitchell's house,
    // neither showed again).
    if let Ok((_, _, mut t)) = dome.single_mut() {
        t.translation = cam_pos;
        if t.scale == Vec3::ZERO {
            info!("sky: outdoors again, the sky dome (with the sun disc and glare) shown");
        }
        t.scale = sky_transform(cam_pos).scale;
    }
    // The sun light turns with the game clock every frame, not with the sky's half-minute
    // steps (`SkyState::sun_light_hour`); its colour still changes with the sky below.
    let light_dir = sky.sun_light_dir();
    let moon_mult = sky.moon_brightness_multiplier();
    if let Ok((mut light, mut t)) = sun.single_mut() {
        let dir_mult = sky
            .codemod_override
            .as_deref()
            .and_then(|o| o.directional_intensity)
            .unwrap_or(1.0);
        let base_full = PI * unit * sky.sun_scale() * sun_mod * dir_mult;
        let full = if preset_light.sun == 1.0 { base_full } else { base_full * preset_light.sun };
        aim_sun(&mut light, &mut t, light_dir, to_bevy.rotation * Vec3::Y, full, moon_mult);
        // The display lighting's illuminance, whatever the mode (DisplayLights).
        sky.display_lights.sun_illuminance = sun_illuminance(light_dir.y, full, moon_mult, false);
    }
    // Use the same authored cover and weather bias as the fair cumulus, before the
    // renderer splits low and high layers. A volume handover can occur at a frozen hour.
    // The disc's weight is the same without the sun's elevation: it stays to the horizon.
    let [fair_sun, fair_disc] = if volume.0.as_ref().is_some_and(|v| v.0) {
        volume.1.as_ref().and_then(|p| p.0.as_ref())
            .and_then(|c| crate::volumetric_clouds::blend_covers(c.contributors(&sky), &c.weathers))
            .map_or([0.0; 2], |c| {
                let bias = crate::volumetric_clouds::sky_bias(sky.weather.classification, sky.look.prev.as_ref().map(|w| w.classification), sky.look.fade);
                [sky.sun_elevation(), 90.0].map(|e| crate::volumetric_clouds::fair_daylight_weight(c.amount, bias, e))
            })
    } else {
        [0.0; 2]
    };
    // A weight that reached 0 is written whatever it was: without the fair volume sky the sun is
    // exactly the plain sky's.
    let ended = [(fair_sun, last_fair_sun.0[0]), (fair_disc, last_fair_sun.0[1])].iter().any(|&(now, was)| now == 0.0 && was != 0.0);
    if !changed && !ended && (fair_sun - last_fair_sun.0[0]).abs() < 1e-4 && (fair_disc - last_fair_sun.0[1]).abs() < 1e-4 {
        return;
    }
    last_fair_sun.0 = [fair_sun, fair_disc];

    // Daylight on every sky part that takes it (see SkyLight).
    let mut light = sky.light(fair_sun, fair_disc);
    light.glow.w = active_curve.code();
    let flash = Vec3::from_array(sky.flash);
    light.glow += flash.extend(0.0);
    // Align the sky dome's sun disc and sun glare with `[lighting] sun` (bit-identical at 1.0)
    // [design, #7524].
    if preset_light.sun != 1.0 {
        light.sun = (light.sun.truncate() * preset_light.sun).extend(light.sun.w);
        light.glare = (light.glare.truncate() * preset_light.sun).extend(light.glare.w);
    }
    // Physical lighting night lunar scatter strength (0 by day, on new/absent moon, or outside
    // Physical lighting), packed into `twilight.w` so SkyLight keeps its 11-vec4 std140 layout.
    let phys_moon = if nvf_assets::authored::physical_pbr() && !crate::lights::display_clip() && sky.climate.has_moon() {
        let moon_y = (-sky.sun_dir().y).max(0.0);
        let moon_vis = sky.night_visibility().1;
        let lit = crate::night_sky::lit_share(sky.moon_phase());
        let elev = smoothstep(0.0, 0.22, moon_y);
        (moon_vis * (0.15 + 0.85 * lit) * elev * sky.moon_brightness_multiplier()).clamp(0.0, 2.0)
    } else {
        0.0
    };
    light.twilight.w = phys_moon;
    light.preset = Vec4::new(preset_light.sky, preset_atmo.sky_saturation, 0.0, 0.0);
    // Written only when the light moved noticeably: each write remakes the material's
    // uniform buffer on the GPU, and writing every frame (the sun creeps a little each
    // frame) made and freed GPU memory every frame, part of the night stalls (#897). A
    // thousandth is far below what shows; a lightning flash passes it at once.
    let ids: Vec<_> = materials.ids().collect();
    for id in ids {
        let Some(m) = materials.get(id) else { continue };
        let old = m.extension.light;
        // The night sky detail's fields are night_sky.rs's own: kept as they are.
        let new = SkyLight { params: light.params.with_y(old.params.y).with_z(old.params.z).with_w(old.params.w), moon: old.moon, night: old.night, ..light };
        let exact = ended || preset_changed;
        let same = |a: Vec4, b: Vec4| if exact { a == b } else { a.abs_diff_eq(b, 1e-3) };
        let same_preset = |a: Vec4, b: Vec4| {
            if exact || (a.x == 1.0) != (b.x == 1.0) || (a.y == 1.0) != (b.y == 1.0) {
                a == b
            } else {
                a.abs_diff_eq(b, 1e-3)
            }
        };
        if same(old.params, new.params) && same(old.glow, new.glow) && same(old.sun_dir, new.sun_dir) && same(old.sun, new.sun) && same(old.glare, new.glare) && same(old.disc, new.disc) && same(old.twilight, new.twilight) && (old.twilight.w == 0.0) == (new.twilight.w == 0.0) && same(old.twilight_upper, new.twilight_upper) && same_preset(old.preset, new.preset) {
            continue;
        }
        if let Some(mut m) = materials.get_mut(id) {
            m.extension.light = new;
        }
    }
    let raw_upper = sky.color(ColorType::SkyUpper);
    let raw_lower = sky.color(ColorType::SkyLower);
    let raw_horizon = sky.color(ColorType::Horizon);
    let upper = apply_sky_color_preset(raw_upper, preset_light.sky, preset_atmo.sky_saturation);
    let lower = apply_sky_color_preset(raw_lower, preset_light.sky, preset_atmo.sky_saturation);
    let horizon = apply_sky_color_preset(raw_horizon, preset_light.sky, preset_atmo.sky_saturation);
    // The dome is coloured again only when its colours moved noticeably (as the sky
    // materials above): a changed mesh is sent to the GPU again, every frame before (#897).
    // Apply preset scaling *after* `dome_color` so `linear_to_srgb`'s [0..1] clamp never
    // clips saturated sky channels when sky > 1 or sky_saturation > 1.
    let shown = [upper[0], upper[1], upper[2], lower[0], lower[1], lower[2], horizon[0], horizon[1], horizon[2]];
    if let Some((m, weights, _)) = dome.single().ok().filter(|(m, _, _)| dome_needs_colour(*dome_shown, m.0.id(), shown)) {
        if dome_shown.is_none_or(|(was, _)| was != m.0.id()) {
            info!("sky: a new dome coloured from {}'s sky colours", sky.weather.edid.as_deref().unwrap_or("the weather"));
        }
        *dome_shown = Some((m.0.id(), shown));
        if let Some(mut mesh) = meshes.get_mut(&m.0) {
            let cols: Vec<[f32; 4]> = weights
                .0
                .iter()
                .map(|wt| {
                    let c = apply_sky_color_preset(dome_color(*wt, raw_lower, raw_horizon, raw_upper), preset_light.sky, preset_atmo.sky_saturation);
                    [c[0], c[1], c[2], 1.0]
                })
                .collect();
            mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, cols);
        }
    }
    let physical = nvf_assets::authored::physical_pbr();
    clear.0 = to_color(if physical {
        apply_sky_color_preset(sky.physical_horizon_color(), preset_light.sky, preset_atmo.sky_saturation)
    } else {
        lower
    });

    let sunlight = sky.color(ColorType::Sunlight);
    if let Ok((mut light, _)) = sun.single_mut() {
        let display_color = crate::lights::display_color(sunlight.map(crate::lights::linear_to_display));
        light.color = if physical { to_color(sky.physical_sun_color()) } else { display_color };
        sky.display_lights.sun_color = display_color;
    }
    let amb = sky.color(ColorType::Ambient);
    let amb_mult = sky
        .codemod_override
        .as_deref()
        .and_then(|o| o.ambient_intensity)
        .unwrap_or(1.0);
    ambient.color = crate::lights::display_ambient([amb[0] + flash.x, amb[1] + flash.y, amb[2] + flash.z].map(crate::lights::linear_to_display));
    ambient.brightness = if preset_light.ambient == 1.0 { unit * AMBIENT_SHARE * amb_mult } else { unit * AMBIENT_SHARE * preset_light.ambient * amb_mult };
    (sky.display_lights.ambient_color, sky.display_lights.ambient_brightness) = (ambient.color, ambient.brightness);

    // No fog: the fog colour's alpha scales the whole effect, so zero turns it off.
    let range = sky.fog_override.map(|(n, f)| (n, f, 1.0)).or_else(|| sky.fog());
    let (near, far, strength) = range.unwrap_or((0.0, 0.0, 0.0));
    let power = sky.fog_power();
    apply_cell_fog_scaled(&sky, &mut fog, emissive_mod, false, preset_atmo.fog_density, preset_light.sky, preset_atmo.sky_saturation);
    // A lightning flash changes the light each frame it lasts: not worth a line each.
    let flashing = std::mem::replace(&mut *flashed, flash != Vec3::ZERO);
    if sky.time_scale <= 0.0 && flash == Vec3::ZERO && !flashing {
        let desc = match range {
            Some(_) if strength < 1.0 => format!("{near:.0}..{far:.0} power {power:.2} x{strength:.2}"),
            Some(_) => format!("{near:.0}..{far:.0} power {power:.2} ({:.0} % at 1,000 units)", 100.0 * crate::fog::share(near.max(0.0), far, power, 1_000.0)),
            None => "none".into(),
        };
        let g = sky.cinematic();
        info!(
            "sky: {}  fog {desc}  sun x{:.2}  grade: saturation {:.2} contrast {:.2} around {:.2} brightness {:.2} tint ({:.2}, {:.2}, {:.2}) x{:.2}",
            sky.describe(),
            sky.sun_scale(),
            g.saturation,
            g.contrast,
            g.contrast_avg_lum,
            g.brightness,
            g.tint[0],
            g.tint[1],
            g.tint[2],
            g.tint_amount
        );
        if nvf_assets::authored::physical_pbr() && sky.interior.is_none() {
            info!("sky: {}", sky.twilight_line());
        }
    }
}

pub fn initial_fog() -> DistanceFog {
    DistanceFog { color: Color::WHITE, falloff: FogFalloff::Linear { start: 8_000.0, end: 20_000.0 }, ..default() }
}

/// Aim the sun light along `sun_dir` (towards the sun, Bevy axes) and set its strength
/// from `full` (the light at full strength before the sun/moon share).
///
/// `axis` is the line the sun's path turns about (`fnv_world::sky::sun_direction` keeps
/// the game's north axis fixed). Taken as the light's up, the shadow maps turn rigidly
/// about it as the sun moves, instead of also rolling as they did with the world's up:
/// less crawl along the shadows' edges while the sun light follows the clock every frame
/// (`SkyState::sun_light_hour`). [engineering choice]
pub(crate) fn aim_sun(light: &mut Mut<DirectionalLight>, t: &mut Mut<Transform>, sun_dir: Vec3, axis: Vec3, full: f32, moon_mult: f32) {
    // Below the horizon the light comes from the opposite side (moonlight colour is the
    // weather's night "sunlight") [hypothesis].
    let from = if sun_dir.y >= 0.0 { sun_dir } else { -sun_dir };
    t.set_if_neq(Transform::IDENTITY.looking_to(-from, axis));
    let physical = nvf_assets::authored::physical_pbr();
    let illuminance = sun_illuminance(sun_dir.y, full, moon_mult, physical);
    if light.illuminance != illuminance {
        light.illuminance = illuminance;
    }
    let pcss = physical_sun_pcss_size(sun_dir.y, physical);
    let pcss_changed = match (light.soft_shadow_size, pcss) {
        (Some(a), Some(b)) => (a - b).abs() > 1e-4,
        (None, None) => false,
        _ => true,
    };
    if pcss_changed {
        light.soft_shadow_size = pcss;
    }
}

/// Physical lighting contact-hardening PCSS penumbra slope (`tan(angular_radius)`) for the
/// outdoor sun/moon directional light: crisp at high noon (`0.018`), softer and more velvety
/// at low golden-hour elevations (`0.032`), a smoothstep of the elevation's sine from 0.18 to
/// 0.70 [design: look choices of ours, fitted by picture; docs/design/graphics-enhanced.md
/// §3.25]. Returns `None` outside Physical lighting so Default/Enhanced shadow filtering
/// stays bit-identical.
pub(crate) fn physical_sun_pcss_size(sun_y: f32, physical: bool) -> Option<f32> {
    if !physical {
        return None;
    }
    let elev = sun_y.abs().clamp(0.0, 1.0);
    let t = smoothstep(0.18, 0.70, elev);
    Some(0.032 + (0.018 - 0.032) * t)
}

/// The outdoor sun (or moon) light's illuminance for a direction toward the sun of height
/// `sun_y` (Bevy y), from `full` (the light at full strength before the sun/moon share),
/// under Physical lighting (`physical`, with its gain) or display lighting: [`aim_sun`] gives
/// it to the light, [`update_sky`] publishes the display one ([`DisplayLights`]).
pub(crate) fn sun_illuminance(sun_y: f32, full: f32, moon_mult: f32, physical: bool) -> f32 {
    // Fade out while the sun (or moon) is within HORIZON_FADE of the horizon, so the
    // switch between the two does not flip shadows at full strength [interim]. `full` is
    // scaled by the image space's Sunlight Dimmer against the Mojave's (the Big MT's sun
    // is about twice it, Dead Money's West Town's under half) [hypothesis].
    // When `MoonlightNVSE.ini` is absent or disabled `moon_mult` is 1.0 and nighttime
    // illuminance stays bit-for-bit identical to vanilla.
    // Physical lighting's gain, by the same test of the sun's height as the share's below
    // (`SkyState::physical_directional_gain` repeats it for the reflection cube).
    let gain = if physical { physical_directional_gain(false, sun_y >= 0.0) } else { 1.0 };
    let share = if sun_y >= 0.0 {
        SUN_SHARE * gain
    } else {
        let moon = MOON_SHARE * gain;
        if moon_mult == 1.0 { moon } else { moon * moon_mult }
    };
    full * (sun_y.abs() / HORIZON_FADE.sin()).min(1.0) * share
}

/// The direction towards an interior's directional light, in game axes, from its XCLL
/// (or lighting template) rotation in degrees: `xy` an azimuth about z, `z` a pitch,
/// together the direction the light shines in (270 straight down) [hypothesis, world.md
/// §8 "Interior cells"; observer-checks 101].
pub fn interior_light_from(xy: i32, z: i32) -> Vec3 {
    let (az, el) = ((xy as f32).to_radians(), (z as f32).to_radians());
    -Vec3::new(az.sin() * el.cos(), az.cos() * el.cos(), el.sin())
}

/// Whether a record's plugin is the base game or one of its add-ons
/// (`crate::reports::OFFICIAL_PLUGINS`, by file name whatever its case). Their data is
/// the game's as shipped: FalloutNV.esm's NVWastelandClearNight names
/// `sky\NVWastelandStarfieldSky.dds` for its first cloud layer and no base archive has
/// it [observed: world.md, "Stars and moon"; `missing_asset` from 25 of 43 installs,
/// issue #2408], so a file such a record names and nobody has is not reported as missing.
fn official_plugin(name: Option<&str>) -> bool {
    name.is_some_and(|n| crate::reports::OFFICIAL_PLUGINS.iter().any(|o| o.eq_ignore_ascii_case(n)))
}

#[cfg(test)]
#[path = "sky_weather_percent_tests.rs"]
mod weather_percent_tests;

#[cfg(test)]
#[path = "sky_lighting_session_tests.rs"]
mod session_lighting_tests;

#[cfg(test)]
#[path = "cartographer_live_tests.rs"]
pub(crate) mod cartographer_live_tests;

#[cfg(test)]
pub(crate) fn authored_session_sky() -> SkyState {
    session_lighting_tests::sky()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Issue #5340: the cloud layers sort in their bias order whatever way the camera
    /// looks, though their shapes' centres differ (a cap overhead, a ring at the horizon),
    /// as Bevy sorts them: the view depth of the bounding box's centre plus the bias.
    #[test]
    fn cloud_layers_sort_by_their_bias_at_any_pitch() {
        use bevy::camera::primitives::MeshAabb;
        let shape = |positions: Vec<[f32; 3]>| {
            let n = positions.len();
            SkyShape { texture: None, alpha_texture: false, positions, colors: vec![[1.0; 4]; n], uv: vec![[0.0; 2]; n], indices: vec![0, 1, 2] }
        };
        // Game space, z up: a cap 250 to 300 units up, a ring about the horizon.
        let cap = shape(vec![[-200.0, -200.0, 250.0], [200.0, 200.0, 250.0], [0.0, 0.0, 300.0], [200.0, -200.0, 260.0]]);
        let ring = shape(vec![[-440.0, 0.0, -10.0], [440.0, 0.0, 30.0], [0.0, 440.0, 0.0], [0.0, -440.0, 20.0]]);
        let t = sky_transform(Vec3::new(1.0e5, 2.0e3, -3.0e4)).with_scale(Vec3::splat(DOME_RADIUS / NIF_SKY_RADIUS * CLOUD_INSET));
        let key = |m: &Mesh, bias: f32, pitch: f32, yaw: f32| {
            let centre = t.compute_affine().transform_point3(m.get_aabb().unwrap().center.into());
            let cam = Transform::from_translation(t.translation).with_rotation(Quat::from_euler(EulerRot::YXZ, yaw, pitch, 0.0));
            (cam.compute_affine().inverse().transform_point3(centre)).z + bias
        };
        let (b_cap, b_ring) = (SKY_SORT_BIAS, SKY_SORT_BIAS + 2.0);
        let mut swapped_before = false;
        for p in -40..=40 {
            for y in 0..8 {
                let (pitch, yaw) = ((p as f32 * 2.0).to_radians(), (y as f32 * 45.0).to_radians());
                let (cap_m, ring_m) = (sorted_sky_mesh(&cap, vec![[1.0; 4]; 4]), sorted_sky_mesh(&ring, vec![[1.0; 4]; 4]));
                assert!(key(&cap_m, b_cap, pitch, yaw) < key(&ring_m, b_ring, pitch, yaw), "pitch {p}, yaw {y}");
                let (cap_m, ring_m) = (sky_mesh(&cap, vec![[1.0; 4]; 4]), sky_mesh(&ring, vec![[1.0; 4]; 4]));
                swapped_before |= key(&cap_m, b_cap, pitch, yaw) > key(&ring_m, b_ring, pitch, yaw);
            }
        }
        assert!(swapped_before, "the shapes' own centres reorder the layers with the pitch");
        // The bounds still hold the whole shape.
        let aabb = sorted_sky_mesh(&ring, vec![[1.0; 4]; 4]).get_aabb().unwrap();
        assert!(ring.positions.iter().all(|p| Vec3::from_array(*p).abs().cmple(Vec3::from(aabb.half_extents) + 1e-3).all()));
    }

    /// Issue #8371: the sky's sort bias orders the draws and stays out of the depth buffer. The
    /// pipelines are the ones the renderer builds (the mesh pipeline, then the whole sky
    /// material's `specialize`), on wgpu's no-op device.
    #[test]
    fn the_sky_sort_bias_is_not_a_depth_bias() {
        use bevy::mesh::MeshVertexBufferLayouts;
        use bevy::pbr::{MaterialPipeline, MaterialPipelineKey, MeshLayouts, MeshPipeline, MeshPipelineKey, MeshPipelineViewLayouts};
        use bevy::render::render_resource::{AsBindGroup, BufferBindingType, CompareFunction, SpecializedMeshPipeline};
        use bevy::render::renderer::{RenderAdapter, RenderDevice};
        use bevy::tasks::block_on;
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::NOOP,
            flags: wgpu::InstanceFlags::default(),
            memory_budget_thresholds: default(),
            display: None,
            backend_options: wgpu::BackendOptions { noop: wgpu::NoopBackendOptions { enable: true, ..default() }, ..default() },
        });
        let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).expect("the no-op adapter");
        let (device, _queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor { required_limits: adapter.limits(), ..default() })).expect("the no-op device");
        let mut world = World::new();
        world.insert_resource(RenderDevice::from(device));
        world.insert_resource(RenderAdapter::new(adapter));
        world.run_system_cached(bevy::pbr::init_mesh_pipeline_view_layouts).expect("the layouts");
        let mesh_pipeline = MeshPipeline {
            view_layouts: world.resource::<MeshPipelineViewLayouts>().clone(),
            clustered_forward_buffer_binding_type: BufferBindingType::Storage { read_only: true },
            mesh_layouts: MeshLayouts::new(world.resource::<RenderDevice>(), world.resource::<RenderAdapter>()),
            shader: Handle::default(),
            per_object_buffer_batch_size: None,
            binding_arrays_are_usable: false,
            clustered_decals_are_usable: false,
            skins_use_uniform_buffers: false,
            metadata_use_uniform_buffers: false,
        };
        let quad = Mesh::from(Rectangle::new(1.0, 1.0));
        let layout = quad.get_mesh_vertex_buffer_layout(&mut MeshVertexBufferLayouts::default());
        let mesh_key = MeshPipelineKey::BLEND_ALPHA | MeshPipelineKey::from_primitive_topology_and_strip_index(PrimitiveTopology::TriangleList, None);
        let pipeline = MaterialPipeline { mesh_pipeline };
        let new = || pipeline.mesh_pipeline.specialize(mesh_key, &layout).expect("the mesh pipeline");

        let part = |alpha_mode, bias: f32| sky_material(StandardMaterial { alpha_mode, depth_bias: SKY_SORT_BIAS + bias, ..default() }, 0.0);
        // The stars, the moon, then the cloud layers in both sets.
        let mut parts = vec![(part(AlphaMode::Add, -30.0), -30.0), (moon_material(), -20.0)];
        parts.extend((0..8).map(|i| (part(AlphaMode::Blend, i as f32), i as f32)));
        for (m, bias) in parts {
            // What the plain material would give: the sort bias as the depth bias.
            let mut plain = new();
            let key = MaterialPipelineKey { mesh_key, bind_group_data: m.base.bind_group_data() };
            <StandardMaterial as Material>::specialize(&pipeline, &mut plain, &layout, key).expect("the plain material");
            assert_eq!(plain.depth_stencil.expect("a depth state").bias.constant, (SKY_SORT_BIAS + bias) as i32);

            let mut sky = new();
            let key = MaterialPipelineKey { mesh_key, bind_group_data: m.bind_group_data() };
            <SkyMaterial as Material>::specialize(&pipeline, &mut sky, &layout, key).expect("the sky material");
            let depth = sky.depth_stencil.expect("a depth state");
            assert_eq!(depth.bias, default(), "sky part at {bias}");
            assert_eq!(depth.depth_compare, Some(CompareFunction::GreaterEqual), "nearer than the dome still passes");
            assert_eq!(depth.depth_write_enabled, Some(false));

            // The sort key keeps it, and with it the sky's place before the world.
            assert_eq!(Material::depth_bias(&m), SKY_SORT_BIAS + bias);
            assert!(sorts_with_sky(Material::depth_bias(&m)));
        }
    }

    /// Issue #2408: the base game's and its add-ons' weathers may name a cloud texture
    /// no archive has without a warning; a mod's weather, or one of no known file, may not.
    #[test]
    fn the_fair_sun_grows_as_it_sinks_and_has_a_disc() {
        let d = FairSun::parse("");
        assert_eq!(d, FairSun::DEFAULT);
        assert_eq!(d.at(40.0), [FAIR_SUN_SIZE_DEG, FAIR_GLARE_SIZE_DEG, FAIR_GLARE_GAIN]);
        assert_eq!(d.at(FAIR_SUN_LOW_FROM), d.at(90.0));
        for e in [FAIR_SUN_LOW_TO, 3.0, -5.0] {
            assert_eq!(d.at(e), [SUN_SIZE_DEG, FAIR_GLARE_SIZE_DEG, FAIR_GLARE_GAIN]);
        }
        let mut last = d.at(-5.0)[0];
        for e in 0..60 {
            let size = d.at(e as f32)[0];
            assert!(size <= last && (FAIR_SUN_SIZE_DEG..=SUN_SIZE_DEG).contains(&size), "{e}");
            last = size;
        }
        // The disc is as wide as asked whatever the halo's size; none at no weight, so a sky
        // that is not the fair volume sky keeps the texture's own sun.
        for size in [FAIR_SUN_SIZE_DEG, 15.0, SUN_SIZE_DEG] {
            assert_eq!(d.disc_light(size, 0.0), Vec4::ZERO);
            let l = d.disc_light(size, 1.0);
            let drawn = 2.0 * (l.x * 2.0 * SUN_MIDDLE_UV * (size / 2.0).to_radians().tan()).atan().to_degrees();
            assert!((drawn - FAIR_DISC_DEG).abs() < 1e-4 && (l.z - FAIR_HALO).abs() < 1e-6, "{size} {l}");
            // What the shader draws is inside the texture, before its warp ends (sky.wesl).
            assert!(l.x > 1.0 && l.x * l.y * 1.2 < (l.x * l.y * 4.0).min(0.48), "{size} {l}");
        }
        let f = FairSun::parse("size=11,gain=1,lowsize=20,from=20,to=8,glare=NaN,junk,disc=0");
        assert_eq!(f.at(30.0), [11.0, FAIR_GLARE_SIZE_DEG, 1.0]);
        assert_eq!(f.at(8.0), [20.0, FAIR_GLARE_SIZE_DEG, 1.0]);
        let mid = f.at(14.0)[0];
        assert!((mid - 15.5).abs() < 1e-3, "{mid}");
        assert_eq!(f.disc_light(11.0, 1.0), Vec4::ZERO);
    }

    /// The disc's warp (sky.wesl `sun_texel`, the same numbers): the radius read rises with the
    /// radius drawn, so no part of the texture is drawn twice, and is the texture's own outside.
    #[test]
    fn the_sun_discs_warp_never_folds() {
        for size in [FAIR_SUN_SIZE_DEG, 15.0, SUN_SIZE_DEG] {
            let l = FairSun::DEFAULT.disc_light(size, 1.0);
            let edge = l.x * l.y;
            let read = |r: f32| r * (1.0 / l.x + (1.0 - 1.0 / l.x) * smoothstep(edge * 1.2, (edge * 4.0).min(0.48), r));
            let mut last = 0.0;
            for i in 1..=500 {
                let r = i as f32 * 0.001;
                assert!(read(r) > last, "{size} {r}");
                last = read(r);
            }
            assert!((read(edge) - l.y).abs() < 1e-5 && (read(0.5) - 0.5).abs() < 1e-5);
        }
        let wesl = include_str!("sky.wesl");
        assert!(wesl.contains("smoothstep(edge * 1.2, min(edge * 4.0, 0.48), r)"));
    }

    #[test]
    fn only_the_games_own_plugins_are_excused_a_missing_cloud_texture() {
        for name in ["FalloutNV.esm", "falloutnv.esm", "DeadMoney.esm", "GunRunnersArsenal.esm", "CaravanPack.esm"] {
            assert!(official_plugin(Some(name)), "{name}");
        }
        for name in [Some("MyWeatherMod.esp"), Some("FalloutNV.esm.bak"), Some("TaleOfTwoWastelands.esm"), None] {
            assert!(!official_plugin(name), "{name:?}");
        }
    }

    /// The common template pitch (z = 270) puts the light straight overhead, and the Gas
    /// Station's (xy 180, z 250, #1645) puts it high above, not below the floor.
    #[test]
    fn interior_light_comes_from_above() {
        let overhead = interior_light_from(0, 270);
        assert!((overhead - Vec3::Z).length() < 1e-5, "{overhead:?}");
        let gas_station = interior_light_from(180, 250);
        assert!(gas_station.z > 0.9, "{gas_station:?}");
        assert!((gas_station.length() - 1.0).abs() < 1e-5);
        // In Bevy's axes (y up) the light shines downwards.
        let from = game_to_bevy().rotation * gas_station;
        let shines = Transform::IDENTITY.looking_to(-from, Vec3::Y).forward();
        assert!(shines.y < -0.9, "{shines:?}");
    }

    /// The rolls made once a sky that started on `sky_day` follows a restored game on day
    /// 25, half a game minute on from the save's noon, with a saved weather its list holds
    /// and a volatility that rolls at every whole hour passed.
    fn rolls_following_the_restored_game(sky_day: f32) -> u64 {
        const SAVED: u32 = 1;
        let weather = |id| Weather { form_id: id, ..Default::default() };
        let choice = |id| Choice { weather: weather(id), chance: 100, global: None };
        let mut sky = SkyState {
            climate: Climate { volatility: 255, ..Default::default() },
            weather: weather(SAVED),
            hour: 12.0,
            fog_override: None,
            interior: None,
            interior_grade: None,
            shadows: false,
            shadow_distance: DEFAULT_SHADOW_DISTANCE,
            shadow_reach: 1.0,
            shadow_layout: CascadeLayout::Quality,
            no_interior_sun_shadows: false,
            grade: true,
            time_scale: 0.0,
            clock_running: false,
            days_passed: sky_day,
            keep_once: false,
            prev: None,
            fade: 1.0,
            look: Look::default(),
            choices: vec![choice(SAVED), choice(2)],
            image_space: None,
            world_image_space_id: None,
            weather_fog_overrides: HashMap::new(),
            weather_visual_overrides: WeatherVisualOverrides::default(),
            adapters: HashMap::new(),
            changed: true,
            script: None,
            pinned: false,
            regions: Vec::new(),
            source: None,
            placed: false,
            region_cell: None,
            clock_seen: false,
            sun_hour: None,
            day_clock: None,
            smooth_fade: false,
            stretch_ready: false,
            game_time_scale: None,
            instant_changes: 0,
            clock_ahead: 0.0,
            rolled_for: None,
            pick: SAVED,
            rolls: 0,
            rng: DEFAULT_WEATHER_SEED,
            hour_index: None,
            days_at_step: None,
            live_globals: HashMap::new(),
            resume: Some(SAVED),
            flash: [0.0; 3],
            script_wind: None,
            moon_textures: Default::default(),
            lightning_request: false,
            moonlight: None,
            cloud_upgrade: None,
            display_lights: DisplayLights::default(),
            codemod_override: None,
            preview_clock: None,
        };
        sky.place(Some(None), false);
        assert_eq!((sky.rolls, sky.pick), (0, SAVED), "the first look keeps the saved weather");
        sky.follow_game_clock(12.0 + 1.0 / 60.0, 25.375);
        assert_eq!(sky.days_passed, 25.0);
        sky.rolls
    }

    #[test]
    fn a_sky_on_the_games_day_rolls_nothing_following_it() {
        assert_eq!(rolls_following_the_restored_game(25.0), 0);
        // On the plugins' day it counts the days between as hours passed (#1607).
        assert_eq!(rolls_following_the_restored_game(5.0), 1);
        // Ahead of the game: a step back, no roll.
        assert_eq!(rolls_following_the_restored_game(30.0), 0);
    }

    const HELD: u32 = 9;
    const LISTED: u32 = 1;
    const GATED: u32 = 2;
    const GATE: u32 = 77;

    /// A sky as the start makes it for a save showing `HELD`, which no list holds; the
    /// list's other entry waits for global `GATE`.
    fn sky_started_on_held() -> SkyState {
        let weather = |id| Weather { form_id: id, edid: Some(format!("W{id}")), ..Default::default() };
        let gate = Gate { id: GATE, edid: None, stored: Some(0.0) };
        SkyState {
            climate: Climate::default(),
            weather: weather(HELD),
            hour: 12.0,
            fog_override: None,
            interior: None,
            interior_grade: None,
            shadows: false,
            shadow_distance: DEFAULT_SHADOW_DISTANCE,
            shadow_reach: 1.0,
            shadow_layout: CascadeLayout::Quality,
            no_interior_sun_shadows: false,
            grade: true,
            time_scale: 0.0,
            clock_running: false,
            days_passed: 25.0,
            keep_once: false,
            prev: None,
            fade: 1.0,
            look: Look::default(),
            choices: vec![Choice { weather: weather(LISTED), chance: 100, global: None }, Choice { weather: weather(GATED), chance: 100, global: Some(gate) }],
            image_space: None,
            world_image_space_id: None,
            weather_fog_overrides: HashMap::new(),
            weather_visual_overrides: WeatherVisualOverrides::default(),
            adapters: HashMap::new(),
            changed: true,
            script: None,
            pinned: false,
            regions: Vec::new(),
            source: None,
            placed: false,
            region_cell: None,
            clock_seen: false,
            sun_hour: None,
            day_clock: None,
            smooth_fade: false,
            stretch_ready: false,
            game_time_scale: None,
            instant_changes: 0,
            clock_ahead: 0.0,
            rolled_for: None,
            pick: HELD,
            rolls: 0,
            rng: DEFAULT_WEATHER_SEED,
            hour_index: None,
            days_at_step: None,
            live_globals: HashMap::new(),
            resume: Some(HELD),
            flash: [0.0; 3],
            script_wind: None,
            moon_textures: Default::default(),
            lightning_request: false,
            moonlight: None,
            cloud_upgrade: None,
            display_lights: DisplayLights::default(),
            codemod_override: None,
            preview_clock: None,
        }
    }

    // Synthetic region and weather fixtures [design, #2531; no game data].
    fn region_test_sky() -> (SkyState, Vec<RegionWeather>) {
        let mut sky = sky_started_on_held();
        sky.clock_seen = true;
        let region = RegionWeather {
            form_id: 3,
            edid: Some("TestRegion".into()),
            world: Some(11),
            areas: vec![vec![[100.0, 100.0], [200.0, 100.0], [200.0, 200.0], [100.0, 200.0]]],
            flags: fnv_world::sky::REGION_WEATHER_OVERRIDE,
            ..Default::default()
        };
        sky.regions = vec![RegionList {
            region: region.clone(),
            choices: vec![Choice { weather: Weather { form_id: 4, ..Default::default() }, chance: 100, global: None }],
        }];
        (sky, vec![region])
    }

    /// A region whose only weather waits for a global that is 0 (e.g. Desert Natural
    /// Weathers' `WeatherMegaton`) gives way to the climate: the save's held weather is
    /// rolled away, not kept for good (`SkyState::followed_source`).
    #[test]
    fn weather_region_with_every_weather_closed_follows_the_climate() {
        let (mut sky, mut regions) = region_test_sky();
        let gate = Gate { id: GATE, edid: None, stored: Some(0.0) };
        sky.regions[0].choices = vec![Choice { weather: Weather { form_id: 4, ..Default::default() }, chance: 0, global: Some(gate) }];
        regions[0].weathers.clear();
        sky.place_outdoors(&regions, 11, 150.0, 150.0);
        assert_eq!(sky.weather.form_id, LISTED, "the climate's weather, not the held one");
    }

    #[test]
    fn weather_region_holds_across_outline_until_cell_entry() {
        let (mut sky, regions) = region_test_sky();
        sky.place_outdoors(&regions, 11, 150.0, 150.0);
        assert_eq!((sky.region(), sky.weather.form_id, sky.fade), (Some("TestRegion"), 4, 1.0));
        assert!(sky.prev.is_none());
        let rolls = sky.rolls;
        let rng = sky.rng;
        sky.place_outdoors(&regions, 11, 250.0, 150.0);
        assert_eq!((sky.region(), sky.weather.form_id, sky.rolls, sky.rng), (Some("TestRegion"), 4, rolls, rng));
        sky.place_outdoors(&regions, 11, 4096.0, 150.0);
        assert_eq!((sky.region(), sky.weather.form_id, sky.rolls), (None, LISTED, rolls + 1));
        assert_eq!(sky.prev.as_ref().map(|w| w.form_id), Some(4));
        assert_eq!(sky.fade, 0.0);

        sky.place_outdoors(&regions, 11, 300.0, 150.0);
        sky.place_outdoors(&regions, 11, 150.0, 150.0);
        assert_eq!((sky.region(), sky.weather.form_id, sky.rolls), (None, LISTED, rolls + 1));
    }

    #[test]
    fn weather_region_cell_entry_inside_outline_fades_on_either_axis() {
        for axis in 0..2 {
            let (mut sky, mut regions) = region_test_sky();
            for point in &mut regions[0].areas[0] {
                point[axis] -= 150.0;
            }
            let mut at = [150.0, 150.0];
            at[axis] = -100.0;
            sky.place_outdoors(&regions, 11, at[0], at[1]);
            assert_eq!(sky.weather.form_id, LISTED);
            let rolls = sky.rolls;
            at[axis] = -25.0;
            sky.place_outdoors(&regions, 11, at[0], at[1]);
            assert_eq!((sky.region(), sky.rolls), (None, rolls));
            at[axis] = 0.0;
            sky.place_outdoors(&regions, 11, at[0], at[1]);
            assert_eq!((sky.region(), sky.weather.form_id, sky.rolls), (Some("TestRegion"), 4, rolls + 1));
            assert_eq!(sky.prev.as_ref().map(|w| w.form_id), Some(LISTED));
            assert_eq!(sky.fade, 0.0);
        }
    }

    // Synthetic equivalent of with_climate's fresh state and retained start weather
    // [design, #2531; SkyState::with_climate, worldspace::script_sky].
    fn climate_rebuild_test_sky(from: &SkyState) -> SkyState {
        let (mut sky, _) = region_test_sky();
        sky.climate.form_id = 12;
        sky.choices = vec![Choice { weather: Weather { form_id: 5, ..Default::default() }, chance: 100, global: None }];
        sky.weather = from.weather.clone();
        sky.pick = from.weather.form_id;
        sky.resume = Some(from.weather.form_id);
        sky.rng = from.rng;
        sky
    }

    #[test]
    fn weather_region_climate_rebuild_keeps_sample_outside_outline() {
        let (mut sky, regions) = region_test_sky();
        sky.place_outdoors(&regions, 11, 150.0, 150.0);
        sky.place_outdoors(&regions, 11, 250.0, 150.0);
        let mut rebuilt = climate_rebuild_test_sky(&sky);
        // A rebuilt list may have a different order [design: synthetic fixture].
        rebuilt.regions.insert(0, RegionList { region: RegionWeather { form_id: 13, ..Default::default() }, choices: Vec::new() });
        crate::worldspace::carry_climate_sky(&sky, &mut rebuilt, |_| None);
        assert_eq!(rebuilt.source, Some(1));
        assert!(rebuilt.placed);
        assert_eq!(rebuilt.region_cell, sky.region_cell);
        rebuilt.place_outdoors(&regions, 11, 250.0, 150.0);
        rebuilt.set_hour(12.1, false);
        assert_eq!((rebuilt.region(), rebuilt.weather.form_id, rebuilt.rolls, rebuilt.rng), (Some("TestRegion"), 4, 0, sky.rng));
        assert!(rebuilt.prev.is_none());
        assert_eq!(rebuilt.fade, 1.0);

        rebuilt.place_outdoors(&regions, 11, 4096.0, 150.0);
        assert_eq!((rebuilt.region(), rebuilt.weather.form_id, rebuilt.rolls), (None, 5, 1));
        assert_eq!(rebuilt.prev.as_ref().map(|w| w.form_id), Some(4));
        assert_eq!(rebuilt.fade, 0.0);
    }

    #[test]
    fn weather_region_climate_rebuild_seeds_current_gates_before_selecting() {
        for previous_value in [None, Some(0.0), Some(1.0)] {
            let gated_region = |sky: &mut SkyState| {
                sky.regions[0].choices.push(Choice {
                    weather: Weather { form_id: GATED, ..Default::default() },
                    chance: 100,
                    global: Some(Gate { id: GATE, edid: None, stored: Some(0.0) }),
                });
            };
            let (mut sky, regions) = region_test_sky();
            gated_region(&mut sky);
            sky.set_live_global(GATE, 1.0);
            sky.place_outdoors(&regions, 11, 150.0, 150.0);
            assert_eq!(sky.weather.form_id, GATED);
            // The old cache may lag a script's current gate [design: synthetic fixture].
            sky.live_globals = previous_value.map(|v| (GATE, v)).into_iter().collect();
            let mut rebuilt = climate_rebuild_test_sky(&sky);
            gated_region(&mut rebuilt);
            crate::worldspace::carry_climate_sky(&sky, &mut rebuilt, |id| {
                assert_eq!(id, GATE);
                Some(1.0)
            });
            let assert_retained = |s: &SkyState| {
                assert_eq!((s.region(), s.weather.form_id, s.pick), (Some("TestRegion"), GATED, GATED));
                assert_eq!((s.rolls, s.rng), (0, sky.rng), "previous gate: {previous_value:?}");
                assert!(s.prev.is_none());
                assert_eq!(s.fade, 1.0);
            };
            assert_retained(&rebuilt);
            rebuilt.set_live_global(GATE, 1.0);
            rebuilt.place_outdoors(&regions, 11, 250.0, 150.0);
            rebuilt.set_hour(12.1, false);
            assert_retained(&rebuilt);
        }
    }

    #[test]
    fn weather_region_climate_rebuild_keeps_sample_inside_outline() {
        let (mut sky, regions) = region_test_sky();
        sky.place_outdoors(&regions, 11, 250.0, 150.0);
        sky.place_outdoors(&regions, 11, 150.0, 150.0);
        let mut rebuilt = climate_rebuild_test_sky(&sky);
        crate::worldspace::carry_climate_sky(&sky, &mut rebuilt, |_| None);
        rebuilt.place_outdoors(&regions, 11, 150.0, 150.0);
        assert_eq!((rebuilt.region(), rebuilt.weather.form_id, rebuilt.rolls), (None, 5, 1));
        assert!(rebuilt.placed);
        assert_eq!(rebuilt.region_cell, sky.region_cell);
        assert!(rebuilt.prev.is_none());
        assert_eq!(rebuilt.fade, 1.0);
    }

    #[test]
    fn weather_region_climate_rebuild_preserves_travel_invalidation() {
        for travel_before_rebuild in [true, false] {
            let (mut sky, regions) = region_test_sky();
            sky.place_outdoors(&regions, 11, 150.0, 150.0);
            if travel_before_rebuild {
                sky.set_interior(None);
            }
            let mut rebuilt = climate_rebuild_test_sky(&sky);
            crate::worldspace::carry_climate_sky(&sky, &mut rebuilt, |_| None);
            if !travel_before_rebuild {
                rebuilt.set_interior(None);
            }
            assert!(rebuilt.region_cell.is_none());
            rebuilt.place_outdoors(&regions, 11, 250.0, 150.0);
            assert_eq!((rebuilt.region(), rebuilt.weather.form_id), (None, 5));
            assert!(rebuilt.prev.is_none());
            assert_eq!(rebuilt.fade, 1.0);
        }

        let (mut sky, regions) = region_test_sky();
        sky.place_outdoors(&regions, 11, 150.0, 150.0);
        let mut rebuilt = climate_rebuild_test_sky(&sky);
        crate::worldspace::carry_climate_sky(&sky, &mut rebuilt, |_| None);
        rebuilt.place_outdoors(&regions, 22, 150.0, 150.0);
        assert_eq!((rebuilt.region(), rebuilt.weather.form_id), (None, 5));
        assert!(rebuilt.prev.is_none());
        assert_eq!(rebuilt.fade, 1.0);
    }

    #[test]
    fn weather_region_same_cell_travel_rechecks_and_snaps() {
        let (mut sky, regions) = region_test_sky();
        sky.place_outdoors(&regions, 11, 150.0, 150.0);
        let rolls = sky.rolls;
        sky.set_interior(None);
        sky.place_outdoors(&regions, 11, 250.0, 150.0);
        assert_eq!((sky.region(), sky.weather.form_id, sky.rolls), (None, LISTED, rolls + 1));
        assert!(sky.prev.is_none());
        assert_eq!(sky.fade, 1.0);
        sky.set_interior(Some(Default::default()));
        sky.set_interior(None);
        sky.place_outdoors(&regions, 11, 150.0, 150.0);
        assert_eq!((sky.region(), sky.weather.form_id), (Some("TestRegion"), 4));
        assert!(sky.prev.is_none());
        assert_eq!(sky.fade, 1.0);
    }

    #[test]
    fn weather_region_world_change_rechecks_same_grid_and_snaps() {
        let (mut sky, regions) = region_test_sky();
        sky.place_outdoors(&regions, 11, 150.0, 150.0);
        sky.place_outdoors(&regions, 22, 150.0, 150.0);
        assert_eq!((sky.region(), sky.weather.form_id), (None, LISTED));
        assert!(sky.prev.is_none());
        assert_eq!(sky.fade, 1.0);
    }

    #[test]
    fn weather_region_negative_cell_entry_uses_floor() {
        let (mut sky, mut regions) = region_test_sky();
        for point in &mut regions[0].areas[0] {
            point[0] -= 300.0;
        }
        sky.place_outdoors(&regions, 11, -150.0, 150.0);
        sky.place_outdoors(&regions, 11, -0.5, 150.0);
        assert_eq!(sky.region(), Some("TestRegion"));
        sky.place_outdoors(&regions, 11, 0.0, 150.0);
        assert_eq!(sky.region(), None);
        assert_eq!(sky.fade, 0.0);
    }

    #[test]
    fn weather_region_travel_preserves_script_hold() {
        let (mut sky, regions) = region_test_sky();
        sky.restore_saved(&saved_held());
        sky.place_outdoors(&regions, 11, 150.0, 150.0);
        sky.set_interior(None);
        sky.place_outdoors(&regions, 11, 250.0, 150.0);
        assert_eq!((sky.weather.form_id, sky.pick), (HELD, LISTED));
        assert!(sky.script.is_some_and(|sw| sw.hold));
    }

    #[test]
    fn stepping_back_out_of_a_region_mid_fade_turns_the_fade_round() {
        const REGION: u32 = 500;
        const CAMP: u32 = 3;
        let mut sky = sky_started_on_held();
        sky.resume = None;
        sky.clock_seen = true;
        let camp = Weather { form_id: CAMP, edid: Some("Camp".into()), ..Default::default() };
        sky.regions = vec![RegionList {
            region: RegionWeather { form_id: REGION, ..Default::default() },
            choices: vec![Choice { weather: camp, chance: 100, global: None }],
        }];
        sky.place(Some(None), false);
        assert_eq!((sky.weather.form_id, sky.prev.as_ref().map(|p| p.form_id)), (LISTED, None));
        // Into the region: a fade from the climate's weather (30 s, a quarter game hour).
        sky.place(Some(Some(REGION)), false);
        assert_eq!((sky.weather.form_id, sky.prev.as_ref().map(|p| p.form_id), sky.fade), (CAMP, Some(LISTED), 0.0));
        sky.follow_game_clock(12.1, 25.0);
        assert!((sky.fade - 0.4).abs() < 1e-3, "{}", sky.fade);
        // Back out before it ends: the screen shows 40 % camp, and stays there to fade back
        // (it went to the whole camp look and faded from there).
        sky.place(Some(None), false);
        assert_eq!((sky.weather.form_id, sky.prev.as_ref().map(|p| p.form_id)), (LISTED, Some(CAMP)));
        assert!((sky.fade - 0.6).abs() < 1e-3, "{}", sky.fade);
        // A third weather mid-fade fades from the one showing more.
        sky.fade_to_for_test(Weather { form_id: 4, ..Default::default() }, false);
        assert_eq!((sky.weather.form_id, sky.prev.as_ref().map(|p| p.form_id), sky.fade), (4, Some(LISTED), 0.0));
        sky.fade = 0.3;
        sky.fade_to_for_test(Weather { form_id: 5, ..Default::default() }, false);
        assert_eq!((sky.weather.form_id, sky.prev.as_ref().map(|p| p.form_id), sky.fade), (5, Some(LISTED), 0.0));
    }

    /// A fade of a quarter game hour from noon, the sky just made at 12.0.
    fn fading_sky() -> SkyState {
        let mut sky = sky_started_on_held();
        sky.set_hour(12.0, true);
        let weather = Weather { form_id: 0x1234, trans_delta: Some(255), ..Default::default() };
        sky.script_weather(weather, [None; 6], false, true);
        sky
    }

    /// A weather of Trans Delta 0 is not at once: it fades over 0.01 game hours, 1.2 s at
    /// TimeScale 30 [observed: #5491].
    #[test]
    fn a_trans_delta_0_weather_fades_over_a_hundredth_of_an_hour() {
        let mut sky = sky_started_on_held();
        sky.set_hour(12.0, true);
        sky.script_weather(Weather { form_id: 0x1234, trans_delta: Some(0), ..Default::default() }, [None; 6], false, true);
        assert!(sky.prev.is_some());
        sky.advance_fade(0.005);
        assert!((sky.fade - 0.5).abs() < 1e-4, "{}", sky.fade);
        sky.advance_fade(0.005);
        assert!(sky.prev.is_none());
    }

    /// Real seconds a fade to a weather of Trans Delta `delta` takes at `time_scale` (game hours
    /// per real hour, 30 by default), the clock read every tenth of a second as `update_sky`
    /// reads it (so the answer is up to 0.1 s long).
    fn real_seconds_of_fade(delta: u8, time_scale: f32, stretched: bool) -> f32 {
        let mut sky = sky_started_on_held();
        sky.set_hour(12.0, true);
        sky.stretch_ready = stretched;
        sky.game_time_scale = Some(time_scale);
        sky.script_weather(Weather { form_id: 0x1234, trans_delta: Some(delta), ..Default::default() }, [None; 6], false, true);
        let dt = 0.1;
        let mut frames = 0u32;
        while sky.look.prev.is_some() {
            sky.advance_look(dt * time_scale / 3600.0);
            frames += 1;
            assert!(frames < 100_000, "the fade never ends");
        }
        frames as f32 * dt
    }

    /// #5492: while the volumetric clouds are drawn a faded change takes 90 real seconds more than
    /// the record's own length at the TimeScale in force: 91.2 s at Trans Delta 0 and 120 s at 255
    /// at TimeScale 30; at TimeScale 10 the record's 90 s plus 90; at 5 (some mods) 180 s plus 90,
    /// not twelve minutes.
    #[test]
    fn the_stretched_fade_takes_90_real_seconds_more() {
        let quick = Weather { trans_delta: Some(0), ..Default::default() };
        let slow = Weather { trans_delta: Some(255), ..Default::default() };
        assert!((fade_length_hours(&quick, None, true, 30.0) - 0.76).abs() < 1e-6);
        assert!((fade_length_hours(&slow, None, true, 30.0) - 1.0).abs() < 1e-6);
        assert!((fade_length_hours(&slow, None, true, 5.0) - 0.375).abs() < 1e-6);
        assert_eq!(fade_length_hours(&slow, None, false, 5.0), slow.transition_hours());
        assert_eq!(fade_length_hours(&slow, None, true, 0.0), slow.transition_hours(), "time standing still adds nothing");
        assert_eq!(fade_length_hours(&slow, None, true, f32::NAN), slow.transition_hours());
        // The answers are counted in tenths of a second: at most one tenth long.
        let near = |got: f32, want: f32| got >= want - 0.01 && got <= want + 0.15;
        for (delta, plain, stretched) in [(0u8, 1.2, 91.2), (255, 30.0, 120.0)] {
            let (p, s) = (real_seconds_of_fade(delta, 30.0, false), real_seconds_of_fade(delta, 30.0, true));
            assert!(near(p, plain), "{delta} plain: {p}");
            assert!(near(s, stretched), "{delta} stretched: {s}");
        }
        let s = real_seconds_of_fade(255, 10.0, true);
        assert!((s - 180.0).abs() < 0.3, "TimeScale 10: {s}");
        let p = real_seconds_of_fade(255, 10.0, false);
        assert!(near(p, 90.0), "{p}");
        let s = real_seconds_of_fade(255, 5.0, true);
        assert!((s - 270.0).abs() < 0.3, "TimeScale 5: {s}");
        let s = real_seconds_of_fade(0, 120.0, true);
        assert!(near(s, 90.3), "TimeScale 120: {s}");
    }

    /// #5492: a TimeScale change in a stretched fade keeps its fraction; the rest goes at the new
    /// length (the record's part by game time, the 90 s by real time).
    #[test]
    fn a_timescale_change_in_a_stretched_fade_keeps_its_fraction() {
        let mut sky = fading_sky();
        sky.look.stretched = true;
        sky.advance_look(0.5);
        assert!((sky.look.fade - 0.5).abs() < 1e-5, "half of the hour at TimeScale 30: {}", sky.look.fade);
        sky.game_time_scale = Some(5.0);
        sky.advance_look(0.0);
        assert!((sky.look.fade - 0.5).abs() < 1e-5, "the change alone: {}", sky.look.fade);
        // 0.375 game hours at TimeScale 5: a tenth of it is 0.0375 hours, 27 real seconds.
        sky.advance_look(0.0375);
        assert!((sky.look.fade - 0.6).abs() < 1e-5, "{}", sky.look.fade);
    }

    /// #5492: every step of the game's fade is main's, bit for bit, whatever is drawn: the fade
    /// plus the hours over the weather's own length, or over a script's override. With the volume
    /// not drawn the drawn fade takes the same steps, to the bit; stretched, only the drawn one is
    /// slower.
    #[test]
    fn a_fade_without_the_volume_advances_as_before_bit_for_bit() {
        for (override_secs, stretched) in [(None, false), (Some(10.0f32), false), (None, true), (Some(10.0), true)] {
            let mut sky = fading_sky();
            sky.weather_visual_overrides.transition_seconds = override_secs;
            sky.look.stretched = stretched;
            let mut expected = sky.fade;
            for hours in [0.0001f32, 0.0037, 1.0 / 120.0, 0.00002, 0.031, 0.002] {
                let length = override_secs.map_or_else(|| sky.weather.transition_hours(), |secs| secs * GAME_HOURS_PER_SECOND);
                expected = (expected + hours / length).min(1.0);
                sky.advance_fade(hours);
                sky.advance_look(hours);
                assert_eq!(sky.fade.to_bits(), expected.to_bits(), "the game's: {override_secs:?} {hours}");
                if stretched && override_secs.is_none() {
                    assert!(sky.look.fade < sky.fade, "the drawn one stretched: {} against {}", sky.look.fade, sky.fade);
                } else {
                    assert_eq!(sky.look.fade.to_bits(), expected.to_bits(), "the drawn one: {override_secs:?} {hours}");
                }
            }
        }
    }

    /// #5492: a script's SetWeatherTransitionTimeOverride is taken as it asked, the volume drawn
    /// or not: 10 s is half done after 5 s.
    #[test]
    fn a_scripts_transition_time_is_not_stretched() {
        for stretched in [false, true] {
            let mut sky = fading_sky();
            sky.look.stretched = stretched;
            sky.weather_visual_overrides.transition_seconds = Some(10.0);
            assert!((sky.look_fade_length_hours() - 10.0 * GAME_HOURS_PER_SECOND).abs() < 1e-9);
            sky.advance_look(5.0 * GAME_HOURS_PER_SECOND);
            assert!((sky.look.fade - 0.5).abs() < 1e-5, "{stretched}: {}", sky.look.fade);
        }
    }

    /// #5492: the stretch turned on or off in a fade (the row switched, the volume dropped) moves
    /// nothing by itself; the fade goes on from where it stood at the new rate.
    #[test]
    fn turning_the_stretch_in_a_fade_keeps_its_fraction() {
        let mut sky = fading_sky();
        sky.advance_look(0.1);
        assert!((sky.look.fade - 0.4).abs() < 1e-5);
        sky.look.stretched = true;
        sky.advance_look(0.0);
        assert!((sky.look.fade - 0.4).abs() < 1e-5, "the turn alone: {}", sky.look.fade);
        sky.advance_look(0.1);
        assert!((sky.look.fade - 0.5).abs() < 1e-5, "a tenth of an hour of the stretched hour: {}", sky.look.fade);
        sky.look.stretched = false;
        sky.advance_look(0.025);
        assert!((sky.look.fade - 0.6).abs() < 1e-5, "back to the quarter hour's rate: {}", sky.look.fade);
    }

    /// #5492: the instant paths stay instant under the stretch: ForceWeather, and a wait longer
    /// than the stretched fade (two game hours in one step) finishes a fade under way.
    #[test]
    fn instant_changes_stay_instant_under_the_stretch() {
        let mut sky = sky_started_on_held();
        sky.set_hour(12.0, true);
        sky.look.stretched = true;
        sky.script_weather(Weather { form_id: 0x1234, trans_delta: Some(255), ..Default::default() }, [None; 6], true, true);
        assert_eq!((sky.weather.form_id, sky.look.prev.is_none(), sky.look.fade), (0x1234, true, 1.0), "ForceWeather");
        let mut sky = fading_sky();
        sky.look.stretched = true;
        sky.follow_game_clock(14.0, 25.0);
        assert!(sky.look.prev.is_none(), "{}", sky.look.fade);
    }

    /// #5492: ForceWeather in a stretched drawn fade is at once on screen: to a third weather, and
    /// to the weather already fading in (whose game fade goes on, as main); both counted, so the
    /// clouds snap with the sky.
    #[test]
    fn force_weather_in_a_fade_ends_it_and_is_counted() {
        let mut sky = fading_sky();
        sky.look.stretched = true;
        sky.advance_look(0.3);
        let before = sky.instant_changes;
        sky.script_weather(Weather { form_id: 0x5678, trans_delta: Some(255), ..Default::default() }, [None; 6], true, true);
        assert_eq!((sky.weather.form_id, sky.look.prev.is_none(), sky.look.fade), (0x5678, true, 1.0), "a third weather");
        assert_eq!((sky.prev.is_none(), sky.fade), (true, 1.0), "the game's too");
        assert_eq!(sky.instant_changes, before + 1);
        let mut sky = fading_sky();
        sky.look.stretched = true;
        sky.advance_look(0.3);
        let before = sky.instant_changes;
        sky.script_weather(Weather { form_id: 0x1234, trans_delta: Some(255), ..Default::default() }, [None; 6], true, true);
        assert_eq!((sky.weather.form_id, sky.look.prev.is_none(), sky.look.fade), (0x1234, true, 1.0), "the weather fading in");
        assert!(sky.prev.is_some() && sky.fade == 0.0, "the game's fade goes on, as main: {}", sky.fade);
        assert_eq!(sky.instant_changes, before + 1);
        // Not stretched: as main, ForceWeather to the weather fading in leaves the fade running.
        let mut sky = fading_sky();
        sky.advance_look(0.1);
        let before = sky.instant_changes;
        sky.script_weather(Weather { form_id: 0x1234, trans_delta: Some(255), ..Default::default() }, [None; 6], true, true);
        assert!(sky.look.prev.is_some() && (sky.look.fade - 0.4).abs() < 1e-5 && sky.instant_changes == before, "not stretched: {}", sky.look.fade);
        // SetWeather (not at once) to the weather fading in changes nothing.
        let mut sky = fading_sky();
        sky.advance_look(0.1);
        sky.script_weather(Weather { form_id: 0x1234, trans_delta: Some(255), ..Default::default() }, [None; 6], false, true);
        assert!(sky.look.prev.is_some() && (sky.look.fade - 0.4).abs() < 1e-5);
    }

    /// #5492: skipped time (a wait, a fast travel) moves a stretched fade at the weather's own
    /// rate: a 30-minute trip ends a quarter-hour fade, a half-minute step of play is watched.
    /// A jump of 12 hours or more keeps main's rule (sky_weather_percent_tests
    /// `same_day_12h_jump_preserves_main_jump_behaviour_without_advancing_held_fade`): a held
    /// script's fade is neither advanced nor ended by it, stretched or not.
    #[test]
    fn waits_and_trips_end_a_fade_they_outlast() {
        let mut sky = fading_sky();
        sky.look.stretched = true;
        sky.follow_game_clock(12.5, 25.0);
        assert!(sky.look.prev.is_none() && sky.prev.is_none(), "a 30-minute trip: {}", sky.look.fade);
        let mut sky = fading_sky();
        sky.look.stretched = true;
        sky.follow_game_clock(12.004, 25.0);
        sky.follow_game_clock(12.009, 25.0);
        assert!((sky.look.fade - 0.009).abs() < 5e-5, "a half-minute step of play is watched, at the stretched rate: {}", sky.look.fade);
        assert!((sky.fade - 0.036).abs() < 5e-5, "the game's at the record's: {}", sky.fade);
        let mut sky = fading_sky();
        sky.look.stretched = true;
        assert!(sky.script.is_some_and(|s| s.hold));
        let held = sky.look.fade;
        sky.follow_game_clock(3.0, 25.0);
        assert!(sky.look.prev.is_some() && sky.look.fade == held, "a 15-hour jump leaves the held fade as main does: {}", sky.look.fade);
    }

    /// #5492: the skip threshold is 6 real seconds' worth at a fast TimeScale: at 120 a step of 0.1
    /// game hours (a 3 s hitch) is watched, at the stretched rate; at 30 it is a wait.
    #[test]
    fn a_hitch_at_a_fast_timescale_is_watched() {
        assert_eq!((fade_skip_hours(30.0), fade_skip_hours(5.0), fade_skip_hours(f32::NAN)), (FADE_SKIP_HOURS, FADE_SKIP_HOURS, FADE_SKIP_HOURS));
        assert!((fade_skip_hours(120.0) - 0.2).abs() < 1e-6);
        for (scale, skipped) in [(30.0f32, true), (120.0, false)] {
            let mut sky = fading_sky();
            sky.look.stretched = true;
            sky.game_time_scale = Some(scale);
            let before = sky.look.fade;
            sky.follow_game_clock(12.1, 25.0);
            let moved = sky.look.fade - before;
            let at_own_rate = 0.1 / sky.weather.transition_hours();
            assert_eq!((moved - at_own_rate).abs() < 1e-4, skipped, "TimeScale {scale}: moved {moved}");
        }
    }

    /// #5492: one moment for the drawn rain through a stretched fade: the precipitation drawn and
    /// the rain on the water from the weather's precipitation share; with the fade not stretched
    /// exactly as before (the ripples from the start). IsRaining is the game's, main's rule: true
    /// once the game's fade, the record's length, is over, which under the stretch is before the
    /// drawn rain has begun or long after [design, #5492: the pull request author's decisions,
    /// 15 Dec 2026, after the maintainer's decision on #8079].
    #[test]
    fn the_rain_begins_at_one_moment_under_the_stretch() {
        let mut sky = sky_started_on_held();
        sky.set_hour(12.0, true);
        sky.script_weather(Weather { form_id: 0x1234, rainy: true, trans_delta: Some(255), precipitation_fade: (51, 200), ..Default::default() }, [None; 6], false, true);
        sky.advance_look(0.025);
        assert!((sky.look.fade - 0.1).abs() < 1e-5);
        assert!(!sky.raining() && !sky.look.precipitation_begun() && sky.rain_on_water(), "not stretched: as before");
        sky.look.stretched = true;
        assert!(!sky.look.precipitation_begun() && !sky.rain_on_water(), "stretched, before the 51 / 255 share");
        sky.advance_look(0.15);
        assert!(sky.look.fade > 0.2 && sky.look.precipitation_begun() && sky.rain_on_water(), "stretched, past it: {}", sky.look.fade);
        assert!(!sky.raining(), "IsRaining: the game's fade is not over");
        sky.advance_fade(0.25);
        assert!(sky.prev.is_none() && sky.raining() && sky.look.prev.is_some(), "IsRaining at the game's fade's end, the drawn one under way");
        // Begun is begun to the fade's end: the stretch ended does not turn the drawn rain back.
        sky.look.stretched = false;
        assert!(sky.rain_on_water(), "latched");
        sky.advance_look(1.0);
        assert!(sky.look.precipitation_begun() && sky.raining());
        // A new fade finds its own moment: a stretched one from the start at a share of 0 at once.
        sky.stretch_ready = true;
        sky.script_weather(Weather { form_id: 0x5678, rainy: true, trans_delta: Some(255), precipitation_fade: (0, 200), ..Default::default() }, [None; 6], false, true);
        assert!(sky.look.stretched && sky.look.precipitation_begun() && sky.rain_on_water(), "share 0: begun at the start");
        assert!(!sky.raining(), "IsRaining waits for the game's fade, as main");
        // A third weather under a drawn fade of less than one half fades from 0x1234, whose rain
        // still falls to its end share (200 / 255, `look_outgoing_rain_falls`); the new weather's
        // own has not begun.
        sky.script_weather(Weather { form_id: 0x9ABC, rainy: true, trans_delta: Some(255), precipitation_fade: (128, 200), ..Default::default() }, [None; 6], false, true);
        assert!(!sky.look.precipitation_begun(), "a new fade clears the latch");
        assert!(sky.look_outgoing_rain_falls() && sky.rain_on_water(), "the outgoing rain still falls");
        sky.advance_look(0.6);
        assert!(sky.look.precipitation_begun() && sky.rain_on_water());
        sky.script_weather(Weather { form_id: 0x1234, rainy: true, trans_delta: Some(255), precipitation_fade: (220, 200), ..Default::default() }, [None; 6], false, true);
        assert!((sky.look.fade - 0.4).abs() < 1e-4, "{}", sky.look.fade);
        assert!(!sky.look.precipitation_begun(), "turned round (fade 0.4 of a share 0.86): not begun");
        assert!(sky.look_outgoing_rain_falls() && sky.rain_on_water(), "0x9ABC's rain falls to its 200 / 255");
        // Between the outgoing rain's end (0.78) and the incoming's beginning (0.86) no rain falls
        // (`weather_fx::fade_share_on` draws none there either).
        sky.advance_look(0.42);
        assert!(!sky.rain_on_water(), "between the shares: {}", sky.look.fade);
        sky.advance_look(0.08);
        assert!(sky.look.precipitation_begun() && sky.rain_on_water(), "past 0.86: {}", sky.look.fade);
    }

    /// #5492: a script's transition time is not lengthened, so its fade keeps main's rules though
    /// the stretch was decided: IsRaining at the end, the ripples from the start, and ForceWeather
    /// to the weather fading in leaves the fade going. The sky's own rule, the override set by hand
    /// before the weather; that the play loop puts a script's override of the same pass into the
    /// sky before its weather is taken is the real chain's test
    /// (cartographer_live_tests `a_scripts_override_and_weather_in_one_pass_keep_mains_rules_in_the_play_chain`).
    #[test]
    fn a_scripts_transition_time_keeps_the_rain_as_before() {
        let mut sky = sky_started_on_held();
        sky.set_hour(12.0, true);
        sky.weather_visual_overrides.transition_seconds = Some(10.0);
        sky.stretch_ready = true;
        let rain = Weather { form_id: 0x1234, rainy: true, trans_delta: Some(255), precipitation_fade: (0, 200), ..Default::default() };
        sky.script_weather(rain.clone(), [None; 6], false, true);
        assert!(sky.look.stretched && !sky.look_lengthened());
        assert!(!sky.raining() && !sky.look.precipitation_begun() && sky.rain_on_water(), "as before");
        sky.script_weather(rain, [None; 6], true, true);
        assert!(sky.look.prev.is_some() && sky.prev.is_some(), "ForceWeather to the weather fading in: both fades go on");
    }

    /// #5492: the drawn rain (the ripples, `rain_on_water`, as the precipitation drawn) under a
    /// stretched fade turned round and cut short by ForceWeather (the sequences a run can be
    /// compared against): no turn flaps it, ForceWeather settles it at once. IsRaining is the
    /// game's (main's rule), not moved by the drawn fade.
    #[test]
    fn the_rain_through_turns_and_force_weather_under_the_stretch() {
        let clear = || Weather { form_id: HELD, trans_delta: Some(255), ..Default::default() };
        let rain = || Weather { form_id: 0x1234, rainy: true, trans_delta: Some(255), precipitation_fade: (51, 200), ..Default::default() };
        let started = || {
            let mut sky = sky_started_on_held();
            sky.set_hour(12.0, true);
            sky.stretch_ready = true;
            sky
        };
        // Clear to rain, clear asked back at two thirds: the rain begun at 0.2 falls out to the
        // turned fade's 0.78.
        let mut sky = started();
        sky.script_weather(rain(), [None; 6], false, true);
        let length = sky.look_fade_length_hours();
        sky.advance_look(0.1 * length);
        assert!(sky.look.stretched && !sky.rain_on_water(), "before 51 / 255");
        sky.advance_look(0.57 * length);
        assert!(sky.rain_on_water(), "past it: {}", sky.look.fade);
        sky.script_weather(clear(), [None; 6], false, true);
        assert!(sky.look.stretched && (sky.look.fade - 0.33).abs() < 1e-4 && sky.rain_on_water(), "turned round: the rain falls out, {}", sky.look.fade);
        sky.advance_look(0.5 * length);
        assert!(!sky.rain_on_water(), "past 200 / 255: {}", sky.look.fade);
        // Rain to clear, rain asked back half way: true throughout.
        let mut sky = started();
        sky.script_weather(rain(), [None; 6], true, true);
        sky.script_weather(clear(), [None; 6], false, true);
        assert!(sky.look.stretched && sky.rain_on_water(), "the fade's start");
        sky.advance_look(0.5 * length);
        assert!(sky.rain_on_water(), "half way, short of 200 / 255");
        sky.script_weather(rain(), [None; 6], false, true);
        assert!(sky.look.precipitation_begun() && sky.rain_on_water(), "turned round at 0.5, past 51 / 255");
        sky.advance_look(length);
        assert!(sky.look.prev.is_none() && sky.rain_on_water());
        // ForceWeather in a fade to rain, before its share: raining at once.
        let mut sky = started();
        sky.script_weather(rain(), [None; 6], false, true);
        sky.advance_look(0.1 * length);
        assert!(!sky.rain_on_water());
        sky.script_weather(rain(), [None; 6], true, true);
        assert!(sky.look.prev.is_none() && sky.rain_on_water(), "ForceWeather to the weather fading in");
        assert!(sky.prev.is_some() && !sky.raining(), "IsRaining: the game's fade goes on, as main");
        // ForceWeather to clear in a fade from rain: dry at once.
        sky.script_weather(clear(), [None; 6], false, true);
        sky.advance_look(0.1 * length);
        assert!(sky.rain_on_water(), "the outgoing rain");
        sky.script_weather(Weather { form_id: 0x5678, trans_delta: Some(255), ..Default::default() }, [None; 6], true, true);
        assert!(sky.look.prev.is_none() && !sky.rain_on_water(), "ForceWeather to a third, dry weather");
    }

    /// #5492: rain to clear under a stretched fade: the drawn rain fading out and the ripples stop
    /// together at the rainy weather's precipitation "end fade out" share; not stretched, the
    /// ripples stop from the fade's start, as before. IsRaining (the game's) is false from the
    /// fade's start either way, as main.
    #[test]
    fn the_rain_ends_at_one_moment_under_the_stretch() {
        for stretched in [false, true] {
            let mut sky = sky_started_on_held();
            sky.set_hour(12.0, true);
            sky.script_weather(Weather { form_id: 0x1234, rainy: true, trans_delta: Some(255), precipitation_fade: (0, 200), ..Default::default() }, [None; 6], true, true);
            assert!(sky.raining());
            sky.stretch_ready = stretched;
            sky.script_weather(Weather { form_id: 0x5678, trans_delta: Some(255), ..Default::default() }, [None; 6], false, true);
            assert_eq!(sky.look.stretched, stretched);
            let length = sky.look_fade_length_hours();
            sky.advance_look(0.5 * length);
            assert_eq!((sky.raining(), sky.rain_on_water()), (false, stretched), "half way (the rain to 200 / 255), stretched {stretched}");
            sky.advance_look(0.4 * length);
            assert!(!sky.raining() && !sky.rain_on_water(), "past the share: {}", sky.look.fade);
        }
    }

    /// #5492: the fade's length in the log reads as seconds at a running TimeScale (the smoke
    /// scenario's words) and never as an infinite or not-a-number count with the clock stopped.
    #[test]
    fn the_fade_length_words_hold_at_timescale_0() {
        assert_eq!(fade_length_words(1.0, 30.0), "120.0 s at TimeScale 30");
        for scale in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            let words = fade_length_words(1.0, scale);
            assert!(!words.contains("inf") && !words.contains(" s at") && words.contains("stopped"), "{scale}: {words}");
        }
    }

    /// #5492: a sky made again in a fade (a door, a climate change) takes over the fade's
    /// cadence, stretch, TimeScale, logged length and count of instant changes, so it logs no
    /// false turn and snaps no clouds.
    #[test]
    fn a_rebuilt_sky_carries_the_stretch() {
        let mut sky = fading_sky();
        (sky.smooth_fade, sky.look.stretched, sky.game_time_scale) = (true, true, Some(10.0));
        sky.advance_look(0.01);
        sky.instant_changes = 7;
        let logged = sky.look.length_logged;
        assert_eq!(logged, Some(sky.look_fade_length_hours()), "logged at the first step");
        let mut next = sky_started_on_held();
        next.set_hour(sky.hour, true);
        next.carry_weather_from(&sky);
        assert_eq!((next.smooth_fade, next.look.stretched, next.game_time_scale, next.instant_changes), (true, true, Some(10.0), 7));
        assert_eq!((next.look.length_logged, next.look.fade), (logged, sky.look.fade));
    }

    /// #5492: a fade that ends at once without a ForceWeather is counted as a change at once, so
    /// the clouds snap with the sky: a sky made again that does not carry the fade (the weather
    /// system's, not a script's), which also leaves no stretch on a sky not fading, and the clock
    /// set at once with the fade's target the climate's pick. A sky with no fade counts nothing.
    #[test]
    fn a_fade_ended_at_once_is_counted_and_leaves_no_stretch() {
        let region_fade = || {
            let (mut sky, mut regions) = region_test_sky();
            for point in &mut regions[0].areas[0] {
                point[0] -= 150.0;
            }
            for x in [-100.0, -25.0, 0.0] {
                sky.place_outdoors(&regions, 11, x, 150.0);
            }
            assert_eq!((sky.weather.form_id, sky.look.prev.as_ref().map(|w| w.form_id)), (4, Some(LISTED)), "a region's fade");
            assert!(sky.script.is_none() && !sky.pinned, "the weather system's, no script's");
            sky.look.stretched = true;
            sky.instant_changes = 7;
            sky
        };
        // Made again (a door, a climate change) without the fade.
        let from = region_fade();
        let mut next = sky_started_on_held();
        next.carry_weather_from(&from);
        assert!(next.look.prev.is_none() && !next.look.stretched, "the fade and its stretch stay behind");
        assert_eq!(next.instant_changes, 8, "counted: the clouds snap to the new sky");
        let mut settled = sky_started_on_held();
        settled.instant_changes = 7;
        let mut next = sky_started_on_held();
        next.carry_weather_from(&settled);
        assert_eq!(next.instant_changes, 7, "no fade to leave behind: nothing counted");
        // The clock set at once, the fade's target the pick: ended at once, counted once.
        let mut sky = region_fade();
        sky.set_hour(sky.hour, true);
        assert!(sky.look.prev.is_none() && sky.look.fade == 1.0 && sky.prev.is_none() && sky.fade == 1.0);
        assert!(!sky.look.stretched, "no stretch left");
        assert_eq!(sky.instant_changes, 8);
        sky.set_hour(sky.hour, true);
        assert_eq!(sky.instant_changes, 8, "no fade under way: nothing counted");
    }

    /// The fade's cadence follows the row and the drawn volume; whether a fade is stretched is
    /// decided when it starts, from the row and the archetype march's readiness (not the march
    /// drawn, not the amount), and kept to its end; only the row switched off ends it (#5492).
    #[test]
    fn the_stretch_is_decided_when_a_fade_starts() {
        use crate::cloud_archetypes::CloudArchetypeReady;
        use crate::graphics::{Graphics, Preset};
        use crate::volumetric_clouds::CloudVolumeShown;
        let mut held = sky_started_on_held();
        held.set_hour(12.0, true);
        let mut app = App::new();
        app.insert_resource(Graphics { volumetric_clouds: true, ..Graphics::preset(Preset::Vanilla) })
            .insert_resource(CloudVolumeShown(false))
            .insert_resource(CloudArchetypeReady(true))
            .insert_resource(held)
            .add_systems(Update, fade_cadence);
        let flags = |app: &App| {
            let s = app.world().resource::<SkyState>();
            (s.smooth_fade, s.stretch_ready, s.look.stretched)
        };
        let start_fade = |app: &mut App, id: u32| {
            app.world_mut().resource_mut::<SkyState>().script_weather(Weather { form_id: id, trans_delta: Some(255), ..Default::default() }, [None; 6], false, true);
        };
        app.update();
        assert_eq!(flags(&app), (false, true, false), "ready with no volume drawn yet (an empty cover): a fade would be stretched");
        start_fade(&mut app, 0x1234);
        assert!(app.world().resource::<SkyState>().look.stretched, "the fade takes it at its start");
        // The volume drawn or not, the archetype march not ready (the amount at the cut, the
        // cover gone): the fade keeps its stretch.
        app.world_mut().resource_mut::<CloudVolumeShown>().0 = true;
        app.update();
        assert_eq!(flags(&app), (true, true, true));
        app.world_mut().resource_mut::<CloudArchetypeReady>().0 = false;
        app.world_mut().resource_mut::<CloudVolumeShown>().0 = false;
        app.update();
        assert_eq!(flags(&app), (false, false, true), "kept to the fade's end");
        // Turned round where it stands: kept; a fade from the start takes the readiness now.
        start_fade(&mut app, HELD);
        assert!(app.world().resource::<SkyState>().look.stretched, "turned round: kept");
        start_fade(&mut app, 0x5678);
        assert!(!app.world().resource::<SkyState>().look.stretched, "a new fade with the march not ready: not stretched");
        app.world_mut().resource_mut::<CloudArchetypeReady>().0 = true;
        app.update();
        assert!(!app.world().resource::<SkyState>().look.stretched, "nor turned on in it");
        // The row switched off ends a stretch in a fade.
        start_fade(&mut app, 0x9ABC);
        assert!(app.world().resource::<SkyState>().look.stretched);
        app.world_mut().resource_mut::<Graphics>().volumetric_clouds = false;
        app.update();
        assert_eq!(flags(&app), (false, false, false), "the row off");
        let s = app.world().resource::<SkyState>();
        assert!(s.look.catch_up.is_none() && s.look.prev == s.prev && s.look.fade == s.fade, "no clock in this world: caught up with the game's at once");
        // No archetype clouds at all (not Physical lighting): never ready.
        app.world_mut().resource_mut::<Graphics>().volumetric_clouds = true;
        app.world_mut().remove_resource::<CloudArchetypeReady>();
        app.world_mut().resource_mut::<CloudVolumeShown>().0 = true;
        app.update();
        assert_eq!(flags(&app), (true, false, false), "the refined march only: smooth, not stretched");
    }

    /// The game's fade of the sky with the graphics rows on (`on`) and of the one with them off
    /// (`off`) the same to the bit, the weather and IsRaining with it; and the drawn fade of `off`
    /// the game's to the bit, nothing of it stretched (#5492).
    fn lockstep(on: &SkyState, off: &SkyState, what: &str) {
        assert_eq!(on.prev, off.prev, "{what}: the game's outgoing weather");
        assert_eq!(on.fade.to_bits(), off.fade.to_bits(), "{what}: the game's fade, {} against {}", on.fade, off.fade);
        assert_eq!((on.weather.form_id, on.raining()), (off.weather.form_id, off.raining()), "{what}: the weather and IsRaining");
        let l = &off.look;
        assert_eq!(l.prev, off.prev, "{what}: rows off, the drawn outgoing weather");
        assert_eq!(l.fade.to_bits(), off.fade.to_bits(), "{what}: rows off, the drawn fade, {} against {}", l.fade, off.fade);
        assert!(!l.stretched && !l.latched && l.fade_given == 0.0 && l.catch_up.is_none(), "{what}: rows off, nothing stretched");
    }

    /// Two skies at noon, the Volumetric clouds row on, the volume drawn and the archetype march
    /// ready in the first (so a fade is stretched), the row off in the second, each in its own world
    /// with the real `fade_cadence`.
    fn lockstep_apps() -> (App, App) {
        use crate::cloud_archetypes::CloudArchetypeReady;
        use crate::graphics::{Graphics, Preset};
        use crate::volumetric_clouds::CloudVolumeShown;
        let app = |row: bool| {
            let mut held = sky_started_on_held();
            held.set_hour(12.0, true);
            let mut app = App::new();
            app.insert_resource(Graphics { volumetric_clouds: row, ..Graphics::preset(Preset::Vanilla) })
                .insert_resource(CloudVolumeShown(row))
                .insert_resource(CloudArchetypeReady(true))
                .insert_resource(held)
                .add_systems(Update, fade_cadence);
            app.update();
            app
        };
        (app(true), app(false))
    }

    /// One event on both skies, then [`lockstep`].
    fn both(apps: &mut (App, App), what: &str, event: impl Fn(&mut SkyState)) {
        event(&mut apps.0.world_mut().resource_mut::<SkyState>());
        event(&mut apps.1.world_mut().resource_mut::<SkyState>());
        lockstep(apps.0.world().resource::<SkyState>(), apps.1.world().resource::<SkyState>(), what);
    }

    /// `n` clock readings of play on both skies, 0.003 game hours apart (smooth readings between
    /// the half-minute steps while the volume is drawn, and the steps).
    fn watch_both(apps: &mut (App, App), hour: &mut f32, days: f32, n: u32, what: &str) {
        for k in 0..n {
            *hour += 0.003;
            let h = *hour;
            both(apps, &format!("{what}, reading {k}"), |s| s.follow_game_clock(h, days));
        }
    }

    /// #5492: the drawn fade ([`Look`]) stretches, the game's does not: through SetWeather, a turn,
    /// a third weather under and over half way, a script's transition time, TimeScale changes, a
    /// hitch, a wait, a whole-day wait, ForceWeather to a third weather and to the weather fading
    /// in, the row switched off in a fade, the time-lapse clock, a release, a rebuilt sky and a
    /// pilot's restore, the game's fade with the rows on is the one with them off to the bit after
    /// every event, and with the rows off the drawn fade is the game's to the bit [design, #5492:
    /// a graphics setting does not change what scripts see, the maintainer's decision of
    /// 15 Dec 2026].
    #[test]
    fn the_look_stretches_the_game_does_not() {
        let rainy = |id: u32, share: u8| Weather { form_id: id, edid: Some(format!("W{id:X}")), rainy: true, trans_delta: Some(255), precipitation_fade: (share, 200), ..Default::default() };
        let mut apps = lockstep_apps();
        let apps = &mut apps;
        let on = |apps: &(App, App)| apps.0.world().resource::<SkyState>().clone();
        let (mut hour, mut days) = (12.0f32, 25.0f32);
        lockstep(&on(apps), apps.1.world().resource::<SkyState>(), "made");
        // SetWeather, watched: the drawn fade stretched and smooth, the game's at the record's rate
        // in half-minute steps.
        both(apps, "SetWeather", |s| s.script_weather(rainy(0xA, 51), [None; 6], false, true));
        assert!(on(apps).look.stretched, "the row on: the drawn fade stretched");
        watch_both(apps, &mut hour, days, 12, "the first fade");
        let s = on(apps);
        assert!(s.look.prev.is_some() && s.look.fade < s.fade, "the drawn fade behind the game's: {} against {}", s.look.fade, s.fade);
        // Back to the weather fading out: each fade turned round where it stands.
        both(apps, "a turn", |s| {
            let back = s.prev.clone().expect("a fade under way");
            s.script_weather(back, [None; 6], false, true);
        });
        watch_both(apps, &mut hour, days, 4, "the turned fade");
        // A third weather under half way (from the weather fading out), its rain at once.
        both(apps, "a fixture under half way", |s| {
            let prev = s.prev.clone();
            s.set_fade_both(prev, 0.3);
        });
        both(apps, "a third weather under half way", |s| s.script_weather(rainy(0xC, 0), [None; 6], false, true));
        assert!(on(apps).look.latched, "the drawn rain latched at a share of 0");
        watch_both(apps, &mut hour, days, 3, "the third weather");
        both(apps, "a fixture over half way", |s| {
            let prev = s.prev.clone();
            s.set_fade_both(prev, 0.6);
        });
        both(apps, "a third weather over half way", |s| s.script_weather(rainy(0xD, 128), [None; 6], false, true));
        watch_both(apps, &mut hour, days, 3, "the fourth weather");
        // A script's transition time, then none again.
        both(apps, "a transition time", |s| s.weather_visual_overrides.transition_seconds = Some(10.0));
        watch_both(apps, &mut hour, days, 3, "at a script's length");
        both(apps, "no transition time", |s| s.weather_visual_overrides.transition_seconds = None);
        watch_both(apps, &mut hour, days, 3, "at the weather's length");
        // TimeScale changes: 5, then 120 with a hitch of 0.1 game hours (watched), then 30.
        both(apps, "TimeScale 5", |s| s.game_time_scale = Some(5.0));
        watch_both(apps, &mut hour, days, 3, "at TimeScale 5");
        both(apps, "TimeScale 120", |s| s.game_time_scale = Some(120.0));
        hour += 0.1;
        let h = hour;
        both(apps, "a hitch at TimeScale 120", |s| s.follow_game_clock(h, days));
        both(apps, "TimeScale 30", |s| s.game_time_scale = None);
        // A wait of half an hour: skipped time ends both fades.
        hour += 0.5;
        let h = hour;
        both(apps, "a wait", |s| s.follow_game_clock(h, days));
        assert!(on(apps).prev.is_none() && on(apps).look.prev.is_none(), "the wait ended both fades");
        // A whole-day wait in a fade.
        both(apps, "a fade before a day's wait", |s| s.script_weather(rainy(0xE, 51), [None; 6], false, true));
        watch_both(apps, &mut hour, days, 2, "before the day's wait");
        days += 1.0;
        hour = apps.1.world().resource::<SkyState>().hour;
        let (h, d) = (hour, days);
        both(apps, "a whole day's wait", |s| s.follow_game_clock(h, d));
        // ForceWeather to a third weather in a fade, then to the weather fading in: the game's fade
        // goes on (main), the stretched drawn one ends, counted for the clouds.
        both(apps, "a fade before ForceWeather", |s| s.script_weather(rainy(0xF, 51), [None; 6], false, true));
        watch_both(apps, &mut hour, days, 3, "before ForceWeather");
        both(apps, "ForceWeather to a third weather", |s| s.script_weather(rainy(0x10, 51), [None; 6], true, true));
        both(apps, "a fade to force", |s| s.script_weather(rainy(0x11, 51), [None; 6], false, true));
        watch_both(apps, &mut hour, days, 3, "before ForceWeather to it");
        let counted = on(apps).instant_changes;
        both(apps, "ForceWeather to the weather fading in", |s| s.script_weather(rainy(0x11, 51), [None; 6], true, true));
        let s = on(apps);
        assert!(s.prev.is_some() && s.look.prev.is_none() && s.instant_changes == counted + 1, "the game's goes on, the drawn one ends at once");
        watch_both(apps, &mut hour, days, 3, "after ForceWeather to it");
        // A wait settles both before the next fade, so both fade from the same weather.
        hour += 0.5;
        let h = hour;
        both(apps, "a second wait", |s| s.follow_game_clock(h, days));
        // The row switched off in a stretched fade (no clock in these worlds: caught up at once),
        // and on again.
        both(apps, "a fade before the row is switched", |s| s.script_weather(rainy(0x12, 51), [None; 6], false, true));
        watch_both(apps, &mut hour, days, 3, "before the row is switched");
        let counted = on(apps).instant_changes;
        apps.0.world_mut().resource_mut::<crate::graphics::Graphics>().volumetric_clouds = false;
        apps.0.update();
        let s = on(apps);
        assert!(s.look.prev == s.prev && s.look.fade.to_bits() == s.fade.to_bits() && s.instant_changes == counted, "the row off: the drawn fade is the game's, not counted");
        lockstep(&s, apps.1.world().resource::<SkyState>(), "the row off");
        watch_both(apps, &mut hour, days, 3, "the row off");
        apps.0.world_mut().resource_mut::<crate::graphics::Graphics>().volumetric_clouds = true;
        apps.0.update();
        lockstep(&on(apps), apps.1.world().resource::<SkyState>(), "the row back");
        // The time-lapse clock (`update_sky`) in a fade.
        both(apps, "a fade under the time-lapse", |s| {
            s.script_weather(rainy(0x13, 51), [None; 6], false, true);
            s.time_scale = 0.01;
        });
        for k in 0..5 {
            both(apps, &format!("time-lapse {k}"), |s| s.time_lapse_step(0.1));
        }
        both(apps, "the time-lapse stopped", |s| s.time_scale = 0.0);
        hour = apps.1.world().resource::<SkyState>().hour;
        // A release: the climate's pick fades in.
        both(apps, "a release", SkyState::release_script_weather);
        watch_both(apps, &mut hour, days, 3, "after the release");
        // A sky made again in a fade (a door), and a pilot's restore of it.
        both(apps, "a fade before the sky is made again", |s| s.script_weather(rainy(0x14, 51), [None; 6], false, true));
        watch_both(apps, &mut hour, days, 4, "before the sky is made again");
        let rebuild = |app: &mut App| {
            let live = app.world().resource::<SkyState>().clone();
            let mut rebuilt = sky_started_on_held();
            rebuilt.set_hour(live.hour, true);
            rebuilt.carry_weather_from(&live);
            assert_eq!((&rebuilt.look.prev, rebuilt.look.fade.to_bits()), (&live.look.prev, live.look.fade.to_bits()), "the drawn fade carried");
            app.insert_resource(rebuilt);
            live
        };
        let (live_on, live_off) = (rebuild(&mut apps.0), rebuild(&mut apps.1));
        lockstep(&on(apps), apps.1.world().resource::<SkyState>(), "the sky made again");
        assert!(apps.1.world().resource::<SkyState>().prev.is_some(), "the fade carried");
        watch_both(apps, &mut hour, days, 4, "the sky made again");
        apps.0.world_mut().resource_mut::<SkyState>().restore_pilot_start(&live_on, None);
        apps.1.world_mut().resource_mut::<SkyState>().restore_pilot_start(&live_off, None);
        lockstep(&on(apps), apps.1.world().resource::<SkyState>(), "a pilot's restore");
        watch_both(apps, &mut hour, days, 2, "after a pilot's restore");
    }

    /// #5492: the Volumetric clouds row switched off in a stretched fade: the drawn fade eases to
    /// the game's over a second ([`LOOK_CATCH_UP_SECS`]), rising every frame and never past it,
    /// not snapped and not counted as a change at once; then it is the game's to the bit. With the
    /// game's fade under way (the same outgoing weather) and with it over [design, #5492: the pull
    /// request author's decisions, 15 Dec 2026, after the maintainer's decision on #8079].
    #[test]
    fn the_row_off_eases_the_drawn_fade_to_the_games_in_a_second() {
        for game_over in [false, true] {
            let (mut app, _) = lockstep_apps();
            app.insert_resource(Time::<()>::default());
            {
                let mut sky = app.world_mut().resource_mut::<SkyState>();
                sky.script_weather(Weather { form_id: 0x1234, trans_delta: Some(255), ..Default::default() }, [None; 6], false, true);
                // Half-minute steps of play: 0.099 game hours (the game's fade 0.4, the drawn one
                // 0.1) or 0.297 (the game's over).
                for k in 1..=if game_over { 33 } else { 11 } {
                    sky.follow_game_clock(12.0 + 0.009 * k as f32, 25.0);
                }
                assert!(sky.look.stretched && sky.look.prev.is_some() && sky.look.fade < 0.35, "{}", sky.look.fade);
                assert_eq!(sky.prev.is_none(), game_over, "{}", sky.fade);
            }
            let (counted, target) = {
                let s = app.world().resource::<SkyState>();
                (s.instant_changes, if game_over { 1.0 } else { s.fade })
            };
            let mut last = app.world().resource::<SkyState>().look.fade;
            app.world_mut().resource_mut::<crate::graphics::Graphics>().volumetric_clouds = false;
            for frame in 0..4 {
                app.world_mut().resource_mut::<Time>().advance_by(std::time::Duration::from_millis(250));
                app.update();
                let s = app.world().resource::<SkyState>();
                assert_eq!(s.instant_changes, counted, "not counted as a change at once");
                if frame < 3 {
                    assert!(s.look.catch_up.is_some() && s.look.fade > last && s.look.fade < target, "frame {frame}: eases, {last} to {}", s.look.fade);
                    last = s.look.fade;
                } else {
                    assert!(s.look.catch_up.is_none() && s.look.prev == s.prev && s.look.fade.to_bits() == s.fade.to_bits(), "a second on: the game's, {} against {}", s.look.fade, s.fade);
                }
            }
        }
    }

    /// A row-on sky of [`lockstep_apps`] with `Time`, in a stretched fade to 0x1234 that `steps`
    /// half-minute steps of 0.009 game hours have moved (the game's fade 0.036 a step, the drawn
    /// one 0.009).
    fn stretched_app(steps: u32) -> App {
        let (mut app, _) = lockstep_apps();
        app.insert_resource(Time::<()>::default());
        let mut sky = app.world_mut().resource_mut::<SkyState>();
        sky.script_weather(Weather { form_id: 0x1234, trans_delta: Some(255), ..Default::default() }, [None; 6], false, true);
        for k in 1..=steps {
            sky.follow_game_clock(12.0 + 0.009 * k as f32, 25.0);
        }
        assert!(sky.look.stretched && sky.look.prev.is_some());
        app
    }

    /// Switch the row of `app` and run `frames` frames of `secs` real seconds each.
    fn row_frames(app: &mut App, row: bool, frames: u32, secs: f32) {
        app.world_mut().resource_mut::<crate::graphics::Graphics>().volumetric_clouds = row;
        for _ in 0..frames {
            app.world_mut().resource_mut::<Time>().advance_by(std::time::Duration::from_secs_f32(secs));
            app.update();
        }
    }

    /// #5492: a drawn fade ended at once (ForceWeather to the weather fading in under the stretch)
    /// keeps no stretch, so the row switched off later eases nothing back towards the game's fade;
    /// a settled drawn fade (its stretched fade over) arms no ease and marks nothing changed.
    #[test]
    fn the_row_off_eases_nothing_once_the_drawn_fade_is_over() {
        let mut app = stretched_app(5);
        app.world_mut().resource_mut::<SkyState>().script_weather(Weather { form_id: 0x1234, trans_delta: Some(255), ..Default::default() }, [None; 6], true, true);
        {
            let s = app.world().resource::<SkyState>();
            assert!(s.look.prev.is_none() && !s.look.stretched && s.prev.is_some(), "the drawn fade ended, the game's goes on");
        }
        row_frames(&mut app, false, 3, 0.25);
        let s = app.world().resource::<SkyState>();
        assert!(s.look.catch_up.is_none() && s.look.prev.is_none() && s.look.fade == 1.0, "settled, not eased back");
        // A stretched fade over by itself: the row off arms nothing.
        let mut app = stretched_app(5);
        app.world_mut().resource_mut::<SkyState>().follow_game_clock(13.5, 25.0);
        {
            let mut s = app.world_mut().resource_mut::<SkyState>();
            assert!(s.look.prev.is_none() && s.prev.is_none() && s.look.stretched, "both over, the stretch kept for the clouds' tail");
            s.changed = false;
        }
        row_frames(&mut app, false, 1, 0.25);
        let s = app.world().resource::<SkyState>();
        assert!(s.look.catch_up.is_none() && !s.look.stretched && !s.changed, "no ease, nothing changed");
    }

    /// #5492: in the second the drawn fade eases to the game's, a weather change, a skip (a wait)
    /// and the row back on end the ease: the change and the skip with the drawn fade taking the
    /// game's first (so with the row off the two stay the same), the row on where it stands.
    #[test]
    fn a_change_a_skip_or_the_row_on_ends_the_ease() {
        let eased = || {
            let mut app = stretched_app(5);
            row_frames(&mut app, false, 1, 0.25);
            let s = app.world().resource::<SkyState>();
            assert!(s.look.catch_up.is_some() && s.look.fade < s.fade, "easing");
            app
        };
        let same = |app: &App, what: &str| {
            let s = app.world().resource::<SkyState>();
            assert!(s.look.catch_up.is_none() && s.look.prev == s.prev && s.look.fade.to_bits() == s.fade.to_bits(), "{what}: the game's fade, {} against {}", s.look.fade, s.fade);
        };
        let mut app = eased();
        app.world_mut().resource_mut::<SkyState>().script_weather(Weather { form_id: 0x5678, trans_delta: Some(255), ..Default::default() }, [None; 6], false, true);
        same(&app, "a change");
        let mut app = eased();
        app.world_mut().resource_mut::<SkyState>().follow_game_clock(12.2, 25.0);
        same(&app, "a skip");
        let mut app = eased();
        let before = app.world().resource::<SkyState>().look.fade;
        row_frames(&mut app, true, 1, 0.25);
        let s = app.world().resource::<SkyState>();
        assert!(s.look.catch_up.is_none() && s.look.fade == before && s.look.fade < s.fade, "the row on: where it stands");
    }

    /// #5492: the row off, on and off again in a stretched fade, with `Time` running between the
    /// switches and with it standing still (as in a pause menu): the second switch off eases the
    /// drawn fade to the game's again, and a second later the two are the same to the bit.
    #[test]
    fn the_row_off_on_off_still_eases_the_drawn_fade() {
        for between in [0.25f32, 0.0] {
            let mut app = stretched_app(5);
            row_frames(&mut app, false, 1, between);
            row_frames(&mut app, true, 1, between);
            {
                let s = app.world().resource::<SkyState>();
                assert!(s.look.catch_up.is_none() && !s.look.stretched && s.look.fade < s.fade, "{between}: the row on, behind the game's");
            }
            row_frames(&mut app, false, 1, between);
            assert!(app.world().resource::<SkyState>().look.catch_up.is_some(), "{between}: off again, easing");
            row_frames(&mut app, false, 4, 0.25);
            let s = app.world().resource::<SkyState>();
            assert!(s.look.catch_up.is_none() && s.look.prev == s.prev && s.look.fade.to_bits() == s.fade.to_bits(), "{between}: the game's, {} against {}", s.look.fade, s.fade);
        }
    }

    /// #5492: whether the clock's step is a skip is the step's own length, not what smooth
    /// readings left of it: a step of 0.052 game hours after 0.008 given smoothly is skipped
    /// (record's rate), though only 0.044 is left to give.
    #[test]
    fn a_skip_after_smooth_readings_is_the_steps_own_length() {
        let mut sky = fading_sky();
        (sky.smooth_fade, sky.look.stretched) = (true, true);
        sky.follow_game_clock(12.008, 25.0);
        assert!((sky.look.fade - 0.008).abs() < 1e-5, "smooth, stretched: {}", sky.look.fade);
        sky.follow_game_clock(12.052, 25.0);
        assert!(0.052 >= fade_skip_hours(30.0) && 0.044 < fade_skip_hours(30.0));
        assert!((sky.look.fade - (0.008 + 0.044 / 0.25)).abs() < 1e-4, "the rest at the record's rate: {}", sky.look.fade);
        assert!((sky.fade - 0.052 / 0.25).abs() < 1e-4, "the game's: {}", sky.fade);
    }

    /// #5492: the drawn fade's ease to the game's when they fade from different weathers (a third
    /// weather taken in a stretched fade, each fade by its own fraction) has no way without a jump:
    /// the ease is dropped and the drawn fade goes on by itself at the weather's own rate (an open
    /// case, listed as a known limit).
    #[test]
    fn the_row_off_with_different_outgoing_weathers_leaves_the_drawn_fade_on_its_own() {
        let (mut app, _) = lockstep_apps();
        app.insert_resource(Time::<()>::default());
        {
            let mut sky = app.world_mut().resource_mut::<SkyState>();
            sky.script_weather(Weather { form_id: 0x1234, trans_delta: Some(255), ..Default::default() }, [None; 6], false, true);
            for k in 1..=17 {
                sky.follow_game_clock(12.0 + 0.009 * k as f32, 25.0);
            }
            // The game's at 0.61 takes the weather shown as its outgoing one, the drawn one at 0.15
            // keeps the weather fading out.
            sky.script_weather(Weather { form_id: 0x5678, trans_delta: Some(255), ..Default::default() }, [None; 6], false, true);
            assert_eq!((sky.prev.as_ref().map(|p| p.form_id), sky.look.prev.as_ref().map(|p| p.form_id)), (Some(0x1234), Some(HELD)));
        }
        app.world_mut().resource_mut::<crate::graphics::Graphics>().volumetric_clouds = false;
        app.world_mut().resource_mut::<Time>().advance_by(std::time::Duration::from_millis(250));
        app.update();
        let s = app.world().resource::<SkyState>();
        assert!(s.look.catch_up.is_none() && !s.look.stretched && s.look.prev.as_ref().map(|p| p.form_id) == Some(HELD), "on its own");
    }

    #[test]
    fn a_smooth_weather_fade_follows_each_clock_interval_once() {
        let mut sky = fading_sky();
        sky.smooth_fade = true;
        // The game's fade takes the half-minute steps alone, as with the volume off (#5492).
        for (offset, stepped) in [(0.002, 0.0), (0.004, 0.0), (0.004, 0.0), (0.009, 0.009), (0.011, 0.009)] {
            sky.follow_game_clock(12.0 + offset, 25.0);
            assert!((sky.look.fade - offset / 0.25).abs() < 1e-5);
            assert!((sky.fade - stepped / 0.25).abs() < 5e-5, "the game's at {offset}: {}", sky.fade);
        }
    }

    /// Without the volume a fade moves with the half-minute steps alone, by the whole step, and
    /// the readings between them change nothing the sky draws.
    #[test]
    fn a_weather_fade_moves_with_the_half_minute_steps() {
        let mut sky = fading_sky();
        sky.changed = false;
        // What the fade is after each reading: only a step of a half game minute moves it.
        for (offset, faded) in [(0.002, 0.0), (0.004, 0.0), (0.009, 0.009), (0.011, 0.009), (0.0175, 0.0175)] {
            let before = sky.fade;
            sky.follow_game_clock(12.0 + offset, 25.0);
            assert!((sky.fade - faded / 0.25).abs() < 5e-5, "{offset}: {}", sky.fade);
            assert_eq!(sky.look.fade.to_bits(), sky.fade.to_bits(), "the drawn fade the same, the volume off");
            assert_eq!(std::mem::take(&mut sky.changed), sky.fade != before, "{offset}");
        }
    }

    /// The volume switched on or off between two steps: the switch moves nothing, and the next
    /// step gives the drawn fade exactly the time it has not had.
    #[test]
    fn switching_the_volume_in_a_fade_neither_jumps_nor_loses_time() {
        // On in the middle of a step: smooth from here, the time before it paid at the step.
        let mut sky = fading_sky();
        sky.follow_game_clock(12.004, 25.0);
        assert_eq!(sky.look.fade, 0.0);
        sky.smooth_fade = true;
        sky.follow_game_clock(12.004, 25.0);
        assert_eq!(sky.look.fade, 0.0);
        sky.follow_game_clock(12.006, 25.0);
        assert!((sky.look.fade - 0.002 / 0.25).abs() < 5e-5, "{}", sky.look.fade);
        sky.follow_game_clock(12.009, 25.0);
        assert!((sky.look.fade - 0.009 / 0.25).abs() < 5e-5, "{}", sky.look.fade);
        // Off in the middle of a step: it holds, and the step does not count the smooth part twice.
        sky.follow_game_clock(12.012, 25.0);
        let held = sky.look.fade;
        assert!((held - 0.012 / 0.25).abs() < 5e-5, "{held}");
        sky.smooth_fade = false;
        sky.follow_game_clock(12.015, 25.0);
        assert_eq!(sky.look.fade, held);
        sky.follow_game_clock(12.018, 25.0);
        assert!((sky.look.fade - 0.018 / 0.25).abs() < 5e-5, "{}", sky.look.fade);
    }

    /// A sky made by a worldspace door in the middle of a step takes over the last clock reading
    /// and what the drawn fade was given of the step: read again at the same hour the fade stays,
    /// and the step gives it the rest once, whether all or only a part of the step was given before.
    #[test]
    fn a_door_in_a_step_counts_no_time_of_a_fade_twice() {
        for smooth_from_the_start in [true, false] {
            let mut sky = fading_sky();
            sky.smooth_fade = smooth_from_the_start;
            sky.follow_game_clock(12.004, 25.0);
            sky.smooth_fade = true;
            sky.follow_game_clock(12.006, 25.0);
            let given = if smooth_from_the_start { 0.006 } else { 0.002 };
            assert!((sky.look.fade - given / 0.25).abs() < 5e-5, "{}", sky.look.fade);
            let mut next = sky_started_on_held();
            next.set_hour(sky.hour, true);
            next.carry_weather_from(&sky);
            next.smooth_fade = true;
            next.follow_game_clock(12.006, 25.0);
            assert!((next.look.fade - given / 0.25).abs() < 5e-5, "the same reading again: {}", next.look.fade);
            next.follow_game_clock(12.007, 25.0);
            assert!((next.look.fade - (given + 0.001) / 0.25).abs() < 5e-5, "{}", next.look.fade);
            next.follow_game_clock(12.009, 25.0);
            assert!((next.look.fade - 0.009 / 0.25).abs() < 5e-5, "the step pays the rest: {}", next.look.fade);
        }
    }

    /// The row switched off: `CloudVolumeShown` still says drawn when the clock is read in that
    /// frame (it is written in `PostUpdate`), and the reading moves no fade all the same.
    #[test]
    fn the_fade_is_smooth_no_more_in_the_frame_the_row_goes_off() {
        use crate::graphics::{Graphics, Preset};
        use crate::volumetric_clouds::CloudVolumeShown;
        #[derive(Resource)]
        struct Clock(f32);
        let mut app = App::new();
        app.insert_resource(Graphics { volumetric_clouds: true, ..Graphics::preset(Preset::Vanilla) })
            .insert_resource(CloudVolumeShown(true))
            .insert_resource(fading_sky())
            .insert_resource(Clock(12.002))
            .add_systems(Update, (fade_cadence, |mut sky: ResMut<SkyState>, clock: Res<Clock>| sky.follow_game_clock(clock.0, 25.0)).chain())
            // As `show_volume` and the rest of the volume leave it at the frame's end.
            .add_systems(PostUpdate, |g: Res<Graphics>, mut shown: ResMut<CloudVolumeShown>| shown.0 = g.volumetric_clouds);
        // The drawn fade's cadence (the game's takes the steps alone, #5492).
        let fade = |app: &App| app.world().resource::<SkyState>().look.fade;
        app.update();
        assert!((fade(&app) - 0.002 / 0.25).abs() < 5e-5, "on and drawn: every reading");
        app.world_mut().resource_mut::<Graphics>().volumetric_clouds = false;
        app.world_mut().resource_mut::<Clock>().0 = 12.004;
        assert!(app.world().resource::<CloudVolumeShown>().0, "last frame's");
        app.update();
        assert!((fade(&app) - 0.002 / 0.25).abs() < 5e-5, "off: {}", fade(&app));
        app.world_mut().resource_mut::<Clock>().0 = 12.009;
        app.update();
        assert!((fade(&app) - 0.009 / 0.25).abs() < 5e-5, "the step gives the rest");
        // On again and not drawn yet: the steps alone.
        app.world_mut().resource_mut::<Graphics>().volumetric_clouds = true;
        app.world_mut().resource_mut::<Clock>().0 = 12.011;
        app.update();
        assert!((fade(&app) - 0.009 / 0.25).abs() < 5e-5);
        // The game's chain asks before it reads the clock (`sky_follows_game`), and before a
        // script's weather starts a fade (`script_weather`), so that fade takes this frame's row.
        let chain = include_str!("main.rs").lines().find(|l| l.contains(".chain().before(codemod_weather::sync_and_fold)")).expect("the play chain");
        let at = |name: &str| chain.find(name).unwrap_or_else(|| panic!("{name} in the play chain: {chain}"));
        assert!(at("sky::fade_cadence") < at("script_weather") && at("sky::fade_cadence") < at("sky_follows_game"), "{chain}");
    }

    #[test]
    fn the_sun_light_follows_the_clock_between_the_skys_steps() {
        let mut sky = sky_started_on_held();
        sky.set_hour(12.0, true);
        assert_eq!(sky.sun_light_hour(), 12.0);
        // Less than the sky's half-minute step: the sky holds, the sun light moves.
        let a_little = 12.0 + 1.0 / 600.0;
        sky.follow_game_clock(a_little, 25.0);
        assert_eq!((sky.hour, sky.sun_light_hour()), (12.0, a_little));
        // A whole step: both at the clock.
        let a_step = 12.0 + 1.0 / 100.0;
        sky.follow_game_clock(a_step, 25.0);
        assert_eq!((sky.hour, sky.sun_light_hour()), (a_step, a_step));
        // An hour set another way wins over the last clock reading.
        sky.follow_game_clock(a_step + 1.0 / 600.0, 25.0);
        sky.set_hour(18.0, true);
        assert_eq!(sky.sun_light_hour(), 18.0);
    }

    fn saved_held() -> serde_json::Value {
        serde_json::json!({"weather": format!("W{HELD}"), "held": true, "rng": "123"})
    }

    #[test]
    fn held_weather_survives_sky_replacement_and_releases_to_the_new_climate() {
        let mut from = sky_started_on_held();
        from.place(Some(None), false);
        from.rolls = 41;
        from.script_weather(Weather { form_id: HELD, ..Default::default() }, [None; 6], true, true);
        let mut to = sky_started_on_held();
        to.climate.form_id = 100;
        to.resume = None;
        to.weather = to.choices[0].weather.clone();

        to.carry_weather_from(&from);
        assert_eq!((to.weather.form_id, to.climate.form_id), (HELD, 100));
        assert_eq!(to.script.unwrap().roll, to.rolls);
        assert!(to.script.unwrap().hold);
        assert!(!to.pinned);
        to.place(Some(None), false);
        assert_eq!((to.weather.form_id, to.pick), (HELD, LISTED));
        // The release hands the sky back to the destination's pick at once (#6097).
        to.release_script_weather();
        assert_eq!(to.weather.form_id, LISTED);
        assert!(to.script.is_none());
        to.set_live_global(GATE, 1.0);
        assert_eq!(to.weather.form_id, GATED);
    }

    /// #6097: Lonesome Road's finale forces its weather without the override flag; one not
    /// held stays behind at a door into another climate, while in the same climate it goes
    /// on until the next roll.
    #[test]
    fn a_script_weather_not_held_stays_behind_in_another_climate() {
        let mut from = sky_started_on_held();
        from.place(Some(None), false);
        from.script_weather(Weather { form_id: HELD, ..Default::default() }, [None; 6], true, false);
        let mut to = sky_started_on_held();
        to.climate.form_id = 100;
        to.resume = None;
        to.weather = to.choices[0].weather.clone();
        to.carry_weather_from(&from);
        assert!(to.script.is_none());
        to.place(Some(None), false);
        assert_eq!(to.weather.form_id, LISTED);

        let mut same = sky_started_on_held();
        same.resume = None;
        same.weather = same.choices[0].weather.clone();
        same.carry_weather_from(&from);
        assert_eq!(same.weather.form_id, HELD);
        assert!(same.script.is_some_and(|sw| !sw.hold));
    }

    /// #6097: a release leaves a script's weather that was never held (the original kept
    /// it 2.3 game hours after the release, capture o36f_weather2_6097); the next roll,
    /// entering another region, ends it.
    #[test]
    fn a_release_leaves_a_script_weather_not_held_until_the_next_roll() {
        let mut sky = sky_started_on_held();
        sky.place(Some(None), false);
        assert_eq!(sky.weather.form_id, LISTED);
        sky.script_weather(Weather { form_id: HELD, ..Default::default() }, [None; 6], true, false);
        assert_eq!(sky.weather.form_id, HELD);
        sky.follow_game_clock(14.0, 25.0);
        assert_eq!(sky.weather.form_id, HELD, "no volatility: nothing rolls it away");
        sky.release_script_weather();
        assert!(sky.script.is_some_and(|sw| !sw.hold));
        assert_eq!(sky.weather.form_id, HELD, "the release leaves it");
        sky.set_live_global(GATE, 1.0);
        assert!(sky.script.is_none(), "a roll ends it");
        assert_eq!(sky.weather.form_id, GATED);
    }

    /// #6097: a game saved with another climate's forced weather on screen (not held)
    /// loads on the climate's own weather.
    #[test]
    fn a_saved_weather_not_held_and_not_in_the_lists_gives_way_on_load() {
        let mut sky = sky_started_on_held();
        sky.restore_saved(&serde_json::json!({"weather": "NVDLC04WastelandClear", "held": false, "rng": "123"}));
        sky.place(Some(None), false);
        assert_eq!(sky.weather.form_id, LISTED);
        assert!(sky.script.is_none());
    }

    #[test]
    fn held_weather_carries_its_fade_and_both_weathers_adapters() {
        let mut from = sky_started_on_held();
        from.place(Some(None), false);
        let old_adapters = [Some(Adapter { tint: Some(([0.1, 0.2, 0.3], 0.4)), ..Default::default() }); 6];
        let held_adapters = [Some(Adapter { tint: Some(([0.5, 0.6, 0.7], 0.8)), ..Default::default() }); 6];
        from.adapters.insert(LISTED, old_adapters);
        from.script_weather(Weather { form_id: HELD, ..Default::default() }, held_adapters, false, true);
        from.fade = 0.375;
        let mut to = sky_started_on_held();
        to.adapters.clear();

        to.carry_weather_from(&from);
        to.place(Some(None), false);
        assert_eq!((to.weather.form_id, to.prev.as_ref().unwrap().form_id, to.fade), (HELD, LISTED, 0.375));
        assert_eq!(to.adapters.get(&HELD), Some(&held_adapters));
        assert_eq!(to.adapters.get(&LISTED), Some(&old_adapters));
        to.script_weather(Weather { form_id: GATED, ..Default::default() }, [None; 6], true, false);
        assert_eq!(to.weather.form_id, GATED);
        assert!(!to.script.unwrap().hold);
        assert!(to.prev.is_none());
    }

    #[test]
    fn natural_weather_does_not_gain_an_override_on_sky_replacement() {
        let mut from = sky_started_on_held();
        from.place(Some(None), false);
        let mut to = sky_started_on_held();
        to.weather = to.choices[1].weather.clone();
        to.resume = None;
        to.carry_weather_from(&from);
        assert_eq!(to.weather.form_id, GATED);
        assert!(to.script.is_none());
        assert!(!to.pinned);
        assert!(to.resume.is_none());
        to.place(Some(None), false);
        assert_eq!(to.weather.form_id, LISTED);

        // [design: worldspace.rs::script_sky] A climate rebuild's own start weather
        // remains resumable when there is no override to carry.
        let mut climate = sky_started_on_held();
        climate.weather = climate.choices[0].weather.clone();
        climate.resume = Some(LISTED);
        climate.carry_weather_from(&from);
        assert_eq!(climate.resume, Some(LISTED));
        climate.place(Some(None), false);
        assert_eq!((climate.weather.form_id, climate.rolls), (LISTED, 0));
    }

    #[test]
    fn a_command_line_pin_and_resume_survive_sky_replacement() {
        let mut from = sky_started_on_held();
        from.pinned = true;
        let mut to = sky_started_on_held();
        to.weather = to.choices[0].weather.clone();
        to.resume = None;
        to.carry_weather_from(&from);
        assert!(to.pinned);
        assert_eq!(to.resume, Some(HELD));
        assert!(to.script.is_none());
        to.place(Some(None), false);
        assert_eq!(to.weather.form_id, HELD);
    }

    #[test]
    fn a_held_weather_saved_after_sky_replacement_loads_held() {
        let mut from = sky_started_on_held();
        from.script_weather(from.weather.clone(), [None; 6], true, true);
        let mut to = sky_started_on_held();
        to.resume = None;
        to.weather = to.choices[0].weather.clone();
        to.carry_weather_from(&from);
        to.place(Some(None), false);

        let mut world = World::new();
        world.insert_resource(to);
        let saved = (SAVE_HOOK.save)(&world).unwrap();
        assert_eq!(saved["held"], true);
        assert_eq!(saved["weather"], format!("W{HELD}"));
        let saved: serde_json::Value = serde_json::from_slice(&serde_json::to_vec(&saved).unwrap()).unwrap();
        let mut loaded = sky_started_on_held();
        loaded.restore_saved(&saved);
        loaded.place(Some(None), false);
        loaded.set_live_global(GATE, 1.0);
        assert_eq!(loaded.weather.form_id, HELD);
        assert!(loaded.script.unwrap().hold);
        loaded.release_script_weather();
        loaded.set_live_global(GATE, 0.0);
        assert_eq!(loaded.weather.form_id, LISTED);
    }

    #[test]
    fn pilot_batch_restores_saved_weather_after_a_chains_weather_change() {
        let start = sky_started_on_held();
        let saved = saved_held();
        let mut cold = start.clone();
        cold.restore_saved(&saved);
        cold.place(Some(None), false);

        let mut reused = cold.clone();
        let other = reused.choices[0].weather.clone();
        reused.script_weather(other, [None; 6], true, false);
        reused.rng = 456;
        reused.grade = false;
        assert_ne!(reused.weather.form_id, cold.weather.form_id);

        let counted = reused.instant_changes;
        reused.restore_pilot_start(&start, Some(&saved));
        assert_eq!(reused.instant_changes, counted.wrapping_add(1), "counted as a change at once: the clouds snap to the restored sky (#5492)");
        reused.place(Some(None), false);
        assert_eq!(reused.weather.form_id, cold.weather.form_id);
        assert_eq!(reused.rng, cold.rng);
        assert_eq!(reused.rolls, cold.rolls);
        assert!(reused.script.unwrap().hold);
        assert!(reused.prev.is_none());
        assert!(!reused.grade);

        // An unheld save must also clear a scripted hold from the previous chain.
        let other = reused.choices[0].weather.clone();
        reused.script_weather(other, [None; 6], true, true);
        let mut unheld = saved;
        unheld["held"] = serde_json::Value::Bool(false);
        reused.restore_pilot_start(&start, Some(&unheld));
        assert_eq!(reused.weather.form_id, cold.weather.form_id);
        assert!(reused.script.is_none());
    }

    #[test]
    fn a_saved_hold_outlasts_the_first_look_and_what_follows() {
        let mut sky = sky_started_on_held();
        sky.restore_saved(&saved_held());
        sky.place(Some(None), false);
        // The climate still rolls under the hold; what it picks waits for a release.
        assert_eq!((sky.weather.form_id, sky.rolls, sky.pick), (HELD, 1, LISTED));
        let mut rng = 123;
        next_unit(&mut rng);
        assert_eq!(sky.rng, rng, "the roll comes from the saved random state");
        sky.follow_game_clock(12.0 + 1.0 / 60.0, 25.0);
        assert_eq!(sky.weather.form_id, HELD);
        sky.set_live_global(GATE, 1.0);
        assert_eq!((sky.weather.form_id, sky.rolls, sky.pick), (HELD, 2, GATED));
        assert!(sky.prev.is_none());
    }

    #[test]
    fn a_release_after_the_load_stands_and_the_next_roll_takes_over() {
        let mut sky = sky_started_on_held();
        sky.restore_saved(&saved_held());
        sky.place(Some(None), false);
        // A load script releases it before the engine's part of the save is put back.
        sky.release_script_weather();
        assert_eq!(sky.weather.form_id, LISTED, "the climate's pick at once (#6097)");
        let rng = sky.rng;
        let mut world = World::new();
        world.insert_resource(sky);
        (SAVE_HOOK.load)(&mut world, &saved_held());
        let mut sky = world.remove_resource::<SkyState>().unwrap();
        assert_eq!(sky.rng, rng, "the hook does not put the random state back");
        sky.set_live_global(GATE, 1.0);
        assert_eq!(sky.weather.form_id, GATED, "the hook did not hold it again");
        assert!(sky.script.is_none());
    }

    #[test]
    fn only_the_saved_held_weather_is_held() {
        // Not held in the save, and held in a save whose weather the sky could not start
        // on: the first look's roll shows.
        for saved in [serde_json::json!({"weather": format!("W{HELD}"), "held": false}), serde_json::json!({"weather": "Gone", "held": true})] {
            let mut sky = sky_started_on_held();
            sky.restore_saved(&saved);
            sky.place(Some(None), false);
            assert_eq!(sky.weather.form_id, LISTED, "{saved}");
            assert!(sky.script.is_none());
        }
    }

    #[test]
    fn a_new_dome_is_coloured_even_when_the_sky_colours_stay() {
        // #1395: on a worldspace change the colours were recorded against the old dome in
        // the frame before the new one spawned; the new one kept its raw weights.
        let colours = [0.2, 0.4, 0.5, 0.5, 0.6, 0.6, 0.6, 0.7, 0.7];
        let (old, new) = (AssetId::<Mesh>::from(bevy::asset::uuid::Uuid::from_u128(1)), AssetId::<Mesh>::from(bevy::asset::uuid::Uuid::from_u128(2)));
        assert!(dome_needs_colour(None, old, colours));
        assert!(!dome_needs_colour(Some((old, colours)), old, colours));
        assert!(dome_needs_colour(Some((old, colours)), new, colours));
        let mut moved = colours;
        moved[0] += 0.01;
        assert!(dome_needs_colour(Some((old, colours)), old, moved));
    }

    #[test]
    fn a_caster_counts_only_near_the_slice_outline() {
        // A diamond with a point inside it; the hull keeps the four corners.
        let outline = hull([Vec2::new(0.0, -10.0), Vec2::new(10.0, 0.0), Vec2::new(0.0, 10.0), Vec2::new(-10.0, 0.0), Vec2::new(1.0, 1.0)]);
        assert_eq!(outline.len(), 4);
        // Inside, and touching an edge.
        assert!(overlaps(&outline, Vec2::ZERO, Vec2::splat(1.0)));
        assert!(overlaps(&outline, Vec2::new(6.0, 6.0), Vec2::splat(1.0)));
        // In the diamond's bounding square but past its edge: Bevy would draw it, nothing
        // in the slice is under it.
        assert!(!overlaps(&outline, Vec2::new(8.0, 8.0), Vec2::splat(1.0)));
        // The same with the margin added to its reach.
        assert!(overlaps(&outline, Vec2::new(8.0, 8.0), Vec2::splat(1.0 + 5.0)));
    }

    #[test]
    fn cascade_reaches_further_toward_the_light() {
        // A light shining straight down; a box 100 units deep whose near plane is at y = 50.
        let range = 100.0;
        let near_y = 50.0;
        let clip_from_cascade = Mat4::from_cols(Vec4::new(0.01, 0.0, 0.0, 0.0), Vec4::new(0.0, 0.01, 0.0, 0.0), Vec4::new(0.0, 0.0, 1.0 / range, 0.0), Vec4::new(0.0, 0.0, 1.0, 1.0));
        // Light space: z points up toward the light, origin on the near plane.
        let cascade_from_world = Mat4::from_cols(Vec4::X, Vec4::new(0.0, 0.0, 1.0, 0.0), Vec4::new(0.0, -1.0, 0.0, 0.0), Vec4::new(0.0, 0.0, -near_y, 1.0));
        let mut cascade = bevy::light::cascade::Cascade {
            world_from_cascade: cascade_from_world.inverse(),
            clip_from_cascade,
            clip_from_world: clip_from_cascade * cascade_from_world,
            texel_size: 1.0,
        };
        let depth = |c: &bevy::light::cascade::Cascade, y: f32| c.clip_from_world.project_point3(Vec3::new(3.0, y, 4.0)).z;
        assert!((depth(&cascade, near_y) - 1.0).abs() < 1e-6);
        assert!(depth(&cascade, near_y - range).abs() < 1e-6);
        reach_toward_light(&mut cascade, 200.0);
        // The far plane stays, the near plane moves 200 units toward the light.
        assert!(depth(&cascade, near_y - range).abs() < 1e-6);
        assert!((depth(&cascade, near_y + 200.0) - 1.0).abs() < 1e-6);
        assert!((depth(&cascade, near_y) - 1.0 / 3.0).abs() < 1e-6);
        // Projection and view-projection agree.
        let both = cascade.clip_from_cascade * cascade_from_world;
        assert!(both.abs_diff_eq(cascade.clip_from_world, 1e-6));
        // Nothing to stretch.
        let before = cascade.clip_from_world;
        reach_toward_light(&mut cascade, 0.0);
        assert_eq!(before, cascade.clip_from_world);
    }

    /// The far bounds and overlap of each layout at the default 8,000 units, without and
    /// with the longer shadows' reach: only the last bound takes the reach.
    #[test]
    fn cascade_layouts_at_the_default_distance() {
        use CascadeLayout::{Performance, Quality, Spaced};
        let near = |(got, overlap): (Vec<f32>, f32), want: &[f32], want_overlap: f32| {
            assert_eq!(got.len(), want.len(), "{got:?} against {want:?}");
            assert!(got.iter().zip(want).all(|(g, w)| (g - w).abs() < 0.5), "{got:?} against {want:?}");
            assert_eq!(overlap, want_overlap, "{got:?}");
        };
        for map in [2048, 4096] {
            // Performance, whatever the maps: 1,500, 4,500, then the distance times the reach.
            near(shadow_cascade_layout(8000.0, 1.0, Performance, map), &[1500.0, 4500.0, 8000.0], 0.2);
            near(shadow_cascade_layout(8000.0, 1.5, Performance, map), &[1500.0, 4500.0, 12000.0], 0.2);
            // 3 spaced as before (`--graphics-cycle cascades=3`): geometric from a twelfth
            // of the distance (667, 2,828, 12,000 with the reach, as measured on 2026-11-16).
            near(shadow_cascade_layout(8000.0, 1.0, Spaced(3), map), &[666.7, 2309.4, 8000.0], 0.2);
            near(shadow_cascade_layout(8000.0, 1.5, Spaced(3), map), &[666.7, 2828.4, 12000.0], 0.2);
            // The moon's single cascade.
            near(shadow_cascade_layout(3000.0, 1.0, Spaced(1), map), &[3000.0], 0.2);
            near(shadow_cascade_layout(8000.0, 1.5, Spaced(1), map), &[12000.0], 0.2);
        }
        // Quality with 2048² maps: 700, 2,000, 5,000, overlap 0.2.
        near(shadow_cascade_layout(8000.0, 1.0, Quality, 2048), &[700.0, 2000.0, 5000.0, 8000.0], 0.2);
        near(shadow_cascade_layout(8000.0, 1.5, Quality, 2048), &[700.0, 2000.0, 5000.0, 12000.0], 0.2);
        // Quality with 4096² maps, overlap 0.4: with Longer shadows 1,500, 3,500, 7,000 (the
        // layout measured); without, the middle two capped at 0.3 and 0.6 of the last.
        near(shadow_cascade_layout(8000.0, 1.5, Quality, 4096), &[1500.0, 3500.0, 7000.0, 12000.0], 0.4);
        near(shadow_cascade_layout(8000.0, 1.0, Quality, 4096), &[1500.0, 2400.0, 4800.0, 8000.0], 0.4);
        near(shadow_cascade_layout(16000.0, 1.0, Quality, 4096), &[3000.0, 4800.0, 9600.0, 16000.0], 0.4);
        // The shares follow the distance (the Shadow distance slider).
        near(shadow_cascade_layout(16000.0, 1.0, Quality, 2048), &[1400.0, 4000.0, 10000.0, 16000.0], 0.2);
        near(shadow_cascade_layout(16000.0, 1.0, Performance, 2048), &[3000.0, 9000.0, 16000.0], 0.2);
        // The counts.
        assert_eq!((Quality.count(), Performance.count(), Spaced(3).count(), Spaced(0).count()), (4, 3, 3, 1));
        // The config carries them with the layout's overlap and the minimum distance of before.
        let config = shadow_cascades(8000.0, 1.0, Quality, 4096);
        assert_eq!((config.bounds.clone(), config.overlap_proportion), shadow_cascade_layout(8000.0, 1.0, Quality, 4096));
        assert_eq!(config.minimum_distance, 5.0);
        // Without the map resource: Bevy's default side, the smaller maps' layout.
        assert_eq!(map_side(None), 2048);
    }

    /// Over the Shadow distance row's whole range and below (from 0 to twice the default
    /// distance, every 25 units, and the row's steps), the bounds rise strictly and the
    /// first stays past the minimum distance, for every layout, reach and map size. At 0 the
    /// sun casts none (`casts_sun_shadows`), but the layout stays well formed.
    #[test]
    fn cascade_bounds_rise_at_short_distances() {
        use CascadeLayout::{Performance, Quality, Spaced};
        let layouts = [Quality, Performance, Spaced(1), Spaced(2), Spaced(3), Spaced(4), Spaced(5)];
        let sweep = (0..=640).map(|k| k as f32 * 25.0);
        let steps = crate::settings::SHADOW_DISTANCES.map(|v| DEFAULT_SHADOW_DISTANCE * v);
        for distance in sweep.chain(steps).chain([DEFAULT_SHADOW_DISTANCE * crate::draw_distance::MIN, 10.0, 3.0, 0.5]) {
            for reach in [1.0, 1.5] {
                for layout in layouts {
                    for map in [2048, 4096] {
                        let (b, _) = shadow_cascade_layout(distance, reach, layout, map);
                        assert_eq!(b.len(), layout.count());
                        assert!(b[0] > SHADOW_MINIMUM_DISTANCE, "{distance} x {reach}, {layout:?} {map}: {b:?}");
                        assert!(b.windows(2).all(|w| w[1] > w[0]), "{distance} x {reach}, {layout:?} {map}: {b:?}");
                    }
                }
            }
        }
        // The Shadow distance row's least step above 0 % (a fifth of 8,000): 1,600, a step
        // of the room 70 (65 from a first bound of 300); every share and cap stays as it is.
        assert_eq!(crate::settings::SHADOW_DISTANCES[1], 0.2);
        near_eq(&shadow_cascade_layout(1600.0, 1.0, Quality, 2048).0, &[200.0, 400.0, 1000.0, 1600.0]);
        near_eq(&shadow_cascade_layout(1600.0, 1.0, Quality, 4096).0, &[300.0, 480.0, 960.0, 1600.0]);
        near_eq(&shadow_cascade_layout(1600.0, 1.0, Performance, 2048).0, &[300.0, 900.0, 1600.0]);
        // At a tenth of the default distance (the slider's low end before the overhaul; a
        // short `--shadow-distance` at 20 %) the first bound is held at 200 and the room to
        // the last is 600 (a step 30): Quality's second share (200) is lifted one step above
        // the first; the 4096 caps (240, 480) and the other shares stay as they are.
        near_eq(&shadow_cascade_layout(800.0, 1.0, Quality, 2048).0, &[200.0, 230.0, 500.0, 800.0]);
        near_eq(&shadow_cascade_layout(800.0, 1.0, Quality, 4096).0, &[200.0, 240.0, 480.0, 800.0]);
        near_eq(&shadow_cascade_layout(800.0, 1.0, Performance, 2048).0, &[200.0, 450.0, 800.0]);
        // With no distance at all (the row's 0 %, which casts none: `casts_sun_shadows`):
        // the last at 20, the first at half of it, the rest a step apart above it.
        near_eq(&shadow_cascade_layout(0.0, 1.0, Quality, 2048).0, &[10.0, 10.5, 11.0, 20.0]);
        fn near_eq(got: &[f32], want: &[f32]) {
            assert!(got.len() == want.len() && got.iter().zip(want).all(|(g, w)| (g - w).abs() < 0.5), "{got:?} against {want:?}");
        }
        assert!(!casts_sun_shadows(true, 0.0) && !casts_sun_shadows(false, 1600.0) && casts_sun_shadows(true, 1600.0));
    }

    #[test]
    fn dome_mixes_display_values() {
        let (lower, horizon, upper) = ([0.1, 0.2, 0.3], [0.7, 0.8, 0.9], [0.03, 0.06, 0.25]);
        // Each channel of the vertex colour gives one colour: red the horizon's, green
        // sky-lower, blue sky-upper.
        for (w, want) in [([1.0, 0.0, 0.0], horizon), ([0.0, 1.0, 0.0], lower), ([0.0, 0.0, 1.0], upper)] {
            let c = dome_color(w, lower, horizon, upper);
            assert!(c.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-4), "{w:?}");
        }
        // Half of a colour as display values is darker than half in linear light.
        assert!(dome_color([0.0, 0.0, 0.5], lower, horizon, upper)[2] < 0.5 * upper[2]);
    }

    #[test]
    fn moon_material_preserves_alpha_and_sky_scale_flags() {
        let mat = moon_material();
        assert!(matches!(mat.base.alpha_mode, AlphaMode::Blend));
        let old = mat.extension.light;
        assert_eq!(old.params.y, 1.0);
        assert_eq!(old.params.z, 0.0);
        assert_eq!(old.params.w, 0.0);

        let updated = Vec4::new(1.87, 0.0, 1.0, 0.0)
            .with_y(old.params.y)
            .with_z(old.params.z)
            .with_w(old.params.w);
        assert_eq!(updated, Vec4::new(1.87, 1.0, 0.0, 0.0));
    }

    #[test]
    fn physical_sky_and_sun_transmittance_match_desert_optics() {
        let afternoon_sun = Vec3::new(0.0, 0.50, -0.866_025_4).normalize();
        let zenith = eval_physical_sky(Vec3::Y, afternoon_sun, 1.0);
        let horizon = eval_physical_sky(Vec3::new(1.0, 0.08, 0.0).normalize(), afternoon_sun, 1.0);
        assert!(zenith.z > zenith.y * 2.0 && zenith.y > zenith.x * 2.0 && zenith.z > zenith.x * 4.0, "clear desert zenith is deep cobalt: {zenith}");
        let luma = |v: Vec3| v.dot(Vec3::new(0.2126, 0.7152, 0.0722));
        assert!(luma(zenith) < luma(horizon), "zenith darker than horizon: zenith={zenith} horizon={horizon}");

        let sunset_sun = Vec3::new(0.0, 0.0, -1.0);
        let sunset_horizon = eval_physical_sky(Vec3::new(0.0, 0.05, -1.0).normalize(), sunset_sun, 1.0);
        let sunset_zenith = eval_physical_sky(Vec3::Y, sunset_sun, 1.0);
        assert!(sunset_horizon.x > sunset_horizon.z * 2.0, "sunset horizon scatters warm orange/red: {sunset_horizon}");
        assert!(luma(sunset_zenith) < luma(sunset_horizon));

        let t_high = physical_sun_transmittance(ATMO_RE + ATMO_H0, 0.75, physical_mie_coeff(1.0) * 1.11);
        let t_low = physical_sun_transmittance(ATMO_RE + ATMO_H0, 0.04, physical_mie_coeff(1.0) * 1.11);
        assert!(luma(t_high) > luma(t_low));
        assert!(t_low.x > t_low.y && t_low.y > t_low.z, "low-sun transmittance reddens: {t_low}");

        let night = eval_physical_sky(Vec3::Y, Vec3::new(0.0, -0.5, 0.866).normalize(), 1.0);
        assert!(night.x > 0.0 && night.z > night.x && night.x < 0.01, "night sky is dim cool blue: {night}");
    }

    /// The clouds' physical daylight is the dome's: on a clear day the physical sky (over the
    /// sky's display scale, which the clouds apply), under rain the weather's at its day level,
    /// and the sun the surfaces' sun light has.
    #[test]
    fn physical_cloud_light_is_the_domes() {
        let mut s = authored_session_sky();
        s.climate.sunrise = (5.0, 7.0);
        s.climate.sunset = (18.0, 20.0);
        s.hour = 13.0;
        let mut cols = vec![vec![[0, 0, 0]; 4]; 10];
        cols[ColorType::SkyUpper as usize] = vec![[40, 46, 255]; 4];
        cols[ColorType::Horizon as usize] = vec![[200, 180, 160]; 4];
        cols[ColorType::Sunlight as usize] = vec![[255, 240, 220]; 4];
        s.weather = Weather { classification: 1, fog: [5_000.0, 120_000.0, 0.0, 0.0, 1.0, 1.0], colors: cols, ..default() };
        let near = |a: [f32; 3], b: Vec3| (Vec3::from_array(a) - b).abs().max_element() < 1e-4 * (1.0 + b.max_element());
        let clear = s.physical_cloud_light();
        let sun = s.sun_dir().normalize();
        let w = smoothstep(0.10, 0.85, s.physical_sky_clearness());
        let level = 0.45 + 0.9 * smoothstep(-0.04, 0.25, sun.y);
        let want = (Vec3::from_array(s.color(ColorType::SkyUpper)) * level).lerp(eval_physical_sky(Vec3::Y, sun, s.physical_sky_clearness()) / s.sky_scale(), w);
        assert!(w > 0.9 && near(clear.upper, want), "{:?} {want}", clear.upper);
        let gained = (Vec3::from_array(s.physical_sun_color()) * PHYSICAL_SUN_GAIN).to_array();
        assert_eq!(clear.sun, gained, "the ground's sun gain, so clouds and land are lit alike");
        assert!(near(clear.ground, (Vec3::from_array(clear.upper) + Vec3::from_array(clear.horizon)) * 0.5));

        s.weather.classification = 4;
        s.weather.rainy = true;
        let rain = s.physical_cloud_light();
        let w = smoothstep(0.10, 0.85, s.physical_sky_clearness());
        let weather = Vec3::from_array(s.color(ColorType::SkyUpper)) * level;
        let want = weather.lerp(eval_physical_sky(Vec3::Y, sun, s.physical_sky_clearness()) / s.sky_scale(), w);
        assert!(w < 0.5 && near(rain.upper, want), "rain keeps most of the weather's own sky: {w} {:?} {want}", rain.upper);
    }

    /// The dome blend factored out of `physical_cloud_light` (LootJunkieAzza/NVForever#5080) gives its
    /// values bit for bit as the closure inside it did, by day, at dusk, by night and under rain; and
    /// `physical_dome_at` is the blend across the sun at the elevation given.
    #[test]
    fn physical_cloud_light_is_unchanged_by_the_dome_blend() {
        // physical_cloud_light as it was before #5080.
        let before = |s: &SkyState| -> CloudDaylight {
            let sun_dir = s.sun_dir().normalize_or(Vec3::Y);
            let clearness = s.physical_sky_clearness();
            let phys_weight = smoothstep(0.10, 0.85, clearness);
            let day_vis = smoothstep(-0.04, 0.25, sun_dir.y);
            let scale = s.sky_scale().max(1e-6);
            let perp = Vec3::new(-sun_dir.z, 0.0, sun_dir.x).normalize_or(Vec3::X);
            let horizon_ray = (perp * 0.9975 + Vec3::Y * 0.07).normalize();
            let level = 0.45 + (1.35 - 0.45) * day_vis;
            let dome = |weather: [f32; 3], dir: Vec3| -> [f32; 3] {
                let weather = Vec3::from_array(weather) * level;
                weather.lerp(eval_physical_sky(dir, sun_dir, clearness) / scale, phys_weight).to_array()
            };
            let gain = if sun_dir.y >= 0.0 { PHYSICAL_SUN_GAIN } else { PHYSICAL_MOON_GAIN };
            let upper = dome(s.color(ColorType::SkyUpper), Vec3::Y);
            let horizon = dome(s.color(ColorType::Horizon), horizon_ray);
            CloudDaylight {
                sun: (Vec3::from_array(s.physical_sun_color()) * gain).to_array(),
                upper,
                horizon,
                ground: ((Vec3::from_array(upper) + Vec3::from_array(horizon)) * 0.5).to_array(),
            }
        };
        let mut s = authored_session_sky();
        s.climate.sunrise = (5.0, 7.0);
        s.climate.sunset = (18.0, 20.0);
        let mut cols = vec![vec![[0, 0, 0]; 4]; 10];
        cols[ColorType::SkyUpper as usize] = vec![[40, 46, 255]; 4];
        cols[ColorType::Horizon as usize] = vec![[200, 180, 160]; 4];
        cols[ColorType::Sunlight as usize] = vec![[255, 240, 220]; 4];
        s.weather = Weather { classification: 1, fog: [5_000.0, 120_000.0, 0.0, 0.0, 1.0, 1.0], colors: cols, ..default() };
        let bits = |d: CloudDaylight| [d.sun, d.upper, d.horizon, d.ground].map(|c| c.map(f32::to_bits));
        for (rain, hour) in [(false, 13.0), (false, 17.5), (false, 6.2), (false, 23.0), (true, 13.0)] {
            s.weather.classification = if rain { 4 } else { 1 };
            s.weather.rainy = rain;
            s.hour = hour;
            assert_eq!(bits(s.physical_cloud_light()), bits(before(&s)), "rain {rain}, {hour}");
            // At a ring's elevation, across the sun.
            let sun = s.sun_dir().normalize_or(Vec3::Y);
            let across = Vec3::new(-sun.z, 0.0, sun.x).normalize_or(Vec3::X);
            let weather = s.color(ColorType::Horizon);
            assert_eq!(s.physical_dome_at(weather, 0.0), s.physical_dome(weather, across), "{hour}: the horizon");
            let e = 20.0_f32.to_radians();
            let want = Vec3::from_array(s.physical_dome(weather, across * e.cos() + Vec3::Y * e.sin()));
            assert!(Vec3::from_array(s.physical_dome_at(weather, e.sin())).abs_diff_eq(want, 1e-6 * (1.0 + want.max_element())), "{hour}: 20 degrees");
            assert!(s.physical_dome_at(weather, f32::NAN).iter().all(|v| v.is_finite()), "a broken elevation is the horizon");
        }
    }

    #[test]
    fn physical_sky_clearness_separates_clear_cloudy_and_stylized_skies() {
        let mut s = authored_session_sky();
        s.climate.sunrise = (5.0, 7.0);
        s.climate.sunset = (18.0, 20.0);
        s.hour = 13.0;
        let sky_colors = |rgb: [u8; 3]| {
            let mut cols = vec![vec![[0, 0, 0]; 4]; 10];
            cols[ColorType::SkyUpper as usize] = vec![rgb; 4];
            cols
        };
        s.weather = Weather {
            classification: 1,
            fog: [5_000.0, 120_000.0, 0.0, 0.0, 1.0, 1.0],
            colors: sky_colors([40, 46, 255]),
            ..default()
        };
        assert!(s.physical_sky_clearness() > 0.9, "clear desert weather");

        s.weather.classification = 4;
        s.weather.rainy = true;
        assert!(s.physical_sky_clearness() <= 0.3, "rainy weather lowers clearness");

        s.weather.classification = 2;
        s.weather.rainy = false;
        s.weather.fog[1] = 10_000.0;
        assert!(s.physical_sky_clearness() < 0.5, "foggy overcast weather lowers clearness");

        s.weather = Weather {
            classification: 1,
            fog: [5_000.0, 120_000.0, 0.0, 0.0, 1.0, 1.0],
            colors: sky_colors([180, 35, 25]),
            ..default()
        };
        assert!(s.physical_sky_clearness() <= 0.3, "stylized crimson sky stays faithful: {}", s.physical_sky_clearness());
    }

    /// [`SkyState::physical_sky_clearness`] as it was before #8598 (each weather's record fog),
    /// copied here to hold the change bit for bit while no script and no code mod changes the fog.
    fn old_physical_sky_clearness(s: &SkyState) -> f32 {
        let sun_y = s.sun_dir().y;
        let weather_clearness = |w: &Weather| -> f32 {
            let class_factor = if w.rainy || (w.classification & 4) != 0 {
                0.25
            } else if (w.classification & 2) != 0 {
                0.55
            } else {
                1.0
            };
            let fog_factor = w.fog_at(&s.climate, s.hour).map_or(1.0, |(_, far)| smoothstep(4_000.0, 28_000.0, far).clamp(0.25, 1.0));
            let blueness = if sun_y > 0.08 {
                let u = w.color(&s.climate, ColorType::SkyUpper, s.hour);
                let sum = u[0] + u[1] + u[2];
                if sum > 1e-4 { (((u[2] - u[0] * 0.8) / sum) * 3.0 + 0.5).clamp(0.15, 1.0) } else { 1.0 }
            } else {
                1.0
            };
            class_factor * fog_factor * blueness
        };
        let cur = weather_clearness(&s.weather);
        let blended = match &s.look.prev {
            Some(p) => {
                let old = weather_clearness(p);
                old + (cur - old) * s.look.fade
            }
            None => cur,
        };
        blended.clamp(0.05, 1.0)
    }

    /// Weathers for the clearness's fog: a clear one, a near-fogged one, one without fog and a
    /// rainy one, each with a blue upper sky and a form id of its own (made-up values).
    fn clearness_weathers() -> Vec<Weather> {
        let mut cols = vec![vec![[0, 0, 0]; 4]; 10];
        cols[ColorType::SkyUpper as usize] = vec![[50, 60, 250]; 4];
        let w = |form_id: u32, fog: [f32; 6]| Weather { form_id, classification: 1, fog, colors: cols.clone(), ..default() };
        vec![
            w(0x10, [4_000.0, 110_000.0, 0.0, 0.0, 1.0, 1.0]),
            w(0x11, [1_500.0, 9_000.0, 700.0, 21_000.0, 0.65, 0.85]),
            w(0x12, [0.0; 6]),
            Weather { rainy: true, classification: 4, ..w(0x13, [-200.0, 55_000.0, -200.0, 55_000.0, 0.45, 0.45]) },
        ]
    }

    /// A sky at 13:00 under a climate with made-up sunrise and sunset, outside a fade.
    fn clearness_sky() -> SkyState {
        let mut s = SkyState::default();
        s.climate.sunrise = (5.0, 7.0);
        s.climate.sunset = (18.0, 20.0);
        s.hour = 13.0;
        s.look.prev = None;
        s.look.fade = 1.0;
        s
    }

    #[test]
    fn physical_sky_clearness_without_a_scripts_or_a_code_mods_fog_is_unchanged_bit_for_bit() {
        let weathers = clearness_weathers();
        let mut s = clearness_sky();
        s.weather_fog_overrides.insert(0x99, [Some(1_500.0), Some(9_000.0), None, None, None, None]);
        // A code mod that sets no fog field (an ambient strength, a cloud opacity) changes nothing.
        let no_fog_mod = crate::codemod_weather::CodemodSkyOverride { ambient_intensity: Some(1.3), cloud_opacity: Some(0.5), ..Default::default() };
        for (codemod, fog_override) in [(None, None), (None, Some((300.0, 9_000.0))), (Some(no_fog_mod.clone()), None), (Some(no_fog_mod), Some((300.0, 9_000.0)))] {
            s.codemod_override = codemod.map(Box::new);
            s.fog_override = fog_override;
            for hour in [0.0, 5.5, 6.0, 9.25, 13.0, 18.5, 19.75, 22.0] {
                s.hour = hour;
                for cur in &weathers {
                    s.weather = cur.clone();
                    s.look.prev = None;
                    s.look.fade = 1.0;
                    assert_eq!(s.physical_sky_clearness().to_bits(), old_physical_sky_clearness(&s).to_bits(), "{hour} {:x}", cur.form_id);
                    for prev in &weathers {
                        s.look.prev = Some(prev.clone());
                        for fade in [0.0, 0.3, 0.5, 1.0] {
                            s.look.fade = fade;
                            assert_eq!(s.physical_sky_clearness().to_bits(), old_physical_sky_clearness(&s).to_bits(), "{hour} {fade}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn physical_sky_clearness_reads_a_scripts_and_a_code_mods_fog() {
        let clear = clearness_weathers()[0].clone();
        let near_fogged = Weather { fog: [4_000.0, 9_000.0, 0.0, 0.0, 1.0, 1.0], ..clear.clone() };
        let mut s = clearness_sky();
        s.weather = near_fogged.clone();
        let fogged = s.physical_sky_clearness();
        s.weather = clear.clone();
        let open = s.physical_sky_clearness();
        assert!(fogged < open, "{fogged} {open}");
        // A script's fog far of 9,000 on the clear weather: the near-fogged weather's clearness.
        s.weather_fog_overrides.insert(clear.form_id, [None, Some(9_000.0), None, None, None, None]);
        assert_eq!(s.physical_sky_clearness(), fogged);
        s.weather_fog_overrides.clear();
        // A code mod's fog end of 9,000 does the same; its density 0 clears it as no fog does.
        s.codemod_override = Some(Box::new(crate::codemod_weather::CodemodSkyOverride { fog_end: Some(9_000.0), ..Default::default() }));
        assert_eq!(s.physical_sky_clearness(), fogged);
        s.codemod_override.as_mut().unwrap().fog_density = Some(0.0);
        let mut none = clearness_sky();
        none.weather = Weather { fog: [0.0; 6], ..clear.clone() };
        assert_eq!(s.physical_sky_clearness(), none.physical_sky_clearness());
        s.codemod_override.as_mut().unwrap().fog_density = Some(0.5);
        let half = s.physical_sky_clearness();
        assert!(fogged < half && half < none.physical_sky_clearness(), "{fogged} {half}");
    }

    #[test]
    fn physical_sky_clearness_in_a_fade_reads_a_scripts_fog_for_the_changed_weather_only() {
        let plain = clearness_weathers()[0].clone();
        let scripted = Weather { form_id: 0x20, ..plain.clone() };
        let mut alone = clearness_sky();
        alone.weather = plain.clone();
        let open = alone.physical_sky_clearness();
        alone.weather = Weather { fog: [4_000.0, 9_000.0, 0.0, 0.0, 1.0, 1.0], ..plain.clone() };
        let fogged = alone.physical_sky_clearness();
        let mut s = clearness_sky();
        s.weather_fog_overrides.insert(0x20, [None, Some(9_000.0), None, None, None, None]);
        for (from, to, want_from, want_to) in [(&plain, &scripted, open, fogged), (&scripted, &plain, fogged, open)] {
            s.look.prev = Some(from.clone());
            s.weather = to.clone();
            for fade in [0.0, 0.25, 0.5, 1.0] {
                s.look.fade = fade;
                let want = (want_from + (want_to - want_from) * fade).clamp(0.05, 1.0);
                assert!((s.physical_sky_clearness() - want).abs() < 1e-6, "{fade}: {} {want}", s.physical_sky_clearness());
            }
        }
    }

    fn assert_fog_falloff(actual: &FogFalloff, expected: &FogFalloff) {
        assert_eq!(format!("{actual:?}"), format!("{expected:?}"));
    }

    /// #5330: an interior of Calvert Mansion's kind (made-up values: fog 0..2,000, power 0.5,
    /// no template) gets a straight-line fog from 0 to 2,000; the stored power is not drawn.
    #[test]
    fn interior_fog_draws_a_straight_line_with_a_stored_power_under_one() {
        let room = fnv_world::lighting::CellLighting {
            fog_color: [80, 64, 40],
            fog_near: 0.0,
            fog_far: 2000.0,
            fog_power: 0.5,
            directional_fade: 1.0,
            ..Default::default()
        };
        let mut sky = SkyState::default();
        sky.set_interior(Some(room));
        let mut fog = DistanceFog::default();
        apply_cell_fog(&sky, &mut fog, 1.0, false);
        assert_eq!(fog.color.alpha(), 1.0);
        assert_fog_falloff(&fog.falloff, &crate::fog::falloff(0.0, 2000.0, 1.0, false, 1.0));
        match fog.falloff {
            FogFalloff::Atmospheric { extinction, .. } => assert_eq!(extinction, Vec3::new(0.0, 2000.0, 1.0)),
            FogFalloff::Linear { start, end } => assert_eq!((start, end), (0.0, 2000.0)),
            other => panic!("unexpected fog falloff {other:?}"),
        }
    }

    #[test]
    fn interior_zero_fog_range_disables_fog_instead_of_clamping_to_one_unit() {
        // Synthetic reproduction of #3038: an interior cell with no lighting template and
        // stored fog range 0..0 with black fog colour must not saturate the room at >=1 unit.
        let cell = fnv_world::lighting::CellLighting {
            ambient: [55, 50, 45],
            fog_color: [0, 0, 0],
            fog_near: 0.0,
            fog_far: 0.0,
            fog_power: 1.0,
            ..Default::default()
        };
        assert!(!interior_fog_active(cell));
        let mut sky = SkyState::default();
        sky.set_interior(Some(cell));
        for no_interior_fog in [false, true] {
            // Start from an opaque underwater-like fog to also cover exiting water into a 0..0 cell.
            let mut fog = DistanceFog {
                color: Color::srgba(0.2, 0.4, 0.3, 1.0),
                falloff: crate::fog::falloff(0.0, 700.0, 1.0, false, 1.0),
                ..default()
            };
            apply_cell_fog(&sky, &mut fog, 1.0, no_interior_fog);
            assert_eq!(fog.color.alpha(), 0.0, "unset 0..0 interior fog must disable fog via alpha 0");
            assert_fog_falloff(&fog.falloff, &crate::fog::falloff(0.0, NO_FOG_FAR, 1.0, false, 1.0));
            for dist in [1.0_f32, 10.0, 500.0] {
                let effective_share = crate::fog::share(0.0, NO_FOG_FAR, 1.0, dist) * fog.color.alpha();
                assert_eq!(effective_share, 0.0, "effective fog share at {dist} units");
            }
        }
    }

    #[test]
    fn interior_degenerate_and_inverted_fog_ranges_disable_fog() {
        for (near, far) in [(500.0, 500.0), (500.0, 100.0), (-50.0, 0.0), (0.0, -10.0), (f32::NAN, 100.0), (0.0, f32::NAN)] {
            let cell = fnv_world::lighting::CellLighting {
                fog_color: [10, 20, 30],
                fog_near: near,
                fog_far: far,
                fog_power: 1.0,
                ..Default::default()
            };
            assert!(!interior_fog_active(cell), "range {near}..{far} should be inactive");
            let mut sky = SkyState::default();
            sky.set_interior(Some(cell));
            let mut fog = DistanceFog::default();
            apply_cell_fog(&sky, &mut fog, 1.0, false);
            assert_eq!(fog.color.alpha(), 0.0, "range {near}..{far}");
            assert_fog_falloff(&fog.falloff, &crate::fog::falloff(0.0, NO_FOG_FAR, 1.0, false, 1.0));
        }
    }

    #[test]
    fn interior_active_fog_range_preserves_opaque_fog_and_no_interior_fog_tweak() {
        // Template-inherited interior range (e.g. 64..6500): remains opaque and active.
        let active = fnv_world::lighting::CellLighting {
            fog_color: [134, 134, 128],
            fog_near: 64.0,
            fog_far: 6500.0,
            fog_power: 1.0,
            ..Default::default()
        };
        assert!(interior_fog_active(active));
        let mut sky = SkyState::default();
        sky.set_interior(Some(active));
        let mut fog = DistanceFog::default();
        apply_cell_fog(&sky, &mut fog, 1.0, false);
        assert_eq!(fog.color.alpha(), 1.0);
        assert_fog_falloff(&fog.falloff, &crate::fog::falloff(64.0, 6500.0, 1.0, false, 1.0));

        // Negative near with positive far stays active with near clamped to 0.
        let neg_near = fnv_world::lighting::CellLighting {
            fog_color: [80, 90, 100],
            fog_near: -100.0,
            fog_far: 2000.0,
            fog_power: 1.2,
            ..Default::default()
        };
        assert!(interior_fog_active(neg_near));
        sky.set_interior(Some(neg_near));
        apply_cell_fog(&sky, &mut fog, 1.0, false);
        assert_eq!(fog.color.alpha(), 1.0);
        // The stored power 1.2 is not drawn indoors (#5330, fog.rs `interior_power`).
        assert_fog_falloff(&fog.falloff, &crate::fog::falloff(0.0, 2000.0, 1.0, false, 1.0));

        // No Interior Fog tweak on an active interior range keeps opaque colour with NO_FOG_FAR.
        let tweaked = fnv_world::lighting::CellLighting {
            fog_color: [120, 40, 20],
            fog_near: 27.0,
            fog_far: 1900.0,
            fog_power: 1.7,
            ..Default::default()
        };
        sky.set_interior(Some(tweaked));
        apply_cell_fog(&sky, &mut fog, 1.0, true);
        assert_eq!(fog.color.alpha(), 1.0);
        assert_fog_falloff(&fog.falloff, &crate::fog::falloff(27.0, NO_FOG_FAR, 1.0, false, 1.0));
    }
    #[test]
    fn physical_sun_pcss_size_is_none_off_physical_and_softens_at_golden_hour() {
        assert_eq!(physical_sun_pcss_size(0.5, false), None);
        assert_eq!(physical_sun_pcss_size(0.1, false), None);
        let low = physical_sun_pcss_size(0.15, true).expect("physical low sun");
        let mid = physical_sun_pcss_size(0.45, true).expect("physical mid sun");
        let high = physical_sun_pcss_size(0.85, true).expect("physical noon sun");
        assert!(low > mid && mid > high, "golden hour penumbra softens smoothly: {low} > {mid} > {high}");
        assert!((low - 0.032).abs() < 1e-5 && (high - 0.018).abs() < 1e-5);
        // Moon (negative sun_y) uses symmetric elevation magnitude.
        assert_eq!(physical_sun_pcss_size(-0.5, true), physical_sun_pcss_size(0.5, true));
    }

    /// #6076: the Fast shadow filter row takes the plain filter under Physical lighting, not the
    /// soft (contact-hardening) sun shadow path, though the sun keeps its soft size. The row is
    /// `Hardware2x2`, whose view key gives the shader `SHADOW_FILTER_METHOD_HARDWARE_2X2`, which
    /// compiles the soft branch of `sample_directional_cascade` out.
    #[test]
    fn fast_shadow_filter_row_removes_the_soft_sun_shadow_path() {
        let fast = crate::graphics::SHADOW_FILTERS.iter().find(|(name, _)| *name == "Fast").expect("the Fast row");
        assert_eq!(fast.1, bevy::light::ShadowFilteringMethod::Hardware2x2);
        assert!(physical_sun_pcss_size(0.5, true).is_some(), "the sun keeps its soft size; the shader drops the path");

        let mesh = include_str!("../../vendor/bevy_pbr/src/render/mesh.rs");
        assert!(
            mesh.contains("if shadow_filter_method == MeshPipelineKey::SHADOW_FILTER_METHOD_HARDWARE_2X2 {\n            shader_defs.push(\"SHADOW_FILTER_METHOD_HARDWARE_2X2\".into());")
                || mesh.contains("if shadow_filter_method == MeshPipelineKey::SHADOW_FILTER_METHOD_HARDWARE_2X2 {\r\n            shader_defs.push(\"SHADOW_FILTER_METHOD_HARDWARE_2X2\".into());"),
            "Hardware2x2 views get the SHADOW_FILTER_METHOD_HARDWARE_2X2 shader def"
        );

        let shadows = include_str!("../../vendor/bevy_pbr/src/render/shadows.wesl");
        let start = shadows.find("fn sample_directional_cascade(").expect("sample_directional_cascade");
        let body = &shadows[start..];
        let body = &body[..body.find("\nfn ").unwrap_or(body.len())];
        let soft = body.find("if ((*light).soft_shadow_size > 0.0 && cascade_index < 2u)").expect("the soft sun shadow branch");
        let guard = body[..soft].trim_end().lines().last().map(str::trim);
        assert_eq!(guard, Some("@if(!SHADOW_FILTER_METHOD_HARDWARE_2X2)"), "the soft branch is compiled out under the Fast filter");
        assert_eq!(body.matches("nvf_sample_directional_pcss(").count(), 1, "the guarded branch is the only soft path");
    }

    /// #6076 review: where the soft sun shadow's search taps find no blocker the fragment takes
    /// the camera's plain filter, never lit at once, so thin casters between the taps keep
    /// their shadow (as Bevy's own PCSS still filters there).
    #[test]
    fn soft_sun_shadow_without_a_blocker_takes_the_plain_filter() {
        let src = include_str!("../../vendor/bevy_pbr/src/render/shadow_sampling.wesl");
        let start = src.find("fn nvf_sample_directional_pcss(").expect("nvf_sample_directional_pcss");
        let body = &src[start..];
        let body = &body[..body.find("\nfn ").unwrap_or(body.len())];
        let no_blocker = body.find("if (blocker_count <= 0.0) {").expect("the no-blocker branch");
        let branch = &body[no_blocker..];
        let branch = &branch[..branch.find('}').expect("the branch's end")];
        assert!(
            branch.contains("return sample_shadow_map(light_local, depth, array_index, frag_coord_xy, texel_size, false);"),
            "the no-blocker branch filters: {branch}"
        );
        assert!(!branch.contains("return 1.0"), "never lit at once: {branch}");
    }

    #[test]
    fn visual_preset_sky_color_and_fog_density_keep_default_exact() {
        let c = [0.25, 0.5, 0.8];
        assert_eq!(apply_sky_color_preset(c, 1.0, 1.0), c);
        let grey = apply_sky_color_preset(c, 1.0, 0.0);
        let luma = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
        assert!((grey[0] - luma).abs() < 1e-6 && (grey[1] - luma).abs() < 1e-6 && (grey[2] - luma).abs() < 1e-6);
        let bright = apply_sky_color_preset(c, 1.5, 1.0);
        assert!((bright[0] - c[0] * 1.5).abs() < 1e-6 && (bright[2] - c[2] * 1.5).abs() < 1e-6);

        let active = fnv_world::lighting::CellLighting {
            fog_color: [100, 110, 120],
            fog_near: 100.0,
            fog_far: 2000.0,
            fog_power: 1.0,
            ..Default::default()
        };
        let mut sky = SkyState::default();
        sky.set_interior(Some(active));
        let mut fog = DistanceFog::default();
        apply_cell_fog_scaled(&sky, &mut fog, 1.0, false, 2.0, 1.0, 1.0);
        assert_eq!(fog.color.alpha(), 1.0);
        assert_fog_falloff(&fog.falloff, &crate::fog::falloff(50.0, 1000.0, 1.0, false, 1.0));
        apply_cell_fog_scaled(&sky, &mut fog, 1.0, false, 0.0, 1.0, 1.0);
        assert_eq!(fog.color.alpha(), 0.0);
        // A tiny positive fog_density (1e-35) is under the clear threshold (1e-4): cleared like 0,
        // never 1 / 1e-35 (which would overflow to INF).
        apply_cell_fog_scaled(&sky, &mut fog, 1.0, false, 1e-35, 1.0, 1.0);
        assert_eq!(fog.color.alpha(), 0.0);
        // Just above the threshold (2e-4) the fog is kept and scaled about 5,000 times farther:
        // finite near and far, the cell's alpha.
        apply_cell_fog_scaled(&sky, &mut fog, 1.0, false, 2e-4, 1.0, 1.0);
        assert_eq!(fog.color.alpha(), 1.0);
        let s = 1.0 / 2e-4_f32;
        assert!(s.is_finite() && (s - 5_000.0).abs() < 1.0);
        assert_fog_falloff(&fog.falloff, &crate::fog::falloff(100.0 * s, (2000.0 * s).max(100.0 * s + 1.0), 1.0, false, 1.0));
        // Outdoors the same: kept, finite, the weather's strength.
        let out = SkyState { fog_override: Some((300.0, 90_000.0)), ..Default::default() };
        let mut fog = DistanceFog::default();
        apply_cell_fog_scaled(&out, &mut fog, 1.0, false, 2e-4, 1.0, 1.0);
        assert_eq!(fog.color.alpha(), 1.0);
        let (near, far) = match fog.falloff {
            FogFalloff::Atmospheric { extinction, .. } => (extinction.x, extinction.y),
            FogFalloff::Linear { start, end } => (start, end),
            other => panic!("{other:?}"),
        };
        assert!(near.is_finite() && far.is_finite() && far > near && far > 90_000.0 * 4_000.0, "{near} {far}");
        apply_cell_fog_scaled(&out, &mut fog, 1.0, false, 1e-35, 1.0, 1.0);
        assert_eq!(fog.color.alpha(), 0.0);
    }

    #[test]
    fn sun_depth_bias_and_temporal_filter_are_scaled_to_game_units() {
        const SPOT_SHADOW_TEXEL_SIZE: f32 = 0.013_427_734;
        assert!((SUN_DEPTH_BIAS - 1.4).abs() < 1e-5, "0.02 m * 70 u/m = 1.4 u: {SUN_DEPTH_BIAS}");
        const {
            assert!(SUN_DEPTH_BIAS > DirectionalLight::DEFAULT_SHADOW_DEPTH_BIAS * 10.0);
            assert!(
                crate::player_body::ARMS_SHADE_DEPTH_BIAS > DirectionalLight::DEFAULT_SHADOW_DEPTH_BIAS * 5.0
                    && crate::player_body::ARMS_SHADE_DEPTH_BIAS < SUN_DEPTH_BIAS * 0.5
            );
        }
        // A Rust copy of the maths of `calculate_uv_offset_scale_jimenez_fourteen` in
        // engine/vendor/bevy_pbr/src/render/shadow_sampling.wesl (#6216), with `blur_size` 1
        // and the result in texels (not divided by the map's side). The maths is not compiled
        // or run from the shader here, so a change to that function must be repeated in this
        // closure by hand; `the_temporal_filter_takes_the_light_kind_from_its_caller` below
        // reads the shader's source for the flag. Since #7061 the caller passes `is_spot`.
        let temporal_texels = |texel_size: f32, world_view: bool, is_spot: bool| {
            let is_world_dir = world_view && !is_spot;
            let texel_m = if is_world_dir { (texel_size / crate::flashlight::UNITS_PER_METRE).max(0.00390625) } else { texel_size };
            let f = 0.015 + (texel_m - 0.00390625) / (0.022949219 - 0.00390625) * (0.035 - 0.015);
            f / texel_m
        };
        // Cascade 0 @ 2048 (~0.7 u/texel): restores Bevy's ~2.1 texel radius instead of ~1.05.
        let c0 = temporal_texels(0.7, true, false);
        assert!(c0 > 1.8 && c0 < 2.5, "C0 temporal radius: {c0}");
        // Fine cascades (ArmsShade @ 4096 ~0.11 u/texel, zoomed ~0.05 u/texel) stay capped at ~3.84 texels.
        for fine in [0.22, 0.11, 0.05] {
            let r = temporal_texels(fine, true, false);
            assert!((r - 3.84).abs() < 0.01, "fine cascade {fine} capped at Bevy max: {r}");
        }
        // Spot light and non-world views stay unchanged.
        assert!(
            (temporal_texels(SPOT_SHADOW_TEXEL_SIZE, true, true) - temporal_texels(SPOT_SHADOW_TEXEL_SIZE, false, true)).abs()
                < 1e-6
        );
        // #7061: a cascade 55 units across on a 4096 map has the spot constant's texel size
        // bit for bit [checked by arithmetic: 55/4096 = 0.013427734375]; it is filtered as a
        // directional cascade (metres, clamped: ~3.84 texels), not as a spot light (~1.9).
        let cascade_55 = 55.0_f32 / 4096.0;
        assert_eq!(cascade_55, SPOT_SHADOW_TEXEL_SIZE);
        let as_cascade = temporal_texels(cascade_55, true, false);
        let as_spot = temporal_texels(cascade_55, true, true);
        assert!((as_cascade - 3.84).abs() < 0.01, "55-unit cascade filtered as a cascade: {as_cascade}");
        assert!(as_spot < 2.0, "the spot light's radius stays Bevy's: {as_spot}");
    }

    /// #7061: `calculate_uv_offset_scale_jimenez_fourteen` takes the light's kind from its
    /// caller (`is_spot`), never from comparing `texel_size` with `SPOT_SHADOW_TEXEL_SIZE`,
    /// and every spot call site passes `true`, every cascade call site `false`.
    #[test]
    fn the_temporal_filter_takes_the_light_kind_from_its_caller() {
        // A Windows checkout may have CRLF line endings.
        let sampling = include_str!("../../vendor/bevy_pbr/src/render/shadow_sampling.wesl").replace("\r\n", "\n");
        let start = sampling.find("fn calculate_uv_offset_scale_jimenez_fourteen(").expect("the function");
        let body = &sampling[start..];
        let body = &body[..body.find("\nfn ").unwrap_or(body.len())];
        assert!(body.contains("is_spot: bool"), "{body}");
        assert!(body.contains("&& !is_spot;"), "{body}");
        assert!(!body.contains("abs(texel_size - SPOT_SHADOW_TEXEL_SIZE)"), "{body}");

        let shadows = include_str!("../../vendor/bevy_pbr/src/render/shadows.wesl").replace("\r\n", "\n");
        let fog = include_str!("../../vendor/bevy_pbr/src/volumetric_fog/volumetric_fog.wesl").replace("\r\n", "\n");
        let nif = include_str!("../../nvf-assets/src/nif_material.wesl").replace("\r\n", "\n");
        // Spot lights: both of `shadows.wesl`'s spot calls and the volumetric fog's.
        assert_eq!(shadows.matches("SPOT_SHADOW_TEXEL_SIZE,\n            (*light).soft_shadow_size,\n            true,").count(), 1);
        assert_eq!(shadows.matches("SPOT_SHADOW_TEXEL_SIZE,\n        true,\n    );").count(), 1);
        assert_eq!(fog.matches("SPOT_SHADOW_TEXEL_SIZE,\n        true,\n    );").count(), 1);
        // Directional cascades.
        assert_eq!(shadows.matches("        texel_size,\n        false,\n    );").count(), 1);
        assert_eq!(nif.matches("(*cascade).texel_size, false);").count(), 1);
        assert_eq!(sampling.matches("frag_coord_xy, texel_size, false);").count(), 2);
    }

    #[test]
    fn smooth_sun_tracks_sub_step_clock_and_holds_in_photo_mode() {
        let mut app = App::new();
        app.init_resource::<Assets<ShaderBuffer>>();
        let mut sky = SkyState::default();
        sky.climate.sunrise = (6.0, 7.0);
        sky.climate.sunset = (18.0, 19.0);
        sky.set_hour(10.0, true);
        let init = smooth_sun_value(sky.sun_light_dir());
        let handle = app.world_mut().resource_mut::<Assets<ShaderBuffer>>().add(ShaderBuffer::new(
            vec![init],
            RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
        ));
        app.insert_resource(sky)
            .insert_resource(SmoothSkySun(handle.clone()))
            .insert_resource(nvf_play::photo_mode::PhotoMode::default())
            .add_systems(Update, sync_smooth_sun);

        app.update();
        let at_start = app.world().resource::<Assets<ShaderBuffer>>().get(&handle).unwrap().cast_slice::<[f32; 4]>().unwrap()[0];
        assert_eq!(at_start, init);

        // Advance less than a half-minute step: `sky.hour` stays at 10.0, `smooth_sun` advances.
        // The day stays the sky's own (0): a later day would read as a whole-day wait (#5483)
        // and step the sky's hour.
        let sub_step = 10.0 + 1.0 / 360.0;
        app.world_mut().resource_mut::<SkyState>().follow_game_clock(sub_step, 0.0);
        assert_eq!(app.world().resource::<SkyState>().hour, 10.0);
        let expected = smooth_sun_value(app.world().resource::<SkyState>().sun_light_dir());
        assert_ne!(expected, at_start);
        app.update();
        let after_sub = app.world().resource::<Assets<ShaderBuffer>>().get(&handle).unwrap().cast_slice::<[f32; 4]>().unwrap()[0];
        assert_eq!(after_sub, expected);

        // Holding the view in photo mode freezes the smooth sun buffer until released.
        {
            let mut photo = app.world_mut().resource_mut::<nvf_play::photo_mode::PhotoMode>();
            photo.on = true;
            photo.coop = true;
        }
        let held_step = 10.0 + 2.0 / 360.0;
        app.world_mut().resource_mut::<SkyState>().follow_game_clock(held_step, 0.0);
        app.update();
        let while_held = app.world().resource::<Assets<ShaderBuffer>>().get(&handle).unwrap().cast_slice::<[f32; 4]>().unwrap()[0];
        assert_eq!(while_held, expected);

        // Releasing photo mode catches up to the live clock immediately.
        app.world_mut().resource_mut::<nvf_play::photo_mode::PhotoMode>().on = false;
        let expected_released = smooth_sun_value(app.world().resource::<SkyState>().sun_light_dir());
        assert_ne!(expected_released, expected);
        app.update();
        let after_release = app.world().resource::<Assets<ShaderBuffer>>().get(&handle).unwrap().cast_slice::<[f32; 4]>().unwrap()[0];
        assert_eq!(after_release, expected_released);
    }

    #[test]
    fn update_night_sky_moves_moon_between_half_minute_steps() {
        let mut app = App::new();
        app.init_resource::<Assets<SkyMaterial>>();
        let mut sky = SkyState::default();
        sky.climate.sunrise = (6.0, 7.0);
        sky.climate.sunset = (18.0, 19.0);
        sky.climate.moons = 64;
        sky.set_hour(22.0, true);
        let dir0 = -sky.sun_light_dir();
        assert!(dir0.y > MOON_HIDDEN_Y);
        let moon_mat = app.world_mut().resource_mut::<Assets<SkyMaterial>>().add(moon_material());
        app.insert_resource(sky)
            .insert_resource(nvf_play::photo_mode::PhotoMode::default())
            .add_systems(Update, update_night_sky);
        app.world_mut().spawn((FlyCam { yaw: 0.0, pitch: 0.0, speed: 0.0 }, Transform::IDENTITY));
        let moon = app
            .world_mut()
            .spawn((
                MoonDisc { phases: vec![None; MOON_PHASES.len()], shown: None },
                MeshMaterial3d(moon_mat),
                Transform::IDENTITY,
            ))
            .id();

        app.update();
        let pos0 = app.world().entity(moon).get::<Transform>().unwrap().translation;
        assert!((pos0 - dir0 * SUN_DISTANCE).length() < 1e-2);

        // Sub-step advance (< 1/120 h): moon transform moves smoothly while `sky.hour` holds.
        // Same day as the sky's (0), so it is not read as a whole-day wait (#5483).
        app.world_mut().resource_mut::<SkyState>().follow_game_clock(22.0 + 1.0 / 360.0, 0.0);
        assert_eq!(app.world().resource::<SkyState>().hour, 22.0);
        let dir1 = -app.world().resource::<SkyState>().sun_light_dir();
        app.update();
        let pos1 = app.world().entity(moon).get::<Transform>().unwrap().translation;
        assert!((pos1 - dir1 * SUN_DISTANCE).length() < 1e-2);
        assert!((pos1 - pos0).length() > 1.0, "moon disc must advance between half-minute steps");
    }

    /// #5857: the Mojave's climate (NVDefaultClimate TNAM: sunrise 06:00-08:00, sunset
    /// 18:00-20:00) with NVWastelandClear's Horizon and Fog columns (FalloutNV.esm WTHR NAM0,
    /// sunrise, day, sunset, night, high noon, midnight).
    fn mojave_dawn_sky(hour: f32) -> SkyState {
        let mut colors = vec![vec![[0u8; 3]; 6]; fnv_world::sky::COLOR_TYPES];
        colors[ColorType::Fog as usize] = vec![[137, 119, 150], [150, 168, 190], [175, 163, 184], [13, 11, 17], [150, 168, 190], [0, 0, 0]];
        colors[ColorType::Horizon as usize] = vec![[184, 156, 157], [221, 233, 236], [219, 192, 174], [71, 71, 88], [221, 233, 236], [43, 200, 213]];
        SkyState {
            climate: Climate { sunrise: (6.0, 8.0), sunset: (18.0, 20.0), ..Default::default() },
            weather: Weather { colors, ..Default::default() },
            hour,
            ..Default::default()
        }
    }

    /// A sky with climate `c` at `hour`, for its twilight gate's edge.
    fn sky_at(c: &Climate, hour: f32) -> SkyState {
        SkyState { climate: c.clone(), hour, ..Default::default() }
    }

    /// The twilight gate (clearness 1) at `hour` under `c`, with the edge the sky takes then.
    fn gate_at(c: &Climate, hour: f32) -> f32 {
        crate::atmo_luts::twilight_gate(sky_at(c, hour).twilight_gate_low(), climate_sun_y(c, hour), 1.0)
    }

    /// [`dawn_glow_share`] as it was before #8403, copied: the developer aid's `old` must give it.
    fn hold_before_8403(c: &Climate, hour: f32) -> f32 {
        let h = hour.rem_euclid(24.0);
        if h >= 12.0 || !h.is_finite() {
            return 1.0;
        }
        let begin = c.sunrise.0;
        if h < begin {
            return 0.0;
        }
        ((h - begin) / 0.05).clamp(0.0, 1.0)
    }

    /// The hours from `from` to `to` (both included) half a game minute apart, the steps the
    /// normal clock and the issue's time-lapse samples take (#8403).
    fn half_minutes(from: f64, to: f64) -> Vec<f32> {
        let n = ((to - from) * 120.0).round() as usize;
        (0..=n).map(|i| (from + i as f64 / 120.0) as f32).collect()
    }

    /// `hh:mm:ss` of a game hour, for messages.
    fn clock(h: f32) -> String {
        let s = (f64::from(h).rem_euclid(24.0) * 3600.0).round() as u32;
        format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    }

    /// The largest change from one sample to the next and the largest change of that change
    /// (a kink), with the hours they fall at: `(|d|, hour, |dd|, hour)`; `dd` at the middle sample.
    fn steps_of(hours: &[f32], v: &[f32]) -> (f32, f32, f32, f32) {
        let d: Vec<f32> = v.windows(2).map(|w| w[1] - w[0]).collect();
        let (mut big, mut big_at, mut kink, mut kink_at) = (0.0f32, hours[0], 0.0f32, hours[0]);
        for (i, x) in d.iter().enumerate() {
            if x.abs() > big {
                (big, big_at) = (x.abs(), hours[i + 1]);
            }
            if i > 0 && (x - d[i - 1]).abs() > kink {
                (kink, kink_at) = ((x - d[i - 1]).abs(), hours[i]);
            }
        }
        (big, big_at, kink, kink_at)
    }

    /// The hour of the top (`top`) or bottom of the climate's sun path, where the morning and
    /// evening halves meet ([`sun_climbing`]).
    fn turning_hour(c: &Climate, top: bool) -> f32 {
        let day = (c.sunset.1 - c.sunrise.0).clamp(1e-3, 24.0 - 1e-3);
        let t = if top { 0.5 * day } else { day + 0.5 * (24.0 - day) };
        (c.sunrise.0 + t).rem_euclid(24.0)
    }

    /// #5857: the dawn glow is held off until the climate's sunrise begins (05:53 showed a
    /// bright band along the horizon while TNAM still said night); since #8403 it comes in with
    /// the sun's height over [`DAWN_GLOW_RISE_Y`] (06:00 to about 06:16 in the Mojave), and the
    /// evening's glow after sunset end is left as it was. Morning and evening are the halves of
    /// the sun's path (the bottom at 01:00, the top at 13:00 in the Mojave).
    #[test]
    fn dawn_glow_waits_for_the_climates_sunrise() {
        let c = Climate { sunrise: (6.0, 8.0), sunset: (18.0, 20.0), ..Default::default() };
        assert_eq!((turning_hour(&c, false), turning_hour(&c, true)), (1.0, 13.0));
        for h in [1.0, 4.5, 5.65, 5.883, 5.999, 6.0] {
            assert_eq!(dawn_glow_share(&c, h), 0.0, "{h}");
        }
        for h in [6.3, 6.5, 7.0, 11.9, 12.0, 13.5, 19.0, 20.0, 20.2, 23.9, 0.5, 24.0 + 20.1] {
            assert_eq!(dawn_glow_share(&c, h), 1.0, "{h}");
        }
        assert_eq!(dawn_glow_share(&c, 5.883 - 24.0), 0.0, "the hour taken round the clock");
        assert_eq!(dawn_glow_share(&c, f32::NAN), 1.0, "no hour: the glow's own gate decides");
        // Half way up the rise, half the glow.
        let mut a = 6.0f32;
        while climate_sun_y(&c, a) < DAWN_GLOW_RISE_Y / 2.0 {
            a += 1e-4;
        }
        assert!((dawn_glow_share(&c, a) - 0.5).abs() < 0.01, "{}", dawn_glow_share(&c, a));
        // Rising: never a step back while the dawn comes in.
        let mut last = 0.0;
        for i in 0..=400 {
            let v = dawn_glow_share(&c, 5.9 + i as f32 * 0.001);
            assert!(v >= last, "{v} after {last}");
            last = v;
        }
        // The developer aid's old hold: on the clock over three minutes, 0 from midnight.
        SkySteps::scoped(SkySteps::Old, || {
            assert!((dawn_glow_share(&c, 6.0 + DAWN_GLOW_RAMP_HOURS / 2.0) - 0.5).abs() < 1e-4);
            assert_eq!(dawn_glow_share(&c, 6.0 + DAWN_GLOW_RAMP_HOURS), 1.0);
            assert_eq!(dawn_glow_share(&c, 0.5), 0.0);
        });
        // The sky's glow colours: black at 05:53, the weather's sunrise colours from 06:18
        // and its sunset colours at 20:10 (after sunset end, as the original's dusk sky).
        let at = |h: f32| mojave_dawn_sky(h).twilight_colours();
        assert_eq!(at(5.883).horizon, Vec3::ZERO);
        assert_eq!(at(5.883).upper, Vec3::ZERO);
        for h in [6.3, 20.17] {
            assert!(at(h).horizon.min_element() > 0.1 && at(h).upper.min_element() > 0.05, "{h}: {:?}", at(h));
        }
        // So the physical sky draws no glow toward the dawn horizon at 05:53 (the sun 3° under
        // it, inside the glow's own gate).
        let sky = mojave_dawn_sky(5.883);
        let sun = sky.sun_dir().normalize();
        assert!(crate::atmo_luts::twilight_gate(sky.twilight_gate_low(), sun.y, 1.0) > 0.5, "the gate alone would draw it: {}", sun.y);
        let east = Vec3::new(sun.x, 0.0, sun.z).normalize() + Vec3::Y * 0.02;
        assert_eq!(twilight_glow(east, sun, 1.0, sky.twilight_colours()), Vec3::ZERO);
        assert!(twilight_glow(east, sun, 1.0, mojave_dawn_sky(20.17).twilight_colours()).max_element() > 0.0);
        // The log line the smoke scenarios read.
        let line = sky.twilight_line();
        assert!(line.starts_with("twilight glow x0.00 (gate 0.") && line.ends_with(", dawn hold 0.00, sunrise begins 06:00)"), "{line}");
        let dusk = mojave_dawn_sky(20.17).twilight_line();
        assert!(dusk.contains(", dawn hold 1.00, sunrise begins 06:00)") && !dusk.contains("(gate 0.00"), "{dusk}");
    }

    /// #8403: the sun stands at the horizon when the climate's sunrise begins, whatever the
    /// climate (fnv_world::sky::sun_direction: the path's angle is 0 there), so the hold on the
    /// sun's height starts from nothing there; from the bottom of the sun's path to sunrise
    /// begin the hold is 0 in both sets of terms; and at both ends of the morning half the sun
    /// is far from the horizon, so the gate is 0 there with either edge and gate times hold has
    /// no step where the halves meet.
    #[test]
    fn dawn_hold_starts_at_sunrise_begin_for_any_climate() {
        // Sunset end at 17:00 puts the path's lowest point before midnight (23:30).
        assert_eq!(turning_hour(&Climate { sunrise: (6.0, 7.5), sunset: (15.5, 17.0), ..Default::default() }, false), 23.5);
        use crate::atmo_luts::{twilight_gate, TWILIGHT_GATE, TWILIGHT_GATE_LOW_DAWN};
        for (rise, set) in [((6.0, 8.0), (18.0, 20.0)), ((5.5, 7.0), (18.5, 21.0)), ((4.75, 6.5), (19.0, 20.5)), ((7.0, 9.0), (17.0, 19.0)), ((11.75, 13.0), (20.0, 22.0)), ((2.0, 3.0), (22.0, 23.5)), ((6.0, 7.5), (15.5, 17.0))] {
            let c = Climate { sunrise: rise, sunset: set, ..Default::default() };
            let begin = rise.0;
            let y0 = climate_sun_y(&c, begin);
            assert!(y0.abs() < 1e-6, "{rise:?}: the sun's height at sunrise begin is {y0:e}");
            assert_eq!(dawn_glow_share(&c, begin), 0.0, "{rise:?}: nothing at sunrise begin");
            let tick = 1.0 / 7200.0;
            assert!(dawn_glow_share(&c, begin + tick) < 1e-4, "{rise:?}: half a game second later {}", dawn_glow_share(&c, begin + tick));
            let bottom = turning_hour(&c, false);
            let night_to = if begin >= bottom { f64::from(begin) } else { f64::from(begin) + 24.0 };
            for h in half_minutes(f64::from(bottom) + 1.0 / 120.0, night_to - 1.0 / 120.0) {
                assert_eq!(dawn_glow_share(&c, h), 0.0, "{rise:?}: {}", clock(h));
            }
            // Where the halves meet the sun is 81 degrees from the horizon: the gate is 0 there
            // with either edge, so neither the hold's nor the edge's switch shows.
            for top in [false, true] {
                let h = turning_hour(&c, top);
                for t in [h - 1.0 / 120.0, h, h + 1.0 / 120.0] {
                    let y = climate_sun_y(&c, t);
                    assert!(y.abs() > 0.95, "{rise:?} {}: {y}", clock(t));
                    for low in [TWILIGHT_GATE[0], TWILIGHT_GATE_LOW_DAWN] {
                        assert_eq!(twilight_gate(low, y, 1.0), 0.0, "{rise:?} {}", clock(t));
                    }
                }
            }
        }
        // The Mojave at noon and midnight, as main split them: the gate is 0 with both edges.
        let c = Climate { sunrise: (6.0, 8.0), sunset: (18.0, 20.0), ..Default::default() };
        for h in [0.0, 12.0] {
            for low in [TWILIGHT_GATE[0], TWILIGHT_GATE_LOW_DAWN] {
                assert_eq!(twilight_gate(low, climate_sun_y(&c, h), 1.0), 0.0, "{}", clock(h));
            }
        }
        // Main's set: 0 from midnight to sunrise begin.
        SkySteps::scoped(SkySteps::Old, || {
            for h in half_minutes(0.0, 6.0 - 1.0 / 120.0) {
                assert_eq!(dawn_glow_share(&c, h), 0.0, "old {}", clock(h));
            }
        });
    }

    /// #8403: the hold follows the climate's own sun path, not a code mod's sun direction (a
    /// sun pinned under the horizon held the glow at 0 all morning and let it jump to 1 at
    /// noon); and a climate whose sunrise begins at 11:45 has no step at 12:00 in the hold, the
    /// glow's colours or the gate, half a game minute at a time from 11:30 to 13:30.
    #[test]
    fn dawn_hold_ignores_a_mods_sun_and_has_no_noon_step() {
        let mut sky = mojave_dawn_sky(7.0);
        let plain = sky.twilight_colours();
        sky.codemod_override = Some(Box::new(crate::codemod_weather::CodemodSkyOverride { sun_direction_game: Some([1.0, 0.0, -0.05]), ..Default::default() }));
        assert!(sky.sun_dir().normalize().y < 0.0, "the mod's sun is under the horizon");
        let pinned = sky.twilight_colours();
        assert_eq!((pinned.horizon, pinned.upper), (plain.horizon, plain.upper), "the mod's sun does not move the hold");
        assert_eq!(dawn_glow_share(&sky.climate, 7.0), 1.0);

        // Sunrise begins at 11:45 (the hold has reached 1 before noon) and at 11:54 (it is
        // still rising at noon).
        for (begin, rising_at_noon) in [(11.75f32, false), (11.9, true)] {
            let c = Climate { sunrise: (begin, 13.0), sunset: (20.0, 22.0), ..Default::default() };
            let hours = half_minutes(11.5, 13.5);
            let hold: Vec<f32> = hours.iter().map(|&h| dawn_glow_share(&c, h)).collect();
            let product: Vec<f32> = hours.iter().map(|&h| gate_at(&c, h) * dawn_glow_share(&c, h)).collect();
            let colours: Vec<f32> = hours
                .iter()
                .map(|&h| {
                    let mut s = mojave_dawn_sky(h);
                    s.climate = c.clone();
                    s.twilight_colours().horizon.x
                })
                .collect();
            let noon = hours.iter().position(|&h| (h - 12.0).abs() < 1e-4).unwrap();
            for (name, v) in [("hold", &hold), ("gate x hold", &product), ("glow colour", &colours)] {
                let (big, big_at, _, _) = steps_of(&hours, v);
                let d = |i: usize| (v[i + 1] - v[i]).abs();
                let at_noon = d(noon - 1).max(d(noon));
                let around = d(noon - 2).max(d(noon + 1));
                assert!(at_noon <= 1.5 * around + 1e-6, "{begin} {name}: {at_noon} at noon against {around} either side");
                let top = v.iter().copied().fold(0.0f32, f32::max).max(1.0);
                assert!(big <= 0.08 * top, "{begin} {name}: {big} at {}", clock(big_at));
            }
            assert_eq!(hold[noon] < 1.0, rising_at_noon, "{begin}: the hold at noon {}", hold[noon]);
            assert_eq!(*hold.last().unwrap(), 1.0);
        }
    }

    /// #8403: half a game minute at a time through 05:30-06:45 and 19:45-20:45 (the steps the
    /// normal clock and the issue's time-lapse take), the twilight glow's gate times the dawn
    /// hold changes by at most 0.05 of the full glow per step and that change by at most 0.01
    /// (no kink). The hold on the clock before #8403 (the developer aid's `old`) broke both at
    /// 06:00 and 06:03, a sixth of the glow per step switched on and off at once.
    #[test]
    fn dawn_glow_comes_in_without_a_step_or_a_kink() {
        let c = Climate { sunrise: (6.0, 8.0), sunset: (18.0, 20.0), ..Default::default() };
        let product = |hours: &[f32]| -> Vec<f32> { hours.iter().map(|&h| gate_at(&c, h) * dawn_glow_share(&c, h)).collect() };
        for (from, to) in [(5.5, 6.75), (19.75, 20.75)] {
            let hours = half_minutes(from, to);
            let (big, big_at, kink, kink_at) = steps_of(&hours, &product(&hours));
            assert!(big <= 0.05, "{} to {}: {big} in the step to {}", clock(hours[0]), clock(to as f32), clock(big_at));
            assert!(kink <= 0.01, "{} to {}: a kink of {kink} at {}", clock(hours[0]), clock(to as f32), clock(kink_at));
        }
        // The dawn's glow peaks after sunrise, under its full (0.647 at the shipped rise, against
        // 1.0 from 06:03 to 06:06 before #8403: a weaker sunrise glow).
        let dawn = product(&half_minutes(5.5, 6.75));
        let peak = dawn.iter().copied().fold(0.0f32, f32::max);
        assert!((0.6..0.7).contains(&peak), "the dawn's peak {peak}");
        assert_eq!(dawn[..=60].iter().copied().fold(0.0f32, f32::max), 0.0, "nothing before 06:00");
        // The old hold: a sixth of the glow in the step after 06:00, the slope's switch at 06:00
        // and again at 06:03.
        let hours = half_minutes(5.5, 6.75);
        let old = SkySteps::scoped(SkySteps::Old, || product(&hours));
        let (big, _, kink, _) = steps_of(&hours, &old);
        assert!(big > 0.15 && kink > 0.15, "old: {big} {kink}");
        let at = |h: f64| hours.iter().position(|&x| (f64::from(x) - h).abs() < 1e-4).unwrap();
        for h in [6.0, 6.05] {
            let i = at(h);
            let kink = (old[i + 1] - old[i]) - (old[i] - old[i - 1]);
            assert!(kink.abs() > 0.15, "old: the slope switches at {}: {kink}", clock(h as f32));
        }
    }

    /// #8403: in the evening the twilight gate's lower edge is -0.15: the dusk glow fades over
    /// 20:02-20:29 in the Mojave by at most 0.03 of the glow per half game minute (the old edge,
    /// -0.11, took 0.039 and ended at 20:21), a quarter of it is left at 20:20 and none at 20:30
    /// (the original still has western light at 20:20 and is near night by 20:30, #8279). In the
    /// morning the edge stays as before #8403, so the whole morning's gate (which the aerial
    /// perspective's lean takes without a hold) is the old set's bit for bit, 05:20-06:00 among it.
    /// Only the gate: the colour the air leans toward still takes the night floor's blend
    /// (05:44-05:54) and, from 06:00, the dawn hold's glow.
    #[test]
    fn dusk_glow_fades_by_20_30() {
        let c = Climate { sunrise: (6.0, 8.0), sunset: (18.0, 20.0), ..Default::default() };
        let gate = |h: f32| gate_at(&c, h);
        let hours = half_minutes(20.0, 20.0 + 35.0 / 60.0);
        let new: Vec<f32> = hours.iter().map(|&h| gate(h)).collect();
        let old: Vec<f32> = SkySteps::scoped(SkySteps::Old, || hours.iter().map(|&h| gate(h)).collect());
        let (big, big_at, _, _) = steps_of(&hours, &new);
        assert!(big <= 0.03, "{big} in the step to {}", clock(big_at));
        let (old_big, _, _, _) = steps_of(&hours, &old);
        assert!(old_big > 0.035, "the old edge: {old_big}");
        assert!(gate(20.5) < 0.02 && gate(20.0 + 20.0 / 60.0) > 0.2, "20:30 {} 20:20 {}", gate(20.5), gate(20.0 + 20.0 / 60.0));
        assert!(SkySteps::scoped(SkySteps::Old, || gate(20.0 + 20.0 / 60.0)) < 0.05, "the old edge left almost nothing at 20:20");
        for h in half_minutes(5.0 + 20.0 / 60.0, 6.0) {
            assert_eq!(sky_at(&c, h).twilight_gate_low(), crate::atmo_luts::TWILIGHT_GATE_LOW_DAWN);
            assert_eq!(gate(h).to_bits(), SkySteps::scoped(SkySteps::Old, || gate(h)).to_bits(), "the gate of the air's lean at {}", clock(h));
        }
        for h in half_minutes(1.0 + 1.0 / 120.0, 13.0 - 1.0 / 120.0) {
            assert_eq!(gate(h).to_bits(), SkySteps::scoped(SkySteps::Old, || gate(h)).to_bits(), "the morning at {}", clock(h));
        }
        assert_eq!(sky_at(&c, 20.2).twilight_gate_low(), crate::atmo_luts::TWILIGHT_GATE[0]);
    }

    /// [`mojave_dawn_sky`] with the colours the clouds' Physical light reads too: SkyUpper a
    /// deep blue at every hour (so the clearness stays 1 and its blueness switch at a sun height
    /// of 0.08 stays out of the measurement) and Sunlight warm by day, cool at night. Both are
    /// stand-ins for the test, not NVWastelandClear's values: the tests measure steps, not
    /// colours (#8403).
    fn mojave_full_sky(hour: f32) -> SkyState {
        let mut sky = mojave_dawn_sky(hour);
        sky.weather.colors[ColorType::SkyUpper as usize] = vec![[40, 46, 255]; 6];
        sky.weather.colors[ColorType::Sunlight as usize] = vec![[255, 200, 150], [255, 240, 220], [255, 190, 130], [60, 70, 110], [255, 240, 220], [40, 50, 90]];
        sky.weather.colors[ColorType::Sun as usize] = sky.weather.colors[ColorType::Sunlight as usize].clone();
        sky
    }

    /// Rec. 709 luminance of a linear colour.
    fn lum(c: [f32; 3]) -> f32 {
        Vec3::from_array(c).dot(Vec3::new(0.2126, 0.7152, 0.0722))
    }

    /// #8403: the archetype clouds' light turns from the sun's side to the moon's at a sun height
    /// of -0.085 with nothing shown there; the moon's side now comes in over 0.06 of height
    /// (20:16.5-20:28.1 in the Mojave; at dawn it leaves over 05:31.9-05:43.5), so its light (the
    /// moon branch: the clouds' night sun colour times the turn) changes by at most 0.07 of its
    /// largest value per half game minute and the turn's change by at most 0.02 (no kink), at dusk
    /// and at dawn. The old range, 0.03, broke both. The sun's side and the old set are bit for bit
    /// as before.
    #[test]
    fn cloud_moonlight_turns_in_without_a_step() {
        use crate::cloud_archetypes::{cloud_turn_fade, CLOUD_TURN_Y};
        let c = Climate { sunrise: (6.0, 8.0), sunset: (18.0, 20.0), ..Default::default() };
        assert_eq!(cloud_turn_fade(CLOUD_TURN_Y), 0.0, "nothing at the flip");
        assert_eq!(SkySteps::scoped(SkySteps::Old, || cloud_turn_fade(CLOUD_TURN_Y)), 0.0);
        for i in 0..=3000 {
            let y = -0.2 + i as f32 * 1e-4;
            let main = smoothstep(0.0, 0.03, (y + 0.085).abs());
            assert_eq!(SkySteps::scoped(SkySteps::Old, || cloud_turn_fade(y)).to_bits(), main.to_bits(), "old at {y}");
            if y >= CLOUD_TURN_Y {
                assert_eq!(cloud_turn_fade(y).to_bits(), main.to_bits(), "the sun's side at {y}");
            }
        }
        let moon_side = |hours: &[f32]| -> Vec<f32> {
            hours
                .iter()
                .map(|&h| {
                    let y = climate_sun_y(&c, h);
                    if y < CLOUD_TURN_Y { cloud_turn_fade(y) } else { 0.0 }
                })
                .collect()
        };
        for (from, to) in [(20.0 + 10.0 / 60.0, 20.0 + 35.0 / 60.0), (5.0 + 25.0 / 60.0, 5.0 + 50.0 / 60.0)] {
            let hours = half_minutes(from, to);
            let (big, big_at, kink, kink_at) = steps_of(&hours, &moon_side(&hours));
            assert!(big <= 0.07 && kink <= 0.02, "{}: {big} at {}, a kink of {kink} at {}", clock(hours[0]), clock(big_at), clock(kink_at));
            let (big, _, kink, _) = steps_of(&hours, &SkySteps::scoped(SkySteps::Old, || moon_side(&hours)));
            assert!(big > 0.1 && kink > 0.03, "old {}: {big} {kink}", clock(hours[0]));
        }
        // The moon branch: the clouds' night sun colour (the weather's Sunlight below the
        // horizon, times the moon's gain) times the turn.
        let hours = half_minutes(20.0 + 10.0 / 60.0, 20.0 + 35.0 / 60.0);
        let moon = |steps: SkySteps| -> (Vec<f32>, f32) {
            SkySteps::scoped(steps, || {
                let mut biggest = 0.0f32;
                let v = hours
                    .iter()
                    .map(|&h| {
                        let sky = mojave_full_sky(h);
                        let y = sky.sun_dir().normalize_or(Vec3::Y).y;
                        if y >= CLOUD_TURN_Y {
                            return 0.0;
                        }
                        let light = lum(sky.physical_cloud_light().sun);
                        biggest = biggest.max(light);
                        cloud_turn_fade(y) * light
                    })
                    .collect();
                (v, biggest)
            })
        };
        let (new, full) = moon(SkySteps::Smooth);
        assert!(full > 0.0);
        let (big, big_at, _, _) = steps_of(&hours, &new);
        assert!(big <= 0.07 * full, "{} of the moonlight at {}", big / full, clock(big_at));
        let (old, full) = moon(SkySteps::Old);
        let (big, _, _, _) = steps_of(&hours, &old);
        assert!(big > 0.09 * full, "old: {}", big / full);
    }

    /// #8403: the archetype clouds' light direction is unchanged, bit for bit, at every hour of the
    /// dusk and dawn windows and in both sets (it flips by 180 degrees at the turn, sun height
    /// -0.085: a known limit, see cloud_archetypes.rs `cloud_light_dir`); the march's
    /// `sunset_graze`, as the shader computes it from the direction's height times the uniform's
    /// `wind.w` (clamped as the shader clamps it), has no step: 0 at the turn from both sides,
    /// at most 0.012 per half game second and 0.3 per half game minute, where the old set jumps
    /// from 0.38 to 0.54.
    #[test]
    fn cloud_light_direction_is_unchanged_and_the_graze_has_no_step() {
        use crate::cloud_archetypes::{cloud_graze_fade, cloud_light_dir, CLOUD_TURN_Y};
        let c = Climate { sunrise: (6.0, 8.0), sunset: (18.0, 20.0), ..Default::default() };
        let sun = |h: f32| sky_at(&c, h).sun_dir().normalize_or(Vec3::Y);
        // The march's graze (cloud_archetype_march.wesl `sunset_graze`; the lab's `sunset` 1).
        let graze = |h: f32| {
            let ly = cloud_light_dir(sun(h)).y;
            smoothstep(0.18, 0.0, ly) * smoothstep(-0.085, -0.025, ly) * (1.0 * cloud_graze_fade(sun(h).y)).clamp(0.0, 2.5)
        };
        // Main's direction, copied.
        let main_dir = |s: Vec3| {
            if s.y >= -0.085 {
                Vec3::new(s.x, s.y.max(-0.06), s.z).normalize()
            } else {
                Vec3::new(-s.x, (-s.y).max(0.05), -s.z).normalize()
            }
        };
        let bits = |v: Vec3| v.to_array().map(f32::to_bits);
        for (from, to) in [(20.0 + 5.0 / 60.0, 20.0 + 35.0 / 60.0), (5.0 + 25.0 / 60.0, 5.0 + 55.0 / 60.0)] {
            for (steps_per_hour, graze_bound) in [(7200.0, 0.012f32), (120.0, 0.3)] {
                let n = ((to - from) * steps_per_hour) as usize;
                let hours: Vec<f32> = (0..=n).map(|i| (from + i as f64 / steps_per_hour) as f32).collect();
                for &h in &hours {
                    let s = sun(h);
                    assert_eq!(bits(cloud_light_dir(s)), bits(main_dir(s)), "{}", clock(h));
                    assert_eq!(bits(SkySteps::scoped(SkySteps::Old, || cloud_light_dir(s))), bits(main_dir(s)), "old at {}", clock(h));
                }
                let g: Vec<f32> = hours.iter().map(|&h| graze(h)).collect();
                let (big, big_at, _, _) = steps_of(&hours, &g);
                assert!(big <= graze_bound, "graze every {} h: {big} at {}", 1.0 / steps_per_hour, clock(big_at));
            }
        }
        // At the turn the graze is 0 from both sides; the old set jumps there.
        let mut a = 20.25f32;
        while sun(a).y >= CLOUD_TURN_Y {
            a += 1.0 / 72000.0;
        }
        let (before, after) = (a - 2.0 / 72000.0, a + 1.0 / 72000.0);
        assert!(graze(before) < 1e-3 && graze(after) < 1e-3, "{} {}", graze(before), graze(after));
        let old_jump = SkySteps::scoped(SkySteps::Old, || (graze(after) - graze(before)).abs());
        assert!(old_jump > 0.1, "the old set's graze jump {old_jump}");
    }

    /// `physical_horizon_color` without its night floor: the weather's Fog blended toward the
    /// physical sky 4 degrees up across the sun plus its twilight glow; and the Fog itself.
    fn horizon_without_floor(sky: &SkyState) -> (Vec3, Vec3) {
        let sun = sky.sun_dir().normalize_or(Vec3::Y);
        let clearness = sky.physical_sky_clearness();
        let w = smoothstep(0.10, 0.85, clearness);
        let perp = Vec3::new(-sun.z, 0.0, sun.x).normalize_or(Vec3::X);
        let ray = (perp * 0.9975 + Vec3::Y * 0.07).normalize();
        let phys = eval_physical_sky(ray, sun, clearness) + twilight_glow(ray, sun, clearness, sky.twilight_colours());
        let fog = Vec3::from_array(sky.color(ColorType::Fog));
        (fog.lerp(phys, w), fog)
    }

    /// #8403: the horizon colour's night floor (at least the weather's Fog) comes in over sun
    /// heights -0.03 to -0.08 instead of switching at -0.05 in one sky step: continuous where
    /// main's switched (05:50:18 and 20:09:42 in the Mojave), and over 05:30-06:00 and
    /// 20:00-20:30 its change per half game minute and that change's change stay within what
    /// the colour's own parts move plus a small share of the floor's gap. The developer aid's
    /// `old` is main's switch, bit for bit. Prints the floor's gap at the switch.
    #[test]
    fn horizon_colour_night_floor_has_no_step() {
        let c = Climate { sunrise: (6.0, 8.0), sunset: (18.0, 20.0), ..Default::default() };
        let colour = |h: f32| Vec3::from_array(mojave_full_sky(h).physical_horizon_color());
        // Each set against its own formula, bit for bit.
        for steps in [SkySteps::Smooth, SkySteps::Old] {
            SkySteps::scoped(steps, || {
                for h in half_minutes(5.5, 6.0).into_iter().chain(half_minutes(20.0, 20.5)) {
                    let sky = mojave_full_sky(h);
                    let (bare, fog) = horizon_without_floor(&sky);
                    let y = sky.sun_dir().normalize_or(Vec3::Y).y;
                    let want = match steps {
                        SkySteps::Old if y < -0.05 => bare.max(fog),
                        SkySteps::Old => bare,
                        SkySteps::Smooth if horizon_night_floor(y) > 0.0 => bare.lerp(bare.max(fog), horizon_night_floor(y)),
                        SkySteps::Smooth => bare,
                    };
                    assert_eq!(colour(h).to_array().map(f32::to_bits), want.to_array().map(f32::to_bits), "{steps:?} {}", clock(h));
                }
            });
        }
        // Where main switched: the hour the sun crosses -0.05 (bisected to the f32 hour's
        // resolution), compared 0.036 game seconds either side.
        for (lo, hi) in [(5.75f32, 5.95f32), (20.05, 20.25)] {
            let (mut a, mut b) = (lo, hi);
            for _ in 0..40 {
                let m = 0.5 * (a + b);
                if (climate_sun_y(&c, m) < -0.05) == (climate_sun_y(&c, a) < -0.05) {
                    a = m;
                } else {
                    b = m;
                }
            }
            let (before, after) = (a - 1e-5, b + 1e-5);
            let jump = (colour(after) - colour(before)).abs().max_element();
            assert!(jump < 1e-4, "{}: {jump}", clock(a));
            let old_jump = SkySteps::scoped(SkySteps::Old, || (colour(after) - colour(before)).abs().max_element());
            let (bare, fog) = SkySteps::scoped(SkySteps::Old, || horizon_without_floor(&mojave_full_sky(a)));
            let gap = (fog - bare).max(Vec3::ZERO).max_element();
            println!("horizon night floor at {}: main's switch moved the colour by {old_jump:.5} (the floor's gap {gap:.5}), now {jump:.6}", clock(a));
            assert!((old_jump - gap).abs() < 1e-3 + 0.02 * gap, "main's switch is the gap: {old_jump} {gap}");
        }
        // Half a game minute at a time.
        for (from, to) in [(5.5, 6.0), (20.0, 20.5)] {
            let hours = half_minutes(from, to);
            let parts: Vec<(Vec3, Vec3)> = hours.iter().map(|&h| horizon_without_floor(&mojave_full_sky(h))).collect();
            let mut own = 0.0f32;
            let mut gap = 0.0f32;
            for (i, (bare, fog)) in parts.iter().enumerate() {
                gap = gap.max((*fog - *bare).max(Vec3::ZERO).max_element());
                if i > 0 {
                    own = own.max((*bare - parts[i - 1].0).abs().max_element() + (*fog - parts[i - 1].1).abs().max_element());
                }
            }
            println!("horizon night floor {} to {}: the floor's largest gap {gap:.5}, the parts' largest step {own:.6}", clock(hours[0]), clock(to as f32));
            // At dawn the glow is held off, so the bare physical horizon is under the Fog and the
            // floor has something to blend: the bounds below are not met by an empty floor. (At
            // dusk the glow keeps the horizon above the Fog, so the gap there may be nothing.)
            if from < 12.0 {
                assert!(gap > 0.01, "the dawn floor's gap {gap}: the test would pass without a floor");
            }
            for ch in 0..3 {
                let v: Vec<f32> = hours.iter().map(|&h| colour(h)[ch]).collect();
                let (big, big_at, kink, kink_at) = steps_of(&hours, &v);
                assert!(big <= 2.0 * own + 0.1 * gap + 1e-6, "{} ch {ch}: {big} at {} (own {own}, gap {gap})", clock(hours[0]), clock(big_at));
                assert!(kink <= 5.0 * own + 0.05 * gap + 1e-6, "{} ch {ch}: a kink of {kink} at {} (own {own}, gap {gap})", clock(hours[0]), clock(kink_at));
            }
        }
    }

    /// #8403: a table for reading, not a check (it asserts only that every value is finite).
    /// Run it with
    /// `cargo test -p nvforever --release --lib sky_steps_table_8403 -- --nocapture`.
    /// Per half game minute through 05:30-06:45 (the issue's dawn camera, heading 97 pitch 9)
    /// and 19:30-20:45 (its dusk camera, heading 278 pitch 10), on the Mojave test sky (clearness
    /// 1): the sun's height; the twilight gate, the dawn hold and their product; along the
    /// camera's centre and 15 degrees above it (inside the upper rows the issue metered) the
    /// physical sky's luminance split into single scattering, multiple scattering (the
    /// multi-scatter table's share) and the night floor, the change of ln of the whole and of the
    /// multiple part from the row before, and the twilight glow's luminance there; the clouds'
    /// Physical light (horizon, overhead, their sun) with the turn and the moon branch (turn
    /// times their sun, below the turn); the horizon colour's luminance; and the gate x hold and
    /// the centre's glow with the developer aid's `old`. The multi-scatter table's knots (sun
    /// height ±0.0323, ±0.0968) fall at 05:41.3, 05:53.8, 06:08.7, 06:26.2 and 19:51.3, 20:06.2,
    /// 20:18.7, 20:31.3 in the Mojave: a kink in the `dlnMS` column there says the table's
    /// interpolation shows.
    #[test]
    fn sky_steps_table_8403() {
        use crate::cloud_archetypes::{cloud_turn_fade, CLOUD_TURN_Y};
        let cam = |heading: f32, pitch: f32| Quat::from_euler(EulerRot::YXZ, -heading.to_radians(), pitch.to_radians(), 0.0) * Vec3::NEG_Z;
        for (name, from, to, heading, pitch) in [("dawn", 5.5, 6.75, 97.0f32, 9.0f32), ("dusk", 19.5, 20.75, 278.0, 10.0)] {
            let dirs = [cam(heading, pitch), cam(heading, pitch + 15.0)];
            println!("\n#8403 {name}: heading {heading} pitch {pitch} (centre) and pitch {} (above); luminances linear", pitch + 15.0);
            println!(
                "{:>8} {:>8} | {:>5} {:>5} {:>5} | {:>9} {:>9} {:>9} {:>9} {:>7} {:>7} {:>8} | {:>9} {:>9} {:>9} {:>8} | {:>8} {:>8} {:>8} {:>5} {:>8} | {:>8} | {:>5} {:>8}",
                "time", "sun_y", "gate", "hold", "g*h", "L", "L_ss", "L_ms", "L_night", "dlnL", "dlnMS", "glow", "L+15", "ss+15", "ms+15", "glow+15", "c_hor", "c_up", "c_sun", "turn", "moon", "horizon", "o_g*h", "o_glow"
            );
            let mut last: Option<(f32, f32)> = None;
            for h in half_minutes(from, to) {
                let sky = mojave_full_sky(h);
                let sun = sky.sun_dir().normalize_or(Vec3::Y);
                let clearness = sky.physical_sky_clearness();
                let gate = crate::atmo_luts::twilight_gate(sky.twilight_gate_low(), sun.y, 1.0);
                let hold = dawn_glow_share(&sky.climate, h);
                let parts = |d: Vec3| crate::atmo_luts::eval_physical_sky_parts(d, sun, clearness).map(|v| lum(v.to_array()));
                let glow = |d: Vec3, colours| lum(twilight_glow(d, sun, clearness, colours).to_array());
                let [ss, ms, night] = parts(dirs[0]);
                let whole = ss + ms + night;
                let [ss_up, ms_up, night_up] = parts(dirs[1]);
                let (dln, dln_ms) = last.map_or((0.0, 0.0), |(l, m)| ((whole / l).ln(), (ms / m.max(1e-12)).ln()));
                last = Some((whole, ms.max(1e-12)));
                let light = sky.physical_cloud_light();
                let turn = cloud_turn_fade(sun.y);
                let moon = if sun.y < CLOUD_TURN_Y { turn * lum(light.sun) } else { 0.0 };
                let horizon = lum(sky.physical_horizon_color());
                let colours = sky.twilight_colours();
                let (old_gh, old_glow) = SkySteps::scoped(SkySteps::Old, || {
                    (crate::atmo_luts::twilight_gate(sky.twilight_gate_low(), sun.y, 1.0) * dawn_glow_share(&sky.climate, h), glow(dirs[0], sky.twilight_colours()))
                });
                let row = [
                    sun.y, gate, hold, gate * hold, whole, ss, ms, night, dln, dln_ms, glow(dirs[0], colours), ss_up + ms_up + night_up, ss_up, ms_up, glow(dirs[1], colours),
                    lum(light.horizon), lum(light.upper), lum(light.sun), turn, moon, horizon, old_gh, old_glow,
                ];
                assert!(row.iter().all(|v| v.is_finite()), "{}: {row:?}", clock(h));
                println!(
                    "{:>8} {:>8.4} | {:>5.3} {:>5.3} {:>5.3} | {:>9.3e} {:>9.3e} {:>9.3e} {:>9.3e} {:>7.4} {:>7.4} {:>8.4} | {:>9.3e} {:>9.3e} {:>9.3e} {:>8.4} | {:>8.4} {:>8.4} {:>8.4} {:>5.3} {:>8.4} | {:>8.4} | {:>5.3} {:>8.4}",
                    clock(h), row[0], row[1], row[2], row[3], row[4], row[5], row[6], row[7], row[8], row[9], row[10], row[11], row[12], row[13], row[14], row[15], row[16], row[17], row[18], row[19], row[20], row[21], row[22]
                );
            }
        }
        // The dawn glow's strength by rise: gate x hold's peak, when, its time integral over
        // 05:30-07:00 (gate-hours, 1/1200 h steps) and its largest change per half game minute;
        // main's clock hold for comparison.
        let c = Climate { sunrise: (6.0, 8.0), sunset: (18.0, 20.0), ..Default::default() };
        println!("\n#8403 dawn glow by rise (gate x hold, Mojave): peak, at, integral 05:30-07:00 in gate-hours, largest step per half minute");
        let main_c = c.clone();
        type Row = (String, Box<dyn Fn(f32) -> f32>);
        let mut rows: Vec<Row> = vec![("main (clock)".to_string(), Box::new(move |h| SkySteps::scoped(SkySteps::Old, || gate_at(&main_c, h) * dawn_glow_share(&main_c, h))))];
        for rise in [0.03f32, 0.04, 0.05, 0.06] {
            let c = c.clone();
            rows.push((format!("rise {rise:.2}"), Box::new(move |h| gate_at(&c, h) * dawn_hold(&c, h, rise))));
        }
        for (name, f) in &rows {
            let fine: Vec<f32> = (0..=1800).map(|i| (5.5 + f64::from(i) / 1200.0) as f32).collect();
            let v: Vec<f32> = fine.iter().map(|&h| f(h)).collect();
            let integral: f32 = v.iter().sum::<f32>() / 1200.0;
            let (i, peak) = v.iter().copied().enumerate().fold((0, 0.0f32), |a, (i, x)| if x > a.1 { (i, x) } else { a });
            let steps = half_minutes(5.5, 7.0);
            let (big, _, _, _) = steps_of(&steps, &steps.iter().map(|&h| f(h)).collect::<Vec<f32>>());
            assert!(peak.is_finite() && integral.is_finite() && big.is_finite());
            println!("{name:>14}: peak {peak:.3} at {}, integral {integral:.4}, largest step {big:.4}", clock(fine[i]));
        }
    }

    /// #8403: the developer aid's `old` gives the hold and the glow's colours as they were computed
    /// them before #8403, bit for bit, at dawn and dusk and through the whole day (its
    /// 00:00/12:00 key split); the evening's colours (20:17) are the same in both sets.
    #[test]
    fn sky_steps_old_gives_the_hold_and_colours_as_before() {
        let c = Climate { sunrise: (6.0, 8.0), sunset: (18.0, 20.0), ..Default::default() };
        let bits = |t: crate::atmo_luts::TwilightColours| [t.horizon.to_array(), t.upper.to_array()].map(|v| v.map(f32::to_bits));
        // The dawn and dusk half minute by half minute, and the whole day every quarter hour
        // (main's morning and evening keys split at 00:00 and 12:00).
        let day = (0..96).map(|i| i as f32 * 0.25);
        for h in half_minutes(5.5, 6.75).into_iter().chain(half_minutes(19.75, 20.75)).chain(day).chain([11.999, 12.0, 23.999]) {
            let sky = mojave_dawn_sky(h);
            SkySteps::scoped(SkySteps::Old, || {
                assert_eq!(dawn_glow_share(&c, h).to_bits(), hold_before_8403(&c, h).to_bits(), "{}", clock(h));
                let key = if h < 12.0 { 7.0 } else { 19.0 };
                let scale = sky.sky_scale() * hold_before_8403(&c, h);
                let want = crate::atmo_luts::TwilightColours {
                    horizon: Vec3::from_array(sky.color_at(ColorType::Horizon, key)) * scale,
                    upper: Vec3::from_array(sky.color_at(ColorType::Fog, key)) * scale,
                    gate_low: crate::atmo_luts::TWILIGHT_GATE_LOW_BEFORE_8403,
                };
                assert_eq!(bits(sky.twilight_colours()), bits(want), "{}", clock(h));
                assert_eq!(sky.twilight_colours().gate_low, want.gate_low);
            });
        }
        let dusk = mojave_dawn_sky(20.0 + 17.0 / 60.0);
        let old = SkySteps::scoped(SkySteps::Old, || dusk.twilight_colours());
        let new = SkySteps::scoped(SkySteps::Smooth, || dusk.twilight_colours());
        assert_eq!(bits(old), bits(new), "the evening's glow colours at 20:17");
        assert!(new.horizon.min_element() > 0.1, "{new:?}");
    }

    /// The developer aid's text, strictly: `old` (any case, spaces round it trimmed) or
    /// `rise=<y>` with `<y>` a number in range; anything else is an error and the run keeps the
    /// defaults.
    #[test]
    fn sky_steps_aid_reads_old_and_rise() {
        assert_eq!(SKY_STEPS_AID, "NVF_PLAY_DEBUG_SKY_STEPS", "the name the docs and the time-lapse commands use");
        let parse = SkyStepsAid::parse;
        let old = SkyStepsAid { steps: SkySteps::Old, ..SkyStepsAid::DEFAULT };
        let smooth = |rise: f32| SkyStepsAid { steps: SkySteps::Smooth, rise };
        assert_eq!(parse(None), Ok(SkyStepsAid::DEFAULT));
        assert_eq!(parse(Some("")), Ok(SkyStepsAid::DEFAULT));
        assert_eq!(parse(Some("  ")), Ok(SkyStepsAid::DEFAULT));
        assert_eq!(parse(Some(" OLD ")), Ok(old));
        assert_eq!(parse(Some("old")), Ok(old));
        assert_eq!(parse(Some("rise=0.04")), Ok(smooth(0.04)));
        assert_eq!(parse(Some(" rise=0.3 ")), Ok(smooth(0.3)));
        assert_eq!(parse(Some("rise=0.005")), Ok(smooth(0.005)));
        for bad in ["1", "new", "rise", "rise=", "rise=x", "rise=0.04x", "rise= 0.04", "RISE=0.04", "rise=0", "rise=-0.04", "rise=0.31", "rise=NaN", "rise=inf", "old,rise=0.04", "rise=0.04,old",
            "rise=0.04,0.05", "rise=0.04;", "rise=0.04,rise=0.05"] {
            assert!(parse(Some(bad)).is_err(), "{bad:?} must be refused");
        }
        assert_eq!(SkyStepsAid::get(), SkyStepsAid::DEFAULT, "tests take the defaults");
        // The rise moves the hold: a smaller rise brings the glow in sooner.
        let c = Climate { sunrise: (6.0, 8.0), sunset: (18.0, 20.0), ..Default::default() };
        assert!(dawn_hold(&c, 6.1, 0.04) > dawn_hold(&c, 6.1, DAWN_GLOW_RISE_Y));
        assert_eq!(dawn_hold(&c, 6.1, DAWN_GLOW_RISE_Y).to_bits(), dawn_glow_share(&c, 6.1).to_bits());
    }

    /// #7797: the calendar's day count goes up by exactly one at every midnight the simulation
    /// rolls: every real date (month and year ends included), and dates a script could write
    /// that are not dates, NaN and infinite parts among them, read as the roll reads them.
    #[test]
    fn calendar_day_count_steps_one_at_every_midnight() {
        use fnv_sim::clock::{days_in_month, Calendar};
        let count = |c: &Calendar| calendar_day_count(c.year as i64, c.month as i64, c.day as i64);
        let real = (0..12).flat_map(|m| (1..=days_in_month(2281, m)).map(move |d| (2281.0, m as f32, d as f32)));
        let odd = [
            (2281.0, 1.0, 31.0),
            (2281.0, 11.0, 40.0),
            (2281.0, 0.0, 0.0),
            (2281.0, 12.0, 31.0),
            (2281.0, -1.0, 31.0),
            (2281.0, 9.0, f32::NAN),
            (2281.0, f32::INFINITY, 18.0),
            (2281.0, 9.0, f32::INFINITY),
            (f32::NAN, 9.0, 18.0),
        ];
        for (year, month, day) in real.chain(odd) {
            let c = Calendar { year, month, day, hour: 23.0, days_passed: 5.0 };
            let n = c.advance(2.0);
            assert_eq!(count(&n) - count(&c), 1.0, "{year} {month} {day} -> {} {} {}", n.year, n.month, n.day);
        }
        assert_eq!(calendar_day_count(2282, 0, 1) - calendar_day_count(2281, 11, 31), 1.0, "the end of a year");
    }

    /// #7797: the clock takes GameHour as the frame's `FineClock::advance` does: set to 25 at
    /// 23:00 (the date rolls at the next advance) or to -1 (counted up to 0, no roll), it moves
    /// by what was set and then by the frames' time only; an hour that is not finite counts as
    /// 0; absurd parts are not noted.
    #[test]
    fn day_clock_takes_the_hour_as_the_frame_clock_does() {
        use fnv_sim::clock::{Calendar, FineClock};
        let at_23 = Calendar { year: 2281.0, month: 9.0, day: 18.0, hour: 23.0, days_passed: 5.0 };
        let base = calendar_day_count(2281, 9, 18) * 24.0;
        for set in [25.0f32, -1.0] {
            let mut sky = SkyState::default();
            sky.note_calendar(&at_23, 1);
            assert_eq!(sky.clock_hours(), base + 23.0);
            let mut c = Calendar { hour: set, ..at_23 };
            sky.note_calendar(&c, 1);
            assert_eq!(sky.clock_hours(), base + f64::from(set), "GameHour set to {set}");
            let mut fine = FineClock::default();
            for _ in 0..400 {
                let prev = sky.clock_hours();
                c = fine.advance(c, 0.005);
                sky.note_calendar(&c, 1);
                assert!((sky.clock_hours() - prev - 0.005).abs() < 1e-3, "set to {set}: {prev} -> {} at {} h on day {}", sky.clock_hours(), c.hour, c.day);
            }
            assert_eq!(c.day, if set > 24.0 { 19.0 } else { 18.0 }, "25 rolls the date at the next advance, -1 does not");
        }
        for hour in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut sky = SkyState::default();
            sky.note_calendar(&at_23, 1);
            assert_eq!(sky.clock_hours(), base + 23.0);
            sky.note_calendar(&Calendar { hour, ..at_23 }, 1);
            assert_eq!(sky.clock_hours(), base, "a GameHour of {hour} counts as 0");
        }
        let mut sky = SkyState::default();
        sky.note_calendar(&at_23, 1);
        sky.note_calendar(&Calendar { hour: 0.0, ..at_23 }, 1);
        sky.note_calendar(&Calendar { year: 1e12, ..at_23 }, 1);
        sky.note_calendar(&Calendar { hour: 1e12, ..at_23 }, 1);
        assert_eq!(sky.clock_hours(), base, "absurd parts are not noted");
    }

    #[test]
    fn preview_hour_saves_and_restores_without_rolling_weather() {
        let mut sky = SkyState {
            climate: Climate { volatility: 255, ..Default::default() },
            hour: 12.25,
            sun_hour: Some(12.26),
            clock_running: true,
            days_passed: 7.0,
            rng: DEFAULT_WEATHER_SEED,
            ..Default::default()
        };
        assert!(!sky.is_previewing_hour());
        assert_eq!(sky.clear_preview_hour(), None);

        // Non-finite input is rejected without entering preview mode.
        assert!(!sky.set_preview_hour(f32::NAN));
        assert!(!sky.is_previewing_hour());

        // Outdoors preview scrubs live without rolling weather or mutating days_passed/rng.
        assert!(sky.set_preview_hour(18.5));
        assert!(sky.is_previewing_hour());
        assert_eq!(sky.preview_saved_hour(), Some(12.25));
        assert_eq!(sky.hour, 18.5);
        assert_eq!(sky.sun_light_hour(), 18.5);
        assert!(!sky.clock_running);
        assert_eq!((sky.days_passed, sky.rolls, sky.rng), (7.0, 0, DEFAULT_WEATHER_SEED));

        // Second scrub updates hour while preserving the original saved hour.
        assert!(sky.set_preview_hour(23.25));
        assert_eq!(sky.preview_saved_hour(), Some(12.25));
        assert_eq!(sky.hour, 23.25);

        // Clearing restores exact saved (hour, sun_hour, clock_running).
        assert_eq!(sky.clear_preview_hour(), Some(12.25));
        assert!(!sky.is_previewing_hour());
        assert_eq!((sky.hour, sky.sun_hour, sky.clock_running), (12.25, Some(12.26), true));

        // Rebuilding a sky mid-preview (`worldspace.rs::carry_sky`) keeps the real clock,
        // sub-step `sun_hour`, and `(clock_ahead, fade_given)` intact.
        sky.clock_ahead = 0.004;
        sky.look.fade_given = 0.002;
        assert!(sky.set_preview_hour(19.0));
        assert_eq!(sky.real_hour(), 12.25);
        let mut rebuilt = SkyState { hour: sky.real_hour(), ..Default::default() };
        rebuilt.carry_weather_from(&sky);
        rebuilt.carry_clock_from(&sky);
        assert_eq!((rebuilt.clock_running, rebuilt.sun_hour, rebuilt.clock_ahead, rebuilt.look.fade_given), (true, Some(12.26), 0.004, 0.002));
        assert!(rebuilt.set_preview_hour(sky.hour));
        assert_eq!(rebuilt.clear_preview_hour(), Some(12.25));
        assert_eq!((rebuilt.hour, rebuilt.sun_hour, rebuilt.clock_running), (12.25, Some(12.26), true));

        // Entering an interior clears any active preview and refuses new ones.
        assert!(sky.set_preview_hour(6.5));
        sky.set_interior(Some(fnv_world::lighting::CellLighting::default()));
        assert!(!sky.is_previewing_hour());
        assert_eq!(sky.hour, 12.25);
        assert!(!sky.set_preview_hour(20.0));
        assert_eq!(sky.hour, 12.25);

        // `follow_climate` / `eligible_now` read `real_hour()` during preview, so scrubbing
        // daytime -> night never flips `VNight`-gated weathers or triggers volatility rolls.
        let mut gated = SkyState {
            climate: Climate { volatility: 255, ..Default::default() },
            weather: Weather { form_id: 1, ..Default::default() },
            hour: 12.25,
            days_passed: 7.0,
            choices: vec![
                Choice { weather: Weather { form_id: 1, ..Default::default() }, chance: 100, global: None },
                Choice {
                    weather: Weather { form_id: 2, ..Default::default() },
                    chance: 100,
                    global: Some(Gate { id: 99, edid: Some("VNight".into()), stored: Some(0.0) }),
                },
            ],
            pick: 1,
            rng: DEFAULT_WEATHER_SEED,
            ..Default::default()
        };
        gated.place(Some(None), true);
        let (rolls_before, rng_before, idx_before) = (gated.rolls, gated.rng, gated.hour_index);
        assert!(gated.set_preview_hour(23.0));
        gated.set_live_global(100, 1.0);
        gated.release_script_weather();
        assert_eq!(
            (gated.rolls, gated.rng, gated.hour_index, gated.pick),
            (rolls_before, rng_before, idx_before, 1),
            "previewing night must not flip VNight gates or advance volatility hour_index"
        );

        // Gameplay stealth detection & `GetCurrentSkyColor` read `real_hour()` during preview.
        let mut lit = mojave_dawn_sky(12.25);
        let day_sun_dir = lit.real_sun_dir_game();
        let day_fog = lit.color_bytes(ColorType::Fog);
        assert!(lit.set_preview_hour(23.0));
        assert_eq!(lit.real_sun_dir_game(), day_sun_dir, "real_sun_dir_game stays at real hour");
        assert_ne!(lit.sun_dir_game(), day_sun_dir, "visual sun_dir_game moves to preview hour");
        assert_eq!(lit.color_bytes(ColorType::Fog), day_fog, "color_bytes stays at real hour");
    }
}
