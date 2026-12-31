pub mod crc32;
pub mod effects;
pub mod hidraw;
pub mod json;
pub mod protocol;

pub use effects::{EffectOpcode, Hand, TriggerEffect};
pub use hidraw::{
    pulse_haptic_async, scan_hidraw_devices, ControllerManager, ControllerSlot, DiscoveredDevice,
    EventEntry, ManagerConfig, SonyHidEntry,
};
pub use protocol::{
    build_sense_bt_haptic_report, build_sense_bt_trigger_report, format_hex, SenseInputFeedback,
    BT_FEATURE_REPORT_05_LEN, BT_OUTPUT_REPORT_LEN, PSVR2_SENSE_LEFT_PID, PSVR2_SENSE_RIGHT_PID,
    SONY_VID,
};
