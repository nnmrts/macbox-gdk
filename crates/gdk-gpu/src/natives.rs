//! Trainer: calls the title's script natives from the `cmd` channel
//! (`crate::capture::trainer_run`), for deterministic tests (teleport,
//! clock, weather). Diagnostics builds only.
//!
//! After ViceHook (github.com/0x000NULL/vicehook, MIT), which documents the
//! layout this relies on for the Xbox Series build:
//! - Every native handler opens with `cmp dword [rcx+10h], 0` (the argument
//!   count) and a `js` to a cold block that, for a negative count, writes
//!   the handler's 64-bit id with `mov r64, imm64`. Reading that id back
//!   binds natives without any table address.
//! - A handler takes one `NativeContext` (arguments, results, their counts
//!   in 64-bit cells).
//! - Natives must run on a game script thread. Nearly every game script
//!   calls `PLAYER_PED_ID` each frame, so a detour on its handler runs the
//!   queued calls there.
//!
//! No code of ViceHook is used. The ids below are from the title's native
//! database by the ScriptHook VI contributors
//! (github.com/modpapi/scripthook-vi, `nativedb/db/1794606036`, commit
//! 505c54a), licensed CC BY 4.0
//! (creativecommons.org/licenses/by/4.0/), as ViceHook ships it in
//! `data/natives-1794606036.json`. See docs/provenance.md.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::{Mutex, OnceLock};

/// A handler's one argument.
#[repr(C)]
pub(crate) struct NativeContext {
    args: *mut u64,
    ret: *mut u64,
    argc: i32,
    retc: i32,
}

type Handler = unsafe extern "win64" fn(*mut NativeContext);

pub(crate) const PLAYER_PED_ID: u64 = 0x6471_F11F_F69D_8A77;
pub(crate) const GET_ENTITY_COORDS: u64 = 0x6C66_0BB2_5792_A0F9;
pub(crate) const SET_ENTITY_COORDS: u64 = 0xF9F5_FD94_F97B_C258;
pub(crate) const FREEZE_ENTITY_POSITION: u64 = 0x294E_68AB_8261_0485;
pub(crate) const SET_CLOCK_TIME: u64 = 0x04D2_1127_C5AD_3A60;
pub(crate) const PAUSE_CLOCK: u64 = 0x6D40_C881_B2E5_A6F3;
pub(crate) const SET_ENTITY_HEADING: u64 = 0xBA3B_9AE4_30D4_63F9;
pub(crate) const GET_ENTITY_HEADING: u64 = 0x91D0_AAF8_3DCF_226A;
pub(crate) const IS_CINEMATIC_IDLE_CAM_RENDERING: u64 = 0xE140_157F_368C_1995;
pub(crate) const IS_GAMEPLAY_CAM_RENDERING: u64 = 0xB7CB_1BED_799F_158E;
pub(crate) const GET_GAMEPLAY_CAM_ROT: u64 = 0xA7D6_A859_FDAD_2D4A;
pub(crate) const GET_GAMEPLAY_CAM_RELATIVE_HEADING: u64 = 0xFB76_6755_3B54_0AC9;
pub(crate) const GET_GAMEPLAY_CAM_RELATIVE_PITCH: u64 = 0x57FC_07D8_6655_2144;
pub(crate) const GET_WATER_HEIGHT: u64 = 0xD77E_C096_0357_4DC0;
pub(crate) const GET_WATER_HEIGHT_NO_WAVES: u64 = 0x5D9D_3FC0_230C_96F5;
pub(crate) const IS_ENTITY_IN_WATER: u64 = 0x53BB_98DC_221A_3EDA;
pub(crate) const GET_CLOCK_HOURS: u64 = 0x3D4E_6E66_37D3_0DF7;
pub(crate) const GET_CLOCK_MINUTES: u64 = 0x47DC_2440_B1E9_DDCE;
pub(crate) const SET_WEATHER_TYPE: u64 = 0x01F6_A4A5_A6E8_B0E5;
pub(crate) const CLEAR_WEATHER_TYPE_PERSIST: u64 = 0xECE1_B516_27A2_01A3;

/// The title image: base and size.
static IMAGE: OnceLock<Option<(usize, usize)>> = OnceLock::new();
/// Native id -> handler.
static NATIVES: OnceLock<HashMap<u64, usize>> = OnceLock::new();

/// The largest module of 64 MiB or more: the title image the loader mapped.
fn image() -> Option<(usize, usize)> {
    *IMAGE.get_or_init(|| {
        use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, MODULEENTRY32W, Module32FirstW, Module32NextW, TH32CS_SNAPMODULE,
        };
        // SAFETY: a snapshot of this process's modules, walked and closed.
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE, 0);
            if snap == INVALID_HANDLE_VALUE {
                return None;
            }
            let mut e: MODULEENTRY32W = std::mem::zeroed();
            e.dwSize = std::mem::size_of::<MODULEENTRY32W>() as u32;
            let mut best: Option<(usize, usize)> = None;
            let mut ok = Module32FirstW(snap, &mut e) != 0;
            while ok {
                let size = e.modBaseSize as usize;
                if size >= 64 << 20 && best.is_none_or(|b| size > b.1) {
                    best = Some((e.modBaseAddr as usize, size));
                }
                ok = Module32NextW(snap, &mut e) != 0;
            }
            CloseHandle(snap);
            best
        }
    })
}

/// Reads a `T` at `base + at` (inside the image).
///
/// # Safety
/// `base + at .. + size_of::<T>()` must be mapped.
unsafe fn read<T: Copy>(base: usize, at: usize) -> T {
    // SAFETY: as the caller promises.
    unsafe { std::ptr::read_unaligned((base + at) as *const T) }
}

/// Binds every native handler by the id its cold block writes.
fn natives() -> &'static HashMap<u64, usize> {
    NATIVES.get_or_init(|| {
        let mut out = HashMap::new();
        let Some((base, size)) = image() else { return out };
        // SAFETY: the image's headers and sections are mapped; every read
        // is checked against the image's size first.
        unsafe {
            let nt = read::<u32>(base, 0x3c) as usize;
            if nt + 0x108 > size || read::<u32>(base, nt) != 0x4550 {
                return out;
            }
            let sections = read::<u16>(base, nt + 6) as usize;
            let opt = nt + 24;
            let opt_size = read::<u16>(base, nt + 20) as usize;
            // Data directory 3: exception (RUNTIME_FUNCTION entries).
            let (pdata, pdata_len) = (read::<u32>(base, opt + 112 + 3 * 8) as usize, read::<u32>(base, opt + 112 + 3 * 8 + 4) as usize);
            let mut text = (0usize, 0usize);
            for s in 0..sections {
                let h = opt + opt_size + s * 40;
                if read::<[u8; 6]>(base, h) == *b".text\0" {
                    let va = read::<u32>(base, h + 12) as usize;
                    text = (va, va + read::<u32>(base, h + 8) as usize);
                }
            }
            if text.1 == 0 || pdata + pdata_len > size {
                return out;
            }
            let mut seen: HashMap<u64, u32> = HashMap::new();
            for i in 0..pdata_len / 12 {
                let begin = read::<u32>(base, pdata + i * 12) as usize;
                let end = read::<u32>(base, pdata + i * 12 + 4) as usize;
                if begin < text.0 || end > text.1 || end < begin + 0x10 {
                    continue;
                }
                let f = |k: usize| read::<u8>(base, begin + k);
                let len = (end - begin).min(0x50);
                let Some(o) = (0..len.saturating_sub(3)).find(|&o| f(o) == 0x83 && f(o + 1) == 0x79 && f(o + 2) == 0x10 && f(o + 3) == 0) else {
                    continue;
                };
                let mut target = None;
                for k in o + 4..(o + 16).min(end - begin - 6) {
                    if f(k) == 0x78 {
                        target = Some((begin + k + 2).wrapping_add_signed(f(k + 1) as i8 as isize));
                        break;
                    }
                    if f(k) == 0x0f && f(k + 1) == 0x88 {
                        target = Some((begin + k + 6).wrapping_add_signed(read::<i32>(base, begin + k + 2) as isize));
                        break;
                    }
                }
                let Some(t) = target.filter(|&t| t >= text.0 && t + 24 <= text.1) else { continue };
                for k in 0..14 {
                    let (rex, op) = (read::<u8>(base, t + k), read::<u8>(base, t + k + 1));
                    if (rex == 0x48 || rex == 0x49) && (0xb8..=0xbf).contains(&op) {
                        let id = read::<u64>(base, t + k + 2);
                        let n = seen.entry(id).or_default();
                        *n += 1;
                        if *n == 1 {
                            out.insert(id, base + begin);
                        } else {
                            out.remove(&id);
                        }
                        break;
                    }
                }
            }
        }
        out
    })
}

/// A queued call: id, argument cells; filled in with result cells.
struct Call {
    id: u64,
    args: Vec<u64>,
    ret: Option<[u64; 4]>,
}

static QUEUE: Mutex<Vec<Call>> = Mutex::new(Vec::new());
static PENDING: AtomicBool = AtomicBool::new(false);
static IN_HOOK: AtomicBool = AtomicBool::new(false);
static HOOKS_SEEN: AtomicUsize = AtomicUsize::new(0);

/// Runs on the game's script thread, before `PLAYER_PED_ID`'s own code.
unsafe extern "win64" fn on_player_ped_id(ctx: *mut NativeContext) {
    HOOKS_SEEN.fetch_add(1, SeqCst);
    let every = EVERY_ON.load(SeqCst);
    // SAFETY: the game passes its context.
    if (!PENDING.load(SeqCst) && !every) || unsafe { (*ctx).argc } < 0 || IN_HOOK.swap(true, SeqCst) {
        return;
    }
    // The calls repeated every tick, at most every 4 ms (scripts call
    // `PLAYER_PED_ID` many times a frame).
    if every {
        let now = START.get_or_init(std::time::Instant::now).elapsed().as_micros() as usize;
        if now.saturating_sub(EVERY_LAST.load(SeqCst)) >= 4000 {
            EVERY_LAST.store(now, SeqCst);
            if let Ok(mut list) = EVERY.try_lock() {
                for (id, args) in list.iter_mut() {
                    let mut ret = [0u64; 4];
                    // SAFETY: as below.
                    unsafe { invoke(*id, args, &mut ret) };
                }
            }
        }
    }
    if PENDING.load(SeqCst)
        && let Ok(mut q) = QUEUE.try_lock()
    {
        for call in q.iter_mut().filter(|c| c.ret.is_none()) {
            let mut ret = [0u64; 4];
            // SAFETY: on a game script thread, inside its native call.
            unsafe { invoke(call.id, &mut call.args, &mut ret) };
            call.ret = Some(ret);
        }
        PENDING.store(false, SeqCst);
    }
    IN_HOOK.store(false, SeqCst);
}

/// Calls the handler of native `id` with `args`, results into `ret`.
///
/// # Safety
/// On a game script thread.
unsafe fn invoke(id: u64, args: &mut [u64], ret: &mut [u64; 4]) {
    if let Some(&h) = natives().get(&id) {
        let mut c = NativeContext { args: args.as_mut_ptr(), ret: ret.as_mut_ptr(), argc: args.len() as i32, retc: 4 };
        // SAFETY: a handler of the title's, with a context as it takes one,
        // on a game script thread (the caller's promise).
        unsafe { std::mem::transmute::<usize, Handler>(h)(&mut c) };
    }
}

/// Calls made on every tick (`every`), as ViceHook keeps its toggles.
static EVERY: Mutex<Vec<(u64, Vec<u64>)>> = Mutex::new(Vec::new());
static EVERY_ON: AtomicBool = AtomicBool::new(false);
static EVERY_LAST: AtomicUsize = AtomicUsize::new(0);
static START: OnceLock<std::time::Instant> = OnceLock::new();

/// Adds a call made on every tick; `None` clears them. The list after.
pub(crate) fn every(call: Option<(u64, Vec<u64>)>) -> Result<String, String> {
    hook()?;
    let mut list = EVERY.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    match call {
        Some((id, _)) if !natives().contains_key(&id) => return Err(format!("native {id:#018x} not in this build")),
        Some(c) => list.push(c),
        None => list.clear(),
    }
    EVERY_ON.store(!list.is_empty(), SeqCst);
    Ok(list.iter().map(|(id, a)| format!("every {id:#018x} {a:x?}\n")).collect::<String>() + &format!("{} every tick\n", list.len()))
}

/// Installs the detour on `PLAYER_PED_ID`'s handler, once: a `jmp rel32`
/// over its first instructions to a stub near the image that calls
/// [`on_player_ped_id`], then runs those instructions and jumps back.
fn hook() -> Result<(), String> {
    static DONE: OnceLock<Result<(), String>> = OnceLock::new();
    DONE.get_or_init(|| {
        use windows_sys::Win32::System::Memory::{
            MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc, VirtualProtect,
        };
        let (base, _) = image().ok_or("no title image")?;
        let f = *natives().get(&PLAYER_PED_ID).ok_or("PLAYER_PED_ID not bound")?;
        // SAFETY: the handler's first bytes, inside the image.
        let head: [u8; 16] = unsafe { std::ptr::read(f as *const [u8; 16]) };
        // Whole instructions from the start until at least 5 bytes, from a
        // set that runs the same anywhere, a `js` relocated.
        let mut moved: Vec<u8> = Vec::new();
        let mut len = 0usize;
        while len < 5 {
            let b = &head[len..];
            let n = match b {
                [0x50..=0x57, ..] => 1,
                [0x40 | 0x41, 0x50..=0x57, ..] => 2,
                [0x48, 0x83, 0xec, _, ..] | [0x83, 0x79, 0x10, 0x00, ..] => 4,
                [0x48, 0x89, 0x44 | 0x4c | 0x54 | 0x5c | 0x6c | 0x74 | 0x7c, 0x24, _, ..] => 5,
                [0x48, 0x81, 0xec, ..] => 7,
                [0x78, d, ..] => {
                    let target = (f + len + 2).wrapping_add_signed(*d as i8 as isize);
                    moved.extend([0x79, 0x0c, 0x48, 0xb8]); // jns +12 ; mov rax, target
                    moved.extend((target as u64).to_le_bytes());
                    moved.extend([0xff, 0xe0]); // jmp rax
                    len += 2;
                    continue;
                }
                [0x0f, 0x88, d0, d1, d2, d3, ..] => {
                    let target = (f + len + 6).wrapping_add_signed(i32::from_le_bytes([*d0, *d1, *d2, *d3]) as isize);
                    moved.extend([0x79, 0x0c, 0x48, 0xb8]);
                    moved.extend((target as u64).to_le_bytes());
                    moved.extend([0xff, 0xe0]);
                    len += 6;
                    continue;
                }
                _ => return Err(format!("unexpected prologue {head:02x?} at byte {len}")),
            };
            moved.extend(&b[..n]);
            len += n;
        }
        // A stub within 2 GiB below the image.
        let mut stub = std::ptr::null_mut::<u8>();
        let mut at = base.saturating_sub(1 << 20) & !0xffff;
        while stub.is_null() && base - at < 1 << 30 {
            // SAFETY: asks for free memory at a hint; null when taken.
            stub = unsafe { VirtualAlloc(at as *const _, 4096, MEM_RESERVE | MEM_COMMIT, PAGE_EXECUTE_READWRITE) }.cast();
            at -= 0x10000;
        }
        if stub.is_null() {
            return Err("no memory near the image for the stub".into());
        }
        let mut code: Vec<u8> = Vec::new();
        code.push(0x51); // push rcx
        code.extend([0x48, 0x83, 0xec, 0x20]); // sub rsp, 32
        code.extend([0x48, 0xb8]); // mov rax, imm64
        code.extend((on_player_ped_id as *const () as usize as u64).to_le_bytes());
        code.extend([0xff, 0xd0]); // call rax
        code.extend([0x48, 0x83, 0xc4, 0x20]); // add rsp, 32
        code.push(0x59); // pop rcx
        code.extend(&moved); // the handler's first instructions
        code.extend([0x48, 0xb8]); // mov rax, f + len
        code.extend(((f + len) as u64).to_le_bytes());
        code.extend([0xff, 0xe0]); // jmp rax
        // SAFETY: our fresh page.
        unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), stub, code.len()) };
        let rel = (stub as isize) - (f as isize + 5);
        let rel = i32::try_from(rel).map_err(|_| "stub too far from the handler")?;
        // The first 8 bytes in one store: the jump, nops over the rest of
        // the replaced instructions, the bytes after them as they were.
        let mut patch = [0x90u8; 8];
        patch[0] = 0xe9;
        patch[1..5].copy_from_slice(&rel.to_le_bytes());
        if len < 8 {
            patch[len..].copy_from_slice(&head[len..8]);
        }
        let mut old = 0;
        // SAFETY: the handler's first page(s), writable for the store and
        // put back; an aligned 8-byte store, so a thread entering the
        // handler meanwhile sees the old bytes or the new ones.
        unsafe {
            if VirtualProtect(f as *const _, 16, PAGE_EXECUTE_READWRITE, &mut old) == 0 {
                return Err("cannot unprotect the handler".into());
            }
            std::ptr::write_volatile(f as *mut u64, u64::from_le_bytes(patch));
            if len > 8 {
                std::ptr::write_volatile((f + 8) as *mut u16, 0x9090);
            }
            VirtualProtect(f as *const _, 16, old, &mut old);
        }
        Ok(())
    })
    .clone()
}

/// Calls the natives `calls` (id, argument cells) in order on the game's
/// script thread; their result cells, or why not.
pub(crate) fn call(calls: &[(u64, Vec<u64>)]) -> Result<Vec<[u64; 4]>, String> {
    hook()?;
    if let Some((id, _)) = calls.iter().find(|(id, _)| !natives().contains_key(id)) {
        return Err(format!("native {id:#018x} not in this build"));
    }
    {
        let mut q = QUEUE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        q.clear();
        q.extend(calls.iter().map(|(id, args)| Call { id: *id, args: args.clone(), ret: None }));
    }
    PENDING.store(true, SeqCst);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while PENDING.load(SeqCst) {
        if std::time::Instant::now() > until {
            PENDING.store(false, SeqCst);
            return Err(format!("no script tick in 5 s (hook entered {} times)", HOOKS_SEEN.load(SeqCst)));
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let q = QUEUE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    Ok(q.iter().map(|c| c.ret.unwrap_or_default()).collect())
}

/// How many natives are bound, and the image.
pub(crate) fn status() -> String {
    match image() {
        Some((b, s)) => format!("image {b:#x} ({} MiB), natives bound {}\n", s >> 20, natives().len()),
        None => "no title image found\n".into(),
    }
}

/// Which of `ids` this build binds, without calling them: `has <id> 0|1`
/// per id.
pub(crate) fn has(ids: &[u64]) -> String {
    ids.iter().map(|id| format!("has {id:#018x} {}\n", u8::from(natives().contains_key(id)))).collect()
}

/// The game's 32-bit name hash (Jenkins one-at-a-time, lower case).
pub(crate) fn joaat(s: &str) -> u32 {
    let mut h: u32 = 0;
    for b in s.bytes() {
        h = h.wrapping_add(u32::from(b.to_ascii_lowercase()));
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

/// A float as an argument cell.
pub(crate) fn fcell(v: f32) -> u64 {
    u64::from(v.to_bits())
}

/// A vector as its two argument cells (x, y | z, 0).
pub(crate) fn vcells(x: f32, y: f32, z: f32) -> [u64; 2] {
    [u64::from(x.to_bits()) | u64::from(y.to_bits()) << 32, u64::from(z.to_bits())]
}

/// A vector from result cells.
pub(crate) fn vec_of(r: &[u64; 4]) -> (f32, f32, f32) {
    (f32::from_bits(r[0] as u32), f32::from_bits((r[0] >> 32) as u32), f32::from_bits(r[1] as u32))
}
