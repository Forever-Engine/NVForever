//! The speaking icon: three little bars, in the HUD's colour, over the head of a player who
//! is talking (through walls, as the name tags are), and in a corner of your own HUD while
//! your voice is being sent [design]. Drawn as plain interface boxes, so it needs no font
//! and no picture.

use std::collections::HashMap;

use bevy::prelude::*;
use bevy::window::PrimaryWindow;

use super::{VoiceChat, VoiceStatus};
use nvf_play::coop_mates::SocialMates;
use nvf_play::interface::amber;
use nvf_play::{space, PlayState, PlayerCamera};

/// The bars' width and gaps (interface pixels) and their heights at rest and at full
/// [design].
const BAR_W: f32 = 4.0;
const GAP: f32 = 3.0;
const BAR_MIN: f32 = 5.0;
const BAR_MAX: f32 = 18.0;
/// How far over a head's top the icon's foot stands (interface pixels) [design].
const OVER_HEAD: f32 = 12.0;
/// Where the icon of your own voice stands: from the left and from the bottom of the screen
/// [design].
const OWN_LEFT: f32 = 28.0;
const OWN_BOTTOM: f32 = 210.0;
/// The speaker's head over its feet when its head is not known (game units).
const HEAD_TOP_ABOVE_FEET: f32 = 140.0;

/// An icon on the screen: whose it is (`None`: your own).
#[derive(Component)]
pub struct SpeakingIcon(pub Option<u8>);

#[derive(Component)]
struct Bar(usize);

/// The heights of the three bars at time `t` (seconds) and strength `level` (0 to 1): each
/// moves on its own beat, none below the rest height [design].
pub fn bar_heights(t: f32, level: f32) -> [f32; 3] {
    let level = level.clamp(0.0, 1.0);
    [0.0, 1.7, 3.1].map(|phase| {
        let wave = 0.5 + 0.5 * (t * 9.0 + phase).sin();
        BAR_MIN + (BAR_MAX - BAR_MIN) * (wave * (0.35 + 0.65 * level)).clamp(0.0, 1.0)
    })
}

fn spawn(commands: &mut Commands, who: Option<u8>) -> Entity {
    let root = commands
        .spawn((
            SpeakingIcon(who),
            nvf_play::safe_zone::SafeZoneIgnore,
            Node { position_type: PositionType::Absolute, width: Val::Px(3.0 * BAR_W + 2.0 * GAP), height: Val::Px(BAR_MAX), ..default() },
            GlobalZIndex(3),
        ))
        .id();
    commands.entity(root).with_children(|p| {
        for i in 0..3 {
            p.spawn((
                Bar(i),
                Node { position_type: PositionType::Absolute, left: Val::Px(i as f32 * (BAR_W + GAP)), bottom: Val::Px(0.0), width: Val::Px(BAR_W), height: Val::Px(BAR_MIN), ..default() },
                BackgroundColor(amber(255.0)),
            ));
        }
    });
    root
}

/// Projects a speaking player's head point into logical viewport coordinates, applying
/// forward lens distortion when active and hiding unreachable or cropped points.
fn project_speaker(
    cam: &Camera,
    ct: &GlobalTransform,
    world_pos: Vec3,
    lens: Option<&nvf_play::lens_distortion::LensDistortionWarp>,
) -> Option<Vec2> {
    let p = cam.world_to_viewport(ct, world_pos).ok()?;
    match (lens, cam.logical_viewport_rect()) {
        (Some(w), Some(vp)) if w.0.is_finite() && w.0.abs() > 1.0e-5 => {
            let warped = nvf_play::lens_distortion::rectilinear_viewport_to_lens(p, vp, w.0)?;
            vp.contains(warped).then_some(warped)
        }
        _ => Some(p),
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn draw(
    mut commands: Commands,
    time: Res<Time<Real>>,
    chat: Res<VoiceChat>,
    status: Res<VoiceStatus>,
    mates: Res<SocialMates>,
    heads: Option<Res<nvf_play::emotes::MateHeads>>,
    state: Res<State<PlayState>>,
    cameras: Query<(&Camera, &GlobalTransform, Option<&nvf_play::lens_distortion::LensDistortionWarp>), With<PlayerCamera>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    mut icons: Query<(Entity, &SpeakingIcon, &mut Node, &mut Visibility)>,
    mut bars: Query<(&Bar, &ChildOf, &mut Node), Without<SpeakingIcon>>,
    mut made: Local<HashMap<Option<u8>, Entity>>,
) {
    let playing = matches!(*state.get(), PlayState::Playing);
    let t = time.elapsed_secs();
    // Who has an icon now: the speakers in view, and you while you send.
    let mut want: Vec<(Option<u8>, Vec2, f32)> = Vec::new();
    if playing && chat.enabled {
        if status.sending {
            want.push((None, Vec2::ZERO, status.meter));
        }
        if let (Ok((cam, ct, lens)), Ok(_)) = (cameras.single(), windows.single()) {
            for id in &status.speaking {
                let Some(m) = mates.mates.iter().find(|m| m.id == *id && m.here && !m.lost) else { continue };
                let top = heads.as_deref().and_then(|h| h.0.get(&m.reference)).map_or([m.feet[0], m.feet[1], m.feet[2] + HEAD_TOP_ABOVE_FEET], |h| [h[0], h[1], h[2] + 12.0]);
                let Some(p) = project_speaker(cam, ct, space::to_bevy(top), lens) else { continue };
                want.push((Some(*id), p, 0.6));
            }
        }
    }
    // Take away the icons no longer wanted.
    made.retain(|who, e| {
        let keep = want.iter().any(|(w, _, _)| w == who);
        if !keep {
            commands.entity(*e).despawn();
        }
        keep
    });
    let window_h = windows.single().map_or(0.0, |w| w.height());
    let mut levels: HashMap<Entity, f32> = HashMap::new();
    for (who, p, level) in want {
        let e = *made.entry(who).or_insert_with(|| spawn(&mut commands, who));
        levels.insert(e, level);
        if let Ok((_, _, mut node, mut vis)) = icons.get_mut(e) {
            match who {
                None => {
                    node.left = Val::Px(OWN_LEFT);
                    node.top = Val::Px((window_h - OWN_BOTTOM - BAR_MAX).max(0.0));
                }
                Some(_) => {
                    node.left = Val::Px(p.x - (3.0 * BAR_W + 2.0 * GAP) / 2.0);
                    node.top = Val::Px(p.y - OVER_HEAD - BAR_MAX);
                }
            }
            *vis = Visibility::Inherited;
        }
    }
    for (bar, parent, mut node) in &mut bars {
        if let Some(level) = levels.get(&parent.parent()) {
            node.height = Val::Px(bar_heights(t, *level)[bar.0]);
        }
    }
}

pub fn build(app: &mut App) {
    app.add_systems(Update, draw.in_set(nvf_play::PlaySet::Ui).after(super::hear));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bars_stay_between_rest_and_full_and_move_with_the_level() {
        for step in 0..200 {
            for level in [0.0, 0.3, 1.0, 5.0, -1.0] {
                for h in bar_heights(step as f32 * 0.05, level) {
                    assert!((BAR_MIN..=BAR_MAX).contains(&h), "{h}");
                }
            }
        }
        // A louder voice reaches higher over a while.
        let peak = |level: f32| (0..400).map(|i| bar_heights(i as f32 * 0.01, level).into_iter().fold(0.0f32, f32::max)).fold(0.0f32, f32::max);
        assert!(peak(1.0) > peak(0.0));
    }

    #[test]
    fn project_speaker_applies_forward_lens_distortion_and_hides_unreachable_points() {
        use bevy::camera::{CameraProjection, RenderTargetInfo};

        let (w, h) = (1920u32, 1080u32);
        let projection = PerspectiveProjection {
            fov: 60.0_f32.to_radians(),
            aspect_ratio: w as f32 / h as f32,
            ..default()
        };
        let mut cam = Camera::default();
        cam.computed.clip_from_view = projection.get_clip_from_view();
        cam.computed.target_info = Some(RenderTargetInfo {
            physical_size: UVec2::new(w, h),
            scale_factor: 1.0,
        });
        let gt = GlobalTransform::IDENTITY;
        let vp = cam.logical_viewport_rect().unwrap();
        let tan_y = (projection.fov * 0.5).tan();
        let tan_x = tan_y * projection.aspect_ratio;
        let world_pos = Vec3::new(0.45 * tan_x * 100.0, 0.35 * tan_y * 100.0, -100.0);
        let rect_pos = project_speaker(&cam, &gt, world_pos, None).unwrap();
        assert_eq!(project_speaker(&cam, &gt, world_pos, Some(&nvf_play::lens_distortion::LensDistortionWarp(0.0))), Some(rect_pos));

        let barrel = nvf_play::lens_distortion::LensDistortionWarp(0.6);
        let warped = project_speaker(&cam, &gt, world_pos, Some(&barrel)).unwrap();
        assert_eq!(warped, nvf_play::lens_distortion::rectilinear_viewport_to_lens(rect_pos, vp, barrel.0).unwrap());
        assert!((warped - rect_pos).length() > 1.0);

        let corner = Vec3::new(0.99 * tan_x * 100.0, 0.99 * tan_y * 100.0, -100.0);
        assert!(project_speaker(&cam, &gt, corner, None).is_some());
        assert_eq!(project_speaker(&cam, &gt, corner, Some(&nvf_play::lens_distortion::LensDistortionWarp(-1.0))), None);
    }
}
