//! `cargo xtask suite`: the game test suite. Visits the spots in
//! `tools/macos/game/suite/spots.toml` in the running game (macOS) and runs
//! their tests; results go to `$GAME_OUT/suite/<time>/`. `suite ui` serves a
//! local page to choose spots and tests, start runs and read their results.

pub mod config;
mod checks;
pub(crate) mod game;
mod run;
mod ui;

use std::path::{Path, PathBuf};

use anyhow::Result;
use clap::Subcommand;

#[derive(Subcommand)]
pub enum Cmd {
    /// Run the chosen spots and tests (default: those enabled in spots.toml).
    Run {
        /// Spot ids, comma-separated (default: the enabled spots).
        #[arg(long, value_delimiter = ',')]
        spots: Option<Vec<String>>,
        /// Tests as spot:test, comma-separated (default: the enabled tests).
        #[arg(long, value_delimiter = ',')]
        tests: Option<Vec<String>>,
        /// Launch a fresh game first instead of using the running one.
        #[arg(long)]
        launch: bool,
        /// Stop the game afterwards.
        #[arg(long)]
        stop: bool,
        /// Measure the noise baseline again first (it is also measured when
        /// there is none yet).
        #[arg(long)]
        baseline: bool,
        /// Extra environment for the launch: "VAR=value VAR2=value".
        #[arg(long, default_value = "")]
        env: String,
        /// The results folder (default: $GAME_OUT/suite/<time>).
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Serve the suite's web page on localhost.
    Ui {
        #[arg(long, default_value_t = 8765)]
        port: u16,
    },
    /// List the spots and their tests with their enabled flags.
    List,
    /// Print the running game's state: gameplay, idle, scripted, pause,
    /// photo-ui or photo.
    State,
}

pub fn main(root: &Path, cmd: Cmd) -> Result<()> {
    match cmd {
        Cmd::Run { spots, tests, launch, stop, baseline, env, out } => {
            let cfg = config::load(root)?;
            let env = env.split_whitespace().map(str::to_owned).collect();
            run::run(root, cfg, run::Options { spots, tests, launch, stop, baseline, env, out })
        }
        Cmd::Ui { port } => ui::serve(root, port),
        Cmd::State => {
            println!("{}", game::Game::new(root).state()?);
            Ok(())
        }
        Cmd::List => {
            let cfg = config::load(root)?;
            let on = |b: bool| if b { "on " } else { "off" };
            for s in &cfg.spots {
                println!("[{}] {}: {}", on(s.enabled), s.id, s.name);
                for t in &s.tests {
                    let mut limits = String::new();
                    if let Some(v) = t.min {
                        limits.push_str(&format!(" min {v}"));
                    }
                    if let Some(v) = t.max {
                        limits.push_str(&format!(" max {v}"));
                    }
                    println!("    [{}] {}:{} ({}) {}{limits}", on(t.enabled), s.id, t.id, t.kind, t.name.as_deref().unwrap_or(""));
                }
            }
            Ok(())
        }
    }
}
