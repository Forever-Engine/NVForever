//! Bind the Code Mods weather adapter to the live renderer and surface simulation.
use crate::{sky::SkyState, surface_weather::WeatherField, FlyCam};
use bevy::prelude::*;
pub use nvf_codemod_host::codemod_weather::{
    soft_streak_image, CodemodSkyOverride, CodemodWeather,
};
use nvf_codemod_host::codemod_weather::{
    CodemodPrecipTag, RainField, RainSample, VanillaWeatherBase, WeatherSky,
};
use nvf_play::codemod_p2a::Phase2aBridge;

impl WeatherSky for SkyState {
    fn base(&self) -> VanillaWeatherBase {
        let sky = self;
        let fog_base = sky.game_fog().unwrap_or((500.0, 10_000.0, 1.0));
        let wind_bevy = crate::wind_dust::game_wind_velocity(sky).unwrap_or(Vec2::ZERO);
        VanillaWeatherBase {
            sky_zenith: sky.game_color(fnv_world::sky::ColorType::SkyUpper),
            sky_horizon: sky.game_color(fnv_world::sky::ColorType::Horizon),
            sky_lower: sky.game_color(fnv_world::sky::ColorType::SkyLower),
            sun_color: sky.game_color(fnv_world::sky::ColorType::Sun),
            sun_dir_game: sky.sun_dir_game(),
            ambient_color: sky.game_color(fnv_world::sky::ColorType::Ambient),
            directional_color: sky.game_color(fnv_world::sky::ColorType::Sunlight),
            fog_start: fog_base.0,
            fog_end: fog_base.1,
            fog_color: sky.game_color(fnv_world::sky::ColorType::Fog),
            cloud_color: sky.cloud_color_for(&sky.weather, 0),
            wind_game: [wind_bevy.x, -wind_bevy.y, 0.0],
        }
    }

    fn game_fog(&self) -> Option<(f32, f32, f32)> {
        self.game_fog()
    }
    fn wind(&self) -> Option<Vec2> {
        crate::wind_dust::game_wind_velocity(self)
    }
    fn weather(&self) -> &fnv_world::sky::Weather {
        &self.weather
    }
    fn previous(&self) -> Option<&fnv_world::sky::Weather> {
        self.prev.as_ref()
    }
    fn fade(&self) -> f32 {
        self.fade
    }
    fn interior(&self) -> bool {
        self.interior.is_some()
    }
    fn raining(&self) -> bool {
        self.raining()
    }
    fn refresh(&mut self) {
        self.refresh()
    }
    fn current(&self) -> Option<&CodemodSkyOverride> {
        self.codemod_override.as_deref()
    }
    fn override_slot(&mut self) -> &mut Option<Box<CodemodSkyOverride>> {
        &mut self.codemod_override
    }
}

impl RainField for WeatherField {
    fn nearby_rain(&self) -> Option<f32> {
        self.nearby_rain()
    }
    fn wind(&self) -> [f32; 2] {
        self.wind
    }
    fn local(&self, pos: Vec3) -> Option<RainSample> {
        self.local(pos).map(|s| RainSample {
            ground_height: s.ground_height,
            exposure: s.exposure,
            rain: s.rain,
        })
    }
}

#[allow(clippy::too_many_arguments)]
pub fn sync_and_fold(
    commands: Commands,
    bridge: Option<Res<Phase2aBridge>>,
    state: ResMut<CodemodWeather>,
    mut sky: ResMut<SkyState>,
    time: Res<Time>,
    cam: Query<&GlobalTransform, With<FlyCam>>,
    meshes: ResMut<Assets<Mesh>>,
    materials: ResMut<Assets<StandardMaterial>>,
    images: ResMut<Assets<Image>>,
    precip_q: Query<(&mut Transform, &mut CodemodPrecipTag)>,
    point_lights: Query<&mut PointLight>,
    underwater: Option<Res<crate::underwater::CameraSubmerged>>,
    surface: Option<Res<crate::surface_weather::WeatherField>>,
) {
    nvf_codemod_host::codemod_weather::sync_and_fold(
        commands,
        bridge,
        state,
        &mut *sky,
        time,
        cam,
        meshes,
        materials,
        images,
        precip_q,
        point_lights,
        underwater,
        surface
            .as_deref()
            .filter(|f| f.enabled())
            .map(|f| f as &dyn RainField),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvf_play::codemod_p2a::fnv_codemod::modifiers::{
        InstanceGeneration, SessionEpoch, TierKind,
    };
    use nvf_play::codemod_p2a::fnv_codemod::{
        modifiers::{BlendMode, LayerName, OwnerScope},
        phase2a::{
            LayerMeta, Phase2aAction, Phase2aCommand, PrecipitationKind, PrecipitationSpec, Rgb,
            WeatherLayerPatch,
        },
    };

    fn owner(id: &str, gen: u64) -> OwnerScope {
        OwnerScope::new(
            SessionEpoch::FIRST,
            id,
            InstanceGeneration(gen),
            TierKind::Gameplay,
        )
    }

    #[test]
    fn replacing_precip_tint_at_same_kind_and_count_updates_active_material() {
        use nvf_play::codemod_p2a::fnv_codemod::phase2a::Phase2aHost;

        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<Assets<Image>>()
            .init_resource::<CodemodWeather>()
            .init_resource::<SkyState>()
            .insert_resource(Phase2aBridge::default())
            .add_systems(Update, sync_and_fold);

        let o = owner("tint-mod", 1);
        let name = LayerName::new("precip").unwrap();
        let meta = LayerMeta {
            name: name.clone(),
            priority: 5,
            weight: 1.0,
            mode: BlendMode::Override,
        };
        let push = |app: &mut App, density: f32, tint: Rgb| {
            let bridge = app.world().resource::<Phase2aBridge>();
            bridge.apply_action(Phase2aAction::Command(Phase2aCommand::SetWeatherLayer {
                owner: o.clone(),
                load_ordinal: 0,
                spec: meta.clone(),
                patch: Box::new(WeatherLayerPatch {
                    precipitation: Some(PrecipitationSpec {
                        kind: PrecipitationKind::Rain,
                        density,
                        speed: 1.0,
                        tint,
                    }),
                    ..default()
                }),
            }));
            app.update();
        };
        let mat_color = |app: &App| {
            let handle = app
                .world()
                .resource::<CodemodWeather>()
                .precip_material
                .clone()
                .unwrap();
            app.world()
                .resource::<Assets<StandardMaterial>>()
                .get(&handle)
                .unwrap()
                .base_color
        };

        // Initial red precipitation at density 0.5.
        push(&mut app, 0.5, Rgb::new(1.0, 0.0, 0.0));
        let initial_entities = app
            .world()
            .resource::<CodemodWeather>()
            .precip_entities
            .clone();
        assert!(!initial_entities.is_empty());
        let red_color = mat_color(&app).to_linear();
        assert!(red_color.red > 0.5 && red_color.blue == 0.0);

        // Replace with blue tint at identical kind and density (particle count unchanged).
        push(&mut app, 0.5, Rgb::new(0.0, 0.0, 1.0));
        assert_eq!(
            app.world().resource::<CodemodWeather>().precip_entities,
            initial_entities,
            "particles are reused"
        );
        let updated_blue = mat_color(&app);

        // Force a count-changing rebuild with the same blue tint and compare exact RGB.
        push(&mut app, 1.0, Rgb::new(0.0, 0.0, 1.0));
        assert_ne!(
            app.world()
                .resource::<CodemodWeather>()
                .precip_entities
                .len(),
            initial_entities.len()
        );
        let rebuilt_blue = mat_color(&app);
        assert_eq!(
            updated_blue, rebuilt_blue,
            "in-place tint update must match a full rebuild"
        );
    }
}
