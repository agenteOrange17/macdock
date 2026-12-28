// Ayudas compartidas por todas las ventanas: crear ventanas, menus, pantalla, teclas y abrir cosas.

use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{keybd_event, KEYEVENTF_KEYUP};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::util::wide;

pub type WndProc = unsafe extern "system" fn(HWND, u32, usize, isize) -> isize;

/// crea una ventana "en capas" (con transparencia por pixel). `activate`: si puede recibir el teclado.
pub fn layered_window(class: &str, proc_: WndProc, activate: bool) -> HWND {
    unsafe {
        let hinst = GetModuleHandleW(std::ptr::null());
        let cls = wide(class);
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(proc_),
            hInstance: hinst,
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            lpszClassName: cls.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassExW(&wc);
        let mut ex = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
        if !activate {
            ex |= WS_EX_NOACTIVATE;
        }
        CreateWindowExW(ex, cls.as_ptr(), wide("MacDock").as_ptr(), WS_POPUP, 0, 0, 1, 1, std::ptr::null_mut(), std::ptr::null_mut(), hinst, std::ptr::null())
    }
}

pub fn dpi_of(h: HWND) -> f32 {
    unsafe { GetDpiForWindow(h).max(96) as f32 / 96.0 }
}

fn info_of(mon: windows_sys::Win32::Graphics::Gdi::HMONITOR) -> MONITORINFO {
    unsafe {
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(mon, &mut mi);
        mi
    }
}

/// el monitor donde esta el mouse
pub fn cursor_monitor() -> MONITORINFO {
    let (x, y) = cursor();
    monitor_at(x, y)
}

pub fn monitor_at(x: i32, y: i32) -> MONITORINFO {
    unsafe { info_of(MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST)) }
}

/// escala (1.0 = 100%) de un monitor
pub fn dpi_of_monitor(m: &RECT) -> f32 {
    unsafe {
        let mon = MonitorFromPoint(POINT { x: m.left + 1, y: m.top + 1 }, MONITOR_DEFAULTTONEAREST);
        let (mut dx, mut dy) = (96u32, 96u32);
        if windows_sys::Win32::UI::HiDpi::GetDpiForMonitor(mon, windows_sys::Win32::UI::HiDpi::MDT_EFFECTIVE_DPI, &mut dx, &mut dy) == 0 {
            dx.max(96) as f32 / 96.0
        } else {
            1.0
        }
    }
}

/// todos los monitores (rectangulo completo), el principal primero
pub fn monitors() -> Vec<RECT> {
    unsafe extern "system" fn cb(m: windows_sys::Win32::Graphics::Gdi::HMONITOR, _dc: windows_sys::Win32::Graphics::Gdi::HDC, _r: *mut RECT, l: isize) -> i32 {
        let v = &mut *(l as *mut Vec<(bool, RECT)>);
        let mi = info_of(m);
        v.push((mi.dwFlags & 1 != 0, mi.rcMonitor));
        1
    }
    let mut v: Vec<(bool, RECT)> = Vec::new();
    unsafe { windows_sys::Win32::Graphics::Gdi::EnumDisplayMonitors(std::ptr::null_mut(), std::ptr::null(), Some(cb), &mut v as *mut _ as isize) };
    v.sort_by_key(|(p, r)| (!*p, r.left, r.top));
    v.into_iter().map(|(_, r)| r).collect()
}

pub fn monitor_of(h: HWND) -> MONITORINFO {
    unsafe {
        let mon = MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(mon, &mut mi);
        mi
    }
}

pub fn cursor() -> (i32, i32) {
    let mut p = POINT { x: 0, y: 0 };
    unsafe { GetCursorPos(&mut p) };
    (p.x, p.y)
}

pub fn lparam_xy(lp: isize) -> (f32, f32) {
    ((lp & 0xFFFF) as i16 as f32, ((lp >> 16) & 0xFFFF) as i16 as f32)
}

/// apretar y soltar teclas (por ejemplo Windows + N)
pub fn press(keys: &[u8]) {
    unsafe {
        for &k in keys {
            keybd_event(k, 0, 0, 0);
        }
        for &k in keys.iter().rev() {
            keybd_event(k, 0, KEYEVENTF_KEYUP, 0);
        }
    }
}

pub const VK_LWIN: u8 = 0x5B;

/// abre un programa, archivo, carpeta, pagina o "shell:AppsFolder\..." (apps de la Tienda)
pub fn open(target: &str) {
    unsafe {
        if target.to_ascii_lowercase().starts_with("shell:") {
            let args = format!("\"{}\"", target);
            ShellExecuteW(std::ptr::null_mut(), wide("open").as_ptr(), wide("explorer.exe").as_ptr(), wide(&args).as_ptr(), std::ptr::null(), SW_SHOWNORMAL);
        } else {
            ShellExecuteW(std::ptr::null_mut(), wide("open").as_ptr(), wide(target).as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL);
        }
    }
}

pub fn run(exe: &str, args: &str) {
    unsafe {
        ShellExecuteW(std::ptr::null_mut(), wide("open").as_ptr(), wide(exe).as_ptr(), wide(args).as_ptr(), std::ptr::null(), SW_SHOWNORMAL);
    }
}

pub fn run_hidden(exe: &str, args: &str) {
    unsafe {
        ShellExecuteW(std::ptr::null_mut(), wide("open").as_ptr(), wide(exe).as_ptr(), wide(args).as_ptr(), std::ptr::null(), SW_HIDE);
    }
}

pub fn confirm(owner: HWND, text: &str) -> bool {
    unsafe { MessageBoxW(owner, wide(text).as_ptr(), wide("MacDock").as_ptr(), MB_YESNO | MB_ICONQUESTION | MB_TOPMOST) == IDYES }
}

// ---------- menus ----------

#[derive(Clone, Copy)]
pub enum MenuItem<'a> {
    Item(usize, &'a str),
    Checked(usize, &'a str, bool),
    Disabled(&'a str),
    Sep,
    /// opcion con flechita que abre otro menu al lado
    Sub(&'a str, &'a [MenuItem<'a>]),
}

/// muestra un menu (con estilo de Mac) en (x, y) y devuelve lo elegido (0 = nada)
pub fn popup(owner: HWND, items: &[MenuItem], x: i32, y: i32, from_top: bool) -> usize {
    crate::menu::popup(owner, items, x, y, from_top)
}

// ---------- acomodar ventanas (como el menu "Ventana" de macOS) ----------

pub const TILE_MODES: &[(usize, &str)] = &[
    (1, "Llenar la pantalla"),
    (2, "Centrar"),
    (3, "Mitad izquierda"),
    (4, "Mitad derecha"),
    (5, "Mitad de arriba"),
    (6, "Mitad de abajo"),
    (7, "Cuarto de arriba a la izquierda"),
    (8, "Cuarto de arriba a la derecha"),
    (9, "Cuarto de abajo a la izquierda"),
    (10, "Cuarto de abajo a la derecha"),
];

pub fn tile(h: HWND, mode: usize) {
    unsafe {
        if IsZoomed(h) != 0 {
            ShowWindow(h, SW_RESTORE);
        }
        let wa = monitor_of(h).rcWork;
        let (x, y, w, hh) = (wa.left, wa.top, wa.right - wa.left, wa.bottom - wa.top);
        let (hw, hh2) = (w / 2, hh / 2);
        let r = match mode {
            1 => (x, y, w, hh),
            2 => {
                let (cw, ch) = (w * 7 / 10, hh * 8 / 10);
                (x + (w - cw) / 2, y + (hh - ch) / 2, cw, ch)
            }
            3 => (x, y, hw, hh),
            4 => (x + hw, y, w - hw, hh),
            5 => (x, y, w, hh2),
            6 => (x, y + hh2, w, hh - hh2),
            7 => (x, y, hw, hh2),
            8 => (x + hw, y, w - hw, hh2),
            9 => (x, y + hh2, hw, hh - hh2),
            10 => (x + hw, y + hh2, w - hw, hh - hh2),
            _ => return,
        };
        // Windows 10/11 dejan un borde invisible alrededor; se compensa para que quede pegadita
        let mut win: RECT = std::mem::zeroed();
        let mut ext: RECT = std::mem::zeroed();
        GetWindowRect(h, &mut win);
        let (mut dl, mut dt, mut dr, mut db) = (0, 0, 0, 0);
        if DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS as u32, &mut ext as *mut RECT as *mut _, std::mem::size_of::<RECT>() as u32) == 0 {
            dl = ext.left - win.left;
            dt = ext.top - win.top;
            dr = win.right - ext.right;
            db = win.bottom - ext.bottom;
        }
        SetWindowPos(h, std::ptr::null_mut(), r.0 - dl, r.1 - dt, r.2 + dl + dr, r.3 + dt + db, SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

/// Windows deja traer una ventana al frente solo en ciertos casos; esto lo hace de forma confiable
pub fn bring_front(h: HWND) {
    unsafe {
        if IsIconic(h) != 0 {
            ShowWindow(h, SW_RESTORE);
        }
        if SetForegroundWindow(h) != 0 && GetForegroundWindow() == h {
            return;
        }
        // si Windows no dejo: un toque a Alt "desbloquea" el permiso de poner ventanas al frente
        keybd_event(0x12, 0, 0, 0);
        keybd_event(0x12, 0, KEYEVENTF_KEYUP, 0);
        if SetForegroundWindow(h) == 0 {
            SwitchToThisWindow(h, 1);
        }
    }
}
