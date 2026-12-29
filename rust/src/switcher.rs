// Alt+Tab como el Cmd+Tab de Mac: una fila con un icono por app (no por ventana).
// Mientras tienes Alt apretado, Tab avanza y Shift+Tab regresa; al soltar Alt se cambia a esa app.
// Adentro: Q cierra la app, H la minimiza, Esc cancela, flechas para moverte.
// Usa atajos registrados (sin "ganchos" de teclado, que el antivirus ve con malos ojos).
// En juegos y pantalla completa se apaga, y Alt+Tab vuelve a ser el de Windows.

use std::cell::RefCell;
use std::collections::HashMap;

use tiny_skia::Pixmap;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_SHIFT};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::render::{self, Surface};
use crate::text::{self, Face};
use crate::{shell, sysinfo, ui, util, winlist};

const HK_NEXT: i32 = 30;
const HK_PREV: i32 = 31;
// teclas de "adentro" (solo mientras esta abierto): id, tecla
const INNER: [(i32, u32); 8] = [(32, 0x1B), (33, b'Q' as u32), (34, b'H' as u32), (35, 0x25), (36, 0x27), (37, 0x26), (38, 0x28), (39, 0x0D)];
const TIMER_ALT: usize = 1;
const TIMER_SHOW: usize = 2;

struct Group {
    name: String,
    windows: Vec<HWND>,
    exe: String,
}

struct Sw {
    hwnd: HWND,
    enabled: bool,
    keys_on: bool,
    inner_on: bool,
    open: bool,
    visible: bool,
    groups: Vec<Group>,
    sel: usize,
    names: HashMap<String, String>,
    icons: HashMap<String, Option<Pixmap>>,
    surface: Option<Surface>,
    rects: Vec<(f32, f32, f32, f32)>,
    origin: (i32, i32),
    mon: windows_sys::Win32::Foundation::RECT,
}

thread_local! {
    static SW: RefCell<Option<Sw>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut Sw) -> R) -> Option<R> {
    SW.with(|b| b.try_borrow_mut().ok().and_then(|mut b| b.as_mut().map(f)))
}

pub fn create() -> HWND {
    let hwnd = ui::layered_window("MacDockRustSwitcher", proc_, false);
    SW.with(|b| {
        *b.borrow_mut() = Some(Sw {
            hwnd, enabled: true, keys_on: false, inner_on: false, open: false, visible: false, groups: Vec::new(), sel: 0,
            names: HashMap::new(), icons: HashMap::new(), surface: None, rects: Vec::new(), origin: (0, 0), mon: unsafe { std::mem::zeroed() },
        })
    });
    set_keys(true);
    hwnd
}

/// cambiaste algo de Alt+Tab en Ajustes: se aplica ya
pub fn apply_setting() {
    set_keys(false);
    let enabled = with(|s| s.enabled).unwrap_or(true);
    set_keys(enabled);
}

// Plan B para Alt+Tab: Windows casi nunca deja apartarlo con un atajo normal, asi que se escucha solo esa
// combinacion desde un hilo aparte (asi nunca se atora el teclado aunque MacDock este ocupado). Todo lo demas
// del teclado pasa directo, sin tocarse.
static HOOK_TARGET: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static HOOK_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false); // false en juegos
static HOOK_STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static CTRL_PASS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true); // Ctrl+Alt+Tab = el de Windows

unsafe extern "system" fn kb_hook(code: i32, wp: usize, lp: isize) -> isize {
    use std::sync::atomic::Ordering;
    if code == 0 && (wp == WM_KEYDOWN as usize || wp == WM_SYSKEYDOWN as usize) && HOOK_ON.load(Ordering::Relaxed) {
        let kb = &*(lp as *const KBDLLHOOKSTRUCT);
        // Ctrl+Alt+Tab sigue siendo el de Windows
        let ctrl = GetAsyncKeyState(0x11) < 0;
        if kb.vkCode == 0x09 && kb.flags & LLKHF_ALTDOWN != 0 && !(ctrl && CTRL_PASS.load(Ordering::Relaxed)) {
            let shift = GetAsyncKeyState(0x10) < 0;
            let target = HOOK_TARGET.load(Ordering::Relaxed) as HWND;
            if !target.is_null() {
                PostMessageW(target, WM_HOTKEY, if shift { HK_PREV } else { HK_NEXT } as usize, 0);
                // una tecla "vacia" para que, al soltar Alt, la app de enfrente no abra su menu
                use windows_sys::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT, INPUT_KEYBOARD, KEYEVENTF_KEYUP};
                let mut inp: [INPUT; 2] = std::mem::zeroed();
                inp[0].r#type = INPUT_KEYBOARD;
                inp[0].Anonymous.ki.wVk = 0xE8;
                inp[1].r#type = INPUT_KEYBOARD;
                inp[1].Anonymous.ki.wVk = 0xE8;
                inp[1].Anonymous.ki.dwFlags = KEYEVENTF_KEYUP;
                SendInput(2, inp.as_ptr(), std::mem::size_of::<INPUT>() as i32);
                return 1; // este Alt+Tab ya no le llega a Windows
            }
        }
    }
    CallNextHookEx(std::ptr::null_mut(), code, wp, lp)
}

fn start_hook(target: HWND) {
    use std::sync::atomic::Ordering;
    HOOK_TARGET.store(target as usize, Ordering::Relaxed);
    HOOK_ON.store(true, Ordering::Relaxed);
    if HOOK_STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(|| unsafe {
        let hinst = windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null());
        let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(kb_hook), hinst, 0);
        if hook.is_null() {
            util::log("No se pudo usar Alt+Tab estilo Mac: se queda el de Windows.");
            HOOK_STARTED.store(false, Ordering::SeqCst);
            return;
        }
        util::log("Alt+Tab estilo Mac listo (plan B).");
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {}
        UnhookWindowsHookEx(hook);
    });
}

fn set_keys(on: bool) {
    use std::sync::atomic::Ordering;
    // se puede apagar en Ajustes (entonces queda el Alt+Tab de Windows)
    let on = on && util::setting("alt_tab_mac", true);
    CTRL_PASS.store(util::setting("ctrl_alt_tab_windows", true), Ordering::Relaxed);
    with(|s| unsafe {
        if on && !s.keys_on {
            if HOOK_STARTED.load(Ordering::SeqCst) {
                HOOK_ON.store(true, Ordering::Relaxed);
                s.keys_on = true;
                return;
            }
            let a = RegisterHotKey(s.hwnd, HK_NEXT, MOD_ALT, 0x09) != 0;
            let b = RegisterHotKey(s.hwnd, HK_PREV, MOD_ALT | MOD_SHIFT, 0x09) != 0;
            if a {
                s.keys_on = true;
            } else {
                if b {
                    UnregisterHotKey(s.hwnd, HK_PREV);
                }
                // Windows no lo deja apartar: plan B
                start_hook(s.hwnd);
                s.keys_on = true;
            }
        } else if !on && s.keys_on {
            UnregisterHotKey(s.hwnd, HK_NEXT);
            UnregisterHotKey(s.hwnd, HK_PREV);
            HOOK_ON.store(false, Ordering::Relaxed); // en juegos, Alt+Tab vuelve a ser el de Windows
            s.keys_on = false;
        }
    });
}

fn set_inner(on: bool) {
    with(|s| unsafe {
        if on == s.inner_on {
            return;
        }
        s.inner_on = on;
        for (id, vk) in INNER {
            if on {
                RegisterHotKey(s.hwnd, id, MOD_ALT, vk);
            } else {
                UnregisterHotKey(s.hwnd, id);
            }
        }
    });
}

/// cada 30 s: si Alt+Tab no se pudo apartar (otro programa lo tenia), se intenta otra vez
pub fn retry() {
    let need = with(|s| s.enabled && !s.keys_on).unwrap_or(false);
    if need {
        set_keys(true);
    }
}

/// el dock avisa: en juegos/pantalla completa, Alt+Tab vuelve a ser el de Windows
pub fn set_enabled(on: bool) {
    let changed = with(|s| {
        let c = s.enabled != on;
        s.enabled = on;
        c
    })
    .unwrap_or(false);
    if changed {
        if !on {
            close();
        }
        set_keys(on);
    }
}

fn build_groups(s: &mut Sw) {
    let mut groups: Vec<Group> = Vec::new();
    for w in winlist::app_windows() {
        // apps de la Tienda: por su identidad (asi tienen su icono y nombre de verdad)
        let key = w.store_launch().unwrap_or_else(|| w.exe.clone());
        if let Some(g) = groups.iter_mut().find(|g| g.exe == key) {
            g.windows.push(w.hwnd);
        } else {
            let name = if key.starts_with("shell:") {
                s.names.entry(key.clone()).or_insert_with(|| crate::shell::name_of(&key).unwrap_or_default()).clone()
            } else {
                sysinfo::app_name(&w.exe, &mut s.names)
            };
            groups.push(Group { name, windows: vec![w.hwnd], exe: key });
        }
    }
    s.groups = groups;
}

fn step(dir: i32) {
    let opened = with(|s| {
        if !s.open {
            build_groups(s);
            if s.groups.is_empty() {
                return None;
            }
            let n = s.groups.len();
            // la app de antes (la primera es la que ya estas usando)
            s.sel = if dir > 0 { if n > 1 { 1 } else { 0 } } else { n - 1 };
            s.open = true;
            s.mon = ui::cursor_monitor().rcMonitor;
            Some(true)
        } else {
            let n = s.groups.len() as i32;
            if n == 0 {
                return None;
            }
            s.sel = (((s.sel as i32 + dir) % n + n) % n) as usize;
            Some(false)
        }
    })
    .flatten();
    let Some(first) = opened else { return };
    let hwnd = with(|s| s.hwnd).unwrap();
    if first {
        set_inner(true);
        unsafe {
            SetTimer(hwnd, TIMER_ALT, 30, None);
            // como en Mac: si solo das un toque rapido, cambia sin mostrar nada
            SetTimer(hwnd, TIMER_SHOW, 110, None);
        }
    } else {
        show_now();
    }
}

fn show_now() {
    let was = with(|s| {
        let v = s.visible;
        s.visible = true;
        v
    })
    .unwrap_or(true);
    draw();
    if !was {
        if let Some(h) = with(|s| s.hwnd) {
            unsafe { ShowWindow(h, SW_SHOWNOACTIVATE) };
        }
    }
}

fn close() {
    let h = with(|s| {
        s.open = false;
        s.visible = false;
        s.groups.clear();
        s.surface = None;
        s.hwnd
    });
    set_inner(false);
    if let Some(h) = h {
        unsafe {
            KillTimer(h, TIMER_ALT);
            KillTimer(h, TIMER_SHOW);
            ShowWindow(h, SW_HIDE);
        }
    }
}

fn commit() {
    let target = with(|s| s.groups.get(s.sel).map(|g| g.windows.clone())).flatten();
    close();
    if let Some(wins) = target {
        if let Some(&h) = wins.first() {
            ui::bring_front(h);
        }
    }
}

fn quit_selected() {
    let wins = with(|s| {
        if s.sel < s.groups.len() {
            let g = s.groups.remove(s.sel);
            if s.sel >= s.groups.len() && s.sel > 0 {
                s.sel -= 1;
            }
            Some(g.windows)
        } else {
            None
        }
    })
    .flatten();
    if let Some(ws) = wins {
        for h in ws {
            unsafe { PostMessageW(h, WM_CLOSE, 0, 0) };
        }
    }
    if with(|s| s.groups.is_empty()).unwrap_or(true) {
        close();
    } else {
        show_now();
    }
}

fn hide_selected() {
    if let Some(Some(ws)) = with(|s| s.groups.get(s.sel).map(|g| g.windows.clone())) {
        for h in ws {
            unsafe { ShowWindow(h, SW_MINIMIZE) };
        }
    }
    show_now();
}

fn draw() {
    with(|s| {
        if !s.open {
            return;
        }
        let mi = s.mon;
        let dpi = ui::dpi_of_monitor(&mi);
        let light = util::light_theme();
        let th = render::theme(light);
        let n = s.groups.len().max(1) as f32;
        let screen_w = (mi.right - mi.left) as f32;
        // tamaño de icono: se achica si hay muchas apps abiertas
        let mut icon = 84.0 * dpi;
        let gap = 14.0 * dpi;
        let pad = 18.0 * dpi;
        while icon > 40.0 * dpi && n * (icon + gap) + pad * 2.0 > screen_w * 0.9 {
            icon -= 4.0 * dpi;
        }
        let label_h = 30.0 * dpi;
        let w = n * (icon + gap) - gap + pad * 2.0;
        let h = icon + pad * 2.0 + label_h;
        let (wi, hi) = (w.ceil() as u32, h.ceil() as u32);
        let surf = s.surface.get_or_insert_with(|| Surface::new(wi, hi));
        if surf.width() != wi || surf.height() != hi {
            *surf = Surface::new(wi, hi);
        }
        // iconos (se guardan por programa para la siguiente vez)
        for g in &s.groups {
            if !s.icons.contains_key(&g.exe) {
                let px = shell::image(&g.exe, 128).or_else(|| crate::icons::load(&g.exe)).map(crate::icons::trim);
                if s.icons.len() > 60 {
                    s.icons.clear();
                }
                s.icons.insert(g.exe.clone(), px);
            }
        }
        let pm = surf.canvas();
        pm.fill(tiny_skia::Color::TRANSPARENT);
        render::fill_rounded(pm, (0.5, 0.5, w - 1.0, h - 1.0), 22.0 * dpi, th.panel);
        render::stroke_rounded(pm, (0.5, 0.5, w - 1.0, h - 1.0), 22.0 * dpi, 1.0, th.edge);
        let mut rects = Vec::new();
        for (i, g) in s.groups.iter().enumerate() {
            let x = pad + i as f32 * (icon + gap);
            let y = pad;
            if i == s.sel {
                let hl = if light { [0, 0, 0, 34] } else { [255, 255, 255, 40] };
                render::fill_rounded(pm, (x - 6.0 * dpi, y - 6.0 * dpi, icon + 12.0 * dpi, icon + 12.0 * dpi), 16.0 * dpi, hl);
            }
            match s.icons.get(&g.exe).and_then(|o| o.as_ref()) {
                Some(px) => render::draw_icon(pm, px, (x, y, icon, icon), 1.0),
                None => render::fill_rounded(pm, (x + icon * 0.1, y + icon * 0.1, icon * 0.8, icon * 0.8), icon * 0.2, [140, 140, 150, 220]),
            }
            rects.push((x, y, icon, icon));
        }
        if let Some(g) = s.groups.get(s.sel) {
            let fs = 14.0 * dpi;
            let name = text::ellipsize(Face::Semibold, &g.name, fs, w - pad * 2.0);
            let tw = text::measure(Face::Semibold, &name, fs);
            let cx = (pad + s.sel as f32 * (icon + gap) + icon / 2.0).clamp(pad + tw / 2.0, w - pad - tw / 2.0);
            text::draw_mid(pm, Face::Semibold, &name, cx - tw / 2.0, pad + icon + 4.0 * dpi, label_h, fs, th.fg);
        }
        let x = mi.left + ((mi.right - mi.left) - wi as i32) / 2;
        let y = mi.top + ((mi.bottom - mi.top) - hi as i32) / 2;
        s.origin = (x, y);
        s.rects = rects;
        surf.show(s.hwnd, x, y);
    });
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    match msg {
        WM_HOTKEY => {
            match wp as i32 {
                HK_NEXT => step(1),
                HK_PREV => step(-1),
                32 => close(),
                33 => quit_selected(),
                34 => hide_selected(),
                35 | 37 => step(-1),
                36 | 38 => step(1),
                39 => commit(),
                _ => {}
            }
            0
        }
        WM_TIMER => {
            match wp {
                TIMER_ALT => {
                    // soltaste Alt: se cambia a la app elegida
                    if GetAsyncKeyState(0x12) as u16 & 0x8000 == 0 {
                        commit();
                    }
                }
                TIMER_SHOW => {
                    KillTimer(hwnd, TIMER_SHOW);
                    if with(|s| s.open).unwrap_or(false) {
                        show_now();
                    }
                }
                _ => {}
            }
            0
        }
        WM_LBUTTONUP => {
            let (x, y) = ui::lparam_xy(lp);
            if let Some(Some(i)) = with(|s| s.rects.iter().position(|r| x >= r.0 && x <= r.0 + r.2 && y >= r.1 && y <= r.1 + r.3)) {
                with(|s| s.sel = i);
                commit();
            }
            0
        }
        WM_MOUSEMOVE => {
            let (x, y) = ui::lparam_xy(lp);
            let changed = with(|s| {
                if let Some(i) = s.rects.iter().position(|r| x >= r.0 && x <= r.0 + r.2 && y >= r.1 && y <= r.1 + r.3) {
                    if i != s.sel {
                        s.sel = i;
                        return true;
                    }
                }
                false
            })
            .unwrap_or(false);
            if changed {
                draw();
            }
            0
        }
        WM_DPICHANGED => 0, // otra escala de pantalla: el dibujo ya va al tamaño correcto
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
