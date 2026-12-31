//! Generic JSON-driven UE4 Memory Watcher plugin parser, evaluator, and PE AOB RVA scanner.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;

use psvr2_core::TriggerEffect;
use psvr2_core::json::{self, JsonValue, escape_json_str};

use crate::ue4::{Ue4Globals, Ue4Reader};
use crate::unity::UnityReader;

#[derive(Debug, Clone)]
pub struct WeaponProfileEntry {
    pub label: String,
    pub effect: TriggerEffect,
}

#[derive(Debug, Clone)]
pub struct Ue4HandMapping {
    pub left_controller_prop: String,
    pub right_controller_prop: String,
    pub weapon_prop: String,
    pub equipped_prop: Option<String>,
    pub ammo_prop: Option<String>,
    pub max_ammo_prop: Option<String>,
    pub infinite_ammo_prop: Option<String>,
    pub weapon_type_prop: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Ue4MemoryPlugin {
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub official: bool,
    pub singleplayer_only: bool,
    pub engine: String,
    pub description: String,
    pub process: String,
    pub globals: Ue4Globals,
    pub hands: Ue4HandMapping,
    pub profiles: BTreeMap<String, WeaponProfileEntry>,
    pub default_profile: WeaponProfileEntry,
}

#[derive(Debug, Clone)]
pub struct UnityHandMapping {
    pub assembly: String,
    pub root_class: String,
    pub root_static_field: String,
    pub root_is_list: bool,
    pub is_left_field: Option<String>,
    pub weapon_chain: Vec<String>,
    pub left_chain: Vec<String>,
    pub right_chain: Vec<String>,
    pub match_collection_class: Option<String>,
    pub match_collection_field: Option<String>,
    pub match_link_field: Option<String>,
    pub equipped_field: Option<String>,
    pub ammo_field: Option<String>,
    pub max_ammo_field: Option<String>,
    pub infinite_ammo_field: Option<String>,
    pub chambered_ptr_field: Option<String>,
    pub weapon_type_field: Option<String>,
    pub is_automatic_field: Option<String>,
    pub rpm_field: Option<String>,
    pub muzzle_velocity_field: Option<String>,
}

#[derive(Debug, Clone)]
pub struct UnityMemoryPlugin {
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub official: bool,
    pub singleplayer_only: bool,
    pub engine: String,
    pub description: String,
    pub process: String,
    pub unity: UnityHandMapping,
    pub profiles: BTreeMap<String, WeaponProfileEntry>,
    pub default_profile: WeaponProfileEntry,
}

#[derive(Debug, Clone)]
pub struct NativeModPlugin {
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub official: bool,
    pub engine: String,
    pub description: String,
    pub steam_folder: String,
    pub exe_check: String,
    pub mod_loader: String,
    pub mod_dll_name: String,
    pub mod_dll_url: String,
    pub melonloader_url: Option<String>,
    pub dotnet6_url: Option<String>,
    pub steam_launch_options: String,
    pub config_hint: String,
}

#[derive(Debug, Clone)]
pub enum GamePlugin {
    Ue4Memory(Ue4MemoryPlugin),
    UnityMemory(UnityMemoryPlugin),
    NativeMod(NativeModPlugin),
}

impl GamePlugin {
    pub fn id(&self) -> &str {
        match self {
            GamePlugin::Ue4Memory(p) => &p.id,
            GamePlugin::UnityMemory(p) => &p.id,
            GamePlugin::NativeMod(p) => &p.id,
        }
    }

    pub fn name(&self) -> &str {
        match self {
            GamePlugin::Ue4Memory(p) => &p.name,
            GamePlugin::UnityMemory(p) => &p.name,
            GamePlugin::NativeMod(p) => &p.name,
        }
    }

    pub fn from_json_str(raw: &str) -> Result<Self, String> {
        let root = json::parse(raw).map_err(|e| format!("JSON parse error: {e}"))?;
        let ptype = root
            .get_ci("type")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "missing 'type' field".to_string())?;

        match ptype {
            "ue4_memory" => Ok(GamePlugin::Ue4Memory(parse_ue4_plugin(&root)?)),
            "unity_memory" => Ok(GamePlugin::UnityMemory(parse_unity_plugin(&root)?)),
            "native_mod" => Ok(GamePlugin::NativeMod(parse_native_mod_plugin(&root)?)),
            other => Err(format!("unsupported plugin type '{other}'")),
        }
    }

    pub fn from_file(path: &Path) -> Result<Self, String> {
        let raw = fs::read_to_string(path)
            .map_err(|e| format!("failed reading {}: {e}", path.display()))?;
        Self::from_json_str(&raw)
    }
}

fn req_str(obj: &JsonValue, key: &str) -> Result<String, String> {
    obj.get_ci(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .ok_or_else(|| format!("missing string field '{key}'"))
}

fn opt_str(obj: &JsonValue, key: &str) -> Option<String> {
    obj.get_ci(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

pub fn parse_hex_or_dec_u64(v: &JsonValue) -> Option<u64> {
    if let Some(n) = v.as_i64() {
        return u64::try_from(n).ok();
    }
    let s = v.as_str()?.trim();
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        u64::from_str_radix(hex, 16).ok()
    } else {
        s.parse::<u64>().ok()
    }
}

fn parse_profile_entry(v: &JsonValue, fallback_label: &str) -> Result<WeaponProfileEntry, String> {
    let label = opt_str(v, "label").unwrap_or_else(|| fallback_label.to_string());
    let effect = TriggerEffect::from_json(v)?;
    Ok(WeaponProfileEntry { label, effect })
}

fn parse_ue4_plugin(root: &JsonValue) -> Result<Ue4MemoryPlugin, String> {
    let id = req_str(root, "id")?;
    let name = req_str(root, "name")?;
    let version = opt_str(root, "version").unwrap_or_else(|| "1.0.0".to_string());
    let author = opt_str(root, "author").unwrap_or_else(|| "community".to_string());
    let official = root
        .get_ci("official")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let singleplayer_only = root
        .get_ci("singleplayer_only")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let engine = opt_str(root, "engine").unwrap_or_else(|| "Unreal Engine 4".to_string());
    let description = opt_str(root, "description").unwrap_or_default();
    let process = req_str(root, "process")?;

    let g = root
        .get_ci("globals")
        .ok_or_else(|| "missing 'globals' object".to_string())?;
    let globals = Ue4Globals {
        fname_pool_rva: g
            .get_ci("fname_pool_rva")
            .and_then(parse_hex_or_dec_u64)
            .ok_or_else(|| "missing/invalid globals.fname_pool_rva".to_string())?,
        guobject_array_rva: g
            .get_ci("guobject_array_rva")
            .and_then(parse_hex_or_dec_u64)
            .ok_or_else(|| "missing/invalid globals.guobject_array_rva".to_string())?,
        gworld_rva: g
            .get_ci("gworld_rva")
            .and_then(parse_hex_or_dec_u64)
            .ok_or_else(|| "missing/invalid globals.gworld_rva".to_string())?,
    };

    let h = root
        .get_ci("hands")
        .ok_or_else(|| "missing 'hands' object".to_string())?;
    let hands = Ue4HandMapping {
        left_controller_prop: opt_str(h, "left_controller_prop").unwrap_or_default(),
        right_controller_prop: opt_str(h, "right_controller_prop").unwrap_or_default(),
        weapon_prop: req_str(h, "weapon_prop")?,
        equipped_prop: opt_str(h, "equipped_prop"),
        ammo_prop: opt_str(h, "ammo_prop"),
        max_ammo_prop: opt_str(h, "max_ammo_prop"),
        infinite_ammo_prop: opt_str(h, "infinite_ammo_prop"),
        weapon_type_prop: opt_str(h, "weapon_type_prop"),
    };

    let mut profiles = BTreeMap::new();
    if let Some(JsonValue::Object(entries)) = root.get_ci("profiles") {
        for (k, v) in entries {
            let entry = parse_profile_entry(v, k)?;
            profiles.insert(k.to_ascii_lowercase(), entry);
        }
    }

    let default_profile = match root.get_ci("default_profile") {
        Some(v) => parse_profile_entry(v, "Weapon")?,
        None => WeaponProfileEntry {
            label: "Weapon".to_string(),
            effect: TriggerEffect::Weapon {
                start_position: 2,
                end_position: 5,
                strength: 5,
            },
        },
    };

    Ok(Ue4MemoryPlugin {
        id,
        name,
        version,
        author,
        official,
        singleplayer_only,
        engine,
        description,
        process,
        globals,
        hands,
        profiles,
        default_profile,
    })
}

fn opt_str_vec(obj: &JsonValue, key: &str) -> Vec<String> {
    match obj.get_ci(key) {
        Some(JsonValue::Array(items)) => items
            .iter()
            .filter_map(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from))
            .collect(),
        _ => Vec::new(),
    }
}

fn parse_unity_plugin(root: &JsonValue) -> Result<UnityMemoryPlugin, String> {
    let id = req_str(root, "id")?;
    let name = req_str(root, "name")?;
    let version = opt_str(root, "version").unwrap_or_else(|| "1.0.0".to_string());
    let author = opt_str(root, "author").unwrap_or_else(|| "community".to_string());
    let official = root
        .get_ci("official")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let singleplayer_only = root
        .get_ci("singleplayer_only")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let engine = opt_str(root, "engine").unwrap_or_else(|| "Unity".to_string());
    let description = opt_str(root, "description").unwrap_or_default();
    let process = req_str(root, "process")?;

    let u = root
        .get_ci("unity")
        .ok_or_else(|| "missing 'unity' object".to_string())?;
    let root_is_list = u
        .get_ci("root_is_list")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let unity = UnityHandMapping {
        assembly: opt_str(u, "assembly").unwrap_or_else(|| "Assembly-CSharp".to_string()),
        root_class: req_str(u, "root_class")?,
        root_static_field: req_str(u, "root_static_field")?,
        root_is_list,
        is_left_field: opt_str(u, "is_left_field"),
        weapon_chain: opt_str_vec(u, "weapon_chain"),
        left_chain: opt_str_vec(u, "left_chain"),
        right_chain: opt_str_vec(u, "right_chain"),
        match_collection_class: opt_str(u, "match_collection_class"),
        match_collection_field: opt_str(u, "match_collection_field"),
        match_link_field: opt_str(u, "match_link_field"),
        equipped_field: opt_str(u, "equipped_field"),
        ammo_field: opt_str(u, "ammo_field"),
        max_ammo_field: opt_str(u, "max_ammo_field"),
        infinite_ammo_field: opt_str(u, "infinite_ammo_field"),
        chambered_ptr_field: opt_str(u, "chambered_ptr_field"),
        weapon_type_field: opt_str(u, "weapon_type_field"),
        is_automatic_field: opt_str(u, "is_automatic_field"),
        rpm_field: opt_str(u, "rpm_field"),
        muzzle_velocity_field: opt_str(u, "muzzle_velocity_field"),
    };

    let mut profiles = BTreeMap::new();
    if let Some(JsonValue::Object(entries)) = root.get_ci("profiles") {
        for (k, v) in entries {
            let entry = parse_profile_entry(v, k)?;
            profiles.insert(k.to_ascii_lowercase(), entry);
        }
    }

    let default_profile = match root.get_ci("default_profile") {
        Some(v) => parse_profile_entry(v, "Other")?,
        None => WeaponProfileEntry {
            label: "Other".to_string(),
            effect: TriggerEffect::Off,
        },
    };

    Ok(UnityMemoryPlugin {
        id,
        name,
        version,
        author,
        official,
        singleplayer_only,
        engine,
        description,
        process,
        unity,
        profiles,
        default_profile,
    })
}

fn parse_native_mod_plugin(root: &JsonValue) -> Result<NativeModPlugin, String> {
    Ok(NativeModPlugin {
        id: req_str(root, "id")?,
        name: req_str(root, "name")?,
        version: opt_str(root, "version").unwrap_or_else(|| "0.1.0".to_string()),
        author: opt_str(root, "author").unwrap_or_else(|| "community".to_string()),
        official: root
            .get_ci("official")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        engine: opt_str(root, "engine").unwrap_or_else(|| "Unity".to_string()),
        description: opt_str(root, "description").unwrap_or_default(),
        steam_folder: req_str(root, "steam_folder")?,
        exe_check: opt_str(root, "exe_check").unwrap_or_default(),
        mod_loader: opt_str(root, "mod_loader").unwrap_or_else(|| "melonloader_il2cpp_net6".to_string()),
        mod_dll_name: req_str(root, "mod_dll_name")?,
        mod_dll_url: req_str(root, "mod_dll_url")?,
        melonloader_url: opt_str(root, "melonloader_url"),
        dotnet6_url: opt_str(root, "dotnet6_url"),
        steam_launch_options: opt_str(root, "steam_launch_options").unwrap_or_default(),
        config_hint: opt_str(root, "config_hint").unwrap_or_default(),
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginHandEval {
    pub effect: TriggerEffect,
    pub label: String,
    pub object_class: String,
}

fn read_bool_prop(ue: &mut Ue4Reader, obj: u64, name: &str) -> Option<bool> {
    let p = ue.find_property(obj, name).ok()??;
    let v = ue.mem.read_u8(obj + p.offset).ok()?;
    Some(v != 0)
}

fn read_u8_prop(ue: &mut Ue4Reader, obj: u64, name: &str) -> Option<u8> {
    let p = ue.find_property(obj, name).ok()??;
    ue.mem.read_u8(obj + p.offset).ok()
}

fn read_i32_prop(ue: &mut Ue4Reader, obj: u64, name: &str) -> Option<i32> {
    let p = ue.find_property(obj, name).ok()??;
    ue.mem.read_i32(obj + p.offset).ok()
}

/// Evaluates Left and Right hands of any UE4 game using its JSON plugin definition.
pub fn evaluate_ue4_plugin_pawn(
    ue: &mut Ue4Reader,
    plugin: &Ue4MemoryPlugin,
    pawn: u64,
) -> (PluginHandEval, PluginHandEval) {
    let left_ctrl = if plugin.hands.left_controller_prop.is_empty() {
        pawn
    } else {
        ue.read_object_prop(pawn, &plugin.hands.left_controller_prop)
            .ok()
            .flatten()
            .unwrap_or(0)
    };
    let right_ctrl = if plugin.hands.right_controller_prop.is_empty() {
        pawn
    } else {
        ue.read_object_prop(pawn, &plugin.hands.right_controller_prop)
            .ok()
            .flatten()
            .unwrap_or(0)
    };

    (
        evaluate_ue4_plugin_hand(ue, plugin, left_ctrl),
        evaluate_ue4_plugin_hand(ue, plugin, right_ctrl),
    )
}

fn evaluate_ue4_plugin_hand(
    ue: &mut Ue4Reader,
    plugin: &Ue4MemoryPlugin,
    controller: u64,
) -> PluginHandEval {
    if controller < 0x10000 {
        return PluginHandEval {
            effect: TriggerEffect::Off,
            label: "No controller -> Off".to_string(),
            object_class: String::new(),
        };
    }

    let Some(gun) = ue
        .read_object_prop(controller, &plugin.hands.weapon_prop)
        .ok()
        .flatten()
    else {
        return PluginHandEval {
            effect: TriggerEffect::Off,
            label: "Empty hand -> Off".to_string(),
            object_class: String::new(),
        };
    };

    let obj_cls = ue.object_class_name(gun).unwrap_or_default();
    let obj_name = ue.object_name(gun).unwrap_or_default();
    let cls_lower = obj_cls.to_ascii_lowercase();
    let name_lower = obj_name.to_ascii_lowercase();

    if let Some(ref eq_prop) = plugin.hands.equipped_prop {
        if !read_bool_prop(ue, gun, eq_prop).unwrap_or(false) {
            return PluginHandEval {
                effect: TriggerEffect::Off,
                label: "Holstered / Empty hand -> Off".to_string(),
                object_class: obj_cls,
            };
        }
    }

    let ammo = plugin
        .hands
        .ammo_prop
        .as_deref()
        .and_then(|p| read_i32_prop(ue, gun, p));
    let max_ammo = plugin
        .hands
        .max_ammo_prop
        .as_deref()
        .and_then(|p| read_i32_prop(ue, gun, p));
    let infinite = plugin
        .hands
        .infinite_ammo_prop
        .as_deref()
        .and_then(|p| read_bool_prop(ue, gun, p))
        .unwrap_or(false);

    // Match profile either by exact WeaponType byte/int or by UClass/object name substring
    let mut matched_explicit: Option<&WeaponProfileEntry> = None;
    if let Some(ref wt_prop) = plugin.hands.weapon_type_prop {
        if let Some(wt_val) = read_u8_prop(ue, gun, wt_prop) {
            matched_explicit = plugin.profiles.get(&wt_val.to_string());
        }
    } else {
        matched_explicit = plugin
            .profiles
            .iter()
            .find(|(k, _)| cls_lower.contains(k.as_str()) || name_lower.contains(k.as_str()))
            .map(|(_, v)| v);
    }

    // If the plugin defines an ammo_prop (firearm property) and the held object does NOT
    // even have that property (e.g. holding an enemy, knife, box, or magazine in HeldObject)
    // AND its class didn't explicitly match a configured profile -> treat as non-weapon -> Off!
    if plugin.hands.ammo_prop.is_some() && ammo.is_none() && matched_explicit.is_none() {
        return PluginHandEval {
            effect: TriggerEffect::Off,
            label: format!("Non-weapon [{obj_cls}] -> Off"),
            object_class: obj_cls,
        };
    }

    if !infinite {
        if let Some(a) = ammo {
            if a <= 0 {
                let max_str = max_ammo.map(|m| format!("/{m}")).unwrap_or_default();
                return PluginHandEval {
                    effect: TriggerEffect::Off,
                    label: format!("EMPTY [{obj_cls}] ({a}{max_str}) -> Off"),
                    object_class: obj_cls,
                };
            }
        }
    }

    let chosen: &WeaponProfileEntry = matched_explicit.unwrap_or(&plugin.default_profile);

    let ammo_suffix = match (ammo, max_ammo) {
        (Some(a), Some(m)) => format!(" ({a}/{m})"),
        (Some(a), None) => format!(" ({a})"),
        _ => String::new(),
    };

    PluginHandEval {
        effect: chosen.effect.clone(),
        label: format!(
            "{} [{obj_cls}]{ammo_suffix} -> {}",
            chosen.label,
            chosen.effect.mode_name()
        ),
        object_class: obj_cls,
    }
}

#[derive(Debug, Clone)]
pub struct CapturedLiveWeapon {
    pub hand: String,
    pub match_key: String,
    pub class_name: String,
    pub object_name: String,
    pub weapon_type: Option<u8>,
}

/// Inspects the currently running UE4 game for `plugin` and captures the exact match key
/// (`WeaponType` byte or cleaned `UClass` name) of whichever hand is currently holding a weapon.
pub fn capture_live_weapon(plugin: &Ue4MemoryPlugin) -> Result<CapturedLiveWeapon, String> {
    let mem = crate::proc_mem::ProcMem::attach_by_name(&plugin.process)
        .map_err(|e| format!("Could not attach to {}: {e}", plugin.process))?;
    let mut ue = Ue4Reader::new(mem, plugin.globals)
        .map_err(|e| format!("UE4 init failed: {e}"))?;
    let (_, _, pawn) = ue
        .get_local_pawn()
        .map_err(|e| format!("Failed reading LocalPawn: {e}"))?;
    if pawn < 0x10000 {
        return Err("Player Pawn is null — load into a playable map first!".to_string());
    }

    // Check Right hand first, then Left hand
    let hands_to_check = [
        ("right", plugin.hands.right_controller_prop.as_str()),
        ("left", plugin.hands.left_controller_prop.as_str()),
    ];

    for (hand_label, ctrl_prop) in hands_to_check {
        let ctrl = if ctrl_prop.is_empty() {
            pawn
        } else {
            ue.read_object_prop(pawn, ctrl_prop)
                .ok()
                .flatten()
                .unwrap_or(0)
        };
        if ctrl < 0x10000 {
            continue;
        }
        let Some(gun) = ue
            .read_object_prop(ctrl, &plugin.hands.weapon_prop)
            .ok()
            .flatten()
        else {
            continue;
        };
        if let Some(ref eq_prop) = plugin.hands.equipped_prop {
            if !read_bool_prop(&mut ue, gun, eq_prop).unwrap_or(false) {
                continue;
            }
        }
        let class_name = ue.object_class_name(gun).unwrap_or_default();
        let object_name = ue.object_name(gun).unwrap_or_default();
        let wt = plugin
            .hands
            .weapon_type_prop
            .as_deref()
            .and_then(|p| read_u8_prop(&mut ue, gun, p));

        let match_key = if let Some(v) = wt {
            v.to_string()
        } else {
            clean_class_match_key(&class_name)
        };

        return Ok(CapturedLiveWeapon {
            hand: hand_label.to_string(),
            match_key,
            class_name,
            object_name,
            weapon_type: wt,
        });
    }

    Err("No weapon detected in Right or Left hand — hold the weapon during the 5s countdown!".to_string())
}

pub fn clean_class_match_key(class_name: &str) -> String {
    let lower = class_name.trim().to_ascii_lowercase();
    let stripped = lower.strip_suffix("_c").unwrap_or(&lower);
    let stripped = stripped.strip_prefix("bp_").unwrap_or(stripped);
    if stripped.is_empty() {
        lower
    } else {
        stripped.to_string()
    }
}

pub fn preset_to_json_fields(preset: &str, label: &str) -> String {
    let trimmed = preset.trim();
    if trimmed.starts_with('{') && trimmed.ends_with('}') {
        return trimmed.to_string();
    }
    let lbl = escape_json_str(label);
    match trimmed.to_ascii_lowercase().as_str() {
        "pistol_heavy" | "revolver" | "deagle" => format!(
            r#"{{ "label": {lbl}, "mode": "weapon", "start_position": 2, "end_position": 6, "strength": 6 }}"#
        ),
        "shotgun" => format!(
            r#"{{ "label": {lbl}, "mode": "weapon", "start_position": 2, "end_position": 8, "strength": 8 }}"#
        ),
        "rifle_semi" | "sniper" | "rifle" => format!(
            r#"{{ "label": {lbl}, "mode": "weapon", "start_position": 3, "end_position": 7, "strength": 7 }}"#
        ),
        "smg" | "uzi" => format!(
            r#"{{ "label": {lbl}, "mode": "vibration", "position": 2, "amplitude": 7, "frequency": 35 }}"#
        ),
        "rifle_auto" | "assault" => format!(
            r#"{{ "label": {lbl}, "mode": "vibration", "position": 2, "amplitude": 6, "frequency": 25 }}"#
        ),
        "minigun" | "lmg" => format!(
            r#"{{ "label": {lbl}, "mode": "vibration", "position": 1, "amplitude": 8, "frequency": 45 }}"#
        ),
        "bow" | "crossbow" => format!(
            r#"{{ "label": {lbl}, "mode": "bow", "start_position": 1, "end_position": 7, "strength": 7, "snap_force": 7 }}"#
        ),
        "chainsaw" | "machine" => format!(
            r#"{{ "label": {lbl}, "mode": "machine", "start_position": 1, "end_position": 9, "amplitude_a": 5, "amplitude_b": 7, "frequency": 40, "period": 5 }}"#
        ),
        "galloping" | "burst" => format!(
            r#"{{ "label": {lbl}, "mode": "galloping", "start_position": 1, "end_position": 8, "first_foot": 2, "second_foot": 5, "frequency": 18 }}"#
        ),
        "heavy_resistance" | "slope" => format!(
            r#"{{ "label": {lbl}, "mode": "slope_feedback", "start_position": 1, "end_position": 8, "start_strength": 1, "end_strength": 8 }}"#
        ),
        "soft_wall" | "feedback" => format!(
            r#"{{ "label": {lbl}, "mode": "feedback", "position": 4, "strength": 4 }}"#
        ),
        "off" => format!(r#"{{ "label": {lbl}, "mode": "off" }}"#),
        "heavy" => format!(
            r#"{{ "label": {lbl}, "mode": "weapon", "start_position": 3, "end_position": 8, "strength": 8 }}"#
        ),
        _ => format!(
            r#"{{ "label": {lbl}, "mode": "weapon", "start_position": 2, "end_position": 4, "strength": 3 }}"#
        ),
    }
}

// -----------------------------------------------------------------------------
// Generic Unity (IL2CPP + Mono) Read-Only Memory Plugin Evaluator & Live Capture
// -----------------------------------------------------------------------------

fn resolve_unity_hand_weapons(
    ur: &mut UnityReader,
    plugin: &UnityMemoryPlugin,
) -> (Option<u64>, Option<u64>, bool) {
    let Ok(Some(ci)) = ur.find_class(&plugin.unity.assembly, &plugin.unity.root_class) else {
        return (None, None, false);
    };
    let Ok(Some(root_ptr)) = ur.read_static_ptr(&ci, &plugin.unity.root_static_field) else {
        return (None, None, false);
    };

    let (mut lw, mut rw) = if plugin.unity.root_is_list {
        let Ok(elems) = ur.read_collection_objects(root_ptr, 8) else {
            return (None, None, false);
        };
        if elems.is_empty() {
            return (None, None, false);
        }
        let mut left_hand = None;
        let mut right_hand = None;
        if let Some(ref lf) = plugin.unity.is_left_field {
            for elem in elems {
                if let Ok(Some(is_l)) = ur.read_field_bool(elem, lf) {
                    if is_l && left_hand.is_none() {
                        left_hand = Some(elem);
                    } else if !is_l && right_hand.is_none() {
                        right_hand = Some(elem);
                    }
                }
            }
        } else {
            left_hand = elems.first().copied();
            right_hand = elems.get(1).copied();
        }
        let lw = left_hand.and_then(|h| ur.follow_chain(h, &plugin.unity.weapon_chain).ok().flatten());
        let rw = right_hand.and_then(|h| ur.follow_chain(h, &plugin.unity.weapon_chain).ok().flatten());
        (lw, rw)
    } else {
        // If the static root is a 1-element cache/collection (e.g. BONEWORKS RigManager._cache),
        // unwrap its single live instance automatically!
        let actual_root = {
            let rcls = ur.object_class_name(root_ptr).unwrap_or_default();
            if rcls.starts_with("List`") || rcls.starts_with("Dictionary`") || rcls.contains("Cache") {
                match ur.read_collection_objects(root_ptr, 2).ok().and_then(|v| v.into_iter().next()) {
                    Some(first) => first,
                    None => return (None, None, false),
                }
            } else {
                root_ptr
            }
        };
        let lw = if plugin.unity.left_chain.is_empty() {
            None
        } else {
            ur.follow_chain(actual_root, &plugin.unity.left_chain).ok().flatten()
        };
        let rw = if plugin.unity.right_chain.is_empty() {
            None
        } else {
            ur.follow_chain(actual_root, &plugin.unity.right_chain).ok().flatten()
        };
        (lw, rw)
    };

    // Optional inverse-link lookup (e.g. BONEWORKS: match Hand's held Interactable against
    // Gun._cache[].triggerGrip.interactable, or Hand* against Gun._cache[].triggerGrip.attachedHands!)
    if let (Some(mc_cls), Some(mc_field), Some(link_expr)) = (
        plugin.unity.match_collection_class.as_deref(),
        plugin.unity.match_collection_field.as_deref(),
        plugin.unity.match_link_field.as_deref(),
    ) {
        if lw.is_some() || rw.is_some() {
            let link_steps: Vec<String> = link_expr
                .split('.')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
                .collect();
            let mut matched_l = None;
            let mut matched_r = None;
            if let Ok(Some(gci)) = ur.find_class(&plugin.unity.assembly, mc_cls) {
                if let Ok(Some(cache_ptr)) = ur.read_static_ptr(&gci, mc_field) {
                    if let Ok(objs) = ur.read_collection_objects(cache_ptr, 128) {
                        for obj in objs {
                            let Ok(Some(link_ptr)) = ur.follow_chain(obj, &link_steps) else {
                                continue;
                            };
                            let lcls = ur.object_class_name(link_ptr).unwrap_or_default();
                            if lcls.starts_with("List`") {
                                if let Ok(elems) = ur.read_list_objects(link_ptr, 8) {
                                    if let Some(lv) = lw {
                                        if elems.contains(&lv) {
                                            matched_l = Some(obj);
                                        }
                                    }
                                    if let Some(rv) = rw {
                                        if elems.contains(&rv) {
                                            matched_r = Some(obj);
                                        }
                                    }
                                }
                            } else {
                                if lw == Some(link_ptr) {
                                    matched_l = Some(obj);
                                }
                                if rw == Some(link_ptr) {
                                    matched_r = Some(obj);
                                }
                            }
                            if (lw.is_none() || matched_l.is_some())
                                && (rw.is_none() || matched_r.is_some())
                            {
                                break;
                            }
                        }
                    }
                }
            }
            lw = matched_l;
            rw = matched_r;
        }
    }

    (lw, rw, true)
}

/// Evaluates Left and Right hands of any Unity (IL2CPP/Mono) game using its JSON plugin definition.
pub fn evaluate_unity_plugin(
    ur: &mut UnityReader,
    plugin: &UnityMemoryPlugin,
) -> (PluginHandEval, PluginHandEval) {
    let (left_gun, right_gun, root_found) = resolve_unity_hand_weapons(ur, plugin);
    if !root_found {
        let idle = PluginHandEval {
            effect: TriggerEffect::Off,
            label: "In menu / loading -> Off".to_string(),
            object_class: String::new(),
        };
        return (idle.clone(), idle);
    }
    (
        evaluate_unity_weapon_obj(ur, plugin, left_gun),
        evaluate_unity_weapon_obj(ur, plugin, right_gun),
    )
}

fn evaluate_unity_weapon_obj(
    ur: &mut UnityReader,
    plugin: &UnityMemoryPlugin,
    gun_opt: Option<u64>,
) -> PluginHandEval {
    let Some(gun) = gun_opt else {
        return PluginHandEval {
            effect: TriggerEffect::Off,
            label: "Empty hand -> Off".to_string(),
            object_class: String::new(),
        };
    };

    let obj_cls = ur.object_class_name(gun).unwrap_or_default();
    let cls_lower = obj_cls.to_ascii_lowercase();

    if let Some(ref eq_field) = plugin.unity.equipped_field {
        if !ur.read_field_bool(gun, eq_field).ok().flatten().unwrap_or(false) {
            return PluginHandEval {
                effect: TriggerEffect::Off,
                label: "Holstered / Empty hand -> Off".to_string(),
                object_class: obj_cls,
            };
        }
    }

    if let Some(ref ch_field) = plugin.unity.chambered_ptr_field {
        if ur.read_field_ptr(gun, ch_field).ok().flatten().is_none() {
            return PluginHandEval {
                effect: TriggerEffect::Off,
                label: format!("EMPTY / Unchambered [{obj_cls}] -> Off"),
                object_class: obj_cls,
            };
        }
    }

    let ammo = plugin
        .unity
        .ammo_field
        .as_deref()
        .and_then(|f| ur.read_field_i32(gun, f).ok().flatten());
    let max_ammo = plugin
        .unity
        .max_ammo_field
        .as_deref()
        .and_then(|f| ur.read_field_i32(gun, f).ok().flatten());
    let infinite = plugin
        .unity
        .infinite_ammo_field
        .as_deref()
        .and_then(|f| ur.read_field_bool(gun, f).ok().flatten())
        .unwrap_or(false);

    let mut matched_explicit: Option<&WeaponProfileEntry> = None;
    let mut detail_tag = String::new();

    if let Some(ref wt_field) = plugin.unity.weapon_type_field {
        if let Some(wt_val) = ur.read_field_i32(gun, wt_field).ok().flatten() {
            matched_explicit = plugin.profiles.get(&wt_val.to_string());
        } else if let Some(wt_u8) = ur.read_field_u8(gun, wt_field).ok().flatten() {
            matched_explicit = plugin.profiles.get(&wt_u8.to_string());
        }
    } else if let Some(ref auto_field) = plugin.unity.is_automatic_field {
        let is_auto = ur.read_field_bool(gun, auto_field).ok().flatten().unwrap_or(false);
        let rpm = plugin
            .unity
            .rpm_field
            .as_deref()
            .and_then(|f| ur.read_field_f32(gun, f).ok().flatten());
        let mv = plugin
            .unity
            .muzzle_velocity_field
            .as_deref()
            .and_then(|f| ur.read_field_f32(gun, f).ok().flatten());

        if is_auto {
            let fast = rpm.map(|r| r >= 750.0).unwrap_or(false);
            let keys: &[&str] = if fast {
                &["auto_fast", "smg", "auto", "rifle_auto"]
            } else {
                &["auto", "rifle_auto", "auto_fast", "smg"]
            };
            matched_explicit = keys.iter().find_map(|k| plugin.profiles.get(*k));
            if let Some(r) = rpm {
                detail_tag = format!(", auto {:.0} RPM", r);
            } else {
                detail_tag = ", auto".to_string();
            }
        } else {
            let heavy = mv.map(|v| v >= 500.0).unwrap_or(false);
            let keys: &[&str] = if heavy {
                &["semi_heavy", "rifle_semi", "semi_light", "pistol"]
            } else {
                &["semi_light", "pistol", "semi_heavy"]
            };
            matched_explicit = keys.iter().find_map(|k| plugin.profiles.get(*k));
            detail_tag = if heavy { ", semi heavy" } else { ", semi" }.to_string();
        }
    } else {
        matched_explicit = plugin
            .profiles
            .iter()
            .find(|(k, _)| cls_lower.contains(k.as_str()))
            .map(|(_, v)| v);
    }

    if plugin.unity.ammo_field.is_some() && ammo.is_none() && matched_explicit.is_none() {
        return PluginHandEval {
            effect: TriggerEffect::Off,
            label: format!("Non-weapon [{obj_cls}] -> Off"),
            object_class: obj_cls,
        };
    }

    if !infinite {
        if let Some(a) = ammo {
            if a <= 0 {
                let max_str = max_ammo.map(|m| format!("/{m}")).unwrap_or_default();
                return PluginHandEval {
                    effect: TriggerEffect::Off,
                    label: format!("EMPTY [{obj_cls}] ({a}{max_str}) -> Off"),
                    object_class: obj_cls,
                };
            }
        }
    }

    let chosen = matched_explicit.unwrap_or(&plugin.default_profile);
    let ammo_suffix = match (ammo, max_ammo) {
        (Some(a), Some(m)) => format!(" ({a}/{m})"),
        (Some(a), None) => format!(" ({a})"),
        _ => String::new(),
    };

    PluginHandEval {
        effect: chosen.effect.clone(),
        label: format!(
            "{} [{obj_cls}{detail_tag}]{ammo_suffix} -> {}",
            chosen.label,
            chosen.effect.mode_name()
        ),
        object_class: obj_cls,
    }
}

/// Captures the currently held weapon class / weapon_type from a running Unity game for Edit Plugin.
pub fn capture_live_unity_weapon(plugin: &UnityMemoryPlugin) -> Result<CapturedLiveWeapon, String> {
    let mut ur = UnityReader::attach(&plugin.process)
        .map_err(|e| format!("Could not attach to Unity game {}: {e}", plugin.process))?;
    let (left_gun, right_gun, root_found) = resolve_unity_hand_weapons(&mut ur, plugin);
    if !root_found {
        return Err("Unity root object is null — load into a playable level first!".to_string());
    }

    for (hand_label, gun_opt) in [("right", right_gun), ("left", left_gun)] {
        let Some(gun) = gun_opt else { continue };
        if let Some(ref eq_field) = plugin.unity.equipped_field {
            if !ur.read_field_bool(gun, eq_field).ok().flatten().unwrap_or(false) {
                continue;
            }
        }
        let class_name = ur.object_class_name(gun).unwrap_or_default();
        let wt = plugin
            .unity
            .weapon_type_field
            .as_deref()
            .and_then(|f| ur.read_field_u8(gun, f).ok().flatten());
        let match_key = if let Some(v) = wt {
            v.to_string()
        } else {
            clean_class_match_key(&class_name)
        };
        return Ok(CapturedLiveWeapon {
            hand: hand_label.to_string(),
            match_key,
            object_name: class_name.clone(),
            class_name,
            weapon_type: wt,
        });
    }

    Err("No weapon detected in Right or Left hand — hold the weapon during the 5s countdown!".to_string())
}

// -----------------------------------------------------------------------------
// PE64 Static AOB Scanner (helps users create new UE4 JSON plugins in 1 command!)
// -----------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct ScannedUe4Rvas {
    pub fname_pool: Vec<u64>,
    pub guobject_array: Vec<u64>,
    pub gworld: Vec<u64>,
}

pub fn scan_ue4_exe_rvas(exe_path: &Path) -> io::Result<ScannedUe4Rvas> {
    let data = fs::read(exe_path)?;
    if data.len() < 0x100 || &data[0..2] != b"MZ" {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Not a PE binary"));
    }
    let pe_off = u32::from_le_bytes(data[0x3C..0x40].try_into().unwrap()) as usize;
    if pe_off + 24 >= data.len() || &data[pe_off..pe_off + 4] != b"PE\0\0" {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Invalid PE header"));
    }
    let num_sec = u16::from_le_bytes(data[pe_off + 6..pe_off + 8].try_into().unwrap()) as usize;
    let opt_sz = u16::from_le_bytes(data[pe_off + 20..pe_off + 22].try_into().unwrap()) as usize;
    let sec_off = pe_off + 24 + opt_sz;

    let mut text_va = 0u64;
    let mut text_raw = 0usize;
    let mut text_rsize = 0usize;

    for i in 0..num_sec {
        let o = sec_off + i * 40;
        if o + 40 > data.len() {
            break;
        }
        let name = &data[o..o + 8];
        if name.starts_with(b".text") {
            text_va = u32::from_le_bytes(data[o + 12..o + 16].try_into().unwrap()) as u64;
            text_rsize = u32::from_le_bytes(data[o + 16..o + 20].try_into().unwrap()) as usize;
            text_raw = u32::from_le_bytes(data[o + 20..o + 24].try_into().unwrap()) as usize;
            break;
        }
    }
    if text_rsize == 0 || text_raw + text_rsize > data.len() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, ".text section not found"));
    }

    let text = &data[text_raw..text_raw + text_rsize];

    let fname_pool = scan_rip_targets(
        text,
        text_va,
        &[Some(0x74), Some(0x09), Some(0x48), Some(0x8D), Some(0x15), None, None, None, None, Some(0xEB), Some(0x16)],
        5,
        9,
    );
    let guobject_array = scan_rip_targets(
        text,
        text_va,
        &[Some(0x48), Some(0x8B), Some(0x05), None, None, None, None, Some(0x48), Some(0x8B), Some(0x0C), Some(0xC8), Some(0x48), Some(0x8D), Some(0x04), Some(0xD1)],
        3,
        7,
    );
    let gworld = scan_rip_targets(
        text,
        text_va,
        &[Some(0x48), Some(0x8B), Some(0x1D), None, None, None, None, Some(0x48), Some(0x85), Some(0xDB), Some(0x74), None, Some(0x41), Some(0xB0), Some(0x01)],
        3,
        7,
    );

    Ok(ScannedUe4Rvas {
        fname_pool,
        guobject_array,
        gworld,
    })
}

fn scan_rip_targets(
    text: &[u8],
    text_va: u64,
    pat: &[Option<u8>],
    rip_off: usize,
    instr_len: usize,
) -> Vec<u64> {
    let mut targets = Vec::new();
    if text.len() < pat.len() {
        return targets;
    }
    let first = pat[0];
    for i in 0..=(text.len() - pat.len()) {
        if let Some(b0) = first {
            if text[i] != b0 {
                continue;
            }
        }
        let mut ok = true;
        for (j, want) in pat.iter().enumerate() {
            if let Some(b) = want {
                if text[i + j] != *b {
                    ok = false;
                    break;
                }
            }
        }
        if ok {
            let disp = i32::from_le_bytes(text[i + rip_off..i + rip_off + 4].try_into().unwrap()) as i64;
            let rva = (text_va as i64) + (i as i64) + (instr_len as i64) + disp;
            if rva > 0 && !targets.contains(&(rva as u64)) {
                targets.push(rva as u64);
                if targets.len() >= 5 {
                    break;
                }
            }
        }
    }
    targets
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_unity_list_plugin_json() {
        let raw = r#"{
          "id": "unity_test_list",
          "name": "Unity List Game",
          "type": "unity_memory",
          "version": "1.0.0",
          "author": "tester",
          "engine": "Unity IL2CPP",
          "process": "TestUnity.exe",
          "unity": {
            "assembly": "Assembly-CSharp",
            "root_class": "VRHandController",
            "root_static_field": "all",
            "root_is_list": true,
            "is_left_field": "isLeft",
            "weapon_chain": ["CurrentPickup", "Gun"],
            "ammo_field": "currentAmmo"
          },
          "profiles": {
            "pistol": { "label": "Pistol", "mode": "weapon", "start_position": 2, "end_position": 4, "strength": 3 }
          },
          "default_profile": { "label": "Other", "mode": "off" }
        }"#;
        let p = GamePlugin::from_json_str(raw).expect("parse unity_memory list plugin");
        match p {
            GamePlugin::UnityMemory(u) => {
                assert_eq!(u.id, "unity_test_list");
                assert!(u.unity.root_is_list);
                assert_eq!(u.unity.is_left_field.as_deref(), Some("isLeft"));
                assert_eq!(u.unity.weapon_chain, vec!["CurrentPickup", "Gun"]);
                assert_eq!(u.unity.ammo_field.as_deref(), Some("currentAmmo"));
                assert!(u.profiles.contains_key("pistol"));
            }
            _ => panic!("expected UnityMemory"),
        }
    }

    #[test]
    fn parse_unity_singleton_plugin_json() {
        let raw = r#"{
          "id": "unity_test_singleton",
          "name": "Unity Singleton Game",
          "type": "unity_memory",
          "engine": "Unity Mono",
          "process": "MonoGame.exe",
          "unity": {
            "assembly": "ThunderRoad",
            "root_class": "Player",
            "root_static_field": "local",
            "root_is_list": false,
            "left_chain": ["handLeft", "grabbedHandle", "item"],
            "right_chain": ["handRight", "grabbedHandle", "item"]
          },
          "profiles": {
            "bow": { "label": "Bow", "mode": "bow", "start_position": 1, "end_position": 7, "strength": 7, "snap_force": 7 }
          }
        }"#;
        let p = GamePlugin::from_json_str(raw).expect("parse unity_memory singleton plugin");
        match p {
            GamePlugin::UnityMemory(u) => {
                assert!(!u.unity.root_is_list);
                assert_eq!(u.unity.left_chain.len(), 3);
                assert_eq!(u.unity.right_chain.len(), 3);
                assert_eq!(u.default_profile.effect, TriggerEffect::Off);
            }
            _ => panic!("expected UnityMemory"),
        }
    }
}
