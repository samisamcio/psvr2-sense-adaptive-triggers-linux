#![allow(dead_code)]
//! Linux read-only external process memory reader via `process_vm_readv`.
//! Zero external dependencies, zero DLL injection, works seamlessly on Proton/Wine processes.

use std::ffi::c_void;
use std::fs;
use std::io;

#[repr(C)]
struct IoVec {
    iov_base: *mut c_void,
    iov_len: usize,
}

unsafe extern "C" {
    fn process_vm_readv(
        pid: i32,
        local_iov: *const IoVec,
        liovcnt: usize,
        remote_iov: *const IoVec,
        riovcnt: usize,
        flags: usize,
    ) -> isize;
}

#[derive(Debug, Clone)]
pub struct ProcMem {
    pub pid: i32,
    pub exe_name: String,
    pub module_base: u64,
    pub module_size: u64,
}

impl ProcMem {
    /// Finds a running Linux/Proton process whose `/proc/<pid>/cmdline` contains `needle`
    /// (case-insensitive) and locates its main PE module base address in `/proc/<pid>/maps`.
    pub fn attach_by_name(needle: &str) -> io::Result<Self> {
        let needle_lower = needle.to_ascii_lowercase();
        let pid = find_pid_by_cmdline(&needle_lower).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("No running process matching '{needle}' found in /proc"),
            )
        })?;

        let (base, size) = find_module_base(pid, &needle_lower)
            .or_else(|| probe_default_pe_base(pid))
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    format!(
                        "Process pid={pid} found, but module '{needle}' not mapped in /proc/{pid}/maps"
                    ),
                )
            })?;

        let pm = Self {
            pid,
            exe_name: needle.to_string(),
            module_base: base,
            module_size: size,
        };

        // Sanity-check read permission + PE 'MZ' header
        let magic = pm.read_u16(base).map_err(|e| {
            if e.raw_os_error() == Some(1) {
                io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!(
                        "EPERM reading pid={pid}. Grant read-only ptrace capability once:\n  sudo setcap cap_sys_ptrace=ep <binary>"
                    ),
                )
            } else {
                e
            }
        })?;
        if magic != 0x5A4D {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "Expected PE 'MZ' (0x5A4D) at module base 0x{base:x}, got 0x{magic:04x}"
                ),
            ));
        }

        Ok(pm)
    }

    pub fn is_alive(&self) -> bool {
        fs::metadata(format!("/proc/{}/stat", self.pid)).is_ok()
    }

    pub fn read_bytes(&self, remote_addr: u64, buf: &mut [u8]) -> io::Result<()> {
        if remote_addr < 0x10000 || buf.is_empty() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid remote address"));
        }
        let local = IoVec {
            iov_base: buf.as_mut_ptr() as *mut c_void,
            iov_len: buf.len(),
        };
        let remote = IoVec {
            iov_base: remote_addr as usize as *mut c_void,
            iov_len: buf.len(),
        };
        let n = unsafe { process_vm_readv(self.pid, &local, 1, &remote, 1, 0) };
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        if (n as usize) != buf.len() {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                format!("short process_vm_readv at 0x{remote_addr:x}: {n}/{}", buf.len()),
            ));
        }
        Ok(())
    }

    pub fn read_u8(&self, addr: u64) -> io::Result<u8> {
        let mut b = [0u8; 1];
        self.read_bytes(addr, &mut b)?;
        Ok(b[0])
    }

    pub fn read_u16(&self, addr: u64) -> io::Result<u16> {
        let mut b = [0u8; 2];
        self.read_bytes(addr, &mut b)?;
        Ok(u16::from_le_bytes(b))
    }

    pub fn read_u32(&self, addr: u64) -> io::Result<u32> {
        let mut b = [0u8; 4];
        self.read_bytes(addr, &mut b)?;
        Ok(u32::from_le_bytes(b))
    }

    pub fn read_i32(&self, addr: u64) -> io::Result<i32> {
        let mut b = [0u8; 4];
        self.read_bytes(addr, &mut b)?;
        Ok(i32::from_le_bytes(b))
    }

    pub fn read_u64(&self, addr: u64) -> io::Result<u64> {
        let mut b = [0u8; 8];
        self.read_bytes(addr, &mut b)?;
        Ok(u64::from_le_bytes(b))
    }

    pub fn read_f32(&self, addr: u64) -> io::Result<f32> {
        let mut b = [0u8; 4];
        self.read_bytes(addr, &mut b)?;
        Ok(f32::from_le_bytes(b))
    }

    pub fn read_cstr(&self, addr: u64, max_len: usize) -> io::Result<String> {
        let mut buf = vec![0u8; max_len];
        let _ = self.read_bytes(addr, &mut buf)?;
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Ok(String::from_utf8_lossy(&buf[..end]).into_owned())
    }
}

fn find_pid_by_cmdline(needle_lower: &str) -> Option<i32> {
    let entries = fs::read_dir("/proc").ok()?;
    let mut fallback_pid: Option<i32> = None;

    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else { continue };
        let Ok(pid) = name_str.parse::<i32>() else { continue };
        let Ok(raw) = fs::read(format!("/proc/{pid}/cmdline")) else { continue };
        if raw.is_empty() {
            continue;
        }
        // Match argv[0] only so Proton's `steam.exe <path/to/Game.exe>` wrapper never matches!
        let argv0_bytes = raw.split(|&b| b == 0).next().unwrap_or(&raw);
        let argv0 = String::from_utf8_lossy(argv0_bytes).to_ascii_lowercase();
        let argv0_base = argv0
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(&argv0);

        if !argv0_base.contains(needle_lower)
            || argv0_base.contains("steam.exe")
            || argv0_base.contains("unitycrashhandler")
            || argv0_base.contains("psvr2-memwatch")
            || argv0_base.contains("wineboot")
            || argv0_base.contains("wineserver")
            || argv0_base.contains("reaper")
            || argv0_base.contains("pressure-vessel")
        {
            continue;
        }

        // Strongly prefer the PID that actually has the .exe mapped in /proc/<pid>/maps
        if find_module_base(pid, needle_lower).is_some() {
            return Some(pid);
        }
        if fallback_pid.is_none() && probe_default_pe_base(pid).is_some() {
            fallback_pid = Some(pid);
        }
    }
    fallback_pid
}

fn probe_default_pe_base(pid: i32) -> Option<(u64, u64)> {
    let maps = fs::read_to_string(format!("/proc/{pid}/maps")).ok()?;
    for line in maps.lines() {
        let Some(range) = line.split_whitespace().next() else { continue };
        let mut parts = range.split('-');
        let (Some(s_hex), Some(e_hex)) = (parts.next(), parts.next()) else { continue };
        let (Ok(start), Ok(end)) = (u64::from_str_radix(s_hex, 16), u64::from_str_radix(e_hex, 16)) else {
            continue;
        };
        if start == 0x14000_0000 {
            return Some((start, end.saturating_sub(start)));
        }
    }
    None
}

fn find_module_base(pid: i32, needle_lower: &str) -> Option<(u64, u64)> {
    let maps = fs::read_to_string(format!("/proc/{pid}/maps")).ok()?;
    let mut min_start: Option<u64> = None;
    let mut max_end: u64 = 0;

    for line in maps.lines() {
        let lower = line.to_ascii_lowercase();
        if !lower.contains(needle_lower) {
            continue;
        }
        let Some(range) = line.split_whitespace().next() else { continue };
        let mut parts = range.split('-');
        let (Some(s_hex), Some(e_hex)) = (parts.next(), parts.next()) else { continue };
        let (Ok(start), Ok(end)) = (u64::from_str_radix(s_hex, 16), u64::from_str_radix(e_hex, 16)) else {
            continue;
        };
        if min_start.is_none() || start < min_start.unwrap() {
            min_start = Some(start);
        }
        if end > max_end {
            max_end = end;
        }
    }

    min_start.map(|s| (s, max_end.saturating_sub(s)))
}
