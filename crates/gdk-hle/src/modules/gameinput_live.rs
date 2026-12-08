//! Opt-in external GameInput state for interactive diagnostics.

use std::io::Read;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const POLL_INTERVAL: Duration = Duration::from_millis(16);
const MAX_BYTES: usize = 1024;

pub(super) struct LiveKeys {
    path: Option<PathBuf>,
    next_read: Option<Instant>,
    keys: Vec<u8>,
}

impl Default for LiveKeys {
    fn default() -> Self {
        Self {
            path: std::env::var_os("MACBOX_KEYS_FILE").filter(|p| !p.is_empty()).map(PathBuf::from),
            next_read: None,
            keys: Vec::new(),
        }
    }
}

impl LiveKeys {
    pub(super) fn poll(&mut self, now: Instant) -> &[u8] {
        if let Some(path) = &self.path
            && self.next_read.is_none_or(|next| now >= next)
        {
            self.next_read = Some(now + POLL_INTERVAL);
            self.keys.clear();
            if let Ok(file) = std::fs::File::open(path) {
                let mut text = String::new();
                if file.metadata().is_ok_and(|m| m.is_file())
                    && file.take((MAX_BYTES + 1) as u64).read_to_string(&mut text).is_ok()
                    && text.len() <= MAX_BYTES
                {
                    for name in text.split(|c: char| c.is_ascii_whitespace() || c == ',').filter(|s| !s.is_empty()) {
                        let Some(key) = super::virtual_key(name) else {
                            self.keys.clear();
                            break;
                        };
                        if !self.keys.contains(&key) {
                            self.keys.push(key);
                        }
                    }
                }
            }
        }
        self.current()
    }

    pub(super) fn current(&self) -> &[u8] {
        &self.keys
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_state_holds_replaces_and_releases_keys() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("keys");
        let mut live = LiveKeys { path: Some(path.clone()), next_read: None, keys: Vec::new() };
        let start = Instant::now();
        assert!(live.poll(start).is_empty());

        std::fs::write(&path, "Enter, w L w\n").unwrap();
        assert_eq!(live.poll(start + POLL_INTERVAL), &[0x0d, b'W', b'L']);
        assert_eq!(live.poll(start + 2 * POLL_INTERVAL), &[0x0d, b'W', b'L']);
        std::fs::write(&path, "Left").unwrap();
        assert_eq!(live.poll(start + 3 * POLL_INTERVAL), &[0x25]);
        std::fs::write(&path, "Left unknown").unwrap();
        assert!(live.poll(start + 4 * POLL_INTERVAL).is_empty());
        std::fs::write(&path, "k").unwrap();
        assert_eq!(live.poll(start + 5 * POLL_INTERVAL), &[b'K']);
        std::fs::remove_file(path).unwrap();
        assert!(live.poll(start + 6 * POLL_INTERVAL).is_empty());
    }
}
