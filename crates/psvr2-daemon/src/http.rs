//! Pure custom HTTP/1.1 REST API + WebSocket `/ws` + embedded Web UI test panel.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

use psvr2_core::json::{self, escape_json_str};
use psvr2_core::{pulse_haptic_async, ControllerManager, Hand, TriggerEffect};

use crate::games::GamesManager;
use crate::wizard_api::WizardManager;
use crate::ws::{
    compute_accept_key, encode_pong_frame, encode_text_frame, read_frame, WsHub, WsMessage,
};

static WEB_UI_HTML: &str = include_str!("../web/index.html");

pub fn run_http_server(
    bind_addr: &str,
    manager: Arc<Mutex<ControllerManager>>,
    ws_hub: WsHub,
    games_mgr: Arc<GamesManager>,
    wizard_mgr: Arc<WizardManager>,
) -> std::io::Result<()> {
    let listener = TcpListener::bind(bind_addr)?;
    eprintln!("[api] Listening on http://{bind_addr} (Web UI + REST API + WebSocket /ws)");

    for stream in listener.incoming() {
        let Ok(stream) = stream else {
            continue;
        };
        let mgr = Arc::clone(&manager);
        let hub = ws_hub.clone();
        let gm = Arc::clone(&games_mgr);
        let wm = Arc::clone(&wizard_mgr);
        std::thread::spawn(move || {
            handle_connection(stream, mgr, hub, gm, wm);
        });
    }
    Ok(())
}

fn handle_connection(
    mut stream: TcpStream,
    manager: Arc<Mutex<ControllerManager>>,
    ws_hub: WsHub,
    games_mgr: Arc<GamesManager>,
    wizard_mgr: Arc<WizardManager>,
) {
    let mut reader = BufReader::new(match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    });

    let mut request_line = String::new();
    if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
        return;
    }
    let parts: Vec<&str> = request_line.split_whitespace().collect();
    if parts.len() < 2 {
        return;
    }
    let method = parts[0];
    let raw_path = parts[1];
    let path = raw_path.split('?').next().unwrap_or(raw_path);

    let mut headers = HashMap::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    if method == "GET"
        && path == "/ws"
        && headers
            .get("upgrade")
            .map(|v| v.eq_ignore_ascii_case("websocket"))
            .unwrap_or(false)
    {
        if let Some(ws_key) = headers.get("sec-websocket-key") {
            handle_websocket(stream, ws_key, manager, ws_hub);
        } else {
            send_json(&mut stream, 400, r#"{"ok":false,"error":"missing Sec-WebSocket-Key"}"#);
        }
        return;
    }

    if method == "OPTIONS" {
        let resp = "HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: http://127.0.0.1:8765\r\nAccess-Control-Allow-Methods: GET, POST, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let _ = stream.write_all(resp.as_bytes());
        return;
    }

    let content_len = headers
        .get("content-length")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(0)
        .min(512 * 1024);
    let mut body_bytes = vec![0u8; content_len];
    if content_len > 0 && reader.read_exact(&mut body_bytes).is_err() {
        send_json(&mut stream, 400, r#"{"ok":false,"error":"failed reading body"}"#);
        return;
    }
    let body = String::from_utf8_lossy(&body_bytes);

    route_http(&mut stream, method, path, &body, &manager, &ws_hub, &games_mgr, &wizard_mgr);
}

fn route_http(
    stream: &mut TcpStream,
    method: &str,
    path: &str,
    body: &str,
    manager: &Arc<Mutex<ControllerManager>>,
    ws_hub: &WsHub,
    games_mgr: &Arc<GamesManager>,
    wizard_mgr: &Arc<WizardManager>,
) {
    match (method, path) {
        ("GET", "/") | ("GET", "/index.html") => {
            send_html(stream, 200, WEB_UI_HTML);
        }
        ("GET", "/api/v1/status") | ("GET", "/api/status") => {
            let snapshot = manager.lock().unwrap().status_json();
            send_json(stream, 200, &snapshot);
        }
        ("GET", "/api/v1/games/wizard/discover") => {
            let out = wizard_mgr.discover_ue4_games_json();
            send_json(stream, 200, &out);
        }
        ("GET", "/api/v1/games/wizard/status") => {
            let out = wizard_mgr.status_json();
            send_json(stream, 200, &out);
        }
        ("POST", "/api/v1/games/wizard/scan") => {
            let parsed = json::parse(body).ok();
            let exe = parsed
                .as_ref()
                .and_then(|v| v.get_ci("exe_path").and_then(|s| s.as_str()))
                .unwrap_or("");
            let name = parsed
                .as_ref()
                .and_then(|v| v.get_ci("name").and_then(|s| s.as_str()));
            let id = parsed
                .as_ref()
                .and_then(|v| v.get_ci("id").and_then(|s| s.as_str()));
            let author = parsed
                .as_ref()
                .and_then(|v| v.get_ci("author").and_then(|s| s.as_str()));
            match wizard_mgr.scan_exe(exe, name, id, author) {
                Ok(state) => send_json(stream, 200, &state),
                Err(e) => send_json(
                    stream,
                    400,
                    &format!(r#"{{"ok":false,"error":{}}}"#, escape_json_str(&e)),
                ),
            }
        }
        ("POST", "/api/v1/games/wizard/snapshot") => {
            let parsed = json::parse(body).ok();
            let step = parsed
                .as_ref()
                .and_then(|v| v.get_ci("step").and_then(|s| s.as_str()))
                .unwrap_or("");
            let label = parsed
                .as_ref()
                .and_then(|v| v.get_ci("label").and_then(|s| s.as_str()));
            let preset = parsed
                .as_ref()
                .and_then(|v| v.get_ci("preset").and_then(|s| s.as_str()));
            match wizard_mgr.take_snapshot(step, label, preset) {
                Ok(state) => send_json(stream, 200, &state),
                Err(e) => send_json(
                    stream,
                    400,
                    &format!(r#"{{"ok":false,"error":{}}}"#, escape_json_str(&e)),
                ),
            }
        }
        ("POST", "/api/v1/games/wizard/save") => {
            let parsed = json::parse(body).ok();
            let id = parsed
                .as_ref()
                .and_then(|v| v.get_ci("id").and_then(|s| s.as_str()))
                .unwrap_or("");
            let raw_json = parsed
                .as_ref()
                .and_then(|v| v.get_ci("json").and_then(|s| s.as_str()))
                .unwrap_or("");
            match wizard_mgr.save_local_plugin(games_mgr, id, raw_json) {
                Ok(path) => {
                    let g = games_mgr.status_json();
                    send_json(
                        stream,
                        200,
                        &format!(
                            r#"{{"ok":true,"saved_path":{},"games":{g}}}"#,
                            escape_json_str(&path)
                        ),
                    );
                }
                Err(e) => send_json(
                    stream,
                    400,
                    &format!(r#"{{"ok":false,"error":{}}}"#, escape_json_str(&e)),
                ),
            }
        }
        ("POST", "/api/v1/games/wizard/publish") => {
            let parsed = json::parse(body).ok();
            let id = parsed
                .as_ref()
                .and_then(|v| v.get_ci("id").and_then(|s| s.as_str()))
                .unwrap_or("");
            let name = parsed
                .as_ref()
                .and_then(|v| v.get_ci("name").and_then(|s| s.as_str()))
                .unwrap_or("New Game");
            let raw_json = parsed
                .as_ref()
                .and_then(|v| v.get_ci("json").and_then(|s| s.as_str()))
                .unwrap_or("");
            match wizard_mgr.publish_plugin(games_mgr, id, name, raw_json) {
                Ok((saved_path, new_file_url, catalog_url)) => {
                    let g = games_mgr.status_json();
                    send_json(
                        stream,
                        200,
                        &format!(
                            r#"{{"ok":true,"saved_path":{},"github_url":{},"catalog_url":{},"games":{g}}}"#,
                            escape_json_str(&saved_path),
                            escape_json_str(&new_file_url),
                            escape_json_str(&catalog_url)
                        ),
                    );
                }
                Err(e) => send_json(
                    stream,
                    400,
                    &format!(r#"{{"ok":false,"error":{}}}"#, escape_json_str(&e)),
                ),
            }
        }
        ("GET", "/api/v1/games/status") => {
            let status = games_mgr.status_json();
            send_json(stream, 200, &status);
        }
        ("POST", "/api/v1/games/refresh") => {
            match games_mgr.refresh_from_github() {
                Ok(msg) => {
                    let status = games_mgr.status_json();
                    send_json(
                        stream,
                        200,
                        &format!(r#"{{"ok":true,"message":{},"games":{status}}}"#, escape_json_str(&msg)),
                    );
                }
                Err(e) => {
                    let status = games_mgr.status_json();
                    send_json(
                        stream,
                        500,
                        &format!(r#"{{"ok":false,"error":{},"games":{status}}}"#, escape_json_str(&e)),
                    );
                }
            }
        }
        ("POST", "/api/v1/games/ptrace-setup") => {
            match games_mgr.grant_ptrace_via_pkexec() {
                Ok(msg) => {
                    let status = games_mgr.status_json();
                    send_json(
                        stream,
                        200,
                        &format!(r#"{{"ok":true,"message":{},"games":{status}}}"#, escape_json_str(&msg)),
                    );
                }
                Err(e) => {
                    let status = games_mgr.status_json();
                    send_json(
                        stream,
                        500,
                        &format!(r#"{{"ok":false,"error":{},"games":{status}}}"#, escape_json_str(&e)),
                    );
                }
            }
        }
        ("POST", "/api/v1/games/plugin/toggle") | ("POST", "/api/v1/games/stride") => {
            let parsed = json::parse(body).ok();
            let id = parsed
                .as_ref()
                .and_then(|v| v.get_ci("id").and_then(|s| s.as_str()))
                .unwrap_or("stride_vr");
            let enabled = parsed
                .as_ref()
                .and_then(|v| v.get_ci("enabled").and_then(|b| b.as_bool()))
                .unwrap_or(false);
            match games_mgr.set_mem_plugin_enabled(id, enabled) {
                Ok(()) => {
                    let status = games_mgr.status_json();
                    send_json(stream, 200, &format!(r#"{{"ok":true,"games":{status}}}"#));
                }
                Err(e) => {
                    let status = games_mgr.status_json();
                    send_json(
                        stream,
                        400,
                        &format!(r#"{{"ok":false,"error":{},"games":{status}}}"#, escape_json_str(&e)),
                    );
                }
            }
        }
        ("POST", "/api/v1/games/plugin/capture-weapon") => {
            let parsed = json::parse(body).ok();
            let id = parsed
                .as_ref()
                .and_then(|v| v.get_ci("id").and_then(|s| s.as_str()))
                .unwrap_or("");
            match games_mgr.capture_plugin_weapon(id) {
                Ok(cap) => {
                    let wt_j = cap
                        .weapon_type
                        .map(|v| v.to_string())
                        .unwrap_or_else(|| "null".to_string());
                    send_json(
                        stream,
                        200,
                        &format!(
                            r#"{{"ok":true,"hand":{},"match_key":{},"class_name":{},"object_name":{},"weapon_type":{wt_j}}}"#,
                            escape_json_str(&cap.hand),
                            escape_json_str(&cap.match_key),
                            escape_json_str(&cap.class_name),
                            escape_json_str(&cap.object_name),
                        ),
                    );
                }
                Err(e) => send_json(
                    stream,
                    400,
                    &format!(r#"{{"ok":false,"error":{}}}"#, escape_json_str(&e)),
                ),
            }
        }
        ("POST", "/api/v1/games/plugin/raw") => {
            let parsed = json::parse(body).ok();
            let id = parsed
                .as_ref()
                .and_then(|v| v.get_ci("id").and_then(|s| s.as_str()))
                .unwrap_or("");
            match games_mgr.read_plugin_raw(id) {
                Ok((filename, raw_json)) => send_json(
                    stream,
                    200,
                    &format!(
                        r#"{{"ok":true,"id":{},"filename":{},"json":{}}}"#,
                        escape_json_str(id),
                        escape_json_str(&filename),
                        escape_json_str(&raw_json)
                    ),
                ),
                Err(e) => send_json(
                    stream,
                    404,
                    &format!(r#"{{"ok":false,"error":{}}}"#, escape_json_str(&e)),
                ),
            }
        }
        ("POST", "/api/v1/games/plugin/delete") => {
            let parsed = json::parse(body).ok();
            let id = parsed
                .as_ref()
                .and_then(|v| v.get_ci("id").and_then(|s| s.as_str()))
                .unwrap_or("");
            match games_mgr.delete_plugin(id) {
                Ok(msg) => {
                    let status = games_mgr.status_json();
                    send_json(
                        stream,
                        200,
                        &format!(r#"{{"ok":true,"message":{},"games":{status}}}"#, escape_json_str(&msg)),
                    );
                }
                Err(e) => {
                    let status = games_mgr.status_json();
                    send_json(
                        stream,
                        400,
                        &format!(r#"{{"ok":false,"error":{},"games":{status}}}"#, escape_json_str(&e)),
                    );
                }
            }
        }
        ("POST", "/api/v1/games/plugin/install") => {
            let parsed = json::parse(body).ok();
            let id = parsed
                .as_ref()
                .and_then(|v| v.get_ci("id").and_then(|s| s.as_str()))
                .unwrap_or("");
            let custom_dir = parsed
                .as_ref()
                .and_then(|v| v.get_ci("custom_dir").and_then(|s| s.as_str()))
                .map(String::from);
            match games_mgr.start_mod_install(id, custom_dir) {
                Ok(()) => {
                    let status = games_mgr.status_json();
                    send_json(stream, 200, &format!(r#"{{"ok":true,"games":{status}}}"#));
                }
                Err(e) => {
                    let status = games_mgr.status_json();
                    send_json(
                        stream,
                        400,
                        &format!(r#"{{"ok":false,"error":{},"games":{status}}}"#, escape_json_str(&e)),
                    );
                }
            }
        }
        ("POST", "/api/v1/games/plugin/uninstall") => {
            let parsed = json::parse(body).ok();
            let id = parsed
                .as_ref()
                .and_then(|v| v.get_ci("id").and_then(|s| s.as_str()))
                .unwrap_or("");
            let custom_dir = parsed
                .as_ref()
                .and_then(|v| v.get_ci("custom_dir").and_then(|s| s.as_str()));
            match games_mgr.uninstall_native_mod(id, custom_dir) {
                Ok(msg) => {
                    let status = games_mgr.status_json();
                    send_json(
                        stream,
                        200,
                        &format!(r#"{{"ok":true,"message":{},"games":{status}}}"#, escape_json_str(&msg)),
                    );
                }
                Err(e) => {
                    let status = games_mgr.status_json();
                    send_json(
                        stream,
                        400,
                        &format!(r#"{{"ok":false,"error":{},"games":{status}}}"#, escape_json_str(&e)),
                    );
                }
            }
        }
        ("POST", "/api/v1/games/openxr") => {
            let parsed = json::parse(body).ok();
            let enabled = parsed
                .as_ref()
                .and_then(|v| v.get_ci("enabled").and_then(|b| b.as_bool()))
                .unwrap_or(false);
            let mode = parsed
                .as_ref()
                .and_then(|v| v.get_ci("mode").and_then(|m| m.as_str()).map(String::from));
            match games_mgr.set_openxr(enabled, mode.as_deref()) {
                Ok(()) => {
                    let status = games_mgr.status_json();
                    send_json(stream, 200, &format!(r#"{{"ok":true,"games":{status}}}"#));
                }
                Err(e) => {
                    games_mgr.record_openxr_error(e.clone());
                    let status = games_mgr.status_json();
                    send_json(
                        stream,
                        500,
                        &format!(
                            r#"{{"ok":false,"error":{},"games":{status}}}"#,
                            escape_json_str(&e)
                        ),
                    );
                }
            }
        }
        ("GET", "/api/v1/presets") => {
            let presets = r#"{"presets":["off","pistol","shotgun","rifle_auto","bow","chainsaw","heavy_resistance","soft_wall"]}"#;
            send_json(stream, 200, presets);
        }
        ("GET", "/api/v1/schema") => {
            let schema = r#"{"api":"psvr2-sense-adaptive-triggers","version":1,"transports":{"rest":"http://127.0.0.1:8765/api/v1","websocket":"ws://127.0.0.1:8765/ws","udp_realtime":"127.0.0.1:8766"},"hands":["left","right","both"],"modes":{"off":{},"feedback":{"position":"0..9","strength":"0..8"},"slope_feedback":{"start_position":"0..8","end_position":"1..9","start_strength":"1..8","end_strength":"1..8"},"multi_feedback":{"strengths":"[0..8; 10]"},"weapon":{"start_position":"2..7","end_position":"3..8","strength":"1..8"},"vibration":{"position":"0..9","amplitude":"1..8","frequency":"1..255"},"multi_vibration":{"frequency":"1..255","amplitudes":"[0..8; 10]"},"bow":{"start_position":"0..7","end_position":"1..8","strength":"1..8","snap_force":"1..8"},"galloping":{"start_position":"0..8","end_position":"1..9","first_foot":"0..6","second_foot":"1..7","frequency":"1..255"},"machine":{"start_position":"1..8","end_position":"2..9","amplitude_a":"0..7","amplitude_b":"0..7","frequency":"1..255","period":"0..255"},"raw":{"bytes":"[0..255; 11]"}}}"#;
            send_json(stream, 200, schema);
        }
        ("POST", p) if p.starts_with("/api/v1/haptics/") => {
            let hand_str = p.trim_start_matches("/api/v1/haptics/");
            let Some(hand) = Hand::from_str_loose(hand_str) else {
                send_json(stream, 400, r#"{"ok":false,"error":"invalid hand (use left, right, or both)"}"#);
                return;
            };
            let parsed = json::parse(body).ok();
            let intensity = parsed
                .as_ref()
                .and_then(|v| v.get_ci("intensity"))
                .and_then(|v| v.as_f64())
                .map(|f| {
                    if f > 0.0 && f <= 1.0 {
                        (f * 255.0).round() as u8
                    } else {
                        f.clamp(0.0, 255.0).round() as u8
                    }
                })
                .unwrap_or(210);
            let duration_ms = parsed
                .as_ref()
                .and_then(|v| v.get_ci("duration_ms"))
                .and_then(|v| v.as_i64())
                .unwrap_or(75)
                .clamp(15, 600) as u64;
            pulse_haptic_async(Arc::clone(manager), hand, intensity, duration_ms, "haptics-api");
            let snapshot = manager.lock().unwrap().status_json();
            ws_hub.broadcast_text(&snapshot);
            send_json(
                stream,
                200,
                &format!(
                    r#"{{"ok":true,"hand":"{}","intensity":{intensity},"duration_ms":{duration_ms}}}"#,
                    hand.as_str()
                ),
            );
        }
        ("POST", "/api/v1/reset") => {
            let (res, snapshot) = {
                let mut mgr = manager.lock().unwrap();
                let res = mgr.reset_all("api");
                (res, mgr.status_json())
            };
            ws_hub.broadcast_text(&snapshot);
            send_result(stream, res, &snapshot);
        }
        ("POST", "/api/v1/rescan") => {
            let snapshot = {
                let mut mgr = manager.lock().unwrap();
                mgr.rescan();
                mgr.status_json()
            };
            ws_hub.broadcast_text(&snapshot);
            send_json(stream, 200, &snapshot);
        }
        ("POST", "/api/v1/init") => {
            let hand = json::parse(body)
                .ok()
                .and_then(|v| {
                    v.get_ci("hand")
                        .and_then(|h| h.as_str())
                        .and_then(Hand::from_str_loose)
                })
                .unwrap_or(Hand::Both);
            let (summary, snapshot) = {
                let mut mgr = manager.lock().unwrap();
                let res = mgr.init_feature05(hand).unwrap_or_else(|e| e);
                (res, mgr.status_json())
            };
            ws_hub.broadcast_text(&snapshot);
            let resp = format!(
                r#"{{"ok":true,"result":{},"status":{snapshot}}}"#,
                escape_json_str(&summary)
            );
            send_json(stream, 200, &resp);
        }
        ("POST", "/api/v1/probe") => {
            let hand = json::parse(body)
                .ok()
                .and_then(|v| {
                    v.get_ci("hand")
                        .and_then(|h| h.as_str())
                        .and_then(Hand::from_str_loose)
                })
                .unwrap_or(Hand::Both);
            let (summary, snapshot) = {
                let mut mgr = manager.lock().unwrap();
                let res = mgr.probe_input(hand);
                (res, mgr.status_json())
            };
            ws_hub.broadcast_text(&snapshot);
            let resp = format!(
                r#"{{"ok":true,"result":{},"status":{snapshot}}}"#,
                escape_json_str(&summary)
            );
            send_json(stream, 200, &resp);
        }
        ("POST", p) if p.starts_with("/api/v1/triggers/") => {
            let hand_str = &p["/api/v1/triggers/".len()..];
            let Some(hand) = Hand::from_str_loose(hand_str) else {
                send_json(
                    stream,
                    400,
                    r#"{"ok":false,"error":"invalid hand; use left, right, or both"}"#,
                );
                return;
            };
            let parsed = match json::parse(body) {
                Ok(v) => v,
                Err(e) => {
                    send_json(
                        stream,
                        400,
                        &format!(r#"{{"ok":false,"error":{}}}"#, escape_json_str(&e.to_string())),
                    );
                    return;
                }
            };
            let effect = match TriggerEffect::from_json(&parsed) {
                Ok(e) => e,
                Err(e) => {
                    send_json(
                        stream,
                        400,
                        &format!(r#"{{"ok":false,"error":{}}}"#, escape_json_str(&e)),
                    );
                    return;
                }
            };
            let (res, snapshot) = {
                let mut mgr = manager.lock().unwrap();
                let res = mgr.apply_effect(hand, effect, "api");
                (res, mgr.status_json())
            };
            ws_hub.broadcast_text(&snapshot);
            send_result(stream, res, &snapshot);
        }
        ("POST", p) if p.starts_with("/api/v1/presets/") => {
            let preset_name = &p["/api/v1/presets/".len()..];
            let Some(effect) = TriggerEffect::preset(preset_name) else {
                send_json(stream, 404, r#"{"ok":false,"error":"unknown preset"}"#);
                return;
            };
            let hand = json::parse(body)
                .ok()
                .and_then(|v| {
                    v.get_ci("hand")
                        .and_then(|h| h.as_str())
                        .and_then(Hand::from_str_loose)
                })
                .unwrap_or(Hand::Both);
            let (res, snapshot) = {
                let mut mgr = manager.lock().unwrap();
                let res = mgr.apply_effect(hand, effect, "preset");
                (res, mgr.status_json())
            };
            ws_hub.broadcast_text(&snapshot);
            send_result(stream, res, &snapshot);
        }
        _ => {
            send_json(stream, 404, r#"{"ok":false,"error":"endpoint not found"}"#);
        }
    }
}

fn handle_websocket(
    mut stream: TcpStream,
    ws_key: &str,
    manager: Arc<Mutex<ControllerManager>>,
    ws_hub: WsHub,
) {
    let accept = compute_accept_key(ws_key);
    let handshake = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
    );
    if stream.write_all(handshake.as_bytes()).is_err() {
        return;
    }

    let Ok(writer_clone) = stream.try_clone() else {
        return;
    };
    let writer = Arc::new(Mutex::new(writer_clone));

    let initial = manager.lock().unwrap().status_json();
    if let Ok(mut w) = writer.lock() {
        let _ = w.write_all(&encode_text_frame(&initial));
    }
    ws_hub.add_client(Arc::clone(&writer));

    loop {
        match read_frame(&mut stream) {
            Ok(Some(WsMessage::Text(text))) => {
                if text.trim().is_empty() {
                    continue;
                }
                if let Ok(v) = json::parse(&text) {
                    let action = v
                        .get_ci("action")
                        .and_then(|a| a.as_str())
                        .unwrap_or("set_trigger");
                    let snapshot = {
                        let mut mgr = manager.lock().unwrap();
                        match action {
                            "set_trigger" => {
                                let hand = v
                                    .get_ci("hand")
                                    .and_then(|h| h.as_str())
                                    .and_then(Hand::from_str_loose)
                                    .unwrap_or(Hand::Both);
                                let effect_val = v.get_ci("effect").unwrap_or(&v);
                                if let Ok(effect) = TriggerEffect::from_json(effect_val) {
                                    let _ = mgr.apply_effect(hand, effect, "ws");
                                }
                            }
                            "preset" => {
                                let hand = v
                                    .get_ci("hand")
                                    .and_then(|h| h.as_str())
                                    .and_then(Hand::from_str_loose)
                                    .unwrap_or(Hand::Both);
                                if let Some(name) = v.get_ci("name").and_then(|n| n.as_str()) {
                                    if let Some(effect) = TriggerEffect::preset(name) {
                                        let _ = mgr.apply_effect(hand, effect, "ws-preset");
                                    }
                                }
                            }
                            "reset" => {
                                let _ = mgr.reset_all("ws");
                            }
                            "rescan" => {
                                mgr.rescan();
                            }
                            "init" => {
                                let _ = mgr.init_feature05(Hand::Both);
                            }
                            "probe" => {
                                let _ = mgr.probe_input(Hand::Both);
                            }
                            _ => {}
                        }
                        mgr.status_json()
                    };
                    ws_hub.broadcast_text(&snapshot);
                }
            }
            Ok(Some(WsMessage::Ping(payload))) => {
                if let Ok(mut w) = writer.lock() {
                    let _ = w.write_all(&encode_pong_frame(&payload));
                }
            }
            Ok(Some(WsMessage::Close)) | Ok(None) | Err(_) => break,
        }
    }
}

fn send_result(stream: &mut TcpStream, res: Result<(), String>, snapshot: &str) {
    match res {
        Ok(()) => {
            let body = format!(r#"{{"ok":true,"status":{snapshot}}}"#);
            send_json(stream, 200, &body);
        }
        Err(warn) => {
            let body = format!(
                r#"{{"ok":false,"error":{},"status":{snapshot}}}"#,
                escape_json_str(&warn)
            );
            send_json(stream, 200, &body);
        }
    }
}

fn send_json(stream: &mut TcpStream, status: u16, body: &str) {
    send_response(stream, status, "application/json; charset=utf-8", body);
}

fn send_html(stream: &mut TcpStream, status: u16, body: &str) {
    send_response(stream, status, "text/html; charset=utf-8", body);
}

fn send_response(stream: &mut TcpStream, status: u16, content_type: &str, body: &str) {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        _ => "Internal Server Error",
    };
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: http://127.0.0.1:8765\r\nX-Content-Type-Options: nosniff\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(body.as_bytes());
}
