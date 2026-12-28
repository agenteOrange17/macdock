// Modo juego: mientras juegas (un juego a pantalla completa), el juego va primero (mas prioridad)
// y, si estas conectado a la corriente, la compu usa el plan de energia de alto rendimiento.
// Al salir del juego todo regresa como estaba. Si MacDock se cerro de golpe a media partida,
// al abrir otra vez regresa el plan de energia que tenias (lo deja anotado en un archivo).

use std::cell::RefCell;

use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::{CloseHandle, LocalFree};
use windows_sys::Win32::System::Power::{PowerGetActiveScheme, PowerSetActiveScheme};
use windows_sys::Win32::System::Threading::{OpenProcess, SetPriorityClass, ABOVE_NORMAL_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS, PROCESS_SET_INFORMATION};

use crate::{sysinfo, util};

const HIGH_PERF: GUID = GUID { data1: 0x8c5e7fda, data2: 0xe8bf, data3: 0x4a96, data4: [0x9a, 0x85, 0xa6, 0xe2, 0x3a, 0x8c, 0x63, 0x5c] };

struct Gm {
    pid: u32,
    saved_plan: Option<GUID>,
}

thread_local! {
    static GM: RefCell<Gm> = const { RefCell::new(Gm { pid: 0, saved_plan: None }) };
}

fn plan_file() -> std::path::PathBuf {
    util::data_dir().join("plan-energia-antes-del-juego.txt")
}

fn guid_to_hex(g: &GUID) -> String {
    format!("{:08x}-{:04x}-{:04x}-{}", g.data1, g.data2, g.data3, g.data4.iter().map(|b| format!("{:02x}", b)).collect::<String>())
}

fn hex_to_guid(s: &str) -> Option<GUID> {
    let p: Vec<&str> = s.trim().split('-').collect();
    if p.len() != 4 || p[3].len() != 16 {
        return None;
    }
    let mut d4 = [0u8; 8];
    for (i, b) in d4.iter_mut().enumerate() {
        *b = u8::from_str_radix(&p[3][i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(GUID { data1: u32::from_str_radix(p[0], 16).ok()?, data2: u16::from_str_radix(p[1], 16).ok()?, data3: u16::from_str_radix(p[2], 16).ok()?, data4: d4 })
}

fn active_plan() -> Option<GUID> {
    unsafe {
        let mut p: *mut GUID = std::ptr::null_mut();
        if PowerGetActiveScheme(std::ptr::null_mut(), &mut p) != 0 || p.is_null() {
            return None;
        }
        let g = *p;
        LocalFree(p as *mut _);
        Some(g)
    }
}

fn same(a: &GUID, b: &GUID) -> bool {
    a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
}

fn set_priority(pid: u32, above: bool) {
    unsafe {
        let h = OpenProcess(PROCESS_SET_INFORMATION, 0, pid);
        if !h.is_null() {
            SetPriorityClass(h, if above { ABOVE_NORMAL_PRIORITY_CLASS } else { NORMAL_PRIORITY_CLASS });
            CloseHandle(h);
        }
    }
}

/// al abrir MacDock: si quedo un plan de energia de un juego anterior, se regresa
pub fn fix_leftover() {
    if let Ok(s) = std::fs::read_to_string(plan_file()) {
        if let Some(g) = hex_to_guid(&s) {
            unsafe { PowerSetActiveScheme(std::ptr::null_mut(), &g) };
        }
        let _ = std::fs::remove_file(plan_file());
    }
}

/// empezo un juego (o algo a pantalla completa de una carpeta de juegos)
pub fn boost(pid: u32) {
    if !util::setting("modo_juego", true) || pid == 0 {
        return;
    }
    let already = GM.with(|g| g.borrow().pid == pid);
    if already {
        return;
    }
    unboost();
    set_priority(pid, true);
    // alto rendimiento solo con cargador (o en compu de escritorio): con bateria se gastaria muy rapido
    let plugged = sysinfo::battery().map(|b| b.plugged).unwrap_or(true);
    let mut saved = None;
    if plugged {
        if let Some(cur) = active_plan() {
            if !same(&cur, &HIGH_PERF) && unsafe { PowerSetActiveScheme(std::ptr::null_mut(), &HIGH_PERF) } == 0 {
                let _ = std::fs::create_dir_all(util::data_dir());
                let _ = std::fs::write(plan_file(), guid_to_hex(&cur));
                saved = Some(cur);
            }
        }
    }
    GM.with(|g| {
        let mut g = g.borrow_mut();
        g.pid = pid;
        g.saved_plan = saved;
    });
}

/// se acabo el juego (o cambiaste a otra ventana): todo como estaba
pub fn unboost() {
    let (pid, plan) = GM.with(|g| {
        let mut g = g.borrow_mut();
        let r = (g.pid, g.saved_plan.take());
        g.pid = 0;
        r
    });
    if pid != 0 {
        set_priority(pid, false);
    }
    if let Some(p) = plan {
        unsafe { PowerSetActiveScheme(std::ptr::null_mut(), &p) };
        let _ = std::fs::remove_file(plan_file());
    }
}
