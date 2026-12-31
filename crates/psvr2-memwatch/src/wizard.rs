//! Automated UE4 Plugin Creator Wizard (Memory Snapshot + Diff Engine).
//!
//! Takes read-only snapshots of a running UE4 game's `Pawn` + hand/weapon subobjects:
//!   1. Empty Hands snapshot
//!   2. Holding Weapon snapshot -> diffs bool/object changes to find controller, weapon, equipped prop
//!   3. After 1 Shot snapshot   -> diffs int decreases (-1..-5) to find ammo prop
//!   4. Extra Weapon Variants   -> diffs weapon_type byte or class name to build multi-weapon profiles
//! Then generates a complete, ready-to-use `ue4_memory` JSON plugin!

use std::collections::BTreeMap;
use std::io;

use psvr2_core::json::escape_json_str;

use crate::proc_mem::ProcMem;
use crate::ue4::{Ue4Globals, Ue4Reader};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SnapVal {
    Bool(bool),
    Byte(u8),
    Int(i32),
    Obj {
        ptr: u64,
        class_name: String,
        obj_name: String,
    },
}

impl SnapVal {
    pub fn describe(&self) -> String {
        match self {
            SnapVal::Bool(b) => if *b { "true (1)".into() } else { "false (0)".into() },
            SnapVal::Byte(v) => format!("{v}"),
            SnapVal::Int(v) => format!("{v}"),
            SnapVal::Obj { ptr, class_name, .. } => {
                if *ptr == 0 {
                    "null".into()
                } else {
                    format!("{class_name} (0x{ptr:x})")
                }
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct PropEntry {
    /// Controller/subobject property on Pawn (empty string if directly on Pawn)
    pub ctrl_prop: String,
    /// Weapon subobject property on controller (empty string if directly on controller)
    pub weapon_prop: String,
    /// Leaf property name
    pub field_prop: String,
    pub val: SnapVal,
}

impl PropEntry {
    pub fn full_path(&self) -> String {
        let mut parts = Vec::new();
        if !self.ctrl_prop.is_empty() {
            parts.push(self.ctrl_prop.as_str());
        }
        if !self.weapon_prop.is_empty() {
            parts.push(self.weapon_prop.as_str());
        }
        parts.push(self.field_prop.as_str());
        parts.join(".")
    }
}

#[derive(Debug, Clone)]
pub struct Ue4Snapshot {
    pub label: String,
    pub pawn_class: String,
    pub pawn_ctrl_props: Vec<String>,
    pub entries: BTreeMap<String, PropEntry>,
}

/// Takes a read-only snapshot of all relevant bool/byte/int/object properties on `Pawn`
/// and up to 2 levels of weapon/hand subobjects.
pub fn take_ue4_snapshot(
    process_name: &str,
    globals: Ue4Globals,
    label: &str,
) -> io::Result<Ue4Snapshot> {
    let mem = ProcMem::attach_by_name(process_name)?;
    let mut ue = Ue4Reader::new(mem, globals)?;
    let (_, _, pawn) = ue.get_local_pawn()?;
    if pawn < 0x10000 {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "Player Pawn is null — enter a playable map/arena first!",
        ));
    }

    let pawn_class = ue.object_class_name(pawn).unwrap_or_default();
    let mut entries = BTreeMap::new();
    let mut pawn_ctrl_props = Vec::new();

    let sub_kw = [
        "hand", "controller", "weapon", "gun", "pistol", "shotgun", "rifle", "uzi", "smg",
        "bow", "equip", "hold", "grab", "grip", "inventory", "manager", "item", "slot",
        "holster", "right", "left", "arm", "interactor",
    ];
    let skip_classes = [
        "SphereComponent",
        "BoxComponent",
        "CapsuleComponent",
        "StaticMeshComponent",
        "SkeletalMeshComponent",
        "ArrowComponent",
        "PostProcessComponent",
        "AudioComponent",
        "ParticleSystemComponent",
        "MaterialInstance",
        "SoundCue",
        "DataTable",
    ];

    // Record direct Pawn properties
    collect_scalar_and_obj_props(&mut ue, pawn, "", "", &mut entries);

    // Drill level 1: Pawn -> Controllers / Managers / Hands
    let pawn_cls = ue.object_class(pawn).unwrap_or(0);
    if let Ok(p_props) = ue.class_properties(pawn_cls) {
        for p in p_props {
            if p.type_name != "ObjectProperty" {
                continue;
            }
            let lower = p.name.to_ascii_lowercase();
            if !sub_kw.iter().any(|k| lower.contains(k)) {
                continue;
            }
            let Ok(sub_ptr) = ue.mem.read_u64(pawn + p.offset) else { continue };
            if sub_ptr < 0x10000 {
                continue;
            }
            let sub_cls_name = ue.object_class_name(sub_ptr).unwrap_or_default();
            if skip_classes.iter().any(|sc| sub_cls_name.contains(sc)) {
                continue;
            }
            pawn_ctrl_props.push(p.name.clone());
            collect_scalar_and_obj_props(&mut ue, sub_ptr, &p.name, "", &mut entries);

            // Drill level 2: Controller -> Weapon / HeldItem
            let sub_cls = ue.object_class(sub_ptr).unwrap_or(0);
            if let Ok(s_props) = ue.class_properties(sub_cls) {
                for sp in s_props {
                    if sp.type_name != "ObjectProperty" {
                        continue;
                    }
                    let slower = sp.name.to_ascii_lowercase();
                    if !sub_kw.iter().any(|k| slower.contains(k)) {
                        continue;
                    }
                    let Ok(leaf_ptr) = ue.mem.read_u64(sub_ptr + sp.offset) else { continue };
                    if leaf_ptr < 0x10000 {
                        continue;
                    }
                    let leaf_cls_name = ue.object_class_name(leaf_ptr).unwrap_or_default();
                    if skip_classes.iter().any(|sc| leaf_cls_name.contains(sc)) {
                        continue;
                    }
                    collect_scalar_and_obj_props(&mut ue, leaf_ptr, &p.name, &sp.name, &mut entries);
                }
            }
        }
    }

    Ok(Ue4Snapshot {
        label: label.to_string(),
        pawn_class,
        pawn_ctrl_props,
        entries,
    })
}

fn collect_scalar_and_obj_props(
    ue: &mut Ue4Reader,
    obj: u64,
    ctrl_prop: &str,
    weapon_prop: &str,
    out: &mut BTreeMap<String, PropEntry>,
) {
    let cls = ue.object_class(obj).unwrap_or(0);
    let Ok(props) = ue.class_properties(cls) else { return };

    for p in props {
        // Ignore noisy engine base Actor/Object properties
        if matches!(
            p.owner_class.as_str(),
            "Actor" | "Object" | "SceneComponent" | "PrimitiveComponent" | "ActorComponent"
        ) {
            continue;
        }
        let val = match p.type_name.as_str() {
            "BoolProperty" => match ue.mem.read_u8(obj + p.offset) {
                Ok(v) if v <= 1 => SnapVal::Bool(v != 0),
                _ => continue,
            },
            "ByteProperty" | "EnumProperty" => match ue.mem.read_u8(obj + p.offset) {
                Ok(v) => SnapVal::Byte(v),
                Err(_) => continue,
            },
            "IntProperty" => match ue.mem.read_i32(obj + p.offset) {
                Ok(v) => SnapVal::Int(v),
                Err(_) => continue,
            },
            "ObjectProperty" => match ue.mem.read_u64(obj + p.offset) {
                Ok(ptr) if ptr >= 0x10000 => {
                    let class_name = ue.object_class_name(ptr).unwrap_or_default();
                    let obj_name = ue.object_name(ptr).unwrap_or_default();
                    SnapVal::Obj {
                        ptr,
                        class_name,
                        obj_name,
                    }
                }
                Ok(0) => SnapVal::Obj {
                    ptr: 0,
                    class_name: String::new(),
                    obj_name: String::new(),
                },
                _ => continue,
            },
            _ => continue,
        };

        let entry = PropEntry {
            ctrl_prop: ctrl_prop.to_string(),
            weapon_prop: weapon_prop.to_string(),
            field_prop: p.name,
            val,
        };
        let key = entry.full_path();
        out.entry(key).or_insert(entry);
    }
}

#[derive(Debug, Clone)]
pub struct ExtraWeaponSnap {
    pub label: String,
    pub preset: String, // "pistol" | "shotgun" | "smg" | "bow" | "heavy"
    pub snapshot: Ue4Snapshot,
}

#[derive(Debug, Clone)]
pub struct WizardAnalysis {
    pub left_controller_prop: String,
    pub right_controller_prop: String,
    pub weapon_prop: String,
    pub equipped_prop: Option<String>,
    pub ammo_prop: Option<String>,
    pub max_ammo_prop: Option<String>,
    pub infinite_ammo_prop: Option<String>,
    pub weapon_type_prop: Option<String>,
    pub profiles: Vec<(String, String, String)>, // (key, label, preset)
    pub diff_logs: Vec<String>,
}

/// Automatically infers controller/weapon/equipped/ammo/weapon_type fields from user snapshots!
pub fn analyze_snapshots(
    empty: &Ue4Snapshot,
    armed: &Ue4Snapshot,
    after_shot: Option<&Ue4Snapshot>,
    primary_label: &str,
    primary_preset: &str,
    extras: &[ExtraWeaponSnap],
) -> WizardAnalysis {
    let mut logs = Vec::new();
    let mut right_ctrl = String::new();
    let mut left_ctrl = String::new();
    let mut weapon_prop = String::new();
    let mut equipped_prop: Option<String> = None;

    // 1. Diff Empty -> Armed: look for Bool false->true on a weapon subobject (highest priority)
    let mut bool_hits: Vec<(&PropEntry, i32)> = Vec::new();
    let mut obj_hits: Vec<(&PropEntry, i32)> = Vec::new();

    for (path, armed_e) in &armed.entries {
        let Some(empty_e) = empty.entries.get(path) else {
            // Brand new subobject appeared when grabbing weapon!
            continue;
        };
        if empty_e.val == armed_e.val {
            continue;
        }
        logs.push(format!(
            "[Empty -> Armed] {} : {} -> {}",
            path,
            empty_e.val.describe(),
            armed_e.val.describe()
        ));

        let fl = armed_e.field_prop.to_ascii_lowercase();
        let wl = armed_e.weapon_prop.to_ascii_lowercase();
        let cl = armed_e.ctrl_prop.to_ascii_lowercase();

        match (&empty_e.val, &armed_e.val) {
            (SnapVal::Bool(false), SnapVal::Bool(true)) => {
                let mut score = 0;
                if !armed_e.weapon_prop.is_empty() { score += 50; }
                if !armed_e.ctrl_prop.is_empty() { score += 20; }
                if fl.contains("equip") || fl.contains("hold") || fl.contains("active") || fl.contains("armed") {
                    score += 40;
                }
                if wl.contains("weapon") || wl.contains("gun") || wl.contains("pistol") {
                    score += 30;
                }
                if fl.contains("grab") || fl.contains("grip") || fl.contains("trigger") {
                    score -= 25; // prefer weapon-equipped bool over raw button press
                }
                if cl.contains("right") || cl.contains("left") {
                    score += 10;
                }
                bool_hits.push((armed_e, score));
            }
            (SnapVal::Obj { ptr: 0, .. }, SnapVal::Obj { ptr, class_name, .. }) if *ptr >= 0x10000 => {
                let mut score = 0;
                let cls_l = class_name.to_ascii_lowercase();
                if !armed_e.ctrl_prop.is_empty() && armed_e.weapon_prop.is_empty() {
                    score += 60;
                }
                if fl.contains("weapon") || fl.contains("gun") || fl.contains("held") || fl.contains("equip") || fl.contains("pickup") {
                    score += 40;
                }
                if cls_l.contains("weapon") || cls_l.contains("gun") || cls_l.contains("pistol") || cls_l.contains("rifle") || cls_l.contains("shotgun") {
                    score += 35;
                }
                obj_hits.push((armed_e, score));
            }
            _ => {}
        }
    }

    bool_hits.sort_by(|a, b| b.1.cmp(&a.1));
    obj_hits.sort_by(|a, b| b.1.cmp(&a.1));

    if let Some((best, score)) = bool_hits.first() {
        if *score >= 40 && !best.weapon_prop.is_empty() {
            right_ctrl = best.ctrl_prop.clone();
            weapon_prop = best.weapon_prop.clone();
            equipped_prop = Some(best.field_prop.clone());
            logs.push(format!(
                "==> Auto-detected equipped toggle: {}.{}.{} (score={score})",
                right_ctrl, weapon_prop, best.field_prop
            ));
        }
    }

    if weapon_prop.is_empty() {
        if let Some((best, score)) = obj_hits.first() {
            right_ctrl = best.ctrl_prop.clone();
            weapon_prop = best.field_prop.clone();
            equipped_prop = None;
            logs.push(format!(
                "==> Auto-detected dynamic weapon pointer: {}.{} (score={score})",
                right_ctrl, weapon_prop
            ));
        }
    }

    // Mirror Left/Right controller property names automatically
    if !right_ctrl.is_empty() {
        if right_ctrl.to_ascii_lowercase().contains("right") {
            let candidate = replace_ci(&right_ctrl, "Right", "Left");
            if armed.pawn_ctrl_props.iter().any(|c| c.eq_ignore_ascii_case(&candidate)) {
                left_ctrl = armed
                    .pawn_ctrl_props
                    .iter()
                    .find(|c| c.eq_ignore_ascii_case(&candidate))
                    .cloned()
                    .unwrap_or(candidate);
            }
        } else if right_ctrl.to_ascii_lowercase().contains("left") {
            left_ctrl = right_ctrl.clone();
            let candidate = replace_ci(&left_ctrl, "Left", "Right");
            right_ctrl = armed
                .pawn_ctrl_props
                .iter()
                .find(|c| c.eq_ignore_ascii_case(&candidate))
                .cloned()
                .unwrap_or(candidate);
        }
    }

    // 2. Diff Armed -> After Shot: find ammo_prop (IntProperty decreasing by 1..5 on weapon!)
    let mut ammo_prop: Option<String> = None;
    let mut max_ammo_prop: Option<String> = None;
    let mut infinite_ammo_prop: Option<String> = None;

    if let Some(shot) = after_shot {
        for (path, armed_e) in &armed.entries {
            let Some(shot_e) = shot.entries.get(path) else { continue };
            if armed_e.val == shot_e.val {
                continue;
            }
            logs.push(format!(
                "[Armed -> Shot] {} : {} -> {}",
                path,
                armed_e.val.describe(),
                shot_e.val.describe()
            ));
            if let (SnapVal::Int(before), SnapVal::Int(after)) = (&armed_e.val, &shot_e.val) {
                let delta = before - after;
                if (1..=5).contains(&delta) && *after >= 0 {
                    let same_weapon = weapon_prop.is_empty()
                        || armed_e.weapon_prop.eq_ignore_ascii_case(&weapon_prop);
                    if same_weapon && ammo_prop.is_none() {
                        ammo_prop = Some(armed_e.field_prop.clone());
                        logs.push(format!(
                            "==> Auto-detected ammo field: {} ({} -> {})",
                            armed_e.field_prop, before, after
                        ));
                    }
                }
            }
        }
    }

    // Scan weapon object for helpful sibling properties (MaxAmmo, InfiniteAmmo, WeaponType)
    let mut weapon_type_prop: Option<String> = None;
    for e in armed.entries.values() {
        let on_target_weapon = !weapon_prop.is_empty()
            && e.weapon_prop.eq_ignore_ascii_case(&weapon_prop)
            && (right_ctrl.is_empty() || e.ctrl_prop.eq_ignore_ascii_case(&right_ctrl));
        if !on_target_weapon {
            continue;
        }
        let fl = e.field_prop.to_ascii_lowercase();
        if max_ammo_prop.is_none() && matches!(e.val, SnapVal::Int(_)) && fl.contains("max") && fl.contains("ammo") {
            max_ammo_prop = Some(e.field_prop.clone());
        }
        if infinite_ammo_prop.is_none() && matches!(e.val, SnapVal::Bool(_)) && fl.contains("infinit") && fl.contains("ammo") {
            infinite_ammo_prop = Some(e.field_prop.clone());
        }
        if ammo_prop.is_none() && matches!(e.val, SnapVal::Int(v) if v > 0) && (fl == "currentammo" || fl == "ammo" || fl == "ammocount") {
            ammo_prop = Some(e.field_prop.clone());
        }
        if weapon_type_prop.is_none()
            && matches!(e.val, SnapVal::Byte(_))
            && (fl.contains("weapontype") || fl.contains("guntype"))
        {
            weapon_type_prop = Some(e.field_prop.clone());
        }
    }

    // 3. Diff Extra Weapon Variants -> build profiles map
    let mut profiles: Vec<(String, String, String)> = Vec::new();
    if !extras.is_empty() {
        // If weapon_type_prop not found yet, check which Byte property changed between Armed and Extra[0]
        if weapon_type_prop.is_none() {
            for (path, armed_e) in &armed.entries {
                if !weapon_prop.is_empty() && !armed_e.weapon_prop.eq_ignore_ascii_case(&weapon_prop) {
                    continue;
                }
                if let (SnapVal::Byte(a), Some(ex_e)) = (&armed_e.val, extras[0].snapshot.entries.get(path)) {
                    if let SnapVal::Byte(b) = ex_e.val {
                        if *a != b {
                            weapon_type_prop = Some(armed_e.field_prop.clone());
                            logs.push(format!(
                                "==> Auto-detected weapon type byte: {} ({a} -> {b})",
                                armed_e.field_prop
                            ));
                            break;
                        }
                    }
                }
            }
        }
    }

    if let Some(ref wt_prop) = weapon_type_prop {
        let lookup_wt = |snap: &Ue4Snapshot| -> Option<u8> {
            snap.entries.values().find_map(|e| {
                let same_ctrl = right_ctrl.is_empty() || e.ctrl_prop.eq_ignore_ascii_case(&right_ctrl);
                let same_w = weapon_prop.is_empty() || e.weapon_prop.eq_ignore_ascii_case(&weapon_prop);
                if same_ctrl && same_w && e.field_prop.eq_ignore_ascii_case(wt_prop) {
                    if let SnapVal::Byte(v) = e.val {
                        return Some(v);
                    }
                }
                None
            })
        };
        if let Some(v) = lookup_wt(armed) {
            profiles.push((v.to_string(), primary_label.to_string(), primary_preset.to_string()));
        }
        for ex in extras {
            if let Some(v) = lookup_wt(&ex.snapshot) {
                let k = v.to_string();
                if !profiles.iter().any(|(ek, _, _)| ek == &k) {
                    profiles.push((k, ex.label.clone(), ex.preset.clone()));
                }
            }
        }
    } else {
        // Fallback: class-name matching
        profiles.push((
            primary_label.to_ascii_lowercase(),
            primary_label.to_string(),
            primary_preset.to_string(),
        ));
        for ex in extras {
            profiles.push((
                ex.label.to_ascii_lowercase(),
                ex.label.clone(),
                ex.preset.clone(),
            ));
        }
    }

    WizardAnalysis {
        left_controller_prop: left_ctrl,
        right_controller_prop: right_ctrl,
        weapon_prop,
        equipped_prop,
        ammo_prop,
        max_ammo_prop,
        infinite_ammo_prop,
        weapon_type_prop,
        profiles,
        diff_logs: logs,
    }
}

fn preset_to_json_fields(preset: &str, label: &str) -> String {
    let lbl = escape_json_str(label);
    match preset.to_ascii_lowercase().as_str() {
        "shotgun" => format!(
            r#"{{ "label": {lbl}, "mode": "weapon", "start_position": 2, "end_position": 8, "strength": 8 }}"#
        ),
        "smg" | "uzi" | "rifle_auto" => format!(
            r#"{{ "label": {lbl}, "mode": "vibration", "position": 2, "amplitude": 7, "frequency": 35 }}"#
        ),
        "bow" => format!(
            r#"{{ "label": {lbl}, "mode": "bow", "start_position": 1, "end_position": 7, "strength": 7, "snap_force": 7 }}"#
        ),
        "heavy" => format!(
            r#"{{ "label": {lbl}, "mode": "weapon", "start_position": 3, "end_position": 8, "strength": 8 }}"#
        ),
        _ => format!(
            r#"{{ "label": {lbl}, "mode": "weapon", "start_position": 2, "end_position": 4, "strength": 3 }}"#
        ),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn generate_ue4_plugin_json(
    id: &str,
    name: &str,
    author: &str,
    process: &str,
    globals: Ue4Globals,
    analysis: &WizardAnalysis,
) -> String {
    let mut hand_lines = Vec::new();
    hand_lines.push(format!(
        "    \"left_controller_prop\": {}",
        escape_json_str(&analysis.left_controller_prop)
    ));
    hand_lines.push(format!(
        "    \"right_controller_prop\": {}",
        escape_json_str(&analysis.right_controller_prop)
    ));
    hand_lines.push(format!(
        "    \"weapon_prop\": {}",
        escape_json_str(&analysis.weapon_prop)
    ));
    if let Some(ref eq) = analysis.equipped_prop {
        hand_lines.push(format!("    \"equipped_prop\": {}", escape_json_str(eq)));
    }
    if let Some(ref am) = analysis.ammo_prop {
        hand_lines.push(format!("    \"ammo_prop\": {}", escape_json_str(am)));
    }
    if let Some(ref ma) = analysis.max_ammo_prop {
        hand_lines.push(format!("    \"max_ammo_prop\": {}", escape_json_str(ma)));
    }
    if let Some(ref inf) = analysis.infinite_ammo_prop {
        hand_lines.push(format!("    \"infinite_ammo_prop\": {}", escape_json_str(inf)));
    }
    if let Some(ref wt) = analysis.weapon_type_prop {
        hand_lines.push(format!("    \"weapon_type_prop\": {}", escape_json_str(wt)));
    }

    let prof_lines: Vec<String> = analysis
        .profiles
        .iter()
        .map(|(k, lbl, preset)| {
            format!(
                "    {}: {}",
                escape_json_str(k),
                preset_to_json_fields(preset, lbl)
            )
        })
        .collect();

    let default_fields = analysis
        .profiles
        .first()
        .map(|(_, lbl, preset)| preset_to_json_fields(preset, lbl))
        .unwrap_or_else(|| preset_to_json_fields("pistol", "Pistol"));

    format!(
        "{{\n  \"id\": {},\n  \"name\": {},\n  \"type\": \"ue4_memory\",\n  \"version\": \"1.0.0\",\n  \"author\": {},\n  \"official\": false,\n  \"singleplayer_only\": true,\n  \"engine\": \"Unreal Engine 4\",\n  \"description\": {},\n  \"process\": {},\n  \"globals\": {{\n    \"fname_pool_rva\": \"0x{:08x}\",\n    \"guobject_array_rva\": \"0x{:08x}\",\n    \"gworld_rva\": \"0x{:08x}\"\n  }},\n  \"hands\": {{\n{}\n  }},\n  \"profiles\": {{\n{}\n  }},\n  \"default_profile\": {}\n}}\n",
        escape_json_str(id),
        escape_json_str(name),
        escape_json_str(author),
        escape_json_str(&format!("Zero-mod read-only UE4 adaptive triggers plugin for {name}.")),
        escape_json_str(process),
        globals.fname_pool_rva,
        globals.guobject_array_rva,
        globals.gworld_rva,
        hand_lines.join(",\n"),
        prof_lines.join(",\n"),
        default_fields
    )
}

fn replace_ci(s: &str, from: &str, to: &str) -> String {
    let lower = s.to_ascii_lowercase();
    let fl = from.to_ascii_lowercase();
    if let Some(pos) = lower.find(&fl) {
        let mut out = String::with_capacity(s.len());
        out.push_str(&s[..pos]);
        out.push_str(to);
        out.push_str(&s[pos + from.len()..]);
        out
    } else {
        s.to_string()
    }
}
