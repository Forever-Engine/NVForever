//! The player's camera for JohnnyGuitar's camera functions (`fnv_extender::nvse_jg_nif`):
//! after the camera is placed (`control::place_camera`), the scripts' overrides of the
//! third-person camera (SetCameraTranslate, SetCameraRotate) are put on it, and the
//! camera's place, angles and field of view are told to the game for
//! GetCameraTranslation and WorldToScreen. The fly camera, when on, is
//! left alone; `free_cam::fly` puts the view there first, so what is told is where the
//! view really is (a script that projects through a camera it flew there reads it).

use crate::control::PlayerControl;
use crate::script::ScriptState;
use crate::{space, PlayerCamera, PlaySet};
use bevy::prelude::*;
use fnv_game::functions::camera::CameraView;

pub struct ScriptCameraPlugin;

impl Plugin for ScriptCameraPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, script_camera.in_set(PlaySet::Physics).after(crate::control::place_camera).after(crate::free_cam::fly));
    }
}

/// The heading (radians, clockwise from north) and pitch (up positive, as
/// `space::look_rotation`'s) from `from` to `to`, game space.
fn aim(from: [f32; 3], to: [f32; 3]) -> (f32, f32) {
    let d = [to[0] - from[0], to[1] - from[1], to[2] - from[2]];
    let flat = (d[0] * d[0] + d[1] * d[1]).sqrt();
    (d[0].atan2(d[1]), d[2].atan2(flat.max(1e-6)))
}

/// Convert ITR `SetCameraAngle` Euler degrees `[x_pitch, y_roll, z_heading]` into the
/// Bevy camera quaternion matching `natural_rotation` (`[-pitch, roll, -yaw]`) [design].
pub(crate) fn itr_camera_rotation(deg: [f32; 3]) -> Quat {
    Quat::from_euler(EulerRot::YXZ, -deg[2].to_radians(), -deg[0].to_radians(), deg[1].to_radians())
}

pub(crate) fn script_camera(mut script: Option<ResMut<ScriptState>>, control: Res<PlayerControl>, mut cams: Query<(&mut Transform, &Projection), With<PlayerCamera>>) {
    let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else { return };
    let Ok((mut t, projection)) = cams.single_mut() else { return };
    let third = control.third_person_view();
    {
        let (yaw, pitch, roll) = t.rotation.to_euler(EulerRot::YXZ);
        rt.game.ui.camera.natural_rotation = Some([-pitch.to_degrees(), roll.to_degrees(), (-yaw).to_degrees()]);
    }
    let (fly, over, rot, track) = (rt.game.ui.camera.fly_on, rt.game.ui.camera.translate_override, rt.game.ui.camera.rotate_override, rt.game.ui.camera.rotate_track);
    if third && !fly {
        if let Some(o) = over {
            // The override is a place in the world [hypothesis: ext-jg-nif-camera.md §2].
            t.translation = space::to_bevy(o);
        }
        let base = rt.game.ui.camera.rotate_base;
        if rot.iter().any(Option::is_some) || track.is_some() || base.is_some() {
            let (yaw, mut pitch, mut roll) = t.rotation.to_euler(EulerRot::YXZ);
            let mut heading = -yaw;
            // A captured rotation (SetCameraRotate 1 -1) is what the axes are added to,
            // and what an axis with no override holds.
            if let Some(b) = base {
                (heading, pitch, roll) = (b[2].to_radians(), -b[0].to_radians(), b[1].to_radians());
            }
            if let Some(target) = track.and_then(|r| rt.game.ref_pos_rot(r)).map(|(p, _)| p) {
                (heading, pitch) = aim(space::to_game(t.translation), target);
            }
            // X as the game's angles have it, down positive.
            let off = base.unwrap_or([0.0; 3]);
            if let Some(x) = rot[0] {
                pitch = -(off[0] + x).to_radians();
            }
            if let Some(y) = rot[1] {
                roll = (off[1] + y).to_radians();
            }
            if let Some(z) = rot[2] {
                heading = (off[2] + z).to_radians();
            }
            t.rotation = Quat::from_euler(EulerRot::YXZ, -heading, pitch, roll);
        }
    }
    // ITR `SetCameraAngle enable x y z`: override the camera orientation in degrees
    // (unless fly cam owns the camera) [documented: SetCameraAngle; design].
    if !fly {
        if let Some([x, y, z]) = rt.game.other.itr.camera_angle {
            t.rotation = itr_camera_rotation([x as f32, y as f32, z as f32]);
        }
    }
    let (yaw, pitch, roll) = t.rotation.to_euler(EulerRot::YXZ);
    let (fov_y, aspect) = match projection {
        Projection::Perspective(p) => (p.fov, p.aspect_ratio),
        _ => (std::f32::consts::FRAC_PI_2, 16.0 / 9.0),
    };
    rt.game.ui.camera.view = Some(CameraView { pos: space::to_game(t.translation), heading: -yaw, pitch, roll, fov_y, aspect, first_person: !third });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_app() -> App {
        let mut app = App::new();
        app.insert_resource(PlayerControl::default());
        app.insert_resource(ScriptState::over_no_plugins());
        app.world_mut().spawn((
            PlayerCamera,
            Transform::IDENTITY,
            Projection::Perspective(PerspectiveProjection::default()),
        ));
        app.add_systems(Update, script_camera);
        app
    }

    #[test]
    fn itr_set_camera_angle_overrides_view_and_releases_when_cleared() {
        let mut app = test_app();
        // 1. SetCameraAngle 1 15 -5 45 overrides camera rotation and CameraView.
        app.world_mut().resource_mut::<ScriptState>().rt.as_mut().unwrap().game.other.itr.camera_angle = Some([15.0, -5.0, 45.0]);
        app.update();
        let view = app.world().resource::<ScriptState>().rt.as_ref().unwrap().game.ui.camera.view.clone().unwrap();
        assert!((view.pitch.to_degrees() + 15.0).abs() < 0.05, "pitch: {}", view.pitch.to_degrees());
        assert!((view.roll.to_degrees() + 5.0).abs() < 0.05, "roll: {}", view.roll.to_degrees());
        assert!((view.heading.to_degrees() - 45.0).abs() < 0.05, "heading: {}", view.heading.to_degrees());

        // 2. Fly cam on leaves camera untouched.
        let natural = Quat::from_euler(EulerRot::YXZ, 0.0, 0.0, 0.0);
        for mut t in app.world_mut().query_filtered::<&mut Transform, With<PlayerCamera>>().iter_mut(app.world_mut()) {
            t.rotation = natural;
        }
        app.world_mut().resource_mut::<ScriptState>().rt.as_mut().unwrap().game.ui.camera.fly_on = true;
        app.update();
        let rot_fly = app.world_mut().query_filtered::<&Transform, With<PlayerCamera>>().single(app.world()).unwrap().rotation;
        assert!(rot_fly.abs_diff_eq(natural, 1e-5), "fly cam ignores SetCameraAngle");

        // 3. Clearing camera_angle (SetCameraAngle 0 ...) restores natural rotation.
        {
            let mut script = app.world_mut().resource_mut::<ScriptState>();
            let rt = script.rt.as_mut().unwrap();
            rt.game.ui.camera.fly_on = false;
            rt.game.other.itr.camera_angle = None;
        }
        app.update();
        let rot_clear = app.world_mut().query_filtered::<&Transform, With<PlayerCamera>>().single(app.world()).unwrap().rotation;
        assert!(rot_clear.abs_diff_eq(natural, 1e-5), "cleared override leaves camera natural");
    }
}
