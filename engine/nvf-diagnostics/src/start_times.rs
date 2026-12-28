use bevy::prelude::Resource;
/// Durations (seconds) of the startup phases in `main()` between `crash::install` and
/// Bevy's `LogPlugin` (#3127) [design, #3127]. Logged once the log plugin is up (and
/// printed to stderr before it) and attached to the start's `slow_load` report (#2407).
#[derive(Resource, Clone, Debug, Default, PartialEq)]
pub struct PreWindowTimes {
    /// Total elapsed seconds from `crash::install` until `LogPlugin` is added.
    pub total: f64,
    /// Opening and validating plugins (`world::open_plugins`).
    pub plugins: f64,
    /// Reading and remapping a `--load` save (`start_from_save`); `None` without `--load`.
    pub save: Option<f64>,
    /// Mounting archives and loading the NIF schema (`GameData::open_for_plugins_*`).
    pub archives: f64,
    /// Building the ESM load order, world index, BOS and regions (`WorldData::open`).
    pub index: f64,
    /// Preparing the generated LOD job and LOD grids (`lodgen_job`, `lod::lod_grids`).
    pub lod: f64,
    /// Building actor records and character-creator data (`ActorWorld::build`, `Creator::build`).
    pub actors: Option<f64>,
    /// Building the residents table (`Residents::build`).
    pub residents: Option<f64>,
    /// Building furniture data (`Furnishings::build`).
    pub furniture: Option<f64>,
    /// Building the navmesh graph (`NavState::build`).
    pub nav: Option<f64>,
}

impl PreWindowTimes {
    /// Sum of the individually timed phases, seconds.
    pub fn accounted(&self) -> f64 {
        self.plugins
            + self.save.unwrap_or(0.0)
            + self.archives
            + self.index
            + self.lod
            + self.actors.unwrap_or(0.0)
            + self.residents.unwrap_or(0.0)
            + self.furniture.unwrap_or(0.0)
            + self.nav.unwrap_or(0.0)
    }

    /// Time between `crash::install` and `LogPlugin` outside the named phases, seconds.
    pub fn other(&self) -> f64 {
        (self.total - self.accounted()).max(0.0)
    }

    /// Total pre-window time in milliseconds.
    pub fn total_ms(&self) -> f64 {
        self.total * 1000.0
    }

    /// One-line summary for stderr and the run log.
    pub fn line(&self) -> String {
        let mut parts = Vec::with_capacity(10);
        parts.push(format!("plugins {:.2} s", self.plugins));
        if let Some(s) = self.save {
            parts.push(format!("save {s:.2} s"));
        }
        parts.push(format!("archives {:.2} s", self.archives));
        parts.push(format!("index {:.2} s", self.index));
        parts.push(format!("lod {:.2} s", self.lod));
        if let Some(s) = self.actors {
            parts.push(format!("actors {s:.2} s"));
        }
        if let Some(s) = self.residents {
            parts.push(format!("residents {s:.2} s"));
        }
        if let Some(s) = self.furniture {
            parts.push(format!("furniture {s:.2} s"));
        }
        if let Some(s) = self.nav {
            parts.push(format!("nav {s:.2} s"));
        }
        parts.push(format!("other {:.2} s", self.other()));
        format!("start: before the window: {:.2} s ({})", self.total, parts.join(", "))
    }

    /// Structured milliseconds breakdown for `slow_load` reports (#2407, #3127).
    pub fn to_json(&self) -> serde_json::Value {
        let ms = |s: f64| serde_json::json!((s * 1000.0).round());
        let mut map = serde_json::Map::new();
        map.insert("total_ms".into(), ms(self.total));
        map.insert("plugins_ms".into(), ms(self.plugins));
        if let Some(s) = self.save {
            map.insert("save_ms".into(), ms(s));
        }
        map.insert("archives_ms".into(), ms(self.archives));
        map.insert("index_ms".into(), ms(self.index));
        map.insert("lod_ms".into(), ms(self.lod));
        if let Some(s) = self.actors {
            map.insert("actors_ms".into(), ms(s));
        }
        if let Some(s) = self.residents {
            map.insert("residents_ms".into(), ms(s));
        }
        if let Some(s) = self.furniture {
            map.insert("furniture_ms".into(), ms(s));
        }
        if let Some(s) = self.nav {
            map.insert("nav_ms".into(), ms(s));
        }
        map.insert("other_ms".into(), ms(self.other()));
        serde_json::Value::Object(map)
    }
}
