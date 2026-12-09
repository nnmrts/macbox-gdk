//! Repository maintenance. Run with `cargo xtask <command>`.

mod gdk_slots;
mod names;
mod policy;
mod suite;
mod wide_stores;

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "xtask")]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Check file formats and content markers in tracked and non-ignored files.
    Policy {
        /// Check only what is staged for commit (used by the pre-commit hook).
        #[arg(long)]
        staged: bool,
    },
    /// Point git at .githooks/ so every commit runs the policy check.
    InstallHooks,
    /// List the title's 256-bit stores for `MACBOX_PATCH_WIDE` (macOS):
    /// `cargo xtask wide-stores <cached title image> > wide-sites.txt`.
    WideStores {
        /// The mapped title image in MacBox's cache (`images/macbox-image-<hash>.dll`).
        image: PathBuf,
    },
    /// Our D3D12.X method tables beside the console SDK's (local only):
    /// `cargo xtask gdk-slots <GDK>/xbox/include/gen9/d3d12_xs.h`.
    GdkSlots {
        /// The header from your own copy of the Microsoft GDK.
        header: PathBuf,
    },
    /// Drive the game on macOS (`tools/macos/game/<command>.sh`): launch,
    /// world, dock, photo, scene, burst, record, frames, intro, stop.
    /// Without a command, lists them.
    Game {
        /// The script's name and its arguments.
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// The system functions the game asked for that we do not implement
    /// yet, from its run logs, sorted by Apple's on-device model (`fm`)
    /// into a Markdown list.
    Names {
        /// How many of the newest run folders to read.
        #[arg(long, default_value_t = 10)]
        runs: usize,
        /// List the names and the prompts for `fm` without calling it.
        #[arg(long)]
        dry_run: bool,
        /// Write the Markdown here instead of to stdout.
        #[arg(long)]
        out: Option<PathBuf>,
        /// Seconds to wait for the run lock (a game run holds it) before giving up.
        #[arg(long, default_value_t = 1800)]
        wait: u64,
    },
    /// The game test suite (macOS): `suite run`, `suite ui`, `suite list`.
    Suite {
        #[command(subcommand)]
        cmd: suite::Cmd,
    },
}

fn main() -> Result<()> {
    let root = workspace_root();
    match Cli::parse().command {
        Cmd::Policy { staged } => policy::run(&root, staged),
        Cmd::WideStores { image } => wide_stores::run(&image),
        Cmd::GdkSlots { header } => gdk_slots::run(&root, &header),
        Cmd::Game { args } => game(&root, &args),
        Cmd::Suite { cmd } => suite::main(&root, cmd),
        Cmd::Names { runs, dry_run, out, wait } => names::run(names::Args { runs, dry_run, out, wait }),
        Cmd::InstallHooks => {
            let status = Command::new("git")
                .args(["config", "core.hooksPath", ".githooks"])
                .current_dir(&root)
                .status()
                .context("running git")?;
            anyhow::ensure!(
                status.success(),
                "git config failed (is this a git repository?)"
            );
            println!("hooks installed: commits now run `cargo xtask policy --staged`");
            Ok(())
        }
    }
}

/// Runs `tools/macos/game/<name>.sh` with the rest of `args`, or lists the
/// scripts with their first comment line.
fn game(root: &Path, args: &[String]) -> Result<()> {
    let dir = root.join("tools/macos/game");
    let Some((name, rest)) = args.split_first() else {
        let mut names: Vec<_> = std::fs::read_dir(&dir)
            .with_context(|| format!("reading {}", dir.display()))?
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|n| n.ends_with(".sh") && n != "lib.sh")
            .collect();
        names.sort();
        for n in names {
            let text = std::fs::read_to_string(dir.join(&n)).unwrap_or_default();
            let usage = text.lines().nth(1).unwrap_or("").trim_start_matches("# ");
            println!("{usage}");
        }
        return Ok(());
    };
    let script = dir.join(format!("{name}.sh"));
    anyhow::ensure!(script.is_file(), "no game command `{name}` (cargo xtask game lists them)");
    let status = Command::new("sh").arg(&script).args(rest).current_dir(root).status().context("running sh")?;
    std::process::exit(status.code().unwrap_or(1));
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask lives in the workspace")
        .into()
}
