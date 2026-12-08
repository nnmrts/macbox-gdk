//! Direct HID support for PlayStation 5 DualSense and DualSense Edge
//! controllers.
//!
//! Both native Windows and Wine's macOS HID bus (`winebus.sys`, which prefers
//! raw HID over SDL for DualSense) expose PS5 controllers as raw HID gamepads
//! rather than XInput devices. Reading their USB (`0x01`, 64 bytes) and
//! Bluetooth (`0x01` simple / `0x31` extended, 10 or 78 bytes) reports here
//! lets PS5 gamepads work out of the box alongside XInput controllers, with
//! asynchronous rumble output reports (`0x02` USB / `0x31` Bluetooth).

use super::{
    A, B, DOWN, LEFT, LEFT_SHOULDER, LEFT_STICK, MENU, RIGHT, RIGHT_SHOULDER, RIGHT_STICK, UP,
    VIEW, X, Y, PadState, SONY_VENDOR_ID, DUALSENSE_PRODUCT_ID, DUALSENSE_EDGE_PRODUCT_ID,
};

/// HID Generic Desktop usage page and Game Pad usage ID.
const USAGE_PAGE_GENERIC_DESKTOP: u16 = 0x01;
const USAGE_GAMEPAD: u16 = 0x05;

const REPORT_ID_INPUT_STANDARD: u8 = 0x01;
const REPORT_ID_INPUT_BT_FULL: u8 = 0x31;
const REPORT_ID_OUTPUT_USB: u8 = 0x02;
const REPORT_ID_OUTPUT_BT: u8 = 0x31;

/// USB input report length (bytes).
const USB_INPUT_LEN: u16 = 64;
/// Bluetooth simple input report length (bytes).
const BT_SIMPLE_INPUT_LEN: u16 = 10;
/// Bluetooth full/padded input report length (bytes).
const BT_FULL_INPUT_LEN: u16 = 78;

/// Minimum USB rumble output report length (bytes).
const USB_OUTPUT_LEN: usize = 48;
/// Bluetooth rumble output report length (bytes, including 4-byte CRC-32).
const BT_OUTPUT_LEN: usize = 78;

/// Transport inferred from the DualSense HID descriptor capabilities.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Transport {
    Usb,
    Bluetooth,
}

/// Returns `true` for PlayStation 5 DualSense and DualSense Edge controllers.
pub(super) fn is_dualsense(vendor: u16, product: u16) -> bool {
    vendor == SONY_VENDOR_ID && matches!(product, DUALSENSE_PRODUCT_ID | DUALSENSE_EDGE_PRODUCT_ID)
}

/// Filters for raw DualSense HID gamepad interfaces and classifies transport.
///
/// Rejects audio/vendor collections and XInput-mapped virtual HID gamepads
/// (e.g. Wine's 16-byte SDL gamepad descriptor when `DisableHidraw=1` is set).
pub(super) fn classify_caps(
    usage_page: u16,
    usage: u16,
    input_report_len: u16,
) -> Option<Transport> {
    if usage_page != USAGE_PAGE_GENERIC_DESKTOP || usage != USAGE_GAMEPAD {
        return None;
    }
    match input_report_len {
        USB_INPUT_LEN => Some(Transport::Usb),
        BT_FULL_INPUT_LEN | BT_SIMPLE_INPUT_LEN => Some(Transport::Bluetooth),
        _ => None,
    }
}

/// Returns `true` when a HID device interface path belongs to an XInput-mapped
/// controller (`IG_xx`) that `XInputGetState` already owns.
pub(super) fn is_xinput_mapped_path(path: &str) -> bool {
    path.to_ascii_lowercase().contains("ig_")
}

/// Normalizes an unsigned 8-bit DualSense X axis (`0` left, `128` center,
/// `255` right) into `[-1.0, 1.0]`.
fn stick_x(value: u8) -> f32 {
    ((f32::from(value) - 128.0) / 127.0).clamp(-1.0, 1.0)
}

/// Normalizes an unsigned 8-bit DualSense Y axis (`0` up, `128` center,
/// `255` down) into `[-1.0, 1.0]` with up positive (Xbox GameInput convention).
fn stick_y(value: u8) -> f32 {
    ((128.0 - f32::from(value)) / 127.0).clamp(-1.0, 1.0)
}

/// Decodes DualSense stick, trigger, and button bytes into a console `PadState`.
#[allow(clippy::too_many_arguments)]
fn decode_fields(
    lx: u8,
    ly: u8,
    rx: u8,
    ry: u8,
    lt: u8,
    rt: u8,
    btn0: u8,
    btn1: u8,
    btn2: u8,
) -> PadState {
    let mut buttons = 0u32;

    // D-pad hat switch in the low nibble of btn0 (0 = N clockwise to 7 = NW).
    buttons |= match btn0 & 0x0F {
        0 => UP,
        1 => UP | RIGHT,
        2 => RIGHT,
        3 => RIGHT | DOWN,
        4 => DOWN,
        5 => DOWN | LEFT,
        6 => LEFT,
        7 => LEFT | UP,
        _ => 0,
    };

    // Face buttons in the high nibble of btn0: Square, Cross, Circle, Triangle.
    if btn0 & 0x10 != 0 {
        buttons |= X;
    }
    if btn0 & 0x20 != 0 {
        buttons |= A;
    }
    if btn0 & 0x40 != 0 {
        buttons |= B;
    }
    if btn0 & 0x80 != 0 {
        buttons |= Y;
    }

    // Shoulders, menu/view, and stick clicks in btn1.
    if btn1 & 0x01 != 0 {
        buttons |= LEFT_SHOULDER;
    }
    if btn1 & 0x02 != 0 {
        buttons |= RIGHT_SHOULDER;
    }
    if btn1 & 0x10 != 0 {
        buttons |= VIEW;
    }
    if btn1 & 0x20 != 0 {
        buttons |= MENU;
    }
    if btn1 & 0x40 != 0 {
        buttons |= LEFT_STICK;
    }
    if btn1 & 0x80 != 0 {
        buttons |= RIGHT_STICK;
    }

    // Touchpad click also acts as View (common PlayStation-to-Xbox mapping).
    if btn2 & 0x02 != 0 {
        buttons |= VIEW;
    }

    // Fall back to digital L2/R2 bits if analog bytes read zero while pressed.
    let left_trigger = if lt == 0 && (btn1 & 0x04) != 0 {
        1.0
    } else {
        f32::from(lt) / 255.0
    };
    let right_trigger = if rt == 0 && (btn1 & 0x08) != 0 {
        1.0
    } else {
        f32::from(rt) / 255.0
    };

    PadState {
        buttons,
        left_trigger,
        right_trigger,
        left_x: stick_x(lx),
        left_y: stick_y(ly),
        right_x: stick_x(rx),
        right_y: stick_y(ry),
    }
}

/// Parses a raw DualSense HID input report (USB `0x01`, Bluetooth simple `0x01`,
/// or Bluetooth extended `0x31`) into a [`PadState`].
pub(super) fn parse_report(report: &[u8], transport: Transport) -> Option<PadState> {
    let &id = report.first()?;
    match id {
        REPORT_ID_INPUT_STANDARD => {
            // USB full report: 64 bytes (or any non-10/non-78 >=11 byte USB report).
            // Bluetooth simple report: 10 bytes, or 78 bytes zero-padded by HID class.
            let is_usb_layout = transport == Transport::Usb
                && report.len() >= 11
                && report.len() != usize::from(BT_SIMPLE_INPUT_LEN)
                && report.len() != usize::from(BT_FULL_INPUT_LEN);
            if is_usb_layout {
                Some(decode_fields(
                    report[1], report[2], report[3], report[4], report[5], report[6], report[8],
                    report[9], report[10],
                ))
            } else if report.len() >= usize::from(BT_SIMPLE_INPUT_LEN) {
                Some(decode_fields(
                    report[1], report[2], report[3], report[4], report[8], report[9], report[5],
                    report[6], report[7],
                ))
            } else {
                None
            }
        }
        REPORT_ID_INPUT_BT_FULL if report.len() >= 12 => Some(decode_fields(
            report[2], report[3], report[4], report[5], report[6], report[7], report[9],
            report[10], report[11],
        )),
        _ => None,
    }
}

/// IEEE 802.3 CRC-32 over the Bluetooth HID output seed (`0xA2`) and `payload`.
fn crc32_bt_output(payload: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in std::iter::once(&0xA2u8).chain(payload.iter()) {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// Builds a DualSense rumble output report for `transport`.
///
/// `low` drives the left (heavy) motor and `high` drives the right (light)
/// motor, matching XInput / GameInput conventions.
pub(super) fn build_rumble_report(
    transport: Transport,
    output_len: usize,
    low: u16,
    high: u16,
) -> Vec<u8> {
    let left = (low >> 8) as u8;
    let right = (high >> 8) as u8;
    match transport {
        Transport::Usb => {
            let mut buf = vec![0u8; output_len.max(USB_OUTPUT_LEN)];
            buf[0] = REPORT_ID_OUTPUT_USB;
            // Bit 0: compatible rumble emulation, Bit 1: disable audio haptics.
            buf[1] = 0x03;
            buf[3] = right;
            buf[4] = left;
            buf
        }
        Transport::Bluetooth => {
            let mut buf = vec![0u8; output_len.max(BT_OUTPUT_LEN)];
            buf[0] = REPORT_ID_OUTPUT_BT;
            buf[1] = 0x02;
            buf[2] = 0x03;
            buf[4] = right;
            buf[5] = left;
            let crc = crc32_bt_output(&buf[..74]);
            buf[74..78].copy_from_slice(&crc.to_le_bytes());
            buf
        }
    }
}

#[cfg(windows)]
pub(super) use win::DualSensePool;

/// Whether a DualSense or DualSense Edge is connected now (for the button
/// prompts' style, chosen once at start).
#[cfg(windows)]
pub(crate) fn playstation_pad_present() -> bool {
    !win::enumerate_candidates().is_empty()
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::{Duration, Instant};

    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
        DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, HDEVINFO, SP_DEVICE_INTERFACE_DATA,
        SP_DEVICE_INTERFACE_DETAIL_DATA_W, SetupDiDestroyDeviceInfoList,
        SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW, SetupDiGetDeviceInterfaceDetailW,
    };
    use windows_sys::Win32::Devices::HumanInterfaceDevice::{
        HIDD_ATTRIBUTES, HIDP_CAPS, HIDP_STATUS_SUCCESS, HidD_FreePreparsedData,
        HidD_GetAttributes, HidD_GetHidGuid, HidD_GetPreparsedData, HidP_GetCaps,
        PHIDP_PREPARSED_DATA,
    };
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_IO_PENDING, GENERIC_READ, GENERIC_WRITE, GetLastError, HANDLE,
        INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_NO_BUFFERING, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ,
        FILE_SHARE_WRITE, OPEN_EXISTING, ReadFile, WriteFile,
    };
    use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
    use windows_sys::Win32::System::Threading::{
        CreateEventW, INFINITE, ResetEvent, SetEvent, WaitForMultipleObjects,
    };
    use windows_sys::core::GUID;

    use super::*;
    use crate::modules::gameinput::PADS;

    /// How often to scan HID interfaces for newly attached DualSense pads when
    /// at least one host slot is free.
    const RESCAN_INTERVAL: Duration = Duration::from_secs(1);

    /// Ref-counted Win32 `HANDLE` shared between reader and rumble threads so it
    /// is closed only after both exit.
    struct OwnedHandle(HANDLE);

    // SAFETY: Win32 file/event handles are safe to share across threads when
    // each concurrent overlapped operation uses its own `OVERLAPPED` + event.
    unsafe impl Send for OwnedHandle {}
    // SAFETY: as above.
    unsafe impl Sync for OwnedHandle {}

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                // SAFETY: we own this valid Win32 handle.
                unsafe { CloseHandle(self.0) };
            }
        }
    }

    struct SharedState {
        pad: PadState,
        packet: u32,
        has_report: bool,
        connected: bool,
    }

    struct RumbleQueue {
        pending: Option<(u16, u16)>,
        closed: bool,
    }

    struct OpenDevice {
        product: u16,
        path_key: String,
        handle: Arc<OwnedHandle>,
        stop_event: Arc<OwnedHandle>,
        shared: Arc<Mutex<SharedState>>,
        rumble: Option<Arc<(Mutex<RumbleQueue>, Condvar)>>,
        last_rumble: (u8, u8),
    }

    impl OpenDevice {
        fn poll(&self) -> Option<(PadState, u32)> {
            let state = self
                .shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            (state.connected && state.has_report).then_some((state.pad, state.packet))
        }

        fn is_connected(&self) -> bool {
            self.shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .connected
        }

        fn set_rumble(&mut self, low: u16, high: u16) {
            let quant = ((low >> 8) as u8, (high >> 8) as u8);
            if quant == self.last_rumble {
                return;
            }
            self.last_rumble = quant;
            let Some(queue) = &self.rumble else {
                return;
            };
            let (lock, cv) = &**queue;
            let mut guard = lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.pending = Some((low, high));
            cv.notify_one();
        }
    }

    impl Drop for OpenDevice {
        fn drop(&mut self) {
            // SAFETY: signaling the stop event and canceling pending I/O wakes
            // the reader thread so it exits cleanly.
            unsafe {
                SetEvent(self.stop_event.0);
                CancelIoEx(self.handle.0, std::ptr::null());
            }
            if let Some(queue) = &self.rumble {
                let (lock, cv) = &**queue;
                let mut guard = lock
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                guard.closed = true;
                cv.notify_one();
            }
        }
    }

    pub(super) struct Candidate {
        path_wide: Vec<u16>,
        path_key: String,
        product: u16,
        transport: Transport,
        input_len: usize,
        output_len: usize,
    }

    /// Pool of directly opened PS5 DualSense HID gamepads, mapped into the same
    /// 4 host slots as XInput.
    #[derive(Default)]
    pub(in crate::modules::gameinput) struct DualSensePool {
        slots: [Option<OpenDevice>; PADS],
        next_scan: Option<Instant>,
    }

    impl DualSensePool {
        pub(in crate::modules::gameinput) fn product(&self, slot: usize) -> u16 {
            self.slots[slot].as_ref().map_or(0, |device| device.product)
        }

        /// Returns `true` if `slot` currently holds a live DualSense HID device.
        pub(in crate::modules::gameinput) fn has_slot(&mut self, slot: usize) -> bool {
            let Some(entry) = self.slots.get_mut(slot) else {
                return false;
            };
            if entry.as_ref().is_some_and(|d| !d.is_connected()) {
                tracing::info!(slot, "PS5 DualSense HID disconnected");
                *entry = None;
            }
            entry.is_some()
        }

        /// Reads the latest `(PadState, packet)` from a DualSense in `slot`.
        pub(in crate::modules::gameinput) fn pad(&mut self, slot: usize) -> Option<(PadState, u32)> {
            if !self.has_slot(slot) {
                return None;
            }
            self.slots[slot].as_ref()?.poll()
        }

        /// Sends rumble to a DualSense in `slot`; returns `true` if handled.
        pub(in crate::modules::gameinput) fn rumble(
            &mut self,
            slot: usize,
            low: u16,
            high: u16,
        ) -> bool {
            if !self.has_slot(slot) {
                return false;
            }
            if let Some(dev) = self.slots[slot].as_mut() {
                dev.set_rumble(low, high);
                return true;
            }
            false
        }

        /// Periodically discovers newly connected DualSense HID controllers and
        /// binds them to free slots not claimed by XInput (`xinput_occupied`).
        pub(in crate::modules::gameinput) fn rescan_if_due(
            &mut self,
            xinput_occupied: &[bool; PADS],
        ) {
            // Reap any disconnected slots first.
            for slot in 0..PADS {
                let _ = self.has_slot(slot);
            }
            let has_free_slot = (0..PADS).any(|s| self.slots[s].is_none() && !xinput_occupied[s]);
            if !has_free_slot {
                return;
            }
            let now = Instant::now();
            if self.next_scan.is_some_and(|until| now < until) {
                return;
            }
            self.next_scan = Some(now + RESCAN_INTERVAL);

            for candidate in enumerate_candidates() {
                if self
                    .slots
                    .iter()
                    .flatten()
                    .any(|open| open.path_key == candidate.path_key)
                {
                    continue;
                }
                let Some(slot) = (0..PADS).find(|&s| self.slots[s].is_none() && !xinput_occupied[s])
                else {
                    break;
                };
                if let Some(dev) = open_device(candidate, slot) {
                    self.slots[slot] = Some(dev);
                }
            }
        }
    }

    fn probe_candidate(path_wide: Vec<u16>) -> Option<Candidate> {
        let len = path_wide
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(path_wide.len());
        let path_str = String::from_utf16_lossy(&path_wide[..len]);
        if is_xinput_mapped_path(&path_str) {
            return None;
        }
        // Metadata-only open (`desired_access = 0`) never conflicts with
        // exclusive mice/keyboards and lets us inspect VID/PID and HID caps.
        // SAFETY: `path_wide` is NUL-terminated.
        let handle = unsafe {
            CreateFileW(
                path_wide.as_ptr(),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE || handle.is_null() {
            return None;
        }
        let _guard = OwnedHandle(handle);

        let mut attrs = HIDD_ATTRIBUTES {
            Size: size_of::<HIDD_ATTRIBUTES>() as u32,
            ..Default::default()
        };
        // SAFETY: valid HID handle and sized attributes struct.
        if !unsafe { HidD_GetAttributes(handle, &mut attrs) } {
            return None;
        }
        if !is_dualsense(attrs.VendorID, attrs.ProductID) {
            return None;
        }

        let mut preparsed: PHIDP_PREPARSED_DATA = 0;
        // SAFETY: valid HID handle.
        if !unsafe { HidD_GetPreparsedData(handle, &mut preparsed) } || preparsed == 0 {
            return None;
        }
        let mut caps = HIDP_CAPS::default();
        // SAFETY: `preparsed` was returned by `HidD_GetPreparsedData`.
        let status = unsafe { HidP_GetCaps(preparsed, &mut caps) };
        // SAFETY: freeing `preparsed` returned by `HidD_GetPreparsedData`.
        unsafe { HidD_FreePreparsedData(preparsed) };
        if status != HIDP_STATUS_SUCCESS {
            return None;
        }

        let transport = classify_caps(caps.UsagePage, caps.Usage, caps.InputReportByteLength)?;
        Some(Candidate {
            path_wide,
            path_key: path_str.to_ascii_lowercase(),
            product: attrs.ProductID,
            transport,
            input_len: usize::from(caps.InputReportByteLength),
            output_len: usize::from(caps.OutputReportByteLength),
        })
    }

    pub(super) fn enumerate_candidates() -> Vec<Candidate> {
        let mut guid = GUID::from_u128(0);
        // SAFETY: writes the HID device interface GUID.
        unsafe { HidD_GetHidGuid(&mut guid) };

        // SAFETY: standard SetupAPI enumeration of present HID interfaces.
        let set: HDEVINFO = unsafe {
            SetupDiGetClassDevsW(
                &guid,
                std::ptr::null(),
                std::ptr::null_mut(),
                DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
            )
        };
        if set == INVALID_HANDLE_VALUE as HDEVINFO || set == 0 {
            return Vec::new();
        }

        let mut candidates = Vec::new();
        let mut index = 0u32;
        loop {
            let mut iface = SP_DEVICE_INTERFACE_DATA {
                cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
                ..Default::default()
            };
            // SAFETY: valid `set` and sized `iface`.
            if unsafe {
                SetupDiEnumDeviceInterfaces(set, std::ptr::null(), &guid, index, &mut iface)
            } == 0
            {
                break;
            }
            index += 1;

            let mut required = 0u32;
            // SAFETY: queries required buffer size for the detail struct.
            unsafe {
                SetupDiGetDeviceInterfaceDetailW(
                    set,
                    &iface,
                    std::ptr::null_mut(),
                    0,
                    &mut required,
                    std::ptr::null_mut(),
                );
            }
            let min_size = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
            if (required as usize) < min_size {
                continue;
            }
            // Allocate `u32`-aligned storage for `SP_DEVICE_INTERFACE_DETAIL_DATA_W`.
            let words = (required as usize).div_ceil(size_of::<u32>());
            let mut raw = vec![0u32; words];
            let detail = raw.as_mut_ptr().cast::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
            // SAFETY: `raw` is properly aligned and at least `min_size` bytes.
            unsafe {
                (*detail).cbSize = min_size as u32;
                if SetupDiGetDeviceInterfaceDetailW(
                    set,
                    &iface,
                    detail,
                    required,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                ) == 0
                {
                    continue;
                }
            }
            let path_offset = std::mem::offset_of!(SP_DEVICE_INTERFACE_DETAIL_DATA_W, DevicePath);
            let byte_len = (required as usize).saturating_sub(path_offset);
            let u16_count = byte_len / size_of::<u16>();
            // SAFETY: `DevicePath` sits at `path_offset` inside `raw` and holds
            // up to `u16_count` UTF-16 code units.
            let path_slice = unsafe {
                std::slice::from_raw_parts(
                    (raw.as_ptr().cast::<u8>()).add(path_offset).cast::<u16>(),
                    u16_count,
                )
            };
            let mut path_wide = path_slice.to_vec();
            if path_wide.last() != Some(&0) {
                path_wide.push(0);
            }
            if let Some(candidate) = probe_candidate(path_wide) {
                candidates.push(candidate);
            }
        }

        // SAFETY: destroys the SetupAPI list allocated above.
        unsafe { SetupDiDestroyDeviceInfoList(set) };
        candidates
    }

    fn open_device(candidate: Candidate, slot: usize) -> Option<OpenDevice> {
        let flags = FILE_FLAG_OVERLAPPED | FILE_FLAG_NO_BUFFERING;
        // Try read+write first (for rumble), falling back to read-only.
        // SAFETY: `candidate.path_wide` is NUL-terminated.
        let (raw_handle, writable) = unsafe {
            let rw = CreateFileW(
                candidate.path_wide.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                flags,
                std::ptr::null_mut(),
            );
            if rw != INVALID_HANDLE_VALUE && !rw.is_null() {
                (rw, true)
            } else {
                let ro = CreateFileW(
                    candidate.path_wide.as_ptr(),
                    GENERIC_READ,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    std::ptr::null(),
                    OPEN_EXISTING,
                    flags,
                    std::ptr::null_mut(),
                );
                if ro == INVALID_HANDLE_VALUE || ro.is_null() {
                    return None;
                }
                (ro, false)
            }
        };

        // SAFETY: creating unnamed manual-reset Win32 events.
        let (read_event, stop_event) = unsafe {
            let r = CreateEventW(std::ptr::null(), 1, 0, std::ptr::null());
            let s = CreateEventW(std::ptr::null(), 1, 0, std::ptr::null());
            if r.is_null() || s.is_null() {
                if !r.is_null() {
                    CloseHandle(r);
                }
                if !s.is_null() {
                    CloseHandle(s);
                }
                CloseHandle(raw_handle);
                return None;
            }
            (OwnedHandle(r), Arc::new(OwnedHandle(s)))
        };

        let handle = Arc::new(OwnedHandle(raw_handle));
        let shared = Arc::new(Mutex::new(SharedState {
            pad: PadState::default(),
            packet: 0,
            has_report: false,
            connected: true,
        }));

        let reader_handle = Arc::clone(&handle);
        let reader_stop = Arc::clone(&stop_event);
        let reader_shared = Arc::clone(&shared);
        let transport = candidate.transport;
        let input_len = candidate.input_len.max(64);
        let spawn_reader = std::thread::Builder::new()
            .name(format!("dualsense-hid-{slot}"))
            .spawn(move || {
                reader_loop(
                    reader_handle,
                    read_event,
                    reader_stop,
                    reader_shared,
                    transport,
                    input_len,
                );
            });
        if spawn_reader.is_err() {
            return None;
        }

        let rumble = if writable && candidate.output_len > 0 {
            let queue = Arc::new((
                Mutex::new(RumbleQueue {
                    pending: None,
                    closed: false,
                }),
                Condvar::new(),
            ));
            let writer_queue = Arc::clone(&queue);
            let writer_handle = Arc::clone(&handle);
            let output_len = candidate.output_len;
            match std::thread::Builder::new()
                .name(format!("dualsense-rumble-{slot}"))
                .spawn(move || {
                    rumble_loop(writer_handle, writer_queue, transport, output_len);
                }) {
                Ok(_) => Some(queue),
                Err(_) => None,
            }
        } else {
            None
        };

        let model = if candidate.product == DUALSENSE_EDGE_PRODUCT_ID {
            "DualSense Edge"
        } else {
            "DualSense"
        };
        tracing::info!(
            slot,
            model,
            transport = ?candidate.transport,
            input_len = candidate.input_len,
            output_len = candidate.output_len,
            rumble = rumble.is_some(),
            "PS5 gamepad connected via HID"
        );

        Some(OpenDevice {
            product: candidate.product,
            path_key: candidate.path_key,
            handle,
            stop_event,
            shared,
            rumble,
            last_rumble: (0, 0),
        })
    }

    fn reader_loop(
        handle: Arc<OwnedHandle>,
        read_event: OwnedHandle,
        stop_event: Arc<OwnedHandle>,
        shared: Arc<Mutex<SharedState>>,
        transport: Transport,
        input_len: usize,
    ) {
        let mut buf = vec![0u8; input_len];
        let handles = [read_event.0, stop_event.0];

        loop {
            // SAFETY: resetting our manual-reset event before issuing a read.
            unsafe { ResetEvent(read_event.0) };
            let mut ovl = OVERLAPPED {
                hEvent: read_event.0,
                ..Default::default()
            };
            let mut read = 0u32;
            // SAFETY: valid overlapped HID handle and buffer of `buf.len()`.
            let ok = unsafe {
                ReadFile(
                    handle.0,
                    buf.as_mut_ptr(),
                    buf.len() as u32,
                    &mut read,
                    &mut ovl,
                )
            };
            if ok == 0 {
                // SAFETY: reads thread-local Win32 error after `ReadFile`.
                let err = unsafe { GetLastError() };
                if err != ERROR_IO_PENDING {
                    break;
                }
                // SAFETY: waiting on two valid Win32 event handles.
                let wait = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) };
                if wait != WAIT_OBJECT_0 {
                    // SAFETY: cancel our pending read before exiting.
                    unsafe { CancelIoEx(handle.0, &ovl) };
                    break;
                }
                // SAFETY: `read_event` is signaled; fetches completed read length.
                if unsafe { GetOverlappedResult(handle.0, &ovl, &mut read, 0) } == 0 {
                    break;
                }
            }
            if let Some(pad) = parse_report(&buf[..read as usize], transport) {
                let mut state = shared
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                state.pad = pad;
                state.packet = state.packet.wrapping_add(1);
                state.has_report = true;
            }
        }

        let mut state = shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.connected = false;
    }

    fn rumble_loop(
        handle: Arc<OwnedHandle>,
        queue: Arc<(Mutex<RumbleQueue>, Condvar)>,
        transport: Transport,
        output_len: usize,
    ) {
        // SAFETY: unnamed manual-reset event for overlapped output writes.
        let write_event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
        if write_event.is_null() {
            return;
        }
        let write_event = OwnedHandle(write_event);
        let (lock, cv) = &*queue;

        loop {
            let (low, high) = {
                let mut guard = lock
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                while guard.pending.is_none() && !guard.closed {
                    guard = cv
                        .wait(guard)
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                }
                if guard.closed {
                    break;
                }
                match guard.pending.take() {
                    Some(v) => v,
                    None => continue,
                }
            };

            let report = build_rumble_report(transport, output_len, low, high);
            // SAFETY: reset event and issue overlapped `WriteFile`.
            unsafe {
                ResetEvent(write_event.0);
                let mut ovl = OVERLAPPED {
                    hEvent: write_event.0,
                    ..Default::default()
                };
                let mut written = 0u32;
                let ok = WriteFile(
                    handle.0,
                    report.as_ptr().cast::<c_void>().cast::<u8>(),
                    report.len() as u32,
                    &mut written,
                    &mut ovl,
                );
                if ok == 0 && GetLastError() == ERROR_IO_PENDING {
                    let _ = GetOverlappedResult(handle.0, &ovl, &mut written, 1);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_dualsense_and_dualsense_edge_ids() {
        assert!(is_dualsense(SONY_VENDOR_ID, DUALSENSE_PRODUCT_ID));
        assert!(is_dualsense(SONY_VENDOR_ID, DUALSENSE_EDGE_PRODUCT_ID));
        assert!(!is_dualsense(0x045E, 0x0B12)); // Xbox Series
        assert!(!is_dualsense(SONY_VENDOR_ID, 0x09CC)); // DualShock 4
    }

    #[test]
    fn classifies_raw_dualsense_caps_and_rejects_xinput_virtual_hid() {
        assert_eq!(classify_caps(0x01, 0x05, 64), Some(Transport::Usb));
        assert_eq!(classify_caps(0x01, 0x05, 78), Some(Transport::Bluetooth));
        assert_eq!(classify_caps(0x01, 0x05, 10), Some(Transport::Bluetooth));
        // Wine's SDL XInput gamepad descriptor is 16 bytes -> skipped.
        assert_eq!(classify_caps(0x01, 0x05, 16), None);
        // Non-gamepad HID interfaces (audio/vendor) -> skipped.
        assert_eq!(classify_caps(0x0C, 0x01, 64), None);
        assert!(is_xinput_mapped_path(r"\\?\hid#vid_054c&pid_0ce6&ig_00#1"));
        assert!(!is_xinput_mapped_path(r"\\?\hid#vid_054c&pid_0ce6#256"));
    }

    #[test]
    fn parses_usb_report_buttons_sticks_dpad_and_triggers() {
        let mut report = [0u8; 64];
        report[0] = REPORT_ID_INPUT_STANDARD;
        report[1] = 0; // LX full left (-1.0)
        report[2] = 0; // LY full up (+1.0)
        report[3] = 255; // RX full right (+1.0)
        report[4] = 255; // RY full down (-1.0)
        report[5] = 255; // L2 full
        report[6] = 128; // R2 half
        // D-pad up-right (1) + Cross (0x20) + Triangle (0x80)
        report[8] = 1 | 0x20 | 0x80;
        // L1 (0x01) + Options (0x20) + L3 (0x40)
        report[9] = 0x01 | 0x20 | 0x40;
        // Touchpad click (0x02) -> VIEW
        report[10] = 0x02;

        let pad = parse_report(&report, Transport::Usb).unwrap();
        assert_eq!(
            pad.buttons,
            UP | RIGHT | A | Y | LEFT_SHOULDER | MENU | LEFT_STICK | VIEW
        );
        assert_eq!(pad.left_x, -1.0);
        assert_eq!(pad.left_y, 1.0);
        assert_eq!(pad.right_x, 1.0);
        assert_eq!(pad.right_y, -1.0);
        assert_eq!(pad.left_trigger, 1.0);
        assert!((pad.right_trigger - (128.0 / 255.0)).abs() < 1e-6);
    }

    #[test]
    fn centered_sticks_and_neutral_hat_produce_exact_rest_state() {
        let mut report = [0u8; 64];
        report[0] = REPORT_ID_INPUT_STANDARD;
        report[1..5].copy_from_slice(&[128, 128, 128, 128]);
        report[8] = 0x08; // neutral D-pad hat

        let pad = parse_report(&report, Transport::Usb).unwrap();
        assert_eq!(pad, PadState::default());
    }

    #[test]
    fn parses_bluetooth_simple_and_extended_reports() {
        // 10-byte simple BT report (also produced by Wine's BT fixup, zero-padded to 78).
        let mut simple = [0u8; 78];
        simple[0] = REPORT_ID_INPUT_STANDARD;
        simple[1..5].copy_from_slice(&[128, 128, 128, 128]);
        simple[5] = 4 | 0x10 | 0x40; // D-pad down + Square (X) + Circle (B)
        simple[6] = 0x02 | 0x10 | 0x80; // R1 + Create (VIEW) + R3
        simple[8] = 255; // L2
        simple[9] = 0; // R2

        let pad = parse_report(&simple, Transport::Bluetooth).unwrap();
        assert_eq!(
            pad.buttons,
            DOWN | X | B | RIGHT_SHOULDER | VIEW | RIGHT_STICK
        );
        assert_eq!(pad.left_trigger, 1.0);
        assert_eq!(pad.right_trigger, 0.0);

        // 78-byte extended BT report (report ID 0x31).
        let mut full = [0u8; 78];
        full[0] = REPORT_ID_INPUT_BT_FULL;
        full[1] = 0x02;
        full[2..6].copy_from_slice(&[255, 0, 128, 128]); // LX right, LY up
        full[6] = 0;
        full[7] = 0;
        full[9] = 6 | 0x20; // D-pad left + Cross (A)
        full[10] = 0x08; // digital R2 fallback when analog byte is 0

        let pad = parse_report(&full, Transport::Bluetooth).unwrap();
        assert_eq!(pad.buttons, LEFT | A);
        assert_eq!((pad.left_x, pad.left_y), (1.0, 1.0));
        assert_eq!((pad.left_trigger, pad.right_trigger), (0.0, 1.0));
    }

    #[test]
    fn builds_usb_and_bluetooth_rumble_reports_with_valid_bt_crc() {
        let usb = build_rumble_report(Transport::Usb, 48, 0x8000, 0xFF00);
        assert_eq!(usb.len(), 48);
        assert_eq!(usb[0], REPORT_ID_OUTPUT_USB);
        assert_eq!(usb[1], 0x03);
        assert_eq!(usb[3], 0xFF); // high-frequency (right)
        assert_eq!(usb[4], 0x80); // low-frequency (left)

        let bt = build_rumble_report(Transport::Bluetooth, 78, 0x4000, 0xC000);
        assert_eq!(bt.len(), 78);
        assert_eq!(bt[0], REPORT_ID_OUTPUT_BT);
        assert_eq!(bt[1], 0x02);
        assert_eq!(bt[2], 0x03);
        assert_eq!(bt[4], 0xC0);
        assert_eq!(bt[5], 0x40);
        let expected_crc = crc32_bt_output(&bt[..74]).to_le_bytes();
        assert_eq!(&bt[74..78], &expected_crc);
    }

    #[cfg(windows)]
    #[test]
    fn hid_pool_scans_and_reads_attached_dualsense_if_present() {
        let mut pool = DualSensePool::default();
        pool.rescan_if_due(&[false; crate::modules::gameinput::PADS]);
        if !pool.has_slot(0) {
            return;
        }
        let mut got = None;
        for _ in 0..50 {
            if let Some(reading) = pool.pad(0) {
                got = Some(reading);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let (pad, packet) = got.expect("attached PS5 DualSense should deliver an input report");
        assert!(packet >= 1);
        for axis in [pad.left_x, pad.left_y, pad.right_x, pad.right_y] {
            assert!((-1.0..=1.0).contains(&axis), "axis out of range: {axis}");
        }
        for trig in [pad.left_trigger, pad.right_trigger] {
            assert!((0.0..=1.0).contains(&trig), "trigger out of range: {trig}");
        }
        eprintln!("live PS5 DualSense report: packet={packet} state={pad:?}");
    }
}
