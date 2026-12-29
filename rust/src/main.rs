// MacDock en Rust — etapa 1: el dock.
//
// Pensado para gastar lo minimo:
//  - no hay relojes corriendo cuando no pasa nada: Windows nos avisa cuando se abre/cierra una ventana
//    (y solo entonces se revisa la lista), y la animacion corre solo mientras el mouse esta encima
//  - un solo programa, sin .NET; el dibujo se hace en memoria y se manda a la pantalla de un jalon
//
// Usa las mismas apps ancladas que el MacDock clasico (%LOCALAPPDATA%\MacDock\Apps), y nunca corre al mismo tiempo que el.

#![windows_subsystem = "windows"]

mod activity;
mod applist;
mod appnap;
mod banner;
mod calc;
mod clockapp;
mod controlcenter;
mod dblclick;
mod equipo;
mod desktopmenu;
mod finder;
mod focus;
mod gamemode;
mod icons;
mod input;
mod launchpad;
mod lnk;
mod macbuttons;
mod macwin;
mod media;
mod menu;
mod minfx;
mod preview;
mod quicklook;
mod menubar;
mod notifcenter;
mod optimize;
mod procs;
mod render;
mod services;
mod settings;
mod shell;
mod spotlight;
mod stack;
mod switcher;
mod sysctl;
mod sysinfo;
mod taskbar;
mod text;
mod trayapps;
mod turbo;
mod ui;
mod util;
mod wallpaper;
mod wallscenes;
mod widgets;
mod winlist;

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;

use tiny_skia::Pixmap;
use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTOPRIMARY};
use windows_sys::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::{CreateMutexW, OpenProcess, TerminateProcess, PROCESS_TERMINATE};
use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows_sys::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows_sys::Win32::UI::Shell::{
    SHAppBarMessage, ShellExecuteW, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS, ABE_BOTTOM, APPBARDATA,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::util::{data_dir, wide};

// ---------- medidas (en pixeles "normales"; se multiplican por la escala de la pantalla) ----------

const GAP: f32 = 8.0;
const PAD: f32 = 9.0;

const DOT: f32 = 6.0;
const LABEL_H: f32 = 34.0; // espacio arriba para el nombre de la app al pasar el mouse
const FLOAT: f32 = 6.0; // el dock queda flotando un poquito arriba de la orilla, como en Mac

const TIMER_ANIM: usize = 1;
const TIMER_REFRESH: usize = 2;
const TIMER_TASKBAR: usize = 3;
const TIMER_TRASH: usize = 4;
const TIMER_EDGE: usize = 5;
const TIMER_WATCH: usize = 6;
const TIMER_SLIDE: usize = 7;
const TIMER_RMB: usize = 8;
const TIMER_BOUNCE: usize = 9; // rebote al abrir una app (opcional)

thread_local! {
    // tamaño de iconos y lupa (Opciones del dock)
    static OPTS: std::cell::Cell<(f32, f32)> = const { std::cell::Cell::new((48.0, 1.65)) };
    // menu del escritorio: si esta revisando el boton derecho del mouse
    static RMB_ON: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    // esquinas activas: cuantas revisiones lleva el mouse en una esquina (para no dispararla por accidente)
    static CORNER: std::cell::Cell<(u8, u32)> = const { std::cell::Cell::new((0, 0)) };
}

#[allow(non_snake_case)]
fn ICON() -> f32 {
    OPTS.with(|o| o.get().0)
}
#[allow(non_snake_case)]
fn MAG() -> f32 {
    OPTS.with(|o| o.get().1)
}

fn load_opts() {
    let size = match util::setting_num("tam_iconos", 48) { 40 => 40.0, 60 => 60.0, 72 => 72.0, _ => 48.0 };
    let mag = if util::setting("lupa", true) { 1.65 } else { 1.0 };
    OPTS.with(|o| o.set((size, mag)));
}
const WM_BANNER_CLEANED: u32 = WM_APP + 50;

static DOCK_HWND: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// desde otro hilo: avisar que la limpieza semanal libero espacio
pub fn post_banner_cleaned(mb: usize) {
    let h = DOCK_HWND.load(std::sync::atomic::Ordering::SeqCst);
    if h != 0 {
        unsafe { PostMessageW(h as HWND, WM_BANNER_CLEANED, mb, 0) };
    }
}
const WM_APPBAR: u32 = WM_APP + 1;
const WM_MOUSELEAVE: u32 = 0x02A3;

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

#[derive(Clone)]
enum Pin {
    None,
    Fixed, // Launchpad: siempre esta
    Lnk(PathBuf),  // acceso directo en la carpeta Apps (compartida con el clasico)
    Extra(String), // programa anclado desde esta version
}

struct Item {
    name: String,
    launch: String, // lo que se abre al dar clic
    exe: String,    // programa (minusculas) para reconocer sus ventanas
    pin: Pin,
    icon: Option<Pixmap>,
    windows: Vec<HWND>,
    scale: f32,
    target: f32,
    special: Special,
}

#[derive(Clone, Copy, PartialEq)]
enum Special {
    No,
    Launchpad,
    Downloads,
    Desktop,
    Trash,
}

struct App {
    hwnd: HWND,
    items: Vec<Item>,
    icon_cache: HashMap<String, Option<Pixmap>>,
    rects: Vec<(f32, f32, f32, f32)>, // donde quedo dibujado cada icono (para saber a cual le diste clic)
    mouse: Option<(f32, f32)>,
    dpi: f32,
    light: bool,
    hidden_full: bool,
    surface: Option<render::Surface>,
    hooks: Vec<HWINEVENTHOOK>,
    taskbar_created: u32,
    animating: bool,
    hover: Option<usize>,
    slide: f32,        // 0 = se ve, 1 = escondido abajo
    slide_target: f32,
    trash_full: bool,
    name_hook: HWINEVENTHOOK,
    names: HashMap<String, String>,
    new_downloads: usize, // numerito en Descargas: lo que llego desde la ultima vez que abriste la pila
    bouncing: HashMap<String, std::time::Instant>, // apps que se estan abriendo (rebotan hasta que sale su ventana)
}

/// arrastrar un icono anclado para cambiarlo de lugar
#[derive(Clone, Copy)]
struct Press {
    idx: usize,
    x: f32,
    y: f32,
    dragging: bool,
}

thread_local! {
    static PRESS: std::cell::Cell<Option<Press>> = const { std::cell::Cell::new(None) };
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    // el monitor donde esta el dock ahorita (se pasa al que tenga el mouse abajo, como en Mac)
    static CUR_MON: std::cell::Cell<RECT> = std::cell::Cell::new(RECT { left: 0, top: 0, right: 0, bottom: 0 });
}

fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| a.try_borrow_mut().ok().and_then(|mut b| b.as_mut().map(f)))
}

fn main() {
    // si algo truena, la barra de Windows regresa antes de cerrar
    std::panic::set_hook(Box::new(|info| {
        util::log(&format!("error: {}", info));
        taskbar::restore();
        gamemode::shutdown();
    }));

    unsafe {
        // una sola vez
        let _m = CreateMutexW(std::ptr::null(), 1, wide("MacDockRust.UnaSolaVez").as_ptr());
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return;
        }
        // nunca junto con el clasico (se encimarian los dos docks y gastarian el doble)
        if util::process_running("MacDock.exe") {
            let r = MessageBoxW(
                std::ptr::null_mut(),
                wide("El MacDock clásico está abierto.\n\n¿Cerrarlo y usar MacDock Rust?").as_ptr(),
                wide("MacDock Rust").as_ptr(),
                MB_YESNO | MB_ICONQUESTION,
            );
            if r != IDYES {
                return;
            }
            kill_classic();
        }
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
        // para poder arrastrar archivos desde las pilas a otras apps
        windows_sys::Win32::System::Ole::OleInitialize(std::ptr::null());

        let hinst = GetModuleHandleW(std::ptr::null());
        let cls = wide("MacDockRustDock");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            lpszClassName: cls.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassExW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            cls.as_ptr(),
            wide("MacDock").as_ptr(),
            WS_POPUP,
            0, 0, 1, 1,
            std::ptr::null_mut(), std::ptr::null_mut(), hinst, std::ptr::null(),
        );
        if hwnd.is_null() {
            return;
        }
        load_opts();
        let dpi = ui::dpi_of_monitor(&monitor_rect());
        let taskbar_created = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
        APP.with(|a| {
            *a.borrow_mut() = Some(App {
                hwnd, items: Vec::new(), icon_cache: HashMap::new(), rects: Vec::new(), mouse: None, dpi,
                light: util::light_theme(), hidden_full: false, surface: None, hooks: Vec::new(), taskbar_created, animating: false,
                hover: None, slide: 0.0, slide_target: 0.0, trash_full: trash_full(), name_hook: std::ptr::null_mut(), names: HashMap::new(), new_downloads: 0, bouncing: HashMap::new(),
            })
        });

        DOCK_HWND.store(hwnd as usize, std::sync::atomic::Ordering::SeqCst);
        // se pueden soltar archivos y programas en el dock
        windows_sys::Win32::UI::Shell::DragAcceptFiles(hwnd, 1);
        dblclick::sync(); // doble clic para minimizar (si lo prendiste)
        sysctl::refresh_for_power(); // pantalla a 60 Hz si la laptop esta con bateria
        equipo::apply_power(); // laptop con cargador: maximo rendimiento
        taskbar::hide();
        gamemode::fix_leftover();
        focus::fix_leftover();
        register_appbar(hwnd);
        // Windows avisa cuando una ventana aparece, desaparece, se cierra o cambia la ventana activa
        let hooks = vec![
            SetWinEventHook(EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE, std::ptr::null_mut(), Some(win_event), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS),
            SetWinEventHook(EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED, std::ptr::null_mut(), Some(win_event), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS),
            SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, std::ptr::null_mut(), Some(win_event), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS),
        ];
        with_app(|a| a.hooks = hooks);
        // la barra de Windows a veces reaparece: se esconde en cuanto aparece (aviso de Windows) y, por si acaso, se revisa cada segundo
        SetTimer(hwnd, TIMER_TASKBAR, 1000, None);
        setup_edge_timer(hwnd);

        SetTimer(hwnd, TIMER_TRASH, 20_000, None); // ¿papelera llena o vacia? (para su icono)

        rebuild();
        draw();
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        // las demas piezas: barra de arriba, Alt+Tab, Spotlight y Launchpad
        menubar::create();
        switcher::create();
        spotlight::create();
        launchpad::create();
        macbuttons::create(util::setting("botones_mac", true));
        clockapp::init(); // para que las alarmas suenen aunque no abras el Reloj
        widgets::start();
        wallpaper::tick();
        SetTimer(hwnd, TIMER_WATCH, 30_000, None); // avisos de apps pesadas y limpieza semanal
        watch_titles(GetForegroundWindow());

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

unsafe fn kill_classic() {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
    let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
    if snap.is_null() || snap as isize == -1 {
        return;
    }
    let mut e: PROCESSENTRY32W = std::mem::zeroed();
    e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    if Process32FirstW(snap, &mut e) != 0 {
        loop {
            if util::from_wide(&e.szExeFile).eq_ignore_ascii_case("MacDock.exe") {
                let h = OpenProcess(PROCESS_TERMINATE, 0, e.th32ProcessID);
                if !h.is_null() {
                    TerminateProcess(h, 0);
                    CloseHandle(h);
                }
            }
            if Process32NextW(snap, &mut e) == 0 {
                break;
            }
        }
    }
    CloseHandle(snap);
    std::thread::sleep(std::time::Duration::from_millis(400));
}

// ---------- apps del dock ----------

fn pins_file() -> PathBuf {
    data_dir().join("rust-ancladas.txt")
}

fn load_pins() -> Vec<Item> {
    let mut out = vec![Item {
        name: "Launchpad".into(), launch: "::launchpad".into(), exe: String::new(), pin: Pin::Fixed, icon: None,
        windows: Vec::new(), scale: 1.0, target: 1.0, special: Special::Launchpad,
    }];
    let apps = data_dir().join("Apps");
    let order: Vec<String> = std::fs::read_to_string(data_dir().join("order.txt"))
        .map(|s| s.lines().map(|l| l.trim().to_lowercase()).collect())
        .unwrap_or_default();
    let mut lnks: Vec<PathBuf> = std::fs::read_dir(&apps)
        .map(|r| r.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().map(|x| x.eq_ignore_ascii_case("lnk")).unwrap_or(false)).collect())
        .unwrap_or_default();
    lnks.sort_by_key(|p| {
        let n = p.file_name().map(|f| f.to_string_lossy().to_lowercase()).unwrap_or_default();
        (order.iter().position(|o| *o == n).unwrap_or(10_000), n)
    });
    for p in lnks {
        let target = lnk::target(&p).to_lowercase();
        let name = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        out.push(Item { name, launch: p.to_string_lossy().into_owned(), exe: target, pin: Pin::Lnk(p), icon: None, windows: Vec::new(), scale: 1.0, target: 1.0, special: Special::No });
    }
    if let Ok(s) = std::fs::read_to_string(pins_file()) {
        for l in s.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let exe = l.to_lowercase();
            if out.iter().any(|i| i.exe == exe) {
                continue;
            }
            let name = if exe.starts_with("shell:appsfolder") {
                shell::name_of(l).unwrap_or_else(|| l.rsplit('!').next().unwrap_or(l).to_string())
            } else {
                std::path::Path::new(l).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
            };
            let exe = if exe.starts_with("shell:appsfolder") { String::new() } else { exe }; // se reconocen por su identidad
            out.push(Item { name, launch: l.to_string(), exe, pin: Pin::Extra(l.to_string()), icon: None, windows: Vec::new(), scale: 1.0, target: 1.0, special: Special::No });
        }
    }
    // el orden que dejaste al arrastrar (Launchpad siempre va primero)
    if let Ok(s) = std::fs::read_to_string(data_dir().join("rust-orden.txt")) {
        let order: Vec<String> = s.lines().map(|l| l.trim().to_lowercase()).filter(|l| !l.is_empty()).collect();
        out[1..].sort_by_key(|i| order.iter().position(|o| *o == i.launch.to_lowercase()).unwrap_or(usize::MAX));
    }
    out
}

/// lo que fijes en la barra de tareas de Windows aparece solo en el dock (revisa cada 30 segundos;
/// la primera vez solo toma nota, para no meter de golpe todo lo que ya tenias fijado)
fn import_taskbar_pins() {
    if !util::setting("importar_barra", true) {
        return;
    }
    let Ok(appdata) = std::env::var("APPDATA") else { return };
    let tb = PathBuf::from(appdata).join(r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar");
    let stamp_file = data_dir().join("rust-barra-fijadas.txt");
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let Some(seen) = std::fs::read_to_string(&stamp_file).ok().and_then(|s| s.trim().parse::<u64>().ok()) else {
        let _ = std::fs::create_dir_all(data_dir());
        let _ = std::fs::write(&stamp_file, now.to_string());
        return;
    };
    let Ok(rd) = std::fs::read_dir(&tb) else { return };
    let apps = data_dir().join("Apps");
    let pinned: Vec<(String, String)> = with_app(|a| a.items.iter().filter(|i| is_pinned(i)).map(|i| (i.launch.to_lowercase(), i.exe.to_lowercase())).collect()).unwrap_or_default();
    let mut added = false;
    for e in rd.flatten() {
        let p = e.path();
        if p.extension().map(|x| !x.eq_ignore_ascii_case("lnk")).unwrap_or(true) {
            continue;
        }
        let created = e.metadata().and_then(|m| m.created().or_else(|_| m.modified())).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0);
        if created <= seen {
            continue;
        }
        let target = lnk::target(&p).to_lowercase();
        let name = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
        let exists = pinned.iter().any(|(l, x)| l.ends_with(&name) || (!target.is_empty() && *x == target));
        if !exists {
            let _ = std::fs::create_dir_all(&apps);
            if std::fs::copy(&p, apps.join(p.file_name().unwrap_or_default())).is_ok() {
                added = true;
            }
        }
    }
    let _ = std::fs::write(&stamp_file, now.to_string());
    if added {
        rebuild();
        draw();
    }
}

fn seen_file() -> PathBuf {
    data_dir().join("rust-descargas-vistas.txt")
}

/// cuantas descargas llegaron desde que abriste la pila por ultima vez (cada 30 segundos; solo lee la carpeta)
fn check_downloads() {
    if !util::setting("pila_descargas", true) {
        return;
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let seen: u64 = match std::fs::read_to_string(seen_file()).ok().and_then(|s| s.trim().parse().ok()) {
        Some(v) => v,
        None => {
            // la primera vez: lo que ya habia no cuenta como nuevo
            let _ = std::fs::write(seen_file(), now.to_string());
            now
        }
    };
    let n = std::fs::read_dir(util::downloads_dir())
        .map(|r| {
            r.filter_map(|e| e.ok())
                .filter(|e| {
                    let name = e.file_name().to_string_lossy().to_lowercase();
                    // las descargas a medias no cuentan
                    !(name.ends_with(".crdownload") || name.ends_with(".part") || name.ends_with(".tmp") || name == "desktop.ini")
                })
                .filter(|e| {
                    e.metadata()
                        .and_then(|m| m.created().or_else(|_| m.modified()))
                        .ok()
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| d.as_secs() > seen)
                        .unwrap_or(false)
                })
                .count()
        })
        .unwrap_or(0);
    let changed = with_app(|a| {
        let c = a.new_downloads != n;
        a.new_downloads = n;
        c
    })
    .unwrap_or(false);
    if changed {
        draw();
    }
}

/// abriste la pila: ya las viste
fn downloads_seen() {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let _ = std::fs::create_dir_all(data_dir());
    let _ = std::fs::write(seen_file(), now.to_string());
    with_app(|a| a.new_downloads = 0);
    draw();
}

/// pide (o quita) la vista previa de la app bajo el mouse
fn preview_for(hv: Option<usize>) {
    if !preview::enabled() {
        return;
    }
    let req = hv.and_then(|i| {
        with_app(|a| {
            if a.hidden_full {
                return None;
            }
            let it = a.items.get(i)?;
            if it.windows.is_empty() || !matches!(it.special, Special::No) {
                return None;
            }
            let r = a.rects.get(i)?;
            let m = monitor_rect();
            let top = m.bottom - window_height(a.dpi) as i32;
            // arriba del icono, dejando lugar para el nombre de la app
            let anchor = (m.left + (r.0 + r.2 / 2.0) as i32, top + (r.1 - LABEL_H * a.dpi * 0.4) as i32);
            Some(preview::Req { key: it.launch.clone(), windows: it.windows.clone(), name: it.name.clone(), icon: it.icon.clone(), anchor })
        })
        .flatten()
    });
    preview::target(req);
}

// ---------- Docker / WSL ----------

/// su maquina virtual sigue gastando memoria y bateria aunque cierres la ventana de Docker
fn docker_running() -> bool {
    ["vmmem", "vmmemWSL", "Docker Desktop.exe", "com.docker.backend.exe", "wslservice.exe"].iter().any(|n| util::process_running(n))
}

fn pids_named(names: &[&str]) -> Vec<u32> {
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
    let mut out = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap.is_null() || snap as isize == -1 {
            return out;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(snap, &mut e) != 0 {
            loop {
                let n = util::from_wide(&e.szExeFile);
                if names.iter().any(|x| n.eq_ignore_ascii_case(x)) {
                    out.push(e.th32ProcessID);
                }
                if Process32NextW(snap, &mut e) == 0 {
                    break;
                }
            }
        }
        windows_sys::Win32::Foundation::CloseHandle(snap);
    }
    out
}

fn stop_docker(hwnd: HWND) {
    if !ui::confirm(hwnd, "Se cerrará Docker Desktop y se apagará WSL (sus contenedores se detienen).\n\nGuarda lo que tengas corriendo ahí. ¿Continuar?") {
        return;
    }
    std::thread::spawn(|| {
        // sin ventana negra
        fn hidden(cmd: &mut std::process::Command) -> &mut std::process::Command {
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x0800_0000);
            }
            cmd
        }
        let pf = std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".into());
        let docker = format!(r"{}\Docker\Docker\resources\bin\docker.exe", pf);
        if std::path::Path::new(&docker).exists() {
            let _ = hidden(std::process::Command::new(&docker).args(["desktop", "stop"])).status();
        }
        procs::kill(&pids_named(&["Docker Desktop.exe", "com.docker.backend.exe", "com.docker.build.exe"]));
        let _ = hidden(std::process::Command::new("wsl.exe").arg("--shutdown")).status();
        util::log("Docker y WSL apagados");
    });
}

fn is_pinned(i: &Item) -> bool {
    matches!(i.pin, Pin::Lnk(_) | Pin::Extra(_))
}

/// guarda el orden de las ancladas (y el de los accesos en order.txt, que tambien usa el clasico)
fn save_order() {
    let Some((all, lnks)) = with_app(|a| {
        let pinned: Vec<&Item> = a.items.iter().filter(|i| is_pinned(i)).collect();
        let all: Vec<String> = pinned.iter().map(|i| i.launch.clone()).collect();
        let lnks: Vec<String> = pinned
            .iter()
            .filter_map(|i| if let Pin::Lnk(p) = &i.pin { p.file_name().map(|f| f.to_string_lossy().into_owned()) } else { None })
            .collect();
        (all, lnks)
    }) else { return };
    let _ = std::fs::create_dir_all(data_dir());
    let _ = std::fs::write(data_dir().join("rust-orden.txt"), all.join("\r\n") + "\r\n");
    let _ = std::fs::write(data_dir().join("order.txt"), lnks.join("\r\n") + "\r\n");
}

/// mientras arrastras: el icono se acomoda en el lugar mas cercano al mouse (solo entre las ancladas)
fn drag_to(x: f32) {
    let Some(p) = PRESS.with(|c| c.get()) else { return };
    let new_idx = with_app(|a| {
        let from = p.idx;
        let mut best = from;
        let mut best_d = f32::MAX;
        for (i, r) in a.rects.iter().enumerate() {
            let Some(it) = a.items.get(i) else { continue };
            if !is_pinned(it) {
                continue;
            }
            let d = (r.0 + r.2 / 2.0 - x).abs();
            if d < best_d {
                best_d = d;
                best = i;
            }
        }
        if best != from {
            let it = a.items.remove(from);
            a.items.insert(best, it);
        }
        best
    });
    if let Some(n) = new_idx {
        if n != p.idx {
            PRESS.with(|c| c.set(Some(Press { idx: n, ..p })));
            draw();
        }
    }
}

// ---------- soltar archivos en el dock ----------

/// archivos soltados sobre el dock: en la Papelera se borran (se pueden recuperar), en una app se abren con ella,
/// en Descargas se mueven ahi; un programa o acceso directo soltado en otra parte se queda en el dock
unsafe fn dropped(hwnd: HWND, hdrop: windows_sys::Win32::UI::Shell::HDROP) {
    use windows_sys::Win32::UI::Shell::{DragFinish, DragQueryFileW, DragQueryPoint};
    let n = DragQueryFileW(hdrop, 0xFFFF_FFFF, std::ptr::null_mut(), 0);
    let mut files: Vec<String> = Vec::new();
    for i in 0..n {
        let len = DragQueryFileW(hdrop, i, std::ptr::null_mut(), 0) as usize;
        let mut buf = vec![0u16; len + 1];
        DragQueryFileW(hdrop, i, buf.as_mut_ptr(), buf.len() as u32);
        files.push(String::from_utf16_lossy(&buf[..len]));
    }
    let mut pt: windows_sys::Win32::Foundation::POINT = std::mem::zeroed();
    DragQueryPoint(hdrop, &mut pt);
    DragFinish(hdrop);
    if files.is_empty() {
        return;
    }
    let target = hit(pt.x as f32, pt.y as f32).and_then(|i| with_app(|a| a.items.get(i).map(|it| (it.special, it.launch.clone(), it.exe.clone()))).flatten());
    let file_op = |func: u32, to: &str| {
        use windows_sys::Win32::UI::Shell::{SHFileOperationW, FOF_ALLOWUNDO, SHFILEOPSTRUCTW};
        let mut src: Vec<u16> = Vec::new();
        for f in &files {
            src.extend(f.encode_utf16());
            src.push(0);
        }
        src.push(0);
        let mut dst: Vec<u16> = to.encode_utf16().collect();
        dst.push(0);
        dst.push(0);
        let mut op: SHFILEOPSTRUCTW = std::mem::zeroed();
        op.hwnd = hwnd;
        op.wFunc = func;
        op.pFrom = src.as_ptr();
        op.pTo = if to.is_empty() { std::ptr::null() } else { dst.as_ptr() };
        op.fFlags = FOF_ALLOWUNDO as u16; // a la papelera / se puede deshacer
        SHFileOperationW(&mut op);
    };
    match target {
        Some((Special::Trash, _, _)) => {
            file_op(windows_sys::Win32::UI::Shell::FO_DELETE, "");
            refresh_trash(true);
        }
        Some((Special::Downloads, _, _)) => file_op(windows_sys::Win32::UI::Shell::FO_MOVE, &util::downloads_dir()),
        Some((Special::Desktop, _, _)) => file_op(windows_sys::Win32::UI::Shell::FO_MOVE, &stack::desktop_dir()),
        Some((Special::No, launch, exe)) => {
            // abrir los archivos con esa app
            let args = files.iter().map(|f| format!("\"{}\"", f)).collect::<Vec<_>>().join(" ");
            let prog = if exe.is_empty() { launch } else { exe };
            ui::run(&prog, &args);
        }
        _ => {
            // fuera de un icono: los programas y accesos directos se quedan en el dock
            let mut changed = false;
            let mut list = std::fs::read_to_string(pins_file()).unwrap_or_default();
            for f in &files {
                let low = f.to_lowercase();
                let exe = if low.ends_with(".lnk") { lnk::target(std::path::Path::new(f)).to_lowercase() } else { low.clone() };
                if exe.ends_with(".exe") && !list.to_lowercase().lines().any(|l| l.trim() == exe) {
                    list.push_str(&exe);
                    list.push('\n');
                    changed = true;
                }
            }
            if changed {
                let _ = std::fs::create_dir_all(data_dir());
                let _ = std::fs::write(pins_file(), list);
                rebuild();
                draw();
            }
        }
    }
}

/// vuelve a armar la lista: ancladas + abiertas (conservando la animacion de las que ya estaban)
fn rebuild() {
    let wins = winlist::app_windows();
    with_app(|a| {
        let old: HashMap<String, f32> = a.items.iter().map(|i| (i.launch.clone(), i.scale)).collect();
        // lugar que tenia cada app abierta (no anclada): se queda en su lugar aunque la uses, como en Mac
        let old_pos: HashMap<String, usize> =
            a.items.iter().filter(|i| matches!(i.pin, Pin::None) && matches!(i.special, Special::No)).enumerate().map(|(n, i)| (i.launch.clone(), n)).collect();
        let mut items = load_pins();
        let pinned = items.len();
        for w in &wins {
            // apps de la Tienda: se agrupan por su identidad (varias comparten ApplicationFrameHost)
            let store = w.store_launch();
            let found = match &store {
                Some(key) => items.iter_mut().find(|i| i.launch.eq_ignore_ascii_case(key)),
                None => items.iter_mut().find(|i| !i.exe.is_empty() && i.exe == w.exe),
            };
            if let Some(it) = found {
                it.windows.push(w.hwnd);
            } else {
                let (launch, name) = match &store {
                    Some(key) => (key.clone(), a.names.entry(key.clone()).or_insert_with(|| shell::name_of(key).unwrap_or_default()).clone()),
                    None => (w.exe.clone(), std::path::Path::new(&w.exe).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()),
                };
                items.push(Item { name, launch, exe: w.exe.clone(), pin: Pin::None, icon: None, windows: vec![w.hwnd], scale: 1.0, target: 1.0, special: Special::No });
            }
        }
        // Windows da las ventanas de la mas reciente a la mas vieja; las que ya estaban conservan su orden
        // y las nuevas van al final (a la derecha)
        items[pinned..].sort_by_key(|i| old_pos.get(&i.launch).copied().unwrap_or(usize::MAX));
        if util::setting("pila_escritorio", false) {
            items.push(Item {
                name: "Escritorio".into(), launch: "::desktop".into(), exe: String::new(), pin: Pin::None, icon: None,
                windows: Vec::new(), scale: 1.0, target: 1.0, special: Special::Desktop,
            });
        }
        if util::setting("pila_descargas", true) {
            items.push(Item {
                name: "Descargas".into(), launch: "::downloads".into(), exe: String::new(), pin: Pin::None, icon: None,
                windows: Vec::new(), scale: 1.0, target: 1.0, special: Special::Downloads,
            });
        }
        items.push(Item {
            name: "Papelera".into(), launch: "::trash".into(), exe: String::new(), pin: Pin::None, icon: None,
            windows: Vec::new(), scale: 1.0, target: 1.0, special: Special::Trash,
        });
        for it in items.iter_mut() {
            if let Some(&s) = old.get(&it.launch) {
                it.scale = s;
            }
            if it.windows.first().is_some() && matches!(it.pin, Pin::None) && !it.launch.to_lowercase().starts_with("shell:appsfolder") {
                // abierta pero no anclada: nombre bonito ("Google Chrome")
                it.name = sysinfo::app_name(&it.exe, &mut a.names);
            }
            let special = it.special;
            let launch = it.launch.clone();
            // iconos al tamaño que de verdad se ven (con lupa incluida): menos memoria que tenerlos todos enormes
            let need = ICON() * MAG() * a.dpi;
            let px = if need <= 96.0 { 128 } else { 256 };
            let cache = a.icon_cache.entry(it.launch.clone()).or_insert_with(|| match special {
                Special::Launchpad => Some(launchpad_icon()),
                Special::Trash => shell::image(shell::RECYCLE_BIN, px),
                Special::Downloads => shell::image(&util::downloads_dir(), px),
                Special::Desktop => shell::image(&stack::desktop_dir(), px),
                Special::No => shell::image(&launch, px).or_else(|| icons::load(&launch)).map(icons::trim),
            });
            it.icon = cache.clone();
        }
        // soltar iconos de apps que ya no estan (para no ir juntando memoria)
        let keep: std::collections::HashSet<String> = items.iter().map(|i| i.launch.clone()).collect();
        a.icon_cache.retain(|k, _| keep.contains(k));
        a.items = items;
    });
}

// ---------- dibujo ----------

fn monitor_rect() -> RECT {
    let r = CUR_MON.with(|c| c.get());
    if r.right > r.left {
        return r;
    }
    let p = primary_rect();
    CUR_MON.with(|c| c.set(p));
    p
}

fn primary_rect() -> RECT {
    unsafe {
        let mon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(mon, &mut mi);
        mi.rcMonitor
    }
}

fn same_rect(a: &RECT, b: &RECT) -> bool {
    a.left == b.left && a.top == b.top && a.right == b.right && a.bottom == b.bottom
}

/// con varios monitores: llevar el mouse hasta abajo en otro monitor pasa el dock alla (como en Mac)
fn edge_check(hwnd: HWND) {
    autohide_check(hwnd);
    corners_check();
    let (x, y) = ui::cursor();
    let mon = ui::monitor_at(x, y).rcMonitor;
    let cur = monitor_rect();
    if same_rect(&mon, &cur) {
        return;
    }
    let w = (mon.right - mon.left) as f32;
    let at_bottom = y >= mon.bottom - 4 && (x as f32) >= mon.left as f32 + w * 0.15 && (x as f32) <= mon.right as f32 - w * 0.15;
    if !at_bottom {
        return;
    }
    if !util::setting("dock_sigue_mouse", true) {
        return; // el dock se queda en la pantalla principal
    }
    let fg = unsafe { GetForegroundWindow() };
    if winlist::is_fullscreen(fg) && same_rect(&ui::monitor_of(fg).rcMonitor, &mon) {
        return; // en ese monitor hay un juego o video a pantalla completa
    }
    move_to_monitor(hwnd, mon);
}

/// "Ocultar cuando una ventana lo tape": se baja si la ventana activa lo cubre, y sube al llevar el mouse abajo
fn autohide_check(hwnd: HWND) {
    if !util::setting("ocultar_dock", true) {
        if with_app(|a| a.slide_target != 0.0).unwrap_or(false) {
            set_slide(hwnd, 0.0);
        }
        return;
    }
    let m = monitor_rect();
    let (cx, cy) = ui::cursor();
    let Some((dpi, shown)) = with_app(|a| (a.dpi, a.slide_target == 0.0)) else { return };
    let on_mon = cx >= m.left && cx < m.right && cy >= m.top && cy < m.bottom;
    let zone = if shown { window_height(dpi) as i32 } else { 2 };
    let near = on_mon && cy >= m.bottom - zone;
    let covered = unsafe {
        let fg = GetForegroundWindow();
        let mut r: RECT = std::mem::zeroed();
        !fg.is_null()
            && util::window_pid(fg) != util::my_pid()
            && IsIconic(fg) == 0
            && winlist::is_app_window(fg)
            && GetWindowRect(fg, &mut r) != 0
            && r.bottom > m.bottom - dock_height(dpi) as i32
            && r.left < m.right
            && r.right > m.left
    };
    let target = if covered && !near { 1.0 } else { 0.0 };
    set_slide(hwnd, target);
}

fn set_slide(hwnd: HWND, target: f32) {
    let start = with_app(|a| {
        if a.slide_target == target {
            return false;
        }
        a.slide_target = target;
        true
    })
    .unwrap_or(false);
    if start {
        unsafe {
            if target == 0.0 {
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
            SetTimer(hwnd, TIMER_SLIDE, 15, None);
        }
    }
}

fn slide_step(hwnd: HWND) {
    let smooth = util::animations();
    let (done, hidden) = with_app(|a| {
        let d = a.slide_target - a.slide;
        if !smooth || d.abs() < 0.02 {
            a.slide = a.slide_target;
        } else {
            a.slide += d * 0.35;
        }
        (a.slide == a.slide_target, a.slide >= 1.0)
    })
    .unwrap_or((true, false));
    draw();
    if done {
        unsafe {
            KillTimer(hwnd, TIMER_SLIDE);
            if hidden {
                ShowWindow(hwnd, SW_HIDE); // del todo fuera (por si hay otro monitor abajo)
            }
        }
    }
}

/// esquinas activas: arriba a la izquierda = ver todas las ventanas; abajo a la izquierda = escritorio
fn corners_check() {
    if !util::setting("esquinas", false) {
        return;
    }
    let (x, y) = ui::cursor();
    let m = ui::monitor_at(x, y).rcMonitor;
    let corner = if x <= m.left + 1 && y <= m.top + 1 { 1 } else if x <= m.left + 1 && y >= m.bottom - 2 { 2 } else { 0 };
    let (last, count) = CORNER.with(|c| c.get());
    if corner == 0 {
        CORNER.with(|c| c.set((0, 0)));
        return;
    }
    let count = if corner == last { count + 1 } else { 1 };
    CORNER.with(|c| c.set((corner, count)));
    // unos 300 ms quieto en la esquina, y solo una vez hasta que salgas
    if count == 2 {
        match corner {
            1 => ui::press(&[ui::VK_LWIN, 0x09]),
            _ => ui::press(&[ui::VK_LWIN, b'D']),
        }
    }
}

/// "Modo claro de dia, oscuro de noche" (lo llama la barra de arriba cada minuto)
pub fn auto_theme_tick() {
    if !util::setting("tema_auto", false) {
        return;
    }
    let t = unsafe {
        let mut t: windows_sys::Win32::Foundation::SYSTEMTIME = std::mem::zeroed();
        windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t);
        t.wHour as u32 * 60 + t.wMinute as u32
    };
    let want_light = (7 * 60..18 * 60 + 30).contains(&t);
    if want_light != util::light_theme() {
        std::thread::spawn(move || util::set_light_theme(want_light));
    }
}

fn dock_options(hwnd: HWND) {
    use ui::MenuItem::*;
    let size = util::setting_num("tam_iconos", 48);
    // agrupado en submenus para que el menu no quede enorme
    let sizes = [
        Checked(1, "Chicos", size == 40),
        Checked(2, "Medianos", size == 48),
        Checked(3, "Grandes", size == 60),
        Checked(4, "Muy grandes", size == 72),
    ];
    let dock = [
        Checked(5, "Efecto lupa", util::setting("lupa", true)),
        Checked(6, "Ocultar cuando una ventana lo tape", util::setting("ocultar_dock", true)),
        Checked(7, "Reservar espacio (las ventanas no lo tapan)", util::setting("reservar_espacio", false)),
        Checked(8, "Pila de Descargas", util::setting("pila_descargas", true)),
        Checked(13, "Con dos pantallas, seguir al mouse", util::setting("dock_sigue_mouse", true)),
    ];
    let desk = [
        Checked(16, "Ocultar iconos del escritorio", !desktopmenu::icons_visible()),
        Checked(15, "Menú de Mac con clic derecho (iconos ocultos)", util::setting("menu_escritorio", true)),
        Checked(9, "Esquinas activas (arriba y abajo a la izquierda)", util::setting("esquinas", false)),
    ];
    let look = [
        Checked(10, "Claro de día, oscuro de noche", util::setting("tema_auto", false)),
        Checked(17, "Animaciones suaves (gasta un poco más)", util::animations()),
    ];
    let system = [
        Checked(14, "Abrir Finder en vez del Explorador", util::setting("finder_en_vez_explorador", false)),
        Checked(11, "Apps en segundo plano en la barra de arriba", util::setting("bandeja_en_barra", true)),
        Checked(12, "App Nap con batería", util::setting("app_nap", true)),
    ];
    let items = [
        Sub("Tamaño de los iconos", &sizes),
        Sub("Dock", &dock),
        Sub("Escritorio", &desk),
        Sub("Apariencia", &look),
        Sub("Sistema", &system),
    ];
    let (x, y) = ui::cursor();
    let id = ui::popup(hwnd, &items, x, y, false);
    apply_option(hwnd, id);
}

pub fn dock_hwnd() -> HWND {
    DOCK_HWND.load(std::sync::atomic::Ordering::SeqCst) as HWND
}

/// cambia una opcion del dock (lo usan el menu y la ventana de Ajustes) y la aplica
pub fn apply_option(hwnd: HWND, id: usize) {
    match id {
        1..=4 => util::set_setting_num("tam_iconos", [40, 48, 60, 72][id - 1]),
        5 => util::set_setting("lupa", !util::setting("lupa", true)),
        17 => util::set_animations(!util::animations()),
        6 => util::set_setting("ocultar_dock", !util::setting("ocultar_dock", true)),
        7 => util::set_setting("reservar_espacio", !util::setting("reservar_espacio", false)),
        8 => util::set_setting("pila_descargas", !util::setting("pila_descargas", true)),
        18 => util::set_setting("pila_escritorio", !util::setting("pila_escritorio", false)),
        14 => util::set_setting("finder_en_vez_explorador", !util::setting("finder_en_vez_explorador", false)),
        15 => util::set_setting("menu_escritorio", !util::setting("menu_escritorio", true)),
        16 => desktopmenu::toggle_icons(),
        13 => {
            let on = !util::setting("dock_sigue_mouse", true);
            util::set_setting("dock_sigue_mouse", on);
            if !on {
                // de regreso a la pantalla principal
                let p = primary_rect();
                if !same_rect(&p, &monitor_rect()) {
                    move_to_monitor(hwnd, p);
                }
            }
        }
        9 => util::set_setting("esquinas", !util::setting("esquinas", false)),
        10 => {
            util::set_setting("tema_auto", !util::setting("tema_auto", false));
            auto_theme_tick();
        }
        11 => {
            util::set_setting("bandeja_en_barra", !util::setting("bandeja_en_barra", true));
            menubar::tray_setting_changed();
            return;
        }
        12 => {
            util::set_setting("app_nap", !util::setting("app_nap", true));
            appnap::tick(false);
            return;
        }
        _ => return,
    }
    // aplicar
    load_opts();
    with_app(|a| {
        a.icon_cache.clear();
        a.surface = None;
    });
    unsafe { register_appbar(hwnd) };
    setup_edge_timer(hwnd);
    autohide_check(hwnd);
    rebuild();
    draw();
}

fn move_to_monitor(hwnd: HWND, mon: RECT) {
    CUR_MON.with(|c| c.set(mon));
    with_app(|a| {
        let dpi = ui::dpi_of_monitor(&mon);
        if (dpi - a.dpi).abs() > 0.01 {
            a.icon_cache.clear(); // otra escala: iconos al tamaño de ese monitor
        }
        a.dpi = dpi;
        a.surface = None;
        a.slide = 0.0; // aparece de una vez, sin animacion rara
        a.slide_target = 0.0;
    });
    unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
    unsafe { register_appbar(hwnd) };
    rebuild();
    draw();
}

/// revisar la orilla solo si hay mas de un monitor (con uno solo no hace falta gastar nada)
fn setup_edge_timer(hwnd: HWND) {
    unsafe {
        let follow = ui::monitors().len() > 1 && util::setting("dock_sigue_mouse", true);
        if follow || util::setting("ocultar_dock", true) || util::setting("esquinas", false) {
            SetTimer(hwnd, TIMER_EDGE, 150, None);
        } else {
            KillTimer(hwnd, TIMER_EDGE);
        }
    }
}

fn dock_height(dpi: f32) -> f32 {
    (ICON() + PAD * 2.0 + DOT) * dpi
}

fn window_height(dpi: f32) -> f32 {
    (ICON() * MAG() + PAD * 2.0 + DOT + 6.0 + LABEL_H + FLOAT) * dpi
}

fn draw() {
    with_app(|a| {
        let m = monitor_rect();
        let (w, h) = ((m.right - m.left) as u32, window_height(a.dpi).ceil() as u32);
        let y = m.bottom - h as i32 + (a.slide * h as f32) as i32; // escondido: se va hacia abajo
        let s = a.dpi;
        // lugares de los iconos, con su tamaño actual (la lupa los agranda)
        let n = a.items.len();
        let sep_at = a.items.iter().position(|i| matches!(i.pin, Pin::None));
        let sizes: Vec<f32> = a.items.iter().map(|i| ICON() * s * i.scale).collect();
        let sep_w = if sep_at.is_some() && sep_at != Some(0) { GAP * s * 2.0 } else { 0.0 };
        let total: f32 = sizes.iter().sum::<f32>() + GAP * s * (n.saturating_sub(1)) as f32 + sep_w;
        let mut x = w as f32 / 2.0 - total / 2.0;
        let base = h as f32 - PAD * s - DOT * s - FLOAT * s; // donde se apoyan los iconos
        let mut rects = Vec::with_capacity(n);
        let mut sep_x = None;
        for (i, sz) in sizes.iter().enumerate() {
            if Some(i) == sep_at && i > 0 {
                // la rayita va a la mitad entre las ancladas y las que solo estan abiertas
                sep_x = Some(x + (sep_w - GAP * s) / 2.0);
                x += sep_w;
            }
            rects.push((x, base - sz, *sz, *sz));
            x += sz + GAP * s;
        }
        let bg = (
            w as f32 / 2.0 - total / 2.0 - PAD * s,
            h as f32 - dock_height(s) - FLOAT * s,
            total + PAD * s * 2.0,
            dock_height(s),
        );
        let surf = a.surface.get_or_insert_with(|| render::Surface::new(w, h));
        if surf.width() != w || surf.height() != h {
            *surf = render::Surface::new(w, h);
        }
        let fg = unsafe { GetForegroundWindow() };
        let frame = render::Frame {
            light: a.light,
            scale: s,
            background: bg,
            separator: sep_x.map(|x| (x, bg.1 + PAD * s, bg.3 - PAD * s * 2.0)),
            icons: a.items.iter().zip(rects.iter()).map(|(it, r)| render::IconDraw {
                rect: match a.bouncing.get(&it.launch) {
                    // salta: medio segundo por rebote, cada vez un poco mas bajito
                    Some(t0) => {
                        let t = t0.elapsed().as_secs_f32();
                        let k = (t / 0.5).fract();
                        let hgt = ICON() * s * 0.35 * (1.0 - (t / 3.0).min(0.6));
                        (r.0, r.1 - hgt * (k * std::f32::consts::PI).sin(), r.2, r.3)
                    }
                    None => *r,
                },
                pixmap: it.icon.as_ref(),
                running: !it.windows.is_empty(),
                active: it.windows.contains(&fg),
                dot_y: base + DOT * s * 0.55,
                badge: if matches!(it.special, Special::Downloads) { a.new_downloads } else { 0 },
            }).collect(),
            label: a.hover.filter(|_| a.mouse.is_some()).and_then(|i| {
                let r = rects.get(i)?;
                Some((a.items.get(i)?.name.clone(), r.0 + r.2 / 2.0, r.1 - 8.0 * s))
            }),
        };
        surf.paint(&frame);
        surf.show(a.hwnd, m.left, y);
        a.rects = rects;
    });
}

// ---------- lupa ----------

fn update_targets() {
    with_app(|a| {
        let s = a.dpi;
        let Some((mx, my)) = a.mouse else {
            for it in a.items.iter_mut() { it.target = 1.0; }
            return;
        };
        let m = monitor_rect();
        let h = window_height(s);
        let in_zone = my > h - dock_height(s) - ICON() * s * (MAG() - 1.0);
        // centros sin lupa (asi la lupa no "persigue" al mouse)
        let n = a.items.len() as f32;
        let sep_at = a.items.iter().position(|i| matches!(i.pin, Pin::None)).filter(|&i| i > 0);
        let sep_w = if sep_at.is_some() { GAP * s * 2.0 } else { 0.0 };
        let total = ICON() * s * n + GAP * s * (n - 1.0).max(0.0) + sep_w;
        let start = (m.right - m.left) as f32 / 2.0 - total / 2.0;
        for (i, it) in a.items.iter_mut().enumerate() {
            let extra = if sep_at.map(|p| i >= p).unwrap_or(false) { sep_w } else { 0.0 };
            let c = start + extra + (ICON() * s + GAP * s) * i as f32 + ICON() * s / 2.0;
            let d = (mx - c).abs() / (ICON() * s);
            it.target = if in_zone { 1.0 + (MAG() - 1.0) * (-(d * d) / (2.0 * 1.15 * 1.15)).exp() } else { 1.0 };
        }
    });
}

/// un paso de animacion; devuelve si todavia falta moverse
fn step() -> bool {
    with_app(|a| {
        let mut moving = false;
        let smooth = util::animations();
        for it in a.items.iter_mut() {
            let d = it.target - it.scale;
            if smooth && d.abs() > 0.004 {
                it.scale += d * 0.35;
                moving = true;
            } else {
                it.scale = it.target;
            }
        }
        moving
    })
    .unwrap_or(false)
}

fn start_anim(hwnd: HWND) {
    let need = with_app(|a| {
        if a.animating { false } else { a.animating = true; true }
    }).unwrap_or(false);
    if need {
        unsafe { SetTimer(hwnd, TIMER_ANIM, 15, None) };
    }
}

fn hit(x: f32, y: f32) -> Option<usize> {
    with_app(|a| a.rects.iter().position(|r| x >= r.0 - 4.0 && x <= r.0 + r.2 + 4.0 && y >= r.1 && y <= r.1 + r.3 + DOT * a.dpi * 2.0)).flatten()
}

// ---------- acciones ----------

fn activate(i: usize) {
    let info = with_app(|a| a.items.get(i).map(|it| (it.windows.clone(), it.launch.clone(), it.special))).flatten();
    let Some((wins, launch, special)) = info else { return };
    match special {
        Special::Launchpad => return launchpad::toggle(),
        Special::Trash => return ui::open("shell:RecycleBinFolder"),
        Special::Downloads | Special::Desktop => {
            // la pila sale justo arriba de su icono
            let pos = with_app(|a| {
                let r = a.rects.get(i)?;
                let m = monitor_rect();
                Some((m.left + (r.0 + r.2 / 2.0) as i32, m.bottom - dock_height(a.dpi) as i32))
            })
            .flatten();
            let kind = if matches!(special, Special::Desktop) { stack::Kind::Desktop } else { stack::Kind::Downloads };
            if let Some((x, y)) = pos {
                stack::toggle(kind, x, y);
            }
            if kind == stack::Kind::Downloads {
                downloads_seen();
            }
            return;
        }
        Special::No => {}
    }
    // "Abrir Finder en vez del Explorador": el icono del Explorador abre Finder
    let is_explorer = launch.to_lowercase().ends_with("explorer.exe") || launch.to_lowercase().contains("explorador de archivos") || launch.to_lowercase().contains("file explorer");
    if is_explorer && util::setting("finder_en_vez_explorador", false) {
        finder::open(None);
        return;
    }
    unsafe {
        if wins.is_empty() {
            ui::open(&launch);
            if util::setting("rebote", false) {
                with_app(|a| a.bouncing.insert(launch.clone(), std::time::Instant::now()));
                SetTimer(with_app(|a| a.hwnd).unwrap_or(std::ptr::null_mut()), TIMER_BOUNCE, 16, None);
            }
            return;
        }
        let fg = GetForegroundWindow();
        if wins.contains(&fg) {
            minfx::minimize(fg); // ya estaba al frente: se minimiza
        } else {
            ui::bring_front(wins[0]);
        }
    }
}

fn autostart_on() -> bool {
    util::reg_get_string(RUN_KEY, "MacDockRust").is_some()
}

fn set_autostart(on: bool) {
    if on {
        let exe = std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        util::reg_set_string(RUN_KEY, "MacDockRust", &format!("\"{}\"", exe));
        // en lugar del clasico (si no, abririan los dos al prender la compu)
        util::reg_delete(RUN_KEY, "MacDock");
        let _ = std::fs::write(data_dir().join("no-iniciar-con-windows.txt"), "MacDock Rust abre al iniciar en su lugar");
    } else {
        util::reg_delete(RUN_KEY, "MacDockRust");
    }
}

/// regresar al clasico: el vuelve a abrir con Windows, este ya no, y se cambia uno por otro ahorita
fn back_to_classic(hwnd: HWND) {
    let classic = data_dir().join("MacDock.exe");
    if !classic.exists() {
        unsafe {
            MessageBoxW(hwnd, wide("No encontré el MacDock clásico instalado.\nInstálalo con \"Instalar MacDock.exe\".").as_ptr(), wide("MacDock Rust").as_ptr(), MB_OK | MB_ICONINFORMATION);
        }
        return;
    }
    let c = classic.to_string_lossy().into_owned();
    util::reg_delete(RUN_KEY, "MacDockRust");
    let _ = std::fs::remove_file(data_dir().join("no-iniciar-con-windows.txt"));
    util::reg_set_string(RUN_KEY, "MacDock", &format!("\"{}\"", c));
    unsafe {
        DestroyWindow(hwnd); // primero se regresa la barra y se suelta el espacio
        ShellExecuteW(std::ptr::null_mut(), wide("open").as_ptr(), wide(&c).as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL);
    }
}

fn pin(i: usize, on: bool) {
    let info = with_app(|a| a.items.get(i).map(|it| (it.pin.clone(), it.exe.clone()))).flatten();
    let Some((p, exe)) = info else { return };
    if on {
        let mut list = std::fs::read_to_string(pins_file()).unwrap_or_default();
        if !list.to_lowercase().lines().any(|l| l.trim() == exe) {
            list.push_str(&exe);
            list.push('\n');
            let _ = std::fs::create_dir_all(data_dir());
            let _ = std::fs::write(pins_file(), list);
        }
    } else {
        match p {
            Pin::Lnk(path) => {
                // no se borra: se guarda aparte por si la quieres de regreso
                let dir = data_dir().join("Apps").join("quitadas");
                let _ = std::fs::create_dir_all(&dir);
                if let Some(name) = path.file_name() {
                    let _ = std::fs::rename(&path, dir.join(name));
                }
            }
            Pin::Extra(e) => {
                let list = std::fs::read_to_string(pins_file()).unwrap_or_default();
                let keep: Vec<&str> = list.lines().filter(|l| !l.trim().eq_ignore_ascii_case(&e)).collect();
                let _ = std::fs::write(pins_file(), keep.join("\n") + "\n");
            }
            Pin::None | Pin::Fixed => {}
        }
    }
    rebuild();
    draw();
}

fn context_menu(hwnd: HWND, item: Option<usize>) {
    use ui::MenuItem::*;
    const CLOSE: usize = 10;
    const PIN: usize = 11;
    const UNPIN: usize = 12;
    const MINIMIZE: usize = 13;
    const EMPTY_TRASH: usize = 14;
    const OPEN: usize = 15;
    const AUTO: usize = 20;
    const QUIT: usize = 21;
    const CLASSIC: usize = 22;
    const SPOT: usize = 23;
    const PAD: usize = 24;
    const MACBTN: usize = 25;
    const ACTIVITY: usize = 26;
    const TURBO: usize = 61;
    const SETTINGS: usize = 62;
    const DOCKER: usize = 63;
    const START_MENU: usize = 64;
    const GAME: usize = 27;
    const OPTIMIZE: usize = 28;
    const FOCUS: usize = 29;
    const CLOCK: usize = 30;
    const WIDGETS: usize = 31;
    const WALLPAPER: usize = 32;
    const NEW_WIN: usize = 33;
    const OPTIONS: usize = 34;
    const MAC_APPS: usize = 35;
    const FINDER: usize = 36;
    let info = item.and_then(|i| {
        with_app(|a| a.items.get(i).map(|it| (it.name.clone(), it.windows.clone(), it.pin.clone(), it.special))).flatten()
    });
    let auto = autostart_on();
    let mut items: Vec<ui::MenuItem> = Vec::new();
    if let Some((name, wins, pin, special)) = &info {
        items.push(Disabled(name));
        items.push(Sep);
        match special {
            Special::Trash => {
                items.push(Item(OPEN, "Abrir"));
                items.push(Item(EMPTY_TRASH, "Vaciar papelera…"));
            }
            Special::Launchpad => {
                items.push(Item(PAD, "Abrir Launchpad"));
                items.push(Item(START_MENU, "Menú Inicio de Windows"));
            }
            Special::Downloads | Special::Desktop => {
                items.push(Item(OPEN, if matches!(special, Special::Desktop) { "Ver escritorio" } else { "Ver descargas" }));
                items.push(Item(NEW_WIN, "Abrir en el Explorador"));
            }
            Special::No => {
                if !wins.is_empty() {
                    items.push(Item(NEW_WIN, "Nueva ventana"));
                    items.push(Item(MINIMIZE, if wins.len() > 1 { "Minimizar todas" } else { "Minimizar" }));
                    items.push(Item(CLOSE, if wins.len() > 1 { "Cerrar todas las ventanas" } else { "Cerrar" }));
                } else {
                    items.push(Item(OPEN, "Abrir"));
                }
                match pin {
                    Pin::None => items.push(Item(PIN, "Dejar en el dock")),
                    Pin::Fixed => {}
                    _ => items.push(Item(UNPIN, "Quitar del dock")),
                }
            }
        }
        items.push(Sep);
    }
    // menu corto: lo demas esta en la ventana de Ajustes (con interruptores)
    if docker_running() {
        items.push(Item(DOCKER, "Apagar Docker y WSL (libera memoria)"));
    }
    items.push(Item(SETTINGS, "Ajustes de MacDock…"));
    items.push(Item(ACTIVITY, "Monitor de Actividad"));
    items.push(Item(FINDER, "Finder"));
    items.push(Sep);
    items.push(Item(QUIT, "Salir y volver a la barra de Windows"));
    // el menu sale arriba del dock (antes se encimaba con los iconos)
    let (x, _) = ui::cursor();
    let dpi = with_app(|a| a.dpi).unwrap_or(1.0);
    let y = monitor_rect().bottom - (dock_height(dpi) + (FLOAT + 8.0) * dpi) as i32;
    let cmd = ui::popup(hwnd, &items, x, y, false);
    let wins = info.as_ref().map(|i| i.1.clone()).unwrap_or_default();
    unsafe {
        match cmd {
            CLOSE => {
                for h in wins {
                    PostMessageW(h, WM_CLOSE, 0, 0);
                }
            }
            MINIMIZE => {
                for (k, h) in wins.into_iter().enumerate() {
                    if k == 0 {
                        minfx::minimize(h); // la primera con animacion (si esta prendida)
                        continue;
                    }
                    ShowWindow(h, SW_MINIMIZE);
                }
            }
            OPEN => activate(item.unwrap_or(0)),
            EMPTY_TRASH => {
                // Windows pregunta antes de borrar para siempre
                windows_sys::Win32::UI::Shell::SHEmptyRecycleBinW(hwnd, std::ptr::null(), 0);
                refresh_trash(true);
            }
            PIN => pin(item.unwrap_or(0), true),
            UNPIN => pin(item.unwrap_or(0), false),
            SPOT => spotlight::toggle(),
            PAD => launchpad::toggle(),
            AUTO => set_autostart(!auto),
            ACTIVITY => activity::open(),
            TURBO => turbo::open(),
            OPTIONS => dock_options(hwnd),
            SETTINGS => settings::open(),
            DOCKER => stop_docker(hwnd),
            START_MENU => {
                // como presionar la tecla de Windows
                use windows_sys::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT, INPUT_KEYBOARD, KEYEVENTF_KEYUP};
                let mut inp: [INPUT; 2] = std::mem::zeroed();
                inp[0].r#type = INPUT_KEYBOARD;
                inp[0].Anonymous.ki.wVk = 0x5B;
                inp[1].r#type = INPUT_KEYBOARD;
                inp[1].Anonymous.ki.wVk = 0x5B;
                inp[1].Anonymous.ki.dwFlags = KEYEVENTF_KEYUP;
                SendInput(2, inp.as_ptr(), std::mem::size_of::<INPUT>() as i32);
            }
            FINDER => finder::open(None),
            MAC_APPS => {
                let (x, y) = ui::cursor();
                macbuttons::choose_menu(hwnd, x, y);
            }
            NEW_WIN => {
                let target = item.and_then(|i| with_app(|a| a.items.get(i).map(|it| (it.special, it.exe.clone(), it.launch.clone()))).flatten());
                match target {
                    Some((Special::Downloads, _, _)) => ui::run("explorer.exe", &format!("\"{}\"", util::downloads_dir())),
                    Some((Special::Desktop, _, _)) => ui::run("explorer.exe", &format!("\"{}\"", stack::desktop_dir())),
                    // otra ventana de la misma app (casi todas abren una nueva si la vuelves a abrir)
                    Some((_, exe, launch)) => ui::open(if exe.is_empty() { &launch } else { &exe }),
                    None => {}
                }
            }
            OPTIMIZE => optimize::open(),
            FOCUS => focus::open(),
            CLOCK => clockapp::open(),
            WIDGETS => {
                let (x, y) = ui::cursor();
                widgets::menu_at(hwnd, x, y - 10, None);
            }
            WALLPAPER => {
                let (x, y) = ui::cursor();
                wallpaper::menu(hwnd, x, y);
            }
            GAME => {
                let on = !util::setting("modo_juego", true);
                util::set_setting("modo_juego", on);
                if !on {
                    gamemode::shutdown();
                }
            }
            MACBTN => {
                let on = !macbuttons::is_enabled();
                macbuttons::set_enabled(on);
                util::set_setting("botones_mac", on);
            }
            QUIT => {
                DestroyWindow(hwnd);
            }
            CLASSIC => back_to_classic(hwnd),
            _ => {}
        }
    }
}

fn trash_full() -> bool {
    unsafe {
        let mut q: windows_sys::Win32::UI::Shell::SHQUERYRBINFO = std::mem::zeroed();
        q.cbSize = std::mem::size_of::<windows_sys::Win32::UI::Shell::SHQUERYRBINFO>() as u32;
        windows_sys::Win32::UI::Shell::SHQueryRecycleBinW(std::ptr::null(), &mut q) == 0 && q.i64NumItems > 0
    }
}

/// si la papelera paso de vacia a llena (o al reves), cambia su icono
fn refresh_trash(force: bool) {
    let full = trash_full();
    let changed = with_app(|a| {
        let c = a.trash_full != full || force;
        a.trash_full = full;
        if c {
            a.icon_cache.remove("::trash");
        }
        c
    })
    .unwrap_or(false);
    if changed {
        rebuild();
        draw();
    }
}

/// un dibujo propio para el icono de Launchpad: cuadritos de colores sobre un fondo oscuro
fn launchpad_icon() -> Pixmap {
    let mut pm = Pixmap::new(256, 256).unwrap();
    render::fill_rounded(&mut pm, (16.0, 16.0, 224.0, 224.0), 52.0, [44, 44, 52, 255]);
    let colors = [
        [255, 95, 87, 255], [255, 189, 46, 255], [40, 200, 64, 255],
        [10, 132, 255, 255], [191, 90, 242, 255], [255, 55, 95, 255],
        [100, 210, 255, 255], [255, 159, 10, 255], [48, 209, 88, 255],
    ];
    for (i, c) in colors.iter().enumerate() {
        let (cx, cy) = ((i % 3) as f32, (i / 3) as f32);
        render::fill_rounded(&mut pm, (52.0 + cx * 54.0, 52.0 + cy * 54.0, 42.0, 42.0), 11.0, *c);
    }
    pm
}

/// el titulo de la ventana activa: solo se escucha a esa app (escuchar a todas gastaria de mas)
fn watch_titles(fg: HWND) {
    unsafe {
        if let Some(old) = with_app(|a| std::mem::replace(&mut a.name_hook, std::ptr::null_mut())) {
            if !old.is_null() {
                UnhookWinEvent(old);
            }
        }
        if fg.is_null() {
            return;
        }
        let pid = util::window_pid(fg);
        if pid == 0 || pid == util::my_pid() {
            return;
        }
        let h = SetWinEventHook(EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_NAMECHANGE, std::ptr::null_mut(), Some(win_event), pid, 0, WINEVENT_OUTOFCONTEXT);
        with_app(|a| a.name_hook = h);
    }
}

// ---------- reservar espacio abajo (las ventanas maximizadas no quedan detras del dock) ----------

unsafe fn appbar_data(hwnd: HWND) -> APPBARDATA {
    let mut abd: APPBARDATA = std::mem::zeroed();
    abd.cbSize = std::mem::size_of::<APPBARDATA>() as u32;
    abd.hWnd = hwnd;
    abd
}

unsafe fn register_appbar(hwnd: HWND) {
    let mut abd = appbar_data(hwnd);
    abd.uCallbackMessage = WM_APPBAR;
    SHAppBarMessage(ABM_NEW, &mut abd);
    let dpi = with_app(|a| a.dpi).unwrap_or(1.0);
    let m = monitor_rect();
    abd.uEdge = ABE_BOTTOM;
    // "Reservar espacio" apagado o dock que se esconde: no aparta nada (las ventanas usan toda la pantalla)
    let reserve = util::setting("reservar_espacio", false) && !util::setting("ocultar_dock", true);
    let hh = if reserve { dock_height(dpi) as i32 + (4.0 * dpi) as i32 } else { 0 };
    abd.rc = RECT { left: m.left, right: m.right, top: m.bottom - hh, bottom: m.bottom };
    SHAppBarMessage(ABM_QUERYPOS, &mut abd);
    SHAppBarMessage(ABM_SETPOS, &mut abd);
}

fn set_full_hidden(hwnd: HWND, hide: bool) {
    let changed = with_app(|a| {
        if a.hidden_full == hide { false } else { a.hidden_full = hide; true }
    }).unwrap_or(false);
    if changed {
        unsafe { ShowWindow(hwnd, if hide { SW_HIDE } else { SW_SHOWNOACTIVATE }) };
        if hide {
            with_app(|a| a.surface = None); // se suelta la memoria del dibujo mientras juegas
        } else {
            gamemode::unboost();
            draw();
        }
    }
}

// ---------- avisos de Windows ----------

thread_local! {
    /// ultima ventana revisada y si estaba a pantalla completa
    static LAST_FULL: std::cell::Cell<(usize, bool)> = const { std::cell::Cell::new((0, false)) };
}

/// programas que ponen una ventana encima un momento (capturas de pantalla): no cambian si hay pantalla completa
fn is_overlay(hwnd: HWND) -> bool {
    let path = util::process_path(util::window_pid(hwnd)).to_lowercase();
    let file = std::path::Path::new(&path).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    matches!(file.as_str(), "snippingtool.exe" | "screenclippinghost.exe" | "sharex.exe" | "lightshot.exe" | "greenshot.exe" | "screensketch.exe" | "powertoys.screenruler.exe")
}

/// revisa cada segundo la ventana activa: un video que pasa a pantalla completa (YouTube con F o doble clic)
/// sigue siendo la misma ventana, asi que Windows no avisa nada
fn fullscreen_poll(me: HWND) {
    let fg = unsafe { GetForegroundWindow() };
    if fg.is_null() || is_overlay(fg) {
        return;
    }
    let full = winlist::is_fullscreen(fg);
    if LAST_FULL.with(|l| l.get()) != (fg as usize, full) {
        apply_fullscreen(me, fg);
    }
}

fn apply_fullscreen(me: HWND, hwnd: HWND) {
    let full = winlist::is_fullscreen(hwnd);
    LAST_FULL.with(|l| l.set((hwnd as usize, full)));
    let on_dock_monitor = !full || same_rect(&ui::monitor_of(hwnd).rcMonitor, &monitor_rect());
    set_full_hidden(me, full && on_dock_monitor);
    // la barra de arriba de ese monitor tambien se quita, y Alt+Tab vuelve a ser el de Windows (para no sacarte del juego)
    menubar::set_full_for(hwnd, full);
    switcher::set_enabled(!full);
    macbuttons::set_paused(full);
    banner::set_quiet(full);
    widgets::set_paused(full);
    if full {
        // a un juego se le da prioridad (a navegadores y reproductores de video no hace falta)
        let pid = util::window_pid(hwnd);
        let path = util::process_path(pid).to_lowercase();
        let stem = std::path::Path::new(&path).file_stem().map(|x| x.to_string_lossy().into_owned()).unwrap_or_default();
        let not_game = ["chrome", "msedge", "firefox", "brave", "opera", "vivaldi", "vlc", "mpc-hc64", "mpc-be64", "powerpnt", "explorer", "applicationframehost"];
        if winlist::is_game_path(&path) || !not_game.contains(&stem.as_str()) {
            gamemode::boost(pid);
        }
    } else {
        gamemode::unboost();
    }
}

unsafe extern "system" fn win_event(_h: HWINEVENTHOOK, event: u32, hwnd: HWND, id_object: i32, id_child: i32, _t: u32, _ms: u32) {
    if id_object != OBJID_WINDOW || id_child != 0 {
        return;
    }
    let Some(me) = with_app(|a| a.hwnd) else { return };
    if event == EVENT_OBJECT_SHOW {
        let c = winlist::class_of(hwnd);
        if c == "Shell_TrayWnd" || c == "Shell_SecondaryTrayWnd" {
            taskbar::keep_hidden(); // Windows volvio a mostrar su barra: se esconde de inmediato
            return;
        }
    }
    if event == EVENT_OBJECT_NAMECHANGE {
        menubar::on_name_change(hwnd);
        return;
    }
    if event == EVENT_SYSTEM_FOREGROUND {
        // juego o video a pantalla completa: el dock y la barra se quitan del camino
        // (las capturas de pantalla ponen su propia ventana encima: no cuentan como salir del video)
        if !is_overlay(hwnd) {
            apply_fullscreen(me, hwnd);
        }
        menubar::on_foreground(hwnd);
        watch_titles(hwnd);
        if !with_app(|a| a.hidden_full).unwrap_or(false) {
            draw(); // para mover el puntito de la app activa
        }
    }
    // esperar un momento y revisar una sola vez aunque lleguen muchos avisos juntos
    SetTimer(me, TIMER_REFRESH, 150, None);
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_LBUTTONDOWN => {
            preview::hide();
            let (x, y) = ((lp & 0xFFFF) as i16 as f32, ((lp >> 16) & 0xFFFF) as i16 as f32);
            if let Some(i) = hit(x, y) {
                PRESS.with(|c| c.set(Some(Press { idx: i, x, y, dragging: false })));
                windows_sys::Win32::UI::Input::KeyboardAndMouse::SetCapture(hwnd);
            }
            0
        }
        WM_MOUSEMOVE if PRESS.with(|c| c.get()).is_some() => {
            let (x, y) = ((lp & 0xFFFF) as i16 as f32, ((lp >> 16) & 0xFFFF) as i16 as f32);
            let p = PRESS.with(|c| c.get()).unwrap();
            let pinned = with_app(|a| a.items.get(p.idx).map(is_pinned)).flatten().unwrap_or(false);
            if !p.dragging && pinned && ((x - p.x).abs() > 8.0 || (y - p.y).abs() > 8.0) {
                PRESS.with(|c| c.set(Some(Press { dragging: true, ..p })));
            }
            if PRESS.with(|c| c.get()).map(|p| p.dragging).unwrap_or(false) {
                drag_to(x);
            }
            0
        }
        WM_DROPFILES => {
            dropped(hwnd, wp as windows_sys::Win32::UI::Shell::HDROP);
            0
        }
        WM_MOUSEMOVE => {
            let (x, y) = ((lp & 0xFFFF) as i16 as f32, ((lp >> 16) & 0xFFFF) as i16 as f32);
            let first = with_app(|a| { let f = a.mouse.is_none(); a.mouse = Some((x, y)); f }).unwrap_or(false);
            if first {
                let mut tme = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                TrackMouseEvent(&mut tme);
            }
            let hv = hit(x, y);
            let changed = with_app(|a| { let c = a.hover != hv; a.hover = hv; c }).unwrap_or(false);
            update_targets();
            start_anim(hwnd);
            if changed {
                draw();
                preview_for(hv);
            }
            0
        }
        WM_MOUSELEAVE => {
            preview::target(None); // se va sola si el mouse no llega a la vista previa
            with_app(|a| { a.mouse = None; a.hover = None; });
            update_targets();
            start_anim(hwnd);
            0
        }
        WM_LBUTTONUP => {
            let (x, y) = ((lp & 0xFFFF) as i16 as f32, ((lp >> 16) & 0xFFFF) as i16 as f32);
            let press = PRESS.with(|c| c.take());
            windows_sys::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
            match press {
                Some(p) if p.dragging => save_order(), // lo soltaste en su nuevo lugar
                _ => {
                    if let Some(i) = hit(x, y) {
                        activate(i);
                    }
                }
            }
            0
        }
        WM_RBUTTONUP => {
            preview::hide();
            let (x, y) = ((lp & 0xFFFF) as i16 as f32, ((lp >> 16) & 0xFFFF) as i16 as f32);
            context_menu(hwnd, hit(x, y));
            0
        }
        WM_TIMER => {
            match wp {
                TIMER_ANIM => {
                    let moving = step();
                    draw();
                    if !moving {
                        KillTimer(hwnd, TIMER_ANIM); // quieto: cero trabajo
                        with_app(|a| a.animating = false);
                    }
                }
                TIMER_BOUNCE => {
                    // deja de rebotar cuando ya salio su ventana (o a los pocos segundos)
                    let left = with_app(|a| {
                        let open: std::collections::HashSet<String> = a.items.iter().filter(|i| !i.windows.is_empty()).map(|i| i.launch.clone()).collect();
                        a.bouncing.retain(|k, t| {
                            let e = t.elapsed().as_secs_f32();
                            // termina el rebote que va (para no quedarse en el aire) y luego para
                            !(e > 3.0 || (open.contains(k) && (e / 0.5).fract() < 0.1 && e > 0.5))
                        });
                        a.bouncing.len()
                    })
                    .unwrap_or(0);
                    draw();
                    if left == 0 {
                        KillTimer(hwnd, TIMER_BOUNCE);
                    }
                }
                TIMER_REFRESH => {
                    KillTimer(hwnd, TIMER_REFRESH);
                    rebuild();
                    update_targets();
                    draw();
                }
                TIMER_TASKBAR => {
                    taskbar::keep_hidden();
                    fullscreen_poll(hwnd);
                    // menu de Mac en el escritorio: revisar el boton derecho solo si hace falta
                    let want = !with_app(|a| a.hidden_full).unwrap_or(true) && desktopmenu::wanted();
                    if want != RMB_ON.with(|r| r.get()) {
                        RMB_ON.with(|r| r.set(want));
                        if want {
                            SetTimer(hwnd, TIMER_RMB, 40, None);
                        } else {
                            KillTimer(hwnd, TIMER_RMB);
                        }
                    }
                }
                TIMER_RMB => desktopmenu::tick(hwnd),
                TIMER_EDGE => edge_check(hwnd),
                TIMER_SLIDE => slide_step(hwnd),
                TIMER_WATCH => {
                    let paused = with_app(|a| a.hidden_full).unwrap_or(false);
                    optimize::watchdog_tick(paused);
                    if !paused {
                        switcher::retry(); // por si el programa que tenia Alt+Tab ya lo solto
                    }
                    appnap::tick(paused);
                    gamemode::tick();
                    if !paused {
                        check_downloads();
                        import_taskbar_pins();
                    }
                }
                TIMER_TRASH => {
                    if !with_app(|a| a.hidden_full).unwrap_or(true) {
                        refresh_trash(false);
                    }
                }
                _ => {}
            }
            0
        }
        WM_APPBAR => {
            // el aviso de "pantalla completa" de Windows a veces se equivoca con ventanas maximizadas:
            // MacDock lo revisa el mismo cada vez que cambias de ventana
            0
        }
        WM_DISPLAYCHANGE => {
            // se conecto o desconecto un monitor: si el del dock ya no esta, regresa al principal
            let cur = monitor_rect();
            if !ui::monitors().iter().any(|m| same_rect(m, &cur)) {
                CUR_MON.with(|c| c.set(primary_rect()));
            }
            menubar::monitors_changed();
            setup_edge_timer(hwnd);
            taskbar::hide();
            let mon = monitor_rect();
            move_to_monitor(hwnd, mon);
            0
        }
        WM_DPICHANGED | WM_SETTINGCHANGE => {
            with_app(|a| {
                a.dpi = ui::dpi_of_monitor(&monitor_rect());
                a.light = util::light_theme();
                a.icon_cache.clear();
            });
            register_appbar(hwnd);
            menubar::refresh_theme();
            macbuttons::refresh_theme();
            widgets::refresh_theme();
            rebuild();
            draw();
            0
        }
        WM_BANNER_CLEANED => {
            banner::show("Limpieza semanal lista", &format!("Se liberaron {} MB de archivos temporales viejos", wp), '\u{E74D}', banner::OnClick::Optimize);
            0
        }
        WM_QUERYENDSESSION => 1,
        WM_ENDSESSION => {
            if wp != 0 {
                gamemode::shutdown();
                taskbar::restore();
            }
            0
        }
        WM_DESTROY => {
            menubar::destroy();
            macbuttons::shutdown(); // las ventanas vuelven a tener sus bordes de Windows
            gamemode::shutdown();
            equipo::restore_power(); // el modo de energia como lo tenias
            let mut abd = appbar_data(hwnd);
            SHAppBarMessage(ABM_REMOVE, &mut abd);
            if let Some(hooks) = with_app(|a| std::mem::take(&mut a.hooks)) {
                for h in hooks {
                    UnhookWinEvent(h);
                }
            }
            focus::fix_leftover(); // si estabas concentrado, se quita el No molestar
            taskbar::restore();
            PostQuitMessage(0);
            0
        }
        _ => {
            // el Explorador se reinicio: volver a esconder su barra y reservar el espacio
            if with_app(|a| a.taskbar_created == msg && msg != 0).unwrap_or(false) {
                taskbar::hide();
                register_appbar(hwnd);
                return 0;
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
    }
}
