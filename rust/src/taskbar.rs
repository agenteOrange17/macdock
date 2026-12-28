// Esconder la barra de tareas de Windows mientras el dock esta abierto, y regresarla SIEMPRE al salir.
// Guarda como estaba antes en %LOCALAPPDATA%\MacDock\barra-original.txt (el mismo archivo que el MacDock clasico),
// asi, aunque se cierre de golpe, la siguiente vez sabe como dejarla.

use windows_sys::Win32::Foundation::{HWND, LPARAM};
use windows_sys::Win32::UI::Shell::{SHAppBarMessage, ABM_GETSTATE, ABM_SETSTATE, APPBARDATA};
use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowExW, FindWindowW, IsWindowVisible, ShowWindow, SW_HIDE, SW_SHOW};

use crate::util::{data_dir, wide};

const ABS_AUTOHIDE: u32 = 1;

fn state_file() -> std::path::PathBuf {
    data_dir().join("barra-original.txt")
}

fn trays() -> Vec<HWND> {
    let mut v = Vec::new();
    unsafe {
        let main = FindWindowW(wide("Shell_TrayWnd").as_ptr(), std::ptr::null());
        if !main.is_null() {
            v.push(main);
        }
        let cls = wide("Shell_SecondaryTrayWnd");
        let mut h: HWND = std::ptr::null_mut();
        loop {
            h = FindWindowExW(std::ptr::null_mut(), h, cls.as_ptr(), std::ptr::null());
            if h.is_null() {
                break;
            }
            v.push(h);
        }
    }
    v
}

fn appbar_state(main: HWND) -> u32 {
    unsafe {
        let mut abd: APPBARDATA = std::mem::zeroed();
        abd.cbSize = std::mem::size_of::<APPBARDATA>() as u32;
        abd.hWnd = main;
        SHAppBarMessage(ABM_GETSTATE, &mut abd) as u32
    }
}

fn set_autohide(main: HWND, on: bool) {
    unsafe {
        let mut abd: APPBARDATA = std::mem::zeroed();
        abd.cbSize = std::mem::size_of::<APPBARDATA>() as u32;
        abd.hWnd = main;
        let st = SHAppBarMessage(ABM_GETSTATE, &mut abd) as u32;
        abd.lParam = (if on { st | ABS_AUTOHIDE } else { st & !ABS_AUTOHIDE }) as LPARAM;
        SHAppBarMessage(ABM_SETSTATE, &mut abd);
    }
}

pub fn hide() {
    let t = trays();
    let Some(&main) = t.first() else { return };
    // como estaba ANTES de MacDock (solo la primera vez; si ya hay archivo, se respeta)
    if !state_file().exists() {
        let _ = std::fs::create_dir_all(data_dir());
        // si ya estaba en "ocultar", casi siempre fue un MacDock anterior que no la regreso: se toma como visible
        let _ = std::fs::write(state_file(), "0");
    }
    if appbar_state(main) & ABS_AUTOHIDE == 0 {
        set_autohide(main, true);
    }
    for h in t {
        unsafe { ShowWindow(h, SW_HIDE) };
    }
}

/// Windows a veces la vuelve a mostrar (al reiniciar el Explorador, con la tecla Windows...): se vuelve a esconder
pub fn keep_hidden() {
    let t = trays();
    // tambien el "ocultar automaticamente", por si Windows lo quito
    if let Some(&main) = t.first() {
        if state_file().exists() && appbar_state(main) & ABS_AUTOHIDE == 0 {
            set_autohide(main, true);
        }
    }
    for h in t {
        unsafe {
            if IsWindowVisible(h) != 0 {
                ShowWindow(h, SW_HIDE);
            }
        }
    }
}

pub fn restore() {
    let t = trays();
    for &h in &t {
        unsafe { ShowWindow(h, SW_SHOW) };
    }
    if let Some(&main) = t.first() {
        let was_autohide = std::fs::read_to_string(state_file()).map(|s| s.trim() == "1").unwrap_or(false);
        set_autohide(main, was_autohide);
    }
    let _ = std::fs::remove_file(state_file());
}
