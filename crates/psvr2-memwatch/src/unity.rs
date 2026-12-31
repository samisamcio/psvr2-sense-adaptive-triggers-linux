//! Unified External Unity (IL2CPP + Mono) Read-Only Reflection Reader over `process_vm_readv`.
//!
//! Auto-detects whether a running Unity game uses:
//!   - IL2CPP (`GameAssembly.dll`) — Unity 2019–2023+
//!   - Mono (`mono-2.0-bdwgc.dll`) — Unity 2018–2023+
//!
//! Zero hardcoded game offsets: extracts internal runtime globals (`s_Assemblies`,
//! `s_TypeInfoDefinitionTable`, `loaded_assemblies`, `root_domain`, struct offsets)
//! directly from the loaded DLL's PE Export Table in memory/on disk!

#![allow(dead_code)]

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::Path;

use crate::proc_mem::ProcMem;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnityBackend {
    Il2Cpp,
    Mono,
}

#[derive(Debug, Clone)]
pub struct UnityFieldInfo {
    pub name: String,
    pub offset: i32,
    pub is_static: bool,
    pub is_literal: bool,
    pub type_code: u8, // ECMA-335 element type: 0x02=bool, 0x04/0x05=i8/u8, 0x08/0x09=i32/u32, 0x0c=f32, 0x11=valuetype, 0x12=class, 0x15=genericinst, 0x1d=szarray
    pub owner_class: String,
}

#[derive(Debug, Clone)]
pub struct UnityClassInfo {
    pub ptr: u64,
    pub name: String,
    pub namespace: String,
    pub assembly: String,
    pub parent: u64,
    pub static_fields_ptr: u64,
}

pub struct UnityReader {
    pub mem: ProcMem,
    pub backend: UnityBackend,
    pub runtime_dll_base: u64,
    // IL2CPP globals
    il2cpp_assemblies_begin: u64,
    il2cpp_assemblies_end: u64,
    il2cpp_type_info_table_addr: u64,
    il2cpp_fields_off: u64,
    il2cpp_field_count_off: u64,
    il2cpp_static_fields_off: u64,
    il2cpp_parent_off: u64,
    il2cpp_image_type_count_off: u64,
    il2cpp_image_type_start_off: u64,
    il2cpp_image_type_start_indirect: bool,
    // Mono globals
    mono_loaded_assemblies_addr: u64,
    mono_root_domain_addr: u64,
    mono_image_cache_off: u64,
    // Caches
    class_cache_by_name: HashMap<String, UnityClassInfo>,
    fields_cache: HashMap<u64, Vec<UnityFieldInfo>>,
}

impl UnityReader {
    /// Attaches read-only to a running Unity game process and auto-detects IL2CPP vs Mono.
    pub fn attach(process_name: &str) -> io::Result<Self> {
        let mem = ProcMem::attach_by_name(process_name)?;
        let maps = fs::read_to_string(format!("/proc/{}/maps", mem.pid))?;

        if let Some((ga_base, ga_path)) = find_mapped_dll(&maps, "gameassembly.dll") {
            Self::init_il2cpp(mem, ga_base, &ga_path)
        } else if let Some((mono_base, mono_path)) = find_mapped_dll(&maps, "mono-2.0-bdwgc.dll") {
            Self::init_mono(mem, mono_base, &mono_path)
        } else {
            Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!(
                    "Process '{process_name}' (pid={}) has neither GameAssembly.dll (IL2CPP) nor mono-2.0-bdwgc.dll (Mono) mapped",
                    mem.pid
                ),
            ))
        }
    }

    fn init_il2cpp(mem: ProcMem, dll_base: u64, dll_path: &str) -> io::Result<Self> {
        let pe = PeImage::load(Path::new(dll_path))?;

        // 1. Parse il2cpp_domain_get_assemblies -> s_Assemblies_end & s_Assemblies_begin
        let dga_rva = pe
            .export_rva("il2cpp_domain_get_assemblies")
            .map(|r| pe.follow_jmp(r))
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing il2cpp_domain_get_assemblies"))?;
        let (end_rva, begin_rva) = parse_il2cpp_assemblies_rvas(&pe, dga_rva).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "could not parse s_Assemblies from il2cpp_domain_get_assemblies")
        })?;

        // 2. Parse il2cpp_image_get_class -> s_TypeInfoDefinitionTable + typeStart layout
        let igc_rva = pe
            .export_rva("il2cpp_image_get_class")
            .map(|r| pe.follow_jmp(r))
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing il2cpp_image_get_class"))?;
        let table_rva = parse_il2cpp_type_table_rva(&pe, igc_rva).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "could not parse s_TypeInfoDefinitionTable from il2cpp_image_get_class")
        })?;

        let (image_type_start_off, image_type_start_indirect) = pe
            .read_rva(igc_rva, 16)
            .ok()
            .and_then(parse_il2cpp_image_type_start)
            .unwrap_or((0x28, true));

        let image_type_count_off = pe
            .export_rva("il2cpp_image_get_class_count")
            .map(|r| pe.follow_jmp(r))
            .and_then(|r| pe.read_rva(r, 12).ok())
            .and_then(parse_mov_eax_rcx_disp)
            .unwrap_or(if image_type_start_indirect { 0x18 } else { 0x1C });

        // 3. Auto-read Il2CppClass struct offsets from getters (following E9 thunks!)
        let static_fields_off = pe
            .export_rva("il2cpp_class_get_static_field_data")
            .map(|r| pe.follow_jmp(r))
            .and_then(|r| pe.read_rva(r, 12).ok())
            .and_then(parse_mov_rax_rcx_disp)
            .unwrap_or(0xB8);

        let parent_off = pe
            .export_rva("il2cpp_class_get_parent")
            .map(|r| pe.follow_jmp(r))
            .and_then(|r| pe.read_rva(r, 12).ok())
            .and_then(parse_mov_rax_rcx_disp)
            .unwrap_or(0x58);

        let field_count_off = pe
            .export_rva("il2cpp_class_num_fields")
            .map(|r| pe.follow_jmp(r))
            .and_then(|r| pe.read_rva(r, 12).ok())
            .and_then(parse_movzx_eax_rcx_disp)
            .unwrap_or(0x124);

        let fields_off = pe
            .export_rva("il2cpp_class_get_fields")
            .map(|r| pe.follow_jmp(r))
            .and_then(|r| pe.read_rva(r, 140).ok())
            .and_then(parse_il2cpp_fields_off)
            .unwrap_or(0x80);

        Ok(Self {
            mem,
            backend: UnityBackend::Il2Cpp,
            runtime_dll_base: dll_base,
            il2cpp_assemblies_begin: dll_base + begin_rva,
            il2cpp_assemblies_end: dll_base + end_rva,
            il2cpp_type_info_table_addr: dll_base + table_rva,
            il2cpp_fields_off: fields_off,
            il2cpp_field_count_off: field_count_off,
            il2cpp_static_fields_off: static_fields_off,
            il2cpp_parent_off: parent_off,
            il2cpp_image_type_count_off: image_type_count_off,
            il2cpp_image_type_start_off: image_type_start_off,
            il2cpp_image_type_start_indirect: image_type_start_indirect,
            mono_loaded_assemblies_addr: 0,
            mono_root_domain_addr: 0,
            mono_image_cache_off: 0,
            class_cache_by_name: HashMap::new(),
            fields_cache: HashMap::new(),
        })
    }

    fn init_mono(mem: ProcMem, dll_base: u64, dll_path: &str) -> io::Result<Self> {
        let pe = PeImage::load(Path::new(dll_path))?;

        let rd_rva = pe
            .export_rva("mono_get_root_domain")
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing mono_get_root_domain"))?;
        let rd_bytes = pe.read_rva(rd_rva, 16)?;
        let root_domain_rva = parse_first_rip_mov(rd_rva, rd_bytes, &[0x48, 0x8B, 0x05]).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "could not parse root_domain from mono_get_root_domain")
        })?;

        let af_rva = pe
            .export_rva("mono_assembly_foreach")
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing mono_assembly_foreach"))?;
        let af_bytes = pe.read_rva(af_rva, 96)?;
        let loaded_asm_rva = parse_first_rip_mov(af_rva, af_bytes, &[0x48, 0x8B, 0x0D])
            .or_else(|| parse_first_rip_mov(af_rva, af_bytes, &[0x48, 0x8B, 0x05]))
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "could not parse loaded_assemblies from mono_assembly_foreach")
            })?;

        let mut reader = Self {
            mem,
            backend: UnityBackend::Mono,
            runtime_dll_base: dll_base,
            il2cpp_assemblies_begin: 0,
            il2cpp_assemblies_end: 0,
            il2cpp_type_info_table_addr: 0,
            il2cpp_fields_off: 0,
            il2cpp_field_count_off: 0,
            il2cpp_static_fields_off: 0,
            il2cpp_parent_off: 0,
            il2cpp_image_type_count_off: 0,
            il2cpp_image_type_start_off: 0,
            il2cpp_image_type_start_indirect: false,
            mono_loaded_assemblies_addr: dll_base + loaded_asm_rva,
            mono_root_domain_addr: dll_base + root_domain_rva,
            mono_image_cache_off: 0x4D0,
            class_cache_by_name: HashMap::new(),
            fields_cache: HashMap::new(),
        };

        // Auto-detect MonoImage->class_cache offset on the live loaded Assembly-CSharp (or mscorlib)
        if let Ok(detected) = reader.probe_mono_class_cache_offset() {
            reader.mono_image_cache_off = detected;
        }

        Ok(reader)
    }

    /// Lists loaded game assemblies (`Assembly-CSharp`, `ThunderRoad`, etc.).
    pub fn list_assemblies(&self) -> io::Result<Vec<(String, u64)>> {
        match self.backend {
            UnityBackend::Il2Cpp => {
                let begin = self.mem.read_u64(self.il2cpp_assemblies_begin)?;
                let end = self.mem.read_u64(self.il2cpp_assemblies_end)?;
                if begin < 0x10000 || end <= begin || (end - begin) > 8 * 2048 {
                    return Ok(Vec::new());
                }
                let count = ((end - begin) / 8) as usize;
                let mut out = Vec::new();
                for i in 0..count {
                    let Ok(asm_ptr) = self.mem.read_u64(begin + (i as u64) * 8) else { continue };
                    if asm_ptr < 0x10000 { continue; }
                    let Ok(img_ptr) = self.mem.read_u64(asm_ptr) else { continue };
                    if img_ptr < 0x10000 { continue; }
                    let Ok(name_ptr) = self.mem.read_u64(img_ptr) else { continue };
                    if let Ok(name) = self.mem.read_cstr(name_ptr, 128) {
                        if !name.is_empty() {
                            out.push((name, img_ptr));
                        }
                    }
                }
                Ok(out)
            }
            UnityBackend::Mono => {
                let mut node = self.mem.read_u64(self.mono_loaded_assemblies_addr)?;
                let mut out = Vec::new();
                let mut steps = 0;
                while node >= 0x10000 && steps < 512 {
                    let asm_ptr = self.mem.read_u64(node).unwrap_or(0);
                    if asm_ptr >= 0x10000 {
                        let img_ptr = self.mem.read_u64(asm_ptr + 0x60).unwrap_or(0);
                        if img_ptr >= 0x10000 {
                            let name_ptr = self.mem.read_u64(img_ptr + 0x30).unwrap_or(0);
                            if let Ok(name) = self.mem.read_cstr(name_ptr, 128) {
                                if !name.is_empty() {
                                    out.push((name, img_ptr));
                                }
                            }
                        }
                    }
                    node = self.mem.read_u64(node + 0x08).unwrap_or(0);
                    steps += 1;
                }
                Ok(out)
            }
        }
    }

    /// Probes `MonoImage->class_cache` offset (`0x4A0..0x540`) by checking for a valid `MonoInternalHashTable`
    /// containing real `MonoClass*` entries with ASCII names.
    fn probe_mono_class_cache_offset(&self) -> io::Result<u64> {
        let assemblies = self.list_assemblies()?;
        let img = assemblies
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case("Assembly-CSharp"))
            .or_else(|| assemblies.iter().find(|(n, _)| n.eq_ignore_ascii_case("mscorlib")))
            .or_else(|| assemblies.first())
            .map(|(_, p)| *p)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no mono assemblies"))?;

        for cand in (0x480u64..=0x560u64).step_by(8) {
            let size = self.mem.read_i32(img + cand + 0x18).unwrap_or(-1);
            let num = self.mem.read_i32(img + cand + 0x1C).unwrap_or(-1);
            let table = self.mem.read_u64(img + cand + 0x20).unwrap_or(0);
            if size >= 11 && size <= 100_000 && num > 0 && num <= size * 8 && table >= 0x10000 {
                let mut valid_classes = 0;
                for slot in 0..(size.min(64) as u64) {
                    let cls = self.mem.read_u64(table + slot * 8).unwrap_or(0);
                    if cls >= 0x10000 {
                        let name_ptr = self.mem.read_u64(cls + 0x48).unwrap_or(0);
                        if name_ptr >= 0x10000 {
                            if let Ok(s) = self.mem.read_cstr(name_ptr, 64) {
                                if s.len() >= 2 && s.bytes().all(|b| b.is_ascii_graphic()) {
                                    valid_classes += 1;
                                    if valid_classes >= 3 {
                                        return Ok(cand);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(0x4D0)
    }

    /// Enumerates loaded classes inside an assembly (e.g. `"Assembly-CSharp"` or `"ThunderRoad"`).
    pub fn list_classes_in_assembly(&self, assembly_filter: &str) -> io::Result<Vec<UnityClassInfo>> {
        let assemblies = self.list_assemblies()?;
        let filter_l = assembly_filter.to_ascii_lowercase();
        let mut out = Vec::new();

        for (asm_name, img_ptr) in assemblies {
            let al = asm_name.to_ascii_lowercase();
            let matches = if filter_l.is_empty() {
                // Skip system/Unity engine assemblies when scanning broadly
                !al.starts_with("system")
                    && !al.starts_with("mscorlib")
                    && !al.starts_with("unityengine")
                    && !al.starts_with("mono.")
                    && !al.starts_with("netstandard")
            } else {
                al == filter_l || al.trim_end_matches(".dll") == filter_l.trim_end_matches(".dll")
            };
            if !matches {
                continue;
            }

            match self.backend {
                UnityBackend::Il2Cpp => {
                    let type_count = self
                        .mem
                        .read_u32(img_ptr + self.il2cpp_image_type_count_off)
                        .unwrap_or(0)
                        .min(30_000);
                    let type_start = if self.il2cpp_image_type_start_indirect {
                        let handle_ptr = self
                            .mem
                            .read_u64(img_ptr + self.il2cpp_image_type_start_off)
                            .unwrap_or(0);
                        if handle_ptr < 0x10000 {
                            continue;
                        }
                        self.mem.read_u32(handle_ptr).unwrap_or(0)
                    } else {
                        self.mem
                            .read_u32(img_ptr + self.il2cpp_image_type_start_off)
                            .unwrap_or(0)
                    };
                    let table_ptr = self.mem.read_u64(self.il2cpp_type_info_table_addr).unwrap_or(0);
                    if table_ptr < 0x10000 { continue; }

                    for i in 0..type_count {
                        let idx = (type_start as u64) + (i as u64);
                        let cls = self.mem.read_u64(table_ptr + idx * 8).unwrap_or(0);
                        if cls < 0x10000 {
                            continue; // Class not yet initialized at runtime
                        }
                        if let Some(ci) = self.read_il2cpp_class_info(cls, &asm_name) {
                            out.push(ci);
                        }
                    }
                }
                UnityBackend::Mono => {
                    let size = self.mem.read_i32(img_ptr + self.mono_image_cache_off + 0x18).unwrap_or(0);
                    let table = self.mem.read_u64(img_ptr + self.mono_image_cache_off + 0x20).unwrap_or(0);
                    if size <= 0 || size > 100_000 || table < 0x10000 {
                        continue;
                    }
                    for slot in 0..(size as u64) {
                        let mut cls = self.mem.read_u64(table + slot * 8).unwrap_or(0);
                        let mut chain = 0;
                        while cls >= 0x10000 && chain < 32 {
                            if let Some(ci) = self.read_mono_class_info(cls, &asm_name) {
                                out.push(ci);
                            }
                            cls = self.mem.read_u64(cls + 0x108).unwrap_or(0);
                            chain += 1;
                        }
                    }
                }
            }
        }
        Ok(out)
    }

    pub fn find_class(&mut self, assembly: &str, class_name: &str) -> io::Result<Option<UnityClassInfo>> {
        let key = format!("{assembly}::{class_name}").to_ascii_lowercase();
        if let Some(cached) = self.class_cache_by_name.get(&key) {
            return Ok(Some(cached.clone()));
        }
        let classes = self.list_classes_in_assembly(assembly)?;
        let found = classes
            .into_iter()
            .find(|c| c.name.eq_ignore_ascii_case(class_name));
        if let Some(ref c) = found {
            self.class_cache_by_name.insert(key, c.clone());
        }
        Ok(found)
    }

    fn read_il2cpp_class_info(&self, cls: u64, asm_name: &str) -> Option<UnityClassInfo> {
        let name_ptr = self.mem.read_u64(cls + 0x10).ok()?;
        let ns_ptr = self.mem.read_u64(cls + 0x18).ok().unwrap_or(0);
        let name = self.mem.read_cstr(name_ptr, 128).ok()?;
        if name.is_empty() {
            return None;
        }
        let namespace = if ns_ptr >= 0x10000 {
            self.mem.read_cstr(ns_ptr, 128).unwrap_or_default()
        } else {
            String::new()
        };
        let parent = self.mem.read_u64(cls + self.il2cpp_parent_off).unwrap_or(0);
        let static_fields_ptr = self.mem.read_u64(cls + self.il2cpp_static_fields_off).unwrap_or(0);
        Some(UnityClassInfo {
            ptr: cls,
            name,
            namespace,
            assembly: asm_name.to_string(),
            parent,
            static_fields_ptr,
        })
    }

    fn read_mono_class_info(&self, cls: u64, asm_name: &str) -> Option<UnityClassInfo> {
        let name_ptr = self.mem.read_u64(cls + 0x48).ok()?;
        let ns_ptr = self.mem.read_u64(cls + 0x50).ok().unwrap_or(0);
        let name = self.mem.read_cstr(name_ptr, 128).ok()?;
        if name.is_empty() {
            return None;
        }
        let namespace = if ns_ptr >= 0x10000 {
            self.mem.read_cstr(ns_ptr, 128).unwrap_or_default()
        } else {
            String::new()
        };
        let parent = self.mem.read_u64(cls + 0x30).unwrap_or(0);
        let static_fields_ptr = self.mono_static_field_data(cls).unwrap_or(0);
        Some(UnityClassInfo {
            ptr: cls,
            name,
            namespace,
            assembly: asm_name.to_string(),
            parent,
            static_fields_ptr,
        })
    }

    fn mono_static_field_data(&self, cls: u64) -> Option<u64> {
        let rt_info = self.mem.read_u64(cls + 0xD0).ok()?;
        if rt_info < 0x10000 {
            return None;
        }
        let root_dom = self.mem.read_u64(self.mono_root_domain_addr).ok()?;
        let dom_id = if root_dom >= 0x10000 {
            self.mem.read_i32(root_dom + 0x94).unwrap_or(0).max(0) as u64
        } else {
            0
        };
        let max_dom = self.mem.read_u16(rt_info).ok()? as u64;
        if dom_id > max_dom {
            return None;
        }
        let vtable = self.mem.read_u64(rt_info + 0x08 + dom_id * 8).ok()?;
        if vtable < 0x10000 {
            return None;
        }
        let flags = self.mem.read_u8(vtable + 0x30).ok()?;
        if (flags & 0x04) == 0 {
            return None;
        }
        let vtable_size = self.mem.read_i32(cls + 0x5C).ok()?;
        if !(0..=10_000).contains(&vtable_size) {
            return None;
        }
        let data = self.mem.read_u64(vtable + 0x48 + (vtable_size as u64) * 8).ok()?;
        if data >= 0x10000 { Some(data) } else { None }
    }

    /// Reads runtime class pointer of any managed C# object (`obj`).
    pub fn object_class(&self, obj: u64) -> io::Result<u64> {
        if obj < 0x10000 {
            return Ok(0);
        }
        match self.backend {
            UnityBackend::Il2Cpp => self.mem.read_u64(obj),
            UnityBackend::Mono => {
                let vtable = self.mem.read_u64(obj)?;
                if vtable < 0x10000 {
                    Ok(0)
                } else {
                    self.mem.read_u64(vtable)
                }
            }
        }
    }

    pub fn object_class_name(&self, obj: u64) -> io::Result<String> {
        let cls = self.object_class(obj)?;
        if cls < 0x10000 {
            return Ok(String::new());
        }
        self.class_name(cls)
    }

    pub fn class_name(&self, cls: u64) -> io::Result<String> {
        let name_off = match self.backend {
            UnityBackend::Il2Cpp => 0x10,
            UnityBackend::Mono => 0x48,
        };
        let ptr = self.mem.read_u64(cls + name_off)?;
        if ptr < 0x10000 {
            return Ok(String::new());
        }
        self.mem.read_cstr(ptr, 128)
    }

    /// Returns all instance & static fields along the inheritance chain of `cls`.
    pub fn class_fields(&mut self, cls: u64) -> io::Result<Vec<UnityFieldInfo>> {
        if let Some(cached) = self.fields_cache.get(&cls) {
            return Ok(cached.clone());
        }
        let mut out = Vec::new();
        let mut cur = cls;
        let mut depth = 0;

        while cur >= 0x10000 && depth < 24 {
            let cname = self.class_name(cur).unwrap_or_default();
            if cname == "Object" || cname == "ValueType" {
                break;
            }
            match self.backend {
                UnityBackend::Il2Cpp => {
                    let count = self.mem.read_u16(cur + self.il2cpp_field_count_off).unwrap_or(0).min(512) as u64;
                    let fields_ptr = self.mem.read_u64(cur + self.il2cpp_fields_off).unwrap_or(0);
                    if fields_ptr >= 0x10000 {
                        for i in 0..count {
                            let f = fields_ptr + i * 0x20;
                            let nptr = self.mem.read_u64(f).unwrap_or(0);
                            let tptr = self.mem.read_u64(f + 0x08).unwrap_or(0);
                            let offset = self.mem.read_i32(f + 0x18).unwrap_or(-1);
                            if nptr < 0x10000 || offset < 0 { continue; }
                            let Ok(fname) = self.mem.read_cstr(nptr, 128) else { continue };
                            let (is_static, is_literal, type_code) = if tptr >= 0x10000 {
                                let attrs = self.mem.read_u16(tptr + 0x08).unwrap_or(0);
                                let tc = self.mem.read_u8(tptr + 0x0A).unwrap_or(0);
                                ((attrs & 0x10) != 0, (attrs & 0x40) != 0, tc)
                            } else {
                                (false, false, 0)
                            };
                            out.push(UnityFieldInfo {
                                name: fname,
                                offset,
                                is_static,
                                is_literal,
                                type_code,
                                owner_class: cname.clone(),
                            });
                        }
                    }
                    cur = self.mem.read_u64(cur + self.il2cpp_parent_off).unwrap_or(0);
                }
                UnityBackend::Mono => {
                    let class_kind = self.mem.read_u8(cur + 0x1B).unwrap_or(0) & 0x07;
                    let count = if class_kind == 1 {
                        self.mem.read_u32(cur + 0x100).unwrap_or(0).min(512) as u64
                    } else {
                        0
                    };
                    let fields_ptr = self.mem.read_u64(cur + 0x98).unwrap_or(0);
                    if fields_ptr >= 0x10000 {
                        for i in 0..count {
                            let f = fields_ptr + i * 0x20;
                            let tptr = self.mem.read_u64(f).unwrap_or(0);
                            let nptr = self.mem.read_u64(f + 0x08).unwrap_or(0);
                            let offset = self.mem.read_i32(f + 0x18).unwrap_or(-1);
                            if nptr < 0x10000 || offset < 0 { continue; }
                            let Ok(fname) = self.mem.read_cstr(nptr, 128) else { continue };
                            let (is_static, is_literal, type_code) = if tptr >= 0x10000 {
                                let attrs = self.mem.read_u16(tptr + 0x08).unwrap_or(0);
                                let tc = self.mem.read_u8(tptr + 0x0A).unwrap_or(0);
                                ((attrs & 0x10) != 0, (attrs & 0x40) != 0, tc)
                            } else {
                                (false, false, 0)
                            };
                            out.push(UnityFieldInfo {
                                name: fname,
                                offset,
                                is_static,
                                is_literal,
                                type_code,
                                owner_class: cname.clone(),
                            });
                        }
                    }
                    cur = self.mem.read_u64(cur + 0x30).unwrap_or(0);
                }
            }
            depth += 1;
        }

        if self.fields_cache.len() < 4096 {
            self.fields_cache.insert(cls, out.clone());
        }
        Ok(out)
    }

    pub fn find_field(&mut self, cls: u64, name: &str, want_static: bool) -> io::Result<Option<UnityFieldInfo>> {
        let fields = self.class_fields(cls)?;
        // Exact match first, then backing field `<Name>k__BackingField`
        let backing = format!("<{name}>k__BackingField");
        let backing_il2cpp = format!("_{name}_k__BackingField");
        Ok(fields.into_iter().find(|f| {
            f.is_static == want_static
                && !f.is_literal
                && (f.name.eq_ignore_ascii_case(name)
                    || f.name.eq_ignore_ascii_case(&backing)
                    || f.name.eq_ignore_ascii_case(&backing_il2cpp))
        }))
    }

    pub fn read_static_ptr(&mut self, ci: &UnityClassInfo, field_name: &str) -> io::Result<Option<u64>> {
        if ci.static_fields_ptr < 0x10000 {
            return Ok(None);
        }
        let Some(f) = self.find_field(ci.ptr, field_name, true)? else {
            return Ok(None);
        };
        let ptr = self.mem.read_u64(ci.static_fields_ptr + (f.offset as u64))?;
        Ok(if ptr >= 0x10000 { Some(ptr) } else { None })
    }

    pub fn read_field_ptr(&mut self, obj: u64, field_name: &str) -> io::Result<Option<u64>> {
        let cls = self.object_class(obj)?;
        if cls < 0x10000 {
            return Ok(None);
        }
        let Some(f) = self.find_field(cls, field_name, false)? else {
            return Ok(None);
        };
        let ptr = self.mem.read_u64(obj + (f.offset as u64))?;
        Ok(if ptr >= 0x10000 { Some(ptr) } else { None })
    }

    pub fn read_field_bool(&mut self, obj: u64, field_name: &str) -> io::Result<Option<bool>> {
        let cls = self.object_class(obj)?;
        if cls < 0x10000 { return Ok(None); }
        let Some(f) = self.find_field(cls, field_name, false)? else { return Ok(None); };
        let v = self.mem.read_u8(obj + (f.offset as u64))?;
        Ok(Some(v != 0))
    }

    pub fn read_field_i32(&mut self, obj: u64, field_name: &str) -> io::Result<Option<i32>> {
        let cls = self.object_class(obj)?;
        if cls < 0x10000 { return Ok(None); }
        let Some(f) = self.find_field(cls, field_name, false)? else { return Ok(None); };
        Ok(Some(self.mem.read_i32(obj + (f.offset as u64))?))
    }

    pub fn read_field_u8(&mut self, obj: u64, field_name: &str) -> io::Result<Option<u8>> {
        let cls = self.object_class(obj)?;
        if cls < 0x10000 { return Ok(None); }
        let Some(f) = self.find_field(cls, field_name, false)? else { return Ok(None); };
        Ok(Some(self.mem.read_u8(obj + (f.offset as u64))?))
    }

    pub fn read_field_f32(&mut self, obj: u64, field_name: &str) -> io::Result<Option<f32>> {
        let cls = self.object_class(obj)?;
        if cls < 0x10000 { return Ok(None); }
        let Some(f) = self.find_field(cls, field_name, false)? else { return Ok(None); };
        Ok(Some(self.mem.read_f32(obj + (f.offset as u64))?))
    }

    /// Reads a managed C# `System.String` (`length: i32` at `+0x10`, UTF-16LE chars at `+0x14`).
    pub fn read_csharp_string(&self, str_ptr: u64, max_chars: usize) -> io::Result<String> {
        if str_ptr < 0x10000 {
            return Ok(String::new());
        }
        let len = self.mem.read_i32(str_ptr + 0x10)?;
        if len <= 0 || len > 512 {
            return Ok(String::new());
        }
        let n = (len as usize).min(max_chars);
        let mut raw = vec![0u8; n * 2];
        self.mem.read_bytes(str_ptr + 0x14, &mut raw)?;
        let u16s: Vec<u16> = raw
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        Ok(String::from_utf16_lossy(&u16s))
    }

    pub fn read_field_string(&mut self, obj: u64, field_name: &str) -> io::Result<Option<String>> {
        let Some(ptr) = self.read_field_ptr(obj, field_name)? else {
            return Ok(None);
        };
        let s = self.read_csharp_string(ptr, 64)?;
        if s.is_empty() { Ok(None) } else { Ok(Some(s)) }
    }

    /// Reads a Unity `Vector3` struct (`3 x f32`) and returns its Euclidean magnitude.
    pub fn read_field_vec3_mag(&mut self, obj: u64, field_name: &str) -> io::Result<Option<f32>> {
        let cls = self.object_class(obj)?;
        if cls < 0x10000 { return Ok(None); }
        let Some(f) = self.find_field(cls, field_name, false)? else { return Ok(None); };
        let base = obj + (f.offset as u64);
        let x = self.mem.read_f32(base)?;
        let y = self.mem.read_f32(base + 4)?;
        let z = self.mem.read_f32(base + 8)?;
        if x.is_finite() && y.is_finite() && z.is_finite() {
            Ok(Some((x * x + y * y + z * z).sqrt()))
        } else {
            Ok(None)
        }
    }

    /// Reads elements of a C# `System.Collections.Generic.List<T>` (`_items` at `+0x10`, `_size` at `+0x18`).
    pub fn read_list_objects(&self, list_ptr: u64, limit: usize) -> io::Result<Vec<u64>> {
        if list_ptr < 0x10000 {
            return Ok(Vec::new());
        }
        let items_arr = self.mem.read_u64(list_ptr + 0x10)?;
        let size = self.mem.read_i32(list_ptr + 0x18)?;
        if items_arr < 0x10000 || size <= 0 || size > 4096 {
            return Ok(Vec::new());
        }
        let n = (size as usize).min(limit);
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            if let Ok(elem) = self.mem.read_u64(items_arr + 0x20 + (i as u64) * 8) {
                if elem >= 0x10000 {
                    out.push(elem);
                }
            }
        }
        Ok(out)
    }

    /// Reads reference-type values from a C# `Dictionary<RefK, RefV>`.
    pub fn read_dict_values(&mut self, dict_ptr: u64, limit: usize) -> io::Result<Vec<u64>> {
        if dict_ptr < 0x10000 {
            return Ok(Vec::new());
        }
        let cls = self.object_class(dict_ptr)?;
        if cls < 0x10000 {
            return Ok(Vec::new());
        }
        let entries_off = self
            .find_field(cls, "entries", false)
            .ok()
            .flatten()
            .map(|f| f.offset as u64)
            .unwrap_or(0x18);
        let count_off = self
            .find_field(cls, "count", false)
            .ok()
            .flatten()
            .map(|f| f.offset as u64)
            .unwrap_or(0x20);

        let entries_arr = self.mem.read_u64(dict_ptr + entries_off)?;
        let count = self.mem.read_i32(dict_ptr + count_off)?;
        if entries_arr < 0x10000 || count <= 0 || count > 4096 {
            return Ok(Vec::new());
        }
        let arr_len = self.mem.read_u64(entries_arr + 0x18).unwrap_or(0) as usize;
        let max_scan = (count as usize).min(arr_len).min(2048);

        let mut out = Vec::new();
        for i in 0..max_scan {
            // Entry<RefK, RefV> layout: +0x00 hashCode(i32), +0x04 next(i32), +0x08 key(u64), +0x10 value(u64)
            let base = entries_arr + 0x20 + (i as u64) * 24;
            let Ok(hash) = self.mem.read_i32(base) else { break };
            if hash < 0 {
                continue;
            }
            if let Ok(val) = self.mem.read_u64(base + 0x10) {
                if val >= 0x10000 {
                    out.push(val);
                    if out.len() >= limit {
                        break;
                    }
                }
            }
        }
        Ok(out)
    }

    /// Reads object references from a `List<T>`, `Dictionary<K, V>`, or thin wrapper
    /// (such as Stress Level Zero's `ComponentCache<T>` wrapping `m_Cache`).
    pub fn read_collection_objects(&mut self, obj_ptr: u64, limit: usize) -> io::Result<Vec<u64>> {
        if obj_ptr < 0x10000 {
            return Ok(Vec::new());
        }
        let cname = self.object_class_name(obj_ptr).unwrap_or_default();
        if cname.starts_with("List`") {
            return self.read_list_objects(obj_ptr, limit);
        }
        if cname.starts_with("Dictionary`") {
            return self.read_dict_values(obj_ptr, limit);
        }
        // Thin cache wrapper (e.g. ComponentCache<T> -> m_Cache)
        let cls = self.object_class(obj_ptr)?;
        if cls >= 0x10000 {
            if let Ok(fields) = self.class_fields(cls) {
                for f in fields {
                    if f.is_static || f.is_literal {
                        continue;
                    }
                    if matches!(f.type_code, 0x12 | 0x15 | 0x1c) {
                        // In generic instantiations, an uninitialized field offset 0 means +0x10 (past Object header)
                        let off = if f.offset < 0x10 { 0x10u64 } else { f.offset as u64 };
                        if let Ok(inner) = self.mem.read_u64(obj_ptr + off) {
                            if inner >= 0x10000 {
                                let ic = self.object_class_name(inner).unwrap_or_default();
                                if ic.starts_with("Dictionary`") {
                                    return self.read_dict_values(inner, limit);
                                } else if ic.starts_with("List`") {
                                    return self.read_list_objects(inner, limit);
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(Vec::new())
    }

    /// Follows a chain of C# reference fields (e.g. `["CurrentPickup", "Gun"]`).
    pub fn follow_chain(&mut self, start_obj: u64, chain: &[String]) -> io::Result<Option<u64>> {
        let mut cur = start_obj;
        for step in chain {
            if cur < 0x10000 {
                return Ok(None);
            }
            let Some(next) = self.read_field_ptr(cur, step)? else {
                return Ok(None);
            };
            cur = next;
        }
        Ok(if cur >= 0x10000 { Some(cur) } else { None })
    }
}

// -----------------------------------------------------------------------------
// Minimal Zero-Dep PE64 Export Parser + Instruction Decoders
// -----------------------------------------------------------------------------

struct PeImage {
    data: Vec<u8>,
    secs: Vec<(u64, u64, usize, usize)>, // (va, vsize, raw, rsize)
    exports: HashMap<String, u64>,
}

impl PeImage {
    fn load(path: &Path) -> io::Result<Self> {
        let data = fs::read(path)?;
        if data.len() < 0x100 || &data[0..2] != b"MZ" {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "Not a PE binary"));
        }
        let pe = u32::from_le_bytes(data[0x3C..0x40].try_into().unwrap()) as usize;
        if pe + 24 >= data.len() || &data[pe..pe + 4] != b"PE\0\0" {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "Invalid PE header"));
        }
        let num_sec = u16::from_le_bytes(data[pe + 6..pe + 8].try_into().unwrap()) as usize;
        let opt_sz = u16::from_le_bytes(data[pe + 20..pe + 22].try_into().unwrap()) as usize;
        let magic = u16::from_le_bytes(data[pe + 24..pe + 26].try_into().unwrap());
        let exp_dir_off = pe + 24 + if magic == 0x20B { 112 } else { 96 };
        let exp_rva = u32::from_le_bytes(data[exp_dir_off..exp_dir_off + 4].try_into().unwrap()) as u64;

        let sec_off = pe + 24 + opt_sz;
        let mut secs = Vec::with_capacity(num_sec);
        for i in 0..num_sec {
            let o = sec_off + i * 40;
            if o + 40 > data.len() { break; }
            let vs = u32::from_le_bytes(data[o + 8..o + 12].try_into().unwrap()) as u64;
            let va = u32::from_le_bytes(data[o + 12..o + 16].try_into().unwrap()) as u64;
            let rs = u32::from_le_bytes(data[o + 16..o + 20].try_into().unwrap()) as usize;
            let rp = u32::from_le_bytes(data[o + 20..o + 24].try_into().unwrap()) as usize;
            secs.push((va, vs, rp, rs));
        }

        let mut img = Self {
            data,
            secs,
            exports: HashMap::new(),
        };

        if exp_rva > 0 {
            if let Some(eraw) = img.rva_to_raw(exp_rva) {
                if eraw + 40 <= img.data.len() {
                    let num_names = u32::from_le_bytes(img.data[eraw + 24..eraw + 28].try_into().unwrap()) as usize;
                    let fn_rva = u32::from_le_bytes(img.data[eraw + 28..eraw + 32].try_into().unwrap()) as u64;
                    let nm_rva = u32::from_le_bytes(img.data[eraw + 32..eraw + 36].try_into().unwrap()) as u64;
                    let or_rva = u32::from_le_bytes(img.data[eraw + 36..eraw + 40].try_into().unwrap()) as u64;
                    if let (Some(fn_raw), Some(nm_raw), Some(or_raw)) = (
                        img.rva_to_raw(fn_rva),
                        img.rva_to_raw(nm_rva),
                        img.rva_to_raw(or_rva),
                    ) {
                        for i in 0..num_names {
                            if nm_raw + (i + 1) * 4 > img.data.len() || or_raw + (i + 1) * 2 > img.data.len() {
                                break;
                            }
                            let nrva = u32::from_le_bytes(img.data[nm_raw + i * 4..nm_raw + i * 4 + 4].try_into().unwrap()) as u64;
                            let ord = u16::from_le_bytes(img.data[or_raw + i * 2..or_raw + i * 2 + 2].try_into().unwrap()) as usize;
                            if fn_raw + (ord + 1) * 4 > img.data.len() { continue; }
                            let frva = u32::from_le_bytes(img.data[fn_raw + ord * 4..fn_raw + ord * 4 + 4].try_into().unwrap()) as u64;
                            if let Some(nraw) = img.rva_to_raw(nrva) {
                                let end = img.data[nraw..].iter().position(|&b| b == 0).unwrap_or(0);
                                if end > 0 && end < 128 {
                                    let name = String::from_utf8_lossy(&img.data[nraw..nraw + end]).into_owned();
                                    img.exports.insert(name, frva);
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(img)
    }

    fn rva_to_raw(&self, rva: u64) -> Option<usize> {
        for &(va, vs, rp, rs) in &self.secs {
            let span = vs.max(rs as u64);
            if rva >= va && rva < va + span {
                let raw = rp + (rva - va) as usize;
                if raw < self.data.len() {
                    return Some(raw);
                }
            }
        }
        None
    }

    fn export_rva(&self, name: &str) -> Option<u64> {
        self.exports.get(name).copied()
    }

    fn read_rva(&self, rva: u64, len: usize) -> io::Result<&[u8]> {
        let raw = self
            .rva_to_raw(rva)
            .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "RVA out of bounds"))?;
        let end = (raw + len).min(self.data.len());
        Ok(&self.data[raw..end])
    }

    fn follow_jmp(&self, mut rva: u64) -> u64 {
        for _ in 0..4 {
            let Ok(b) = self.read_rva(rva, 5) else { break };
            if b.len() >= 5 && b[0] == 0xE9 {
                let disp = i32::from_le_bytes(b[1..5].try_into().unwrap()) as i64;
                let next = (rva as i64) + 5 + disp;
                if next > 0 {
                    rva = next as u64;
                    continue;
                }
            }
            break;
        }
        rva
    }
}

fn find_mapped_dll(maps: &str, needle_lower: &str) -> Option<(u64, String)> {
    let mut best_base: Option<u64> = None;
    let mut best_path: Option<String> = None;
    for line in maps.lines() {
        let lower = line.to_ascii_lowercase();
        if !lower.contains(needle_lower) {
            continue;
        }
        let range = line.split_whitespace().next()?;
        let start_hex = range.split('-').next()?;
        let start = u64::from_str_radix(start_hex, 16).ok()?;
        // Preserve spaces in Steam folder paths (everything after the 5th column)
        let path_part = extract_maps_pathname(line)?;
        if best_base.is_none() || start < best_base.unwrap() {
            best_base = Some(start);
            best_path = Some(path_part.to_string());
        }
    }
    Some((best_base?, best_path?))
}

fn extract_maps_pathname(line: &str) -> Option<&str> {
    let mut rest = line;
    for _ in 0..5 {
        rest = rest.trim_start();
        let ws = rest.find(char::is_whitespace)?;
        rest = &rest[ws..];
    }
    let trimmed = rest.trim();
    if trimmed.is_empty() { None } else { Some(trimmed) }
}

fn parse_first_rip_mov(base_rva: u64, bytes: &[u8], opcode: &[u8]) -> Option<u64> {
    if bytes.len() < opcode.len() + 4 {
        return None;
    }
    for i in 0..=(bytes.len() - opcode.len() - 4) {
        if &bytes[i..i + opcode.len()] == opcode {
            let disp = i32::from_le_bytes(bytes[i + opcode.len()..i + opcode.len() + 4].try_into().unwrap()) as i64;
            let target = (base_rva as i64) + (i as i64) + (opcode.len() as i64 + 4) + disp;
            if target > 0 {
                return Some(target as u64);
            }
        }
    }
    None
}

fn parse_il2cpp_assemblies_rvas(pe: &PeImage, dga_rva: u64) -> Option<(u64, u64)> {
    let bytes = pe.read_rva(dga_rva, 64).ok()?;
    // Variant A (Unity 2021–2023+): inline `48 8b 05 <end>` + `48 2b 05 <begin>`
    if let (Some(end_rva), Some(begin_rva)) = (
        parse_first_rip_mov(dga_rva, bytes, &[0x48, 0x8B, 0x05]),
        parse_first_rip_mov(dga_rva, bytes, &[0x48, 0x2B, 0x05]),
    ) {
        return Some((end_rva, begin_rva));
    }
    // Variant B (Unity 2018–2020): `e8 <call GetAllAssemblies>` returning `lea rax, [rip + &s_Assemblies]`
    for i in 0..bytes.len().saturating_sub(5) {
        if bytes[i] == 0xE8 {
            let disp = i32::from_le_bytes(bytes[i + 1..i + 5].try_into().unwrap()) as i64;
            let callee = (dga_rva as i64) + (i as i64) + 5 + disp;
            if callee > 0 {
                let target = pe.follow_jmp(callee as u64);
                if let Ok(cb) = pe.read_rva(target, 32) {
                    if let Some(vec_rva) = parse_first_rip_mov(target, cb, &[0x48, 0x8D, 0x05]) {
                        // std::vector<Il2CppAssembly*>: [0]=begin, [8]=end
                        return Some((vec_rva + 8, vec_rva));
                    }
                }
            }
        }
    }
    None
}

fn parse_il2cpp_image_type_start(bytes: &[u8]) -> Option<(u64, bool)> {
    // Unity 2018–2020: `8b 49 <off>` -> direct u32 typeStart at image + off
    if bytes.len() >= 3 && bytes[0] == 0x8B && bytes[1] == 0x49 {
        return Some((bytes[2] as u64, false));
    }
    // Unity 2021–2023+: `48 8b 41 <off>` -> indirect handle pointer at image + off
    if bytes.len() >= 4 && bytes[0] == 0x48 && bytes[1] == 0x8B && bytes[2] == 0x41 {
        return Some((bytes[3] as u64, true));
    }
    None
}

fn parse_mov_eax_rcx_disp(bytes: &[u8]) -> Option<u64> {
    // `8b 41 <u8>`  OR  `8b 81 <u32>`
    if bytes.len() >= 3 && bytes[0] == 0x8B && bytes[1] == 0x41 {
        return Some(bytes[2] as u64);
    }
    if bytes.len() >= 6 && bytes[0] == 0x8B && bytes[1] == 0x81 {
        return Some(u32::from_le_bytes(bytes[2..6].try_into().unwrap()) as u64);
    }
    None
}

fn parse_il2cpp_type_table_rva(pe: &PeImage, igc_rva: u64) -> Option<u64> {
    let b1 = pe.read_rva(igc_rva, 72).ok()?;
    if let Some(rva) = find_table_load(igc_rva, b1) {
        return Some(rva);
    }
    // Follow any tail E9 jmp (Unity 2018.4 jumps at byte 5; Unity 2022.3 jumps around byte 30)
    for j1_pos in 0..b1.len().saturating_sub(5) {
        if b1[j1_pos] != 0xE9 {
            continue;
        }
        let disp = i32::from_le_bytes(b1[j1_pos + 1..j1_pos + 5].try_into().unwrap()) as i64;
        let t1_i = (igc_rva as i64) + (j1_pos as i64) + 5 + disp;
        if t1_i <= 0 {
            continue;
        }
        let t1 = pe.follow_jmp(t1_i as u64);
        let Ok(b2) = pe.read_rva(t1, 128) else { continue };
        if let Some(rva) = find_table_load(t1, b2) {
            return Some(rva);
        }
        if let Some(j2_pos) = b2.iter().position(|&b| b == 0xE9) {
            if j2_pos + 5 <= b2.len() {
                let d2 = i32::from_le_bytes(b2[j2_pos + 1..j2_pos + 5].try_into().unwrap()) as i64;
                let t2_i = (t1 as i64) + (j2_pos as i64) + 5 + d2;
                if t2_i > 0 {
                    let t2 = pe.follow_jmp(t2_i as u64);
                    if let Ok(b3) = pe.read_rva(t2, 128) {
                        if let Some(rva) = find_table_load(t2, b3) {
                            return Some(rva);
                        }
                    }
                }
            }
        }
    }
    None
}

fn find_table_load(base_rva: u64, bytes: &[u8]) -> Option<u64> {
    // Pattern: `48 8b 05 <disp32>` followed by array indexing (`48 8d 34`, `48 8b 04`, `48 8d 04`, `48 83 3c`)
    for i in 0..bytes.len().saturating_sub(10) {
        if bytes[i] == 0x48 && bytes[i + 1] == 0x8B && bytes[i + 2] == 0x05 {
            let next = &bytes[i + 7..i + 10];
            if next == [0x48, 0x8D, 0x34]
                || next == [0x48, 0x8B, 0x04]
                || next == [0x48, 0x8D, 0x04]
                || next == [0x48, 0x83, 0x3C]
            {
                let disp = i32::from_le_bytes(bytes[i + 3..i + 7].try_into().unwrap()) as i64;
                let target = (base_rva as i64) + (i as i64) + 7 + disp;
                if target > 0 {
                    return Some(target as u64);
                }
            }
        }
    }
    None
}

fn parse_mov_rax_rcx_disp(bytes: &[u8]) -> Option<u64> {
    // 48 8b 41 <u8>  OR  48 8b 81 <u32>
    if bytes.len() >= 4 && bytes[0] == 0x48 && bytes[1] == 0x8B && bytes[2] == 0x41 {
        return Some(bytes[3] as u64);
    }
    if bytes.len() >= 7 && bytes[0] == 0x48 && bytes[1] == 0x8B && bytes[2] == 0x81 {
        return Some(u32::from_le_bytes(bytes[3..7].try_into().unwrap()) as u64);
    }
    None
}

fn parse_movzx_eax_rcx_disp(bytes: &[u8]) -> Option<u64> {
    // 0f b7 81 <u32>
    if bytes.len() >= 7 && bytes[0] == 0x0F && bytes[1] == 0xB7 && bytes[2] == 0x81 {
        return Some(u32::from_le_bytes(bytes[3..7].try_into().unwrap()) as u64);
    }
    None
}

fn parse_il2cpp_fields_off(bytes: &[u8]) -> Option<u64> {
    // Look for `48 8b 83 <u32>` inside il2cpp_class_get_fields
    for i in 0..bytes.len().saturating_sub(7) {
        if bytes[i] == 0x48 && bytes[i + 1] == 0x8B && bytes[i + 2] == 0x83 {
            let off = u32::from_le_bytes(bytes[i + 3..i + 7].try_into().unwrap()) as u64;
            if (0x40..=0x200).contains(&off) {
                return Some(off);
            }
        }
    }
    None
}
