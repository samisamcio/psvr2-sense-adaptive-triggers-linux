//! Built-in Games Hub controller for `psvr2-triggersd`:
//!   1. Universal OpenXR Smart Mode (enables/disables Khronos implicit OpenXR API Layer + mode config)
//!   2. Zero-Mod Memory Watcher for STRIDE VR (runs read-only UE 4.27 `process_vm_readv` in background)

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use psvr2_core::json::escape_json_str;
use psvr2_core::{ControllerManager, Hand, TriggerEffect};
use psvr2_memwatch::proc_mem::ProcMem;
use psvr2_memwatch::stride::{STRIDE_EXE, STRIDE_UE4_GLOBALS, evaluate_stride_pawn};
use psvr2_memwatch::ue4::Ue4Reader;

use crate::ws::WsHub;

const LAYER_SO_NAME: &str = "libXrApiLayer_psvr2_triggers.so";
const LAYER_MANIFEST_NAME: &str = "XrApiLayer_psvr2_triggers.json";

#[derive(Debug, Clone)]
struct StrideLiveStatus {
    attached: bool,
    pid: Option<i32>,
    permission_error: bool,
    state_text: String,
    left_status: String,
    right_status: String,
}

impl Default for StrideLiveStatus {
    fn default() -> Self {
        Self {
            attached: false,
            pid: None,
            permission_error: false,
            state_text: "Disabled".to_string(),
            left_status: "—".to_string(),
            right_status: "—".to_string(),
        }
    }
}

pub struct GamesManager {
    stride_enabled: Arc<AtomicBool>,
    stride_status: Arc<Mutex<StrideLiveStatus>>,
    openxr_last_error: Mutex<Option<String>>,
    manager: Arc<Mutex<ControllerManager>>,
    ws_hub: WsHub,
}

impl GamesManager {
    pub fn new(manager: Arc<Mutex<ControllerManager>>, ws_hub: WsHub) -> Arc<Self> {
        let initial_stride = load_stride_pref();
        let gm = Arc::new(Self {
            stride_enabled: Arc::new(AtomicBool::new(initial_stride)),
            stride_status: Arc::new(Mutex::new(StrideLiveStatus {
                state_text: if initial_stride {
                    "Waiting for STRIDE VR...".to_string()
                } else {
                    "Disabled".to_string()
                },
                ..Default::default()
            })),
            openxr_last_error: Mutex::new(None),
            manager,
            ws_hub,
        });

        spawn_stride_worker(Arc::clone(&gm));
        gm
    }

    pub fn set_stride_enabled(&self, enabled: bool) {
        let prev = self.stride_enabled.swap(enabled, Ordering::SeqCst);
        save_stride_pref(enabled);

        if !enabled {
            {
                let mut st = self.stride_status.lock().unwrap();
                st.attached = false;
                st.pid = None;
                st.permission_error = false;
                st.state_text = "Disabled".to_string();
                st.left_status = "—".to_string();
                st.right_status = "—".to_string();
            }
            if prev {
                let snapshot = {
                    let mut mgr = self.manager.lock().unwrap();
                    let _ = mgr.reset_all("stride");
                    mgr.status_json()
                };
                self.ws_hub.broadcast_text(&snapshot);
            }
        } else {
            let mut st = self.stride_status.lock().unwrap();
            if !st.attached {
                st.permission_error = false;
                st.state_text = "Waiting for STRIDE VR...".to_string();
            }
        }
    }

    pub fn set_openxr(&self, enabled: bool, mode: Option<&str>) -> Result<(), String> {
        let manifest_path = openxr_manifest_path().ok_or_else(|| "HOME not set".to_string())?;
        let installed_so = installed_layer_so_path().ok_or_else(|| "HOME not set".to_string())?;

        if let Some(m) = mode {
            let clean = match m.to_ascii_lowercase().as_str() {
                "smart" => "smart",
                "haptic_only" | "haptic" => "haptic_only",
                "always_weapon" | "weapon" => "always_weapon",
                "off" => "off",
                _ => "smart",
            };
            write_openxr_mode(clean).map_err(|e| format!("Failed writing OpenXR config: {e}"))?;
        }

        if enabled {
            let src_so = find_bundled_or_installed_layer_so().ok_or_else(|| {
                "libXrApiLayer_psvr2_triggers.so not found (rebuild AppImage or run openxr-layer/install-layer.sh)".to_string()
            })?;

            if let Some(parent) = installed_so.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("Failed creating {}: {e}", parent.display()))?;
            }
            if src_so != installed_so {
                fs::copy(&src_so, &installed_so).map_err(|e| {
                    format!(
                        "Failed copying {} -> {}: {e}",
                        src_so.display(),
                        installed_so.display()
                    )
                })?;
            }

            if let Some(parent) = manifest_path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("Failed creating {}: {e}", parent.display()))?;
            }
            let manifest_json = format!(
                "{{\n    \"file_format_version\": \"1.0.0\",\n    \"api_layer\": {{\n        \"name\": \"XR_APILAYER_PSVR2_triggers\",\n        \"library_path\": {},\n        \"api_version\": \"1.0\",\n        \"implementation_version\": \"1\",\n        \"description\": \"Universal PSVR2 Sense Adaptive Triggers OpenXR API Layer\",\n        \"disable_environment\": \"DISABLE_PSVR2_TRIGGERS_LAYER\"\n    }}\n}}\n",
                escape_json_str(&installed_so.to_string_lossy())
            );
            fs::write(&manifest_path, manifest_json)
                .map_err(|e| format!("Failed writing manifest: {e}"))?;

            // Ensure default config exists
            if openxr_config_path().map(|p| !p.exists()).unwrap_or(false) {
                let _ = write_openxr_mode(mode.unwrap_or("smart"));
            }
        } else if manifest_path.exists() {
            fs::remove_file(&manifest_path)
                .map_err(|e| format!("Failed removing manifest: {e}"))?;
        }

        *self.openxr_last_error.lock().unwrap() = None;
        Ok(())
    }

    pub fn record_openxr_error(&self, err: String) {
        *self.openxr_last_error.lock().unwrap() = Some(err);
    }

    pub fn status_json(&self) -> String {
        let manifest_path = openxr_manifest_path();
        let oxr_enabled = manifest_path.as_ref().map(|p| p.exists()).unwrap_or(false);
        let oxr_mode = read_openxr_mode();
        let oxr_so_avail = find_bundled_or_installed_layer_so().is_some();
        let oxr_err = self.openxr_last_error.lock().unwrap().clone();
        let oxr_cfg = openxr_config_path()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();

        let stride_enabled = self.stride_enabled.load(Ordering::SeqCst);
        let st = self.stride_status.lock().unwrap().clone();
        let ptrace_scope = read_ptrace_scope();

        let pid_json = match st.pid {
            Some(p) => p.to_string(),
            None => "null".to_string(),
        };
        let err_json = match oxr_err {
            Some(ref s) => escape_json_str(s),
            None => "null".to_string(),
        };

        format!(
            r#"{{"openxr":{{"enabled":{oxr_enabled},"mode":{},"layer_so_available":{oxr_so_avail},"config_path":{},"last_error":{err_json}}},"stride":{{"enabled":{stride_enabled},"attached":{},"pid":{pid_json},"ptrace_scope":{ptrace_scope},"permission_error":{},"state_text":{},"left_status":{},"right_status":{}}}}}"#,
            escape_json_str(&oxr_mode),
            escape_json_str(&oxr_cfg),
            st.attached,
            st.permission_error,
            escape_json_str(&st.state_text),
            escape_json_str(&st.left_status),
            escape_json_str(&st.right_status),
        )
    }
}

fn spawn_stride_worker(gm: Arc<GamesManager>) {
    thread::spawn(move || {
        let mut last_left: Option<TriggerEffect> = None;
        let mut last_right: Option<TriggerEffect> = None;

        loop {
            if !gm.stride_enabled.load(Ordering::SeqCst) {
                last_left = None;
                last_right = None;
                thread::sleep(Duration::from_millis(300));
                continue;
            }

            let mem = match ProcMem::attach_by_name(STRIDE_EXE) {
                Ok(m) => m,
                Err(e) => {
                    let is_perm = e.kind() == io::ErrorKind::PermissionDenied;
                    {
                        let mut st = gm.stride_status.lock().unwrap();
                        st.attached = false;
                        st.pid = None;
                        st.permission_error = is_perm;
                        st.state_text = if is_perm {
                            "STRIDE detected, but read permission denied (ptrace_scope=1) — run the one-time setup command below".to_string()
                        } else {
                            "Waiting for STRIDE VR (StrideClient-Win64-Shipping.exe)...".to_string()
                        };
                        st.left_status = "—".to_string();
                        st.right_status = "—".to_string();
                    }
                    thread::sleep(Duration::from_secs(2));
                    continue;
                }
            };

            let pid = mem.pid;
            let Ok(mut ue) = Ue4Reader::new(mem, STRIDE_UE4_GLOBALS) else {
                thread::sleep(Duration::from_secs(2));
                continue;
            };

            eprintln!("[games/stride] Attached read-only to STRIDE VR pid={pid}");
            {
                let mut st = gm.stride_status.lock().unwrap();
                st.attached = true;
                st.pid = Some(pid);
                st.permission_error = false;
                st.state_text = format!("Connected to STRIDE VR (PID {pid})");
            }

            while gm.stride_enabled.load(Ordering::SeqCst) && ue.mem.is_alive() {
                let Ok((_, _, pawn)) = ue.get_local_pawn() else {
                    thread::sleep(Duration::from_millis(250));
                    continue;
                };

                let (left_eff, left_lbl, right_eff, right_lbl) = if pawn < 0x10000 {
                    (
                        TriggerEffect::Off,
                        "In menu / loading -> Off".to_string(),
                        TriggerEffect::Off,
                        "In menu / loading -> Off".to_string(),
                    )
                } else {
                    let (l, r) = evaluate_stride_pawn(&mut ue, pawn);
                    (l.effect, l.label, r.effect, r.label)
                };

                {
                    let mut st = gm.stride_status.lock().unwrap();
                    st.left_status = left_lbl;
                    st.right_status = right_lbl;
                }

                let mut changed = false;
                if last_left.as_ref() != Some(&left_eff) {
                    let mut mgr = gm.manager.lock().unwrap();
                    let _ = mgr.apply_effect(Hand::Left, left_eff.clone(), "stride");
                    last_left = Some(left_eff);
                    changed = true;
                }
                if last_right.as_ref() != Some(&right_eff) {
                    let mut mgr = gm.manager.lock().unwrap();
                    let _ = mgr.apply_effect(Hand::Right, right_eff.clone(), "stride");
                    last_right = Some(right_eff);
                    changed = true;
                }
                if changed {
                    let snap = gm.manager.lock().unwrap().status_json();
                    gm.ws_hub.broadcast_text(&snap);
                }

                thread::sleep(Duration::from_millis(25));
            }

            // Cleanly reset both triggers on exit or disable
            eprintln!("[games/stride] Detached from STRIDE VR (pid={pid}) — resetting triggers");
            last_left = None;
            last_right = None;
            let snap = {
                let mut mgr = gm.manager.lock().unwrap();
                let _ = mgr.reset_all("stride");
                mgr.status_json()
            };
            gm.ws_hub.broadcast_text(&snap);

            {
                let mut st = gm.stride_status.lock().unwrap();
                st.attached = false;
                st.pid = None;
                st.left_status = "—".to_string();
                st.right_status = "—".to_string();
                st.state_text = if gm.stride_enabled.load(Ordering::SeqCst) {
                    "Waiting for STRIDE VR...".to_string()
                } else {
                    "Disabled".to_string()
                };
            }
            thread::sleep(Duration::from_secs(1));
        }
    });
}

fn home_dir() -> Option<PathBuf> {
    env::var_os("HOME").map(PathBuf::from)
}

fn xdg_data_home() -> Option<PathBuf> {
    env::var_os("XDG_DATA_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| home_dir().map(|h| h.join(".local/share")))
}

fn xdg_config_home() -> Option<PathBuf> {
    env::var_os("XDG_CONFIG_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| home_dir().map(|h| h.join(".config")))
}

fn installed_layer_so_path() -> Option<PathBuf> {
    home_dir().map(|h| h.join(".local/lib/psvr2-triggers").join(LAYER_SO_NAME))
}

fn openxr_manifest_path() -> Option<PathBuf> {
    xdg_data_home().map(|d| d.join("openxr/1/api_layers/implicit.d").join(LAYER_MANIFEST_NAME))
}

fn openxr_config_path() -> Option<PathBuf> {
    xdg_config_home().map(|c| c.join("psvr2-triggers/openxr-layer.conf"))
}

fn games_pref_path() -> Option<PathBuf> {
    xdg_config_home().map(|c| c.join("psvr2-triggers/games.conf"))
}

fn find_bundled_or_installed_layer_so() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = env::current_exe() {
        if let Some(bin_dir) = exe.parent() {
            // AppImage layout: AppDir/usr/bin/psvr2-triggersd -> AppDir/usr/lib/libXrApiLayer_...
            if let Some(usr_dir) = bin_dir.parent() {
                candidates.push(usr_dir.join("lib").join(LAYER_SO_NAME));
            }
            // target/release/libXrApiLayer_...
            candidates.push(bin_dir.join(LAYER_SO_NAME));
        }
    }
    if let Some(inst) = installed_layer_so_path() {
        candidates.push(inst);
    }
    candidates.into_iter().find(|p| p.is_file())
}

fn read_openxr_mode() -> String {
    let Some(path) = openxr_config_path() else {
        return "smart".to_string();
    };
    let Ok(content) = fs::read_to_string(path) else {
        return "smart".to_string();
    };
    for line in content.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = t.split_once('=') {
            if k.trim().eq_ignore_ascii_case("mode") {
                return v.trim().to_string();
            }
        }
    }
    "smart".to_string()
}

fn write_openxr_mode(mode: &str) -> io::Result<()> {
    let Some(path) = openxr_config_path() else {
        return Ok(());
    };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    if path.exists() {
        let content = fs::read_to_string(&path)?;
        let mut out = Vec::new();
        let mut replaced = false;
        for line in content.lines() {
            let t = line.trim();
            if !t.starts_with('#') {
                if let Some((k, _)) = t.split_once('=') {
                    if k.trim().eq_ignore_ascii_case("mode") {
                        out.push(format!("mode={mode}"));
                        replaced = true;
                        continue;
                    }
                }
            }
            out.push(line.to_string());
        }
        if !replaced {
            out.push(format!("mode={mode}"));
        }
        fs::write(&path, out.join("\n") + "\n")
    } else {
        let default_cfg = format!(
            "# PSVR2 Sense Adaptive Triggers — Universal OpenXR API Layer Config\n\
             mode={mode}\n\
             udp_host=127.0.0.1\n\
             udp_port=8766\n\
             weapon_strength=6\n\
             heavy_strength=8\n\
             armed_timeout_ms=8000\n\
             # Comma-separated app names to skip (e.g. games using a native mod or Memory Watcher):\n\
             disable_apps=SUPERHOT VR, StrideClient\n"
        );
        fs::write(&path, default_cfg)
    }
}

fn load_stride_pref() -> bool {
    let Some(path) = games_pref_path() else {
        return false;
    };
    let Ok(content) = fs::read_to_string(path) else {
        return false;
    };
    for line in content.lines() {
        if let Some((k, v)) = line.trim().split_once('=') {
            if k.trim().eq_ignore_ascii_case("stride_enabled") {
                return v.trim().eq_ignore_ascii_case("true") || v.trim() == "1";
            }
        }
    }
    false
}

fn save_stride_pref(enabled: bool) {
    let Some(path) = games_pref_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(
        path,
        format!("stride_enabled={}\n", if enabled { "true" } else { "false" }),
    );
}

fn read_ptrace_scope() -> i32 {
    fs::read_to_string(Path::new("/proc/sys/kernel/yama/ptrace_scope"))
        .ok()
        .and_then(|s| s.trim().parse::<i32>().ok())
        .unwrap_or(1)
}
