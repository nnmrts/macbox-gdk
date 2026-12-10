//! `cargo xtask suite`: the game test suite. Visits the spots in
//! `tools/macos/game/suite/spots.toml` in the running game (macOS) and runs
//! their tests; results go to `$GAME_OUT/suite/<time>/`. `suite ratchet`
//! compares a run with the baseline of accepted main runs. `suite ui` serves a
//! local page to choose spots and tests, start runs and read their results.
//! `suite share` and `suite rigs` share a run's summary line with the
//! Sommelier hub and gather the shared lines into a table of Macs; `suite
//! audit` spot-checks shared lines against the owner's own runs.

pub mod config;
mod checks;
pub(crate) mod game;
mod load;
mod ratchet;
mod rigs;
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
        /// Every test of the chosen spots, enabled or not (`--tests` wins).
        #[arg(long)]
        all_tests: bool,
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
    /// The gate's baseline of accepted main runs: `check`, `accept`, `show`.
    Ratchet {
        #[command(subcommand)]
        cmd: ratchet::Cmd,
    },
    /// The owner's landing override for the checked-out batch: prints
    /// `run <sha> [reason]`, `skip <sha> [reason]` or `none`.
    Override {
        /// One commit sha per line, optionally followed by `skip`, then the
        /// reason.
        #[arg(long)]
        file: PathBuf,
        /// Where the batch starts: commits from its merge base with HEAD.
        #[arg(long, default_value = "origin/main")]
        base: String,
    },
    /// Print the running game's state: gameplay, idle, scripted, pause,
    /// photo-ui or photo.
    State,
    /// Send a run's one-line summary (machine numbers, commit, suite
    /// version, per-test results, fps, load numbers) to the Sommelier hub,
    /// topic `rigs`.
    Share {
        /// The run folder (default: the newest under $GAME_OUT/suite).
        #[arg(long)]
        run: Option<PathBuf>,
        /// Print exactly the line that would be sent, and send nothing.
        #[arg(long)]
        dry_run: bool,
        /// Share a run made from a tree with uncommitted changes (the line
        /// says dirty).
        #[arg(long)]
        allow_dirty: bool,
    },
    /// Print a Markdown table of the shared lines: fps per chip and spot.
    Rigs {
        /// Read the lines from this file (`-`: stdin) instead of
        /// `sommelier log --topic rigs --json`.
        #[arg(long)]
        from: Option<PathBuf>,
    },
    /// Check a sample of the shared lines from Macs like yours (same chip
    /// family and macOS major) against your own runs at the same commit and
    /// suite version: pass or fail per test, not fps. Prints the result for
    /// you only; sends nothing.
    Audit {
        /// Read the lines from this file (`-`: stdin) instead of
        /// `sommelier log --topic rigs --json`.
        #[arg(long)]
        from: Option<PathBuf>,
        /// How many lines to check.
        #[arg(long, default_value_t = 3)]
        sample: usize,
        /// The commit whose first 16 hex digits seed the sample (public, so
        /// anyone can draw the same lines).
        #[arg(long, default_value = "origin/main")]
        seed_commit: String,
    },
}

pub fn main(root: &Path, cmd: Cmd) -> Result<()> {
    match cmd {
        Cmd::Run { spots, tests, all_tests, launch, stop, baseline, env, out } => {
            let cfg = config::load(root)?;
            let env = env.split_whitespace().map(str::to_owned).collect();
            run::run(root, cfg, run::Options { spots, tests, all_tests, launch, stop, baseline, env, out })
        }
        Cmd::Ratchet { cmd } => ratchet::main(root, cmd),
        Cmd::Override { file, base } => ratchet::override_main(root, &file, &base),
        Cmd::Ui { port } => ui::serve(root, port),
        Cmd::Share { run, dry_run, allow_dirty } => rigs::share(run, dry_run, allow_dirty),
        Cmd::Rigs { from } => rigs::rigs(from),
        Cmd::Audit { from, sample, seed_commit } => rigs::audit(root, from, sample, &seed_commit),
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
