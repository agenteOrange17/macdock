// Cuanto gasta cada programa (memoria y procesador). Lo usan el Monitor de Actividad y el aviso de apps pesadas.

use std::collections::HashMap;
use std::time::Instant;

use windows_sys::Win32::Foundation::{CloseHandle, FILETIME};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::{GetProcessTimes, GetSystemTimes, OpenProcess, TerminateProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE};

use crate::util::{from_wide, process_path};

pub struct Group {
    pub key: String,
    pub name: String,
    pub path: String,
    pub pids: Vec<u32>,
    pub mem: u64,
    pub cpu: f32, // 0..100 de toda la compu
}

pub struct Sampler {
    last: HashMap<u32, u64>, // tiempo de procesador usado por cada proceso
    last_at: Option<Instant>,
    sys_last: Option<(u64, u64)>, // (ocupado, total)
    pub cpu_total: f32,
    names: HashMap<String, String>,
    ncpu: f32,
}

fn ft(f: FILETIME) -> u64 {
    ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64
}

// programas de Windows que nunca se deben cerrar
pub const CRITICAL: [&str; 14] = [
    "system", "registry", "smss.exe", "csrss.exe", "wininit.exe", "winlogon.exe", "services.exe", "lsass.exe", "svchost.exe", "dwm.exe",
    "fontdrvhost.exe", "memory compression", "secure system", "lsaiso.exe",
];

impl Sampler {
    pub fn new() -> Sampler {
        let ncpu = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1) as f32;
        Sampler { last: HashMap::new(), last_at: None, sys_last: None, cpu_total: 0.0, names: HashMap::new(), ncpu }
    }

    pub fn sample(&mut self) -> Vec<Group> {
        let now = Instant::now();
        let elapsed = self.last_at.map(|t| now.duration_since(t).as_secs_f64()).unwrap_or(0.0);
        let mut groups: HashMap<String, Group> = HashMap::new();
        let mut seen = HashMap::new();
        unsafe {
            // procesador de toda la compu
            let (mut idle, mut kern, mut user) = (std::mem::zeroed(), std::mem::zeroed(), std::mem::zeroed());
            if GetSystemTimes(&mut idle, &mut kern, &mut user) != 0 {
                let total = ft(kern) + ft(user);
                let busy = total - ft(idle);
                if let Some((b0, t0)) = self.sys_last {
                    let dt = total.saturating_sub(t0);
                    if dt > 0 {
                        self.cpu_total = (busy.saturating_sub(b0) as f32 / dt as f32 * 100.0).clamp(0.0, 100.0);
                    }
                }
                self.sys_last = Some((busy, total));
            }
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap.is_null() || snap as isize == -1 {
                return Vec::new();
            }
            let mut e: PROCESSENTRY32W = std::mem::zeroed();
            e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            if Process32FirstW(snap, &mut e) != 0 {
                loop {
                    let pid = e.th32ProcessID;
                    let exe = from_wide(&e.szExeFile);
                    if pid != 0 {
                        let mut mem = 0u64;
                        let mut cpu_time = 0u64;
                        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
                        if !h.is_null() {
                            let mut pmc: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
                            pmc.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
                            if K32GetProcessMemoryInfo(h, &mut pmc, pmc.cb) != 0 {
                                mem = pmc.WorkingSetSize as u64;
                            }
                            let (mut c, mut x, mut k, mut u) = (std::mem::zeroed(), std::mem::zeroed(), std::mem::zeroed(), std::mem::zeroed());
                            if GetProcessTimes(h, &mut c, &mut x, &mut k, &mut u) != 0 {
                                cpu_time = ft(k) + ft(u);
                            }
                            CloseHandle(h);
                        }
                        let mut cpu = 0.0f32;
                        if elapsed > 0.0 {
                            if let Some(&prev) = self.last.get(&pid) {
                                // de 100 ns a segundos, repartido entre todos los nucleos
                                let used = cpu_time.saturating_sub(prev) as f64 / 10_000_000.0;
                                cpu = (used / elapsed / self.ncpu as f64 * 100.0) as f32;
                            }
                        }
                        seen.insert(pid, cpu_time);
                        let path = process_path(pid);
                        let key = if path.is_empty() { exe.to_lowercase() } else { path.to_lowercase() };
                        let g = groups.entry(key.clone()).or_insert_with(|| {
                            let name = if path.is_empty() {
                                exe.trim_end_matches(".exe").to_string()
                            } else {
                                crate::sysinfo::app_name(&path, &mut self.names)
                            };
                            Group { key, name, path: path.clone(), pids: Vec::new(), mem: 0, cpu: 0.0 }
                        });
                        g.pids.push(pid);
                        g.mem += mem;
                        g.cpu += cpu;
                    }
                    if Process32NextW(snap, &mut e) == 0 {
                        break;
                    }
                }
            }
            CloseHandle(snap);
        }
        self.last = seen;
        self.last_at = Some(now);
        groups.into_values().map(|mut g| { g.cpu = g.cpu.clamp(0.0, 100.0); g }).collect()
    }
}

/// (usada, total) en bytes
pub fn memory() -> (u64, u64) {
    unsafe {
        let mut m: MEMORYSTATUSEX = std::mem::zeroed();
        m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        if GlobalMemoryStatusEx(&mut m) == 0 {
            return (0, 0);
        }
        (m.ullTotalPhys - m.ullAvailPhys, m.ullTotalPhys)
    }
}

/// memoria de un solo proceso (para ver cada proceso de una app)
pub fn pid_mem(pid: u32) -> u64 {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return 0;
        }
        let mut pmc: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
        pmc.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        let m = if K32GetProcessMemoryInfo(h, &mut pmc, pmc.cb) != 0 { pmc.WorkingSetSize as u64 } else { 0 };
        CloseHandle(h);
        m
    }
}

pub fn is_critical(g: &Group) -> bool {
    let exe = std::path::Path::new(&g.key).file_name().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
    g.pids.iter().any(|&p| p <= 4 || p == crate::util::my_pid()) || CRITICAL.contains(&exe.as_str()) || exe == "explorer.exe"
}

pub fn kill(pids: &[u32]) {
    unsafe {
        for &p in pids {
            let h = OpenProcess(PROCESS_TERMINATE, 0, p);
            if !h.is_null() {
                TerminateProcess(h, 1);
                CloseHandle(h);
            }
        }
    }
}

pub fn fmt_bytes(b: u64) -> String {
    let mb = b as f64 / (1024.0 * 1024.0);
    if mb >= 1024.0 { format!("{:.1} GB", mb / 1024.0) } else { format!("{:.0} MB", mb) }
}
