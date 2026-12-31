//! `psvr2-triggersd` — Custom PSVR2 Sense Bluetooth Adaptive Triggers API Daemon for CachyOS.

mod games;
mod http;
mod udp_api;
mod wizard_api;
mod ws;

use std::env;
use std::fs;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use psvr2_core::{ControllerManager, ManagerConfig};
use ws::WsHub;

const DISCOVERY_FILE: &str = "/tmp/psvr2-triggers-api.json";

fn main() {
    let mut http_bind = "127.0.0.1:8765".to_string();
    let mut udp_bind = "127.0.0.1:8766".to_string();
    let mut config = ManagerConfig::default();

    let args: Vec<String> = env::args().collect();
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--http-bind" | "--bind" | "--http" if i + 1 < args.len() => {
                http_bind = args[i + 1].clone();
                i += 2;
            }
            "--udp-bind" | "--udp" if i + 1 < args.len() => {
                udp_bind = args[i + 1].clone();
                i += 2;
            }
            "--no-auto-init" => {
                config.auto_init_feature05 = false;
                i += 1;
            }
            "--no-mcu-echo" => {
                config.read_mcu_confirmation = false;
                i += 1;
            }
            "-h" | "--help" => {
                print_help();
                return;
            }
            other => {
                eprintln!("Unknown argument: {other}");
                print_help();
                std::process::exit(2);
            }
        }
    }

    write_discovery_file(&http_bind, &udp_bind);

    eprintln!("==============================================================");
    eprintln!("  PSVR2 Sense Adaptive Triggers API (psvr2-triggersd)");
    eprintln!("  BT 0x31 @ offset 7 (flag 0x04) + CRC-32 | Monado-Safe");
    eprintln!("==============================================================");
    eprintln!("  Web UI & REST API        : http://{http_bind}");
    eprintln!("  WebSocket (live)         : ws://{http_bind}/ws");
    eprintln!("  Realtime Game UDP API    : udp://{udp_bind}");
    eprintln!("  Mod Discovery File       : {DISCOVERY_FILE}");
    eprintln!("  Auto Feature 0x05 (64B)  : {}", config.auto_init_feature05);
    eprintln!("==============================================================");

    let manager = Arc::new(Mutex::new(ControllerManager::new(config)));
    let ws_hub = WsHub::new();
    let games_mgr = games::GamesManager::new(Arc::clone(&manager), ws_hub.clone());
    let wizard_mgr = Arc::new(wizard_api::WizardManager::new());

    // Background Bluetooth hotplug watcher (rescans /sys/class/hidraw every 2s).
    {
        let mgr_bg = Arc::clone(&manager);
        let hub_bg = ws_hub.clone();
        std::thread::spawn(move || {
            let mut prev_state = (false, false, 0usize);
            loop {
                std::thread::sleep(Duration::from_secs(2));
                let maybe_snapshot = {
                    let mut mgr = mgr_bg.lock().unwrap();
                    mgr.rescan();
                    let now_state = (
                        mgr.left.is_connected(),
                        mgr.right.is_connected(),
                        mgr.sony_hid_devices.len(),
                    );
                    if now_state != prev_state {
                        prev_state = now_state;
                        Some(mgr.status_json())
                    } else {
                        None
                    }
                };
                if let Some(snap) = maybe_snapshot {
                    hub_bg.broadcast_text(&snap);
                }
            }
        });
    }

    if let Err(e) = udp_api::spawn_udp_api(udp_bind.clone(), Arc::clone(&manager), ws_hub.clone()) {
        eprintln!("[udp-api] WARNING: could not bind udp://{udp_bind}: {e}");
    }

    if let Err(e) = http::run_http_server(&http_bind, manager, ws_hub, games_mgr, wizard_mgr) {
        eprintln!("[api] Fatal error binding http://{http_bind}: {e}");
        std::process::exit(1);
    }
}

fn write_discovery_file(http_bind: &str, udp_bind: &str) {
    let pid = std::process::id();
    let content = format!(
        "{{\n  \"api\": \"psvr2-sense-adaptive-triggers\",\n  \"version\": 1,\n  \"pid\": {pid},\n  \"http\": \"http://{http_bind}\",\n  \"ws\": \"ws://{http_bind}/ws\",\n  \"udp\": \"{udp_bind}\"\n}}\n"
    );
    let _ = fs::write(DISCOVERY_FILE, content);
}

fn print_help() {
    println!(
        "psvr2-triggersd — Custom PSVR2 Sense Adaptive Triggers API Daemon for CachyOS\n\n\
         OPTIONS:\n\
           --bind <ADDR:PORT>      HTTP/REST/WS/WebUI bind address (default: 127.0.0.1:8765)\n\
           --udp-bind <ADDR:PORT>  Realtime game/mod UDP JSON address (default: 127.0.0.1:8766)\n\
           --no-auto-init          Do not automatically read 64B Feature Report 0x05 on connect\n\
           --no-mcu-echo           Skip post-write MCU input confirmation read on HTTP API\n\
           -h, --help              Show this help"
    );
}
