//! Ultra-low-latency custom UDP JSON endpoint for VR game mods & Proton/Wine games.
//!
//! Default bind: `127.0.0.1:8766` (our own clean JSON schema — NOT DSX).
//!
//! Supported JSON messages:
//! - Effect:  `{"hand":"right","mode":"weapon","start_position":2,"end_position":6,"strength":8}`
//! - Preset:  `{"hand":"left","preset":"pistol"}`
//! - Reset:   `{"action":"reset"}` (or `{"hand":"both","mode":"off"}`)
//!
//! Sends packets without waiting for the 55ms MCU echo read so 90/120 FPS VR game loops
//! experience sub-millisecond fire-and-forget latency.

use std::net::UdpSocket;
use std::sync::{Arc, Mutex};

use psvr2_core::json;
use psvr2_core::{ControllerManager, Hand, TriggerEffect};

use crate::ws::WsHub;

pub fn spawn_udp_api(
    bind_addr: String,
    manager: Arc<Mutex<ControllerManager>>,
    ws_hub: WsHub,
) -> std::io::Result<()> {
    let socket = UdpSocket::bind(&bind_addr)?;
    eprintln!("[udp-api] Listening for fast JSON commands on udp://{bind_addr}");

    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        loop {
            let (len, peer) = match socket.recv_from(&mut buf) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("[udp-api] recv_from error: {e}");
                    continue;
                }
            };
            let text = String::from_utf8_lossy(&buf[..len]);
            let trimmed = text.trim_end_matches('\0').trim();
            if trimmed.is_empty() {
                continue;
            }

            let (reply, snapshot) = match json::parse(trimmed) {
                Ok(val) => {
                    let action = val
                        .get_ci("action")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let hand = val
                        .get_ci("hand")
                        .and_then(|v| v.as_str())
                        .and_then(Hand::from_str_loose)
                        .unwrap_or(Hand::Both);

                    let maybe_effect = if action.eq_ignore_ascii_case("reset") {
                        Ok(TriggerEffect::Off)
                    } else if let Some(preset_name) = val.get_ci("preset").and_then(|v| v.as_str()) {
                        TriggerEffect::preset(preset_name)
                            .ok_or_else(|| format!("unknown preset '{preset_name}'"))
                    } else {
                        let eff_val = val.get_ci("effect").unwrap_or(&val);
                        TriggerEffect::from_json(eff_val)
                    };

                    match maybe_effect {
                        Ok(effect) => {
                            let mut mgr = manager.lock().unwrap();
                            // Temporarily skip 55ms MCU echo wait on the realtime UDP path.
                            let prev_echo = mgr.config.read_mcu_confirmation;
                            mgr.config.read_mcu_confirmation = false;
                            let res = mgr.apply_effect(hand, effect, "udp-api");
                            mgr.config.read_mcu_confirmation = prev_echo;
                            let snap = mgr.status_json();
                            let ack = match res {
                                Ok(()) => r#"{"ok":true}"#.to_string(),
                                Err(e) => format!(r#"{{"ok":false,"error":{:?}}}"#, e),
                            };
                            (ack, Some(snap))
                        }
                        Err(e) => (format!(r#"{{"ok":false,"error":{:?}}}"#, e), None),
                    }
                }
                Err(e) => (
                    format!(r#"{{"ok":false,"error":"invalid json: {e}"}}"#),
                    None,
                ),
            };

            let _ = socket.send_to(reply.as_bytes(), peer);
            if let Some(snap) = snapshot {
                ws_hub.broadcast_text(&snap);
            }
        }
    });

    Ok(())
}
