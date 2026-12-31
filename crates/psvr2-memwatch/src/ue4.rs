#![allow(dead_code)]
//! External Unreal Engine 4.25–4.27 read-only reflection & object reader over `process_vm_readv`.
//!
//! Reads `FNamePool`, `GUObjectArray`, `GWorld`, and `UClass -> ChildProperties (FField/FProperty)`
//! directly from a running UE4 game without injecting any code or modifying game files.

use std::collections::HashMap;
use std::io;

use crate::proc_mem::ProcMem;

/// UE 4.27 global pointer RVAs for a game binary (can be auto-populated or configured per game).
#[derive(Debug, Clone, Copy)]
pub struct Ue4Globals {
    pub fname_pool_rva: u64,
    pub guobject_array_rva: u64, // points to GUObjectArray.ObjObjects.Objects (FUObjectItem**)
    pub gworld_rva: u64,
}

/// Verified UE 4.27.2.10 RVAs for STRIDE VR (`StrideClient-Win64-Shipping.exe`).
pub const STRIDE_GLOBALS: Ue4Globals = Ue4Globals {
    fname_pool_rva: 0x0515_5980,
    guobject_array_rva: 0x0519_1cb0,
    gworld_rva: 0x052d_5a00,
};

// Standard UE 4.27 x64 Shipping offsets
const UOBJECT_CLASS_OFF: u64 = 0x10;
const UOBJECT_NAME_OFF: u64 = 0x18;
const UOBJECT_OUTER_OFF: u64 = 0x20;

const USTRUCT_SUPER_OFF: u64 = 0x40;
const USTRUCT_CHILD_PROPERTIES_OFF: u64 = 0x50;

const FFIELD_CLASS_OFF: u64 = 0x08;
const FFIELD_NEXT_OFF: u64 = 0x20;
const FFIELD_NAME_OFF: u64 = 0x28;
const FPROPERTY_OFFSET_INTERNAL_OFF: u64 = 0x4C;

#[derive(Debug, Clone)]
pub struct UePropertyInfo {
    pub name: String,
    pub type_name: String,
    pub offset: u64,
    pub owner_class: String,
}

pub struct Ue4Reader {
    pub mem: ProcMem,
    pub globals: Ue4Globals,
    name_cache: HashMap<u32, String>,
    class_props_cache: HashMap<u64, Vec<UePropertyInfo>>,
}

impl Ue4Reader {
    pub fn new(mem: ProcMem, globals: Ue4Globals) -> io::Result<Self> {
        let mut r = Self {
            mem,
            globals,
            name_cache: HashMap::new(),
            class_props_cache: HashMap::new(),
        };
        // Self-check FName(0) == "None"
        let none = r.read_fname(0)?;
        if none != "None" {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("FNamePool self-check failed: expected FName(0)=='None', got '{none}'"),
            ));
        }
        Ok(r)
    }

    pub fn read_fname(&mut self, comparison_index: u32) -> io::Result<String> {
        if let Some(cached) = self.name_cache.get(&comparison_index) {
            return Ok(cached.clone());
        }

        let pool_addr = self.mem.module_base + self.globals.fname_pool_rva;
        let block_idx = (comparison_index >> 16) as u64;
        let byte_offset = ((comparison_index & 0xFFFF) as u64) * 2;

        // FNamePool.Entries.Blocks starts at +0x10 in UE 4.27 Shipping
        let block_ptr = self.mem.read_u64(pool_addr + 0x10 + block_idx * 8)?;
        if block_ptr < 0x10000 {
            return Ok(format!("<null_block_{comparison_index}>"));
        }

        let entry_addr = block_ptr + byte_offset;
        let header = self.mem.read_u16(entry_addr)?;
        let is_wide = (header & 1) != 0;
        let len = ((header >> 6) & 0x3FF) as usize;
        if len == 0 || len > 512 {
            return Ok(String::new());
        }

        let name = if !is_wide {
            let mut bytes = vec![0u8; len];
            self.mem.read_bytes(entry_addr + 2, &mut bytes)?;
            String::from_utf8_lossy(&bytes).into_owned()
        } else {
            let mut bytes = vec![0u8; len * 2];
            self.mem.read_bytes(entry_addr + 2, &mut bytes)?;
            let u16s: Vec<u16> = bytes
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            String::from_utf16_lossy(&u16s)
        };

        if self.name_cache.len() < 16384 {
            self.name_cache.insert(comparison_index, name.clone());
        }
        Ok(name)
    }

    pub fn object_name(&mut self, obj: u64) -> io::Result<String> {
        if obj < 0x10000 {
            return Ok("<null>".to_string());
        }
        let fname_idx = self.mem.read_u32(obj + UOBJECT_NAME_OFF)?;
        self.read_fname(fname_idx)
    }

    pub fn object_class(&self, obj: u64) -> io::Result<u64> {
        if obj < 0x10000 {
            return Ok(0);
        }
        self.mem.read_u64(obj + UOBJECT_CLASS_OFF)
    }

    pub fn object_class_name(&mut self, obj: u64) -> io::Result<String> {
        let cls = self.object_class(obj)?;
        if cls < 0x10000 {
            return Ok("<null_class>".to_string());
        }
        self.object_name(cls)
    }

    pub fn object_outer(&self, obj: u64) -> io::Result<u64> {
        if obj < 0x10000 {
            return Ok(0);
        }
        self.mem.read_u64(obj + UOBJECT_OUTER_OFF)
    }

    pub fn gworld(&self) -> io::Result<u64> {
        self.mem.read_u64(self.mem.module_base + self.globals.gworld_rva)
    }

    /// Walks `UClass -> SuperStruct` chain and returns all reflected `FProperty` entries.
    pub fn class_properties(&mut self, class_ptr: u64) -> io::Result<Vec<UePropertyInfo>> {
        if let Some(cached) = self.class_props_cache.get(&class_ptr) {
            return Ok(cached.clone());
        }

        let mut props = Vec::new();
        let mut cur_cls = class_ptr;
        let mut depth = 0;

        while cur_cls >= 0x10000 && depth < 32 {
            let cls_name = self.object_name(cur_cls).unwrap_or_default();
            let mut ffield = self.mem.read_u64(cur_cls + USTRUCT_CHILD_PROPERTIES_OFF).unwrap_or(0);
            let mut steps = 0;

            while ffield >= 0x10000 && steps < 512 {
                let fclass = self.mem.read_u64(ffield + FFIELD_CLASS_OFF).unwrap_or(0);
                let type_name = if fclass >= 0x10000 {
                    let type_idx = self.mem.read_u32(fclass).unwrap_or(0);
                    self.read_fname(type_idx).unwrap_or_default()
                } else {
                    String::new()
                };
                let prop_idx = self.mem.read_u32(ffield + FFIELD_NAME_OFF).unwrap_or(0);
                let prop_name = self.read_fname(prop_idx).unwrap_or_default();
                let offset = self
                    .mem
                    .read_i32(ffield + FPROPERTY_OFFSET_INTERNAL_OFF)
                    .unwrap_or(-1);

                if !prop_name.is_empty() && offset >= 0 && offset < 0x10000 {
                    props.push(UePropertyInfo {
                        name: prop_name,
                        type_name,
                        offset: offset as u64,
                        owner_class: cls_name.clone(),
                    });
                }

                ffield = self.mem.read_u64(ffield + FFIELD_NEXT_OFF).unwrap_or(0);
                steps += 1;
            }

            cur_cls = self.mem.read_u64(cur_cls + USTRUCT_SUPER_OFF).unwrap_or(0);
            depth += 1;
        }

        self.class_props_cache.insert(class_ptr, props.clone());
        Ok(props)
    }

    pub fn find_property(&mut self, obj: u64, prop_name: &str) -> io::Result<Option<UePropertyInfo>> {
        let cls = self.object_class(obj)?;
        if cls < 0x10000 {
            return Ok(None);
        }
        let props = self.class_properties(cls)?;
        Ok(props
            .into_iter()
            .find(|p| p.name.eq_ignore_ascii_case(prop_name)))
    }

    pub fn read_object_prop(&mut self, obj: u64, prop_name: &str) -> io::Result<Option<u64>> {
        let Some(p) = self.find_property(obj, prop_name)? else {
            return Ok(None);
        };
        let ptr = self.mem.read_u64(obj + p.offset)?;
        if ptr < 0x10000 {
            Ok(None)
        } else {
            Ok(Some(ptr))
        }
    }

    /// Reads a UE4 `TArray<UObject*>` property (`Data: u64`, `Num: i32`, `Max: i32`).
    pub fn read_object_tarray(&mut self, obj: u64, prop_name: &str, limit: usize) -> io::Result<Vec<u64>> {
        let Some(p) = self.find_property(obj, prop_name)? else {
            return Ok(Vec::new());
        };
        let data_ptr = self.mem.read_u64(obj + p.offset)?;
        let count = self.mem.read_i32(obj + p.offset + 8)?;
        if data_ptr < 0x10000 || count <= 0 || count > 65536 {
            return Ok(Vec::new());
        }
        let n = (count as usize).min(limit);
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            if let Ok(elem) = self.mem.read_u64(data_ptr + (i as u64) * 8) {
                if elem >= 0x10000 {
                    out.push(elem);
                }
            }
        }
        Ok(out)
    }

    /// Resolves `GWorld -> OwningGameInstance -> LocalPlayers[0] -> PlayerController -> AcknowledgedPawn`.
    pub fn get_local_pawn(&mut self) -> io::Result<(u64, u64, u64)> {
        let world = self.gworld()?;
        if world < 0x10000 {
            return Ok((0, 0, 0));
        }
        let gi = self
            .read_object_prop(world, "OwningGameInstance")?
            .unwrap_or(0);
        if gi < 0x10000 {
            return Ok((world, 0, 0));
        }
        let local_players = self.read_object_tarray(gi, "LocalPlayers", 4)?;
        let Some(&lp) = local_players.first() else {
            return Ok((world, 0, 0));
        };
        let pc = self.read_object_prop(lp, "PlayerController")?.unwrap_or(0);
        if pc < 0x10000 {
            return Ok((world, 0, 0));
        }
        let pawn = self
            .read_object_prop(pc, "AcknowledgedPawn")?
            .or_else(|| self.read_object_prop(pc, "Pawn").ok().flatten())
            .unwrap_or(0);
        Ok((world, pc, pawn))
    }

    /// Reads total number of live UObjects in `GUObjectArray` and iterates them in chunks.
    pub fn guobject_count(&self) -> io::Result<i32> {
        let arr_addr = self.mem.module_base + self.globals.guobject_array_rva;
        self.mem.read_i32(arr_addr + 0x14)
    }

    pub fn guobject_at(&self, index: i32) -> io::Result<u64> {
        if index < 0 {
            return Ok(0);
        }
        let arr_addr = self.mem.module_base + self.globals.guobject_array_rva;
        let chunks_ptr = self.mem.read_u64(arr_addr)?;
        if chunks_ptr < 0x10000 {
            return Ok(0);
        }
        let chunk_idx = (index / 65536) as u64;
        let within_idx = (index % 65536) as u64;
        let chunk = self.mem.read_u64(chunks_ptr + chunk_idx * 8)?;
        if chunk < 0x10000 {
            return Ok(0);
        }
        self.mem.read_u64(chunk + within_idx * 24)
    }

    /// Prints an object's class, name, and all interesting reflected properties (optionally filtered).
    pub fn dump_object_props(&mut self, obj: u64, filter_keywords: &[&str], indent: &str) {
        if obj < 0x10000 {
            println!("{indent}<null>");
            return;
        }
        let cls = self.object_class(obj).unwrap_or(0);
        let name = self.object_name(obj).unwrap_or_default();
        let cls_name = self.object_name(cls).unwrap_or_default();
        println!("{indent}Object 0x{obj:x}  class={cls_name}  name={name}");

        let Ok(props) = self.class_properties(cls) else {
            return;
        };

        for p in props {
            let lower = p.name.to_ascii_lowercase();
            let matches = filter_keywords.is_empty()
                || filter_keywords.iter().any(|k| lower.contains(k));
            if !matches {
                continue;
            }

            let val_desc = match p.type_name.as_str() {
                "ObjectProperty" | "ClassProperty" | "WeakObjectProperty" => {
                    match self.mem.read_u64(obj + p.offset) {
                        Ok(ptr) if ptr >= 0x10000 => {
                            let cname = self.object_class_name(ptr).unwrap_or_default();
                            let oname = self.object_name(ptr).unwrap_or_default();
                            format!("0x{ptr:x} ({cname} :: {oname})")
                        }
                        Ok(0) => "null".to_string(),
                        Ok(v) => format!("0x{v:x}"),
                        Err(_) => "<read_err>".to_string(),
                    }
                }
                "IntProperty" => match self.mem.read_i32(obj + p.offset) {
                    Ok(v) => format!("{v}"),
                    Err(_) => "<err>".to_string(),
                },
                "FloatProperty" => match self.mem.read_f32(obj + p.offset) {
                    Ok(v) => format!("{v:.3}"),
                    Err(_) => "<err>".to_string(),
                },
                "BoolProperty" | "ByteProperty" | "EnumProperty" => {
                    match self.mem.read_u8(obj + p.offset) {
                        Ok(v) => format!("{v} (0x{v:02x})"),
                        Err(_) => "<err>".to_string(),
                    }
                }
                "NameProperty" => match self.mem.read_u32(obj + p.offset) {
                    Ok(idx) => {
                        let s = self.read_fname(idx).unwrap_or_default();
                        format!("'{s}'")
                    }
                    Err(_) => "<err>".to_string(),
                },
                "ArrayProperty" => {
                    let data = self.mem.read_u64(obj + p.offset).unwrap_or(0);
                    let cnt = self.mem.read_i32(obj + p.offset + 8).unwrap_or(-1);
                    format!("TArray(data=0x{data:x}, num={cnt})")
                }
                _ => format!("({})", p.type_name),
            };

            println!(
                "{indent}  +0x{:04x} {:16} {:32} = {}  [{}]",
                p.offset, p.type_name, p.name, val_desc, p.owner_class
            );
        }
    }
}
