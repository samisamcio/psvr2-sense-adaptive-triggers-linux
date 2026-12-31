//! HTTP API logic for the Interactive UE4 Plugin Creator Wizard + Publish to GitHub.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use psvr2_core::json::escape_json_str;
use psvr2_memwatch::plugin::{GamePlugin, scan_ue4_exe_rvas};
use psvr2_memwatch::ue4::Ue4Globals;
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
    globals: Option<Ue4Globals>,
    empty: Option<Ue4Snapshot>,
    armed: Option<Ue4Snapshot>,
    after_shot: Option<Ue4Snapshot>,
    primary_label: String,
    primary_preset: String,
    extras: Vec<ExtraWeaponSnap>,
    last_analysis: Option<WizardAnalysis>,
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
                        r#"{{"name":{},"process":{},"exe_path":{}}}"#,
                        escape_json_str(&game_name),
                        escape_json_str(&proc_name),
                        escape_json_str(&exe.to_string_lossy())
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

        let scanned = scan_ue4_exe_rvas(p).map_err(|e| format!("PE scan failed: {e}"))?;
        let fname = *scanned
            .fname_pool
            .first()
            .ok_or_else(|| "Could not find UE4 FNamePool RVA — is this a UE 4.23–4.27 game?".to_string())?;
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

        let mut sess = self.session.lock().unwrap();
        sess.id = clean_id;
        sess.name = clean_name;
        sess.author = clean_author;
        sess.exe_path = exe_path.trim().to_string();
        sess.process = proc_name.clone();
        sess.globals = Some(globals);
        sess.empty = None;
        sess.armed = None;
        sess.after_shot = None;
        sess.extras.clear();
        sess.last_analysis = None;
        sess.generated_json.clear();
        sess.logs.clear();
        sess.logs.push(format!(
            "Scanned {proc_name} -> FNamePool=0x{fname:08x}, GUObjectArray=0x{guobj:08x}, GWorld=0x{gworld:08x}"
        ));

        Ok(self.state_json_locked(&sess))
    }

    pub fn take_snapshot(
        &self,
        step: &str,
        label: Option<&str>,
        preset: Option<&str>,
    ) -> Result<String, String> {
        let (process, globals) = {
            let sess = self.session.lock().unwrap();
            let g = sess
                .globals
                .ok_or_else(|| "Scan a UE4 .exe file first (Step 1)".to_string())?;
            (sess.process.clone(), g)
        };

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
        if matches!(parsed, GamePlugin::Ue4Memory(_)) {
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

        let detected_json = match &sess.last_analysis {
            Some(a) => format!(
                r#"{{"left_controller":{},"right_controller":{},"weapon":{},"equipped":{},"ammo":{},"weapon_type":{},"profile_count":{}}}"#,
                escape_json_str(&a.left_controller_prop),
                escape_json_str(&a.right_controller_prop),
                escape_json_str(&a.weapon_prop),
                escape_json_str(a.equipped_prop.as_deref().unwrap_or("(non-null pointer)")),
                escape_json_str(a.ammo_prop.as_deref().unwrap_or("(none)")),
                escape_json_str(a.weapon_type_prop.as_deref().unwrap_or("(class name)")),
                a.profiles.len()
            ),
            None => "null".to_string(),
        };

        format!(
            r#"{{"ok":true,"id":{},"name":{},"author":{},"exe_path":{},"process":{},"scanned":{},"globals":{{"fname_pool_rva":{},"guobject_array_rva":{},"gworld_rva":{}}},"has_empty":{},"has_armed":{},"has_shot":{},"extra_count":{},"detected":{detected_json},"generated_json":{},"logs":[{}]}}"#,
            escape_json_str(&sess.id),
            escape_json_str(&sess.name),
            escape_json_str(&sess.author),
            escape_json_str(&sess.exe_path),
            escape_json_str(&sess.process),
            sess.globals.is_some(),
            escape_json_str(&fn_s),
            escape_json_str(&obj_s),
            escape_json_str(&wld_s),
            sess.empty.is_some(),
            sess.armed.is_some(),
            sess.after_shot.is_some(),
            sess.extras.len(),
            escape_json_str(&sess.generated_json),
            logs_json.join(",")
        )
    }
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
