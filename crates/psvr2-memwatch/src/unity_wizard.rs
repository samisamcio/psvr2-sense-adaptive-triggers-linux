//! Automated Unity (IL2CPP + Mono) Plugin Creator Wizard (Memory Snapshot + Diff Engine).
//!
//! Scans all live game-assembly static singletons and static `List<T>` collections (like
//! `VRHandController.all` or `Player.local`), snapshots fields up to 3 levels deep across:
//!   1. Empty Hands
//!   2. Holding Weapon (Right Hand)
//!   3. After 1 Shot (Ammo)
//!   4. Extra Weapon Variants
//! and automatically generates a ready-to-use `unity_memory` JSON plugin!

use std::collections::BTreeMap;
use std::io;

use psvr2_core::json::escape_json_str;

use crate::plugin::{clean_class_match_key, preset_to_json_fields};
use crate::unity::{UnityBackend, UnityReader};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnitySnapVal {
    Bool(bool),
    Byte(u8),
    Int(i32),
    Obj { ptr: u64, class_name: String },
}

impl UnitySnapVal {
    pub fn describe(&self) -> String {
        match self {
            UnitySnapVal::Bool(b) => if *b { "true (1)".into() } else { "false (0)".into() },
            UnitySnapVal::Byte(v) => format!("{v}"),
            UnitySnapVal::Int(v) => format!("{v}"),
            UnitySnapVal::Obj { ptr, class_name } => {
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
pub struct UnityPropEntry {
    pub assembly: String,
    pub root_class: String,
    pub root_static_field: String,
    pub root_is_list: bool,
    pub list_index: usize,
    pub is_left_hint: Option<(String, bool)>, // (field_name, value)
    pub chain: Vec<String>,                   // field chain from root/elem to target object
    pub field_name: String,
    pub val: UnitySnapVal,
}

impl UnityPropEntry {
    pub fn full_path(&self) -> String {
        let root_part = if self.root_is_list {
            format!("{}.{}[{}]", self.root_class, self.root_static_field, self.list_index)
        } else {
            format!("{}.{}", self.root_class, self.root_static_field)
        };
        if self.chain.is_empty() {
            format!("{root_part}.{}", self.field_name)
        } else {
            format!("{root_part}.{}.{}", self.chain.join("."), self.field_name)
        }
    }
}

#[derive(Debug, Clone)]
pub struct UnitySnapshot {
    pub label: String,
    pub backend: UnityBackend,
    pub root_count: usize,
    pub entries: BTreeMap<String, UnityPropEntry>,
}

/// Takes a read-only snapshot of live player/hand/weapon singletons & lists in a running Unity game.
pub fn take_unity_snapshot(process_name: &str, label: &str) -> io::Result<UnitySnapshot> {
    let mut ur = UnityReader::attach(process_name)?;
    let backend = ur.backend;
    let classes = ur.list_classes_in_assembly("")?;

    let root_kw = [
        "hand", "player", "vr", "weapon", "gun", "equip", "grab", "grip", "pickup",
        "inventory", "manager", "controller", "creature", "rig", "interactor", "avatar",
    ];
    let root_ban = [
        "sfx", "audio", "vfx", "decal", "mesh", "light", "popup", "panel", "zone",
        "tmp_", "tmpro", "steamvr", "enemy", "brain", "spawn", "pool", "save",
        "destructable", "projectile", "impact", "proxy", "reciever", "receiver",
        "triggerref", "ui", "data_manager", "forcepull", "weaponslot",
    ];
    let field_kw = [
        "hand", "left", "right", "weapon", "gun", "pistol", "shotgun", "rifle", "uzi", "smg",
        "bow", "pickup", "grab", "grip", "hold", "held", "equip", "item", "ammo", "mag",
        "clip", "bullet", "current", "active", "creature", "handle", "slot", "fire", "type",
        "infinite", "rig", "attach", "interactable", "trigger", "host", "chamber", "auto",
    ];

    // Prioritize Player / RigManager / Hand classes first so they are never crowded out!
    let mut filtered_classes: Vec<_> = classes
        .into_iter()
        .filter(|ci| {
            if ci.static_fields_ptr < 0x10000 {
                return false;
            }
            let cl = ci.name.to_ascii_lowercase();
            root_kw.iter().any(|k| cl.contains(k)) && !root_ban.iter().any(|b| cl.contains(b))
        })
        .collect();
    filtered_classes.sort_by_key(|ci| {
        let cl = ci.name.to_ascii_lowercase();
        if cl == "rigmanager" || cl == "player" || cl == "hand" || cl.contains("vrhand") {
            0
        } else if cl.contains("rig") || cl.contains("hand") || cl.contains("player") {
            1
        } else if cl == "gun" || cl.contains("weapon") {
            2
        } else {
            3
        }
    });

    let mut entries = BTreeMap::new();
    let mut root_count = 0usize;

    for ci in filtered_classes {
        let cl = ci.name.to_ascii_lowercase();
        let Ok(fields) = ur.class_fields(ci.ptr) else { continue };
        for f in fields {
            if !f.is_static || f.is_literal {
                continue;
            }
            // Only reference / generic static fields (singletons or List<T>)
            if !matches!(f.type_code, 0x12 | 0x15 | 0x1c) {
                continue;
            }
            let Ok(ptr) = ur.mem.read_u64(ci.static_fields_ptr + (f.offset as u64)) else {
                continue;
            };
            if ptr < 0x10000 {
                continue;
            }
            let obj_cls = ur.object_class_name(ptr).unwrap_or_default();
            if obj_cls.is_empty() {
                continue;
            }

            let is_collection = obj_cls.starts_with("List`")
                || obj_cls.starts_with("Dictionary`")
                || obj_cls.contains("Cache");

            if is_collection {
                if let Ok(elems) = ur.read_collection_objects(ptr, 8) {
                    if !elems.is_empty() && elems.len() <= 8 {
                        let treat_as_singleton = elems.len() == 1
                            && (cl.contains("rigmanager") || cl.contains("player"));
                        root_count += 1;
                        for (idx, elem) in elems.into_iter().enumerate() {
                            let is_left_hint = if treat_as_singleton {
                                None
                            } else {
                                detect_is_left_field(&mut ur, elem)
                            };
                            drill_unity_object(
                                &mut ur,
                                elem,
                                &ci.assembly,
                                &ci.name,
                                &f.name,
                                !treat_as_singleton,
                                idx,
                                &is_left_hint,
                                &[],
                                0,
                                &field_kw,
                                &mut entries,
                            );
                        }
                    }
                }
            } else {
                let fl = f.name.to_ascii_lowercase();
                if fl.contains("instance")
                    || fl.contains("local")
                    || fl.contains("current")
                    || fl.contains("main")
                    || fl.contains("player")
                    || fl.contains("singleton")
                    || fl == "s_instance"
                    || fl == "_instance"
                {
                    root_count += 1;
                    drill_unity_object(
                        &mut ur,
                        ptr,
                        &ci.assembly,
                        &ci.name,
                        &f.name,
                        false,
                        0,
                        &None,
                        &[],
                        0,
                        &field_kw,
                        &mut entries,
                    );
                }
            }
            if root_count >= 64 {
                break;
            }
        }
        if root_count >= 64 {
            break;
        }
    }

    Ok(UnitySnapshot {
        label: label.to_string(),
        backend,
        root_count,
        entries,
    })
}

fn detect_is_left_field(ur: &mut UnityReader, obj: u64) -> Option<(String, bool)> {
    let cls = ur.object_class(obj).ok()?;
    let fields = ur.class_fields(cls).ok()?;
    for f in fields {
        if f.is_static || f.is_literal || f.type_code != 0x02 {
            continue;
        }
        let fl = f.name.to_ascii_lowercase();
        if fl.contains("isleft") || fl == "left" || fl == "lefthand" {
            if let Ok(v) = ur.mem.read_u8(obj + (f.offset as u64)) {
                return Some((f.name, v != 0));
            }
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn drill_unity_object(
    ur: &mut UnityReader,
    obj: u64,
    assembly: &str,
    root_class: &str,
    root_static_field: &str,
    root_is_list: bool,
    list_index: usize,
    is_left_hint: &Option<(String, bool)>,
    chain: &[String],
    depth: usize,
    field_kw: &[&str],
    out: &mut BTreeMap<String, UnityPropEntry>,
) {
    if obj < 0x10000 || depth > 3 || out.len() > 25_000 {
        return;
    }
    let Ok(cls) = ur.object_class(obj) else { return };
    if cls < 0x10000 {
        return;
    }
    let Ok(fields) = ur.class_fields(cls) else { return };

    for f in fields {
        if f.is_static || f.is_literal || f.offset < 0x10 || f.offset > 0x2000 {
            continue;
        }
        let fl = f.name.to_ascii_lowercase();
        if depth == 0 && !field_kw.iter().any(|k| fl.contains(k)) {
            continue;
        }
        // Skip noisy Unity internal/UI/cross-hand fields
        if fl.contains("material")
            || fl.contains("audio")
            || fl.contains("sound")
            || fl.contains("sfx")
            || fl.contains("vfx")
            || fl.contains("particle")
            || fl.contains("prefab")
            || fl.contains("animator")
            || fl.contains("collider")
            || fl.contains("transform")
            || fl.contains("rigidbody")
            || fl.contains("renderer")
            || fl.contains("curve")
            || fl.contains("skeleton")
            || fl.contains("finger")
            || fl.contains("popup")
            || fl.contains("otherhand")
            || fl.contains("othercontroller")
            || fl == "manager"
            || fl == "rb"
            || fl == "joint"
        {
            continue;
        }

        let addr = obj + (f.offset as u64);
        let val = match f.type_code {
            0x02 => match ur.mem.read_u8(addr) {
                Ok(v) if v <= 1 => UnitySnapVal::Bool(v != 0),
                _ => continue,
            },
            0x04 | 0x05 => match ur.mem.read_u8(addr) {
                Ok(v) => UnitySnapVal::Byte(v),
                Err(_) => continue,
            },
            0x08 | 0x09 => match ur.mem.read_i32(addr) {
                Ok(v) => UnitySnapVal::Int(v),
                Err(_) => continue,
            },
            0x12 | 0x15 | 0x1c => match ur.mem.read_u64(addr) {
                Ok(ptr) if ptr >= 0x10000 => {
                    let cname = ur.object_class_name(ptr).unwrap_or_default();
                    if cname.is_empty()
                        || cname.starts_with("UnityEngine")
                        || cname == "String"
                        || cname == "GameObject"
                        || cname == "Transform"
                    {
                        continue;
                    }
                    // Drill deeper into weapon/hand/pickup/item objects (never repeat a field in the chain)
                    if depth < 3
                        && field_kw.iter().any(|k| fl.contains(k))
                        && !chain.iter().any(|prev| prev.eq_ignore_ascii_case(&f.name))
                    {
                        let mut next_chain = chain.to_vec();
                        next_chain.push(f.name.clone());
                        drill_unity_object(
                            ur,
                            ptr,
                            assembly,
                            root_class,
                            root_static_field,
                            root_is_list,
                            list_index,
                            is_left_hint,
                            &next_chain,
                            depth + 1,
                            field_kw,
                            out,
                        );
                    }
                    UnitySnapVal::Obj {
                        ptr,
                        class_name: cname,
                    }
                }
                Ok(0) => UnitySnapVal::Obj {
                    ptr: 0,
                    class_name: String::new(),
                },
                _ => continue,
            },
            _ => continue,
        };

        let entry = UnityPropEntry {
            assembly: assembly.to_string(),
            root_class: root_class.to_string(),
            root_static_field: root_static_field.to_string(),
            root_is_list,
            list_index,
            is_left_hint: is_left_hint.clone(),
            chain: chain.to_vec(),
            field_name: f.name,
            val,
        };
        let key = entry.full_path();
        out.entry(key).or_insert(entry);
    }
}

#[derive(Debug, Clone)]
pub struct UnityExtraWeaponSnap {
    pub label: String,
    pub preset: String,
    pub snapshot: UnitySnapshot,
}

#[derive(Debug, Clone)]
pub struct UnityWizardAnalysis {
    pub assembly: String,
    pub root_class: String,
    pub root_static_field: String,
    pub root_is_list: bool,
    pub is_left_field: Option<String>,
    pub weapon_chain: Vec<String>,
    pub left_chain: Vec<String>,
    pub right_chain: Vec<String>,
    pub equipped_field: Option<String>,
    pub ammo_field: Option<String>,
    pub infinite_ammo_field: Option<String>,
    pub profiles: Vec<(String, String, String)>,
    pub diff_logs: Vec<String>,
}

pub fn analyze_unity_snapshots(
    empty: &UnitySnapshot,
    armed: &UnitySnapshot,
    after_shot: Option<&UnitySnapshot>,
    primary_label: &str,
    primary_preset: &str,
    extras: &[UnityExtraWeaponSnap],
) -> UnityWizardAnalysis {
    let mut logs = Vec::new();
    let mut obj_hits: Vec<(&UnityPropEntry, i32)> = Vec::new();

    for (path, ae) in &armed.entries {
        let changed_from_empty = match empty.entries.get(path) {
            Some(ee) if ee.val != ae.val => {
                logs.push(format!(
                    "[Empty -> Armed] {path} : {} -> {}",
                    ee.val.describe(),
                    ae.val.describe()
                ));
                true
            }
            None => true, // Brand-new subobject appeared when picking up weapon!
            _ => false,
        };
        if !changed_from_empty {
            continue;
        }
        if let UnitySnapVal::Obj { ptr, class_name } = &ae.val {
            if *ptr >= 0x10000 {
                let mut score = 0;
                let fl = ae.field_name.to_ascii_lowercase();
                let cl = class_name.to_ascii_lowercase();
                if fl.contains("gun")
                    || fl.contains("weapon")
                    || fl.contains("item")
                    || fl.contains("held")
                    || fl.contains("pickup")
                    || fl.contains("attached")
                    || fl.contains("interactable")
                    || fl.contains("grip")
                {
                    score += 50;
                }
                if cl.contains("gun")
                    || cl.contains("weapon")
                    || cl.contains("pistol")
                    || cl.contains("shotgun")
                    || cl.contains("rifle")
                    || cl.contains("uzi")
                    || cl.contains("item")
                    || cl.contains("grip")
                {
                    score += 60;
                }
                // Strongly prefer objects reachable via Left/Right hand chains over random scene props
                let chain_joined = ae.chain.join(".").to_ascii_lowercase();
                if chain_joined.contains("hand") {
                    score += 40;
                }
                if ae.root_class.to_ascii_lowercase().contains("rigmanager")
                    || ae.root_class.to_ascii_lowercase() == "hand"
                {
                    score += 30;
                }
                if !ae.chain.is_empty() {
                    score += 15;
                }
                if score >= 50 {
                    obj_hits.push((ae, score));
                }
            }
        }
    }

    obj_hits.sort_by(|a, b| b.1.cmp(&a.1));

    let mut assembly = "Assembly-CSharp".to_string();
    let mut root_class = String::new();
    let mut root_static_field = String::new();
    let mut root_is_list = false;
    let mut is_left_field = None;
    let mut weapon_chain = Vec::new();
    let mut left_chain = Vec::new();
    let mut right_chain = Vec::new();
    let mut primary_cls = String::new();

    if let Some((best, score)) = obj_hits.first() {
        assembly = best.assembly.clone();
        root_class = best.root_class.clone();
        root_static_field = best.root_static_field.clone();
        root_is_list = best.root_is_list;
        is_left_field = best.is_left_hint.as_ref().map(|(n, _)| n.clone());

        let mut full_chain = best.chain.clone();
        full_chain.push(best.field_name.clone());

        if let UnitySnapVal::Obj { class_name, .. } = &best.val {
            primary_cls = class_name.clone();
        }

        if root_is_list {
            weapon_chain = full_chain;
            logs.push(format!(
                "==> Auto-detected Unity List weapon chain: {}.{} -> [{}] (class={}, score={score})",
                root_class,
                root_static_field,
                weapon_chain.join(" -> "),
                primary_cls
            ));
        } else {
            right_chain = full_chain.clone();
            left_chain = full_chain
                .iter()
                .map(|s| mirror_left_right(s))
                .collect();
            logs.push(format!(
                "==> Auto-detected Unity Singleton weapon chain: {}.{} -> [{}] (class={}, score={score})",
                root_class,
                root_static_field,
                right_chain.join(" -> "),
                primary_cls
            ));
        }
    }

    // Diff Armed -> After Shot for ammo_field
    let mut ammo_field: Option<String> = None;
    let mut infinite_ammo_field: Option<String> = None;

    if let Some(shot) = after_shot {
        for (path, ae) in &armed.entries {
            let Some(se) = shot.entries.get(path) else { continue };
            if ae.val == se.val {
                continue;
            }
            logs.push(format!(
                "[Armed -> Shot] {path} : {} -> {}",
                ae.val.describe(),
                se.val.describe()
            ));
            if let (UnitySnapVal::Int(before), UnitySnapVal::Int(after)) = (&ae.val, &se.val) {
                if (1..=5).contains(&(before - after)) && *after >= 0 && ammo_field.is_none() {
                    ammo_field = Some(ae.field_name.clone());
                    logs.push(format!(
                        "==> Auto-detected Unity ammo field: {} ({before} -> {after})",
                        ae.field_name
                    ));
                }
            }
        }
    }

    // Fallback ammo/infinite_ammo detection on the detected weapon's fields
    for e in armed.entries.values() {
        let fl = e.field_name.to_ascii_lowercase();
        if ammo_field.is_none()
            && matches!(e.val, UnitySnapVal::Int(v) if v >= 0)
            && fl.contains("ammo")
            && !fl.contains("max")
            && !fl.contains("infinit")
        {
            ammo_field = Some(e.field_name.clone());
        }
        if infinite_ammo_field.is_none()
            && matches!(e.val, UnitySnapVal::Bool(_))
            && fl.contains("infinit")
            && fl.contains("ammo")
        {
            infinite_ammo_field = Some(e.field_name.clone());
        }
    }

    let mut profiles = Vec::new();
    let k0 = if primary_cls.is_empty() {
        primary_label.to_ascii_lowercase()
    } else {
        clean_class_match_key(&primary_cls)
    };
    profiles.push((k0, primary_label.to_string(), primary_preset.to_string()));

    let target_chain = if root_is_list { &weapon_chain } else { &right_chain };
    for ex in extras {
        let found_cls = ex.snapshot.entries.values().find_map(|e| {
            if e.root_class == root_class && e.root_static_field == root_static_field {
                let mut fc = e.chain.clone();
                fc.push(e.field_name.clone());
                if &fc == target_chain {
                    if let UnitySnapVal::Obj { ptr, class_name } = &e.val {
                        if *ptr >= 0x10000 && !class_name.is_empty() {
                            return Some(class_name.clone());
                        }
                    }
                }
            }
            None
        });
        let kx = found_cls
            .as_deref()
            .map(clean_class_match_key)
            .unwrap_or_else(|| ex.label.to_ascii_lowercase());
        if !profiles.iter().any(|(ek, _, _)| ek == &kx) {
            profiles.push((kx, ex.label.clone(), ex.preset.clone()));
        }
    }

    UnityWizardAnalysis {
        assembly,
        root_class,
        root_static_field,
        root_is_list,
        is_left_field,
        weapon_chain,
        left_chain,
        right_chain,
        equipped_field: None,
        ammo_field,
        infinite_ammo_field,
        profiles,
        diff_logs: logs,
    }
}

pub fn generate_unity_plugin_json(
    id: &str,
    name: &str,
    author: &str,
    process: &str,
    backend: UnityBackend,
    a: &UnityWizardAnalysis,
) -> String {
    let engine = match backend {
        UnityBackend::Il2Cpp => "Unity IL2CPP",
        UnityBackend::Mono => "Unity Mono",
    };

    let fmt_chain = |v: &[String]| -> String {
        v.iter()
            .map(|s| escape_json_str(s))
            .collect::<Vec<_>>()
            .join(", ")
    };

    let mut u_lines = vec![
        format!("    \"assembly\": {}", escape_json_str(&a.assembly)),
        format!("    \"root_class\": {}", escape_json_str(&a.root_class)),
        format!(
            "    \"root_static_field\": {}",
            escape_json_str(&a.root_static_field)
        ),
        format!("    \"root_is_list\": {}", a.root_is_list),
    ];
    if a.root_is_list {
        if let Some(ref lf) = a.is_left_field {
            u_lines.push(format!("    \"is_left_field\": {}", escape_json_str(lf)));
        }
        u_lines.push(format!("    \"weapon_chain\": [{}]", fmt_chain(&a.weapon_chain)));
    } else {
        u_lines.push(format!("    \"left_chain\": [{}]", fmt_chain(&a.left_chain)));
        u_lines.push(format!("    \"right_chain\": [{}]", fmt_chain(&a.right_chain)));
    }
    if let Some(ref eq) = a.equipped_field {
        u_lines.push(format!("    \"equipped_field\": {}", escape_json_str(eq)));
    }
    if let Some(ref am) = a.ammo_field {
        u_lines.push(format!("    \"ammo_field\": {}", escape_json_str(am)));
    }
    if let Some(ref inf) = a.infinite_ammo_field {
        u_lines.push(format!(
            "    \"infinite_ammo_field\": {}",
            escape_json_str(inf)
        ));
    }

    let prof_lines: Vec<String> = a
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

    format!(
        "{{\n  \"id\": {},\n  \"name\": {},\n  \"type\": \"unity_memory\",\n  \"version\": \"1.0.0\",\n  \"author\": {},\n  \"official\": false,\n  \"singleplayer_only\": true,\n  \"engine\": {},\n  \"description\": {},\n  \"process\": {},\n  \"unity\": {{\n{}\n  }},\n  \"profiles\": {{\n{}\n  }},\n  \"default_profile\": {{ \"label\": \"Other\", \"mode\": \"off\" }}\n}}\n",
        escape_json_str(id),
        escape_json_str(name),
        escape_json_str(author),
        escape_json_str(engine),
        escape_json_str(&format!(
            "Zero-mod read-only {engine} adaptive triggers plugin for {name}."
        )),
        escape_json_str(process),
        u_lines.join(",\n"),
        prof_lines.join(",\n"),
    )
}

fn mirror_left_right(s: &str) -> String {
    if let Some(pos) = s.to_ascii_lowercase().find("right") {
        let mut out = String::new();
        out.push_str(&s[..pos]);
        let is_cap = s.as_bytes()[pos].is_ascii_uppercase();
        out.push_str(if is_cap { "Left" } else { "left" });
        out.push_str(&s[pos + 5..]);
        out
    } else if let Some(pos) = s.to_ascii_lowercase().find("left") {
        let mut out = String::new();
        out.push_str(&s[..pos]);
        let is_cap = s.as_bytes()[pos].is_ascii_uppercase();
        out.push_str(if is_cap { "Right" } else { "right" });
        out.push_str(&s[pos + 4..]);
        out
    } else {
        s.to_string()
    }
}
