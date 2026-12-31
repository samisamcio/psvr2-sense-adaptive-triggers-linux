//! `psvr2-memwatch` — Read-only Linux `process_vm_readv` external UE4 inspector & adaptive trigger watcher.
//!
//! Usage:
//!   psvr2-memwatch inspect-stride      # Dump live STRIDE PlayerPawn / Weapon / Hand / Ammo offsets
//!   psvr2-memwatch watch-stride        # Stream real-time STRIDE adaptive triggers to 127.0.0.1:8766

use std::env;
use std::net::UdpSocket;
use std::path::Path;
use std::thread;
use std::time::Duration;

use psvr2_memwatch::plugin::{
    GamePlugin, evaluate_ue4_plugin_pawn, evaluate_unity_plugin, scan_ue4_exe_rvas,
};
use psvr2_memwatch::proc_mem::ProcMem;
use psvr2_memwatch::stride::{STRIDE_EXE, STRIDE_UE4_GLOBALS, evaluate_stride_pawn};
use psvr2_memwatch::ue4::{Ue4Globals, Ue4Reader};
use psvr2_memwatch::unity::UnityReader;
use psvr2_memwatch::unity_wizard::take_unity_snapshot;

fn main() {
    let args: Vec<String> = env::args().collect();
    let cmd = args.get(1).map(String::as_str).unwrap_or("inspect-stride");

    match cmd {
        "inspect-stride" | "inspect" => run_inspect_ue4(STRIDE_EXE, STRIDE_UE4_GLOBALS),
        "inspect-ue4" => {
            if args.len() < 6 {
                eprintln!("Usage: psvr2-memwatch inspect-ue4 <Process.exe> <FNamePool_RVA> <GUObjectArray_RVA> <GWorld_RVA>");
                std::process::exit(2);
            }
            let parse_hex = |s: &str| -> u64 {
                let t = s.trim();
                if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
                    u64::from_str_radix(h, 16).unwrap_or(0)
                } else {
                    t.parse().unwrap_or(0)
                }
            };
            let g = Ue4Globals {
                fname_pool_rva: parse_hex(&args[3]),
                guobject_array_rva: parse_hex(&args[4]),
                gworld_rva: parse_hex(&args[5]),
            };
            run_inspect_ue4(&args[2], g);
        }
        "inspect-unity" => {
            if args.len() < 3 {
                eprintln!("Usage: psvr2-memwatch inspect-unity <Process.exe> [--statics] [--guns] [--class <Name>]");
                std::process::exit(2);
            }
            let dump_statics = args.iter().any(|a| a == "--statics");
            let dump_guns = args.iter().any(|a| a == "--guns");
            let class_filter = args
                .windows(2)
                .find(|w| w[0] == "--class")
                .map(|w| w[1].clone());
            run_inspect_unity(&args[2], dump_statics, dump_guns, class_filter.as_deref());
        }
        "scan-exe" => {
            if args.len() < 3 {
                eprintln!("Usage: psvr2-memwatch scan-exe <path/to/Game-Win64-Shipping.exe>");
                std::process::exit(2);
            }
            run_scan_exe(&args[2]);
        }
        "watch-plugin" => {
            if args.len() < 3 {
                eprintln!("Usage: psvr2-memwatch watch-plugin <path/to/plugin.json> [udp_target]");
                std::process::exit(2);
            }
            let udp = args.get(3).map(String::as_str).unwrap_or("127.0.0.1:8766");
            run_watch_plugin(&args[2], udp);
        }
        "watch-stride" | "watch" => {
            let udp = args
                .get(2)
                .map(String::as_str)
                .unwrap_or("127.0.0.1:8766");
            run_watch_stride(udp);
        }
        "-h" | "--help" => {
            println!("psvr2-memwatch — External read-only UE4 plugin builder & PSVR2 trigger watcher");
            println!();
            println!("Commands:");
            println!("  scan-exe <Game-Win64-Shipping.exe>   Find UE4 FNamePool / GUObjectArray / GWorld RVAs");
            println!("  inspect-ue4 <exe> <fn> <obj> <wld>   Dump live UE4 PlayerPawn weapon/hand/ammo properties");
            println!("  inspect-unity <Process.exe>          Dump live Unity (IL2CPP/Mono) singleton/list weapon props");
            println!("  inspect-stride                       Inspect live STRIDE VR weapon/hand objects in RAM");
            println!("  watch-plugin <plugin.json> [udp]     Run any ue4_memory or unity_memory JSON plugin");
            println!("  watch-stride [udp_target]            Watch STRIDE VR (default 127.0.0.1:8766)");
        }
        other => {
            eprintln!("Unknown command: {other}");
            std::process::exit(2);
        }
    }
}

fn run_scan_exe(path: &str) {
    match scan_ue4_exe_rvas(Path::new(path)) {
        Ok(res) => {
            println!("UE4 Global RVA Scan for {path}:");
            println!(
                "  fname_pool_rva     : {}",
                res.fname_pool
                    .iter()
                    .map(|v| format!("0x{v:08x}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            println!(
                "  guobject_array_rva : {}",
                res.guobject_array
                    .iter()
                    .map(|v| format!("0x{v:08x}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            println!(
                "  gworld_rva         : {}",
                res.gworld
                    .iter()
                    .map(|v| format!("0x{v:08x}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        Err(e) => {
            eprintln!("Scan error: {e}");
            std::process::exit(1);
        }
    }
}

fn run_inspect_unity(exe_name: &str, dump_statics: bool, dump_guns: bool, class_filter: Option<&str>) {
    eprintln!("[memwatch] Attaching read-only to Unity process {exe_name}...");
    if dump_guns {
        let mut ur = match UnityReader::attach(exe_name) {
            Ok(u) => u,
            Err(e) => {
                eprintln!("[memwatch] Unity attach failed: {e}");
                std::process::exit(1);
            }
        };
        if let Ok(Some(rm_ci)) = ur.find_class("Assembly-CSharp.dll", "RigManager") {
            if let Ok(Some(cache)) = ur.read_static_ptr(&rm_ci, "_cache") {
                if let Ok(rms) = ur.read_collection_objects(cache, 4) {
                    for rm in rms {
                        let l_hand = ur.follow_chain(rm, &["physicsRig".into(), "leftHand".into()]).ok().flatten();
                        let r_hand = ur.follow_chain(rm, &["physicsRig".into(), "rightHand".into()]).ok().flatten();
                        for (tag, h_opt) in [("LEFT", l_hand), ("RIGHT", r_hand)] {
                            if let Some(h) = h_opt {
                                let att = ur.read_field_ptr(h, "<attachedInteractable>k__BackingField").ok().flatten();
                                let cur = ur.read_field_ptr(h, "m_CurrentAttachedObject").ok().flatten();
                                let att_cls = att.and_then(|p| ur.object_class_name(p).ok()).unwrap_or_default();
                                println!("  {tag} Hand=0x{h:x} attachedInteractable={:?} ({att_cls}) m_CurrentAttachedObject={:?}", att.map(|p| format!("0x{p:x}")), cur.map(|p| format!("0x{p:x}")));
                            }
                        }
                    }
                }
            }
        }
        if let Ok(Some(g_ci)) = ur.find_class("Assembly-CSharp.dll", "Gun") {
            if let Ok(Some(cache)) = ur.read_static_ptr(&g_ci, "_cache") {
                if let Ok(guns) = ur.read_collection_objects(cache, 64) {
                    println!("Active Guns in Gun._cache ({}):", guns.len());
                    for (i, g) in guns.into_iter().enumerate() {
                        let tg = ur.read_field_ptr(g, "triggerGrip").ok().flatten();
                        let tg_cls = tg.and_then(|p| ur.object_class_name(p).ok()).unwrap_or_default();
                        let auto = ur.read_field_bool(g, "isAutomatic").ok().flatten();
                        let manual = ur.read_field_bool(g, "isManual").ok().flatten();
                        let rpm = ur.find_field(ur.object_class(g).unwrap_or(0), "roundsPerMinute", false).ok().flatten()
                            .and_then(|f| ur.mem.read_f32(g + f.offset as u64).ok());
                        let kick = ur.find_field(ur.object_class(g).unwrap_or(0), "kickForce", false).ok().flatten()
                            .and_then(|f| ur.mem.read_f32(g + f.offset as u64).ok());
                        let ch = ur.read_field_ptr(g, "chamberedCartridge").ok().flatten();
                        let mag = ur.read_field_ptr(g, "magazineSocket").ok().flatten();
                        let host = ur.read_field_ptr(g, "host").ok().flatten();
                        let h_att = tg.and_then(|p| ur.read_field_ptr(p, "host").ok().flatten());
                        println!("  Gun[{i}]=0x{g:x} triggerGrip={:?} ({tg_cls}) auto={auto:?} manual={manual:?} rpm={rpm:?} kick={kick:?} chambered={} magSock={} host={:?} tg.host={:?}",
                            tg.map(|p| format!("0x{p:x}")), ch.is_some(), mag.is_some(), host.map(|p| format!("0x{p:x}")), h_att.map(|p| format!("0x{p:x}")));
                    }
                }
            }
        }
        return;
    }
    if let Some(cf) = class_filter {
        let mut ur = match UnityReader::attach(exe_name) {
            Ok(u) => u,
            Err(e) => {
                eprintln!("[memwatch] Unity attach failed: {e}");
                std::process::exit(1);
            }
        };
        let cf_l = cf.to_ascii_lowercase();
        if let Ok(classes) = ur.list_classes_in_assembly("") {
            for ci in classes {
                if ci.name.to_ascii_lowercase().contains(&cf_l) {
                    println!("=== [{}] {} (ptr=0x{:x}, static=0x{:x}) ===", ci.assembly, ci.name, ci.ptr, ci.static_fields_ptr);
                    if let Ok(fields) = ur.class_fields(ci.ptr) {
                        for f in fields {
                            println!("  {}+0x{:03x} (tc=0x{:02x}) {}  [{}]", if f.is_static { "STATIC " } else { "" }, f.offset, f.type_code, f.name, f.owner_class);
                        }
                    }
                }
            }
        }
        return;
    }
    if dump_statics {
        let mut ur = match UnityReader::attach(exe_name) {
            Ok(u) => u,
            Err(e) => {
                eprintln!("[memwatch] Unity attach failed: {e}");
                std::process::exit(1);
            }
        };
        println!("Attached Unity {:?} pid={}", ur.backend, ur.mem.pid);
        if let Ok(asms) = ur.list_assemblies() {
            println!("Assemblies ({}): {}", asms.len(), asms.iter().map(|(n,_)| n.as_str()).collect::<Vec<_>>().join(", "));
        }
        if let Ok(classes) = ur.list_classes_in_assembly("") {
            println!("Total game classes: {}", classes.len());
            let mut hits = 0usize;
            for ci in classes {
                if ci.static_fields_ptr < 0x10000 { continue; }
                let Ok(fields) = ur.class_fields(ci.ptr) else { continue };
                for f in fields {
                    if !f.is_static || f.is_literal { continue; }
                    if !matches!(f.type_code, 0x12 | 0x15 | 0x1c) { continue; }
                    let Ok(ptr) = ur.mem.read_u64(ci.static_fields_ptr + (f.offset as u64)) else { continue };
                    if ptr < 0x10000 { continue; }
                    let ocls = ur.object_class_name(ptr).unwrap_or_default();
                    if ocls.is_empty() || ocls == "String" || ocls.starts_with("Action") || ocls.starts_with("Func") || ocls.starts_with("UnityEvent") {
                        continue;
                    }
                    let cl = ci.name.to_ascii_lowercase();
                    let fl = f.name.to_ascii_lowercase();
                    let ol = ocls.to_ascii_lowercase();
                    let interesting = ["hand","player","rig","gun","weapon","grab","grip","invent","ctrl","control","phys","interact","avatar","manager","slz","body","marrow","cache"]
                        .iter()
                        .any(|k| cl.contains(k) || fl.contains(k) || ol.contains(k));
                    if interesting {
                        println!("  [{}] {}.{} -> {} (0x{:x})", ci.assembly, ci.name, f.name, ocls, ptr);
                        hits += 1;
                    }
                }
            }
            println!("Total interesting live static refs: {hits}");
        }
        return;
    }
    match take_unity_snapshot(exe_name, "inspect") {
        Ok(snap) => {
            println!(
                "Unity Snapshot OK! backend={:?} roots={} entries={}",
                snap.backend,
                snap.root_count,
                snap.entries.len()
            );
            let mut by_root: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
            for e in snap.entries.values() {
                *by_root.entry(format!("{}.{}", e.root_class, e.root_static_field)).or_default() += 1;
            }
            for (rk, cnt) in &by_root {
                println!("  [root] {rk} ({cnt} fields)");
            }
            for (k, e) in snap.entries.iter().filter(|(k, _)| k.starts_with("RigManager") || k.starts_with("Hand.")).take(80) {
                println!("  {k} = {}", e.val.describe());
            }
        }
        Err(e) => {
            eprintln!("[memwatch] Unity inspect failed: {e}");
            std::process::exit(1);
        }
    }
}

fn run_watch_plugin(json_path: &str, udp_target: &str) {
    let loaded = match GamePlugin::from_file(Path::new(json_path)) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("Failed loading plugin: {e}");
            std::process::exit(1);
        }
    };
    let sock = UdpSocket::bind("127.0.0.1:0").expect("bind udp");
    let mut last_l = String::new();
    let mut last_r = String::new();

    match loaded {
        GamePlugin::UnityMemory(plugin) => {
            eprintln!(
                "[memwatch] Loaded Unity plugin '{}' ({}) -> waiting for {}...",
                plugin.name, plugin.id, plugin.process
            );
            loop {
                let Ok(mut ur) = UnityReader::attach(&plugin.process) else {
                    thread::sleep(Duration::from_secs(2));
                    continue;
                };
                eprintln!(
                    "[memwatch] Attached to {} ({:?}) pid={}",
                    plugin.name, ur.backend, ur.mem.pid
                );
                while ur.mem.is_alive() {
                    let (l, r) = evaluate_unity_plugin(&mut ur, &plugin);
                    let jl = effect_to_udp_json("left", &l.effect);
                    let jr = effect_to_udp_json("right", &r.effect);
                    if jl != last_l {
                        eprintln!("[{}] LEFT : {}", plugin.name, l.label);
                        let _ = sock.send_to(jl.as_bytes(), udp_target);
                        last_l = jl;
                    }
                    if jr != last_r {
                        eprintln!("[{}] RIGHT: {}", plugin.name, r.label);
                        let _ = sock.send_to(jr.as_bytes(), udp_target);
                        last_r = jr;
                    }
                    thread::sleep(Duration::from_millis(25));
                }
                let _ = sock.send_to(br#"{"action":"reset"}"#, udp_target);
                last_l.clear();
                last_r.clear();
                thread::sleep(Duration::from_secs(2));
            }
        }
        GamePlugin::Ue4Memory(plugin) => {
            eprintln!(
                "[memwatch] Loaded UE4 plugin '{}' ({}) -> waiting for {}...",
                plugin.name, plugin.id, plugin.process
            );
            loop {
                let Ok(mem) = ProcMem::attach_by_name(&plugin.process) else {
                    thread::sleep(Duration::from_secs(2));
                    continue;
                };
                let Ok(mut ue) = Ue4Reader::new(mem, plugin.globals) else {
                    thread::sleep(Duration::from_secs(2));
                    continue;
                };
                eprintln!("[memwatch] Attached to {} pid={}", plugin.name, ue.mem.pid);
                while ue.mem.is_alive() {
                    let Ok((_, _, pawn)) = ue.get_local_pawn() else {
                        thread::sleep(Duration::from_millis(250));
                        continue;
                    };
                    if pawn < 0x10000 {
                        let off_l = r#"{"hand":"left","mode":"off"}"#;
                        let off_r = r#"{"hand":"right","mode":"off"}"#;
                        if last_l != off_l {
                            let _ = sock.send_to(off_l.as_bytes(), udp_target);
                            last_l = off_l.to_string();
                        }
                        if last_r != off_r {
                            let _ = sock.send_to(off_r.as_bytes(), udp_target);
                            last_r = off_r.to_string();
                        }
                        thread::sleep(Duration::from_millis(100));
                        continue;
                    }
                    let (l, r) = evaluate_ue4_plugin_pawn(&mut ue, &plugin, pawn);
                    let jl = effect_to_udp_json("left", &l.effect);
                    let jr = effect_to_udp_json("right", &r.effect);
                    if jl != last_l {
                        eprintln!("[{}] LEFT : {}", plugin.name, l.label);
                        let _ = sock.send_to(jl.as_bytes(), udp_target);
                        last_l = jl;
                    }
                    if jr != last_r {
                        eprintln!("[{}] RIGHT: {}", plugin.name, r.label);
                        let _ = sock.send_to(jr.as_bytes(), udp_target);
                        last_r = jr;
                    }
                    thread::sleep(Duration::from_millis(25));
                }
                let _ = sock.send_to(br#"{"action":"reset"}"#, udp_target);
                last_l.clear();
                last_r.clear();
                thread::sleep(Duration::from_secs(2));
            }
        }
        GamePlugin::NativeMod(_) => {
            eprintln!("Plugin {json_path} is type 'native_mod' — install it via the AppImage Games tab.");
            std::process::exit(1);
        }
    }
}

fn effect_to_udp_json(hand: &str, eff: &psvr2_core::TriggerEffect) -> String {
    match eff {
        psvr2_core::TriggerEffect::Off => format!(r#"{{"hand":"{hand}","mode":"off"}}"#),
        psvr2_core::TriggerEffect::Feedback { position, strength } => format!(
            r#"{{"hand":"{hand}","mode":"feedback","position":{position},"strength":{strength}}}"#
        ),
        psvr2_core::TriggerEffect::Weapon {
            start_position,
            end_position,
            strength,
        } => format!(
            r#"{{"hand":"{hand}","mode":"weapon","start_position":{start_position},"end_position":{end_position},"strength":{strength}}}"#
        ),
        psvr2_core::TriggerEffect::Vibration {
            position,
            amplitude,
            frequency,
        } => format!(
            r#"{{"hand":"{hand}","mode":"vibration","position":{position},"amplitude":{amplitude},"frequency":{frequency}}}"#
        ),
        psvr2_core::TriggerEffect::Bow {
            start_position,
            end_position,
            strength,
            snap_force,
        } => format!(
            r#"{{"hand":"{hand}","mode":"bow","start_position":{start_position},"end_position":{end_position},"strength":{strength},"snap_force":{snap_force}}}"#
        ),
        _ => format!(r#"{{"hand":"{hand}","mode":"off"}}"#),
    }
}

fn run_inspect_ue4(exe_name: &str, globals: Ue4Globals) {
    eprintln!("[memwatch] Attaching read-only to {exe_name}...");
    let mem = match ProcMem::attach_by_name(exe_name) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("[memwatch] ERROR: {e}");
            std::process::exit(1);
        }
    };
    println!(
        "Attached: pid={} module_base=0x{:x} size={:.1} MB",
        mem.pid,
        mem.module_base,
        mem.module_size as f64 / 1048576.0
    );

    let mut ue = match Ue4Reader::new(mem, globals) {
        Ok(u) => u,
        Err(e) => {
            eprintln!("[memwatch] UE4 init failed: {e}");
            std::process::exit(1);
        }
    };
    println!("FNamePool verified (FName(0) == 'None')!");

    if let Ok(total_objs) = ue.guobject_count() {
        println!("GUObjectArray.NumElements = {total_objs}");
    }

    let (world, pc, pawn) = match ue.get_local_pawn() {
        Ok(v) => v,
        Err(e) => {
            eprintln!("[memwatch] Failed reading GWorld -> LocalPawn: {e}");
            std::process::exit(1);
        }
    };
    println!(
        "GWorld=0x{world:x} ({}) | PlayerController=0x{pc:x} ({}) | Pawn=0x{pawn:x} ({})",
        ue.object_name(world).unwrap_or_default(),
        ue.object_class_name(pc).unwrap_or_default(),
        ue.object_class_name(pawn).unwrap_or_default(),
    );

    let kw = &[
        "weapon", "gun", "pistol", "shotgun", "uzi", "hand", "grip", "grab", "ammo", "mag",
        "clip", "bullet", "hold", "equip", "holster", "fire", "trigger", "reload", "left",
        "right", "manager", "backpack", "slot", "item",
    ];

    if pawn >= 0x10000 {
        println!("\n=== Local Pawn Weapon/Hand Properties ===");
        ue.dump_object_props(pawn, kw, "  ");

        let pawn_cls = ue.object_class(pawn).unwrap_or(0);
        if let Ok(props) = ue.class_properties(pawn_cls) {
            for p in props {
                let lower = p.name.to_ascii_lowercase();
                if (p.type_name == "ObjectProperty") && kw.iter().any(|k| lower.contains(k)) {
                    if let Ok(sub) = ue.mem.read_u64(pawn + p.offset) {
                        if sub >= 0x10000 {
                            println!("\n--- Subobject Pawn.{} (0x{sub:x}) ---", p.name);
                            ue.dump_object_props(sub, kw, "    ");
                            let sub_cls = ue.object_class(sub).unwrap_or(0);
                            if let Ok(sub_props) = ue.class_properties(sub_cls) {
                                for sp in sub_props {
                                    let slower = sp.name.to_ascii_lowercase();
                                    if sp.type_name == "ObjectProperty"
                                        && (slower.contains("weapon")
                                            || slower.contains("gun")
                                            || slower.contains("hand")
                                            || slower.contains("mag")
                                            || slower.contains("clip")
                                            || slower.contains("spec")
                                            || slower.contains("data"))
                                    {
                                        if let Ok(leaf) = ue.mem.read_u64(sub + sp.offset) {
                                            if leaf >= 0x10000 {
                                                println!(
                                                    "\n    >>> Leaf Pawn.{}.{} (0x{leaf:x}) <<<",
                                                    p.name, sp.name
                                                );
                                                ue.dump_object_props(leaf, kw, "      ");
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    } else {
        println!("Pawn is null — load into the STRIDE lobby or arena first, then re-run inspect-stride!");
    }
}

fn run_watch_stride(udp_target: &str) {
    let sock = UdpSocket::bind("127.0.0.1:0").expect("bind udp");
    let mut last_left = String::new();
    let mut last_right = String::new();
    let mut last_debug_l = String::new();
    let mut last_debug_r = String::new();

    let send_udp = |payload: &str, cache: &mut String| {
        if cache != payload {
            let _ = sock.send_to(payload.as_bytes(), udp_target);
            *cache = payload.to_string();
        }
    };

    eprintln!("[memwatch] Waiting for {STRIDE_EXE} -> UDP {udp_target}...");

    loop {
        let mem = match ProcMem::attach_by_name(STRIDE_EXE) {
            Ok(m) => m,
            Err(_) => {
                thread::sleep(Duration::from_secs(2));
                continue;
            }
        };
        let Ok(mut ue) = Ue4Reader::new(mem, STRIDE_UE4_GLOBALS) else {
            thread::sleep(Duration::from_secs(2));
            continue;
        };
        eprintln!(
            "[memwatch] Attached read-only to STRIDE pid={} (module_base=0x{:x})!",
            ue.mem.pid, ue.mem.module_base
        );

        while ue.mem.is_alive() {
            let Ok((_, _, pawn)) = ue.get_local_pawn() else {
                thread::sleep(Duration::from_millis(250));
                continue;
            };
            if pawn < 0x10000 {
                send_udp("{\"hand\":\"left\",\"mode\":\"off\"}", &mut last_left);
                send_udp("{\"hand\":\"right\",\"mode\":\"off\"}", &mut last_right);
                thread::sleep(Duration::from_millis(100));
                continue;
            }

            let (left, right) = evaluate_stride_pawn(&mut ue, pawn);
            if left.label != last_debug_l {
                eprintln!("[STRIDE] LEFT : {}", left.label);
                last_debug_l = left.label;
            }
            if right.label != last_debug_r {
                eprintln!("[STRIDE] RIGHT: {}", right.label);
                last_debug_r = right.label;
            }

            send_udp(&left.udp_json, &mut last_left);
            send_udp(&right.udp_json, &mut last_right);
            thread::sleep(Duration::from_millis(25));
        }

        let _ = sock.send_to(b"{\"action\":\"reset\"}", udp_target);
        last_left.clear();
        last_right.clear();
        last_debug_l.clear();
        last_debug_r.clear();
        eprintln!("[memwatch] STRIDE exited — triggers reset. Waiting for next launch...");
        thread::sleep(Duration::from_secs(2));
    }
}
