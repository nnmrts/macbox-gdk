//! Presented frames written to PNG files, to see what reaches the screen:
//! with `MACBOX_CAPTURE=<folder>`, every frame whose number is a power of
//! two (the frames the log reports) is saved as `frame-<n>.png`, at half
//! size. Only in builds with diagnostics.

use std::path::PathBuf;

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

/// The folder frames go to, if capturing.
pub(crate) fn folder() -> Option<&'static PathBuf> {
    static FOLDER: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    FOLDER
        .get_or_init(|| std::env::var_os("MACBOX_CAPTURE").map(PathBuf::from))
        .as_ref()
}

/// Frames listed in `MACBOX_CAPTURE_FRAMES` (comma-separated): saved
/// too, and their draws traced at debug level. `MACBOX_CAPTURE_WORLD`
/// lists frames counted from the first one that ran 500 draws (the world's
/// first, whose number depends on how fast the title loaded).
pub(crate) fn listed(n: u64) -> bool {
    static LIST: std::sync::OnceLock<Vec<u64>> = std::sync::OnceLock::new();
    LIST.get_or_init(|| numbers("MACBOX_CAPTURE_FRAMES")).contains(&n)
        || WORLD
            .get()
            .is_some_and(|&w| world_offsets().iter().any(|&k| w + k == n))
}

fn numbers(var: &str) -> Vec<u64> {
    let list = std::env::var(var).unwrap_or_default();
    list.split(',')
        .filter_map(|f| f.trim().parse().ok())
        .collect()
}

fn world_offsets() -> &'static [u64] {
    static OFFSETS: std::sync::OnceLock<Vec<u64>> = std::sync::OnceLock::new();
    OFFSETS.get_or_init(|| numbers("MACBOX_CAPTURE_WORLD"))
}

/// The first frame that ran 500 draws on the host.
static WORLD: std::sync::OnceLock<u64> = std::sync::OnceLock::new();

/// Frame `n` was presented: notes the world's first frame.
pub(crate) fn presented(n: u64) {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    static LAST: AtomicU64 = AtomicU64::new(0);
    let drawn = crate::draw::drawn();
    let draws = drawn - LAST.swap(drawn, Relaxed).min(drawn);
    if draws >= 500 && WORLD.get().is_none() && !world_offsets().is_empty() {
        let _ = WORLD.set(n);
        tracing::info!(frame = n, draws, "the world's first frame (MACBOX_CAPTURE_WORLD counts from it)");
    }
}

/// Whether frame `n` is saved.
pub(crate) fn wanted(n: u64) -> bool {
    folder().is_some() && (n.is_power_of_two() || listed(n))
}

/// Frames left in a clip: write a frame count (60 when empty) to
/// `<folder>/clip` and that many presents in a row are saved, so motion,
/// flicker and thresholds can be seen frame by frame.
static CLIP_LEFT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Whether Metal present `n` is saved as part of a clip (starting one if
/// asked for).
pub(crate) fn clip(n: u64) -> bool {
    use std::sync::atomic::Ordering::Relaxed;
    let left = CLIP_LEFT.load(Relaxed);
    if left > 0 {
        CLIP_LEFT.store(left - 1, Relaxed);
        return true;
    }
    if !n.is_multiple_of(8) {
        return false;
    }
    let Some(request) = folder().map(|folder| folder.join("clip")) else { return false };
    if !request.is_file() || gdk_core::ensure_outside_repo(&request).is_err() {
        return false;
    }
    let frames = std::fs::read_to_string(&request).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(60u64).max(1);
    if std::fs::remove_file(&request).is_err() {
        return false;
    }
    tracing::info!(frame = n, frames, "clip started");
    CLIP_LEFT.store(frames - 1, Relaxed);
    true
}

/// Consumes an external request for the next sampled Metal present.
pub(crate) fn requested(n: u64) -> bool {
    n.is_multiple_of(8) && folder().is_some_and(|folder| {
        let request = folder.join("go");
        request.is_file()
            && gdk_core::ensure_outside_repo(&request).is_ok()
            && std::fs::remove_file(request).is_ok()
    })
}

/// A census of the pipelines some frames bind: write a frame count (8 when
/// empty) to `<folder>/census` and the binds of that many following frames
/// are counted by their shaders, then logged (one line per pipeline, most
/// bound first). To compare what two views draw: the title records a
/// frame's lists across presents, so one frame alone catches part of two.
static CENSUS: std::sync::Mutex<Option<(u64, std::collections::HashMap<String, u32>)>> = std::sync::Mutex::new(None);
static CENSUS_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Pipelines (shader hashes, or `all`) whose tables the running census logs.
static CENSUS_WANT: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Counts a bind of the pipeline whose shaders are `shaders`, while a
/// census runs.
pub(crate) fn census_bind(shaders: impl FnOnce() -> String) {
    if !CENSUS_ON.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    if let Some((_, counts)) = CENSUS.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        *counts.entry(shaders()).or_default() += 1;
    }
}

/// While a census runs: logs one line `what` makes (an indirect call).
pub(crate) fn census_line(what: impl FnOnce() -> String) {
    if CENSUS_ON.load(std::sync::atomic::Ordering::Relaxed) {
        tracing::info!(frame = crate::frame::current(), what = %what(), "census indirect");
    }
}

/// At the present of frame `n`: counts down a running census and logs it
/// at its end, or starts one if asked for.
pub(crate) fn census_present(n: u64) {
    let mut census = CENSUS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((left, _)) = census.as_mut() {
        *left -= 1;
        if *left > 0 {
            return;
        }
        let Some((_, counts)) = census.take() else { return };
        CENSUS_ON.store(false, std::sync::atomic::Ordering::Relaxed);
        let mut counts: Vec<_> = counts.into_iter().collect();
        counts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        tracing::info!(frame = n, pipelines = counts.len(), "census: pipelines bound these frames");
        for (shaders, binds) in counts {
            tracing::info!(frame = n, binds, %shaders, "census");
        }
        return;
    }
    if !n.is_multiple_of(8) {
        return;
    }
    let Some(request) = folder().map(|folder| folder.join("census")) else { return };
    if !request.is_file() || gdk_core::ensure_outside_repo(&request).is_err() {
        return;
    }
    // `<frames> [all | hash,hash...]`: the second word also logs the
    // tables of those pipelines' draws and dispatches (see `census_draw`).
    let text = std::fs::read_to_string(&request).unwrap_or_default();
    let mut words = text.split_whitespace();
    let frames = words.next().and_then(|s| s.parse().ok()).unwrap_or(8u64).max(1);
    *CENSUS_WANT.lock().unwrap_or_else(|e| e.into_inner()) =
        words.next().map(|w| w.split(',').map(str::to_owned).collect()).unwrap_or_default();
    if std::fs::remove_file(&request).is_ok() {
        *census = Some((frames, std::collections::HashMap::new()));
        CENSUS_ON.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Saves 8-bit RGBA or BGRA rows (`pitch` bytes apart) as frame `n`.
pub(crate) fn save(n: u64, width: u32, height: u32, pitch: usize, bgra: bool, rows: &[u8]) {
    save_as(&format!("frame-{n}"), width, height, pitch, bgra, rows);
}

/// Saves 8-bit RGBA or BGRA rows as `<name>.png`, at half size.
fn save_as(name: &str, width: u32, height: u32, pitch: usize, bgra: bool, rows: &[u8]) {
    let Some(folder) = folder() else { return };
    let path = folder.join(format!("{name}.png"));
    if let Err(error) = gdk_core::ensure_outside_repo(&path) {
        tracing::warn!(%error, "frame capture refused");
        return;
    }
    let (w, h) = ((width / 2).max(1), (height / 2).max(1));
    // Filter byte 0 per row, then RGB of every other pixel of every other row.
    let mut raw = Vec::with_capacity((w as usize * 3 + 1) * h as usize);
    for y in 0..h as usize {
        raw.push(0);
        let row = &rows[(2 * y).min(height as usize - 1) * pitch..];
        for x in 0..w as usize {
            let p = &row[(2 * x).min(width as usize - 1) * 4..][..3];
            if bgra {
                raw.extend([p[2], p[1], p[0]]);
            } else {
                raw.extend_from_slice(p);
            }
        }
    }
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut header = Vec::new();
    header.extend(w.to_be_bytes());
    header.extend(h.to_be_bytes());
    header.extend([8, 2, 0, 0, 0]); // 8-bit RGB
    chunk(&mut png, b"IHDR", &header);
    chunk(
        &mut png,
        b"IDAT",
        &miniz_oxide::deflate::compress_to_vec_zlib(&raw, 3),
    );
    chunk(&mut png, b"IEND", &[]);
    match std::fs::create_dir_all(folder).and_then(|()| std::fs::write(&path, png)) {
        Ok(()) => tracing::info!(path = %path.display(), "frame saved"),
        Err(e) => tracing::warn!(error = %e, path = %path.display(), "frame not saved"),
    }
}

fn chunk(png: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    png.extend((data.len() as u32).to_be_bytes());
    let start = png.len();
    png.extend(kind);
    png.extend(data);
    let crc = crc32(&png[start..]);
    png.extend(crc.to_be_bytes());
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

/// Records a copy of `texture` (in the copy-source state) into a
/// readback buffer.
pub(crate) fn read_back(
    device: &ID3D12Device,
    list: &ID3D12GraphicsCommandList,
    texture: &ID3D12Resource,
) -> Option<(ID3D12Resource, D3D12_PLACED_SUBRESOURCE_FOOTPRINT)> {
    let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    let mut total = 0;
    // SAFETY: a live texture; outputs for one subresource.
    unsafe {
        let desc = texture.GetDesc();
        device.GetCopyableFootprints(
            &desc,
            0,
            1,
            0,
            Some(&mut footprint),
            None,
            None,
            Some(&mut total),
        );
    }
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_READBACK,
        ..Default::default()
    };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: total,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut buffer: Option<ID3D12Resource> = None;
    // SAFETY: plain creation; an open list; locations naming live resources.
    unsafe {
        device
            .CreateCommittedResource(
                &heap,
                D3D12_HEAP_FLAG_NONE,
                &desc,
                D3D12_RESOURCE_STATE_COPY_DEST,
                None,
                &mut buffer,
            )
            .ok()?;
        let buffer = buffer?;
        let to = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&buffer),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: footprint,
            },
        };
        let from = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(texture),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: 0,
            },
        };
        list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
        Some((buffer, footprint))
    }
}

/// Saves a frame read back by [`read_back`] (8-bit color only).
pub(crate) fn save_read_back(
    frame: u64,
    buffer: &ID3D12Resource,
    footprint: &D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
) {
    let f = footprint.Footprint;
    let bgra = match f.Format {
        DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB => false,
        DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB => true,
        other => {
            tracing::warn!(format = other.0, "frame not saved: not 8-bit color");
            return;
        }
    };
    let mut data = std::ptr::null_mut();
    // SAFETY: the copy finished (every submission is waited for); the
    // mapping spans the footprint's rows.
    unsafe {
        if buffer.Map(0, None, Some(&mut data)).is_err() {
            return;
        }
        let len = f.RowPitch as usize * f.Height as usize;
        let rows = std::slice::from_raw_parts(data.cast::<u8>(), len);
        save(frame, f.Width, f.Height, f.RowPitch as usize, bgra, rows);
        buffer.Unmap(0, None);
    }
}

/// With `MACBOX_DUMP_TARGETS` set: title textures the frames listed in
/// `MACBOX_CAPTURE_FRAMES` render to or write, in first-use order, saved
/// at that frame's present as `frame-<n>-<i>-<resource>-<w>x<h>-f<format>.png`
/// (what each holds at the end of the frame; formats normalized to show
/// structure: floats scaled by their largest value, depth by its range).
/// The host copies are held: the title may release a target before the
/// frame is presented.
/// Each with the first pipeline that wrote it as an unordered-access view
/// (`-by-<pipeline>` in the name; `-black` when its colour is all zeros).
/// `MACBOX_DUMP_WRITERS` (shader hashes) adds, in any frame, the textures
/// a pipeline with one of them writes, the first frame it runs.
#[allow(clippy::type_complexity)]
static TARGETS: std::sync::Mutex<
    Vec<(usize, std::sync::Arc<crate::resource::HostTexture>, String)>,
> = std::sync::Mutex::new(Vec::new());

thread_local! {
    /// The pipeline whose draw or dispatch this thread is binding.
    static WRITER: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// Names the pipeline whose views this thread binds next (empty: none).
pub(crate) fn binding(pipeline: &str) {
    if dump_on() {
        WRITER.with(|w| pipeline.clone_into(&mut w.borrow_mut()));
    }
}

pub(crate) fn dump_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| folder().is_some() && crate::switch::on("MACBOX_DUMP_TARGETS"))
}

/// `MACBOX_DUMP_WRITERS`' hashes not dumped yet.
static WRITERS: std::sync::Mutex<Option<Vec<String>>> = std::sync::Mutex::new(None);

/// Buffers such a pipeline writes: title memory, its bytes when first
/// bound in the frame, the pipeline. Logged at the present: dwords changed
/// and dwords not zero.
#[allow(clippy::type_complexity)]
static BUFFERS: std::sync::Mutex<Vec<(usize, Vec<u8>, String)>> = std::sync::Mutex::new(Vec::new());

/// `MACBOX_PRESENT_TARGET=<width>x<height>:<format>[:<n>]`: present the
/// `n`-th (first-use order, default 0) texture of that size and DXGI format
/// the frame renders to or writes, in place of what the title presents, to
/// see a pass the final image does not show (e.g. the G-buffer while lighting
/// is still black). Frames without such a texture present as usual. The size
/// and format are the host texture's, as the target dumps' file names and
/// the "presenting a title texture" line give them.
fn present_spec() -> Option<(u64, u32, i32, usize)> {
    static SPEC: std::sync::OnceLock<Option<(u64, u32, i32, usize)>> = std::sync::OnceLock::new();
    *SPEC.get_or_init(|| {
        let v = std::env::var("MACBOX_PRESENT_TARGET").ok()?;
        let spec = parse_present_spec(&v);
        match spec {
            Some(spec) => tracing::info!(
                ?spec,
                "presenting a render target in place of the title's image"
            ),
            None => tracing::warn!(
                value = v.as_str(),
                "MACBOX_PRESENT_TARGET is not <width>x<height>:<format>[:<n>]: ignored"
            ),
        }
        spec
    })
}

fn parse_present_spec(v: &str) -> Option<(u64, u32, i32, usize)> {
    let mut parts = v.split(':');
    let (w, h) = parts.next()?.split_once('x')?;
    let format = parts.next()?.trim().parse().ok()?;
    let n = parts.next().map_or(Some(0), |n| n.trim().parse().ok())?;
    Some((w.trim().parse().ok()?, h.trim().parse().ok()?, format, n))
}

/// The frame being built and the textures it used that match
/// [`present_spec`], in first-use order.
#[allow(clippy::type_complexity)]
static PRESENTED: std::sync::Mutex<(
    u64,
    Vec<(usize, std::sync::Arc<crate::resource::HostTexture>)>,
)> = std::sync::Mutex::new((0, Vec::new()));

fn note_present(resource: crate::object::This) {
    let Some((w, h, format, _)) = present_spec() else {
        return;
    };
    let Some(copy) = crate::resource::host_copy(resource) else {
        return;
    };
    // SAFETY: a live resource.
    let d = unsafe { copy.texture.GetDesc() };
    if (d.Width, d.Height, d.Format.0) != (w, h, format)
        || d.SampleDesc.Count > 1
        || d.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
    {
        return;
    }
    // The window is a copy into the swap chain: only formats it takes.
    if crate::host::swap_format(d.Format).is_none() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            tracing::warn!(
                format,
                "MACBOX_PRESENT_TARGET names a format the window cannot show (it shows 9 to 14, \
                 23 to 25, 27 to 32, 87, 90 and 91): the title's image is shown; dump the target \
                 instead (MACBOX_DUMP_TARGETS)"
            );
        });
        return;
    }
    let frame = crate::queue::presented() + 1;
    let mut p = PRESENTED.lock().unwrap_or_else(|e| e.into_inner());
    if p.0 != frame {
        *p = (frame, Vec::new());
    }
    if !p.1.iter().any(|&(r, _)| r == resource as usize) {
        p.1.push((resource as usize, copy));
    }
}

/// At the present of `frame`: the texture to show in place of the title's,
/// if [`present_spec`] names one the frame used.
pub(crate) fn present_override(frame: u64) -> Option<std::sync::Arc<crate::resource::HostTexture>> {
    let (.., n) = present_spec()?;
    let mut p = PRESENTED.lock().unwrap_or_else(|e| e.into_inner());
    if p.0 != frame {
        return None;
    }
    let (_, list) = std::mem::take(&mut *p);
    list.into_iter().nth(n).map(|(_, t)| t)
}

/// Notes a title texture the frame being built renders to or writes (by a
/// command of `list`, whose submission dumps it again when the frame is
/// listed).
pub(crate) fn note_target(list: &crate::host::HostList, resource: crate::object::This) {
    if !resource.is_null() {
        note_present(resource);
    }
    if resource.is_null() || !dump_on() {
        return;
    }
    let by = WRITER.with(|w| w.borrow().clone());
    // Lists are recorded ahead of the frame that submits them.
    list.note_target(resource as usize, &by);
    if !listed(crate::queue::presented() + 1) {
        let mut writers = WRITERS.lock().unwrap_or_else(|e| e.into_inner());
        let writers = writers.get_or_insert_with(|| {
            let list = std::env::var("MACBOX_DUMP_WRITERS").unwrap_or_default();
            list.split(',').map(|h| h.trim().to_owned()).filter(|h| !h.is_empty()).collect()
        });
        if by.is_empty() || !writers.iter().any(|h| by.contains(h.as_str())) {
            return;
        }
        if let Some((at, len)) = crate::resource::buffer_bytes(resource) {
            let mut buffers = BUFFERS.lock().unwrap_or_else(|e| e.into_inner());
            if !buffers.iter().any(|b| b.0 == at as usize) {
                let mut before = vec![0u8; (len as usize).min(64 << 20) & !3];
                if crate::host::read_into(at, &mut before) {
                    buffers.push((at as usize, before, by));
                }
            }
            return;
        }
    }
    let mut targets = TARGETS.lock().unwrap_or_else(|e| e.into_inner());
    if !targets.iter().any(|(r, _, _)| *r == resource as usize)
        && let Some(copy) = crate::resource::host_copy(resource)
    {
        targets.push((resource as usize, copy, by));
    }
}

/// Whether textures wait to be dumped at this present.
pub(crate) fn has_targets() -> bool {
    !TARGETS.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
        || !BUFFERS.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
}

/// At the present of frame `frame`: saves the noted targets.
pub(crate) fn dump_targets(frame: u64) {
    use std::sync::atomic::Ordering::Relaxed;
    let targets = std::mem::take(&mut *TARGETS.lock().unwrap_or_else(|e| e.into_inner()));
    let buffers = std::mem::take(&mut *BUFFERS.lock().unwrap_or_else(|e| e.into_inner()));
    // Writers dumped once.
    if let Some(writers) = WRITERS.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        writers.retain(|h| {
            !targets.iter().any(|t| t.2.contains(h.as_str()))
                && !buffers.iter().any(|b| b.2.contains(h.as_str()))
        });
    }
    for (at, before, by) in &buffers {
        let mut after = vec![0u8; before.len()];
        if !crate::host::read_into(*at as *const u8, &mut after) {
            continue;
        }
        let dwords = |b: &[u8]| -> Vec<u32> {
            b.chunks(4).map(|c| u32::from_le_bytes(c.try_into().unwrap_or_default())).collect()
        };
        let (old, new) = (dwords(before), dwords(&after));
        let changed = old.iter().zip(&new).filter(|(a, b)| a != b).count();
        let set = new.iter().filter(|&&x| x != 0).count();
        tracing::info!(
            frame,
            buffer = format_args!("{at:#x}"),
            dwords = new.len(),
            changed,
            set,
            by = by.as_str(),
            "a buffer the named pipeline writes, at the present"
        );
    }
    let Some(host) = crate::host::host() else { return };
    for (i, (resource, copy, by)) in targets.iter().enumerate() {
        let texture = &copy.texture;
        // SAFETY: a live resource.
        let d = unsafe { texture.GetDesc() };
        if d.SampleDesc.Count > 1 || d.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER {
            continue;
        }
        // Every submission has run; the dump's list moves it there and back.
        let state = copy.state.load(Relaxed);
        let target = (i, *resource as crate::object::This, by.as_str());
        dump_one(host, texture, state, &format!("frame-{frame}"), target, &d);
    }
}

/// After submission `sub` of a listed frame has run: the textures its lists
/// rendered to or wrote, as `frame-<n>-s<sub>-<i>-...` (what each holds
/// then, to follow a frame pass by pass).
pub(crate) fn dump_submission(sub: u64, targets: &[(usize, String)]) {
    use std::sync::atomic::Ordering::Relaxed;
    let Some(host) = crate::host::host() else { return };
    let frame = crate::queue::presented() + 1;
    peek(&format!("frame-{frame}-s{sub:04}"));
    for (i, (resource, by)) in targets.iter().enumerate() {
        let Some(copy) = crate::resource::host_copy(*resource as crate::object::This) else {
            continue;
        };
        let texture = &copy.texture;
        // SAFETY: a live resource.
        let d = unsafe { texture.GetDesc() };
        if d.SampleDesc.Count > 1 || d.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER {
            continue;
        }
        let state = copy.state.load(Relaxed);
        let target = (i, *resource as crate::object::This, by.as_str());
        dump_one(host, texture, state, &format!("frame-{frame}-s{sub:04}"), target, &d);
        // A depth texture's writable twin (`crate::twin`): what unordered
        // views wrote, which reaches the depth texture at its next use.
        for (p, plane) in copy.twin.get().and_then(Option::as_ref).iter().flat_map(|t| t.planes.iter().enumerate()) {
            // SAFETY: a live resource.
            let pd = unsafe { plane.texture.GetDesc() };
            let by = format!("{by}-twin{p}");
            let target = (i, *resource as crate::object::This, by.as_str());
            dump_one(host, &plane.texture, plane.state.load(Relaxed), &format!("frame-{frame}-s{sub:04}"), target, &pd);
        }
    }
}

/// `MACBOX_PEEK=<address>[:<bytes>],...` (hex addresses, 16 bytes by
/// default): those bytes of title memory, as dwords and floats, after each
/// submission of a listed frame.
fn peek(when: &str) {
    static LIST: std::sync::OnceLock<Vec<(u64, usize)>> = std::sync::OnceLock::new();
    let list = LIST.get_or_init(|| {
        std::env::var("MACBOX_PEEK")
            .unwrap_or_default()
            .split(',')
            .filter_map(|e| {
                let (a, n) = e.split_once(':').unwrap_or((e, "16"));
                let a = u64::from_str_radix(a.trim().trim_start_matches("0x"), 16).ok()?;
                Some((a, n.trim().parse().ok()?))
            })
            .collect()
    });
    for &(at, len) in list {
        let mut bytes = vec![0u8; len.min(256)];
        if !crate::host::read_into(at as *const u8, &mut bytes) {
            continue;
        }
        let words: Vec<String> = bytes
            .chunks(4)
            .map(|c| {
                let w = u32::from_le_bytes(c.try_into().unwrap_or_default());
                format!("{w:#x}={}", f32::from_bits(w))
            })
            .collect();
        tracing::info!("peek {when} {at:#x}: {}", words.join(" "));
    }
}

/// In a listed frame: copies an indirect execution's records (`args`: the
/// list's argument buffer and offset, in the indirect-argument state) and
/// its count (a title buffer's copy) to readback memory,
/// logged once the list has run: how many records ask for work, and the
/// first ones.
pub(crate) fn read_indirect(
    list: &crate::host::HostList,
    args: (&ID3D12Resource, u64),
    count: Option<(&ID3D12Resource, u64)>,
    (kind, stride, max): (u32, u32, u32),
    name: String,
    always: bool,
) {
    struct Readback(ID3D12Resource);
    // SAFETY: D3D12 objects are free-threaded.
    unsafe impl Send for Readback {}
    // SAFETY: as above.
    unsafe impl Sync for Readback {}
    let Some(host) = crate::host::host() else { return };
    let len = u64::from(stride) * u64::from(max.max(1));
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: len + 4,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
    let mut buffer: Option<ID3D12Resource> = None;
    let l = &list.list;
    use crate::host::transition;
    let (arg_state, copy) = (D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT, D3D12_RESOURCE_STATE_COPY_SOURCE);
    // SAFETY: plain creation; an open list and live buffers in the states
    // named, put back after the copies.
    unsafe {
        if host
            .device
            .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut buffer)
            .is_err()
        {
            return;
        }
        let Some(buffer) = buffer else { return };
        l.ResourceBarrier(&[transition(args.0, arg_state, copy)]);
        l.CopyBufferRegion(&buffer, 0, args.0, args.1, len);
        if let Some((c, at)) = count {
            // A title buffer's copy: never transitioned, the read promotes it.
            l.CopyBufferRegion(&buffer, len, c, at, 4);
        }
        l.ResourceBarrier(&[transition(args.0, copy, arg_state)]);
        list.keep(&buffer);
        let buffer = Readback(buffer);
        let counted = count.is_some();
        list.defer_after(move || {
            // Recorded ahead: logged if the frame running it is listed.
            let frame = crate::queue::presented() + 1;
            if !always && !listed(frame) {
                return;
            }
            let mut data = std::ptr::null_mut();
            if buffer.0.Map(0, None, Some(&mut data)).is_err() {
                return;
            }
            let words = std::slice::from_raw_parts(data.cast::<u32>(), (len as usize + 4) / 4);
            let n = counted.then(|| words[len as usize / 4]);
            let records = n.unwrap_or(max).min(max) as usize;
            let step = stride as usize / 4;
            let first = |r: usize| &words[r * step..r * step + step.min(4)];
            // Draws: vertices (or indices) × instances; dispatches: groups.
            let work = |r: usize| -> u64 {
                let w = first(r);
                match kind {
                    0 | 1 => u64::from(w[0]) * u64::from(w.get(1).copied().unwrap_or(1)),
                    _ => w.iter().take(3).map(|&x| u64::from(x)).product(),
                }
            };
            let busy = (0..records).filter(|&r| work(r) > 0).count();
            let total: u64 = (0..records).map(work).sum();
            let shown: Vec<&[u32]> = (0..records.min(4)).map(first).collect();
            tracing::info!(
                target: "gdk_gpu::trace",
                "indirect kind {kind} max {max} count {n:?}: {busy} of {records} records with work, {total} in all; first {shown:?} {name} frame {frame}"
            );
            buffer.0.Unmap(0, None);
        });
    }
}

fn dump_one(
    host: &crate::host::Host,
    texture: &ID3D12Resource,
    state: u32,
    prefix: &str,
    (i, resource, by): (usize, crate::object::This, &str),
    d: &D3D12_RESOURCE_DESC,
) {
    let Ok(list) = host.new_list() else { return };
    let state = D3D12_RESOURCE_STATES(crate::host::legal_state(texture, state) as i32);
    let copy = D3D12_RESOURCE_STATE_COPY_SOURCE;
    // SAFETY: an open list of ours and a live texture.
    let read = unsafe {
        if state != copy {
            list.list
                .ResourceBarrier(&[crate::host::transition(texture, state, copy)]);
        }
        let read = read_back(&host.device, &list.list, texture);
        if state != copy {
            list.list
                .ResourceBarrier(&[crate::host::transition(texture, copy, state)]);
        }
        read
    };
    list.close();
    host.execute(&[&list]);
    let Some((buffer, footprint)) = read else {
        return;
    };
    let f = footprint.Footprint;
    let mut data = std::ptr::null_mut();
    // SAFETY: the copy finished; the mapping spans the footprint's rows.
    unsafe {
        if buffer.Map(0, None, Some(&mut data)).is_err() {
            return;
        }
        let pitch = f.RowPitch as usize;
        let rows = std::slice::from_raw_parts(data.cast::<u8>(), pitch * f.Height as usize);
        // Tiny targets (exposure, averages): their values as they are.
        if f.Width * f.Height <= 16 {
            let texel = crate::resource::element(f.Format.0 as u32).map_or(4, |(b, _)| b as usize);
            let words: Vec<String> = (0..f.Height as usize)
                .flat_map(|y| rows[y * pitch..][..f.Width as usize * texel].chunks(4))
                .map(|c| {
                    let w = u32::from_le_bytes(c.try_into().unwrap_or_default());
                    format!("{w:#x}={}", f32::from_bits(w))
                })
                .collect();
            tracing::info!(?resource, format = f.Format.0, "tiny target {prefix}-{i:02}: {}", words.join(" "));
        }
        // A 24-bit depth plane copies out as 32-bit words (`R32_TYPELESS`):
        // decode it as depth, not as floats (all denormals, shown black).
        let format = if matches!(d.Format.0, 44..=47) { d.Format.0 } else { f.Format.0 };
        // A texture a traced pipeline reads (`MACBOX_TRACE_READS`): its
        // values are logged (the "target values" line before this one),
        // nothing is saved: it may be one of the title's own textures.
        if by.starts_with("read ") {
            let rgba = to_rgba(format as u32, f.Width as usize, f.Height as usize, pitch, rows);
            let colour = match &rgba {
                Some(rgba) if rgba.chunks(4).all(|p| p[..3] == [0, 0, 0]) => "all zero",
                Some(_) => "not all zero",
                None => "format not decoded",
            };
            tracing::info!(
                "read texture {prefix}-{i:02} {resource:?} {}x{}x{} f{} levels {} ({by}): {colour}",
                d.Width,
                d.Height,
                d.DepthOrArraySize,
                d.Format.0,
                d.MipLevels
            );
            buffer.Unmap(0, None);
            return;
        }
        if let Some(rgba) = to_rgba(format as u32, f.Width as usize, f.Height as usize, pitch, rows) {
            let mut name = format!(
                "{prefix}-{i:02}-{resource:?}-{}x{}-f{}",
                d.Width, d.Height, d.Format.0
            );
            // The pipeline's hashes (its name is "[stage hash, ...]").
            let by: String = by.chars().filter(char::is_ascii_alphanumeric).collect();
            if !by.is_empty() {
                name.push_str("-by-");
                name.push_str(&by);
            }
            // Whether anything but zeros is there (a dump is normalized).
            if rgba.chunks(4).all(|p| p[..3] == [0, 0, 0]) {
                name.push_str("-black");
            }
            save_as(&name, f.Width, f.Height, f.Width as usize * 4, false, &rgba);
        } else {
            tracing::info!(format = f.Format.0, ?resource, "target not dumped: format");
        }
        buffer.Unmap(0, None);
    }
}

fn half(h: u16) -> f32 {
    let (sign, exp, man) = (
        (h >> 15) as u32,
        ((h >> 10) & 0x1f) as i32,
        (h & 0x3ff) as f32,
    );
    let v = match exp {
        0 => man * 2f32.powi(-24),
        31 if man != 0.0 => f32::NAN,
        31 => f32::INFINITY,
        e => (1.0 + man / 1024.0) * 2f32.powi(e - 15),
    };
    if sign == 1 { -v } else { v }
}

/// A float packed in `bits` with a 5-bit exponent and `man` mantissa bits
/// (the 11- and 10-bit floats of R11G11B10).
fn small_float(bits: u32, man: u32) -> f32 {
    let (exp, m) = ((bits >> man) & 0x1f, (bits & ((1 << man) - 1)) as f32);
    match exp {
        0 => m / (1 << man) as f32 * 2f32.powi(-14),
        31 if m != 0.0 => f32::NAN,
        31 => f32::INFINITY,
        e => (1.0 + m / (1 << man) as f32) * 2f32.powi(e as i32 - 15),
    }
}

/// Rows of a host format as 8-bit RGBA: 8-bit color as is, everything else
/// as channel values scaled so the largest finite one is white (single
/// channels: lowest black, highest white, as grey). `None` for formats not
/// handled.
fn to_rgba(format: u32, w: usize, h: usize, pitch: usize, rows: &[u8]) -> Option<Vec<u8>> {
    let px = |x: usize, y: usize, n: usize| &rows[y * pitch + x * n..][..n];
    let u16_at = |b: &[u8], i: usize| u16::from_le_bytes([b[2 * i], b[2 * i + 1]]);
    let u32_at = |b: &[u8], i: usize| u32::from_le_bytes(b[4 * i..4 * i + 4].try_into().unwrap_or([0; 4]));
    if matches!(format, 42 | 43) {
        let words = (0..h)
            .flat_map(|y| (0..w).map(move |x| (x, y)))
            .map(|(x, y)| u32_at(px(x, y, 4), 0));
        return Some(r32_integer_to_rgba(format, words));
    }
    let mut out = Vec::with_capacity(w * h * 4);
    // Channel values as floats, then scaled.
    type Decode = Box<dyn Fn(&[u8]) -> [f32; 3]>;
    let (n, decode): (usize, Decode) = match format {
        27..=32 => {
            // The PNG drops alpha: its range and how many texels have each
            // channel zero are logged.
            let (mut low, mut high, mut zero) = ([255u8; 4], [0u8; 4], [0usize; 4]);
            for y in 0..h {
                for x in 0..w {
                    let p = px(x, y, 4);
                    for c in 0..4 {
                        (low[c], high[c]) = (low[c].min(p[c]), high[c].max(p[c]));
                        zero[c] += usize::from(p[c] == 0);
                    }
                    out.extend([p[0], p[1], p[2], 255]);
                }
            }
            tracing::info!(format, ?low, ?high, ?zero, texels = w * h, "target values (8-bit, RGBA)");
            return Some(out);
        }
        // B8G8R8A8 and B8G8R8X8 (89 is R10G10B10_XR_BIAS_A2, below).
        87 | 88 | 90..=93 => {
            for y in 0..h {
                for x in 0..w {
                    let p = px(x, y, 4);
                    out.extend([p[2], p[1], p[0], 255]);
                }
            }
            return Some(out);
        }
        23..=25 | 89 => (
            4,
            Box::new(move |b| {
                let v = u32_at(b, 0);
                [
                    (v & 0x3ff) as f32,
                    (v >> 10 & 0x3ff) as f32,
                    (v >> 20 & 0x3ff) as f32,
                ]
            }),
        ),
        26 => (
            4,
            Box::new(move |b| {
                let v = u32_at(b, 0);
                [
                    small_float(v & 0x7ff, 6),
                    small_float(v >> 11 & 0x7ff, 6),
                    small_float(v >> 22, 5),
                ]
            }),
        ),
        9..=10 => (
            8,
            Box::new(move |b| [half(u16_at(b, 0)), half(u16_at(b, 1)), half(u16_at(b, 2))]),
        ),
        11..=14 => (
            8,
            Box::new(move |b| [0, 1, 2].map(|i| f32::from(u16_at(b, i)))),
        ),
        33..=34 => (
            4,
            Box::new(move |b| [half(u16_at(b, 0)), half(u16_at(b, 1)), 0.0]),
        ),
        1..=2 => (
            16,
            Box::new(move |b| [0, 1, 2].map(|i| f32::from_bits(u32_at(b, i)))),
        ),
        15..=16 => (
            8,
            Box::new(move |b| {
                [
                    f32::from_bits(u32_at(b, 0)),
                    f32::from_bits(u32_at(b, 1)),
                    0.0,
                ]
            }),
        ),
        35..=38 => (
            4,
            Box::new(move |b| [f32::from(u16_at(b, 0)), f32::from(u16_at(b, 1)), 0.0]),
        ),
        48..=52 => (
            2,
            Box::new(move |b| [f32::from(b[0]), f32::from(b[1]), 0.0]),
        ),
        // Single channels (and depth planes): shown as grey.
        39..=41 => (4, Box::new(move |b| [f32::from_bits(u32_at(b, 0)); 3])),
        19..=22 => (8, Box::new(move |b| [f32::from_bits(u32_at(b, 0)); 3])),
        44..=47 => (4, Box::new(move |b| [(u32_at(b, 0) & 0xff_ffff) as f32; 3])),
        53..=54 => (2, Box::new(move |b| [half(u16_at(b, 0)); 3])),
        55..=59 => (2, Box::new(move |b| [f32::from(u16_at(b, 0)); 3])),
        60..=65 => (1, Box::new(move |b| [f32::from(b[0]); 3])),
        _ => return None,
    };
    let values: Vec<[f32; 3]> = (0..h)
        .flat_map(|y| (0..w).map(move |x| (x, y)))
        .map(|(x, y)| decode(px(x, y, n)))
        .collect();
    let grey = matches!(format, 19..=22 | 39..=41 | 44..=47 | 53..=65);
    let finite = values.iter().flatten().copied().filter(|v| v.is_finite());
    let (low, max) = if grey {
        finite.fold((f32::MAX, f32::MIN), |(l, h), v| (l.min(v), h.max(v)))
    } else {
        (0.0, finite.fold(0.0f32, f32::max))
    };
    // Colour scaled by the 99th percentile of the non-zero values, so a few
    // hot pixels do not hide the rest; how many are not zero, and the median.
    let mut set: Vec<f32> = values
        .iter()
        .flatten()
        .copied()
        .filter(|v| v.is_finite() && *v != 0.0)
        .map(f32::abs)
        .collect();
    let nonzero = set.len() as f64 / (values.len() * 3).max(1) as f64;
    let mut at = |q: f64| -> f32 {
        if set.is_empty() {
            return 0.0;
        }
        let k = ((set.len() - 1) as f64 * q).round() as usize;
        *set.select_nth_unstable_by(k, f32::total_cmp).1
    };
    let (p50, p99) = (at(0.5), at(0.99));
    let not_finite = values.iter().flatten().filter(|v| !v.is_finite()).count();
    let high = if grey || p99 == 0.0 { max } else { p99 };
    let range = (high - low).max(1e-20);
    tracing::info!(format, low, high = max, p50, p99, nonzero, not_finite, "target values");
    for v in values {
        let c = v.map(|c| (((c - low) / range).clamp(0.0, 1.0) * 255.0) as u8);
        out.extend([c[0], c[1], c[2], 255]);
    }
    Some(out)
}

fn r32_integer_to_rgba(format: u32, words: impl Iterator<Item = u32>) -> Vec<u8> {
    let signed = format == 43;
    let mut values: Vec<i64> = words
        .map(|word| if signed { i64::from(word as i32) } else { i64::from(word) })
        .collect();
    let first = values.first().copied().unwrap_or(0);
    let (low, high) = values.iter().copied().fold((first, first), |(low, high), value| {
        (low.min(value), high.max(value))
    });
    // The full 32-bit span scaled by 255 fits in i64, without float rounding.
    let range = (high - low).max(1);
    let flat_nonzero = high == low && low != 0;
    let mut out = Vec::with_capacity(values.len() * 4);
    for &value in &values {
        let grey = if flat_nonzero {
            255
        } else {
            ((value - low) * 255 / range) as u8
        };
        out.extend([grey, grey, grey, 255]);
    }

    let total = values.len();
    values.retain(|&value| value != 0);
    let nonzero = values.len() as f64 / total.max(1) as f64;
    for value in &mut values {
        *value = value.abs();
    }
    let mut at = |q: f64| -> i64 {
        if values.is_empty() {
            return 0;
        }
        let k = ((values.len() - 1) as f64 * q).round() as usize;
        *values.select_nth_unstable(k).1
    };
    let (p50, p99) = (at(0.5), at(0.99));
    tracing::info!(format, low, high, p50, p99, nonzero, not_finite = 0, "target values");
    out
}

/// Pixels per side of the grid [`probe`] reads.
const GRID: u32 = 4;
/// Bytes between the grid's pixels in the readback buffer (placement
/// alignment).
const SLOT: u64 = 512;

/// Records copies of a grid of pixels of `texture` (8-bit color, in the
/// copy-source state) into a readback buffer, to tell black frames.
pub(crate) fn probe(
    device: &ID3D12Device,
    list: &ID3D12GraphicsCommandList,
    texture: &ID3D12Resource,
) -> Option<ID3D12Resource> {
    // SAFETY: a live resource.
    let d = unsafe { texture.GetDesc() };
    if !matches!(d.Format.0, 27..=29 | 87 | 90 | 91) {
        return None;
    }
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: SLOT * u64::from(GRID * GRID),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_READBACK,
        ..Default::default()
    };
    // One buffer for every present: each is waited for before the next
    // (made and released per present, it cost a kernel call per frame).
    static BUFFER: std::sync::OnceLock<Option<ID3D12Resource>> = std::sync::OnceLock::new();
    let buffer = BUFFER
        .get_or_init(|| {
            let mut buffer: Option<ID3D12Resource> = None;
            // SAFETY: plain creation.
            unsafe {
                device.CreateCommittedResource(
                    &heap,
                    D3D12_HEAP_FLAG_NONE,
                    &desc,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    None,
                    &mut buffer,
                )
            }
            .ok()?;
            buffer
        })
        .clone()?;
    // SAFETY: an open list; locations naming live resources.
    unsafe {
        for i in 0..GRID * GRID {
            let (x, y) = (
                (2 * (i % GRID) + 1) * d.Width as u32 / (2 * GRID),
                (2 * (i / GRID) + 1) * d.Height / (2 * GRID),
            );
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&buffer),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: SLOT * u64::from(i),
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                            Format: d.Format,
                            Width: 1,
                            Height: 1,
                            Depth: 1,
                            RowPitch: 256,
                        },
                    },
                },
            };
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(texture),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    SubresourceIndex: 0,
                },
            };
            let pixel = D3D12_BOX {
                left: x,
                top: y,
                front: 0,
                right: x + 1,
                bottom: y + 1,
                back: 1,
            };
            list.CopyTextureRegion(&to, 0, 0, 0, &from, Some(&pixel));
        }
        Some(buffer)
    }
}

/// Whether every pixel [`probe`] read is (near) black.
pub(crate) fn black(buffer: &ID3D12Resource) -> bool {
    let mut data = std::ptr::null_mut();
    // SAFETY: the copies finished (every submission is waited for).
    unsafe {
        if buffer.Map(0, None, Some(&mut data)).is_err() {
            return false;
        }
        let bytes =
            std::slice::from_raw_parts(data.cast::<u8>(), (SLOT * u64::from(GRID * GRID)) as usize);
        let level = bytes
            .chunks(SLOT as usize)
            .flat_map(|pixel| pixel[..3].iter().copied())
            .max()
            .unwrap_or(0);
        buffer.Unmap(0, None);
        let mut levels = LEVELS.lock().unwrap_or_else(|e| e.into_inner());
        if levels.len() == 12 {
            levels.pop_front();
        }
        levels.push_back(level);
        level < 8
    }
}

/// The brightest probed channel of the last frames, oldest first: a fade
/// darkens over several, a glitch drops at once.
static LEVELS: std::sync::Mutex<std::collections::VecDeque<u8>> =
    std::sync::Mutex::new(std::collections::VecDeque::new());

pub(crate) fn recent_levels() -> Vec<u8> {
    let levels = LEVELS.lock().unwrap_or_else(|e| e.into_inner());
    levels.iter().copied().collect()
}

#[cfg(test)]
mod tests {
    /// `MACBOX_PRESENT_TARGET`: size, format and an optional index; anything
    /// else is no value at all.
    #[test]
    fn present_target_values_are_read() {
        use super::parse_present_spec as parse;

        assert_eq!(parse("3840x2160:10"), Some((3840, 2160, 10, 0)));
        assert_eq!(parse(" 1920 x 1080 : 28 : 2 "), Some((1920, 1080, 28, 2)));
        assert_eq!(parse("3840x2160"), None);
        assert_eq!(parse("3840:2160:10"), None);
        assert_eq!(parse("3840x2160:rgba"), None);
        assert_eq!(parse("3840x2160:10:first"), None);
        assert_eq!(parse(""), None);
    }

    #[test]
    fn half_classifies_special_and_finite_values() {
        use super::half;

        assert!(half(0x7c01).is_nan());
        assert!(half(0xfe00).is_nan());
        assert_eq!(half(0x7c00), f32::INFINITY);
        assert_eq!(half(0xfc00), f32::NEG_INFINITY);
        assert_eq!(half(0x0000).to_bits(), 0.0f32.to_bits());
        assert_eq!(half(0x8000).to_bits(), (-0.0f32).to_bits());
        assert_eq!(half(0x0001), 2f32.powi(-24));
        assert_eq!(half(0xbe00), -1.5);
    }

    #[test]
    fn packed_float_classifies_special_and_finite_values() {
        use super::small_float;

        for mantissa_bits in [5, 6] {
            let special = 31 << mantissa_bits;
            assert!(small_float(special | 1, mantissa_bits).is_nan());
            assert!(small_float(special | (1 << (mantissa_bits - 1)), mantissa_bits).is_nan());
            assert_eq!(small_float(special, mantissa_bits), f32::INFINITY);
            assert_eq!(small_float(0, mantissa_bits).to_bits(), 0.0f32.to_bits());
            assert_eq!(small_float(1, mantissa_bits), 2f32.powi(-14 - mantissa_bits as i32));
            assert_eq!(small_float(15 << mantissa_bits, mantissa_bits), 1.0);
        }
    }

    #[test]
    fn hdr_targets_render_nan_and_infinity_as_distinct_channel_values() {
        // R16G16B16A16_FLOAT: [NaN, +Inf, NaN], [1, 0.5, 0].
        let half = [0x7c01u16, 0x7c00, 0xfe00, 0, 0x3c00, 0x3800, 0, 0];
        let half: Vec<_> = half.into_iter().flat_map(u16::to_le_bytes).collect();
        // R11G11B10_FLOAT: the same values with 6-bit and 5-bit mantissas.
        let packed = [
            0x7c1u32 | (0x7c0 << 11) | (0x3e1 << 22),
            0x3c0 | (0x380 << 11),
        ];
        let packed: Vec<_> = packed.into_iter().flat_map(u32::to_le_bytes).collect();
        let expected = [0, 255, 0, 255, 255, 127, 0, 255];
        for (format, row) in [(10, half), (26, packed)] {
            assert_eq!(
                super::to_rgba(format, 2, 1, row.len(), &row).as_deref(),
                Some(&expected[..]),
                "format {format}"
            );
        }
    }

    #[test]
    fn crc_matches_the_png_check_value() {
        assert_eq!(super::crc32(b"IEND"), 0xae42_6082);
    }

    /// R16G16B16A16_UNORM is integers, not half floats; 89 is 10:10:10:2,
    /// not B8G8R8A8.
    #[test]
    fn unorm16_and_xr_bias_targets_decode_as_their_formats() {
        // Red 0x8000 (a half-float -0), green 0x4000, blue 0.
        let unorm16 = [0x00, 0x80, 0x00, 0x40, 0, 0, 0xff, 0xff];
        assert_eq!(
            super::to_rgba(11, 1, 1, 8, &unorm16),
            Some(vec![255, 127, 0, 255])
        );
        // Red 0x3ff, green 0x1ff, blue 0, alpha 3.
        let xr = (0x3ffu32 | 0x1ff << 10 | 3 << 30).to_le_bytes();
        assert_eq!(
            super::to_rgba(89, 1, 1, 4, &xr),
            Some(vec![255, 127, 0, 255])
        );
        // B8G8R8A8 still swaps to RGBA.
        assert_eq!(
            super::to_rgba(87, 1, 1, 4, &[1, 2, 3, 4]),
            Some(vec![3, 2, 1, 255])
        );
    }
}

#[cfg(test)]
mod r32_tests {
    #[test]
    fn r32_integer_captures_scale_numeric_values() {
        let unsigned = [1u32, 2, 3].map(u32::to_le_bytes).concat();
        let signed = [-2i32, -1, 0].map(i32::to_le_bytes).concat();
        let expected = Some(vec![0, 0, 0, 255, 127, 127, 127, 255, 255, 255, 255, 255]);

        assert_eq!(super::to_rgba(42, 3, 1, 12, &unsigned), expected);
        assert_eq!(super::to_rgba(43, 3, 1, 12, &signed), expected);
    }

    #[test]
    fn r32_integer_captures_keep_adjacent_contrast() {
        let unsigned = [16_777_216u32, 16_777_217].map(u32::to_le_bytes).concat();
        let signed = [-16_777_217i32, -16_777_216].map(i32::to_le_bytes).concat();
        let expected = Some(vec![0, 0, 0, 255, 255, 255, 255, 255]);

        assert_eq!(super::to_rgba(42, 2, 1, 8, &unsigned), expected);
        assert_eq!(super::to_rgba(43, 2, 1, 8, &signed), expected);
    }

    #[test]
    fn r32_integer_captures_handle_full_range_and_row_pitch() {
        let signed = [i32::MIN, -1, i32::MIN, 0, i32::MAX].map(i32::to_le_bytes).concat();
        let expected = Some(vec![0, 0, 0, 255, 127, 127, 127, 255, 127, 127, 127, 255, 255, 255, 255, 255]);

        assert_eq!(super::to_rgba(43, 2, 2, 12, &signed), expected);
    }

    #[test]
    fn r32_integer_captures_constant_uint_is_white() {
        let rows = [7u32; 2].map(u32::to_le_bytes).concat();
        assert_eq!(super::to_rgba(42, 2, 1, 8, &rows), Some(vec![255; 8]));
    }

    #[test]
    fn r32_integer_captures_constant_sint_is_white() {
        let rows = [-7i32; 2].map(i32::to_le_bytes).concat();
        assert_eq!(super::to_rgba(43, 2, 1, 8, &rows), Some(vec![255; 8]));
    }

    #[test]
    fn r32_integer_captures_constant_zero_is_black() {
        let expected = Some([0, 0, 0, 255].repeat(2));
        assert_eq!(super::to_rgba(42, 2, 1, 8, &[0; 8]), expected);
        assert_eq!(super::to_rgba(43, 2, 1, 8, &[0; 8]), expected);
    }
}

/// `MACBOX_SHADER_PATCH=<hash>:<old>=<new>[;...]` (see
/// `gdk_shader::native`, which patches the inflated program): the
/// container whose content hash starts with `<hash>` gets one bit of its
/// DXBC digest (unchecked) flipped, so it hashes anew and its cached
/// translation is not used. An experiment, never a fix.
pub(crate) fn patch_shader(bytes: &[u8]) -> Option<Vec<u8>> {
    static HASHES: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    let hashes = HASHES.get_or_init(|| {
        std::env::var("MACBOX_SHADER_PATCH")
            .unwrap_or_default()
            .split(';')
            .filter_map(|p| p.trim().split_once(':').map(|(h, _)| h.to_owned()))
            .filter(|h| !h.is_empty())
            .collect()
    });
    if hashes.is_empty() || bytes.len() < 20 || &bytes[..4] != b"DXBC" {
        return None;
    }
    let hash = blake3::hash(bytes).to_hex();
    let want = hashes.iter().find(|h| hash.starts_with(h.as_str()))?;
    let mut v = bytes.to_vec();
    v[4] ^= 1;
    tracing::warn!(hash = %want, now = %&blake3::hash(&v).to_hex()[..16], "MACBOX_SHADER_PATCH: container to be patched");
    Some(v)
}

/// Metal: the textures this frame renders into, in first-use order (each
/// once), for `MACBOX_PRESENT_TARGET` and the census's list of targets.
#[allow(clippy::type_complexity)]
static METAL_TARGETS: std::sync::Mutex<Vec<(std::sync::Arc<crate::metal::texture::MetalTexture>, u64)>> =
    std::sync::Mutex::new(Vec::new());

fn metal_targets_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| present_spec().is_some() || folder().is_some())
}

/// Metal: a pass renders into `t` (as `format`, the view's Metal format).
pub(crate) fn metal_target(t: &std::sync::Arc<crate::metal::texture::MetalTexture>, format: u64) {
    if !metal_targets_on() {
        return;
    }
    snap::seen(t);
    let mut v = METAL_TARGETS.lock().unwrap_or_else(|e| e.into_inner());
    if v.len() < 4096 && !v.iter().any(|(x, f)| std::sync::Arc::ptr_eq(x, t) && *f == format) {
        v.push((t.clone(), format));
    }
}

/// Metal, at the present of `frame`: the texture to show in place of the
/// title's (`MACBOX_PRESENT_TARGET=<width>x<height>:<metal format>[:<n>]`),
/// kept alive by the returned `Arc`; with a census running, the frame's
/// targets logged. Starts the next frame's list.
pub(crate) fn metal_present(frame: u64) -> Option<std::sync::Arc<crate::metal::texture::MetalTexture>> {
    if !metal_targets_on() {
        return None;
    }
    let targets = std::mem::take(&mut *METAL_TARGETS.lock().unwrap_or_else(|e| e.into_inner()));
    metal_stats(frame, &targets);
    if CENSUS_ON.load(std::sync::atomic::Ordering::Relaxed) {
        let list: Vec<String> =
            targets.iter().map(|(t, f)| format!("{}x{}:{}", t.width, t.height, f)).collect();
        tracing::info!(frame, targets = %list.join(" "), "census targets");
    }
    // `<folder>/present` (same form), read at every present, wins.
    let live = folder()
        .and_then(|f| std::fs::read_to_string(f.join("present")).ok())
        .and_then(|v| parse_present_spec(v.trim()));
    let (w, h, format, n) = live.or_else(present_spec)?;
    targets
        .into_iter()
        .filter(|(t, f)| u64::from(t.width) == w && t.height == h && *f as i64 == i64::from(format))
        .nth(n)
        .map(|(t, _)| t)
}

/// Metal: textures an unordered-access view writes (once each), for
/// `<folder>/stats`.
#[allow(clippy::type_complexity)]
static METAL_UAVS: std::sync::Mutex<Vec<std::sync::Weak<crate::metal::texture::MetalTexture>>> =
    std::sync::Mutex::new(Vec::new());

/// Metal: an unordered-access view of `t` was made.
/// View id -> (texture's size and format, written as a UAV), for the
/// census's table lines.
static METAL_VIEWS: std::sync::Mutex<Option<std::collections::HashMap<u64, (String, bool)>>> = std::sync::Mutex::new(None);

/// Records what the view id `view` of `t` shows.
pub(crate) fn metal_view(view: u64, t: &std::sync::Arc<crate::metal::texture::MetalTexture>, unordered: bool) {
    if view == 0 {
        return;
    }
    let shape = format!("{}x{}:{}/t{:x}", t.width, t.height, t.format, t.handle);
    METAL_VIEWS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().insert(view, (shape, unordered));
}

/// What the view id `view` shows, if recorded: `U` before it for a UAV.
pub(crate) fn metal_view_name(view: u64) -> Option<String> {
    let views = METAL_VIEWS.lock().unwrap_or_else(|e| e.into_inner());
    views.as_ref()?.get(&view).map(|(s, u)| if *u { format!("U{s}") } else { s.clone() })
}

pub(crate) fn metal_uav(t: &std::sync::Arc<crate::metal::texture::MetalTexture>) {
    if !metal_targets_on() {
        return;
    }
    let mut v = METAL_UAVS.lock().unwrap_or_else(|e| e.into_inner());
    v.retain(|w| w.strong_count() > 0);
    if v.len() < 8192 && !v.iter().any(|w| std::ptr::eq(w.as_ptr(), std::sync::Arc::as_ptr(t))) {
        v.push(std::sync::Arc::downgrade(t));
    }
}

/// `<folder>/stats` (`<width>x<height>:<metal format>`, comma-separated):
/// every 8th present while the file is there, per channel of level 0
/// slice 0 of each texture of that kind the frame renders into or an
/// unordered-access view writes: min, max, mean, zeros and non-finite
/// values (float formats), to follow what a simulation holds over frames.
/// Bytes per texel of the uncompressed Metal pixel formats.
fn metal_texel(format: u64) -> Option<u64> {
    Some(match format {
        1 | 10..=14 => 1,
        20..=25 | 30..=34 | 40..=43 => 2,
        53..=55 | 60..=65 | 70..=74 | 80 | 81 | 90..=94 | 250 => 4,
        103..=105 | 110..=115 => 8,
        123..=125 => 16,
        _ => return None,
    })
}

/// Last fingerprint of each texture (by handle), for `metal_hashes`.
static METAL_HASHES: std::sync::Mutex<Option<std::collections::HashMap<u64, u64>>> = std::sync::Mutex::new(None);

/// Fingerprints the first slice of every live target and UAV texture of at
/// most 1024 x 1024 in one GPU submission (every 32 frames), and appends a line to
/// `<folder>/hashes.txt`: the frame, how many were hashed, and those whose
/// bytes changed since the last sample (`WxH:format/t<handle>`).
fn metal_hashes(frame: u64, targets: &[(std::sync::Arc<crate::metal::texture::MetalTexture>, u64)], dump: &[(u32, u32, u64)]) {
    use std::io::Write;
    let Some(m) = crate::metal::metal() else { return };
    let mut seen: Vec<std::sync::Arc<crate::metal::texture::MetalTexture>> = targets.iter().map(|(t, _)| t.clone()).collect();
    seen.extend(METAL_UAVS.lock().unwrap_or_else(|e| e.into_inner()).iter().filter_map(std::sync::Weak::upgrade));
    let mut list = Vec::new();
    let mut total = 0u64;
    for (i, t) in seen.iter().enumerate() {
        if seen[..i].iter().any(|o| std::sync::Arc::ptr_eq(o, t)) {
            continue;
        }
        // Up to 1024 x 1024: the simulations' sizes, not the screen's.
        let Some(texel) = metal_texel(t.format).filter(|_| t.width <= 1024 && t.height <= 1024) else { continue };
        let row = (u64::from(t.width) * texel).next_multiple_of(256);
        let len = row * u64::from(t.height);
        if len > 16 << 20 || total + len > 1 << 30 {
            continue;
        }
        list.push((t.clone(), texel, row, total));
        total += len;
    }
    if list.is_empty() {
        return;
    }
    let Some(b) = m.new_buffer_unzeroed(total as usize) else { return };
    let mut stream = crate::metal::Stream::default();
    for (t, _, row, at) in &list {
        stream.download(t.handle, 0, 0, [0; 3], [t.width, t.height, 1], b.handle, *at, *row, row * u64::from(t.height));
    }
    if m.submit(&mut stream).is_ok_and(|serial| m.wait(serial, std::time::Duration::from_secs(4)) >= serial) {
        // SAFETY: the GPU is done with the buffer, `total` bytes of ours.
        let bytes = unsafe { std::slice::from_raw_parts(b.cpu as *const u8, total as usize) };
        let mut last = METAL_HASHES.lock().unwrap_or_else(|e| e.into_inner());
        let last = last.get_or_insert_default();
        let mut changed = Vec::new();
        for (t, texel, row, at) in &list {
            let mut h: u64 = 0xcbf2_9ce4_8422_2325;
            for y in 0..u64::from(t.height) {
                let start = (at + y * row) as usize;
                let line = &bytes[start..start + (u64::from(t.width) * texel) as usize];
                let mut words = line.chunks_exact(8);
                for w in &mut words {
                    h = (h ^ u64::from_le_bytes(w.try_into().unwrap_or_default())).wrapping_mul(0x100_0000_01b3);
                }
                for &v in words.remainder() {
                    h = (h ^ u64::from(v)).wrapping_mul(0x100_0000_01b3);
                }
            }
            let before = last.insert(t.handle, h);
            if before.is_some_and(|old| old != h) {
                changed.push(format!("{}x{}:{}/t{:x}", t.width, t.height, t.format, t.handle));
            }
            if before != Some(h)
                && dump.iter().any(|&(w, hh, f)| t.width == w && t.height == hh && t.format == f)
                && let Some(dir) = folder()
            {
                let mut raw = Vec::with_capacity((u64::from(t.width) * texel * u64::from(t.height)) as usize);
                for y in 0..u64::from(t.height) {
                    let start = (at + y * row) as usize;
                    raw.extend_from_slice(&bytes[start..start + (u64::from(t.width) * texel) as usize]);
                }
                let _ = std::fs::write(dir.join(format!("raw-{frame}-{}x{}-{}-t{:x}.bin", t.width, t.height, t.format, t.handle)), raw);
            }
        }
        if let Some(f) = folder()
            && let Ok(mut out) = std::fs::OpenOptions::new().create(true).append(true).open(f.join("hashes.txt"))
        {
            let _ = writeln!(out, "frame {frame} hashed {} changed {} {}", list.len(), changed.len(), changed.join(" "));
        }
    }
    m.release(b.handle);
}

fn metal_stats(frame: u64, targets: &[(std::sync::Arc<crate::metal::texture::MetalTexture>, u64)]) {
    if !frame.is_multiple_of(8) {
        return;
    }
    let Some(spec) = folder().and_then(|f| std::fs::read_to_string(f.join("stats")).ok()) else { return };
    // `list`: the kinds there are, once, and the file removed.
    if spec.trim() == "list" {
        let mut kinds: std::collections::BTreeMap<(u32, u32, u64), (u32, &str)> = std::collections::BTreeMap::new();
        for (t, _) in targets {
            kinds.entry((t.width, t.height, t.format)).or_insert((0, "target")).0 += 1;
        }
        for t in METAL_UAVS.lock().unwrap_or_else(|e| e.into_inner()).iter().filter_map(std::sync::Weak::upgrade) {
            kinds.entry((t.width, t.height, t.format)).or_insert((0, "unordered")).0 += 1;
        }
        for ((w, h, f), (count, how)) in kinds {
            tracing::info!(frame, kind = format_args!("{w}x{h}:{f}"), count, how, "stats kind");
        }
        if let Some(f) = folder() {
            let _ = std::fs::remove_file(f.join("stats"));
        }
        return;
    }
    // `hash`: every texture's first slice fingerprinted; the ones whose
    // bytes changed since the last sample written to `<folder>/hashes.txt`.
    // `hash [WxH:format,...]`: and the textures of those kinds saved raw
    // (`raw-<frame>-<WxH>-<format>-t<handle>.bin`, rows `width * texel`
    // bytes) at their first sample and whenever their bytes change.
    if let Some(rest) = spec.trim().strip_prefix("hash") {
        if frame.is_multiple_of(32) {
            let dump: Vec<(u32, u32, u64)> = rest
                .split(',')
                .filter_map(|k| {
                    let (size, format) = k.trim().split_once(':')?;
                    let (w, h) = size.split_once('x')?;
                    Some((w.parse().ok()?, h.parse().ok()?, format.parse().ok()?))
                })
                .collect();
            metal_hashes(frame, targets, &dump);
        }
        return;
    }
    let kinds: Vec<(u32, u32, u64)> = spec
        .split(',')
        .filter_map(|k| {
            let (size, format) = k.trim().split_once(':')?;
            let (w, h) = size.split_once('x')?;
            Some((w.parse().ok()?, h.parse().ok()?, format.parse().ok()?))
        })
        .collect();
    let Some(m) = crate::metal::metal() else { return };
    let mut seen: Vec<std::sync::Arc<crate::metal::texture::MetalTexture>> = targets.iter().map(|(t, _)| t.clone()).collect();
    seen.extend(METAL_UAVS.lock().unwrap_or_else(|e| e.into_inner()).iter().filter_map(std::sync::Weak::upgrade));
    let mut index = 0;
    for (i, t) in seen.iter().enumerate() {
        if seen[..i].iter().any(|o| std::sync::Arc::ptr_eq(o, t))
            || !kinds.iter().any(|&(w, h, f)| t.width == w && t.height == h && t.format == f)
        {
            continue;
        }
        let n = index;
        index += 1;
        // (bytes per texel, channels, half floats)
        let (texel, channels, half) = match t.format {
            25 => (2u64, 1usize, true),
            55 => (4, 1, false),
            65 => (4, 2, true),
            105 => (8, 2, false),
            115 => (8, 4, true),
            125 => (16, 4, false),
            f => {
                tracing::info!(frame, n, format = f, "stats: not a float format");
                continue;
            }
        };
        let row = (u64::from(t.width) * texel).next_multiple_of(256);
        let len = (row * u64::from(t.height)) as usize;
        let Some(b) = m.new_buffer_unzeroed(len) else { continue };
        let mut stream = crate::metal::Stream::default();
        stream.download(t.handle, 0, 0, [0; 3], [t.width, t.height, 1], b.handle, 0, row, row * u64::from(t.height));
        let done = m.submit(&mut stream).is_ok_and(|serial| m.wait(serial, std::time::Duration::from_secs(2)) >= serial);
        if done {
            // SAFETY: the GPU is done with the buffer, `len` bytes of ours.
            let bytes = unsafe { std::slice::from_raw_parts(b.cpu as *const u8, len) };
            let mut lines = Vec::with_capacity(channels);
            for c in 0..channels {
                let (mut lo, mut hi, mut sum, mut zeros, mut bad, mut count) = (f32::MAX, f32::MIN, 0f64, 0u64, 0u64, 0u64);
                for y in 0..t.height as usize {
                    for x in 0..t.width as usize {
                        let at = y * row as usize + x * texel as usize;
                        let v = if half {
                            let o = at + c * 2;
                            crate::primitive::half_to_f32(u16::from_le_bytes([bytes[o], bytes[o + 1]]))
                        } else {
                            let o = at + c * 4;
                            f32::from_le_bytes([bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3]])
                        };
                        if !v.is_finite() {
                            bad += 1;
                            continue;
                        }
                        zeros += u64::from(v == 0.0);
                        lo = lo.min(v);
                        hi = hi.max(v);
                        sum += f64::from(v);
                        count += 1;
                    }
                }
                let mean = if count > 0 { sum / count as f64 } else { 0.0 };
                lines.push(format!("c{c}[{lo:.4} .. {hi:.4} mean {mean:.4} zeros {zeros} bad {bad}]"));
            }
            tracing::info!(frame, n, size = format_args!("{}x{}:{}/t{:x}", t.width, t.height, t.format, t.handle), stats = %lines.join(" "), "stats");
        }
        m.release(b.handle);
    }
}

/// Trainer channel: lines written to `<folder>/cmd` are run (in order, on a
/// thread of their own) and the file removed; results are appended to
/// `<folder>/cmd.out`. Memory commands for reverse engineering the title
/// from inside its process:
/// - `regions`: committed readable memory, by protection;
/// - `findf <x> <y> <z> [tol]`: addresses of three consecutive f32 within
///   `tol` (default 0.5) of x, y, z (at most 64);
/// - `findf1 <v> [tol]`: addresses of one f32 (at most 64);
/// - `peek <addr> [n]`: n (default 16) dwords as hex and f32;
/// - natives (`crate::natives`): `pos`, `tp x y z`, `time h [m]`, `clock`, `pauseclock 0|1`,
///   `weather <name>`, `weatherclear`, `freeze 0|1`, `ncall 0xID cell...`, `has 0xID...`, `natives`,
///   `cam` (idle camera, camera angles), `heading deg`, `every 0xID cell...` (each tick), `everyclear`;
/// - `hud [on|off]`: shows or hides the FPS overlay (as F1 does), and says which;
/// - `watchw <addr> [len] [secs]`: the instruction that next writes there, and its registers;
/// - `findd <x> <y> [tol]`: two consecutive f64 near x, y; `scandr <lo> <hi>`: f64 candidates;
/// - `pokef <addr> <v>...`: writes f32s;
/// - `pokeu <addr> <v>...`: writes u32s (decimal or 0x hex).
pub(crate) fn trainer_poll() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    let Some(folder) = folder() else { return };
    STARTED.call_once(|| {
        let folder = folder.clone();
        let _ = std::thread::Builder::new().name("macbox-trainer".into()).spawn(move || loop {
            std::thread::sleep(std::time::Duration::from_millis(100));
            let cmd = folder.join("cmd");
            let Ok(text) = std::fs::read_to_string(&cmd) else { continue };
            let _ = std::fs::remove_file(&cmd);
            let mut out = String::new();
            for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
                out.push_str(&format!("> {line}\n"));
                out.push_str(&trainer_run(line));
            }
            use std::io::Write;
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(folder.join("cmd.out")) {
                let _ = f.write_all(out.as_bytes());
            }
        });
    });
}

/// One dword of title memory, read through the kernel: `None` where the
/// page is not readable (the title may free memory while a command runs).
fn trainer_u32(at: usize) -> Option<u32> {
    let mut b = [0u8; 4];
    crate::host::read_into(at as *const u8, &mut b).then(|| u32::from_le_bytes(b))
}

/// `f(at, bytes, own)` over `[base, base + size)` read through the kernel
/// in chunks, so that memory the title frees meanwhile is skipped instead
/// of faulted on: each chunk carries up to `overlap` bytes past its own
/// `own` bytes, for matches that start in it and end in the next. A chunk
/// that cannot be read whole is read a page at a time, without overlap.
fn trainer_chunks(base: usize, size: usize, overlap: usize, mut f: impl FnMut(usize, &[u8], usize)) {
    const CHUNK: usize = 4 << 20;
    const PAGE: usize = 4096;
    let mut buf = vec![0u8; CHUNK + overlap];
    let end = base + size;
    let mut at = base;
    while at < end {
        let own = CHUNK.min(end - at);
        let len = (own + overlap).min(end - at);
        if crate::host::read_into(at as *const u8, &mut buf[..len]) {
            f(at, &buf[..len], own);
        } else {
            let mut page = at;
            while page < at + own {
                let n = PAGE.min(at + own - page);
                if crate::host::read_into(page as *const u8, &mut buf[..n]) {
                    f(page, &buf[..n], n);
                }
                page += n;
            }
        }
        at += own;
    }
}

/// `watchw`'s state: the watched bytes, their page and its protection
/// before, and what the faulting write left (no allocation in the handler).
mod trainer_watch {
    use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::SeqCst};
    pub(super) static ADDR: AtomicUsize = AtomicUsize::new(0);
    pub(super) static LEN: AtomicUsize = AtomicUsize::new(0);
    pub(super) static PAGE: AtomicUsize = AtomicUsize::new(0);
    pub(super) static OLD: AtomicU32 = AtomicU32::new(0);
    pub(super) static ARMED: AtomicBool = AtomicBool::new(false);
    pub(super) static HIT: AtomicBool = AtomicBool::new(false);
    pub(super) static MISSES: AtomicU64 = AtomicU64::new(0);
    /// rip, the written address, rsp, rax rbx rcx rdx rsi rdi rbp r8..r15.
    pub(super) static REGS: [AtomicU64; 19] = [const { AtomicU64::new(0) }; 19];

    pub(super) fn install() {
        use windows_sys::Win32::Foundation::{EXCEPTION_ACCESS_VIOLATION, NTSTATUS};
        use windows_sys::Win32::System::Diagnostics::Debug::{
            AddVectoredExceptionHandler, EXCEPTION_CONTINUE_EXECUTION, EXCEPTION_CONTINUE_SEARCH, EXCEPTION_POINTERS,
        };
        use windows_sys::Win32::System::Memory::VirtualProtect;
        unsafe extern "system" fn on_write(info: *mut EXCEPTION_POINTERS) -> i32 {
            if !ARMED.load(SeqCst) {
                return EXCEPTION_CONTINUE_SEARCH;
            }
            // SAFETY: the system passes the exception being dispatched.
            let (r, c) = unsafe { (&*(*info).ExceptionRecord, &*(*info).ContextRecord) };
            if r.ExceptionCode != EXCEPTION_ACCESS_VIOLATION as NTSTATUS
                || r.NumberParameters < 2
                || r.ExceptionInformation[0] != 1
            {
                return EXCEPTION_CONTINUE_SEARCH;
            }
            let at = r.ExceptionInformation[1];
            let page = PAGE.load(SeqCst);
            if at & !0xfff != page || !ARMED.swap(false, SeqCst) {
                return EXCEPTION_CONTINUE_SEARCH;
            }
            let mut was = 0;
            // SAFETY: the page we made read-only, back as it was.
            unsafe { VirtualProtect(page as *const _, 4096, OLD.load(SeqCst), &mut was) };
            let addr = ADDR.load(SeqCst);
            if at >= addr && at < addr + LEN.load(SeqCst) {
                let regs = [
                    c.Rip, at as u64, c.Rsp, c.Rax, c.Rbx, c.Rcx, c.Rdx, c.Rsi, c.Rdi, c.Rbp, c.R8, c.R9, c.R10, c.R11, c.R12,
                    c.R13, c.R14, c.R15, 0,
                ];
                for (slot, v) in REGS.iter().zip(regs) {
                    slot.store(v, SeqCst);
                }
                HIT.store(true, SeqCst);
            } else {
                MISSES.fetch_add(1, SeqCst);
            }
            EXCEPTION_CONTINUE_EXECUTION
        }
        static ONCE: std::sync::Once = std::sync::Once::new();
        // SAFETY: the handler touches only this module's state and the
        // watched page's protection, and only while armed.
        ONCE.call_once(|| unsafe {
            AddVectoredExceptionHandler(1, Some(on_write));
        });
    }
}

/// `watchw addr [len] [secs]`: the first write to `[addr, addr + len)`
/// (default 4 bytes) within `secs` (default 5): the writing instruction,
/// its bytes and the registers. The page is made read-only until a write
/// to it, then put back; writes elsewhere on it re-arm the watch.
fn trainer_watchw(addr: usize, len: usize, secs: f32) -> String {
    use std::sync::atomic::Ordering::SeqCst;
    use trainer_watch::*;
    use windows_sys::Win32::System::Memory::{PAGE_READONLY, VirtualProtect};
    install();
    ADDR.store(addr, SeqCst);
    LEN.store(len.max(1), SeqCst);
    PAGE.store(addr & !0xfff, SeqCst);
    HIT.store(false, SeqCst);
    MISSES.store(0, SeqCst);
    let until = std::time::Instant::now() + std::time::Duration::from_secs_f32(secs);
    while !HIT.load(SeqCst) && std::time::Instant::now() < until {
        if !ARMED.load(SeqCst) {
            let mut old = 0;
            // SAFETY: a page of title memory, made read-only for a moment;
            // the handler puts it back at the first write.
            if unsafe { VirtualProtect((addr & !0xfff) as *const _, 4096, PAGE_READONLY, &mut old) } == 0 {
                return "cannot protect the page\n".into();
            }
            OLD.store(old, SeqCst);
            ARMED.store(true, SeqCst);
        }
        std::thread::sleep(std::time::Duration::from_micros(200));
    }
    if ARMED.swap(false, SeqCst) {
        let mut was = 0;
        // SAFETY: as above, the page back as it was.
        unsafe { VirtualProtect((addr & !0xfff) as *const _, 4096, OLD.load(SeqCst), &mut was) };
    }
    if !HIT.load(SeqCst) {
        return format!("no write in {secs}s (writes elsewhere on the page: {})\n", MISSES.load(SeqCst));
    }
    let r: Vec<u64> = REGS.iter().map(|v| v.load(SeqCst)).collect();
    let names = ["rip", "at", "rsp", "rax", "rbx", "rcx", "rdx", "rsi", "rdi", "rbp", "r8", "r9", "r10", "r11", "r12", "r13", "r14", "r15"];
    let mut s = String::new();
    for (n, v) in names.iter().zip(&r) {
        s.push_str(&format!("{n}=0x{v:x} "));
    }
    s.push('\n');
    let mut code = [0u8; 64];
    let from = r[0] as usize - 16;
    if crate::host::read_into(from as *const u8, &mut code) {
        s.push_str(&format!("code at rip-16: {}\n", code.iter().map(|b| format!("{b:02x}")).collect::<String>()));
    }
    s
}

/// A progress line in `<folder>/cmd.out` while a long command runs.
fn trainer_progress(line: &str) {
    use std::io::Write;
    if let Some(folder) = folder()
        && let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(folder.join("cmd.out"))
    {
        let _ = writeln!(f, "... {line}");
    }
}

/// Committed regions that can be read without a fault: (base, size, protect).
fn trainer_regions() -> Vec<(usize, usize, u32)> {
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE, PAGE_GUARD,
        PAGE_READONLY, PAGE_READWRITE, PAGE_WRITECOPY, VirtualQuery,
    };
    let mut out = Vec::new();
    let mut at = 0x10000usize;
    while at < 0x7FFF_FFFF_0000 {
        let mut mbi: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: queries this process's address space into a local struct.
        let n = unsafe { VirtualQuery(at as *const _, &mut mbi, std::mem::size_of::<MEMORY_BASIC_INFORMATION>()) };
        if n == 0 || mbi.RegionSize == 0 {
            break;
        }
        let readable = PAGE_READONLY | PAGE_READWRITE | PAGE_WRITECOPY | PAGE_EXECUTE_READ | PAGE_EXECUTE_READWRITE;
        if mbi.State == MEM_COMMIT && mbi.Protect & readable != 0 && mbi.Protect & PAGE_GUARD == 0 {
            out.push((mbi.BaseAddress as usize, mbi.RegionSize, mbi.Protect));
        }
        at = (mbi.BaseAddress as usize).saturating_add(mbi.RegionSize);
    }
    out
}

fn trainer_num(s: &str) -> Option<u64> {
    s.strip_prefix("0x").map_or_else(|| s.parse().ok(), |h| u64::from_str_radix(h, 16).ok())
}

/// The trainer's kept scan addresses, with each one's last value seen.
static TRAINER_CANDS: std::sync::Mutex<Vec<(usize, u32)>> = std::sync::Mutex::new(Vec::new());

/// The first `n` kept scan addresses with their current dwords.
fn trainer_cands(n: usize) -> String {
    let cands = TRAINER_CANDS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let regions = trainer_regions();
    let mut s = String::new();
    for &(a, _) in cands.iter().take(n) {
        if regions.iter().any(|&(b, sz, _)| a >= b && a + 16 <= b + sz) {
            let v: Vec<String> =
                (0..4).map(|k| trainer_u32(a + k * 4).map_or_else(|| "--------".into(), |v| format!("{v:08x}"))).collect();
            s.push_str(&format!("0x{a:x}: {}\n", v.join(" ")));
        }
    }
    s
}

fn trainer_run(line: &str) -> String {
    let w: Vec<&str> = line.split_whitespace().collect();
    let f = |i: usize| w.get(i).and_then(|s| s.parse::<f32>().ok());
    match w.first().copied() {
        Some("regions") => {
            let r = trainer_regions();
            let mut by: std::collections::BTreeMap<u32, (usize, usize)> = Default::default();
            for &(_, size, p) in &r {
                let e = by.entry(p).or_default();
                e.0 += 1;
                e.1 += size;
            }
            by.iter().map(|(p, (n, s))| format!("protect=0x{p:x} regions={n} mib={}\n", s >> 20)).collect()
        }
        Some(c @ ("findf" | "findf1")) => {
            let want: Vec<f32> = if c == "findf" {
                match (f(1), f(2), f(3)) {
                    (Some(x), Some(y), Some(z)) => vec![x, y, z],
                    _ => return "usage: findf x y z [tol]\n".into(),
                }
            } else {
                match f(1) {
                    Some(v) => vec![v],
                    None => return "usage: findf1 v [tol]\n".into(),
                }
            };
            let tol = f(want.len() + 1).unwrap_or(0.5);
            let mut hits = Vec::new();
            let mut scanned = 0usize;
            for (base, size, _) in trainer_regions() {
                if hits.len() >= 64 {
                    break;
                }
                scanned += size;
                trainer_chunks(base, size, want.len() * 4, |at, bytes, own| {
                    let words: Vec<f32> = bytes.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
                    for (i, win) in words.windows(want.len()).enumerate().take(own / 4) {
                        if hits.len() < 64 && win.iter().zip(&want).all(|(a, b)| (a - b).abs() <= tol) {
                            hits.push(at + i * 4);
                        }
                    }
                });
            }
            let mut s = format!("scanned_mib={} hits={}\n", scanned >> 20, hits.len());
            for h in hits {
                s.push_str(&format!("0x{h:x}\n"));
            }
            s
        }
        // `findd x y [tol]`: addresses of two consecutive f64 within `tol`
        // (default 0.5) of x, y in writable memory (at most 64), and
        // `scandr lo hi`: every f64 in [lo, hi] there, kept as candidates
        // (by their high dword, so the filters see the value change).
        Some("findd") => {
            let (Some(x), Some(y)) = (f(1), f(2)) else { return "usage: findd x y [tol]\n".into() };
            let tol = f64::from(f(3).unwrap_or(0.5));
            let (x, y) = (f64::from(x), f64::from(y));
            let mut hits = Vec::new();
            for (base, size, p) in trainer_regions() {
                if p & (0x04 | 0x40) == 0 || hits.len() >= 64 {
                    continue;
                }
                trainer_chunks(base & !7, size, 16, |at, bytes, own| {
                    let words: Vec<f64> = bytes.chunks_exact(8).map(|c| f64::from_le_bytes(c.try_into().unwrap_or_default())).collect();
                    for (i, pair) in words.windows(2).enumerate().take(own / 8) {
                        if hits.len() < 64 && (pair[0] - x).abs() <= tol && (pair[1] - y).abs() <= tol {
                            hits.push(at + i * 8);
                        }
                    }
                });
            }
            let mut s = format!("hits={}\n", hits.len());
            for h in hits {
                let mut b = [0u8; 32];
                if crate::host::read_into(h as *const u8, &mut b) {
                    let v: Vec<f64> = b.chunks_exact(8).map(|c| f64::from_le_bytes(c.try_into().unwrap_or_default())).collect();
                    s.push_str(&format!("0x{h:x}: {:.4} {:.4} {:.4} {:.4}\n", v[0], v[1], v[2], v[3]));
                }
            }
            s
        }
        Some("scandr") => {
            let (Some(lo), Some(hi)) = (f(1), f(2)) else { return "usage: scandr lo hi\n".into() };
            let (lo, hi) = (f64::from(lo), f64::from(hi));
            let mut hits = Vec::new();
            for (base, size, p) in trainer_regions() {
                if p & (0x04 | 0x40) == 0 {
                    continue;
                }
                trainer_chunks(base & !7, size, 0, |at, bytes, _| {
                    for (i, c) in bytes.chunks_exact(8).enumerate() {
                        let v = u64::from_le_bytes(c.try_into().unwrap_or_default());
                        let x = f64::from_bits(v);
                        if v != 0 && x >= lo && x <= hi && hits.len() < 60_000_000 {
                            // The high dword: what the filters compare.
                            hits.push((at + i * 8 + 4, (v >> 32) as u32));
                        }
                    }
                });
            }
            let n = hits.len();
            *TRAINER_CANDS.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = hits;
            format!("hits={n}\n{}", trainer_cands(16))
        }
        // Integer scans over writable memory: `scanu v...` (a run of
        // dwords), then `filteru v...`, `filterchg`, `filtersame`,
        // `filterinc`, `filterdec` narrow the kept addresses (by their first
        // dword); `cands [n]` lists them.
        Some("scanu") => {
            let Some(want) = w[1..].iter().map(|s| trainer_num(s).map(|v| v as u32)).collect::<Option<Vec<u32>>>() else {
                return "usage: scanu v...\n".into();
            };
            if want.is_empty() {
                return "usage: scanu v...\n".into();
            }
            let mut hits = Vec::new();
            let mut over = false;
            for (base, size, p) in trainer_regions() {
                if p & (0x04 | 0x40) == 0 {
                    continue;
                }
                trainer_chunks(base, size, want.len() * 4, |at, bytes, own| {
                    let words: Vec<u32> = bytes.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
                    for (i, win) in words.windows(want.len()).enumerate().take(own / 4) {
                        if win == want.as_slice() {
                            if hits.len() >= 30_000_000 {
                                over = true;
                                return;
                            }
                            hits.push((at + i * 4, win[0]));
                        }
                    }
                });
            }
            let n = hits.len();
            *TRAINER_CANDS.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = hits;
            format!("hits={n}{}\n{}", if over { " (capped)" } else { "" }, trainer_cands(16))
        }
        // `scanfr lo hi`: every non-zero f32 in [lo, hi] in writable memory
        // (kept as candidates for the filters; positive floats order like
        // their bits).
        Some("scanfr") => {
            let (Some(lo), Some(hi)) = (f(1), f(2)) else { return "usage: scanfr lo hi\n".into() };
            let mut hits = Vec::new();
            let mut over = false;
            let regions = trainer_regions();
            let total: usize = regions.iter().filter(|r| r.2 & (0x04 | 0x40) != 0).map(|r| r.1).sum();
            let (mut done, mut told) = (0usize, 0usize);
            'regions: for (base, size, p) in regions {
                if p & (0x04 | 0x40) == 0 {
                    continue;
                }
                done += size;
                if done - told >= 1 << 30 {
                    told = done;
                    trainer_progress(&format!("scanfr: {} of {} MiB, {} hits", done >> 20, total >> 20, hits.len()));
                }
                trainer_chunks(base, size, 0, |at, bytes, _| {
                    for (i, c) in bytes.chunks_exact(4).enumerate() {
                        let v = u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
                        let x = f32::from_bits(v);
                        if v != 0 && x >= lo && x <= hi {
                            if hits.len() >= 60_000_000 {
                                over = true;
                                return;
                            }
                            hits.push((at + i * 4, v));
                        }
                    }
                });
                if over {
                    break 'regions;
                }
            }
            let n = hits.len();
            *TRAINER_CANDS.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = hits;
            format!("hits={n}{}\n{}", if over { " (capped)" } else { "" }, trainer_cands(16))
        }
        Some(c @ ("filteru" | "filterchg" | "filtersame" | "filterinc" | "filterdec")) => {
            let want: Vec<u32> = w[1..].iter().filter_map(|s| trainer_num(s).map(|v| v as u32)).collect();
            if c == "filteru" && want.is_empty() {
                return "usage: filteru v...\n".into();
            }
            let regions = trainer_regions();
            // Regions come in address order (the `VirtualQuery` walk): the
            // last one starting at or below `a`.
            let readable = |a: usize, n: usize| {
                let i = regions.partition_point(|&(b, _, _)| b <= a);
                i > 0 && regions[i - 1].0 + regions[i - 1].1 >= a + n * 4
            };
            let mut cands = TRAINER_CANDS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let total = cands.len();
            let mut seen = 0usize;
            cands.retain_mut(|(a, last)| {
                seen += 1;
                if seen.is_multiple_of(5_000_000) {
                    trainer_progress(&format!("{c}: {seen} of {total}"));
                }
                let n = want.len().max(1);
                if !readable(*a, n) {
                    return false;
                }
                let read = |k: usize| trainer_u32(*a + k * 4).unwrap_or(0xdead_beef);
                let Some(now) = trainer_u32(*a) else { return false };
                let keep = match c {
                    "filteru" => (0..want.len()).all(|k| read(k) == want[k]),
                    "filterchg" => now != *last,
                    "filtersame" => now == *last,
                    "filterinc" => now > *last,
                    _ => now < *last,
                };
                *last = now;
                keep
            });
            let n = cands.len();
            drop(cands);
            format!("left={n}\n{}", trainer_cands(16))
        }
        Some("cands") => trainer_cands(w.get(1).and_then(|s| s.parse().ok()).unwrap_or(64)),
        // `dumpc radius name`: each kept address with the `radius` dwords
        // either side, to `<folder>/name` (u64 address, then the dwords;
        // unreadable ones 0xdeadbeef).
        Some("dumpc") => {
            let radius = w.get(1).and_then(|s| s.parse::<usize>().ok()).unwrap_or(16).min(1024);
            let Some(path) = w.get(2).and_then(|n| folder().map(|f| f.join(n))) else {
                return "usage: dumpc radius name\n".into();
            };
            let regions = trainer_regions();
            let cands = TRAINER_CANDS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
            let mut out = Vec::with_capacity(cands.len() * (8 + (2 * radius + 1) * 4));
            for &(a, _) in &cands {
                out.extend_from_slice(&(a as u64).to_le_bytes());
                for k in 0..=2 * radius {
                    let at = (a + k * 4).wrapping_sub(radius * 4);
                    let ok = regions.iter().any(|&(b, sz, _)| at >= b && at + 4 <= b + sz);
                    let v = if ok { trainer_u32(at).unwrap_or(0xdead_beef) } else { 0xdead_beef };
                    out.extend_from_slice(&v.to_le_bytes());
                }
            }
            match std::fs::write(&path, &out) {
                Ok(()) => format!("dumped {} candidates, radius {radius}\n", cands.len()),
                Err(e) => format!("dump failed: {e}\n"),
            }
        }
        // Script natives on the game's script thread (`crate::natives`).
        Some(c @ ("natives" | "water" | "cam" | "heading" | "every" | "everyclear" | "pos" | "tp" | "time" | "clock" | "pauseclock" | "weather" | "weatherclear" | "freeze" | "ncall" | "has")) => {
            use crate::natives as n;
            let ped = || -> Result<[u64; 2], String> {
                let r = n::call(&[(n::PLAYER_PED_ID, vec![])])?;
                Ok([r[0][0], r[0][1]])
            };
            let int = |i: usize| w.get(i).and_then(|s| s.parse::<i64>().ok());
            let run = || -> Result<String, String> {
                Ok(match c {
                    "natives" => n::status(),
                    "has" => n::has(&w[1..].iter().filter_map(|s| trainer_num(s)).collect::<Vec<_>>()),
                    "cam" => {
                        let p = ped()?;
                        let r = n::call(&[
                            (n::IS_CINEMATIC_IDLE_CAM_RENDERING, vec![]),
                            (n::IS_GAMEPLAY_CAM_RENDERING, vec![]),
                            (n::GET_GAMEPLAY_CAM_ROT, vec![2]),
                            (n::GET_GAMEPLAY_CAM_RELATIVE_HEADING, vec![]),
                            (n::GET_GAMEPLAY_CAM_RELATIVE_PITCH, vec![]),
                            (n::GET_ENTITY_HEADING, vec![p[0], p[1]]),
                        ])?;
                        let fl = |c: &[u64; 4]| f32::from_bits(c[0] as u32);
                        let (rx, ry, rz) = n::vec_of(&r[2]);
                        format!(
                            "cam idle {} gameplay {} rot {rx:.2} {ry:.2} {rz:.2} rel {:.2} {:.2} heading {:.2}\n",
                            r[0][0] as u8, r[1][0] as u8, fl(&r[3]), fl(&r[4]), fl(&r[5])
                        )
                    }
                    "water" => {
                        // At x y z, else at the player.
                        let p = ped()?;
                        let (x, y, z) = match (f(1), f(2), f(3)) {
                            (Some(x), Some(y), Some(z)) => (x, y, z),
                            _ => n::vec_of(&n::call(&[(n::GET_ENTITY_COORDS, vec![p[0], p[1], 0])])?[0]),
                        };
                        let v = n::vcells(x, y, z + 50.0);
                        // The natives write the height through a pointer.
                        let mut heights = Box::new([f32::NAN; 2]);
                        let (a, b) = (heights.as_mut_ptr() as u64, unsafe { heights.as_mut_ptr().add(1) } as u64);
                        let r = n::call(&[
                            (n::GET_WATER_HEIGHT, vec![v[0], v[1], a]),
                            (n::GET_WATER_HEIGHT_NO_WAVES, vec![v[0], v[1], b]),
                            (n::IS_ENTITY_IN_WATER, vec![p[0], p[1]]),
                        ])?;
                        format!(
                            "water at {x:.1} {y:.1}: waves {} {:.3} calm {} {:.3} player in water {}\n",
                            r[0][0] as u8, heights[0], r[1][0] as u8, heights[1], r[2][0] as u8
                        )
                    }
                    "heading" => {
                        let Some(h) = f(1) else { return Err("usage: heading degrees".into()) };
                        let p = ped()?;
                        n::call(&[(n::SET_ENTITY_HEADING, vec![p[0], p[1], n::fcell(h)])])?;
                        format!("heading {h}\n")
                    }
                    "every" => {
                        let Some(id) = w.get(1).and_then(|s| trainer_num(s)) else { return Err("usage: every 0xID cell...".into()) };
                        n::every(Some((id, w[2..].iter().filter_map(|s| trainer_num(s)).collect())))?
                    }
                    "everyclear" => n::every(None)?,
                    "pos" => {
                        let p = ped()?;
                        let r = n::call(&[(n::GET_ENTITY_COORDS, vec![p[0], p[1], 0])])?;
                        let (x, y, z) = n::vec_of(&r[0]);
                        format!("pos {x:.3} {y:.3} {z:.3}\n")
                    }
                    "tp" => {
                        let (Some(x), Some(y), Some(z)) = (f(1), f(2), f(3)) else { return Err("usage: tp x y z".into()) };
                        let p = ped()?;
                        let v = n::vcells(x, y, z);
                        n::call(&[(n::SET_ENTITY_COORDS, vec![p[0], p[1], v[0], v[1], 0, 0, 0, 0, n::fcell(-1.0)])])?;
                        format!("teleported to {x} {y} {z}\n")
                    }
                    "time" => {
                        let (Some(h), m) = (int(1), int(2).unwrap_or(0)) else { return Err("usage: time h [m]".into()) };
                        n::call(&[(n::SET_CLOCK_TIME, vec![h as u64, m as u64, 0, 0])])?;
                        format!("clock set to {h:02}:{m:02}\n")
                    }
                    "clock" => {
                        let r = n::call(&[(n::GET_CLOCK_HOURS, vec![]), (n::GET_CLOCK_MINUTES, vec![])])?;
                        format!("clock {:02}:{:02}\n", r[0][0] as i32, r[1][0] as i32)
                    }
                    "pauseclock" => {
                        let on = int(1).unwrap_or(1) != 0;
                        n::call(&[(n::PAUSE_CLOCK, vec![u64::from(on), 0])])?;
                        format!("clock {}\n", if on { "paused" } else { "running" })
                    }
                    "weather" => {
                        let Some(name) = w.get(1) else { return Err("usage: weather name (sunny, am_clear, highpressure, am_mixed, fog, am_fog, am_heavyrain, am_thunder_storm, hurricane)".into()) };
                        let h = n::joaat(name);
                        n::call(&[(n::SET_WEATHER_TYPE, vec![u64::from(h), 1, 0, 1, n::fcell(0.0), 0, 0])])?;
                        format!("weather {name} ({h:#010x})\n")
                    }
                    "weatherclear" => {
                        n::call(&[(n::CLEAR_WEATHER_TYPE_PERSIST, vec![])])?;
                        "weather back to normal\n".into()
                    }
                    "freeze" => {
                        let on = int(1).unwrap_or(1) != 0;
                        let p = ped()?;
                        n::call(&[(n::FREEZE_ENTITY_POSITION, vec![p[0], p[1], u64::from(on)])])?;
                        format!("player {}\n", if on { "frozen" } else { "free" })
                    }
                    _ => {
                        let Some(id) = w.get(1).and_then(|s| trainer_num(s)) else { return Err("usage: ncall 0xID cell...".into()) };
                        let args: Vec<u64> = w[2..].iter().filter_map(|s| trainer_num(s)).collect();
                        let r = n::call(&[(id, args)])?;
                        format!("ret {:#x} {:#x} {:#x} {:#x}\n", r[0][0], r[0][1], r[0][2], r[0][3])
                    }
                })
            };
            run().unwrap_or_else(|e| format!("error: {e}\n"))
        }
        Some("watchw") => {
            let Some(addr) = w.get(1).and_then(|s| trainer_num(s)) else { return "usage: watchw addr [len] [secs]\n".into() };
            let len = w.get(2).and_then(|s| s.parse().ok()).unwrap_or(4);
            trainer_watchw(addr as usize, len, f(3).unwrap_or(5.0))
        }
        Some("misses") => crate::metal::pages::misses_report(w.get(1) == Some(&"reset")),
        Some("hud") => {
            use std::sync::atomic::Ordering;
            let h = &crate::metal::HUD_HIDDEN;
            match w.get(1).copied() {
                Some("off") => h.store(true, Ordering::Relaxed),
                Some("on") => h.store(false, Ordering::Relaxed),
                None => {}
                Some(_) => return "usage: hud [on|off]\n".into(),
            }
            format!("hud {}\n", if h.load(Ordering::Relaxed) { "off" } else { "on" })
        }
        Some("peek") => {
            let Some(addr) = w.get(1).and_then(|s| trainer_num(s)) else { return "usage: peek addr [n]\n".into() };
            let n = w.get(2).and_then(|s| s.parse::<usize>().ok()).unwrap_or(16).min(1024);
            let addr = addr as usize & !3;
            let ok = trainer_regions().iter().any(|&(b, s, _)| addr >= b && addr + n * 4 <= b + s);
            if !ok {
                return "not readable\n".into();
            }
            let mut s = String::new();
            for i in 0..n {
                let Some(v) = trainer_u32(addr + i * 4) else {
                    s.push_str(&format!("0x{:x}: not readable\n", addr + i * 4));
                    continue;
                };
                s.push_str(&format!("0x{:x}: {v:08x} {}\n", addr + i * 4, f32::from_bits(v)));
            }
            s
        }
        Some(c @ ("pokef" | "pokeu")) => {
            let Some(addr) = w.get(1).and_then(|s| trainer_num(s)) else { return "usage: poke addr v...\n".into() };
            let vals: Option<Vec<u32>> = w[2..]
                .iter()
                .map(|s| if c == "pokef" { s.parse::<f32>().ok().map(f32::to_bits) } else { trainer_num(s).map(|v| v as u32) })
                .collect();
            let Some(vals) = vals else { return "bad value\n".into() };
            let addr = addr as usize & !3;
            let ok = trainer_regions().iter().any(|&(b, s, p)| {
                addr >= b && addr + vals.len() * 4 <= b + s && p & (0x04 | 0x40) != 0
            });
            if !ok {
                return "not writable\n".into();
            }
            // Through the kernel: a page the title freed meanwhile is left
            // alone instead of faulted on.
            let bytes: Vec<u8> = vals.iter().flat_map(|v| v.to_le_bytes()).collect();
            crate::host::write_mapped(addr as *mut u8, bytes.as_ptr(), bytes.len());
            format!("wrote {}\n", vals.len())
        }
        _ => "commands: regions | findf x y z [tol] | findf1 v [tol] | peek addr [n] | pokef addr v.. | pokeu addr v..\n".into(),
    }
}

/// While a census runs: table bases of the asked pipelines' draws and
/// dispatches (`census_base`); the title's descriptor writes into the 64
/// slots from each are logged (`census_slot`) with the Metal submissions so
/// far (`census_submit`), to order them against the work that reads them.
static CENSUS_BASES: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());
static CENSUS_SUBMITS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub(crate) fn census_base(base: u32) {
    let mut bases = CENSUS_BASES.lock().unwrap_or_else(|e| e.into_inner());
    if !bases.contains(&base) {
        bases.push(base);
    }
}

pub(crate) fn census_slot(index: u32, gpu: u64, late: bool) {
    if !CENSUS_ON.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let base = CENSUS_BASES.lock().unwrap_or_else(|e| e.into_inner()).iter().copied().find(|&b| (b..b + 64).contains(&index));
    if let Some(base) = base {
        tracing::info!(
            frame = crate::frame::current(),
            index,
            base,
            gpu = format_args!("{gpu:#x}"),
            late,
            submitted = CENSUS_SUBMITS.load(std::sync::atomic::Ordering::Relaxed),
            "census slot write"
        );
    }
}

/// Census: the title executes the list recorded in `rec`.
pub(crate) fn census_execute(rec: usize) {
    if CENSUS_ON.load(std::sync::atomic::Ordering::Relaxed) {
        tracing::info!(frame = crate::frame::current(), rec = format_args!("{rec:#x}"), "census execute");
    }
}

pub(crate) fn census_submit() {
    let n = CENSUS_SUBMITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
    if CENSUS_ON.load(std::sync::atomic::Ordering::Relaxed) {
        tracing::info!(frame = crate::frame::current(), n, "census submit");
    }
}

/// While a census runs: a direct draw of `pipeline`, logged when one of its
/// shaders is in `MACBOX_CENSUS_DRAWS` (comma-separated hashes).
pub(crate) fn census_draw(pipeline: crate::object::This, what: impl FnOnce() -> String) {
    static WANT: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    if !CENSUS_ON.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let want = WANT.get_or_init(|| {
        std::env::var("MACBOX_CENSUS_DRAWS")
            .unwrap_or_default()
            .split(',')
            .map(|h| h.trim().to_owned())
            .filter(|h| !h.is_empty())
            .collect()
    });
    let asked = CENSUS_WANT.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if want.is_empty() && asked.is_empty() {
        return;
    }
    let key = crate::pipeline::census_key(pipeline);
    if asked.iter().any(|h| h == "all") || want.iter().chain(&asked).any(|h| key.contains(h.as_str())) {
        tracing::info!(what = %what(), pipeline = %key, submitted = CENSUS_SUBMITS.load(std::sync::atomic::Ordering::Relaxed), "census draw");
    }
}

/// Snapshot (`<folder>/snap`, holding a frame count, read at a present):
/// for that many frames, every level of the textures a HiZ build reads and
/// writes, downloaded in stream order where the build's dispatches are
/// recorded (`list::metal`, `snap_*`), and written once the GPU has long
/// run them as `snap/<frame>-<seq>-<label>-L<level>-<w>x<h>-<format>.bin`.
pub(crate) mod snap {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    use crate::metal::texture::MetalTexture;

    static UNTIL: AtomicU64 = AtomicU64::new(0);
    static SEQ: AtomicU64 = AtomicU64::new(0);
    /// (frame recorded, file names and byte ranges, buffer).
    #[allow(clippy::type_complexity)]
    static PENDING: std::sync::Mutex<Vec<(u64, Vec<(String, usize, usize)>, crate::metal::SharedBuffer)>> =
        std::sync::Mutex::new(Vec::new());

    /// Every render target seen, for `texture`.
    static SEEN: std::sync::Mutex<Vec<std::sync::Weak<MetalTexture>>> = std::sync::Mutex::new(Vec::new());

    pub(crate) fn seen(t: &Arc<MetalTexture>) {
        let mut v = SEEN.lock().unwrap_or_else(|e| e.into_inner());
        if v.iter().any(|w| std::ptr::eq(w.as_ptr(), Arc::as_ptr(t))) {
            return;
        }
        if v.len() >= 4096 {
            v.retain(|w| w.strong_count() > 0);
        }
        v.push(Arc::downgrade(t));
    }

    pub(crate) fn armed() -> bool {
        crate::frame::current() < UNTIL.load(Ordering::Relaxed)
    }

    /// A texture a slot shows, by its handle: a depth slot's, a UAV's or a
    /// target's.
    pub(crate) fn texture(handle: u64) -> Option<Arc<MetalTexture>> {
        let uavs = super::METAL_UAVS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(t) = uavs.iter().filter_map(std::sync::Weak::upgrade).find(|t| t.handle == handle) {
            return Some(t);
        }
        drop(uavs);
        if let Some(t) = SEEN.lock().unwrap_or_else(|e| e.into_inner()).iter().filter_map(std::sync::Weak::upgrade).find(|t| t.handle == handle) {
            return Some(t);
        }
        let targets = super::METAL_TARGETS.lock().unwrap_or_else(|e| e.into_inner());
        targets.iter().find(|(t, _)| t.handle == handle).map(|(t, _)| t.clone())
    }

    /// Records downloads of every level of `t` into `stream`, between barriers.
    pub(crate) fn download(stream: &mut crate::metal::Stream, label: &str, t: &MetalTexture) {
        let Some(m) = crate::metal::metal() else { return };
        let texel = match t.format {
            252 | 260 => 4,
            f => match super::metal_texel(f) {
                Some(n) => n,
                None => {
                    tracing::warn!(label, format = t.format, "snap: a format it cannot save");
                    return;
                }
            },
        };
        let frame = crate::frame::current();
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let mut parts = Vec::new();
        let mut total = 0u64;
        for level in 0..t.mips.max(1) {
            let (w, h) = ((t.width >> level).max(1), (t.height >> level).max(1));
            let row = (u64::from(w) * texel).next_multiple_of(256);
            parts.push((level, w, h, row, total));
            total += row * u64::from(h);
        }
        let Some(b) = m.new_buffer_unzeroed(total as usize) else { return };
        stream.barrier();
        let mut names = Vec::new();
        for &(level, w, h, row, at) in &parts {
            stream.download(t.handle, level, 0, [0; 3], [w, h, 1], b.handle, at, row, row * u64::from(h));
            // Rows packed to `w * texel` when written.
            names.push((format!("{frame}-{seq}-{label}-t{:x}-L{level}-{w}x{h}-{}", t.handle, t.format), at as usize, (row * u64::from(h)) as usize));
        }
        stream.barrier();
        tracing::info!(frame, seq, label, w = t.width, h = t.height, mips = t.mips, format = t.format, "snap: downloads recorded");
        let mut names_rows = Vec::new();
        for ((name, at, len), &(_, w, _, row, _)) in names.into_iter().zip(&parts) {
            names_rows.push((format!("{name}|{row}|{}", u64::from(w) * texel), at, len));
        }
        PENDING.lock().unwrap_or_else(|e| e.into_inner()).push((frame, names_rows, b));
    }

    /// Records a copy of title memory `va..va + len` into `stream`, between barriers.
    pub(crate) fn download_buffer(stream: &mut crate::metal::Stream, label: &str, va: u64, len: u64) {
        let Some(m) = crate::metal::metal() else { return };
        // `va`: a Metal GPU address, as heap entries hold.
        let Some((handle, offset, left)) = crate::metal::memory::place_of_gpu(va) else {
            tracing::warn!(label, va = format_args!("{va:#x}"), len, "snap: memory not mapped");
            return;
        };
        let len = len.min(left);
        let Some(b) = m.new_buffer_unzeroed(len as usize) else { return };
        stream.barrier();
        stream.copy((handle, offset), (b.handle, 0), len);
        stream.barrier();
        let frame = crate::frame::current();
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let name = format!("{frame}-{seq}-{label}-v{va:x}-{len}|{len}|{len}");
        PENDING.lock().unwrap_or_else(|e| e.into_inner()).push((frame, vec![(name, 0, len as usize)], b));
    }

    /// At the present of `frame`: arms a snapshot asked for; writes the
    /// downloads of frames long run.
    pub(crate) fn present(frame: u64) {
        if let Some(request) = super::folder().map(|f| f.join("snap"))
            && request.is_file()
        {
            let n: u64 = std::fs::read_to_string(&request).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(6);
            if std::fs::remove_file(&request).is_ok() {
                UNTIL.store(frame + 1 + n, Ordering::Relaxed);
                tracing::info!(frame, n, "snap: armed");
            }
        }
        let done: Vec<_> = {
            let mut p = PENDING.lock().unwrap_or_else(|e| e.into_inner());
            let (done, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut *p).into_iter().partition(|(f, ..)| f + 8 <= frame);
            *p = keep;
            done
        };
        let (Some(dir), Some(m)) = (super::folder().map(|f| f.join("snap")), crate::metal::metal()) else { return };
        for (_, names, b) in done {
            let _ = std::fs::create_dir_all(&dir);
            for (spec, at, len) in names {
                let mut it = spec.split('|');
                let (name, row, packed) = (it.next().unwrap_or_default(), it.next().and_then(|s| s.parse::<usize>().ok()).unwrap_or(1), it.next().and_then(|s| s.parse::<usize>().ok()).unwrap_or(1));
                // SAFETY: the GPU ran these downloads frames ago; `at + len` lies in the buffer.
                let bytes = unsafe { std::slice::from_raw_parts((b.cpu + at) as *const u8, len) };
                let mut out = Vec::with_capacity(len / row * packed);
                for r in bytes.chunks(row) {
                    out.extend_from_slice(&r[..packed.min(r.len())]);
                }
                let _ = std::fs::write(dir.join(format!("{name}.bin")), out);
            }
            m.release(b.handle);
            tracing::info!(frame, "snap: written");
        }
    }
}
