//! Hand-written replacements for title programs, chosen by the program's
//! hash (the 16 hex digits of `shader translated` lines). By default the
//! built-in set: `shaders/replace/<hash>.<stage>.hlsl`, compiled at build
//! time with the helper DXC (`build.rs`; a build without it has none).
//! `MACBOX_SHADER_REPLACE=<folder>` takes the folder's files instead, and
//! `MACBOX_SHADER_REPLACE=0` turns replacements off.
//!
//! A folder holds `<hash>.<stage>.dxil` (`stage`: `compute`, `pixel`,
//! `vertex` or `mesh`), a DXIL container compiled with dxc (`cs_6_6` and the
//! like, entry `main`). Only the code is replaced: the program is still
//! translated (or taken from the shader cache, which never holds a
//! replacement), and its [`gdk_shader::emit::HostShader`] is kept with its
//! `dxil` swapped for the file's bytes. So the host builds the root
//! signature, fills the user data and binds the views from the
//! translation's interface, and the replacement may bind a part of that
//! interface and nothing else (a binding the root signature lacks makes the
//! Metal shader converter or D3D12 refuse the pipeline, and its draws are
//! dropped, as for a shader that does not translate). A container with a
//! root signature of its own (`RTS0`) is refused: the host's is put in.
//!
//! The idea and the file naming follow larp's `shader_replace.rs`
//! (GPL-3.0-or-later, `docs/provenance.md`); this is a smaller form of it.
//! Not yet: programs that do not translate (larp's `.interface` files),
//! extra ray-tracing structure views (`.views`), the compute variant made
//! for thread-count dispatches, and mesh/pixel pairs translated again
//! together (`translate_linked`); those keep the translation.

#![cfg_attr(not(windows), allow(dead_code))]

use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::sync::OnceLock;

/// The name of the replacement file for a program.
pub(crate) fn file_name(hash: &str, stage: &str) -> String {
    format!("{hash}.{stage}.dxil")
}

/// Why `bytes` cannot replace a program's code, if they cannot.
pub(crate) fn refusal(bytes: &[u8]) -> Option<&'static str> {
    let word = |at: usize| -> Option<usize> {
        Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?) as usize)
    };
    if bytes.get(..4) != Some(b"DXBC") || word(24) != Some(bytes.len()) {
        return Some("not a DXBC container of its stated size");
    }
    let Some(count) = word(28) else {
        return Some("truncated container");
    };
    let mut dxil = false;
    for i in 0..count {
        let Some(at) = word(32 + 4 * i) else {
            return Some("truncated part table");
        };
        match bytes.get(at..at + 4) {
            Some(b"RTS0") => return Some("it carries a root signature (RTS0); the host puts in its own"),
            Some(b"DXIL") => dxil = true,
            Some(_) => {}
            None => return Some("a part runs past the container"),
        }
    }
    (!dxil).then_some("no DXIL part")
}

/// The replacement in `dir` for the program `hash` of `stage`: `Ok(None)`
/// when there is no file for it, `Err` (the file and why) when there is one
/// that cannot be used.
pub(crate) fn replacement_in(dir: &Path, hash: &str, stage: &str) -> Result<Option<(PathBuf, Vec<u8>)>, String> {
    let path = dir.join(file_name(hash, stage));
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    match refusal(&bytes) {
        Some(why) => Err(format!("{}: {why}", path.display())),
        None => Ok(Some((path, bytes))),
    }
}

/// The replacement files (`*.dxil`) in `dir`.
fn count_files(dir: &Path) -> std::io::Result<usize> {
    Ok(std::fs::read_dir(dir)?
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "dxil"))
        .count())
}

#[cfg(windows)]
include!(concat!(env!("OUT_DIR"), "/replacements.rs"));

/// Where replacements come from, decided once (and logged then).
#[cfg(windows)]
enum Source {
    Off,
    BuiltIn,
    Folder(PathBuf),
}

#[cfg(windows)]
fn source() -> &'static Source {
    static SOURCE: OnceLock<Source> = OnceLock::new();
    SOURCE.get_or_init(|| match std::env::var_os("MACBOX_SHADER_REPLACE").filter(|v| !v.is_empty()) {
        Some(v) if v == "0" => {
            tracing::info!("MACBOX_SHADER_REPLACE=0: no replacement shaders");
            Source::Off
        }
        Some(_) => folder().map_or(Source::Off, |d| Source::Folder(d.to_owned())),
        None => {
            tracing::info!(programs = BUILT.len(), "replacement shaders: the built-in set");
            Source::BuiltIn
        }
    })
}

/// The folder `MACBOX_SHADER_REPLACE` names, read once; the line saying so
/// is logged then.
#[cfg(windows)]
fn folder() -> Option<&'static Path> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = PathBuf::from(std::env::var_os("MACBOX_SHADER_REPLACE").filter(|v| !v.is_empty() && v != "0")?);
        match count_files(&dir) {
            Ok(files) => {
                tracing::info!(dir = %dir.display(), files, "MACBOX_SHADER_REPLACE: replacement shaders by hash");
                Some(dir)
            }
            Err(e) => {
                tracing::warn!(dir = %dir.display(), error = %e, "MACBOX_SHADER_REPLACE: the folder cannot be read; no replacements");
                None
            }
        }
    })
    .as_deref()
}

/// The code to use in place of the translation's for the program `hash` of
/// `stage`, if the replacement folder has a usable one; one line per
/// program replaced, or per file refused.
#[cfg(windows)]
pub(crate) fn replacement(hash: &str, stage: &str) -> Option<Vec<u8>> {
    let found = match source() {
        Source::Off => return None,
        Source::BuiltIn => {
            let &(_, _, bytes) = BUILT.iter().find(|(h, s, _)| *h == hash && *s == stage)?;
            match refusal(bytes) {
                None => Ok(Some((PathBuf::from(format!("built-in {}", file_name(hash, stage))), bytes.to_vec()))),
                Some(why) => Err(format!("built-in {}: {why}", file_name(hash, stage))),
            }
        }
        Source::Folder(dir) => replacement_in(dir, hash, stage),
    };
    match found {
        Ok(Some((path, bytes))) => {
            tracing::info!(
                hash,
                stage,
                file = %path.display(),
                bytes = bytes.len(),
                blake3 = %&blake3::hash(&bytes).to_hex()[..16],
                "shader replaced"
            );
            Some(bytes)
        }
        Ok(None) => None,
        Err(why) => {
            tracing::warn!(hash, stage, why, "shader replacement refused; the translation is used");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A container of `parts`, each `(fourcc, data)`, with no digest.
    fn container(parts: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
        let head = 32 + 4 * parts.len();
        let size = head + parts.iter().map(|(_, d)| 8 + d.len()).sum::<usize>();
        let mut v = Vec::with_capacity(size);
        v.extend_from_slice(b"DXBC");
        v.extend_from_slice(&[0; 16]);
        v.extend_from_slice(&1u32.to_le_bytes());
        v.extend_from_slice(&(size as u32).to_le_bytes());
        v.extend_from_slice(&(parts.len() as u32).to_le_bytes());
        let mut at = head;
        for (_, d) in parts {
            v.extend_from_slice(&(at as u32).to_le_bytes());
            at += 8 + d.len();
        }
        for (f, d) in parts {
            v.extend_from_slice(*f);
            v.extend_from_slice(&(d.len() as u32).to_le_bytes());
            v.extend_from_slice(d);
        }
        v
    }

    #[test]
    fn a_dxil_container_is_used_and_one_with_a_root_signature_is_not() {
        assert_eq!(refusal(&container(&[(b"DXIL", &[0; 8])])), None);
        assert!(refusal(&container(&[(b"DXIL", &[0; 8]), (b"RTS0", &[0; 4])])).is_some_and(|w| w.contains("RTS0")));
        assert_eq!(refusal(&container(&[(b"PSV0", &[0; 4])])), Some("no DXIL part"));
        let mut short = container(&[(b"DXIL", &[0; 8])]);
        short.pop();
        assert!(refusal(&short).is_some());
        assert!(refusal(b"not a container").is_some());
    }

    #[test]
    fn the_file_is_found_by_hash_and_stage() {
        let dir = tempfile::tempdir().unwrap();
        let good = container(&[(b"DXIL", &[1; 8])]);
        std::fs::write(dir.path().join("fedcba9876543210.compute.dxil"), &good).unwrap();
        std::fs::write(dir.path().join("0123456789abcdef.pixel.dxil"), b"junk").unwrap();
        let (path, bytes) = replacement_in(dir.path(), "fedcba9876543210", "compute").unwrap().unwrap();
        assert_eq!(bytes, good);
        assert!(path.ends_with("fedcba9876543210.compute.dxil"));
        // Another stage of the same program, or another program: none.
        assert!(replacement_in(dir.path(), "fedcba9876543210", "pixel").unwrap().is_none());
        assert!(replacement_in(dir.path(), "0011223344556677", "compute").unwrap().is_none());
        // A file that is not a container: refused, with its name.
        let err = replacement_in(dir.path(), "0123456789abcdef", "pixel").unwrap_err();
        assert!(err.contains("0123456789abcdef.pixel.dxil"), "{err}");
        assert_eq!(count_files(dir.path()).unwrap(), 2);
    }
}
