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
use psvr2_core::{pulse_haptic_async, ControllerManager, Hand, TriggerEffect};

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

                    if action.eq_ignore_ascii_case("pulse") || action.eq_ignore_ascii_case("haptic") {
                        let intensity = val
                            .get_ci("intensity")
                            .and_then(|v| v.as_f64())
                            .map(|f| {
                                if f > 0.0 && f <= 1.0 {
                                    (f * 255.0).round() as u8
                                } else {
                                    f.clamp(0.0, 255.0).round() as u8
                                }
                            })
                            .unwrap_or(210);
                        let duration_ms = val
                            .get_ci("duration_ms")
                            .and_then(|v| v.as_i64())
                            .unwrap_or(70)
                            .clamp(15, 600) as u64;
                        pulse_haptic_async(
                            Arc::clone(&manager),
                            hand,
                            intensity,
                            duration_ms,
                            "udp-haptic",
                        );
                        (r#"{"ok":true}"#.to_string(), None)
                    } else {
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
