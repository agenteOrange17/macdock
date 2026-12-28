// Modo juego: mientras juegas (un juego a pantalla completa), el juego va primero (mas prioridad)
// y, si estas conectado a la corriente, la compu usa el plan de energia de alto rendimiento.
// Ademas, "turbo": las apps que dejaste abiertas de fondo se ponen en modo eficiencia (menos procesador)
// y sueltan la memoria que no estan usando, para que el juego la tenga. Nunca se tocan las que suenan
// (musica, llamadas), los launchers (Riot, Steam, Battle.net...), los programas de teclado/mouse ni Windows.
// Y si lo activaste en la ventana de Servicios, se pausan cosas de Windows de fondo (busqueda,
// actualizaciones, descargas) y regresan solas un rato despues de que terminas.
// Al salir del juego todo regresa como estaba. Si MacDock se cerro de golpe a media partida,
// al abrir otra vez regresa todo (lo deja anotado en archivos).

use std::cell::RefCell;

use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::{CloseHandle, LocalFree};
use windows_sys::Win32::System::Power::{PowerGetActiveScheme, PowerSetActiveScheme};
use windows_sys::Win32::System::ProcessStatus::K32EmptyWorkingSet;
use windows_sys::Win32::System::Services::{
    CloseServiceHandle, ControlService, OpenSCManagerW, OpenServiceW, QueryServiceStatus, StartServiceW, SERVICE_CONTROL_STOP, SERVICE_STATUS,
};
use windows_sys::Win32::System::Threading::{
    GetPriorityClass, OpenProcess, ProcessPowerThrottling, SetPriorityClass, SetProcessInformation, ABOVE_NORMAL_PRIORITY_CLASS,
    BELOW_NORMAL_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS, PROCESS_POWER_THROTTLING_STATE, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION,
    PROCESS_SET_QUOTA,
};

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use crate::{sysctl, sysinfo, util};

const HIGH_PERF: GUID = GUID { data1: 0x8c5e7fda, data2: 0xe8bf, data3: 0x4a96, data4: [0x9a, 0x85, 0xa6, 0xe2, 0x3a, 0x8c, 0x63, 0x5c] };

/// cosas de Windows que se pueden pausar mientras juegas (regresan solas despues). Los permisos para
/// pausarlas sin preguntar se dan una sola vez desde la ventana de Servicios.
pub const PAUSE_SERVICES: &[&str] = &["WSearch", "SysMain", "wuauserv", "UsoSvc", "BITS", "DoSvc", "DiagTrack", "WerSvc"];

/// programas que nunca se frenan mientras juegas: los que suenan o te hablan (llamadas, musica, grabar),
/// los launchers que el juego necesita, y los de teclado/mouse/luces (macros)
const KEEP: &[&str] = &[
    "explorer.exe", "macdock.exe", "macdock-rust.exe", "dwm.exe", "taskmgr.exe", "conhost.exe", "openconsole.exe",
    // voz, musica, grabar
    "discord.exe", "spotify.exe", "teams.exe", "ms-teams.exe", "zoom.exe", "whatsapp.exe", "telegram.exe", "skype.exe", "obs64.exe", "obs32.exe",
    "streamlabs obs.exe", "medal.exe", "overwolf.exe", "vlc.exe", "music.ui.exe", "wmplayer.exe", "audacity.exe", "voicemeeter.exe", "voicemeeterpro.exe",
    // launchers y anti-trampas
    "steam.exe", "steamwebhelper.exe", "steamservice.exe", "riotclientservices.exe", "riotclientux.exe", "riotclientuxrender.exe", "riotclientcrashhandler.exe",
    "leagueclient.exe", "leagueclientux.exe", "leagueclientuxrender.exe", "vgtray.exe", "vgc.exe", "battle.net.exe", "agent.exe", "blizzard error.exe",
    "epicgameslauncher.exe", "epicwebhelper.exe", "eadesktop.exe", "eabackgroundservice.exe", "ealocalhostsvc.exe", "upc.exe", "ubisoftconnect.exe",
    "ubisoftgamelauncher.exe", "galaxyclient.exe", "rockstarservice.exe", "launcher.exe", "socialclubhelper.exe", "easyanticheat.exe",
    "easyanticheat_eos.exe", "beservice.exe", "faceit.exe", "faceitclient.exe", "gamebar.exe", "gamebarftserver.exe", "xboxpcapp.exe",
    // teclado, mouse, audifonos, luces, graficas
    "icue.exe", "lghub.exe", "lghub_agent.exe", "lghub_updater.exe", "razer synapse 3.exe", "razercentralservice.exe", "rzsynapse.exe", "steelseriesgg.exe",
    "steelseriesengine.exe", "armourycrate.exe", "nvcontainer.exe", "nvidia share.exe", "nvidia overlay.exe", "radeonsoftware.exe", "amdrsserv.exe",
    "amdrssrcext.exe", "msiafterburner.exe", "rtss.exe",
];

/// partes de Windows que usan otras apps por dentro (WhatsApp, Widgets, Teams...): cerrarlas romperia esas apps,
/// asi que solo se pueden frenar
pub const CANT_CLOSE: &[&str] = &["msedgewebview2.exe", "applicationframehost.exe", "runtimebroker.exe", "dllhost.exe"];

/// cambiaste algo en "Turbo al jugar" con el juego abierto: se aplica de una vez (no hasta la proxima partida)
pub fn apply_now() {
    let pid = GM.with(|g| g.try_borrow().map(|g| g.pid).unwrap_or(0));
    if pid == 0 {
        return;
    }
    close_chosen(pid);
    calm_background(); // las que pasaste a "Normal" regresan, las que pasaste a "Frenar" se frenan
}

/// ¿este programa nunca se frena ni se cierra al jugar?
pub fn always_kept(file: &str) -> bool {
    KEEP.contains(&file) || crate::procs::CRITICAL.contains(&file)
}

struct Gm {
    pid: u32,
    saved_plan: Option<GUID>,
    game_dir: String,
    calmed: HashMap<u32, String>,   // apps de fondo frenadas (pid -> programa)
    restore_at: Option<Instant>,    // cuando regresar las cosas de Windows (un rato despues de dejar el juego)
}

thread_local! {
    static GM: RefCell<Gm> = RefCell::new(Gm { pid: 0, saved_plan: None, game_dir: String::new(), calmed: HashMap::new(), restore_at: None });
}

fn calmed_file() -> std::path::PathBuf {
    util::data_dir().join("apps-frenadas-juego.txt")
}

fn stopped_file() -> std::path::PathBuf {
    util::data_dir().join("servicios-pausados-juego.txt")
}

/// archivo con los permisos originales: si existe, la pausa de cosas de Windows esta activada
pub fn perms_file() -> std::path::PathBuf {
    util::data_dir().join("servicios-permisos-originales.txt")
}

pub fn services_pause_enabled() -> bool {
    std::fs::read_to_string(perms_file()).map(|s| !s.trim().is_empty()).unwrap_or(false)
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
    // apps que quedaron frenadas
    if let Ok(s) = std::fs::read_to_string(calmed_file()) {
        for l in s.lines() {
            if let Some((pid, path)) = l.split_once('|') {
                if let Ok(pid) = pid.trim().parse::<u32>() {
                    if util::process_path(pid).to_lowercase() == path.trim() {
                        calm(pid, false);
                    }
                }
            }
        }
        let _ = std::fs::remove_file(calmed_file());
    }
    // cosas de Windows que quedaron pausadas
    if let Ok(s) = std::fs::read_to_string(stopped_file()) {
        let names: Vec<String> = s.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
        let _ = std::fs::remove_file(stopped_file());
        std::thread::spawn(move || start_services(&names));
    }
}

/// frena (o regresa) una app de fondo: modo eficiencia + un poco menos de prioridad; al frenarla suelta memoria
fn calm(pid: u32, on: bool) -> bool {
    unsafe {
        let h = OpenProcess(PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_QUOTA, 0, pid);
        if h.is_null() {
            return false;
        }
        let mut ok = true;
        if on {
            // solo las que tienen prioridad normal (si alguien la cambio a proposito, no se toca)
            if GetPriorityClass(h) != NORMAL_PRIORITY_CLASS {
                CloseHandle(h);
                return false;
            }
            SetPriorityClass(h, BELOW_NORMAL_PRIORITY_CLASS);
        } else if GetPriorityClass(h) == BELOW_NORMAL_PRIORITY_CLASS {
            SetPriorityClass(h, NORMAL_PRIORITY_CLASS);
        }
        let st = PROCESS_POWER_THROTTLING_STATE { Version: 1, ControlMask: 1, StateMask: on as u32 };
        ok &= SetProcessInformation(h, ProcessPowerThrottling, &st as *const _ as *const _, std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32) != 0;
        if on {
            K32EmptyWorkingSet(h); // la memoria que no esta usando queda libre para el juego
        }
        CloseHandle(h);
        ok
    }
}

fn save_calmed(c: &HashMap<u32, String>) {
    if c.is_empty() {
        let _ = std::fs::remove_file(calmed_file());
        return;
    }
    let lines: Vec<String> = c.iter().map(|(p, path)| format!("{}|{}", p, path)).collect();
    let _ = std::fs::create_dir_all(util::data_dir());
    let _ = std::fs::write(calmed_file(), lines.join("\r\n"));
}

/// frena las apps de fondo que aun no estan frenadas (al empezar el juego y cada 30 segundos mientras dura)
fn calm_background() {
    if !util::setting("turbo_juego", true) {
        return;
    }
    let Some((game_pid, game_dir)) = GM.with(|g| g.try_borrow().ok().map(|g| (g.pid, g.game_dir.clone()))) else { return };
    if game_pid == 0 {
        return;
    }
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into()).to_lowercase();
    let sounding = sysctl::audible_pids();
    let sounding_paths: HashSet<String> = sounding.iter().map(|p| util::process_path(*p).to_lowercase()).collect();
    let choices = crate::turbo::choices();
    let mut want: HashMap<u32, String> = HashMap::new();
    for g in crate::procs::Sampler::new().sample() {
        let path = g.path.to_lowercase();
        if path.is_empty() || path.starts_with(&windir) || sounding_paths.contains(&path) {
            continue;
        }
        if !game_dir.is_empty() && path.starts_with(&game_dir) {
            continue; // el juego y sus ayudantes
        }
        let file = std::path::Path::new(&path).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
        let chosen = choices.get(&file).copied();
        let skip = match chosen {
            Some(crate::turbo::Choice::Normal) => true,
            Some(crate::turbo::Choice::Close) => !CANT_CLOSE.contains(&file.as_str()), // se cierra (o ya se cerro)
            _ => false,
        };
        if always_kept(&file) || skip {
            continue; // las que elegiste dejar normales (o cerrar) no se frenan
        }
        for pid in g.pids {
            if pid != game_pid && !sounding.contains(&pid) {
                want.insert(pid, path.clone());
            }
        }
    }
    GM.with(|g| {
        let Ok(mut g) = g.try_borrow_mut() else { return };
        // las que empezaron a sonar (por ejemplo, pusiste musica) regresan
        let wake: Vec<u32> = g.calmed.keys().filter(|p| !want.contains_key(p)).copied().collect();
        for p in wake {
            calm(p, false);
            g.calmed.remove(&p);
        }
        for (p, path) in want {
            if !g.calmed.contains_key(&p) && calm(p, true) {
                g.calmed.insert(p, path);
            }
        }
        save_calmed(&g.calmed);
    });
}

fn release_background() {
    let list: Vec<u32> = GM.with(|g| g.try_borrow_mut().map(|mut g| g.calmed.drain().map(|(p, _)| p).collect()).unwrap_or_default());
    for p in list {
        calm(p, false);
    }
    let _ = std::fs::remove_file(calmed_file());
}

/// pausa las cosas de Windows de la lista que esten corriendo; regresa las que si se pudieron pausar
fn stop_services() -> Vec<String> {
    let mut done = Vec::new();
    unsafe {
        let scm = OpenSCManagerW(std::ptr::null(), std::ptr::null(), 0x0001);
        if scm.is_null() {
            return done;
        }
        for n in PAUSE_SERVICES {
            let svc = OpenServiceW(scm, util::wide(n).as_ptr(), 0x0004 | 0x0020 /* ver estado, detener */);
            if svc.is_null() {
                continue;
            }
            let mut st: SERVICE_STATUS = std::mem::zeroed();
            if QueryServiceStatus(svc, &mut st) != 0 && st.dwCurrentState == 4 && ControlService(svc, SERVICE_CONTROL_STOP, &mut st) != 0 {
                done.push(n.to_string());
            }
            CloseServiceHandle(svc);
        }
        CloseServiceHandle(scm);
    }
    done
}

fn start_services(names: &[String]) {
    unsafe {
        let scm = OpenSCManagerW(std::ptr::null(), std::ptr::null(), 0x0001);
        if scm.is_null() {
            return;
        }
        for n in names {
            let svc = OpenServiceW(scm, util::wide(n).as_ptr(), 0x0010 /* arrancar */);
            if !svc.is_null() {
                StartServiceW(svc, 0, std::ptr::null());
                CloseServiceHandle(svc);
            }
        }
        CloseServiceHandle(scm);
    }
}

/// pausa (o vuelve a pausar si Windows las prendio otra vez) las cosas de Windows, en otro hilo
fn pause_services() {
    if !services_pause_enabled() {
        return;
    }
    std::thread::spawn(|| {
        let done = stop_services();
        if done.is_empty() {
            return;
        }
        // se anota en el archivo (lo junta con lo que ya estaba) para regresarlas aunque MacDock se cierre de golpe
        let mut all: Vec<String> = std::fs::read_to_string(stopped_file()).unwrap_or_default().lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
        for d in done {
            if !all.contains(&d) {
                all.push(d);
            }
        }
        let _ = std::fs::create_dir_all(util::data_dir());
        let _ = std::fs::write(stopped_file(), all.join("\r\n"));
    });
}

fn resume_services() {
    let Ok(s) = std::fs::read_to_string(stopped_file()) else { return };
    let names: Vec<String> = s.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
    let _ = std::fs::remove_file(stopped_file());
    if !names.is_empty() {
        std::thread::spawn(move || start_services(&names));
    }
}

/// cada 30 segundos (lo llama el dock)
pub fn tick() {
    let (playing, due) = GM.with(|g| g.try_borrow().map(|g| (g.pid != 0, g.restore_at.map(|t| Instant::now() >= t).unwrap_or(false))).unwrap_or((false, false)));
    if playing {
        calm_background();
        pause_services(); // por si Windows prendio alguna otra vez
    } else if due {
        GM.with(|g| {
            if let Ok(mut g) = g.try_borrow_mut() {
                g.restore_at = None;
            }
        });
        resume_services();
    }
}

/// MacDock se cierra (o se apago el modo juego): todo regresa ya, sin esperar
pub fn shutdown() {
    unboost();
    GM.with(|g| {
        if let Ok(mut g) = g.try_borrow_mut() {
            g.restore_at = None;
        }
    });
    resume_services_now(); // aqui no en otro hilo: MacDock se esta cerrando
}

/// las cosas de Windows pausadas regresan ya
pub fn resume_services_now() {
    if let Ok(s) = std::fs::read_to_string(stopped_file()) {
        let names: Vec<String> = s.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
        let _ = std::fs::remove_file(stopped_file());
        start_services(&names);
    }
}

/// empezo un juego (o algo a pantalla completa de una carpeta de juegos)
pub fn boost(pid: u32) {
    if !util::setting("modo_juego", true) || pid == 0 {
        return;
    }
    let already = GM.with(|g| g.try_borrow().map(|g| g.pid == pid).unwrap_or(true));
    if already {
        return;
    }
    unboost();
    crate::appnap::restore_all(); // el App Nap de bateria no se mezcla con esto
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
    let path = util::process_path(pid).to_lowercase();
    let game_dir = std::path::Path::new(&path).parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    GM.with(|g| {
        if let Ok(mut g) = g.try_borrow_mut() {
            g.pid = pid;
            g.saved_plan = saved;
            g.game_dir = game_dir;
            g.restore_at = None; // si regresaste al juego, las cosas de Windows siguen pausadas
        }
    });
    close_chosen(pid);
    calm_background();
    pause_services();
    let n = GM.with(|g| g.try_borrow().map(|g| g.calmed.len()).unwrap_or(0));
    util::log(&format!("modo juego: {} — {} procesos de fondo frenados", util::process_path(pid), n));
}

/// cierra las apps que elegiste cerrar al jugar: como darle a la X. Si despues de unos segundos ya no tiene
/// ventanas a la vista pero sigue corriendo de fondo (junto al reloj), se termina; si pregunto algo (guardar), se queda.
fn close_chosen(game_pid: u32) {
    let choices = crate::turbo::choices();
    let targets: HashSet<String> = choices
        .iter()
        .filter(|(k, c)| **c == crate::turbo::Choice::Close && !always_kept(k) && !CANT_CLOSE.contains(&k.as_str()))
        .map(|(k, _)| k.clone())
        .collect();
    if targets.is_empty() {
        return;
    }
    let file_of = |path: &str| std::path::Path::new(path).file_name().map(|f| f.to_string_lossy().to_lowercase()).unwrap_or_default();
    let game_file = file_of(&util::process_path(game_pid));
    for w in crate::winlist::app_windows() {
        let f = file_of(&w.exe);
        if targets.contains(&f) && f != game_file {
            util::log(&format!("turbo: cerrando {}", f));
            unsafe { windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(w.hwnd, windows_sys::Win32::UI::WindowsAndMessaging::WM_CLOSE, 0, 0) };
        }
    }
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(8));
        let still_windows: HashSet<String> = crate::winlist::app_windows().into_iter().map(|w| file_of(&w.exe)).collect();
        for g in crate::procs::Sampler::new().sample() {
            let f = file_of(&g.path);
            if targets.contains(&f) && f != game_file && !still_windows.contains(&f) {
                util::log(&format!("turbo: {} seguia de fondo, se termino", f));
                crate::procs::kill(&g.pids);
            }
        }
    });
}

/// se acabo el juego (o cambiaste a otra ventana): todo como estaba
pub fn unboost() {
    let Some((pid, plan)) = GM.with(|g| {
        g.try_borrow_mut().ok().map(|mut g| {
            let r = (g.pid, g.saved_plan.take());
            if g.pid != 0 {
                // las cosas de Windows regresan un rato despues: si solo saliste un momento del juego, no se prenden y apagan de nuevo
                g.restore_at = Some(Instant::now() + Duration::from_secs(90));
            }
            g.pid = 0;
            g.game_dir.clear();
            r
        })
    }) else { return };
    if pid != 0 {
        set_priority(pid, false);
        release_background();
    }
    if let Some(p) = plan {
        unsafe { PowerSetActiveScheme(std::ptr::null_mut(), &p) };
        let _ = std::fs::remove_file(plan_file());
    }
}
