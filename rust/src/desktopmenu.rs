// Menu de Mac al dar clic derecho en el escritorio (como el clasico): nueva carpeta, abrir el escritorio
// en Finder, mostrar u ocultar iconos, fondo de pantalla, ordenar, actualizar y ajustes de pantalla.
// Para no chocar con el menu de Windows (que sale al dar clic derecho sobre un icono), solo aparece
// cuando los iconos del escritorio estan ocultos; con iconos, se usa el de Windows.
// Revisa el boton derecho del mouse solo mientras hace falta (iconos ocultos y la opcion prendida).
// Abajo agrega las opciones REALES del menu de Windows (Ver, Nuevo, Pegar, NVIDIA, Git...) con el mismo estilo;
// las que tienen mas opciones abren un segundo menu. Al elegir una, la hace Windows.

use std::cell::Cell;

use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::ui::{self, MenuItem};
use crate::{util, winlist};

// ---------- menu real de Windows (COM llamado a mano) ----------

const IID_ICONTEXTMENU2: windows_sys::core::GUID =
    windows_sys::core::GUID { data1: 0x000214f4, data2: 0, data3: 0, data4: [0xc0, 0, 0, 0, 0, 0, 0, 0x46] };
const FIRST: u32 = 1;

unsafe fn vfn(obj: *mut std::ffi::c_void, idx: usize) -> usize {
    *(*(obj as *const *const usize)).add(idx)
}
unsafe fn release(obj: *mut std::ffi::c_void) {
    if !obj.is_null() {
        let f: unsafe extern "system" fn(*mut std::ffi::c_void) -> u32 = std::mem::transmute(vfn(obj, 2));
        f(obj);
    }
}

#[repr(C)]
struct InvokeInfo {
    cb: u32,
    mask: u32,
    hwnd: HWND,
    verb: *const u8,
    params: *const u8,
    dir: *const u8,
    show: i32,
    hotkey: u32,
    icon: *mut std::ffi::c_void,
}

struct ShellMenu {
    cm: *mut std::ffi::c_void,
    menu: HMENU,
}

impl Drop for ShellMenu {
    fn drop(&mut self) {
        unsafe {
            if !self.menu.is_null() {
                DestroyMenu(self.menu);
            }
            release(self.cm);
        }
    }
}

struct Entry {
    text: String,
    id: u32,
    enabled: bool,
    checked: bool,
    sub: HMENU,
}

impl ShellMenu {
    fn load(owner: HWND) -> Option<ShellMenu> {
        unsafe {
            let mut desk: *mut std::ffi::c_void = std::ptr::null_mut();
            if windows_sys::Win32::UI::Shell::SHGetDesktopFolder(&mut desk) != 0 || desk.is_null() {
                return None;
            }
            // IShellFolder::CreateViewObject (lugar 8)
            let cvo: unsafe extern "system" fn(*mut std::ffi::c_void, HWND, *const windows_sys::core::GUID, *mut *mut std::ffi::c_void) -> i32 =
                std::mem::transmute(vfn(desk, 8));
            let mut cm: *mut std::ffi::c_void = std::ptr::null_mut();
            let hr = cvo(desk, owner, &IID_ICONTEXTMENU2, &mut cm);
            release(desk);
            if hr != 0 || cm.is_null() {
                return None;
            }
            let menu = CreatePopupMenu();
            let sm = ShellMenu { cm, menu };
            // IContextMenu::QueryContextMenu (lugar 3)
            let q: unsafe extern "system" fn(*mut std::ffi::c_void, HMENU, u32, u32, u32, u32) -> i32 = std::mem::transmute(vfn(cm, 3));
            if menu.is_null() || q(cm, menu, 0, FIRST, 0x7FFF, 0) < 0 {
                return None;
            }
            Some(sm)
        }
    }

    /// las opciones de un menu (o submenu) de Windows, sin las que Windows dibuja a mano
    fn entries(&self, menu: HMENU) -> Vec<Entry> {
        let mut out: Vec<Entry> = Vec::new();
        unsafe {
            let n = GetMenuItemCount(menu);
            for i in 0..n.max(0) {
                let mut mii: MENUITEMINFOW = std::mem::zeroed();
                mii.cbSize = std::mem::size_of::<MENUITEMINFOW>() as u32;
                mii.fMask = MIIM_STATE | MIIM_ID | MIIM_SUBMENU | MIIM_FTYPE | MIIM_STRING;
                if GetMenuItemInfoW(menu, i as u32, 1, &mut mii) == 0 {
                    continue;
                }
                if mii.fType & MFT_SEPARATOR != 0 {
                    if out.last().map(|e| !e.text.is_empty()).unwrap_or(false) {
                        out.push(Entry { text: String::new(), id: 0, enabled: false, checked: false, sub: std::ptr::null_mut() });
                    }
                    continue;
                }
                if mii.cch == 0 {
                    continue;
                }
                let mut buf = vec![0u16; mii.cch as usize + 1];
                mii.fMask = MIIM_STRING;
                mii.dwTypeData = buf.as_mut_ptr();
                mii.cch += 1;
                if GetMenuItemInfoW(menu, i as u32, 1, &mut mii) == 0 {
                    continue;
                }
                let raw = String::from_utf16_lossy(&buf[..buf.iter().position(|c| *c == 0).unwrap_or(buf.len())]);
                let text = raw.split('\t').next().unwrap_or("").replace('&', "").trim().to_string();
                if text.is_empty() {
                    continue;
                }
                out.push(Entry {
                    text,
                    id: mii.wID,
                    enabled: mii.fState & (MFS_DISABLED | MFS_GRAYED) == 0,
                    checked: mii.fState & MFS_CHECKED != 0,
                    sub: mii.hSubMenu,
                });
            }
        }
        while out.last().map(|e| e.text.is_empty()).unwrap_or(false) {
            out.pop();
        }
        out
    }

    /// Windows llena algunos submenus (como "Nuevo") solo cuando se van a abrir
    fn init_sub(&self, sub: HMENU, pos: usize) {
        unsafe {
            // IContextMenu2::HandleMenuMsg (lugar 6) con WM_INITMENUPOPUP
            let h: unsafe extern "system" fn(*mut std::ffi::c_void, u32, usize, isize) -> i32 = std::mem::transmute(vfn(self.cm, 6));
            h(self.cm, WM_INITMENUPOPUP, sub as usize, pos as isize);
        }
    }

    fn invoke(&self, owner: HWND, id: u32) {
        unsafe {
            let info = InvokeInfo {
                cb: std::mem::size_of::<InvokeInfo>() as u32,
                mask: 0,
                hwnd: owner,
                verb: (id - FIRST) as usize as *const u8,
                params: std::ptr::null(),
                dir: std::ptr::null(),
                show: SW_SHOWNORMAL,
                hotkey: 0,
                icon: std::ptr::null_mut(),
            };
            let f: unsafe extern "system" fn(*mut std::ffi::c_void, *const InvokeInfo) -> i32 = std::mem::transmute(vfn(self.cm, 4));
            f(self.cm, &info);
        }
    }
}

const WIN_BASE: usize = 1000;

/// muestra un submenu de Windows con estilo Mac (y sus submenus, uno tras otro); devuelve el id elegido
fn sub_popup(sm: &ShellMenu, owner: HWND, entries: &[Entry], x: i32, y: i32) -> Option<u32> {
    let items: Vec<MenuItem> = entries
        .iter()
        .enumerate()
        .map(|(i, e)| {
            if e.text.is_empty() {
                MenuItem::Sep
            } else if !e.enabled {
                MenuItem::Disabled(e.text.as_str())
            } else if e.checked {
                MenuItem::Checked(WIN_BASE + i, e.text.as_str(), true)
            } else {
                MenuItem::Item(WIN_BASE + i, e.text.as_str())
            }
        })
        .collect();
    let picked = ui::popup(owner, &items, x, y, true);
    pick_entry(sm, owner, entries, picked, x, y)
}

fn pick_entry(sm: &ShellMenu, owner: HWND, entries: &[Entry], picked: usize, x: i32, y: i32) -> Option<u32> {
    let i = picked.checked_sub(WIN_BASE)?;
    let e = entries.get(i)?;
    if e.sub.is_null() {
        return Some(e.id);
    }
    sm.init_sub(e.sub, i);
    let inner = sm.entries(e.sub);
    if inner.is_empty() {
        return None;
    }
    sub_popup(sm, owner, &inner, x + 12, y + 12)
}

/// texto con flechita para las opciones que abren otro menu
fn label(e: &Entry) -> String {
    if e.sub.is_null() { e.text.clone() } else { format!("{}  ›", e.text) }
}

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
    // opciones de Windows abajo (Nuevo, Pegar, Ver, programas como NVIDIA o Git...)
    let sm = ShellMenu::load(owner);
    let win: Vec<Entry> = sm.as_ref().map(|m| m.entries(m.menu)).unwrap_or_default();
    // las que ya estan arriba con estilo Mac no se repiten
    let skip = ["Actualizar", "Refresh", "Configuración de pantalla", "Display settings", "Personalizar", "Personalize", "Ordenar por", "Sort by"];
    let labels: Vec<String> = win.iter().map(label).collect();
    let mut items: Vec<MenuItem> = items.to_vec();
    let mut any = false;
    for (i, e) in win.iter().enumerate() {
        if e.text.is_empty() {
            if any && !matches!(items.last(), Some(Sep)) {
                items.push(Sep);
            }
            continue;
        }
        if skip.iter().any(|s| e.text.eq_ignore_ascii_case(s)) {
            continue;
        }
        if !any {
            items.push(Sep);
            any = true;
        }
        items.push(if !e.enabled {
            Disabled(labels[i].as_str())
        } else if e.checked {
            Checked(WIN_BASE + i, labels[i].as_str(), true)
        } else {
            Item(WIN_BASE + i, labels[i].as_str())
        });
    }
    while matches!(items.last(), Some(Sep)) {
        items.pop();
    }
    let (dv, _) = desktop_view();
    let picked = ui::popup(owner, &items, x, y, true);
    if picked >= WIN_BASE {
        if let Some(sm) = sm.as_ref() {
            if let Some(id) = pick_entry(sm, owner, &win, picked, x, y) {
                sm.invoke(owner, id);
            }
        }
        return;
    }
    match picked {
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
