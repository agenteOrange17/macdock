// Menu de Mac al dar clic derecho en el escritorio (como el clasico): nueva carpeta, abrir el escritorio
// en Finder, mostrar u ocultar iconos, fondo de pantalla, ordenar, actualizar y ajustes de pantalla.
// Para no chocar con el menu de Windows (que sale al dar clic derecho sobre un icono), solo aparece
// cuando los iconos del escritorio estan ocultos; con iconos, se usa el de Windows.
// Revisa el boton derecho del mouse solo mientras hace falta (iconos ocultos y la opcion prendida).

use std::cell::Cell;

use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::ui::{self, MenuItem};
use crate::{util, winlist};

thread_local! {
    static RMB: Cell<Option<(i32, i32)>> = const { Cell::new(None) };
}

/// la ventana del escritorio que tiene los iconos
fn desktop_view() -> (HWND, HWND) {
    unsafe {
        let pm = FindWindowW(util::wide("Progman").as_ptr(), std::ptr::null());
        let mut dv = FindWindowExW(pm, std::ptr::null_mut(), util::wide("SHELLDLL_DefView").as_ptr(), std::ptr::null());
        let mut w: HWND = std::ptr::null_mut();
        while dv.is_null() {
            w = FindWindowExW(std::ptr::null_mut(), w, util::wide("WorkerW").as_ptr(), std::ptr::null());
            if w.is_null() {
                break;
            }
            dv = FindWindowExW(w, std::ptr::null_mut(), util::wide("SHELLDLL_DefView").as_ptr(), std::ptr::null());
        }
        let list = if dv.is_null() { std::ptr::null_mut() } else { FindWindowExW(dv, std::ptr::null_mut(), util::wide("SysListView32").as_ptr(), std::ptr::null()) };
        (dv, list)
    }
}

pub fn icons_visible() -> bool {
    let (_, list) = desktop_view();
    list.is_null() || unsafe { IsWindowVisible(list) } != 0
}

/// mostrar/ocultar los iconos del escritorio (el mismo comando de Windows: Ver > Mostrar iconos)
pub fn toggle_icons() {
    let (dv, _) = desktop_view();
    if !dv.is_null() {
        unsafe { SendMessageW(dv, WM_COMMAND, 0x7402, 0) };
    }
}

fn is_desktop_at(x: i32, y: i32) -> bool {
    unsafe {
        let h = WindowFromPoint(POINT { x, y });
        if h.is_null() {
            return false;
        }
        let root = GetAncestor(h, GA_ROOT);
        let c = winlist::class_of(root);
        c == "Progman" || c == "WorkerW"
    }
}

/// ¿hay que estar revisando el boton derecho? (lo llama el dock cada segundo)
pub fn wanted() -> bool {
    util::setting("menu_escritorio", true) && !icons_visible()
}

/// cada ~40 ms mientras hace falta: si soltaste el boton derecho sobre el escritorio, sale el menu
pub fn tick(owner: HWND) {
    let down = unsafe { GetAsyncKeyState(0x02) } as u16 & 0x8000 != 0;
    match (down, RMB.with(|r| r.get())) {
        (true, None) => RMB.with(|r| r.set(Some(ui::cursor()))),
        (false, Some((sx, sy))) => {
            RMB.with(|r| r.set(None));
            let (x, y) = ui::cursor();
            let shift = unsafe { GetAsyncKeyState(0x10) } as u16 & 0x8000 != 0;
            // un clic (sin arrastrar) sobre el escritorio; con Shift se deja el menu de Windows
            if !shift && (x - sx).abs() < 8 && (y - sy).abs() < 8 && is_desktop_at(x, y) {
                // el menu de Windows tambien se abre: se le da un momento y el nuestro lo reemplaza
                std::thread::sleep(std::time::Duration::from_millis(60));
                ui::press(&[0x1B]); // cerrar el de Windows
                show(owner, x, y);
            }
        }
        _ => {}
    }
}

fn desktop_dir() -> std::path::PathBuf {
    util::reg_get_string(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Shell Folders", "Desktop")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(std::env::var("USERPROFILE").unwrap_or_default()).join("Desktop"))
}

pub fn show(owner: HWND, x: i32, y: i32) {
    use MenuItem::*;
    let icons = icons_visible();
    let items = [
        Item(1, "Nueva carpeta"),
        Item(2, "Abrir el escritorio en Finder"),
        Item(3, if icons { "Ocultar iconos del escritorio" } else { "Mostrar iconos del escritorio" }),
        Sep,
        Item(4, "Fondo de pantalla…"),
        Item(5, "Widgets del escritorio…"),
        Sep,
        Item(6, "Ordenar por nombre"),
        Item(7, "Ordenar por tamaño"),
        Item(8, "Ordenar por tipo"),
        Item(9, "Ordenar por fecha de modificación"),
        Item(10, "Actualizar"),
        Sep,
        Item(11, "Configuración de pantalla"),
        Item(12, "Personalizar"),
    ];
    let (dv, _) = desktop_view();
    match ui::popup(owner, &items, x, y, true) {
        1 => {
            let dir = desktop_dir();
            let mut name = "Carpeta nueva".to_string();
            let mut n = 2;
            while dir.join(&name).exists() {
                name = format!("Carpeta nueva ({})", n);
                n += 1;
            }
            let _ = std::fs::create_dir(dir.join(&name));
            crate::finder::open(Some(dir));
        }
        2 => crate::finder::open(Some(desktop_dir())),
        3 => toggle_icons(),
        4 => crate::wallpaper::menu(owner, x, y),
        5 => crate::widgets::menu_at(owner, x, y, None),
        id @ 6..=9 => unsafe {
            if !dv.is_null() {
                SendMessageW(dv, WM_COMMAND, 0x7602 + (id - 6), 0);
            }
        },
        10 => unsafe {
            if !dv.is_null() {
                SendMessageW(dv, WM_COMMAND, 0x7103, 0);
            }
        },
        11 => ui::open("ms-settings:display"),
        12 => ui::open("ms-settings:personalization"),
        _ => {}
    }
}
