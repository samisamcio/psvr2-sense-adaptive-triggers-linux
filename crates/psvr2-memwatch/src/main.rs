//! `psvr2-memwatch` — Read-only Linux `process_vm_readv` external UE4 inspector & adaptive trigger watcher.
//!
//! Usage:
//!   psvr2-memwatch inspect-stride      # Dump live STRIDE PlayerPawn / Weapon / Hand / Ammo offsets
//!   psvr2-memwatch watch-stride        # Stream real-time STRIDE adaptive triggers to 127.0.0.1:8766

use std::env;
use std::net::UdpSocket;
use std::thread;
use std::time::Duration;

use psvr2_memwatch::proc_mem::ProcMem;
use psvr2_memwatch::stride::{STRIDE_EXE, STRIDE_UE4_GLOBALS, evaluate_stride_pawn};
use psvr2_memwatch::ue4::Ue4Reader;

fn main() {
    let args: Vec<String> = env::args().collect();
    let cmd = args.get(1).map(String::as_str).unwrap_or("inspect-stride");

    match cmd {
        "inspect-stride" | "inspect" => run_inspect_stride(),
        "watch-stride" | "watch" => {
            let udp = args
                .get(2)
                .map(String::as_str)
                .unwrap_or("127.0.0.1:8766");
            run_watch_stride(udp);
        }
        "-h" | "--help" => {
            println!("psvr2-memwatch — External read-only UE4 memory inspector & PSVR2 trigger watcher");
            println!();
            println!("Commands:");
            println!("  inspect-stride              Inspect live STRIDE VR weapon/hand objects in RAM");
            println!("  watch-stride [udp_target]   Watch STRIDE VR and send triggers (default 127.0.0.1:8766)");
        }
        other => {
            eprintln!("Unknown command: {other}");
            std::process::exit(2);
        }
    }
}

fn run_inspect_stride() {
    eprintln!("[memwatch] Attaching read-only to {STRIDE_EXE}...");
    let mem = match ProcMem::attach_by_name(STRIDE_EXE) {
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

    let mut ue = match Ue4Reader::new(mem, STRIDE_UE4_GLOBALS) {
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
