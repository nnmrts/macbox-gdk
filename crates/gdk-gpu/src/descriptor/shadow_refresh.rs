// Ported from WinMac (github.com/sahib453/WinMac, GPL-3.0-or-later), crates/winmac-gpu/src/descriptor/metal.rs at commit 3dda229.
// Copyright (C) 2026 WinMac contributors
//! mac: the rules of `MACBOX_METAL_SHADOW_REFRESH` (off by default; `spans`
//! in `tools/macos/run.sh`), apart from the Metal calls so they run as native
//! tests: which form the switch names, how the shadows of typed views are cut
//! into runs read with one call, and how a shadow's bytes are put in. The
//! refresh itself is `crate::descriptor::metal::refresh_shadow_typed`.

/// What `MACBOX_METAL_SHADOW_REFRESH` asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// Unset, `0` or anything else: a shadow keeps the bytes it was made with.
    Off,
    /// `1`: each shadow read again with a call of its own.
    All,
    /// `spans`: one read for each run of shadows lying close together.
    Spans,
}

/// The form a value of `MACBOX_METAL_SHADOW_REFRESH` names.
pub(crate) fn mode(value: Option<&str>) -> Mode {
    match value {
        Some("1") => Mode::All,
        Some("spans") => Mode::Spans,
        _ => Mode::Off,
    }
}

/// mac: shadows lying closer than this to the run before them are read with
/// it (`spans`).
pub(crate) const SPAN_GAP: u64 = 4096;
/// A run is not made longer than this (bytes), unless one shadow alone is.
pub(crate) const SPAN_MAX: u64 = 1 << 20;

/// A run read with one call: its title address, its bytes and the shadows in
/// it (indices into the sorted items).
pub(crate) type Span = (u64, usize, std::ops::Range<usize>);

/// Sorts `items` (title address, bytes, ...) by address and cuts them into
/// runs read with one call. A shadow joins the run before it when it starts
/// within [`SPAN_GAP`] of that run's end and the run stays within
/// [`SPAN_MAX`]; shadows may overlap.
pub(crate) fn plan_spans<T>(items: &mut [(u64, usize, usize, T)]) -> Vec<Span> {
    items.sort_unstable_by_key(|i| i.0);
    let mut spans: Vec<Span> = Vec::new();
    for (k, item) in items.iter().enumerate() {
        let end = item.0 + item.1 as u64;
        if let Some(last) = spans.last_mut() {
            let last_end = last.0 + last.1 as u64;
            if item.0 <= last_end.saturating_add(SPAN_GAP) && end.max(last_end) - last.0 <= SPAN_MAX {
                last.1 = (end.max(last_end) - last.0) as usize;
                last.2.end = k + 1;
                continue;
            }
        }
        spans.push((item.0, item.1, k..k + 1));
    }
    spans
}

/// Puts the title's bytes `src` into a shadow's `dst` (widened from 12 to 16
/// bytes an element, the fourth word `w`, when `widen` is `Some(w)`) where
/// they differ from what it holds: whether they did.
pub(crate) fn copy_if_changed(src: &[u8], dst: &mut [u8], widen: Option<u32>) -> bool {
    match widen {
        None => {
            let dst = &mut dst[..src.len()];
            if dst == src {
                return false;
            }
            dst.copy_from_slice(src);
            true
        }
        Some(w) => {
            let mut changed = false;
            for (s, d) in src.as_chunks::<12>().0.iter().zip(dst.as_chunks_mut::<16>().0) {
                if d[..12] != *s || d[12..] != w.to_le_bytes() {
                    d[..12].copy_from_slice(s);
                    d[12..].copy_from_slice(&w.to_le_bytes());
                    changed = true;
                }
            }
            changed
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Off unless the switch says `1` or `spans`.
    #[test]
    fn the_switch_names_its_form() {
        assert_eq!(mode(None), Mode::Off);
        assert_eq!(mode(Some("0")), Mode::Off);
        assert_eq!(mode(Some("")), Mode::Off);
        assert_eq!(mode(Some("SPANS")), Mode::Off);
        assert_eq!(mode(Some("1")), Mode::All);
        assert_eq!(mode(Some("spans")), Mode::Spans);
    }

    /// A shadow's bytes go in only when they differ, widened RGB32 elements
    /// get their fourth word, and a change is reported.
    #[test]
    fn a_shadow_takes_only_changed_bytes() {
        let src: Vec<u8> = (0..24u8).collect();
        let mut dst = vec![0u8; 24];
        assert!(copy_if_changed(&src, &mut dst, None));
        assert_eq!(dst, src);
        assert!(!copy_if_changed(&src, &mut dst, None), "the same bytes again are no change");

        let mut wide = vec![0u8; 32];
        assert!(copy_if_changed(&src, &mut wide, Some(1)));
        assert_eq!(&wide[..12], &src[..12]);
        assert_eq!(&wide[12..16], &1u32.to_le_bytes());
        assert_eq!(&wide[16..28], &src[12..24]);
        assert_eq!(&wide[28..32], &1u32.to_le_bytes());
        assert!(!copy_if_changed(&src, &mut wide, Some(1)));
        let mut later = src.clone();
        later[13] = 99;
        assert!(copy_if_changed(&later, &mut wide, Some(1)));
        assert_eq!(wide[17], 99);
    }

    /// Shadows are sorted by address; close ones (overlapping, touching or
    /// within `SPAN_GAP`) share a run, far ones and those past `SPAN_MAX`
    /// start their own.
    #[test]
    fn close_shadows_share_a_run() {
        let base = 0x1_0000_0000u64;
        let mut items = vec![
            (base + 10_000, 100, 3, ()),
            (base, 64, 1, ()),
            (base + 32, 64, 2, ()),
            (base + 96 + SPAN_GAP, 16, 4, ()),
            (base + (8 << 20), 1300, 5, ()),
            (base + (8 << 20) + 1300, SPAN_MAX as usize, 6, ()),
        ];
        let spans = plan_spans(&mut items);
        assert_eq!(items.iter().map(|i| i.2).collect::<Vec<_>>(), vec![1, 2, 4, 3, 5, 6], "sorted by address");
        assert_eq!(spans[0], (base, 96 + SPAN_GAP as usize + 16, 0..3), "overlapping and within the gap");
        assert_eq!(spans[1], (base + 10_000, 100, 3..4), "past the gap");
        assert_eq!(spans[2], (base + (8 << 20), 1300, 4..5));
        assert_eq!(spans[3], (base + (8 << 20) + 1300, SPAN_MAX as usize, 5..6), "the run would pass SPAN_MAX");
        for (start, len, range) in &spans {
            for i in &items[range.clone()] {
                assert!(i.0 >= *start && i.0 + i.1 as u64 <= start + *len as u64, "each shadow lies in its run");
            }
        }
    }

    /// No shadows, no runs; one shadow, one run of its own size.
    #[test]
    fn no_shadows_no_runs() {
        let mut none: Vec<(u64, usize, usize, ())> = Vec::new();
        assert!(plan_spans(&mut none).is_empty());
        let mut one = vec![(0x2000u64, 48, 0, ())];
        assert_eq!(plan_spans(&mut one), vec![(0x2000, 48, 0..1)]);
    }
}
