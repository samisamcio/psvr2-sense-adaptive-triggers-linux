//! Generic JSON-driven UE4 Memory Watcher plugin parser, evaluator, and PE AOB RVA scanner.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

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
    pub preset_engine: Option<String>,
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
        preset_engine: opt_str(u, "preset_engine"),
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HapticPulse {
    pub intensity: u8,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginHandEval {
    pub effect: TriggerEffect,
    pub label: String,
    pub object_class: String,
    pub recoil_ammo: Option<i32>,
    pub recoil_ptr: Option<u64>,
    pub haptic_pulse: Option<HapticPulse>,
}

/// Tracks per-hand state between polls so any UE4 or Unity plugin can trigger
/// crisp dynamic recoil / bow-release / spell-cast / melee-impact haptic pulses!
#[derive(Debug, Clone, Default)]
pub struct HandRecoilState {
    pub last_class: String,
    pub last_ammo: Option<i32>,
    pub last_ptr: Option<u64>,
    pub last_pull_ratio: f32,
    pub last_spell_charge: f32,
    pub last_spell_id: String,
    pub last_spell_active: bool,
    pub last_penetrating: bool,
    pub last_parry: bool,
    pub last_speed: f32,
    pub last_held_item: u64,
    pub last_pulse_ms: u64,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl HandRecoilState {
    /// Detects firearm shots (ammo drop or chambered cartridge cycle) and returns a scaled recoil pulse.
    pub fn check_firearm_recoil(&mut self, eval: &PluginHandEval) -> Option<HapticPulse> {
        // Explicit pulse already computed by specialized engine (e.g. Blade & Sorcery)
        if let Some(p) = eval.haptic_pulse {
            return Some(p);
        }

        let same_cls = !eval.object_class.is_empty() && eval.object_class == self.last_class;
        let mut fired = false;

        if same_cls {
            if let (Some(prev), Some(cur)) = (self.last_ammo, eval.recoil_ammo) {
                if prev > cur && (prev - cur) <= 5 {
                    fired = true;
                }
            }
            if let (Some(prev_p), Some(cur_p)) = (self.last_ptr, eval.recoil_ptr) {
                // Chambered cartridge pointer changed (e.g. BONEWORKS cycled next round or fired last round)
                if prev_p != 0 && cur_p != prev_p {
                    fired = true;
                }
            }
        }

        self.last_class = eval.object_class.clone();
        self.last_ammo = eval.recoil_ammo;
        self.last_ptr = eval.recoil_ptr;

        if !fired {
            return None;
        }
        let now = now_ms();
        if now.saturating_sub(self.last_pulse_ms) < 45 {
            return None;
        }
        self.last_pulse_ms = now;

        // Scale recoil kick to the weapon's configured trigger force/mode!
        let pulse = match &eval.effect {
            TriggerEffect::Weapon { strength, .. } => {
                if *strength >= 7 {
                    HapticPulse { intensity: 255, duration_ms: 105 } // Shotgun / Heavy Rifle
                } else if *strength >= 5 {
                    HapticPulse { intensity: 220, duration_ms: 80 }  // Heavy Pistol / Semi Rifle
                } else {
                    HapticPulse { intensity: 185, duration_ms: 55 }  // Pistol
                }
            }
            TriggerEffect::Vibration { amplitude, frequency, .. } => {
                if *frequency <= 28 {
                    HapticPulse { intensity: 215, duration_ms: 60 }  // Assault Rifle full-auto
                } else {
                    HapticPulse { intensity: 155 + (*amplitude * 8).min(60), duration_ms: 40 } // SMG
                }
            }
            TriggerEffect::Bow { .. } => HapticPulse { intensity: 225, duration_ms: 80 },
            TriggerEffect::Off => HapticPulse { intensity: 195, duration_ms: 65 }, // Last shot in mag!
            _ => HapticPulse { intensity: 180, duration_ms: 60 },
        };
        Some(pulse)
    }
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
            recoil_ammo: None,
            recoil_ptr: None,
            haptic_pulse: None,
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
            recoil_ammo: None,
            recoil_ptr: None,
            haptic_pulse: None,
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
                recoil_ammo: None,
                recoil_ptr: None,
                haptic_pulse: None,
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
            recoil_ammo: None,
            recoil_ptr: None,
            haptic_pulse: None,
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
                    recoil_ammo: Some(a),
                    recoil_ptr: None,
                    haptic_pulse: None,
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
        recoil_ammo: ammo,
        recoil_ptr: None,
        haptic_pulse: None,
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
    let mut sl = HandRecoilState::default();
    let mut sr = HandRecoilState::default();
    evaluate_unity_plugin_stateful(ur, plugin, &mut sl, &mut sr)
}

/// Stateful Unity evaluator supporting specialized multi-system games (e.g. Blade & Sorcery
/// Bow + Spells + Melee Weight + Impact/Release Recoil) AND generic Unity JSON plugins.
pub fn evaluate_unity_plugin_stateful(
    ur: &mut UnityReader,
    plugin: &UnityMemoryPlugin,
    state_l: &mut HandRecoilState,
    state_r: &mut HandRecoilState,
) -> (PluginHandEval, PluginHandEval) {
    match plugin.unity.preset_engine.as_deref() {
        Some(s) if s.eq_ignore_ascii_case("blade_and_sorcery") => {
            return evaluate_blade_and_sorcery(ur, plugin, state_l, state_r);
        }
        Some(s) if s.eq_ignore_ascii_case("superhot_vr") => {
            return evaluate_superhot_vr(ur, plugin);
        }
        _ => {}
    }

    let (left_gun, right_gun, root_found) = resolve_unity_hand_weapons(ur, plugin);
    if !root_found {
        let idle = PluginHandEval {
            effect: TriggerEffect::Off,
            label: "In menu / loading -> Off".to_string(),
            object_class: String::new(),
            recoil_ammo: None,
            recoil_ptr: None,
            haptic_pulse: None,
        };
        return (idle.clone(), idle);
    }
    (
        evaluate_unity_weapon_obj(ur, plugin, left_gun),
        evaluate_unity_weapon_obj(ur, plugin, right_gun),
    )
}

fn evaluate_superhot_vr(
    ur: &mut UnityReader,
    plugin: &UnityMemoryPlugin,
) -> (PluginHandEval, PluginHandEval) {
    let idle = PluginHandEval {
        effect: TriggerEffect::Off,
        label: "In menu / loading -> Off".to_string(),
        object_class: String::new(),
        recoil_ammo: None,
        recoil_ptr: None,
        haptic_pulse: None,
    };

    // 1. Check Mindwave (dual-hand power) via MindDeathWaveSystem.instance
    if let Ok(Some(mdw_ci)) = ur.find_class(&plugin.unity.assembly, "MindDeathWaveSystem") {
        if let Ok(Some(mdw)) = ur.read_static_ptr(&mdw_ci, "instance") {
            let single = ur.read_field_bool(mdw, "deathWaveActivated").ok().flatten().unwrap_or(false);
            let dual = ur.read_field_bool(mdw, "dualDeathWaveActivated").ok().flatten().unwrap_or(false);
            if single || dual {
                let (lbl, eff) = bs_profile_effect(
                    plugin,
                    "mindwave",
                    TriggerEffect::Machine {
                        start_position: 1,
                        end_position: 9,
                        amplitude_a: 4,
                        amplitude_b: 7,
                        frequency: 35,
                        period: 5,
                    },
                );
                let ev = PluginHandEval {
                    effect: eff.clone(),
                    label: format!("{lbl} -> {}", eff.mode_name()),
                    object_class: "MindDeathWave".to_string(),
                    recoil_ammo: None,
                    recoil_ptr: None,
                    haptic_pulse: None,
                };
                return (ev.clone(), ev);
            }
        }
    }

    // 2. Read VRHandController.all (List<VRHandController>)
    let Ok(Some(hc_ci)) = ur.find_class(&plugin.unity.assembly, &plugin.unity.root_class) else {
        return (idle.clone(), idle);
    };
    let Ok(Some(list_ptr)) = ur.read_static_ptr(&hc_ci, &plugin.unity.root_static_field) else {
        return (idle.clone(), idle);
    };
    let Ok(hands) = ur.read_collection_objects(list_ptr, 8) else {
        return (idle.clone(), idle);
    };
    if hands.is_empty() {
        return (idle.clone(), idle);
    }

    let mut left_hand = None;
    let mut right_hand = None;
    for (idx, h) in hands.iter().copied().enumerate() {
        match ur.read_field_i32(h, "HandId").ok().flatten() {
            Some(0) if left_hand.is_none() => left_hand = Some(h),
            Some(1) if right_hand.is_none() => right_hand = Some(h),
            _ => {
                if idx == 0 && left_hand.is_none() {
                    left_hand = Some(h);
                } else if idx == 1 && right_hand.is_none() {
                    right_hand = Some(h);
                }
            }
        }
    }

    (
        evaluate_superhot_hand(ur, plugin, left_hand),
        evaluate_superhot_hand(ur, plugin, right_hand),
    )
}

fn evaluate_superhot_hand(
    ur: &mut UnityReader,
    plugin: &UnityMemoryPlugin,
    hand_opt: Option<u64>,
) -> PluginHandEval {
    let empty = PluginHandEval {
        effect: TriggerEffect::Off,
        label: "Empty hand -> Off".to_string(),
        object_class: String::new(),
        recoil_ammo: None,
        recoil_ptr: None,
        haptic_pulse: None,
    };
    let Some(hand) = hand_opt else { return empty };
    let Some(pickup) = ur.read_field_ptr(hand, "CurrentPickup").ok().flatten() else {
        return empty;
    };

    // Locate held Gun via PickupProxy.Gun OR PickupProxy.GunPickupObject.{GunScript|Gun}
    let gun_opt = ur
        .read_field_ptr(pickup, "Gun")
        .ok()
        .flatten()
        .or_else(|| {
            let gpo = ur.read_field_ptr(pickup, "GunPickupObject").ok().flatten()?;
            ur.read_field_ptr(gpo, "GunScript")
                .ok()
                .flatten()
                .or_else(|| ur.read_field_ptr(gpo, "Gun").ok().flatten())
        });

    let Some(gun) = gun_opt else {
        let pcls = ur.object_class_name(pickup).unwrap_or_else(|_| "Item".into());
        return PluginHandEval {
            effect: TriggerEffect::Off,
            label: format!("Non-firearm [{pcls}] -> Off"),
            object_class: pcls,
            recoil_ammo: None,
            recoil_ptr: None,
            haptic_pulse: None,
        };
    };

    let gcls = ur.object_class_name(gun).unwrap_or_else(|_| "Gun".into());
    let gl = gcls.to_ascii_lowercase();
    let ammo = ur
        .read_field_i32(gun, "ammoCount")
        .ok()
        .flatten()
        .or_else(|| ur.read_field_i32(gun, "_AmmoCount_k__BackingField").ok().flatten());
    let infinite = ur
        .read_field_bool(gun, "InfiniteAmmo")
        .ok()
        .flatten()
        .unwrap_or(false);

    if !infinite {
        if let Some(a) = ammo {
            if a <= 0 {
                return PluginHandEval {
                    effect: TriggerEffect::Off,
                    label: format!("EMPTY [{gcls}] (0) -> Off"),
                    object_class: gcls,
                    recoil_ammo: Some(a),
                    recoil_ptr: None,
                    haptic_pulse: None,
                };
            }
        }
    }

    let (prof_key, fallback) = if gl.contains("uzi") || gl.contains("machine") {
        (
            "uzi",
            TriggerEffect::Vibration {
                position: 2,
                amplitude: 7,
                frequency: 32,
            },
        )
    } else if gl.contains("shotgun") {
        (
            "shotgun",
            TriggerEffect::Weapon {
                start_position: 3,
                end_position: 7,
                strength: 8,
            },
        )
    } else if gl.contains("crossbow") {
        (
            "crossbow",
            TriggerEffect::Bow {
                start_position: 1,
                end_position: 7,
                strength: 7,
                snap_force: 7,
            },
        )
    } else if gl.contains("bazooka") {
        (
            "bazooka",
            TriggerEffect::Weapon {
                start_position: 4,
                end_position: 8,
                strength: 8,
            },
        )
    } else {
        (
            "pistol",
            TriggerEffect::Weapon {
                start_position: 2,
                end_position: 5,
                strength: 6,
            },
        )
    };

    let (lbl, eff) = bs_profile_effect(plugin, prof_key, fallback);
    let ammo_str = ammo.map(|a| format!(" ({a})")).unwrap_or_default();
    PluginHandEval {
        effect: eff.clone(),
        label: format!("{lbl} [{gcls}]{ammo_str} -> {}", eff.mode_name()),
        object_class: gcls,
        recoil_ammo: ammo,
        recoil_ptr: None,
        haptic_pulse: None,
    }
}

fn evaluate_blade_and_sorcery(
    ur: &mut UnityReader,
    plugin: &UnityMemoryPlugin,
    state_l: &mut HandRecoilState,
    state_r: &mut HandRecoilState,
) -> (PluginHandEval, PluginHandEval) {
    let idle = PluginHandEval {
        effect: TriggerEffect::Off,
        label: "In menu / loading -> Off".to_string(),
        object_class: String::new(),
        recoil_ammo: None,
        recoil_ptr: None,
        haptic_pulse: None,
    };

    let Ok(Some(ci)) = ur.find_class(&plugin.unity.assembly, &plugin.unity.root_class) else {
        return (idle.clone(), idle);
    };
    let Ok(Some(player)) = ur.read_static_ptr(&ci, &plugin.unity.root_static_field) else {
        return (idle.clone(), idle);
    };

    let left_rh = ur
        .follow_chain(player, &["handLeft".into(), "ragdollHand".into()])
        .ok()
        .flatten();
    let right_rh = ur
        .follow_chain(player, &["handRight".into(), "ragdollHand".into()])
        .ok()
        .flatten();

    // Pre-check if either hand holds a Bow so both hands feel synchronized draw + release snap!
    let left_bow_pull = left_rh.and_then(|rh| read_bs_bow_pull(ur, rh));
    let right_bow_pull = right_rh.and_then(|rh| read_bs_bow_pull(ur, rh));

    let l_eval = evaluate_bs_hand(ur, plugin, left_rh, right_bow_pull, state_l);
    let r_eval = evaluate_bs_hand(ur, plugin, right_rh, left_bow_pull, state_r);
    (l_eval, r_eval)
}

fn read_bs_bow_pull(ur: &mut UnityReader, rh: u64) -> Option<f32> {
    let item = ur
        .follow_chain(rh, &["grabbedHandle".into(), "item".into()])
        .ok()
        .flatten()?;
    let bow_str = ur.read_field_ptr(item, "bowString").ok().flatten()?;
    let pull = ur
        .read_field_f32(bow_str, "previousPullRatio")
        .ok()
        .flatten()
        .unwrap_or(0.0);
    Some(pull.clamp(0.0, 1.0))
}

fn bs_profile_effect(plugin: &UnityMemoryPlugin, key: &str, fallback: TriggerEffect) -> (String, TriggerEffect) {
    if let Some(entry) = plugin.profiles.get(key) {
        (entry.label.clone(), entry.effect.clone())
    } else {
        (key.to_string(), fallback)
    }
}

fn evaluate_bs_hand(
    ur: &mut UnityReader,
    plugin: &UnityMemoryPlugin,
    rh_opt: Option<u64>,
    other_hand_bow_pull: Option<f32>,
    st: &mut HandRecoilState,
) -> PluginHandEval {
    let Some(rh) = rh_opt else {
        return PluginHandEval {
            effect: TriggerEffect::Off,
            label: "Empty hand -> Off".to_string(),
            object_class: String::new(),
            recoil_ammo: None,
            recoil_ptr: None,
            haptic_pulse: None,
        };
    };

    let now = now_ms();
    let handle = ur.read_field_ptr(rh, "grabbedHandle").ok().flatten();
    let item = handle.and_then(|h| ur.read_field_ptr(h, "item").ok().flatten());
    let handle_cls = handle
        .and_then(|h| ur.object_class_name(h).ok())
        .unwrap_or_default();

    // 1) BOW & ARROW (holding Bow OR grabbing its BowString/Arrow while other hand holds Bow!)
    let own_bow_str = item.and_then(|it| ur.read_field_ptr(it, "bowString").ok().flatten());
    let is_drawing_string = other_hand_bow_pull.is_some()
        && (handle_cls.to_ascii_lowercase().contains("bow")
            || handle_cls.to_ascii_lowercase().contains("string")
            || other_hand_bow_pull.unwrap_or(0.0) > 0.05);

    if own_bow_str.is_some() || is_drawing_string {
        let pull = own_bow_str
            .and_then(|bs| ur.read_field_f32(bs, "previousPullRatio").ok().flatten())
            .or(other_hand_bow_pull)
            .unwrap_or(0.0)
            .clamp(0.0, 1.0);

        let mut pulse = None;
        // Single crisp grab-click the instant the bow enters the hand
        if let Some(it) = item {
            if st.last_held_item != it && now.saturating_sub(st.last_pulse_ms) >= 100 {
                pulse = Some(HapticPulse { intensity: 170, duration_ms: 40 });
                st.last_pulse_ms = now;
            }
            st.last_held_item = it;
        }
        // Crisp bowstring snap recoil when arrow is released!
        if st.last_pull_ratio >= 0.25 && pull < 0.12 && now.saturating_sub(st.last_pulse_ms) >= 120 {
            pulse = Some(HapticPulse {
                intensity: (185.0 + st.last_pull_ratio * 70.0).clamp(185.0, 255.0) as u8,
                duration_ms: 80,
            });
            st.last_pulse_ms = now;
        }
        st.last_pull_ratio = pull;

        let (lbl, base_eff) = bs_profile_effect(
            plugin,
            "bow",
            TriggerEffect::Bow {
                start_position: 1,
                end_position: 7,
                strength: 7,
                snap_force: 7,
            },
        );
        // Dynamically scale bow draw strength with live string pull ratio!
        let dyn_eff = match base_eff {
            TriggerEffect::Bow {
                start_position,
                end_position,
                strength,
                snap_force,
            } => {
                let min_s = 2u8;
                let max_s = strength.max(3);
                let cur_s = min_s + (((max_s - min_s) as f32) * pull).round() as u8;
                TriggerEffect::Bow {
                    start_position,
                    end_position,
                    strength: cur_s.clamp(1, 8),
                    snap_force: snap_force.clamp(1, 8),
                }
            }
            other => other,
        };
        return PluginHandEval {
            effect: dyn_eff.clone(),
            label: format!("{lbl} ({:.0}% draw) -> {}", pull * 100.0, dyn_eff.mode_name()),
            object_class: "Bow".to_string(),
            recoil_ammo: None,
            recoil_ptr: None,
            haptic_pulse: pulse,
        };
    } else {
        // Also catch arrow release when the drawing hand lets go of the bowstring handle!
        if st.last_pull_ratio >= 0.25 && now.saturating_sub(st.last_pulse_ms) >= 120 {
            let release_pulse = HapticPulse {
                intensity: (185.0 + st.last_pull_ratio * 70.0).clamp(185.0, 255.0) as u8,
                duration_ms: 80,
            };
            st.last_pulse_ms = now;
            st.last_pull_ratio = 0.0;
            return PluginHandEval {
                effect: TriggerEffect::Off,
                label: "Bow Released (Snap!) -> Off".to_string(),
                object_class: String::new(),
                recoil_ammo: None,
                recoil_ptr: None,
                haptic_pulse: Some(release_pulse),
            };
        }
        st.last_pull_ratio = 0.0;
    }

    // 2) MAGIC / SPELLS (RagdollHand.caster -> SpellCaster)
    // Require a real equipped `spellInstance` AND active firing/charging (never use `caster.intensity`
    // which defaults to 1.0 even when idle with no spell!).
    if item.is_none() {
        if let Some(caster) = ur.read_field_ptr(rh, "caster").ok().flatten() {
            if let Some(spell_inst) = ur.read_field_ptr(caster, "spellInstance").ok().flatten() {
                let is_firing = ur.read_field_bool(caster, "isFiring").ok().flatten().unwrap_or(false);
                let is_spraying = ur.read_field_bool(caster, "isSpraying").ok().flatten().unwrap_or(false);
                let is_merging = ur.read_field_bool(caster, "isMerging").ok().flatten().unwrap_or(false);
                let spell_id = ur
                    .read_field_string(spell_inst, "id")
                    .ok()
                    .flatten()
                    .unwrap_or_default();
                let cur_charge = ur
                    .read_field_f32(spell_inst, "currentCharge")
                    .ok()
                    .flatten()
                    .unwrap_or(0.0)
                    .clamp(0.0, 1.0);
                let active = !spell_id.is_empty()
                    && (is_firing || is_spraying || is_merging || cur_charge > 0.05);

                if active {
                    let charge = cur_charge.max(if is_spraying || is_merging { 0.85 } else { 0.35 });
                    let sid_l = spell_id.to_ascii_lowercase();
                    let (prof_key, default_eff) = if is_merging {
                        (
                            "spell_merge",
                            TriggerEffect::Machine {
                                start_position: 1,
                                end_position: 9,
                                amplitude_a: 6,
                                amplitude_b: 7,
                                frequency: 42,
                                period: 4,
                            },
                        )
                    } else if sid_l.contains("light") || sid_l.contains("electr") {
                        (
                            "spell_lightning",
                            TriggerEffect::Vibration {
                                position: 1,
                                amplitude: 7,
                                frequency: 38,
                            },
                        )
                    } else if sid_l.contains("grav") {
                        (
                            "spell_gravity",
                            TriggerEffect::Machine {
                                start_position: 1,
                                end_position: 9,
                                amplitude_a: 4,
                                amplitude_b: 7,
                                frequency: 28,
                                period: 5,
                            },
                        )
                    } else {
                        (
                            "spell_fire",
                            TriggerEffect::SlopeFeedback {
                                start_position: 1,
                                end_position: 8,
                                start_strength: 2,
                                end_strength: 7,
                            },
                        )
                    };

                    let (lbl, base_eff) = bs_profile_effect(plugin, prof_key, default_eff);
                    let dyn_eff = match base_eff {
                        TriggerEffect::Vibration { position, amplitude, frequency } => TriggerEffect::Vibration {
                            position,
                            amplitude: (2 + (((amplitude.saturating_sub(2)) as f32) * charge).round() as u8).clamp(1, 8),
                            frequency,
                        },
                        TriggerEffect::SlopeFeedback { start_position, end_position, start_strength, end_strength } => {
                            let end_s = (start_strength + (((end_strength.saturating_sub(start_strength)) as f32) * charge).round() as u8).clamp(1, 8);
                            TriggerEffect::SlopeFeedback {
                                start_position,
                                end_position,
                                start_strength,
                                end_strength: end_s,
                            }
                        }
                        other => other,
                    };

                    // Single clean onset click when starting to charge a spell (no continuous galloping!)
                    let mut pulse = None;
                    if !st.last_spell_active && now.saturating_sub(st.last_pulse_ms) >= 120 {
                        pulse = Some(HapticPulse { intensity: 145, duration_ms: 35 });
                        st.last_pulse_ms = now;
                    }

                    st.last_spell_active = true;
                    st.last_spell_charge = st.last_spell_charge.max(charge);
                    st.last_spell_id = spell_id.clone();
                    st.last_held_item = 0;

                    return PluginHandEval {
                        effect: dyn_eff.clone(),
                        label: format!(
                            "{lbl} [{spell_id} {:.0}%] -> {}",
                            charge * 100.0,
                            dyn_eff.mode_name()
                        ),
                        object_class: spell_id,
                        recoil_ammo: None,
                        recoil_ptr: None,
                        haptic_pulse: pulse,
                    };
                } else if st.last_spell_active {
                    // Spell just cast / thrown -> single strong cast recoil kick!
                    let was_charge = st.last_spell_charge;
                    let prev_id = st.last_spell_id.clone();
                    st.last_spell_active = false;
                    st.last_spell_charge = 0.0;
                    if was_charge >= 0.30 && now.saturating_sub(st.last_pulse_ms) >= 100 {
                        let is_grav = prev_id.to_ascii_lowercase().contains("grav");
                        let pulse = HapticPulse {
                            intensity: if is_grav { 255 } else { (175.0 + was_charge * 80.0).clamp(175.0, 255.0) as u8 },
                            duration_ms: if is_grav { 115 } else { 85 },
                        };
                        st.last_pulse_ms = now;
                        return PluginHandEval {
                            effect: TriggerEffect::Off,
                            label: format!("Cast {prev_id} (Recoil!) -> Off"),
                            object_class: prev_id,
                            recoil_ammo: None,
                            recoil_ptr: None,
                            haptic_pulse: Some(pulse),
                        };
                    }
                }
            } else {
                st.last_spell_active = false;
                st.last_spell_charge = 0.0;
            }
        }
    } else {
        st.last_spell_active = false;
        st.last_spell_charge = 0.0;
    }

    // 3) MELEE WEAPONS, SHIELDS & ITEMS (RagdollHand.grabbedHandle.item -> Item)
    // No constant adaptive trigger while holding melee items (you hold them with Grip);
    // instead fire ONE crisp tactile grab-click the instant an item enters your hand,
    // plus dynamic impact recoil kicks on stab, heavy slash impact, and parry!
    if let Some(it) = item {
        let data = ur.read_field_ptr(it, "data").ok().flatten();
        let item_type = data
            .and_then(|d| ur.read_field_i32(d, "type").ok().flatten())
            .unwrap_or(0);
        let item_id = data
            .and_then(|d| ur.read_field_string(d, "id").ok().flatten())
            .unwrap_or_else(|| "Item".to_string());
        let mass = ur
            .read_field_f32(it, "totalCombinedMass")
            .ok()
            .flatten()
            .filter(|m| *m > 0.05)
            .or_else(|| ur.read_field_f32(it, "orgMass").ok().flatten())
            .unwrap_or(1.0);
        let is_pen = ur.read_field_bool(it, "isPenetrating").ok().flatten().unwrap_or(false);
        let parry = ur.read_field_bool(it, "parryActive").ok().flatten().unwrap_or(false);
        let speed = ur
            .read_field_vec3_mag(it, "lastLinearVelocity")
            .ok()
            .flatten()
            .unwrap_or(0.0);

        let mut pulse = None;

        // Instant one-shot tactile grab click the exact moment the item enters your hand!
        if st.last_held_item != it && now.saturating_sub(st.last_pulse_ms) >= 80 {
            let (grab_i, grab_ms) = if mass >= 2.4 || item_type == 6 {
                (220u8, 55u64) // Heavy 2H weapon / Shield
            } else if mass >= 0.9 {
                (180u8, 42u64) // 1H Sword / Axe / Mace
            } else {
                (145u8, 30u64) // Light dagger / prop
            };
            pulse = Some(HapticPulse {
                intensity: grab_i,
                duration_ms: grab_ms,
            });
            st.last_pulse_ms = now;
        }
        // ItemData.Type: 1 = Weapon, 6 = Shield — dynamic melee combat impact kicks
        else if item_type == 1 || item_type == 6 {
            if !st.last_penetrating && is_pen && now.saturating_sub(st.last_pulse_ms) >= 130 {
                pulse = Some(HapticPulse {
                    intensity: 245,
                    duration_ms: 95,
                });
                st.last_pulse_ms = now;
            } else if st.last_speed >= 4.2
                && speed < st.last_speed * 0.48
                && now.saturating_sub(st.last_pulse_ms) >= 150
            {
                let impact = (st.last_speed - speed).clamp(1.0, 12.0);
                let inten = (155.0 + mass * 22.0 + impact * 8.0).clamp(170.0, 255.0) as u8;
                let dur = (55.0 + mass * 14.0).clamp(60.0, 115.0) as u64;
                pulse = Some(HapticPulse {
                    intensity: inten,
                    duration_ms: dur,
                });
                st.last_pulse_ms = now;
            } else if !st.last_parry && parry && now.saturating_sub(st.last_pulse_ms) >= 140 {
                pulse = Some(HapticPulse {
                    intensity: 215,
                    duration_ms: 75,
                });
                st.last_pulse_ms = now;
            }
        }

        st.last_held_item = it;
        st.last_penetrating = is_pen;
        st.last_parry = parry;
        st.last_speed = speed;

        return PluginHandEval {
            effect: TriggerEffect::Off,
            label: format!("Holding [{item_id}, {mass:.1}kg] (Grab/Impact Haptics) -> Off"),
            object_class: item_id,
            recoil_ammo: None,
            recoil_ptr: None,
            haptic_pulse: pulse,
        };
    }

    st.last_held_item = 0;
    st.last_penetrating = false;
    st.last_parry = false;
    st.last_speed = 0.0;
    PluginHandEval {
        effect: TriggerEffect::Off,
        label: "Empty hand -> Off".to_string(),
        object_class: String::new(),
        recoil_ammo: None,
        recoil_ptr: None,
        haptic_pulse: None,
    }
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
            recoil_ammo: None,
            recoil_ptr: None,
            haptic_pulse: None,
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
                recoil_ammo: None,
                recoil_ptr: None,
                haptic_pulse: None,
            };
        }
    }

    let chamber_ptr = plugin
        .unity
        .chambered_ptr_field
        .as_deref()
        .map(|f| ur.read_field_ptr(gun, f).ok().flatten().unwrap_or(0));

    if let Some(0) = chamber_ptr {
        return PluginHandEval {
            effect: TriggerEffect::Off,
            label: format!("EMPTY / Unchambered [{obj_cls}] -> Off"),
            object_class: obj_cls,
            recoil_ammo: None,
            recoil_ptr: Some(0),
            haptic_pulse: None,
        };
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
            recoil_ammo: None,
            recoil_ptr: None,
            haptic_pulse: None,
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
                    recoil_ammo: Some(a),
                    recoil_ptr: chamber_ptr,
                    haptic_pulse: None,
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
        recoil_ammo: ammo,
        recoil_ptr: chamber_ptr,
        haptic_pulse: None,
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
