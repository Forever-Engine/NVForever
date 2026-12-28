//! Host settings, camera facts and the developer panel.
use nvf_play::settings::Slider;
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bevy::render::renderer::RenderAdapter;
use crate::fly::FlyCam;
pub(crate) use nvf_render_rt::surface_buffer::reflect::*;

/// The reach slider (13 steps; [`ReflectionReach`], made when it is not there yet: the INI is
/// read before every plugin's resource may exist).
pub(crate) fn reach_slider() -> Slider {
    Slider::choice(
        ReflectionReach::STEPS + 1,
        |w| w.get_resource::<ReflectionReach>().copied().unwrap_or_default().part(),
        |w, v| {
            let next = ReflectionReach::from_part(v);
            match w.get_resource_mut::<ReflectionReach>() {
                Some(mut r) => {
                    r.set_if_neq(next);
                }
                None => w.insert_resource(next),
            }
        },
        ReflectionReach::shown,
    )
}

impl TemporalUpscale for crate::upscaler::prep::PreparedUpscale {
    fn temporal(&self) -> bool {
        temporal_of(false, Some(self.camera.settings))
    }
}

/// Whether a view has a temporal filter of its own (temporal anti-aliasing, or an active temporal
/// upscaler: FSR / MetalFX, DLSS, SGSR 2 — not Bilinear, plain render scale, or an upscaler that
/// fell back to native): the reflections' change then goes straight into the picture; without one
/// it is stratified and filtered ([`filter_line`]).
pub(crate) fn temporal_of(taa: bool, upscale: Option<crate::upscaler::prep::UpscaleSettings>) -> bool {
    taa || matches!(
        upscale,
        Some(
            crate::upscaler::prep::UpscaleSettings::Fsr(_)
                | crate::upscaler::prep::UpscaleSettings::Dlss(_)
                | crate::upscaler::prep::UpscaleSettings::Sgsr2(_)
        )
    )
}

fn row_on(w: &World) -> bool {
    w.get_resource::<crate::graphics::Graphics>().is_some_and(|g| g.screen_space_reflections)
}

fn status(w: &World) -> Option<&'static str> {
    refused_status(w.get_resource::<RowFacts>().copied().unwrap_or_default(), row_on(w))
}

fn note_now(w: &World) -> Option<String> {
    note_of(w.get_resource::<RowFacts>().copied().unwrap_or_default(), row_on(w))
}

/// The rows' rules on the settings page (settings.rs adds the switch row itself): the row read at
/// the start, its grey and its note now and the facts they read; and the reach slider, which
/// applies at once.
pub(crate) fn add_row_rules(app: &mut App, group: &'static str) {
    nvf_play::settings::set_applies_at_start(app, KEY);
    nvf_play::settings::set_disabled_status(app, KEY, status);
    nvf_play::settings::set_note_now(app, KEY, note_now);
    app.init_resource::<RowFacts>().init_resource::<ReflectionReach>().add_systems(Update, follow_facts);
    nvf_play::settings::add_setting(app, nvf_play::settings::Setting::slider(REACH_KEY, group, REACH_LABEL, REACH_NOTE, reach_slider()));
}

/// The world camera's size and samples and the adapter's answer for them ([`RowFacts`]). It runs
/// every frame with the row off too, so the adapter is asked once a sample count: the buffer's
/// formats are fixed (`NVF_SURFACE_BUFFER_TARGETS`) and so is the adapter, so the answer for a
/// sample count is kept in `answers` and nothing is queried while nothing changed.
#[allow(clippy::type_complexity)]
fn follow_facts(
    cameras: Query<
        (
            &Camera,
            &Msaa,
            Has<crate::taa::TemporalAa>,
            Option<&crate::fsr::FsrUpscaling>,
            Option<&crate::upscaler::DlssUpscaling>,
            Option<&crate::upscaler::sgsr2::Sgsr2Upscaling>,
        ),
        With<FlyCam>,
    >,
    fsr_support: Option<Res<crate::fsr::FsrSupport>>,
    adapter: Option<Res<RenderAdapter>>,
    mut facts: ResMut<RowFacts>,
    mut answers: Local<HashMap<u32, bool>>,
) {
    let Some((camera, msaa, taa, fsr, dlss, sgsr2)) = cameras.iter().next() else { return };
    let samples = msaa.samples();
    let supported =
        adapter.map(|a| *answers.entry(samples).or_insert_with(|| nvf_render_rt::surface_buffer::samples_supported(samples, |format| a.get_texture_format_features(format))));
    let upscale = (samples == 1).then(|| crate::upscaler::prep::camera_settings(fsr, dlss, sgsr2, fsr_support.is_some_and(|s| s.0))).flatten();
    // A minimised window's zero size keeps the last size told (#8336).
    let size = camera.physical_target_size().filter(|s| s.x > 0 && s.y > 0).or(facts.size);
    let now = RowFacts { size, samples, supported, temporal: temporal_of(taa, upscale) };
    if *facts != now {
        *facts = now;
    }
}

/// The test panel ([`PANEL_AID`]): once, [`PANEL_AFTER`] seconds in, 160 x 160 units of the
/// generated smooth metal laid flat 150 units ahead of the world camera and 50 below its eye
/// (about 18 degrees below the view's middle, inside the frame at 16:9; nearer than the 300
/// units first tried, which put it behind the wall when the camera faced one indoors, the
/// saloon, 2026-12-12). A wall nearer than about 70 units still hides it.
pub(super) fn place_panel(world: &mut World, mut done: Local<bool>) {
    if *done || world.resource::<Time<Real>>().elapsed_secs() < PANEL_AFTER {
        return;
    }
    let Some(eye) = world.query_filtered::<&GlobalTransform, With<FlyCam>>().iter(world).next().copied() else { return };
    *done = true;
    match nvf_assets::mount_pack_panel(world) {
        Ok((mesh, material)) => {
            let ahead = (eye.forward().as_vec3() * Vec3::new(1.0, 0.0, 1.0)).normalize_or(Vec3::NEG_Z);
            let at = eye.translation() + ahead * 150.0 - Vec3::Y * 50.0;
            let mesh = world.resource_mut::<Assets<Mesh>>().add(mesh);
            let material = world.resource_mut::<Assets<nvf_assets::NifMaterial>>().add(material);
            let transform = Transform::from_translation(at).with_rotation(Quat::from_rotation_arc(Vec3::Z, Vec3::Y)).with_scale(Vec3::new(80.0, 80.0, 1.0));
            world.spawn((Name::new("Screen-space reflections test panel"), Mesh3d(mesh), MeshMaterial3d(material), transform, crate::place_layers::InCurrentPlace));
            info!("screen-space reflections: test panel (developer aid {PANEL_AID}; the generated metal, roughness 0.2) at ({:.0}, {:.0}, {:.0})", at.x, at.y, at.z);
        }
        Err(why) => warn!("screen-space reflections: no test panel: {why}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rows_read_as_their_kinds() {
        assert!(LABEL.ends_with("(experimental)"));
        assert!(nvf_play::settings::note_over_budget(NOTE).is_none(), "{NOTE}");
        assert!(nvf_play::settings::note_says_next_start(NOTE));
        assert!(NOTE.ends_with("Not in the original."));
        assert!(nvf_play::settings::note_over_budget(REACH_NOTE).is_none(), "{REACH_NOTE}");
        assert!(!nvf_play::settings::note_says_next_start(REACH_NOTE), "the reach applies at once");
    }

    /// The reach: 0.30 to 0.90 in 13 steps of 0.05, 0.60 by default (the part 0.5), shown as the
    /// roughness; the fade starts 0.15 below it.
    #[test]
    fn the_reach_slider() {
        assert_eq!(ReflectionReach::default(), ReflectionReach(0.60));
        assert!((ReflectionReach::default().part() - 0.5).abs() < 1e-6, "the default is the slider's middle");
        assert_eq!(ReflectionReach::shown(0.0), "0.30");
        assert_eq!(ReflectionReach::shown(1.0), "0.90");
        assert_eq!(ReflectionReach::shown(0.5), "0.60");
        assert_eq!(ReflectionReach::shown(0.26), "0.45", "the nearest step");
        for i in 0..=12 {
            let part = i as f32 / 12.0;
            let reach = ReflectionReach::from_part(part);
            assert!((reach.part() - part).abs() < 1e-5, "{i}: {reach:?}");
            assert!((reach.0 - (0.30 + 0.05 * i as f32)).abs() < 1e-5, "{i}: {reach:?}");
        }
        let slider = reach_slider();
        assert!((slider.step - 1.0 / 12.0).abs() < 1e-6);
        let (full, none) = ReflectionReach(0.60).cut();
        assert!((full - 0.45).abs() < 1e-6 && (none - 0.60).abs() < 1e-6);
        assert_eq!(ReflectionReach(0.30).cut().1, 0.30);
    }

    #[test]
    fn the_row_greys_while_off_where_refused_and_says_its_memory() {
        let refused = RowFacts { size: Some(UVec2::new(1920, 1080)), samples: 8, supported: Some(false), temporal: false };
        assert_eq!(refused_status(refused, false), Some(REFUSED), "off and refused: greyed");
        assert_eq!(refused_status(refused, true), None, "on: live, so it can be turned off");
        assert_eq!(note_of(refused, true).as_deref(), Some("Not with this anti-aliasing on this GPU, so this does nothing. It can be turned off, not on again."));
        let fine = RowFacts { size: Some(UVec2::new(1920, 1080)), samples: 4, supported: Some(true), temporal: false };
        assert_eq!(refused_status(fine, false), None);
        let note = note_of(fine, false).unwrap();
        assert_eq!(note, "On: pack materials also reflect the screen. Uses about 121.6 MB at 1920x1080 with 4x multisampling. Takes effect at the next start. Not in the original.");
        assert!(nvf_play::settings::note_over_budget(&note).is_none());
        assert!(nvf_play::settings::note_says_next_start(&note));
        let single = note_of(RowFacts { size: Some(UVec2::new(3840, 2160)), samples: 1, supported: Some(true), temporal: true }, true).unwrap();
        assert!(single.contains("Uses about 154.8 MB at 3840x2160. Takes effect"), "{single}");
        let unfiltered = note_of(RowFacts { size: Some(UVec2::new(1920, 1080)), samples: 1, supported: Some(true), temporal: false }, true).unwrap();
        assert!(unfiltered.contains("Uses about 55.3 MB at 1920x1080. Takes effect"), "without temporal anti-aliasing, the filter's texture: {unfiltered}");
        assert_eq!(note_of(RowFacts::default(), false), None, "before the view's size: its own note");
        for zero in [UVec2::ZERO, UVec2::new(0, 1080), UVec2::new(1920, 0)] {
            let minimised = RowFacts { size: Some(zero), samples: 4, supported: Some(true), temporal: false };
            assert_eq!(note_of(minimised, true), None, "a zero size ({zero}) is no size to tell: its own note");
        }
        assert_eq!(refused_status(RowFacts::default(), false), None, "before the adapter's answer: live");
    }


    /// Under Physical lighting the pass takes the floor the forward shading has then (#8336): the
    /// edit's replacement, the shader's constant and the CPU mirror's agree, and Bevy's floor stays
    /// where the edit is not made.
    #[test]
    fn the_roughness_floor_is_the_forward_shadings() {
        let (bevy, physical) = crate::lights::display_shader::ROUGHNESS_FLOOR_EDIT;
        assert!(bevy.contains(&format!("clamp(perceptualRoughness, {BEVY_ROUGHNESS_FLOOR}, 1.0)")), "{bevy}");
        assert!(physical.contains(&format!("clamp(perceptualRoughness, {PHYSICAL_ROUGHNESS_FLOOR}, 1.0)")), "{physical}");
        let shader = include_str!("../../../nvf-render-rt/src/surface_reflections.wesl").replace("\r\n", "\n");
        assert!(shader.contains(&format!("const PHYSICAL_ROUGHNESS_FLOOR: f32 = {PHYSICAL_ROUGHNESS_FLOOR};")));
        assert!(shader.contains(&format!("clamp(perceptual_roughness, select({BEVY_ROUGHNESS_FLOOR}, PHYSICAL_ROUGHNESS_FLOOR, ssr.flags.w != 0u), 1.0)")));
        assert_eq!(roughness_floor(false), BEVY_ROUGHNESS_FLOOR);
        assert_eq!(roughness_floor(true), PHYSICAL_ROUGHNESS_FLOOR);
        let focal = 900.0;
        let (wide, narrow) = (cone_level(roughness_floor(false), 0.0, 3000.0, 600.0, focal), cone_level(roughness_floor(true), 0.0, 3000.0, 600.0, focal));
        assert!(narrow < wide, "a mirror's cone is narrower under Physical lighting: {narrow} < {wide}");
        assert_eq!(cone_level(roughness_floor(true), 0.5, 300.0, 600.0, focal), cone_level(roughness_floor(false), 0.5, 300.0, 600.0, focal), "above both floors the same");
    }
    /// The pyramid: down to one texel, at most 8 levels; about a third more than the copy.
    #[test]
    fn the_memory() {
        assert_eq!(pyramid_levels(1920, 1080), 8);
        assert_eq!(pyramid_levels(1280, 720), 8);
        assert_eq!(pyramid_levels(64, 32), 7);
        assert_eq!(pyramid_levels(1, 1), 1);
        assert_eq!(copy_bytes(1920, 1080, false), 22_116_960); // 22.1 MB: 16.6 MB and its levels
        assert_eq!(copy_bytes(1280, 720, false), 9_830_000);
        assert_eq!(copy_bytes(1280, 720, true), 9_830_000 + 8 * 1280 * 720);
        assert_eq!(total_bytes(1920, 1080, 1, false), 8 * 1920 * 1080 + 22_116_960); // 38.7 MB
        assert_eq!(total_bytes(1920, 1080, 4, false), 8 * 5 * 1920 * 1080 + 22_116_960); // 105.1 MB
        // Without temporal anti-aliasing, the filter's texture: 8 bytes a pixel more.
        assert_eq!(total_bytes(1920, 1080, 1, true), 8 * 2 * 1920 * 1080 + 22_116_960); // 55.3 MB
        assert_eq!(total_bytes(1920, 1080, 4, true), 8 * 6 * 1920 * 1080 + 22_116_960); // 121.6 MB
        assert_eq!(
            filter_line(true, UVec2::new(1920, 1080)),
            "screen-space reflections: filtered (no temporal anti-aliasing on this view: the march's start stratified over 3 x 3 pixels, the change smoothed by an edge-aware 3 x 3 filter; its texture 16.6 MB at 1920x1080)"
        );
        assert_eq!(filter_line(false, UVec2::new(1920, 1080)), "screen-space reflections: not filtered (the view's temporal anti-aliasing or upscaler smooths it)");
        assert!(
            temporal_of(true, None)
                && temporal_of(false, Some(crate::upscaler::prep::UpscaleSettings::Dlss(crate::upscaler::UpscaleQuality::Quality)))
                && !temporal_of(false, None)
        );
        let line = active_line(4, UVec2::new(1920, 1080), false);
        assert_eq!(line, "screen-space reflections: active (MSAA 4x, the samples resolved into the copy; the buffer 82.9 MB and the colour pyramid (8 levels) 22.1 MB at 1920x1080)");
        let line = active_line(1, UVec2::new(1280, 720), true);
        assert!(line.starts_with("screen-space reflections: active (single-sample; the buffer 7.4 MB and the colour pyramid (8 levels) 17.2 MB at 1280x720; self-test"), "{line}");
    }

    /// `temporal_of` returns true only for TAA or an active temporal upscaler (FSR, DLSS, SGSR 2);
    /// false when `PreparedUpscale` is absent (including native fallback) or for non-temporal
    /// Bilinear / plain render scale.
    #[test]
    fn temporal_tracks_taa_and_active_temporal_upscalers_only() {
        use crate::upscaler::prep::UpscaleSettings;
        use crate::upscaler::UpscaleQuality;

        assert!(!temporal_of(false, None), "no TAA and no PreparedUpscale (native fallback)");
        assert!(temporal_of(true, None), "TAA alone");
        assert!(temporal_of(false, Some(UpscaleSettings::Fsr(crate::fsr::FsrUpscaling::default()))));
        assert!(temporal_of(false, Some(UpscaleSettings::Dlss(UpscaleQuality::Quality))));
        assert!(temporal_of(false, Some(UpscaleSettings::Sgsr2(UpscaleQuality::Quality))));
        assert!(!temporal_of(false, Some(UpscaleSettings::Bilinear(UpscaleQuality::Quality))), "Bilinear has no temporal filter");
        assert!(!temporal_of(false, Some(UpscaleSettings::Scale(UVec2::new(1280, 720)))), "plain render scale has no temporal filter");
        assert!(temporal_of(true, Some(UpscaleSettings::Bilinear(UpscaleQuality::Quality))), "TAA + Bilinear");
        assert!(temporal_of(true, Some(UpscaleSettings::Scale(UVec2::new(1280, 720)))), "TAA + plain render scale");
    }
}
