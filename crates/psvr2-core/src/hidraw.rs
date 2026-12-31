//! Direct Linux `/dev/hidraw*` Bluetooth transport for PSVR2 Sense controllers.
//!
//! Hardware-verified against PlayStation VR2 Sense Left (`054C:0E45`) and Right (`054C:0E46`):
//! - Scans `/sys/class/hidraw/hidraw*/device/uevent` without `libudev` or `libhidapi`.
//! - Matches Bluetooth (`BUS_BLUETOOTH = 0x0005`) and `uhid` virtual (`0x0006`) Sony Sense nodes.
//! - Opens `/dev/hidrawX` with `O_RDWR | O_NONBLOCK` without exclusive locks (Monado-safe).
//! - Uses 64-byte Feature Report `0x05` (`HIDIOCGFEATURE(64)`) to wake extended `0x31` mode.
//! - Writes signed 78-byte `0x31` output reports with `valid_flag0 = 0x04` and 11-byte trigger
//!   block at offset `7..18`, then reads back live MCU trigger-mode confirmation (`input[42]`).

use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::effects::{Hand, TriggerEffect};
use crate::json::escape_json_str;
use crate::protocol::{
    build_sense_bt_haptic_report, build_sense_bt_trigger_report, format_hex, SenseInputFeedback,
    BT_FEATURE_REPORT_05_LEN, BT_FEATURE_REPORT_CALIBRATION, BT_OUTPUT_REPORT_LEN,
    PSVR2_SENSE_LEFT_PID, PSVR2_SENSE_RIGHT_PID, SONY_VID,
};

const BUS_USB: u16 = 0x0003;
const BUS_BLUETOOTH: u16 = 0x0005;
const BUS_VIRTUAL: u16 = 0x0006;
const O_NONBLOCK: i32 = 0o4000;
const MAX_EVENTS: usize = 80;

// Linux ioctl HIDIOCGFEATURE(len) = _IOWR('H', 0x07, len)
const fn hidiocgfeature(len: usize) -> u64 {
    (3u64 << 30) | ((len as u64) << 16) | ((b'H' as u64) << 8) | 0x07
}

unsafe extern "C" {
    fn ioctl(fd: i32, request: u64, ...) -> i32;
}

/// Discovered PSVR2 Sense HID controller descriptor from `/sys/class/hidraw`.
#[derive(Debug, Clone)]
pub struct DiscoveredDevice {
    pub path: PathBuf,
    pub bus: u16,
    pub vid: u16,
    pub pid: u16,
    pub name: String,
    pub uniq: String,
    pub hand: Hand,
    pub descriptor_len: usize,
}

/// Diagnostic summary of any Sony (`054C:*`) HID device visible in `/sys/class/hidraw`.
#[derive(Debug, Clone)]
pub struct SonyHidEntry {
    pub path: String,
    pub bus: u16,
    pub vid: u16,
    pub pid: u16,
    pub name: String,
    pub uniq: String,
    pub writable: bool,
    pub descriptor_len: usize,
    pub role: String,
}

impl SonyHidEntry {
    pub fn to_json(&self) -> String {
        let bus_str = match self.bus {
            BUS_BLUETOOTH => "bluetooth",
            BUS_USB => "usb",
            BUS_VIRTUAL => "uhid_virtual",
            _ => "other",
        };
        format!(
            r#"{{"path":{},"bus":"{}","vid_pid":"{:04X}:{:04X}","name":{},"mac":{},"writable":{},"descriptor_len":{},"role":{}}}"#,
            escape_json_str(&self.path),
            bus_str,
            self.vid,
            self.pid,
            escape_json_str(&self.name),
            escape_json_str(&self.uniq),
            self.writable,
            self.descriptor_len,
            escape_json_str(&self.role),
        )
    }
}

/// Live state for a single controller hand (Left or Right).
#[derive(Debug)]
pub struct ControllerSlot {
    pub hand: Hand,
    pub device: Option<DiscoveredDevice>,
    file: Option<File>,
    pub seq: u8,
    pub effect: TriggerEffect,
    pub last_report: [u8; BT_OUTPUT_REPORT_LEN],
    pub feedback: Option<SenseInputFeedback>,
    pub packets_sent: u64,
    pub last_error: Option<String>,
    pub initialized_feature05: bool,
}

impl ControllerSlot {
    fn new(hand: Hand) -> Self {
        Self {
            hand,
            device: None,
            file: None,
            seq: 0,
            effect: TriggerEffect::Off,
            last_report: [0u8; BT_OUTPUT_REPORT_LEN],
            feedback: None,
            packets_sent: 0,
            last_error: None,
            initialized_feature05: false,
        }
    }

    pub fn is_connected(&self) -> bool {
        self.file.is_some()
    }

    pub fn to_json(&self) -> String {
        let (path, name, uniq, vid_pid, bus, desc_len) = match &self.device {
            Some(d) => (
                escape_json_str(&d.path.display().to_string()),
                escape_json_str(&d.name),
                escape_json_str(&d.uniq),
                escape_json_str(&format!("{:04X}:{:04X}", d.vid, d.pid)),
                escape_json_str(match d.bus {
                    BUS_BLUETOOTH => "bluetooth",
                    BUS_VIRTUAL => "uhid_virtual",
                    BUS_USB => "usb",
                    _ => "other",
                }),
                d.descriptor_len,
            ),
            None => (
                "null".to_string(),
                "null".to_string(),
                "null".to_string(),
                "null".to_string(),
                "null".to_string(),
                0,
            ),
        };
        let err = match &self.last_error {
            Some(e) => escape_json_str(e),
            None => "null".to_string(),
        };
        let mcu_json = match self.feedback {
            Some(fb) => format!(
                r#"{{"active_mode_code":{},"active_mode":{},"status_byte41":{},"battery_level":{},"trigger_analog":{}}}"#,
                fb.active_mode_code,
                escape_json_str(fb.active_mode_name()),
                fb.trigger_status_byte41,
                fb.battery_level,
                fb.trigger_analog
            ),
            None => "null".to_string(),
        };
        let last_hex = escape_json_str(&format_hex(&self.last_report));
        format!(
            r#"{{"hand":"{}","connected":{},"path":{},"name":{},"mac":{},"vid_pid":{},"bus":{},"descriptor_len":{},"initialized_feature05":{},"seq":{},"packets_sent":{},"mcu_feedback":{},"effect":{},"last_report_hex":{},"last_error":{}}}"#,
            self.hand.as_str(),
            self.is_connected(),
            path,
            name,
            uniq,
            vid_pid,
            bus,
            desc_len,
            self.initialized_feature05,
            self.seq,
            self.packets_sent,
            mcu_json,
            self.effect.to_json(),
            last_hex,
            err
        )
    }
}

/// Logged daemon event streamed to Web UI & status API.
#[derive(Debug, Clone)]
pub struct EventEntry {
    pub id: u64,
    pub timestamp_ms: u64,
    pub source: String,
    pub message: String,
}

impl EventEntry {
    pub fn to_json(&self) -> String {
        format!(
            r#"{{"id":{},"timestamp_ms":{},"source":{},"message":{}}}"#,
            self.id,
            self.timestamp_ms,
            escape_json_str(&self.source),
            escape_json_str(&self.message)
        )
    }
}

/// Configuration for the PSVR2 Sense controller manager.
#[derive(Debug, Clone)]
pub struct ManagerConfig {
    /// Automatically reads 64-byte Feature Report `0x05` on connect to wake extended BT mode.
    pub auto_init_feature05: bool,
    /// When true, reads back one latest non-blocking `0x31` input packet after writing so the
    /// API reports live MCU trigger confirmation (`input[42]`) and battery (`input[33]`).
    pub read_mcu_confirmation: bool,
}

impl Default for ManagerConfig {
    fn default() -> Self {
        Self {
            auto_init_feature05: true,
            read_mcu_confirmation: true,
        }
    }
}

/// Manages Left and Right PSVR2 Sense Bluetooth controllers and state history.
pub struct ControllerManager {
    pub left: ControllerSlot,
    pub right: ControllerSlot,
    pub config: ManagerConfig,
    pub sony_hid_devices: Vec<SonyHidEntry>,
    events: VecDeque<EventEntry>,
    next_event_id: u64,
}

impl ControllerManager {
    pub fn new(config: ManagerConfig) -> Self {
        let mut mgr = Self {
            left: ControllerSlot::new(Hand::Left),
            right: ControllerSlot::new(Hand::Right),
            config,
            sony_hid_devices: Vec::new(),
            events: VecDeque::with_capacity(MAX_EVENTS),
            next_event_id: 1,
        };
        mgr.push_event(
            "daemon",
            "PSVR2 Sense Adaptive Triggers API started (BT 0x31 @ offset 7, flag 0x04, Monado-Safe)",
        );
        mgr.rescan();
        mgr
    }

    pub fn push_event(&mut self, source: impl Into<String>, message: impl Into<String>) -> EventEntry {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let entry = EventEntry {
            id: self.next_event_id,
            timestamp_ms: now,
            source: source.into(),
            message: message.into(),
        };
        self.next_event_id += 1;
        if self.events.len() >= MAX_EVENTS {
            self.events.pop_front();
        }
        self.events.push_back(entry.clone());
        entry
    }

    pub fn recent_events(&self) -> Vec<EventEntry> {
        self.events.iter().cloned().collect()
    }

    /// Scans `/sys/class/hidraw` for Bluetooth PSVR2 Sense controllers and Sony diagnostic info.
    pub fn rescan(&mut self) -> Vec<DiscoveredDevice> {
        let (found, sony_all) = scan_hidraw_devices();
        self.sony_hid_devices = sony_all;

        let left_dev = found.iter().find(|d| d.hand == Hand::Left).cloned();
        let right_dev = found.iter().find(|d| d.hand == Hand::Right).cloned();

        self.attach_slot(Hand::Left, left_dev);
        self.attach_slot(Hand::Right, right_dev);

        found
    }

    fn attach_slot(&mut self, hand: Hand, discovered: Option<DiscoveredDevice>) {
        let auto_init = self.config.auto_init_feature05;
        let event_msg = {
            let slot = match hand {
                Hand::Left => &mut self.left,
                Hand::Right => &mut self.right,
                Hand::Both => return,
            };

            let same_path = match (&slot.device, &discovered) {
                (Some(a), Some(b)) => a.path == b.path && slot.file.is_some(),
                _ => false,
            };
            if same_path {
                return;
            }

            match discovered {
                Some(dev) => {
                    let path = dev.path.clone();
                    let open_res = OpenOptions::new()
                        .read(true)
                        .write(true)
                        .custom_flags(O_NONBLOCK)
                        .open(&path);
                    match open_res {
                        Ok(mut file) => {
                            let mut init_ok = false;
                            let mut init_note = String::from("skipped");
                            if auto_init {
                                match send_feature_report_05(&file) {
                                    Ok(n) => {
                                        init_ok = true;
                                        init_note = format!("OK ({n}B)");
                                    }
                                    Err(e) => {
                                        init_note = format!("error: {e}");
                                    }
                                }
                            }
                            let fb = read_latest_input_feedback(&mut file);
                            slot.device = Some(dev.clone());
                            slot.file = Some(file);
                            slot.feedback = fb;
                            slot.last_error = None;
                            slot.initialized_feature05 = init_ok;
                            Some(format!(
                                "Connected {} ({:04X}:{:04X}) on {} [Feature 0x05: {}]",
                                hand.as_str(),
                                dev.vid,
                                dev.pid,
                                dev.path.display(),
                                init_note
                            ))
                        }
                        Err(e) => {
                            slot.device = Some(dev.clone());
                            slot.file = None;
                            slot.feedback = None;
                            slot.initialized_feature05 = false;
                            slot.last_error = Some(format!(
                                "Permission denied on {} ({e}) — install 99-psvr2-sense.rules",
                                dev.path.display()
                            ));
                            Some(format!(
                                "Detected {} on {}, failed to open: {e}",
                                hand.as_str(),
                                dev.path.display()
                            ))
                        }
                    }
                }
                None => {
                    let was_connected = slot.file.is_some();
                    slot.device = None;
                    slot.file = None;
                    slot.feedback = None;
                    slot.initialized_feature05 = false;
                    slot.last_error = None;
                    if was_connected {
                        Some(format!("Disconnected {} controller", hand.as_str()))
                    } else {
                        None
                    }
                }
            }
        };

        if let Some(msg) = event_msg {
            self.push_event("hidraw", msg);
        }
    }

    /// Explicitly triggers 64-byte HID Feature Report `0x05` handshake.
    pub fn init_feature05(&mut self, hand: Hand) -> Result<String, String> {
        let mut results = Vec::new();
        for target in expand_hand(hand) {
            let slot = self.slot_mut(target);
            match &slot.file {
                Some(f) => match send_feature_report_05(f) {
                    Ok(bytes) => {
                        slot.initialized_feature05 = true;
                        slot.last_error = None;
                        results.push(format!("{}: OK ({bytes} B)", target.as_str()));
                    }
                    Err(e) => {
                        slot.last_error = Some(format!("Feature 0x05 error: {e}"));
                        results.push(format!("{}: error ({e})", target.as_str()));
                    }
                },
                None => results.push(format!("{}: not connected", target.as_str())),
            }
        }
        let summary = results.join(", ");
        self.push_event("hidraw", format!("Feature Report 0x05 -> {summary}"));
        Ok(summary)
    }

    /// Reads the latest non-blocking `0x31` input report to refresh MCU status and battery.
    pub fn probe_input(&mut self, hand: Hand) -> String {
        let mut results = Vec::new();
        for target in expand_hand(hand) {
            let slot = self.slot_mut(target);
            match &mut slot.file {
                Some(f) => match read_latest_input_feedback(f) {
                    Some(fb) => {
                        slot.feedback = Some(fb);
                        results.push(format!(
                            "{}: MCU={} (0x{:02X}), pull={}, bat={}/10",
                            target.as_str(),
                            fb.active_mode_name(),
                            fb.active_mode_code,
                            fb.trigger_analog,
                            fb.battery_level
                        ));
                    }
                    None => results.push(format!("{}: no new 0x31 input report", target.as_str())),
                },
                None => results.push(format!("{}: disconnected", target.as_str())),
            }
        }
        let summary = results.join(" | ");
        self.push_event("mcu", summary.clone());
        summary
    }

    /// Sends an immediate haptic/rumble motor intensity (`0..=255`) over BT `0x31`
    /// (`valid_flag0 = 0x03`, leaving active trigger resistance and IR tracking untouched).
    pub fn set_rumble(&mut self, hand: Hand, intensity: u8, source: &str) -> Result<(), String> {
        let mut errors = Vec::new();
        for target in expand_hand(hand) {
            let slot = self.slot_mut(target);
            slot.seq = (slot.seq.wrapping_add(1)) & 0x0F;
            let report = build_sense_bt_haptic_report(intensity, slot.seq);
            if let Some(ref mut file) = slot.file {
                match file.write(&report) {
                    Ok(n) if n == BT_OUTPUT_REPORT_LEN => {
                        slot.packets_sent += 1;
                    }
                    Ok(n) => errors.push(format!(
                        "Short haptic write on {}: {n}/{BT_OUTPUT_REPORT_LEN} B",
                        target.as_str()
                    )),
                    Err(e) => {
                        if matches!(e.raw_os_error(), Some(19 | 5 | 108)) {
                            slot.file = None;
                        }
                        errors.push(format!("haptic write error on {}: {e}", target.as_str()));
                    }
                }
            }
        }
        if intensity > 0 {
            self.push_event(
                source,
                format!("{} -> haptic pulse (intensity={intensity})", hand.as_str()),
            );
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("; "))
        }
    }

    /// Applies an adaptive trigger effect to Left, Right, or Both PSVR2 Sense controllers.
    pub fn apply_effect(
        &mut self,
        hand: Hand,
        effect: TriggerEffect,
        source: &str,
    ) -> Result<(), String> {
        let read_echo = self.config.read_mcu_confirmation;
        let mut errors = Vec::new();
        let mut mcu_notes = Vec::new();

        for target in expand_hand(hand) {
            let slot = self.slot_mut(target);
            slot.seq = (slot.seq.wrapping_add(1)) & 0x0F;
            let report = build_sense_bt_trigger_report(&effect, slot.seq);
            slot.effect = effect.clone();
            slot.last_report = report;

            if let Some(ref mut file) = slot.file {
                if read_echo {
                    // Drain stale input reports queued before this write so we read fresh MCU echo.
                    let _ = read_latest_input_feedback(file);
                }
                match file.write(&report) {
                    Ok(n) if n == BT_OUTPUT_REPORT_LEN => {
                        slot.packets_sent += 1;
                        slot.last_error = None;
                        if read_echo {
                            thread::sleep(Duration::from_millis(55));
                            if let Some(fb) = read_latest_input_feedback(file) {
                                slot.feedback = Some(fb);
                                mcu_notes.push(format!(
                                    "{}:MCU={}",
                                    target.as_str(),
                                    fb.active_mode_name()
                                ));
                            }
                        }
                    }
                    Ok(n) => {
                        let msg = format!(
                            "Short hidraw write on {}: {n}/{BT_OUTPUT_REPORT_LEN} B",
                            target.as_str()
                        );
                        slot.last_error = Some(msg.clone());
                        errors.push(msg);
                    }
                    Err(e) => {
                        let msg = format!("hidraw write error on {}: {e}", target.as_str());
                        slot.last_error = Some(msg.clone());
                        if matches!(e.raw_os_error(), Some(19 | 5 | 108)) {
                            slot.file = None;
                        }
                        errors.push(msg);
                    }
                }
            } else {
                errors.push(format!(
                    "Controller {} is not connected",
                    target.as_str()
                ));
            }
        }

        let mcu_str = if mcu_notes.is_empty() {
            "no hardware".to_string()
        } else {
            mcu_notes.join(", ")
        };
        self.push_event(
            source,
            format!(
                "{} -> {} [{}] ({mcu_str})",
                hand.as_str(),
                effect.mode_name(),
                format_hex(&effect.encode())
            ),
        );

        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("; "))
        }
    }

    pub fn reset_all(&mut self, source: &str) -> Result<(), String> {
        self.apply_effect(Hand::Both, TriggerEffect::Off, source)
    }

    pub fn connected_count(&self) -> usize {
        usize::from(self.left.is_connected()) + usize::from(self.right.is_connected())
    }

    fn slot_mut(&mut self, hand: Hand) -> &mut ControllerSlot {
        match hand {
            Hand::Left => &mut self.left,
            Hand::Right | Hand::Both => &mut self.right,
        }
    }

    /// Full JSON status snapshot for REST `/api/v1/status` and WebSocket broadcasts.
    pub fn status_json(&self) -> String {
        let events_json: Vec<String> = self.events.iter().map(|e| e.to_json()).collect();
        let sony_json: Vec<String> = self.sony_hid_devices.iter().map(|d| d.to_json()).collect();
        format!(
            r#"{{"monado_safe":true,"protocol":"psvr2_sense_bt_0x31_off7_flag04","auto_init_feature05":{},"connected_count":{},"left":{},"right":{},"sony_hid_devices":[{}],"events":[{}]}}"#,
            self.config.auto_init_feature05,
            self.connected_count(),
            self.left.to_json(),
            self.right.to_json(),
            sony_json.join(","),
            events_json.join(",")
        )
    }
}

fn expand_hand(hand: Hand) -> Vec<Hand> {
    match hand {
        Hand::Left => vec![Hand::Left],
        Hand::Right => vec![Hand::Right],
        Hand::Both => vec![Hand::Left, Hand::Right],
    }
}

/// Drains queued non-blocking input packets (bounded) and parses the newest `0x31` frame.
fn read_latest_input_feedback(file: &mut File) -> Option<SenseInputFeedback> {
    let mut buf = [0u8; 128];
    let mut latest: Option<SenseInputFeedback> = None;
    for _ in 0..120 {
        match file.read(&mut buf) {
            Ok(n) if n >= 44 => {
                if let Some(fb) = SenseInputFeedback::parse(&buf[..n]) {
                    latest = Some(fb);
                }
            }
            Ok(_) => break,
            Err(_) => break,
        }
    }
    latest
}

/// Issues Linux `HIDIOCGFEATURE(64)` for PSVR2 Sense Feature Report `0x05`.
pub fn send_feature_report_05(file: &File) -> io::Result<usize> {
    let mut buf = [0u8; BT_FEATURE_REPORT_05_LEN];
    buf[0] = BT_FEATURE_REPORT_CALIBRATION;
    let req = hidiocgfeature(buf.len());
    let ret = unsafe { ioctl(file.as_raw_fd(), req, buf.as_mut_ptr()) };
    if ret < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(ret as usize)
    }
}

/// Scans `/sys/class/hidraw/hidraw*/device/uevent` for Bluetooth PSVR2 Sense controllers
/// and collects a diagnostic list of all Sony (`054C:*`) HID nodes.
pub fn scan_hidraw_devices() -> (Vec<DiscoveredDevice>, Vec<SonyHidEntry>) {
    let mut devices = Vec::new();
    let mut sony_all = Vec::new();
    let Ok(entries) = fs::read_dir("/sys/class/hidraw") else {
        return (devices, sony_all);
    };

    for entry in entries.flatten() {
        let node_name = entry.file_name();
        let node_str = node_name.to_string_lossy();
        if !node_str.starts_with("hidraw") {
            continue;
        }
        let uevent_path = entry.path().join("device").join("uevent");
        let Ok(contents) = fs::read_to_string(&uevent_path) else {
            continue;
        };

        let mut bus = 0u16;
        let mut vid = 0u16;
        let mut pid = 0u16;
        let mut name = String::new();
        let mut uniq = String::new();

        for line in contents.lines() {
            if let Some(val) = line.strip_prefix("HID_ID=") {
                let parts: Vec<&str> = val.split(':').collect();
                if parts.len() == 3 {
                    bus = u16::from_str_radix(parts[0], 16).unwrap_or(0);
                    vid = u32::from_str_radix(parts[1], 16).unwrap_or(0) as u16;
                    pid = u32::from_str_radix(parts[2], 16).unwrap_or(0) as u16;
                }
            } else if let Some(val) = line.strip_prefix("HID_NAME=") {
                name = val.trim().to_string();
            } else if let Some(val) = line.strip_prefix("HID_UNIQ=") {
                uniq = val.trim().to_string();
            }
        }

        if vid != SONY_VID {
            continue;
        }

        let dev_path = PathBuf::from(format!("/dev/{node_str}"));
        let desc_len = fs::read(entry.path().join("device").join("report_descriptor"))
            .map(|b| b.len())
            .unwrap_or(0);
        let writable = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(O_NONBLOCK)
            .open(&dev_path)
            .is_ok();

        let role = match pid {
            PSVR2_SENSE_LEFT_PID => "PSVR2 Sense Left",
            PSVR2_SENSE_RIGHT_PID => "PSVR2 Sense Right",
            0x0CDE => "PSVR2 Headset (USB)",
            _ => "Sony HID (other)",
        };

        sony_all.push(SonyHidEntry {
            path: dev_path.display().to_string(),
            bus,
            vid,
            pid,
            name: name.clone(),
            uniq: uniq.clone(),
            writable,
            descriptor_len: desc_len,
            role: role.to_string(),
        });

        let is_bt_like = bus == BUS_BLUETOOTH || bus == BUS_VIRTUAL;
        if !is_bt_like {
            continue;
        }

        let hand = match pid {
            PSVR2_SENSE_LEFT_PID => Hand::Left,
            PSVR2_SENSE_RIGHT_PID => Hand::Right,
            _ => continue,
        };

        devices.push(DiscoveredDevice {
            path: dev_path,
            bus,
            vid,
            pid,
            name,
            uniq,
            hand,
            descriptor_len: desc_len,
        });
    }

    devices.sort_by(|a, b| a.path.cmp(&b.path));
    sony_all.sort_by(|a, b| a.path.cmp(&b.path));
    (devices, sony_all)
}

static LEFT_PULSE_GEN: AtomicU64 = AtomicU64::new(0);
static RIGHT_PULSE_GEN: AtomicU64 = AtomicU64::new(0);

/// Fires a non-blocking timed haptic/recoil pulse on Left, Right, or Both PSVR2 Sense controllers.
/// Uses per-hand generation counters so rapid consecutive pulses (e.g. full-auto shots or sword hits)
/// cleanly extend the pulse instead of cancelling each other prematurely.
pub fn pulse_haptic_async(
    manager: Arc<Mutex<ControllerManager>>,
    hand: Hand,
    intensity: u8,
    duration_ms: u64,
    source: impl Into<String>,
) {
    let src = source.into();
    let dur = duration_ms.clamp(15, 600);

    for target in expand_hand(hand) {
        let gen_counter = match target {
            Hand::Left => &LEFT_PULSE_GEN,
            Hand::Right => &RIGHT_PULSE_GEN,
            Hand::Both => continue,
        };
        let my_gen = gen_counter.fetch_add(1, Ordering::SeqCst) + 1;
        {
            let mut mgr = manager.lock().unwrap();
            let _ = mgr.set_rumble(target, intensity, &src);
        }
        if intensity == 0 {
            continue;
        }
        let mgr_bg = Arc::clone(&manager);
        let src_bg = src.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(dur));
            let latest = match target {
                Hand::Left => LEFT_PULSE_GEN.load(Ordering::SeqCst),
                Hand::Right => RIGHT_PULSE_GEN.load(Ordering::SeqCst),
                Hand::Both => 0,
            };
            if latest == my_gen {
                let mut mgr = mgr_bg.lock().unwrap();
                let _ = mgr.set_rumble(target, 0, &src_bg);
            }
        });
    }
}
