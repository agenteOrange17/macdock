// App Nap, como en Mac: con bateria, las apps abiertas que no estas usando se ponen en "modo eficiencia"
// de Windows (gastan menos procesador y bateria). Nunca a la app que usas, ni a las que estan sonando
// (musica, llamadas), ni a juegos. Al conectar el cargador, al apagarlo o al cerrar MacDock, todo regresa normal.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::System::Threading::{OpenProcess, ProcessPowerThrottling, SetProcessInformation, PROCESS_POWER_THROTTLING_STATE, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION};
use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

use crate::{sysctl, sysinfo, util, winlist};

const NEVER: [&str; 26] = [
    "explorer.exe", "macdock.exe", "macdock-rust.exe", "spotify.exe", "obs64.exe", "obs32.exe", "zoom.exe", "teams.exe", "ms-teams.exe",
    "discord.exe", "vlc.exe", "wmplayer.exe", "music.ui.exe", "audacity.exe", "steam.exe", "steamwebhelper.exe", "windowsterminal.exe",
    "openconsole.exe", "conhost.exe", "cmd.exe", "powershell.exe", "pwsh.exe", "taskmgr.exe", "dwm.exe", "whatsapp.exe", "vmmem.exe",
];

thread_local! {
    static NAPPED: RefCell<HashMap<u32, String>> = RefCell::new(HashMap::new());
}

fn set_eco(pid: u32, on: bool) -> bool {
    unsafe {
        let h = OpenProcess(PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return false;
        }
        let st = PROCESS_POWER_THROTTLING_STATE { Version: 1, ControlMask: 1, StateMask: on as u32 };
        let ok = SetProcessInformation(h, ProcessPowerThrottling, &st as *const _ as *const _, std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32) != 0;
        CloseHandle(h);
        ok
    }
}

/// todo regresa normal
pub fn restore_all() {
    let list: Vec<u32> = NAPPED.with(|n| n.borrow_mut().drain().map(|(p, _)| p).collect());
    for p in list {
        set_eco(p, false);
    }
}

/// cada 30 segundos (lo llama el dock). `paused`: hay un juego a pantalla completa
pub fn tick(paused: bool) {
    let on_battery = sysinfo::battery().map(|b| !b.plugged).unwrap_or(false);
    if !util::setting("app_nap", true) || !on_battery || paused {
        restore_all();
        return;
    }
    let fg = unsafe { GetForegroundWindow() };
    let fg_pid = util::window_pid(fg);
    let fg_path = util::process_path(fg_pid).to_lowercase();
    let sounding = sysctl::audible_pids();
    let sounding_paths: HashSet<String> = sounding.iter().map(|p| util::process_path(*p).to_lowercase()).collect();
    // las apps con ventana (las del dock) que no estas usando
    let mut targets: HashMap<String, Vec<u32>> = HashMap::new();
    for w in winlist::app_windows() {
        let file = std::path::Path::new(&w.exe).file_name().map(|f| f.to_string_lossy().to_lowercase()).unwrap_or_default();
        if NEVER.contains(&file.as_str()) || w.exe == fg_path || sounding_paths.contains(&w.exe) || winlist::is_game_path(&w.exe) {
            continue;
        }
        targets.entry(w.exe.clone()).or_default();
    }
    // todos los procesos de esas apps (los navegadores tienen muchos)
    let mut keep: HashMap<u32, String> = HashMap::new();
    for g in crate::procs::Sampler::new().sample() {
        let p = g.path.to_lowercase();
        if targets.contains_key(&p) {
            for pid in g.pids {
                if !sounding.contains(&pid) && pid != fg_pid {
                    keep.insert(pid, p.clone());
                }
            }
        }
    }
    NAPPED.with(|n| {
        let mut n = n.borrow_mut();
        // las que ya no deben estar dormidas (las abriste, empezaron a sonar...)
        let wake: Vec<u32> = n.keys().filter(|p| !keep.contains_key(p)).copied().collect();
        for p in wake {
            set_eco(p, false);
            n.remove(&p);
        }
        for (p, path) in keep {
            if !n.contains_key(&p) && set_eco(p, true) {
                n.insert(p, path);
            }
        }
    });
}
