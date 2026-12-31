//! HTTP API logic for the Interactive UE4 + Unity (IL2CPP & Mono) Plugin Creator Wizard + Publish to GitHub.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use psvr2_core::json::escape_json_str;
use psvr2_memwatch::plugin::{GamePlugin, scan_ue4_exe_rvas};
use psvr2_memwatch::ue4::Ue4Globals;
use psvr2_memwatch::unity::UnityBackend;
use psvr2_memwatch::unity_wizard::{
    UnityExtraWeaponSnap, UnitySnapshot, UnityWizardAnalysis, analyze_unity_snapshots,
    generate_unity_plugin_json, take_unity_snapshot,
};
use psvr2_memwatch::wizard::{
    ExtraWeaponSnap, Ue4Snapshot, WizardAnalysis, analyze_snapshots, generate_ue4_plugin_json,
    take_ue4_snapshot,
};

use crate::games::{GamesManager, discover_steam_common_dirs, user_plugins_dir};

const REPO_SLUG: &str = "samisamcio/psvr2-sense-adaptive-triggers-linux";

#[derive(Default)]
struct WizardSession {
    id: String,
    name: String,
    author: String,
    exe_path: String,
    process: String,
    engine_kind: String, // "ue4" | "unity_il2cpp" | "unity_mono"
    unity_ready: bool,
    globals: Option<Ue4Globals>,
    empty: Option<Ue4Snapshot>,
    armed: Option<Ue4Snapshot>,
    after_shot: Option<Ue4Snapshot>,
    primary_label: String,
    primary_preset: String,
    extras: Vec<ExtraWeaponSnap>,
    last_analysis: Option<WizardAnalysis>,
    // Unity snapshots
    unity_backend: Option<UnityBackend>,
    unity_empty: Option<UnitySnapshot>,
    unity_armed: Option<UnitySnapshot>,
    unity_after_shot: Option<UnitySnapshot>,
    unity_extras: Vec<UnityExtraWeaponSnap>,
    unity_analysis: Option<UnityWizardAnalysis>,
    generated_json: String,
    logs: Vec<String>,
}

pub struct WizardManager {
    session: Mutex<WizardSession>,
}

impl WizardManager {
    pub fn new() -> Self {
        Self {
            session: Mutex::new(WizardSession {
                primary_label: "Pistol".to_string(),
                primary_preset: "pistol".to_string(),
                ..Default::default()
            }),
        }
    }

    pub fn discover_ue4_games_json(&self) -> String {
        let mut found = Vec::new();
        for common in discover_steam_common_dirs() {
            let Ok(games) = fs::read_dir(&common) else { continue };
            for game_entry in games.flatten() {
                let gpath = game_entry.path();
                if !gpath.is_dir() {
                    continue;
                }
                let game_name = game_entry.file_name().to_string_lossy().into_owned();
                if let Some(exe) = find_ue4_shipping_exe(&gpath, 0) {
                    let proc_name = exe
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    found.push(format!(
                        r#"{{"name":{},"process":{},"exe_path":{},"engine":"ue4"}}"#,
                        escape_json_str(&game_name),
                        escape_json_str(&proc_name),
                        escape_json_str(&exe.to_string_lossy())
                    ));
                } else if let Some((exe, engine_tag)) = find_unity_game_exe(&gpath, 0) {
                    let proc_name = exe
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    found.push(format!(
                        r#"{{"name":{},"process":{},"exe_path":{},"engine":{}}}"#,
                        escape_json_str(&game_name),
                        escape_json_str(&proc_name),
                        escape_json_str(&exe.to_string_lossy()),
                        escape_json_str(engine_tag)
                    ));
                }
            }
        }
        format!(r#"{{"ok":true,"games":[{}]}}"#, found.join(","))
    }

    pub fn scan_exe(
        &self,
        exe_path: &str,
        name: Option<&str>,
        id: Option<&str>,
        author: Option<&str>,
    ) -> Result<String, String> {
        let p = Path::new(exe_path.trim());
        if !p.is_file() {
            return Err(format!("Executable not found: {}", p.display()));
        }
        let proc_name = p
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| "Invalid executable filename".to_string())?
            .to_string();

        let clean_name = name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .unwrap_or_else(|| infer_game_name_from_exe(p, &proc_name));
        let clean_id = id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(sanitize_id)
            .unwrap_or_else(|| sanitize_id(&clean_name));
        let clean_author = author
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("community")
            .to_string();

        // Auto-detect Unity (IL2CPP or Mono) if UnityPlayer.dll sits next to the .exe!
        let parent_dir = p.parent();
        let is_unity = parent_dir
            .map(|d| d.join("UnityPlayer.dll").is_file() || d.join("GameAssembly.dll").is_file())
            .unwrap_or(false);

        if is_unity {
            let is_il2cpp = parent_dir
                .map(|d| d.join("GameAssembly.dll").is_file())
                .unwrap_or(false);
            let engine_kind = if is_il2cpp { "unity_il2cpp" } else { "unity_mono" };
            let engine_pretty = if is_il2cpp {
                "Unity IL2CPP (GameAssembly.dll)"
            } else {
                "Unity Mono (mono-2.0-bdwgc.dll)"
            };

            let mut sess = self.session.lock().unwrap();
            sess.id = clean_id;
            sess.name = clean_name;
            sess.author = clean_author;
            sess.exe_path = exe_path.trim().to_string();
            sess.process = proc_name.clone();
            sess.engine_kind = engine_kind.to_string();
            sess.unity_ready = true;
            sess.globals = None;
            sess.empty = None;
            sess.armed = None;
            sess.after_shot = None;
            sess.extras.clear();
            sess.last_analysis = None;
            sess.unity_backend = Some(if is_il2cpp {
                UnityBackend::Il2Cpp
            } else {
                UnityBackend::Mono
            });
            sess.unity_empty = None;
            sess.unity_armed = None;
            sess.unity_after_shot = None;
            sess.unity_extras.clear();
            sess.unity_analysis = None;
            sess.generated_json.clear();
            sess.logs.clear();
            sess.logs.push(format!(
                "Detected {engine_pretty} for {proc_name} — no static RVA scan needed! Ready for live Step 2 snapshots."
            ));
            return Ok(self.state_json_locked(&sess));
        }

        // Otherwise run UE4 PE AOB RVA scan
        let scanned = scan_ue4_exe_rvas(p).map_err(|e| format!("PE scan failed: {e}"))?;
        let fname = *scanned
            .fname_pool
            .first()
            .ok_or_else(|| "Could not find UE4 FNamePool RVA — is this a UE 4.23–4.27 or Unity game?".to_string())?;
        let guobj = *scanned
            .guobject_array
            .first()
            .ok_or_else(|| "Could not find UE4 GUObjectArray RVA in executable".to_string())?;
        let gworld = *scanned
            .gworld
            .first()
            .ok_or_else(|| "Could not find UE4 GWorld RVA in executable".to_string())?;

        let globals = Ue4Globals {
            fname_pool_rva: fname,
            guobject_array_rva: guobj,
            gworld_rva: gworld,
        };

        let mut sess = self.session.lock().unwrap();
        sess.id = clean_id;
        sess.name = clean_name;
        sess.author = clean_author;
        sess.exe_path = exe_path.trim().to_string();
        sess.process = proc_name.clone();
        sess.engine_kind = "ue4".to_string();
        sess.unity_ready = false;
        sess.globals = Some(globals);
        sess.empty = None;
        sess.armed = None;
        sess.after_shot = None;
        sess.extras.clear();
        sess.last_analysis = None;
        sess.unity_backend = None;
        sess.unity_empty = None;
        sess.unity_armed = None;
        sess.unity_after_shot = None;
        sess.unity_extras.clear();
        sess.unity_analysis = None;
        sess.generated_json.clear();
        sess.logs.clear();
        sess.logs.push(format!(
            "Scanned UE4 {proc_name} -> FNamePool=0x{fname:08x}, GUObjectArray=0x{guobj:08x}, GWorld=0x{gworld:08x}"
        ));

        Ok(self.state_json_locked(&sess))
    }

    pub fn take_snapshot(
        &self,
        step: &str,
        label: Option<&str>,
        preset: Option<&str>,
    ) -> Result<String, String> {
        let (process, unity_ready, globals) = {
            let sess = self.session.lock().unwrap();
            if !sess.unity_ready && sess.globals.is_none() {
                return Err("Select a UE4 or Unity .exe file and run Step 1 first".to_string());
            }
            (sess.process.clone(), sess.unity_ready, sess.globals)
        };

        if unity_ready {
            let snap = take_unity_snapshot(&process, step)
                .map_err(|e| format!("Unity snapshot failed: {e}"))?;
            let prop_count = snap.entries.len();
            let root_count = snap.root_count;
            let backend = snap.backend;

            let mut sess = self.session.lock().unwrap();
            sess.unity_backend = Some(backend);
            match step {
                "empty" => {
                    sess.unity_empty = Some(snap);
                    sess.logs.push(format!(
                        "Step 1 [Empty Hands] captured {prop_count} fields across {root_count} Unity root(s) ({backend:?})"
                    ));
                }
                "armed" => {
                    if let Some(l) = label.map(str::trim).filter(|s| !s.is_empty()) {
                        sess.primary_label = l.to_string();
                    }
                    if let Some(pr) = preset.map(str::trim).filter(|s| !s.is_empty()) {
                        sess.primary_preset = pr.to_string();
                    }
                    sess.unity_armed = Some(snap);
                    let msg = format!(
                        "Step 2 [Holding {}] captured {prop_count} fields across {root_count} Unity root(s)",
                        sess.primary_label
                    );
                    sess.logs.push(msg);
                }
                "shot" => {
                    sess.unity_after_shot = Some(snap);
                    sess.logs.push(format!(
                        "Step 3 [After 1 Shot] captured {prop_count} fields"
                    ));
                }
                "extra" => {
                    let lbl = label
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("Weapon 2")
                        .to_string();
                    let pr = preset
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("shotgun")
                        .to_string();
                    sess.unity_extras.push(UnityExtraWeaponSnap {
                        label: lbl.clone(),
                        preset: pr.clone(),
                        snapshot: snap,
                    });
                    sess.logs.push(format!(
                        "Added extra Unity weapon variant '{lbl}' ({prop_count} fields)"
                    ));
                }
                other => return Err(format!("Unknown snapshot step '{other}'")),
            }

            if let (Some(empty), Some(armed)) =
                (sess.unity_empty.as_ref(), sess.unity_armed.as_ref())
            {
                let analysis = analyze_unity_snapshots(
                    empty,
                    armed,
                    sess.unity_after_shot.as_ref(),
                    &sess.primary_label,
                    &sess.primary_preset,
                    &sess.unity_extras,
                );
                let json_text = generate_unity_plugin_json(
                    &sess.id,
                    &sess.name,
                    &sess.author,
                    &sess.process,
                    backend,
                    &analysis,
                );
                for line in &analysis.diff_logs {
                    if !sess.logs.contains(line) {
                        sess.logs.push(line.clone());
                    }
                }
                sess.generated_json = json_text;
                sess.unity_analysis = Some(analysis);
            }

            return Ok(self.state_json_locked(&sess));
        }

        let globals = globals.ok_or_else(|| "Scan a UE4 .exe file first (Step 1)".to_string())?;
        let snap = take_ue4_snapshot(&process, globals, step)
            .map_err(|e| format!("Snapshot failed: {e}"))?;
        let prop_count = snap.entries.len();
        let pawn_cls = snap.pawn_class.clone();

        let mut sess = self.session.lock().unwrap();
        match step {
            "empty" => {
                sess.empty = Some(snap);
                sess.logs.push(format!(
                    "Step 1 [Empty Hands] captured {prop_count} properties on Pawn={pawn_cls}"
                ));
            }
            "armed" => {
                if let Some(l) = label.map(str::trim).filter(|s| !s.is_empty()) {
                    sess.primary_label = l.to_string();
                }
                if let Some(pr) = preset.map(str::trim).filter(|s| !s.is_empty()) {
                    sess.primary_preset = pr.to_string();
                }
                sess.armed = Some(snap);
                let msg = format!(
                    "Step 2 [Holding {}] captured {prop_count} properties on Pawn={pawn_cls}",
                    sess.primary_label
                );
                sess.logs.push(msg);
            }
            "shot" => {
                sess.after_shot = Some(snap);
                sess.logs.push(format!(
                    "Step 3 [After 1 Shot] captured {prop_count} properties"
                ));
            }
            "extra" => {
                let lbl = label
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Weapon 2")
                    .to_string();
                let pr = preset
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("shotgun")
                    .to_string();
                sess.extras.push(ExtraWeaponSnap {
                    label: lbl.clone(),
                    preset: pr.clone(),
                    snapshot: snap,
                });
                sess.logs.push(format!(
                    "Added extra weapon variant '{lbl}' (preset={pr}, {prop_count} properties)"
                ));
            }
            other => return Err(format!("Unknown snapshot step '{other}'")),
        }

        // Re-run automatic diff analysis whenever Empty + Armed are present
        if let (Some(empty), Some(armed), Some(globals)) =
            (sess.empty.as_ref(), sess.armed.as_ref(), sess.globals)
        {
            let analysis = analyze_snapshots(
                empty,
                armed,
                sess.after_shot.as_ref(),
                &sess.primary_label,
                &sess.primary_preset,
                &sess.extras,
            );
            let json_text = generate_ue4_plugin_json(
                &sess.id,
                &sess.name,
                &sess.author,
                &sess.process,
                globals,
                &analysis,
            );
            for line in &analysis.diff_logs {
                if !sess.logs.contains(line) {
                    sess.logs.push(line.clone());
                }
            }
            sess.generated_json = json_text;
            sess.last_analysis = Some(analysis);
        }

        Ok(self.state_json_locked(&sess))
    }

    pub fn save_local_plugin(
        &self,
        games_mgr: &GamesManager,
        id: &str,
        raw_json: &str,
    ) -> Result<String, String> {
        let parsed = GamePlugin::from_json_str(raw_json)?;
        let safe_id = sanitize_id(if id.trim().is_empty() { parsed.id() } else { id });
        if safe_id.is_empty() {
            return Err("Invalid plugin id".to_string());
        }
        let dir = user_plugins_dir().ok_or_else(|| "HOME not set".to_string())?;
        fs::create_dir_all(&dir).map_err(|e| format!("Failed creating plugins dir: {e}"))?;
        let dest = dir.join(format!("{safe_id}.json"));
        fs::write(&dest, raw_json).map_err(|e| format!("Failed writing {}: {e}", dest.display()))?;

        games_mgr.reload_local_plugins();
        if matches!(parsed, GamePlugin::Ue4Memory(_) | GamePlugin::UnityMemory(_)) {
            let _ = games_mgr.set_mem_plugin_enabled(parsed.id(), true);
        }
        Ok(dest.to_string_lossy().into_owned())
    }

    pub fn publish_plugin(
        &self,
        games_mgr: &GamesManager,
        id: &str,
        name: &str,
        raw_json: &str,
    ) -> Result<(String, String, String), String> {
        let saved_path = self.save_local_plugin(games_mgr, id, raw_json)?;
        let safe_id = sanitize_id(id);
        let filename = format!("plugins/{safe_id}.json");
        let commit_msg = format!("Add {name} PSVR2 adaptive triggers plugin");

        let new_file_url = format!(
            "https://github.com/{REPO_SLUG}/new/main?filename={}&value={}&message={}",
            url_encode(&filename),
            url_encode(raw_json),
            url_encode(&commit_msg)
        );
        let catalog_url = format!("https://github.com/{REPO_SLUG}/edit/main/plugins/catalog.json");

        // Open GitHub's pre-filled Create File / Pull Request page in the user's browser
        let _ = Command::new("xdg-open").arg(&new_file_url).spawn();

        Ok((saved_path, new_file_url, catalog_url))
    }

    pub fn status_json(&self) -> String {
        let sess = self.session.lock().unwrap();
        self.state_json_locked(&sess)
    }

    fn state_json_locked(&self, sess: &WizardSession) -> String {
        let (fn_s, obj_s, wld_s) = match sess.globals {
            Some(g) => (
                format!("0x{:08x}", g.fname_pool_rva),
                format!("0x{:08x}", g.guobject_array_rva),
                format!("0x{:08x}", g.gworld_rva),
            ),
            None => (String::new(), String::new(), String::new()),
        };
        let logs_json: Vec<String> = sess
            .logs
            .iter()
            .rev()
            .take(80)
            .rev()
            .map(|l| escape_json_str(l))
            .collect();

        let detected_json = if let Some(a) = &sess.last_analysis {
            format!(
                r#"{{"left_controller":{},"right_controller":{},"weapon":{},"equipped":{},"ammo":{},"weapon_type":{},"profile_count":{}}}"#,
                escape_json_str(&a.left_controller_prop),
                escape_json_str(&a.right_controller_prop),
                escape_json_str(&a.weapon_prop),
                escape_json_str(a.equipped_prop.as_deref().unwrap_or("(non-null pointer)")),
                escape_json_str(a.ammo_prop.as_deref().unwrap_or("(none)")),
                escape_json_str(a.weapon_type_prop.as_deref().unwrap_or("(class name)")),
                a.profiles.len()
            )
        } else if let Some(ua) = &sess.unity_analysis {
            let left_s = if ua.root_is_list {
                format!("{}.{} [List]", ua.root_class, ua.root_static_field)
            } else {
                ua.left_chain.join(".")
            };
            let right_s = if ua.root_is_list {
                ua.is_left_field
                    .clone()
                    .unwrap_or_else(|| "(index 0/1)".to_string())
            } else {
                ua.right_chain.join(".")
            };
            let weap_s = if ua.root_is_list {
                ua.weapon_chain.join(".")
            } else {
                format!("{}.{}", ua.root_class, ua.root_static_field)
            };
            format!(
                r#"{{"left_controller":{},"right_controller":{},"weapon":{},"equipped":{},"ammo":{},"weapon_type":"(class name)","profile_count":{}}}"#,
                escape_json_str(&left_s),
                escape_json_str(&right_s),
                escape_json_str(&weap_s),
                escape_json_str(ua.equipped_field.as_deref().unwrap_or("(non-null pointer)")),
                escape_json_str(ua.ammo_field.as_deref().unwrap_or("(none)")),
                ua.profiles.len()
            )
        } else {
            "null".to_string()
        };

        let has_empty = sess.empty.is_some() || sess.unity_empty.is_some();
        let has_armed = sess.armed.is_some() || sess.unity_armed.is_some();
        let has_shot = sess.after_shot.is_some() || sess.unity_after_shot.is_some();
        let extra_count = sess.extras.len() + sess.unity_extras.len();

        format!(
            r#"{{"ok":true,"id":{},"name":{},"author":{},"exe_path":{},"process":{},"engine":{},"scanned":{},"globals":{{"fname_pool_rva":{},"guobject_array_rva":{},"gworld_rva":{}}},"has_empty":{has_empty},"has_armed":{has_armed},"has_shot":{has_shot},"extra_count":{extra_count},"detected":{detected_json},"generated_json":{},"logs":[{}]}}"#,
            escape_json_str(&sess.id),
            escape_json_str(&sess.name),
            escape_json_str(&sess.author),
            escape_json_str(&sess.exe_path),
            escape_json_str(&sess.process),
            escape_json_str(&sess.engine_kind),
            sess.globals.is_some() || sess.unity_ready,
            escape_json_str(&fn_s),
            escape_json_str(&obj_s),
            escape_json_str(&wld_s),
            escape_json_str(&sess.generated_json),
            logs_json.join(",")
        )
    }
}

fn find_unity_game_exe(dir: &Path, depth: usize) -> Option<(PathBuf, &'static str)> {
    if depth > 2 {
        return None;
    }
    let has_unity_player = dir.join("UnityPlayer.dll").is_file();
    let has_il2cpp = dir.join("GameAssembly.dll").is_file();
    if has_unity_player || has_il2cpp {
        let engine_tag = if has_il2cpp {
            "unity_il2cpp"
        } else {
            "unity_mono"
        };
        let Ok(entries) = fs::read_dir(dir) else { return None };
        let mut best: Option<PathBuf> = None;
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else { continue };
            let lower = name.to_ascii_lowercase();
            if !lower.ends_with(".exe")
                || lower.contains("crashhandler")
                || lower.contains("unins")
                || lower.contains("redist")
                || lower.contains("setup")
                || lower.contains("launcher")
            {
                continue;
            }
            // Prefer the .exe that has a matching `<stem>_Data` folder!
            let stem = &name[..name.len() - 4];
            if dir.join(format!("{stem}_Data")).is_dir() {
                return Some((path, engine_tag));
            }
            if best.is_none() {
                best = Some(path);
            }
        }
        if let Some(p) = best {
            return Some((p, engine_tag));
        }
    }

    // Some Unity games nest the build one folder deeper (e.g. BONEWORKS/BONEWORKS/BONEWORKS.exe)
    let Ok(entries) = fs::read_dir(dir) else { return None };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let dname = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if !dname.ends_with("_data") && dname != "monobleedingedge" && dname != "mods" {
                if let Some(found) = find_unity_game_exe(&path, depth + 1) {
                    return Some(found);
                }
            }
        }
    }
    None
}

fn find_ue4_shipping_exe(dir: &Path, depth: usize) -> Option<PathBuf> {
    if depth > 4 {
        return None;
    }
    let Ok(entries) = fs::read_dir(dir) else { return None };
    let mut subdirs = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() {
            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                let lower = name.to_ascii_lowercase();
                if lower.ends_with("-win64-shipping.exe") && !lower.contains("crashreport") {
                    return Some(path);
                }
            }
        } else if path.is_dir() {
            let dname = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if dname != "content" && dname != "paks" && dname != "engine" {
                subdirs.push(path);
            }
        }
    }
    for sub in subdirs {
        if let Some(found) = find_ue4_shipping_exe(&sub, depth + 1) {
            return Some(found);
        }
    }
    None
}

fn infer_game_name_from_exe(exe: &Path, proc_name: &str) -> String {
    // Walk up past Win64/Binaries/<GameProj>/ to Steam folder name if possible
    let mut cur = exe.parent();
    for _ in 0..4 {
        if let Some(d) = cur {
            if let Some(parent) = d.parent() {
                if parent
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(|s| s.eq_ignore_ascii_case("common"))
                    .unwrap_or(false)
                {
                    if let Some(gn) = d.file_name().and_then(|n| n.to_str()) {
                        return gn.to_string();
                    }
                }
            }
            cur = d.parent();
        }
    }
    proc_name
        .trim_end_matches("-Win64-Shipping.exe")
        .trim_end_matches(".exe")
        .to_string()
}

pub fn sanitize_id(s: &str) -> String {
    let mut out = String::new();
    let mut last_us = false;
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_us = false;
        } else if !last_us && !out.is_empty() {
            out.push('_');
            last_us = true;
        }
    }
    out.trim_matches('_').chars().take(48).collect()
}

fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for &b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}
