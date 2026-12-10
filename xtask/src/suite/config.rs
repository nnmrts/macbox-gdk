//! `tools/macos/game/suite/spots.toml`: the spots and their tests.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Config {
    pub baseline: Baseline,
    #[serde(rename = "spot")]
    pub spots: Vec<Spot>,
}

/// Where the noise baseline is measured: a calm surface filling the picture,
/// in photo mode, so all that changes from frame to frame is noise.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Baseline {
    pub tp: [f64; 3],
    pub heading: f64,
    pub time: [u32; 2],
    pub weather: String,
    pub cam: [f64; 7],
    #[serde(default = "five")]
    pub settle: u64,
}

impl Baseline {
    pub fn spot(&self) -> Spot {
        Spot {
            id: "baseline".into(),
            name: "Noise baseline".into(),
            enabled: true,
            tp: self.tp,
            heading: self.heading,
            time: self.time,
            weather: self.weather.clone(),
            cam: self.cam,
            settle: self.settle,
            tests: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Spot {
    pub id: String,
    pub name: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    pub tp: [f64; 3],
    pub heading: f64,
    pub time: [u32; 2],
    pub weather: String,
    pub cam: [f64; 7],
    #[serde(default = "five")]
    pub settle: u64,
    #[serde(rename = "test")]
    pub tests: Vec<Test>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Test {
    pub id: String,
    pub kind: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub region: Option<[f64; 4]>,
    #[serde(default)]
    pub frames: Option<usize>,
    #[serde(default)]
    pub seconds: Option<f64>,
    #[serde(default)]
    pub every: Option<f64>,
    #[serde(default)]
    pub points: Option<Vec<[f64; 3]>>,
    #[serde(default)]
    pub min_height: Option<f64>,
    #[serde(default)]
    pub max_height: Option<f64>,
    #[serde(default)]
    pub min_fps: Option<f64>,
    /// `sanity`: the most of the picture that may move beyond the noise
    /// (percent of pixel-pairs).
    #[serde(default)]
    pub max_moving: Option<f64>,
    /// `light_switch`: the key pressed at the switch (Y) and the seconds
    /// waited after it (3).
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub wait: Option<f64>,
    /// `close_up`: the second, closer camera, and the region measured there
    /// (`region` is the one measured from the spot's camera).
    #[serde(default)]
    pub near_cam: Option<[f64; 7]>,
    #[serde(default)]
    pub near_region: Option<[f64; 4]>,
    /// `approach`: the cameras the test comes from before it settles on its
    /// own camera, one measurement per entry.
    #[serde(default)]
    pub from_cams: Option<Vec<[f64; 7]>>,
    #[serde(default)]
    pub min: Option<f64>,
    #[serde(default)]
    pub max: Option<f64>,
    /// The ratchet's margin beyond the worst baseline value, in the value's
    /// unit, instead of the computed one (`suite ratchet`): one number for
    /// every metric, or a table per metric (`sanity`: `fps`, `moving`).
    #[serde(default)]
    pub ratchet_margin: Option<RatchetMargin>,
    /// The ratchet's drift rule: how many anchor spreads the window median
    /// may fall behind the anchor (default `MACBOX_SUITE_RATCHET_DRIFT`, 1).
    #[serde(default)]
    pub ratchet_drift: Option<f64>,
    /// Where this test runs instead of the spot's own place, time or camera
    /// (any left out: the spot's).
    #[serde(default)]
    pub tp: Option<[f64; 3]>,
    #[serde(default)]
    pub heading: Option<f64>,
    #[serde(default)]
    pub time: Option<[u32; 2]>,
    #[serde(default)]
    pub cam: Option<[f64; 7]>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(untagged)]
pub enum RatchetMargin {
    All(f64),
    Per(std::collections::BTreeMap<String, f64>),
}

impl Test {
    /// The spot as this test wants it: its own place, time and camera where
    /// it gives them.
    pub fn place(&self, spot: &Spot) -> Spot {
        let mut s = spot.clone();
        s.tp = self.tp.unwrap_or(s.tp);
        s.heading = self.heading.unwrap_or(s.heading);
        s.time = self.time.unwrap_or(s.time);
        s.cam = self.cam.unwrap_or(s.cam);
        s.tests.clear();
        s
    }

    pub fn title(&self) -> String {
        self.name.clone().unwrap_or_else(|| self.kind.clone())
    }

    pub fn region(&self) -> [f64; 4] {
        self.region.unwrap_or([0.0, 0.0, 1.0, 1.0])
    }
}

fn yes() -> bool {
    true
}

fn five() -> u64 {
    5
}

pub fn load(root: &std::path::Path) -> anyhow::Result<Config> {
    let path = root.join("tools/macos/game/suite/spots.toml");
    let text = std::fs::read_to_string(&path).map_err(|e| anyhow::anyhow!("reading {}: {e}", path.display()))?;
    toml::from_str(&text).map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))
}
