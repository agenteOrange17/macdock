// Las ventanas de apps abiertas (las que saldrian en la barra de tareas), agrupadas por programa.

use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
use windows_sys::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetWindow, GetWindowLongPtrW, GetWindowRect, GetWindowTextLengthW, IsWindowVisible,
    IsZoomed, GWL_EXSTYLE, GW_OWNER, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
};

use crate::util::{from_wide, my_pid, process_path, window_pid};

pub struct AppWindow {
    pub hwnd: HWND,
    pub exe: String, // ruta completa en minusculas
}

impl AppWindow {
    /// apps de la Tienda (WhatsApp, Calculadora, Fotos...): su programa vive en WindowsApps o las muestra
    /// ApplicationFrameHost, asi que su icono y su nombre salen de su identidad (AppUserModelID)
    pub fn store_launch(&self) -> Option<String> {
        if !(self.exe.contains("\\windowsapps\\") || self.exe.ends_with("\\applicationframehost.exe")) {
            return None;
        }
        crate::shell::window_app_id(self.hwnd).map(|id| format!("shell:AppsFolder\\{}", id))
    }
}

fn class_name(h: HWND) -> String {
    let mut buf = [0u16; 128];
    let n = unsafe { GetClassNameW(h, buf.as_mut_ptr(), buf.len() as i32) };
    from_wide(&buf[..n.max(0) as usize])
}

pub fn class_of(h: HWND) -> String {
    class_name(h)
}

pub fn title_of(h: HWND) -> String {
    let mut buf = [0u16; 512];
    let n = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as i32) };
    from_wide(&buf[..n.max(0) as usize])
}

fn cloaked(h: HWND) -> bool {
    let mut v: u32 = 0;
    unsafe { DwmGetWindowAttribute(h, DWMWA_CLOAKED as u32, &mut v as *mut u32 as *mut _, 4) == 0 && v != 0 }
}

/// ¿es una ventana "de app" (de las que van en la barra de tareas)?
pub fn is_app_window(h: HWND) -> bool {
    unsafe {
        if IsWindowVisible(h) == 0 || cloaked(h) {
            return false;
        }
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
        let owner = GetWindow(h, GW_OWNER);
        if ex & WS_EX_APPWINDOW == 0 && (ex & WS_EX_TOOLWINDOW != 0 || ex & WS_EX_NOACTIVATE != 0 || !owner.is_null()) {
            return false;
        }
        if GetWindowTextLengthW(h) == 0 {
            return false;
        }
        let cls = class_name(h);
        !matches!(cls.as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "Windows.UI.Core.CoreWindow")
    }
}

struct Collect {
    out: Vec<AppWindow>,
    me: u32,
}

unsafe extern "system" fn enum_cb(h: HWND, l: LPARAM) -> BOOL {
    let c = &mut *(l as *mut Collect);
    if is_app_window(h) {
        let pid = window_pid(h);
        if pid != c.me {
            let exe = process_path(pid).to_lowercase();
            if !exe.is_empty() {
                c.out.push(AppWindow { hwnd: h, exe });
            }
        }
    }
    1
}

/// como app_windows, pero tambien las que estan escondidas en la bandeja (Spotify minimizado al lado del reloj, etc.)
pub fn app_windows_all() -> Vec<AppWindow> {
    unsafe extern "system" fn cb(h: HWND, l: LPARAM) -> BOOL {
        let c = &mut *(l as *mut Collect);
        if GetWindowTextLengthW(h) > 0 && GetWindow(h, GW_OWNER).is_null() {
            let pid = window_pid(h);
            if pid != c.me {
                let exe = process_path(pid).to_lowercase();
                if !exe.is_empty() {
                    c.out.push(AppWindow { hwnd: h, exe });
                }
            }
        }
        1
    }
    let mut c = Collect { out: Vec::new(), me: my_pid() };
    unsafe { EnumWindows(Some(cb), &mut c as *mut Collect as LPARAM) };
    c.out
}

pub fn app_windows() -> Vec<AppWindow> {
    let mut c = Collect { out: Vec::new(), me: my_pid() };
    unsafe { EnumWindows(Some(enum_cb), &mut c as *mut Collect as LPARAM) };
    c.out
}

/// ¿esa ventana ocupa todo su monitor (juego, video o presentacion a pantalla completa)?
/// programas de fondos animados: ponen una ventana del tamaño de la pantalla, pero no son un juego
const WALLPAPER_APPS: [&str; 16] = [
    "wallpaper32.exe", "wallpaper64.exe", "webwallpaper32.exe", "lively.exe", "livelywpf.exe", "livelycefsharp.exe",
    "rainmeter.exe", "wallpaperengine.exe", "deskscapes.exe", "explorer.exe",
    // piezas de Windows
    "searchhost.exe", "searchapp.exe", "startmenuexperiencehost.exe", "shellexperiencehost.exe", "textinputhost.exe", "lockapp.exe",
];

/// ¿esa ventana es un juego o video a pantalla completa?
/// Solo cuenta una ventana de app de verdad (visible, de las que van en la barra de tareas), que tape todo
/// su monitor sin estar maximizada. Nunca el escritorio ni un fondo animado.
pub fn is_fullscreen(h: HWND) -> bool {
    if h.is_null() {
        return false;
    }
    unsafe {
        let cls = class_name(h);
        // el escritorio y las piezas de Windows (menu Inicio, busqueda, centro de acciones, teclado tactil):
        // algunas son del tamaño de la pantalla pero no son pantalla completa
        if matches!(cls.as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "SHELLDLL_DefView" | "Windows.UI.Core.CoreWindow" | "XamlExplorerHostIslandWindow" | "ForegroundStaging" | "MultitaskingViewFrame" | "TaskSwitcherWnd") {
            return false;
        }
        if IsWindowVisible(h) == 0 {
            return false;
        }
        // maximizada = ventana normal (los navegadores maximizados se confundian), salvo que ya no tenga barra de titulo
        let style = GetWindowLongPtrW(h, windows_sys::Win32::UI::WindowsAndMessaging::GWL_STYLE) as u32;
        use windows_sys::Win32::UI::WindowsAndMessaging::WS_CAPTION;
        if IsZoomed(h) != 0 && style & WS_CAPTION == WS_CAPTION {
            return false;
        }
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
        if ex & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) != 0 {
            return false;
        }
        let mut r: RECT = std::mem::zeroed();
        if GetWindowRect(h, &mut r) == 0 {
            return false;
        }
        let mon = MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(mon, &mut mi) == 0 {
            return false;
        }
        let m = mi.rcMonitor;
        let covers = r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom;
        if !covers {
            return false;
        }
        let path = process_path(window_pid(h)).to_lowercase();
        let file = std::path::Path::new(&path).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
        if WALLPAPER_APPS.contains(&file.as_str()) || path.contains("wallpaper") || path.contains("lively") {
            return false;
        }
        // se anota que ventana se tomo como pantalla completa (por si se equivoca, para poder revisarlo)
        thread_local! { static LAST: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) }; }
        let note = format!("pantalla completa: {} ({})", file, cls);
        LAST.with(|l| {
            if *l.borrow() != note {
                crate::util::log(&note);
                *l.borrow_mut() = note;
            }
        });
        true
    }
}

/// ¿el programa esta en una carpeta de juegos? (Steam, Epic, Riot, Xbox...)
pub fn is_game_path(path: &str) -> bool {
    let p = path.to_lowercase();
    const DIRS: [&str; 14] = [
        "\\steamapps\\common\\", "\\epic games\\", "\\riot games\\", "\\xboxgames\\", "\\modifiablewindowsapps\\",
        "\\gog galaxy\\games\\", "\\gog games\\", "\\ea games\\", "\\ubisoft game launcher\\games\\", "\\rockstar games\\",
        "\\roblox\\versions\\", "\\amazon games\\library\\", "\\battle.net\\games\\", "\\itch\\apps\\",
    ];
    DIRS.iter().any(|d| p.contains(d)) || my_games().iter().any(|g| p.ends_with(&format!("\\{}", g)))
}

/// "Mis juegos" (juegos.txt, el mismo del clasico): un programa por linea. Se lee de nuevo solo si cambio.
fn my_games() -> Vec<String> {
    thread_local! {
        static CACHE: std::cell::RefCell<(Option<std::time::SystemTime>, Vec<String>)> = const { std::cell::RefCell::new((None, Vec::new())) };
    }
    let f = crate::util::data_dir().join("juegos.txt");
    let mtime = std::fs::metadata(&f).and_then(|m| m.modified()).ok();
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        if c.0 != mtime {
            c.1 = std::fs::read_to_string(&f)
                .unwrap_or_default()
                .lines()
                .map(|l| l.trim().to_lowercase())
                .filter(|l| !l.is_empty() && !l.starts_with('#'))
                .map(|l| if l.ends_with(".exe") { l } else { format!("{}.exe", l) })
                .collect();
            c.0 = mtime;
        }
        c.1.clone()
    })
}

/// abre "Mis juegos" para escribir los que MacDock no reconozca solo
pub fn edit_my_games() {
    let f = crate::util::data_dir().join("juegos.txt");
    if !f.exists() {
        let _ = std::fs::create_dir_all(crate::util::data_dir());
        let _ = std::fs::write(&f, "# Tus juegos que MacDock no reconozca solo: un nombre de programa por linea (ej. MiJuego.exe)\r\n");
    }
    crate::ui::run("notepad.exe", &format!("\"{}\"", f.to_string_lossy()));
}
