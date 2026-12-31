//! Built-in Games & Plugin Hub for `psvr2-triggersd`:
//!   1. Dynamic JSON Plugin Loader (`~/.config/psvr2-triggers/plugins/*.json`, pre-seeded from AppImage)
//!   2. One-Click "Refresh from GitHub" catalog sync (`plugins/catalog.json` on GitHub)
//!   3. Generic Read-Only UE4 Memory Watcher runner (drives any `ue4_memory` JSON plugin via `process_vm_readv`)
//!   4. One-Click `pkexec` Linux `ptrace_scope` setup (native desktop password prompt)
//!   5. One-Click Native Mod Auto-Installer (auto-detects Steam libraries, installs MelonLoader + .NET 6 + Mod DLL)
//!   6. One-Click Universal OpenXR Smart Mode toggle (`XR_APILAYER_PSVR2_triggers`)

use std::collections::{BTreeMap, HashSet};
use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use psvr2_core::json::{self, JsonValue, escape_json_str};
use psvr2_core::{pulse_haptic_async, ControllerManager, Hand, TriggerEffect};
use psvr2_memwatch::plugin::{
    CapturedLiveWeapon, GamePlugin, HandRecoilState, NativeModPlugin, PluginHandEval,
    capture_live_unity_weapon, capture_live_weapon, evaluate_ue4_plugin_pawn,
    evaluate_unity_plugin_stateful,
};
use psvr2_memwatch::proc_mem::ProcMem;
use psvr2_memwatch::ue4::Ue4Reader;
use psvr2_memwatch::unity::UnityReader;

use crate::ws::WsHub;

const LAYER_SO_NAME: &str = "libXrApiLayer_psvr2_triggers.so";
const LAYER_MANIFEST_NAME: &str = "XrApiLayer_psvr2_triggers.json";
const GITHUB_RAW_BASE: &str =
    "https://raw.githubusercontent.com/samisamcio/psvr2-sense-adaptive-triggers-linux/main/plugins";

#[derive(Debug, Clone)]
struct MemPluginRuntime {
    attached: bool,
    pid: Option<i32>,
    permission_error: bool,
    state_text: String,
    left_status: String,
    right_status: String,
    left_class: String,
    right_class: String,
}

impl Default for MemPluginRuntime {
    fn default() -> Self {
        Self {
            attached: false,
            pid: None,
            permission_error: false,
            state_text: "Disabled".to_string(),
            left_status: "—".to_string(),
            right_status: "—".to_string(),
            left_class: String::new(),
            right_class: String::new(),
        }
    }
}

#[derive(Debug, Clone, Default)]
struct ModInstallRuntime {
    busy: bool,
    status: String,
    error: Option<String>,
}

struct HubInner {
    plugins: Vec<GamePlugin>,
    config_version: u64,
    enabled_mem_ids: HashSet<String>,
    mem_runtime: BTreeMap<String, MemPluginRuntime>,
    mod_runtime: BTreeMap<String, ModInstallRuntime>,
    last_sync_msg: String,
    openxr_last_error: Option<String>,
    ptrace_last_msg: Option<String>,
}

pub struct GamesManager {
    inner: Arc<Mutex<HubInner>>,
    manager: Arc<Mutex<ControllerManager>>,
    ws_hub: WsHub,
}

impl GamesManager {
    pub fn new(manager: Arc<Mutex<ControllerManager>>, ws_hub: WsHub) -> Arc<Self> {
        seed_bundled_plugins_if_needed();
        let enabled_mem_ids = load_enabled_plugins_pref();
        let plugins = load_all_local_plugins();

        let mut mem_runtime = BTreeMap::new();
        for p in &plugins {
            if let Some((id, proc_name)) = mem_plugin_id_and_process(p) {
                let en = enabled_mem_ids.contains(id);
                mem_runtime.insert(
                    id.to_string(),
                    MemPluginRuntime {
                        state_text: if en {
                            format!("Waiting for {proc_name}...")
                        } else {
                            "Disabled".to_string()
                        },
                        ..Default::default()
                    },
                );
            }
        }

        let gm = Arc::new(Self {
            inner: Arc::new(Mutex::new(HubInner {
                plugins,
                config_version: 1,
                enabled_mem_ids,
                mem_runtime,
                mod_runtime: BTreeMap::new(),
                last_sync_msg: "Loaded local plugins (click Refresh to sync from GitHub)".to_string(),
                openxr_last_error: None,
                ptrace_last_msg: None,
            })),
            manager,
            ws_hub,
        });

        spawn_memory_plugins_worker(Arc::clone(&gm));
        gm
    }

    pub fn set_mem_plugin_enabled(&self, plugin_id: &str, enabled: bool) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap();
        let proc_name = inner
            .plugins
            .iter()
            .find_map(|p| {
                mem_plugin_id_and_process(p)
                    .filter(|(id, _)| *id == plugin_id)
                    .map(|(_, proc_name)| proc_name.to_string())
            })
            .ok_or_else(|| format!("Unknown memory plugin '{plugin_id}'"))?;

        let was_enabled = inner.enabled_mem_ids.contains(plugin_id);
        if enabled {
            inner.enabled_mem_ids.insert(plugin_id.to_string());
            let rt = inner.mem_runtime.entry(plugin_id.to_string()).or_default();
            if !rt.attached {
                rt.permission_error = false;
                rt.state_text = format!("Waiting for {proc_name}...");
            }
        } else {
            inner.enabled_mem_ids.remove(plugin_id);
            let rt = inner.mem_runtime.entry(plugin_id.to_string()).or_default();
            rt.attached = false;
            rt.pid = None;
            rt.permission_error = false;
            rt.state_text = "Disabled".to_string();
            rt.left_status = "—".to_string();
            rt.right_status = "—".to_string();
        }
        save_enabled_plugins_pref(&inner.enabled_mem_ids);
        drop(inner);

        if !enabled && was_enabled {
            let snap = {
                let mut mgr = self.manager.lock().unwrap();
                let _ = mgr.reset_all("memwatch");
                mgr.status_json()
            };
            self.ws_hub.broadcast_text(&snap);
        }
        Ok(())
    }

    /// Deletes a plugin `.json` file from `~/.config/psvr2-triggers/plugins/` and unloads it.
    pub fn delete_plugin(&self, plugin_id: &str) -> Result<String, String> {
        let dir = user_plugins_dir().ok_or_else(|| "HOME not set".to_string())?;
        let mut removed_file: Option<String> = None;

        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                let Some(fname) = path.file_name().and_then(|n| n.to_str()) else { continue };
                if fname == "catalog.json" || !is_safe_plugin_filename(fname) {
                    continue;
                }
                let matches_id = GamePlugin::from_file(&path)
                    .map(|p| p.id() == plugin_id)
                    .unwrap_or(false)
                    || fname == format!("{plugin_id}.json");
                if matches_id {
                    fs::remove_file(&path)
                        .map_err(|e| format!("Failed deleting {}: {e}", path.display()))?;
                    removed_file = Some(fname.to_string());
                    break;
                }
            }
        }

        let was_enabled = {
            let mut inner = self.inner.lock().unwrap();
            let was = inner.enabled_mem_ids.remove(plugin_id);
            inner.mem_runtime.remove(plugin_id);
            inner.mod_runtime.remove(plugin_id);
            save_enabled_plugins_pref(&inner.enabled_mem_ids);
            was
        };

        self.reload_local_plugins();

        if was_enabled {
            let snap = {
                let mut mgr = self.manager.lock().unwrap();
                let _ = mgr.reset_all("memwatch");
                mgr.status_json()
            };
            self.ws_hub.broadcast_text(&snap);
        }

        match removed_file {
            Some(f) => Ok(format!("Deleted plugin '{plugin_id}' ({f})")),
            None => Err(format!("Plugin file for '{plugin_id}' not found")),
        }
    }

    /// Captures the live held weapon class / WeaponType from a running UE4 or Unity game for Edit Plugin.
    pub fn capture_plugin_weapon(&self, plugin_id: &str) -> Result<CapturedLiveWeapon, String> {
        let plugin = {
            let inner = self.inner.lock().unwrap();
            inner
                .plugins
                .iter()
                .find(|p| p.id() == plugin_id)
                .cloned()
                .ok_or_else(|| format!("Unknown plugin '{plugin_id}'"))?
        };
        match plugin {
            GamePlugin::Ue4Memory(u) => capture_live_weapon(&u),
            GamePlugin::UnityMemory(u) => capture_live_unity_weapon(&u),
            GamePlugin::NativeMod(_) => {
                Err("Live weapon capture is only supported for UE4 / Unity memory plugins".to_string())
            }
        }
    }

    /// Reads the raw `.json` source of a local plugin by ID for editing in the UI.
    pub fn read_plugin_raw(&self, plugin_id: &str) -> Result<(String, String), String> {
        let dir = user_plugins_dir().ok_or_else(|| "HOME not set".to_string())?;
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                let Some(fname) = path.file_name().and_then(|n| n.to_str()) else { continue };
                if fname == "catalog.json" || !is_safe_plugin_filename(fname) {
                    continue;
                }
                let Ok(raw) = fs::read_to_string(&path) else { continue };
                let matches = GamePlugin::from_json_str(&raw)
                    .map(|p| p.id() == plugin_id)
                    .unwrap_or(false)
                    || fname == format!("{plugin_id}.json");
                if matches {
                    return Ok((fname.to_string(), raw));
                }
            }
        }
        Err(format!("Plugin '{plugin_id}' not found on disk"))
    }

    /// Refreshes the plugin catalog directly from GitHub (`plugins/catalog.json` + each plugin file).
    pub fn refresh_from_github(&self) -> Result<String, String> {
        let dir = user_plugins_dir().ok_or_else(|| "HOME not set".to_string())?;
        fs::create_dir_all(&dir).map_err(|e| format!("Failed creating plugins dir: {e}"))?;

        let catalog_url = format!("{GITHUB_RAW_BASE}/catalog.json");
        let catalog_raw = curl_fetch_text(&catalog_url)?;
        let catalog = json::parse(&catalog_raw)
            .map_err(|e| format!("Invalid catalog.json from GitHub: {e}"))?;

        let Some(JsonValue::Array(files)) = catalog.get_ci("plugins") else {
            return Err("catalog.json is missing 'plugins' array".to_string());
        };

        let mut synced = 0usize;
        let mut errors = Vec::new();
        for item in files {
            let Some(fname) = item.as_str() else { continue };
            if !is_safe_plugin_filename(fname) {
                errors.push(format!("skipped unsafe filename '{fname}'"));
                continue;
            }
            let url = format!("{GITHUB_RAW_BASE}/{fname}");
            match curl_fetch_text(&url) {
                Ok(content) => match GamePlugin::from_json_str(&content) {
                    Ok(_) => {
                        if let Err(e) = fs::write(dir.join(fname), content) {
                            errors.push(format!("{fname}: write error: {e}"));
                        } else {
                            synced += 1;
                        }
                    }
                    Err(e) => errors.push(format!("{fname}: invalid plugin JSON: {e}")),
                },
                Err(e) => errors.push(format!("{fname}: {e}")),
            }
        }

        // Reload all local plugins from disk (preserves custom local JSON plugins too!)
        let reloaded = load_all_local_plugins();
        let msg = if errors.is_empty() {
            format!("Synced {synced} plugin(s) from GitHub ({} total loaded)", reloaded.len())
        } else {
            format!(
                "Synced {synced} plugin(s) with warnings: {}",
                errors.join("; ")
            )
        };

        {
            let mut inner = self.inner.lock().unwrap();
            inner.plugins = reloaded;
            inner.config_version = inner.config_version.wrapping_add(1);
            let enabled_snapshot = inner.enabled_mem_ids.clone();
            let plugins_snapshot: Vec<(String, String)> = inner
                .plugins
                .iter()
                .filter_map(|p| {
                    mem_plugin_id_and_process(p).map(|(id, pr)| (id.to_string(), pr.to_string()))
                })
                .collect();
            for (id, proc_name) in plugins_snapshot {
                let en = enabled_snapshot.contains(&id);
                inner
                    .mem_runtime
                    .entry(id)
                    .or_insert_with(|| MemPluginRuntime {
                        state_text: if en {
                            format!("Waiting for {proc_name}...")
                        } else {
                            "Disabled".to_string()
                        },
                        ..Default::default()
                    });
            }
            inner.last_sync_msg = msg.clone();
        }

        Ok(msg)
    }

    pub fn reload_local_plugins(&self) {
        let reloaded = load_all_local_plugins();
        let mut inner = self.inner.lock().unwrap();
        inner.plugins = reloaded;
        inner.config_version = inner.config_version.wrapping_add(1);
        let enabled_snapshot = inner.enabled_mem_ids.clone();
        let plugins_snapshot: Vec<(String, String)> = inner
            .plugins
            .iter()
            .filter_map(|p| {
                mem_plugin_id_and_process(p).map(|(id, pr)| (id.to_string(), pr.to_string()))
            })
            .collect();
        for (id, proc_name) in plugins_snapshot {
            let en = enabled_snapshot.contains(&id);
            inner
                .mem_runtime
                .entry(id)
                .or_insert_with(|| MemPluginRuntime {
                    state_text: if en {
                        format!("Waiting for {proc_name}...")
                    } else {
                        "Disabled".to_string()
                    },
                    ..Default::default()
                });
        }
    }

    /// Runs native desktop `pkexec` password prompt to configure `kernel.yama.ptrace_scope = 0` persistently.
    pub fn grant_ptrace_via_pkexec(&self) -> Result<String, String> {
        let out = Command::new("pkexec")
            .args([
                "sh",
                "-c",
                "printf 'kernel.yama.ptrace_scope = 0\\n' > /etc/sysctl.d/10-ptrace-psvr2.conf && sysctl -w kernel.yama.ptrace_scope=0",
            ])
            .output()
            .map_err(|e| format!("Failed launching pkexec: {e}"))?;

        if out.status.success() {
            let msg = "Memory read permission granted (ptrace_scope = 0, persistent across reboots)!".to_string();
            self.inner.lock().unwrap().ptrace_last_msg = Some(msg.clone());
            Ok(msg)
        } else {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            let msg = if stderr.is_empty() {
                "Password prompt cancelled or failed.".to_string()
            } else {
                format!("pkexec failed: {stderr}")
            };
            self.inner.lock().unwrap().ptrace_last_msg = Some(msg.clone());
            Err(msg)
        }
    }

    /// Starts asynchronous one-click auto-installation of a `native_mod` plugin (e.g. SUPERHOT VR).
    pub fn start_mod_install(&self, plugin_id: &str, custom_dir: Option<String>) -> Result<(), String> {
        let plugin = {
            let mut inner = self.inner.lock().unwrap();
            let found = inner
                .plugins
                .iter()
                .find_map(|p| match p {
                    GamePlugin::NativeMod(m) if m.id == plugin_id => Some(m.clone()),
                    _ => None,
                })
                .ok_or_else(|| format!("Unknown native mod plugin '{plugin_id}'"))?;

            let rt = inner.mod_runtime.entry(plugin_id.to_string()).or_default();
            if rt.busy {
                return Err("Installation already in progress".to_string());
            }
            rt.busy = true;
            rt.error = None;
            rt.status = "Locating Steam game folder...".to_string();
            found
        };

        let inner_arc = Arc::clone(&self.inner);
        let pid = plugin.id.clone();
        thread::spawn(move || {
            let set_status = |msg: &str| {
                let mut g = inner_arc.lock().unwrap();
                let rt = g.mod_runtime.entry(pid.clone()).or_default();
                rt.status = msg.to_string();
            };

            let res = run_native_mod_install(&plugin, custom_dir.as_deref(), &set_status);
            let mut g = inner_arc.lock().unwrap();
            let rt = g.mod_runtime.entry(pid).or_default();
            rt.busy = false;
            match res {
                Ok(done_msg) => {
                    rt.status = done_msg;
                    rt.error = None;
                }
                Err(err) => {
                    rt.status = "Installation failed".to_string();
                    rt.error = Some(err);
                }
            }
        });

        Ok(())
    }

    pub fn uninstall_native_mod(&self, plugin_id: &str, custom_dir: Option<&str>) -> Result<String, String> {
        let plugin = {
            let inner = self.inner.lock().unwrap();
            inner
                .plugins
                .iter()
                .find_map(|p| match p {
                    GamePlugin::NativeMod(m) if m.id == plugin_id => Some(m.clone()),
                    _ => None,
                })
                .ok_or_else(|| format!("Unknown native mod plugin '{plugin_id}'"))?
        };

        let game_dir = resolve_game_dir(&plugin, custom_dir)
            .ok_or_else(|| format!("Could not find '{}' installation folder", plugin.steam_folder))?;
        let dll_path = game_dir.join("Mods").join(&plugin.mod_dll_name);
        if dll_path.exists() {
            fs::remove_file(&dll_path)
                .map_err(|e| format!("Failed removing {}: {e}", dll_path.display()))?;
        }
        let msg = format!("Removed {}", plugin.mod_dll_name);
        {
            let mut inner = self.inner.lock().unwrap();
            let rt = inner.mod_runtime.entry(plugin_id.to_string()).or_default();
            rt.status = msg.clone();
            rt.error = None;
        }
        Ok(msg)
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

            if openxr_config_path().map(|p| !p.exists()).unwrap_or(false) {
                let _ = write_openxr_mode(mode.unwrap_or("smart"));
            }
        } else if manifest_path.exists() {
            fs::remove_file(&manifest_path)
                .map_err(|e| format!("Failed removing manifest: {e}"))?;
        }

        self.inner.lock().unwrap().openxr_last_error = None;
        Ok(())
    }

    pub fn record_openxr_error(&self, err: String) {
        self.inner.lock().unwrap().openxr_last_error = Some(err);
    }

    pub fn status_json(&self) -> String {
        let manifest_path = openxr_manifest_path();
        let oxr_enabled = manifest_path.as_ref().map(|p| p.exists()).unwrap_or(false);
        let oxr_mode = read_openxr_mode();
        let oxr_so_avail = find_bundled_or_installed_layer_so().is_some();
        let oxr_cfg = openxr_config_path()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let plugins_dir_str = user_plugins_dir()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let ptrace_scope = read_ptrace_scope();

        let inner = self.inner.lock().unwrap();
        let oxr_err_json = match inner.openxr_last_error {
            Some(ref s) => escape_json_str(s),
            None => "null".to_string(),
        };
        let ptrace_msg_json = match inner.ptrace_last_msg {
            Some(ref s) => escape_json_str(s),
            None => "null".to_string(),
        };

        let mut plugins_json = Vec::new();
        for p in &inner.plugins {
            match p {
                GamePlugin::Ue4Memory(u) => {
                    let enabled = inner.enabled_mem_ids.contains(&u.id);
                    let rt = inner
                        .mem_runtime
                        .get(&u.id)
                        .cloned()
                        .unwrap_or_default();
                    let pid_j = rt.pid.map(|v| v.to_string()).unwrap_or_else(|| "null".to_string());
                    let prof_list: Vec<String> = u
                        .profiles
                        .iter()
                        .map(|(_, entry)| {
                            escape_json_str(&format!("{}: {}", entry.label, entry.effect.mode_name()))
                        })
                        .collect();
                    plugins_json.push(format!(
                        r#"{{"id":{},"name":{},"type":"ue4_memory","version":{},"author":{},"official":{},"singleplayer_only":{},"engine":{},"description":{},"process":{},"enabled":{enabled},"attached":{},"pid":{pid_j},"permission_error":{},"state_text":{},"left_status":{},"right_status":{},"left_class":{},"right_class":{},"profiles":[{}]}}"#,
                        escape_json_str(&u.id),
                        escape_json_str(&u.name),
                        escape_json_str(&u.version),
                        escape_json_str(&u.author),
                        u.official,
                        u.singleplayer_only,
                        escape_json_str(&u.engine),
                        escape_json_str(&u.description),
                        escape_json_str(&u.process),
                        rt.attached,
                        rt.permission_error,
                        escape_json_str(&rt.state_text),
                        escape_json_str(&rt.left_status),
                        escape_json_str(&rt.right_status),
                        escape_json_str(&rt.left_class),
                        escape_json_str(&rt.right_class),
                        prof_list.join(",")
                    ));
                }
                GamePlugin::UnityMemory(u) => {
                    let enabled = inner.enabled_mem_ids.contains(&u.id);
                    let rt = inner
                        .mem_runtime
                        .get(&u.id)
                        .cloned()
                        .unwrap_or_default();
                    let pid_j = rt.pid.map(|v| v.to_string()).unwrap_or_else(|| "null".to_string());
                    let prof_list: Vec<String> = u
                        .profiles
                        .iter()
                        .map(|(_, entry)| {
                            escape_json_str(&format!("{}: {}", entry.label, entry.effect.mode_name()))
                        })
                        .collect();
                    plugins_json.push(format!(
                        r#"{{"id":{},"name":{},"type":"unity_memory","version":{},"author":{},"official":{},"singleplayer_only":{},"engine":{},"description":{},"process":{},"enabled":{enabled},"attached":{},"pid":{pid_j},"permission_error":{},"state_text":{},"left_status":{},"right_status":{},"left_class":{},"right_class":{},"profiles":[{}]}}"#,
                        escape_json_str(&u.id),
                        escape_json_str(&u.name),
                        escape_json_str(&u.version),
                        escape_json_str(&u.author),
                        u.official,
                        u.singleplayer_only,
                        escape_json_str(&u.engine),
                        escape_json_str(&u.description),
                        escape_json_str(&u.process),
                        rt.attached,
                        rt.permission_error,
                        escape_json_str(&rt.state_text),
                        escape_json_str(&rt.left_status),
                        escape_json_str(&rt.right_status),
                        escape_json_str(&rt.left_class),
                        escape_json_str(&rt.right_class),
                        prof_list.join(",")
                    ));
                }
                GamePlugin::NativeMod(m) => {
                    let game_dir = resolve_game_dir(m, None);
                    let game_found = game_dir.is_some();
                    let game_dir_str = game_dir
                        .as_ref()
                        .map(|p| p.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let ml_ok = game_dir
                        .as_ref()
                        .map(|d| d.join("winhttp.dll").is_file())
                        .unwrap_or(false);
                    let dn_ok = game_dir
                        .as_ref()
                        .map(|d| d.join("MelonLoader/Dependencies/dotnet/dotnet.exe").is_file())
                        .unwrap_or(false);
                    let mod_ok = game_dir
                        .as_ref()
                        .map(|d| d.join("Mods").join(&m.mod_dll_name).is_file())
                        .unwrap_or(false);
                    let rt = inner
                        .mod_runtime
                        .get(&m.id)
                        .cloned()
                        .unwrap_or_default();
                    let err_j = rt
                        .error
                        .as_ref()
                        .map(|s| escape_json_str(s))
                        .unwrap_or_else(|| "null".to_string());

                    plugins_json.push(format!(
                        r#"{{"id":{},"name":{},"type":"native_mod","version":{},"author":{},"official":{},"engine":{},"description":{},"steam_folder":{},"game_found":{game_found},"game_dir":{},"melonloader_installed":{ml_ok},"dotnet6_installed":{dn_ok},"mod_installed":{mod_ok},"mod_dll_name":{},"steam_launch_options":{},"config_hint":{},"install_busy":{},"install_status":{},"install_error":{err_j}}}"#,
                        escape_json_str(&m.id),
                        escape_json_str(&m.name),
                        escape_json_str(&m.version),
                        escape_json_str(&m.author),
                        m.official,
                        escape_json_str(&m.engine),
                        escape_json_str(&m.description),
                        escape_json_str(&m.steam_folder),
                        escape_json_str(&game_dir_str),
                        escape_json_str(&m.mod_dll_name),
                        escape_json_str(&m.steam_launch_options),
                        escape_json_str(&m.config_hint),
                        rt.busy,
                        escape_json_str(&rt.status),
                    ));
                }
            }
        }

        format!(
            r#"{{"ptrace_scope":{ptrace_scope},"ptrace_msg":{ptrace_msg_json},"sync":{{"last_msg":{},"plugins_dir":{},"catalog_url":{}}},"openxr":{{"enabled":{oxr_enabled},"mode":{},"layer_so_available":{oxr_so_avail},"config_path":{},"last_error":{oxr_err_json}}},"plugins":[{}]}}"#,
            escape_json_str(&inner.last_sync_msg),
            escape_json_str(&plugins_dir_str),
            escape_json_str(&format!("{GITHUB_RAW_BASE}/catalog.json")),
            escape_json_str(&oxr_mode),
            escape_json_str(&oxr_cfg),
            plugins_json.join(",")
        )
    }
}

fn mem_plugin_id_and_process(p: &GamePlugin) -> Option<(&str, &str)> {
    match p {
        GamePlugin::Ue4Memory(u) => Some((&u.id, &u.process)),
        GamePlugin::UnityMemory(u) => Some((&u.id, &u.process)),
        GamePlugin::NativeMod(_) => None,
    }
}

// -----------------------------------------------------------------------------
// Generic Background Worker for ALL enabled `ue4_memory` & `unity_memory` JSON plugins
// -----------------------------------------------------------------------------

fn spawn_memory_plugins_worker(gm: Arc<GamesManager>) {
    thread::spawn(move || {
        loop {
            let active_plugins: Vec<GamePlugin> = {
                let inner = gm.inner.lock().unwrap();
                inner
                    .plugins
                    .iter()
                    .filter(|p| {
                        matches!(p, GamePlugin::Ue4Memory(_) | GamePlugin::UnityMemory(_))
                            && inner.enabled_mem_ids.contains(p.id())
                    })
                    .cloned()
                    .collect()
            };

            if active_plugins.is_empty() {
                thread::sleep(Duration::from_millis(400));
                continue;
            }

            let mut attached_any = false;
            for item in &active_plugins {
                match item {
                    GamePlugin::Ue4Memory(plugin) => {
                        let mem = match ProcMem::attach_by_name(&plugin.process) {
                            Ok(m) => m,
                            Err(e) => {
                                record_wait_or_perm(&gm, &plugin.id, &plugin.name, &plugin.process, &e);
                                continue;
                            }
                        };

                        let pid = mem.pid;
                        let Ok(mut ue) = Ue4Reader::new(mem, plugin.globals) else {
                            continue;
                        };

                        attached_any = true;
                        eprintln!("[plugins/{}] Attached read-only (UE4) to {} pid={pid}", plugin.id, plugin.name);
                        {
                            let mut inner = gm.inner.lock().unwrap();
                            let rt = inner.mem_runtime.entry(plugin.id.clone()).or_default();
                            rt.attached = true;
                            rt.pid = Some(pid);
                            rt.permission_error = false;
                            rt.state_text = format!("Connected to {} (PID {pid})", plugin.name);
                        }

                        let mut last_left: Option<TriggerEffect> = None;
                        let mut last_right: Option<TriggerEffect> = None;
                        let mut recoil_l = HandRecoilState::default();
                        let mut recoil_r = HandRecoilState::default();
                        let mut live_plugin = plugin.clone();
                        let mut seen_ver = gm.inner.lock().unwrap().config_version;

                        while ue.mem.is_alive() {
                            let (still_enabled, cur_ver) = {
                                let inner = gm.inner.lock().unwrap();
                                (inner.enabled_mem_ids.contains(&live_plugin.id), inner.config_version)
                            };
                            if !still_enabled {
                                break;
                            }
                            if cur_ver != seen_ver {
                                seen_ver = cur_ver;
                                let updated = {
                                    let inner = gm.inner.lock().unwrap();
                                    inner.plugins.iter().find_map(|p| match p {
                                        GamePlugin::Ue4Memory(u) if u.id == live_plugin.id => Some(u.clone()),
                                        _ => None,
                                    })
                                };
                                if let Some(u) = updated {
                                    live_plugin = u;
                                    last_left = None;
                                    last_right = None;
                                    eprintln!("[plugins/{}] Hot-reloaded updated UE4 plugin config!", live_plugin.id);
                                } else {
                                    break;
                                }
                            }

                            let Ok((_, _, pawn)) = ue.get_local_pawn() else {
                                thread::sleep(Duration::from_millis(250));
                                continue;
                            };

                            let (l_eval, r_eval) = if pawn < 0x10000 {
                                let idle = PluginHandEval {
                                    effect: TriggerEffect::Off,
                                    label: "In menu / loading -> Off".to_string(),
                                    object_class: String::new(),
                                    recoil_ammo: None,
                                    recoil_ptr: None,
                                    haptic_pulse: None,
                                };
                                (idle.clone(), idle)
                            } else {
                                evaluate_ue4_plugin_pawn(&mut ue, &live_plugin, pawn)
                            };

                            if let Some(p) = recoil_l.check_firearm_recoil(&l_eval) {
                                pulse_haptic_async(Arc::clone(&gm.manager), Hand::Left, p.intensity, p.duration_ms, format!("{}-recoil", live_plugin.id));
                            }
                            if let Some(p) = recoil_r.check_firearm_recoil(&r_eval) {
                                pulse_haptic_async(Arc::clone(&gm.manager), Hand::Right, p.intensity, p.duration_ms, format!("{}-recoil", live_plugin.id));
                            }

                            apply_hand_evals(
                                &gm,
                                &live_plugin.id,
                                &mut last_left,
                                &mut last_right,
                                l_eval.effect,
                                l_eval.label,
                                l_eval.object_class,
                                r_eval.effect,
                                r_eval.label,
                                r_eval.object_class,
                            );
                            thread::sleep(Duration::from_millis(25));
                        }

                        finish_plugin_detach(&gm, &plugin.id, &plugin.name, &plugin.process, pid);
                        break;
                    }
                    GamePlugin::UnityMemory(plugin) => {
                        let mut ur = match UnityReader::attach(&plugin.process) {
                            Ok(u) => u,
                            Err(e) => {
                                record_wait_or_perm(&gm, &plugin.id, &plugin.name, &plugin.process, &e);
                                continue;
                            }
                        };

                        let pid = ur.mem.pid;
                        attached_any = true;
                        eprintln!(
                            "[plugins/{}] Attached read-only (Unity {:?}) to {} pid={pid}",
                            plugin.id, ur.backend, plugin.name
                        );
                        {
                            let mut inner = gm.inner.lock().unwrap();
                            let rt = inner.mem_runtime.entry(plugin.id.clone()).or_default();
                            rt.attached = true;
                            rt.pid = Some(pid);
                            rt.permission_error = false;
                            rt.state_text = format!(
                                "Connected to {} (Unity {:?}, PID {pid})",
                                plugin.name, ur.backend
                            );
                        }

                        let mut last_left: Option<TriggerEffect> = None;
                        let mut last_right: Option<TriggerEffect> = None;
                        let mut recoil_l = HandRecoilState::default();
                        let mut recoil_r = HandRecoilState::default();
                        let mut live_plugin = plugin.clone();
                        let mut seen_ver = gm.inner.lock().unwrap().config_version;

                        while ur.mem.is_alive() {
                            let (still_enabled, cur_ver) = {
                                let inner = gm.inner.lock().unwrap();
                                (inner.enabled_mem_ids.contains(&live_plugin.id), inner.config_version)
                            };
                            if !still_enabled {
                                break;
                            }
                            if cur_ver != seen_ver {
                                seen_ver = cur_ver;
                                let updated = {
                                    let inner = gm.inner.lock().unwrap();
                                    inner.plugins.iter().find_map(|p| match p {
                                        GamePlugin::UnityMemory(u) if u.id == live_plugin.id => Some(u.clone()),
                                        _ => None,
                                    })
                                };
                                if let Some(u) = updated {
                                    live_plugin = u;
                                    last_left = None;
                                    last_right = None;
                                    eprintln!("[plugins/{}] Hot-reloaded updated Unity plugin config!", live_plugin.id);
                                } else {
                                    break;
                                }
                            }

                            let (l, r) = evaluate_unity_plugin_stateful(
                                &mut ur,
                                &live_plugin,
                                &mut recoil_l,
                                &mut recoil_r,
                            );

                            if let Some(p) = recoil_l.check_firearm_recoil(&l) {
                                pulse_haptic_async(Arc::clone(&gm.manager), Hand::Left, p.intensity, p.duration_ms, format!("{}-recoil", live_plugin.id));
                            }
                            if let Some(p) = recoil_r.check_firearm_recoil(&r) {
                                pulse_haptic_async(Arc::clone(&gm.manager), Hand::Right, p.intensity, p.duration_ms, format!("{}-recoil", live_plugin.id));
                            }

                            apply_hand_evals(
                                &gm,
                                &live_plugin.id,
                                &mut last_left,
                                &mut last_right,
                                l.effect,
                                l.label,
                                l.object_class,
                                r.effect,
                                r.label,
                                r.object_class,
                            );
                            thread::sleep(Duration::from_millis(25));
                        }

                        finish_plugin_detach(&gm, &plugin.id, &plugin.name, &plugin.process, pid);
                        break;
                    }
                    GamePlugin::NativeMod(_) => {}
                }
            }

            if !attached_any {
                thread::sleep(Duration::from_secs(2));
            }
        }
    });
}

fn record_wait_or_perm(gm: &GamesManager, id: &str, name: &str, process: &str, err: &io::Error) {
    let is_perm = err.kind() == io::ErrorKind::PermissionDenied;
    let mut inner = gm.inner.lock().unwrap();
    let rt = inner.mem_runtime.entry(id.to_string()).or_default();
    rt.attached = false;
    rt.pid = None;
    rt.permission_error = is_perm;
    rt.state_text = if is_perm {
        format!(
            "{name} detected, but read permission denied (ptrace_scope=1) — click 'Grant Memory Read Permission' above"
        )
    } else {
        format!("Waiting for {name} ({process})...")
    };
    rt.left_status = "—".to_string();
    rt.right_status = "—".to_string();
}

#[allow(clippy::too_many_arguments)]
fn apply_hand_evals(
    gm: &GamesManager,
    plugin_id: &str,
    last_left: &mut Option<TriggerEffect>,
    last_right: &mut Option<TriggerEffect>,
    left_eff: TriggerEffect,
    left_lbl: String,
    left_cls: String,
    right_eff: TriggerEffect,
    right_lbl: String,
    right_cls: String,
) {
    {
        let mut inner = gm.inner.lock().unwrap();
        let rt = inner.mem_runtime.entry(plugin_id.to_string()).or_default();
        rt.left_status = left_lbl;
        rt.right_status = right_lbl;
        rt.left_class = left_cls;
        rt.right_class = right_cls;
    }

    let mut changed = false;
    if last_left.as_ref() != Some(&left_eff) {
        let mut mgr = gm.manager.lock().unwrap();
        let _ = mgr.apply_effect(Hand::Left, left_eff.clone(), plugin_id);
        *last_left = Some(left_eff);
        changed = true;
    }
    if last_right.as_ref() != Some(&right_eff) {
        let mut mgr = gm.manager.lock().unwrap();
        let _ = mgr.apply_effect(Hand::Right, right_eff.clone(), plugin_id);
        *last_right = Some(right_eff);
        changed = true;
    }
    if changed {
        let snap = gm.manager.lock().unwrap().status_json();
        gm.ws_hub.broadcast_text(&snap);
    }
}

fn finish_plugin_detach(gm: &GamesManager, id: &str, name: &str, process: &str, pid: i32) {
    eprintln!("[plugins/{id}] Detached from {name} (pid={pid}) — resetting triggers");
    let snap = {
        let mut mgr = gm.manager.lock().unwrap();
        let _ = mgr.reset_all(id);
        mgr.status_json()
    };
    gm.ws_hub.broadcast_text(&snap);

    let mut inner = gm.inner.lock().unwrap();
    let still_en = inner.enabled_mem_ids.contains(id);
    let rt = inner.mem_runtime.entry(id.to_string()).or_default();
    rt.attached = false;
    rt.pid = None;
    rt.left_status = "—".to_string();
    rt.right_status = "—".to_string();
    rt.left_class.clear();
    rt.right_class.clear();
    rt.state_text = if still_en {
        format!("Waiting for {name} ({process})...")
    } else {
        "Disabled".to_string()
    };
}

// -----------------------------------------------------------------------------
// Auto-Installer for Native Mods (MelonLoader + .NET 6 Proton + Mod DLL)
// -----------------------------------------------------------------------------

fn is_allowed_download_url(url: &str) -> bool {
    url.starts_with("https://github.com/")
        || url.starts_with("https://raw.githubusercontent.com/")
        || url.starts_with("https://builds.dotnet.microsoft.com/")
        || url.starts_with("https://download.visualstudio.microsoft.com/")
}

fn run_native_mod_install(
    plugin: &NativeModPlugin,
    custom_dir: Option<&str>,
    set_status: &dyn Fn(&str),
) -> Result<String, String> {
    let game_dir = resolve_game_dir(plugin, custom_dir).ok_or_else(|| {
        format!(
            "Could not find '{}' automatically in Steam libraries. Enter your game folder path manually.",
            plugin.steam_folder
        )
    })?;

    if !plugin.exe_check.is_empty() && !game_dir.join(&plugin.exe_check).is_file() {
        return Err(format!(
            "Folder '{}' does not contain '{}'",
            game_dir.display(),
            plugin.exe_check
        ));
    }

    let tmp_dir = PathBuf::from(format!("/tmp/psvr2-mod-install-{}", plugin.id));
    let _ = fs::remove_dir_all(&tmp_dir);
    fs::create_dir_all(&tmp_dir).map_err(|e| format!("Failed creating temp dir: {e}"))?;

    // 1. MelonLoader
    if let Some(ref ml_url) = plugin.melonloader_url {
        if !game_dir.join("winhttp.dll").is_file() {
            if !is_allowed_download_url(ml_url) {
                return Err("Blocked disallowed MelonLoader URL".to_string());
            }
            set_status("Downloading MelonLoader.x64.zip...");
            let ml_zip = tmp_dir.join("MelonLoader.x64.zip");
            curl_download_file(ml_url, &ml_zip)?;
            set_status("Extracting MelonLoader into game folder...");
            unzip_to(&ml_zip, &game_dir)?;
        }
    }

    // 2. Portable Windows x64 .NET 6 Runtime (Proton requirement for MelonLoader IL2CPP)
    if let Some(ref dn_url) = plugin.dotnet6_url {
        let dn_dir = game_dir.join("MelonLoader/Dependencies/dotnet");
        if !dn_dir.join("dotnet.exe").is_file() {
            if !is_allowed_download_url(dn_url) {
                return Err("Blocked disallowed .NET 6 runtime URL".to_string());
            }
            set_status("Downloading portable .NET 6.0 Windows x64 runtime (for Proton)...");
            let dn_zip = tmp_dir.join("dotnet6.zip");
            curl_download_file(dn_url, &dn_zip)?;
            fs::create_dir_all(&dn_dir).map_err(|e| format!("Failed creating dotnet dir: {e}"))?;
            set_status("Extracting .NET 6.0 runtime...");
            unzip_to(&dn_zip, &dn_dir)?;
        }
    }

    // 3. Mod DLL
    let mods_dir = game_dir.join("Mods");
    fs::create_dir_all(&mods_dir).map_err(|e| format!("Failed creating Mods dir: {e}"))?;
    let dest_dll = mods_dir.join(&plugin.mod_dll_name);

    set_status(&format!("Installing {}...", plugin.mod_dll_name));
    if is_allowed_download_url(&plugin.mod_dll_url) {
        if let Err(dl_err) = curl_download_file(&plugin.mod_dll_url, &dest_dll) {
            // Fallback to bundled DLL inside AppImage / local dist if GitHub release isn't published yet
            if let Some(bundled) = find_bundled_mod_dll(&plugin.mod_dll_name) {
                fs::copy(&bundled, &dest_dll)
                    .map_err(|e| format!("Download failed ({dl_err}) and local copy failed: {e}"))?;
            } else {
                let _ = fs::remove_dir_all(&tmp_dir);
                return Err(format!("Failed downloading {}: {dl_err}", plugin.mod_dll_name));
            }
        }
    } else {
        let _ = fs::remove_dir_all(&tmp_dir);
        return Err("Blocked disallowed mod DLL URL".to_string());
    }

    let _ = fs::remove_dir_all(&tmp_dir);
    Ok(format!(
        "Installed {} cleanly! Make sure Steam Launch Options are set, then launch the game.",
        plugin.name
    ))
}

fn curl_fetch_text(url: &str) -> Result<String, String> {
    let out = Command::new("curl")
        .args(["-fsSL", "--max-time", "20", url])
        .output()
        .map_err(|e| format!("Failed running curl: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "HTTP fetch failed ({}): {}",
            url,
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn curl_download_file(url: &str, dest: &Path) -> Result<(), String> {
    let out = Command::new("curl")
        .args(["-fsSL", "--max-time", "120", "-o"])
        .arg(dest)
        .arg(url)
        .output()
        .map_err(|e| format!("Failed running curl: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(())
}

fn unzip_to(zip_path: &Path, dest_dir: &Path) -> Result<(), String> {
    let out = Command::new("unzip")
        .args(["-oq"])
        .arg(zip_path)
        .arg("-d")
        .arg(dest_dir)
        .output()
        .map_err(|e| format!("Failed running unzip: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(())
}

// -----------------------------------------------------------------------------
// Steam Library Auto-Discovery
// -----------------------------------------------------------------------------

pub fn discover_steam_common_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let Some(home) = home_dir() else { return dirs };

    let steam_roots = [
        home.join(".local/share/Steam"),
        home.join(".steam/steam"),
        home.join(".var/app/com.valvesoftware.Steam/.local/share/Steam"),
    ];

    for root in &steam_roots {
        let common = root.join("steamapps/common");
        if common.is_dir() && !dirs.contains(&common) {
            dirs.push(common);
        }
        let vdf = root.join("steamapps/libraryfolders.vdf");
        if let Ok(content) = fs::read_to_string(&vdf) {
            for line in content.lines() {
                let trimmed = line.trim();
                if let Some(rest) = trimmed.strip_prefix("\"path\"") {
                    if let Some(start) = rest.find('"') {
                        let tail = &rest[start + 1..];
                        if let Some(end) = tail.find('"') {
                            let lib = PathBuf::from(tail[..end].replace("\\\\", "/"))
                                .join("steamapps/common");
                            if lib.is_dir() && !dirs.contains(&lib) {
                                dirs.push(lib);
                            }
                        }
                    }
                }
            }
        }
    }
    dirs
}

fn resolve_game_dir(plugin: &NativeModPlugin, custom_dir: Option<&str>) -> Option<PathBuf> {
    if let Some(c) = custom_dir {
        let trimmed = c.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            if p.is_dir() {
                return Some(p);
            }
        }
    }
    for common in discover_steam_common_dirs() {
        let cand = common.join(&plugin.steam_folder);
        if cand.is_dir() {
            if plugin.exe_check.is_empty() || cand.join(&plugin.exe_check).is_file() {
                return Some(cand);
            }
        }
    }
    None
}

// -----------------------------------------------------------------------------
// Plugin Storage & Bundled Asset Discovery
// -----------------------------------------------------------------------------

fn is_safe_plugin_filename(name: &str) -> bool {
    name.ends_with(".json")
        && name.len() > 5
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.')
        && !name.contains("..")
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

pub fn user_plugins_dir() -> Option<PathBuf> {
    xdg_config_home().map(|c| c.join("psvr2-triggers/plugins"))
}

fn find_bundled_plugins_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(exe) = env::current_exe() {
        if let Some(bin_dir) = exe.parent() {
            if let Some(usr_dir) = bin_dir.parent() {
                dirs.push(usr_dir.join("share/psvr2-triggers/plugins"));
                if let Some(root_dir) = usr_dir.parent() {
                    dirs.push(root_dir.join("plugins"));
                }
            }
        }
    }
    if let Ok(cwd) = env::current_dir() {
        dirs.push(cwd.join("plugins"));
    }
    dirs.into_iter().filter(|d| d.is_dir()).collect()
}

fn find_bundled_mod_dll(dll_name: &str) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = env::current_exe() {
        if let Some(bin_dir) = exe.parent() {
            if let Some(usr_dir) = bin_dir.parent() {
                candidates.push(usr_dir.join("share/psvr2-triggers/mods").join(dll_name));
                if let Some(root_dir) = usr_dir.parent() {
                    candidates.push(root_dir.join("dist").join(dll_name));
                }
            }
        }
    }
    if let Ok(cwd) = env::current_dir() {
        candidates.push(cwd.join("dist").join(dll_name));
    }
    candidates.into_iter().find(|p| p.is_file())
}

fn seed_bundled_plugins_if_needed() {
    let Some(user_dir) = user_plugins_dir() else { return };
    let _ = fs::create_dir_all(&user_dir);
    for src_dir in find_bundled_plugins_dirs() {
        let Ok(entries) = fs::read_dir(&src_dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(fname) = path.file_name().and_then(|n| n.to_str()) else { continue };
            if fname == "catalog.json" || !is_safe_plugin_filename(fname) {
                continue;
            }
            let dest = user_dir.join(fname);
            if !dest.exists() {
                let _ = fs::copy(&path, &dest);
            }
        }
    }
}

fn load_all_local_plugins() -> Vec<GamePlugin> {
    let mut by_id: BTreeMap<String, GamePlugin> = BTreeMap::new();
    if let Some(dir) = user_plugins_dir() {
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                let Some(fname) = path.file_name().and_then(|n| n.to_str()) else { continue };
                if fname == "catalog.json" || !is_safe_plugin_filename(fname) {
                    continue;
                }
                match GamePlugin::from_file(&path) {
                    Ok(p) => {
                        by_id.insert(p.id().to_string(), p);
                    }
                    Err(e) => {
                        eprintln!("[plugins] Skipping invalid plugin {}: {e}", path.display());
                    }
                }
            }
        }
    }
    by_id.into_values().collect()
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
            if let Some(usr_dir) = bin_dir.parent() {
                candidates.push(usr_dir.join("lib").join(LAYER_SO_NAME));
            }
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

fn load_enabled_plugins_pref() -> HashSet<String> {
    let mut set = HashSet::new();
    let Some(path) = games_pref_path() else { return set };
    let Ok(content) = fs::read_to_string(path) else { return set };
    for line in content.lines() {
        if let Some((k, v)) = line.trim().split_once('=') {
            let key = k.trim();
            let val = v.trim();
            if key.eq_ignore_ascii_case("enabled_plugins") {
                for tok in val.split(',') {
                    let t = tok.trim();
                    if !t.is_empty() {
                        set.insert(t.to_string());
                    }
                }
            } else if key.eq_ignore_ascii_case("stride_enabled")
                && (val.eq_ignore_ascii_case("true") || val == "1")
            {
                set.insert("stride_vr".to_string());
            }
        }
    }
    set
}

fn save_enabled_plugins_pref(set: &HashSet<String>) {
    let Some(path) = games_pref_path() else { return };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let mut list: Vec<&String> = set.iter().collect();
    list.sort();
    let joined: Vec<&str> = list.iter().map(|s| s.as_str()).collect();
    let _ = fs::write(path, format!("enabled_plugins={}\n", joined.join(",")));
}

fn read_ptrace_scope() -> i32 {
    fs::read_to_string(Path::new("/proc/sys/kernel/yama/ptrace_scope"))
        .ok()
        .and_then(|s| s.trim().parse::<i32>().ok())
        .unwrap_or(1)
}
