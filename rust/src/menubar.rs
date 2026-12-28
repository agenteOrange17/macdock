// La barra de arriba, como en Mac: logo con menu del sistema, app activa con su menu, menu "Ventana",
// y a la derecha sol/luna, red, volumen, bateria y reloj.
// Se vuelve a dibujar solo cuando algo cambia (app activa, titulo, minuto, bateria): en reposo no gasta.

use std::cell::RefCell;
use std::collections::HashMap;

use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::System::Power::SetSuspendState;
use windows_sys::Win32::UI::Shell::{SHAppBarMessage, ABE_TOP, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS, ABN_FULLSCREENAPP, APPBARDATA};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::render::{self, Surface};
use crate::text::{self, Face};
use crate::ui::{self, MenuItem, VK_LWIN};
use crate::{sysinfo, util, winlist};

const BAR_H: f32 = 26.0;
const TIMER_CLOCK: usize = 1;
const TIMER_TITLE: usize = 2;
const WM_APPBAR: u32 = WM_APP + 2;

#[derive(Clone, Copy, PartialEq)]
enum Hit {
    Logo,
    App,
    Window,
    Theme,
    Net,
    Volume,
    Battery,
    Clock,
    Control,
}

struct Bar {
    hwnd: HWND,
    dpi: f32,
    light: bool,
    full: bool,
    fg: HWND,
    app: String,
    title: String,
    names: HashMap<String, String>,
    hits: Vec<((f32, f32, f32, f32), Hit)>,
    surface: Option<Surface>,
    last_key: String,
    net: (bool, bool),
}

thread_local! {
    static BAR: RefCell<Option<Bar>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut Bar) -> R) -> Option<R> {
    BAR.with(|b| b.try_borrow_mut().ok().and_then(|mut b| b.as_mut().map(f)))
}

pub fn height_px(dpi: f32) -> i32 {
    (BAR_H * dpi).round() as i32
}

pub fn create() -> HWND {
    let hwnd = ui::layered_window("MacDockRustBar", proc_, false);
    if hwnd.is_null() {
        return hwnd;
    }
    let dpi = ui::dpi_of(hwnd);
    BAR.with(|b| {
        *b.borrow_mut() = Some(Bar {
            hwnd, dpi, light: util::light_theme(), full: false, fg: std::ptr::null_mut(), app: "Escritorio".into(), title: String::new(),
            names: HashMap::new(), hits: Vec::new(), surface: None, last_key: String::new(), net: sysinfo::network(),
        })
    });
    unsafe {
        register_appbar(hwnd);
        on_foreground(GetForegroundWindow());
        SetTimer(hwnd, TIMER_CLOCK, sysinfo::ms_to_next_minute(), None);
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
    redraw(true);
    hwnd
}

unsafe fn register_appbar(hwnd: HWND) {
    let mut abd: APPBARDATA = std::mem::zeroed();
    abd.cbSize = std::mem::size_of::<APPBARDATA>() as u32;
    abd.hWnd = hwnd;
    abd.uCallbackMessage = WM_APPBAR;
    SHAppBarMessage(ABM_NEW, &mut abd);
    let m = ui::primary_monitor().rcMonitor;
    let h = height_px(with(|b| b.dpi).unwrap_or(1.0));
    abd.uEdge = ABE_TOP;
    abd.rc = RECT { left: m.left, right: m.right, top: m.top, bottom: m.top + h };
    SHAppBarMessage(ABM_QUERYPOS, &mut abd);
    abd.rc.bottom = abd.rc.top + h;
    SHAppBarMessage(ABM_SETPOS, &mut abd);
}

pub fn destroy() {
    if let Some(h) = with(|b| b.hwnd) {
        unsafe {
            let mut abd: APPBARDATA = std::mem::zeroed();
            abd.cbSize = std::mem::size_of::<APPBARDATA>() as u32;
            abd.hWnd = h;
            SHAppBarMessage(ABM_REMOVE, &mut abd);
            DestroyWindow(h);
        }
    }
}

/// el dock avisa cuando hay un juego o algo en pantalla completa
pub fn set_full(full: bool) {
    let changed = with(|b| {
        let c = b.full != full;
        b.full = full;
        (c, b.hwnd)
    });
    if let Some((true, h)) = changed {
        unsafe { ShowWindow(h, if full { SW_HIDE } else { SW_SHOWNOACTIVATE }) };
        if full {
            with(|b| b.surface = None); // se suelta la memoria del dibujo mientras juegas
        } else {
            redraw(true);
        }
    }
}

fn is_mine(h: HWND) -> bool {
    crate::util::window_pid(h) == crate::util::my_pid()
}

/// cambio la ventana activa
pub fn on_foreground(h: HWND) {
    if h.is_null() || is_mine(h) {
        return;
    }
    let cls = winlist::class_of(h);
    let desktop = matches!(cls.as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd");
    with(|b| {
        b.fg = h;
        if desktop {
            b.app = "Escritorio".into();
            b.title.clear();
        } else {
            let path = util::process_path(util::window_pid(h));
            let stem = std::path::Path::new(&path).file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
            b.title = winlist::title_of(h);
            b.app = if stem == "applicationframehost" || path.is_empty() {
                // apps de la Tienda: el nombre viene en el titulo
                b.title.rsplit(" - ").next().unwrap_or("").to_string()
            } else if stem == "explorer" && cls != "CabinetWClass" {
                "Escritorio".into()
            } else {
                sysinfo::app_name(&path, &mut b.names)
            };
            if b.app.is_empty() {
                b.app = "Escritorio".into();
            }
        }
    });
    redraw(false);
}

/// cambio el titulo de alguna ventana (solo importa si es la activa); se espera un poquito por si cambia muchas veces
pub fn on_name_change(h: HWND) {
    if let Some((fg, bh)) = with(|b| (b.fg, b.hwnd)) {
        if h == fg {
            unsafe { SetTimer(bh, TIMER_TITLE, 250, None) };
        }
    }
}

pub fn refresh_theme() {
    with(|b| {
        b.light = util::light_theme();
        b.dpi = ui::dpi_of(b.hwnd);
    });
    redraw(true);
}

fn redraw(force: bool) {
    let bat = sysinfo::battery();
    let clock = sysinfo::clock_text();
    with(|b| {
        if b.full {
            return;
        }
        let key = format!("{}|{}|{}|{:?}|{}|{}", b.app, b.title, clock, bat.as_ref().map(|x| (x.pct, x.plugged, x.charging)), b.light, b.net.0 as u8 * 2 + b.net.1 as u8);
        if !force && key == b.last_key && b.surface.is_some() {
            return;
        }
        b.last_key = key;
        let m = ui::primary_monitor().rcMonitor;
        let s = b.dpi;
        let (w, h) = ((m.right - m.left) as u32, height_px(s) as u32);
        let surf = b.surface.get_or_insert_with(|| Surface::new(w, h));
        if surf.width() != w || surf.height() != h {
            *surf = Surface::new(w, h);
        }
        let th = render::theme(b.light);
        let pm = surf.canvas();
        pm.fill(tiny_skia::Color::TRANSPARENT);
        let (wf, hf) = (w as f32, h as f32);
        render::fill_rect(pm, (0.0, 0.0, wf, hf), if b.light { [246, 246, 248, 200] } else { [18, 18, 22, 165] });
        render::fill_rect(pm, (0.0, hf - 1.0, wf, 1.0), if b.light { [0, 0, 0, 30] } else { [255, 255, 255, 40] });
        let fs = 13.0 * s;
        let mut hits = Vec::new();

        // logo: cuatro cuadritos (el de Windows, al estilo de la manzana)
        let mut x = 14.0 * s;
        let (q, g) = (5.5 * s, 1.4 * s);
        let ly = hf / 2.0 - q - g / 2.0;
        for (dx, dy) in [(0.0, 0.0), (q + g, 0.0), (0.0, q + g), (q + g, q + g)] {
            render::fill_rect(pm, (x + dx, ly + dy, q, q), th.fg);
        }
        hits.push(((x - 8.0 * s, 0.0, q * 2.0 + g + 16.0 * s, hf), Hit::Logo));
        x += q * 2.0 + g + 20.0 * s;

        let app = text::ellipsize(Face::Semibold, &b.app, fs, wf * 0.25);
        let aw = text::draw_mid(pm, Face::Semibold, &app, x, 0.0, hf, fs, th.fg);
        hits.push(((x - 8.0 * s, 0.0, aw + 14.0 * s, hf), Hit::App));
        x += aw + 16.0 * s;
        if b.app != "Escritorio" {
            let ww = text::draw_mid(pm, Face::Regular, "Ventana", x, 0.0, hf, fs, th.fg);
            hits.push(((x - 6.0 * s, 0.0, ww + 12.0 * s, hf), Hit::Window));
            x += ww + 18.0 * s;
        }

        // derecha, de derecha a izquierda
        let mut rx = wf - 14.0 * s;
        let cw = text::measure(Face::Regular, &clock, fs);
        rx -= cw;
        text::draw_mid(pm, Face::Regular, &clock, rx, 0.0, hf, fs, th.fg);
        hits.push(((rx - 8.0 * s, 0.0, cw + 16.0 * s, hf), Hit::Clock));
        rx -= 18.0 * s;

        // icono del Centro de Control (dos interruptores tipo pastilla, como en Mac)
        let (ccw, cch) = (15.0 * s, 12.0 * s);
        rx -= ccw;
        let cy0 = hf / 2.0 - cch / 2.0;
        let ph = cch * 0.42;
        let lw = (1.15 * s).max(1.0);
        render::stroke_rounded(pm, (rx, cy0, ccw, ph), ph / 2.0, lw, th.fg);
        render::stroke_rounded(pm, (rx, cy0 + cch - ph, ccw, ph), ph / 2.0, lw, th.fg);
        let dd = ph - 1.6 * s;
        render::fill_circle(pm, rx + ccw - dd / 2.0 - 0.8 * s, cy0 + ph / 2.0, dd / 2.0, th.fg);
        render::fill_circle(pm, rx + dd / 2.0 + 0.8 * s, cy0 + cch - ph / 2.0, dd / 2.0, th.fg);
        hits.push(((rx - 6.0 * s, 0.0, ccw + 12.0 * s, hf), Hit::Control));
        rx -= 16.0 * s;

        let icon = 14.0 * s;
        if let Some(bt) = &bat {
            let (bw, bh) = (22.0 * s, 11.0 * s);
            rx -= bw + 2.0 * s;
            let by = hf / 2.0 - bh / 2.0;
            draw_battery(pm, (rx, by, bw, bh), bt, &th, b.light, s);
            let pct = format!("{}%", bt.pct);
            let pw = text::measure(Face::Regular, &pct, fs);
            rx -= pw + 4.0 * s;
            text::draw_mid(pm, Face::Regular, &pct, rx, 0.0, hf, fs, th.fg);
            hits.push(((rx - 6.0 * s, 0.0, pw + bw + 20.0 * s, hf), Hit::Battery));
            rx -= 18.0 * s;
        }

        let slot = icon + 4.0 * s;
        rx -= slot;
        text::draw_centered(pm, Face::Icons, '\u{E767}', rx + slot / 2.0, hf / 2.0, icon, th.fg);
        hits.push(((rx - 6.0 * s, 0.0, slot + 12.0 * s, hf), Hit::Volume));
        rx -= 14.0 * s;

        rx -= slot;
        let (on, wifi) = b.net;
        let glyph = if on && !wifi { '\u{E839}' } else { '\u{E701}' };
        text::draw_centered(pm, Face::Icons, glyph, rx + slot / 2.0, hf / 2.0, icon, if on { th.fg } else { th.dim });
        if !on {
            // rayita: sin internet
            render::fill_rect(pm, (rx + 2.0 * s, hf / 2.0 - 0.6 * s, slot - 4.0 * s, 1.3 * s), th.dim);
        }
        hits.push(((rx - 6.0 * s, 0.0, slot + 12.0 * s, hf), Hit::Net));
        rx -= 14.0 * s;

        rx -= slot;
        text::draw_centered(pm, Face::Icons, if b.light { '\u{E706}' } else { '\u{E708}' }, rx + slot / 2.0, hf / 2.0, icon, th.fg);
        hits.push(((rx - 6.0 * s, 0.0, slot + 12.0 * s, hf), Hit::Theme));
        rx -= 18.0 * s;

        // titulo de la ventana, tenue, en lo que sobra
        if !b.title.is_empty() && b.title != b.app && rx - x > 80.0 * s {
            let t = text::ellipsize(Face::Regular, &b.title, fs, (rx - x).min(wf * 0.45));
            text::draw_mid(pm, Face::Regular, &t, x, 0.0, hf, fs, th.dim);
        }
        b.hits = hits;
        surf.show(b.hwnd, m.left, m.top);
    });
}

fn draw_battery(pm: &mut tiny_skia::Pixmap, r: (f32, f32, f32, f32), bt: &sysinfo::Battery, th: &render::Theme, light: bool, s: f32) {
    let (x, y, w, h) = r;
    let body = w - 2.5 * s;
    render::stroke_rounded(pm, (x + 0.5, y + 0.5, body - 1.0, h - 1.0), 3.0 * s, 1.0 * s.max(1.0), th.dim);
    render::fill_rounded(pm, (x + body + 0.5 * s, y + h * 0.32, 1.6 * s, h * 0.36), 0.8 * s, th.dim);
    let inner = body - 4.0 * s;
    let fill = (inner * bt.pct as f32 / 100.0).max(1.5 * s);
    let col = if bt.pct <= 20 && !bt.plugged { [255, 69, 58, 255] } else if bt.plugged { [52, 199, 89, 255] } else { th.fg };
    render::fill_rounded(pm, (x + 2.0 * s, y + 2.0 * s, fill, h - 4.0 * s), 1.6 * s, col);
    if bt.plugged {
        // rayito
        let cx = x + body / 2.0;
        let mut pb = tiny_skia::PathBuilder::new();
        pb.move_to(cx + 1.2 * s, y - 0.5 * s);
        pb.line_to(cx - 3.0 * s, y + h * 0.56);
        pb.line_to(cx - 0.2 * s, y + h * 0.56);
        pb.line_to(cx - 1.2 * s, y + h + 0.5 * s);
        pb.line_to(cx + 3.0 * s, y + h * 0.44);
        pb.line_to(cx + 0.2 * s, y + h * 0.44);
        pb.close();
        if let Some(path) = pb.finish() {
            let mut p = tiny_skia::Paint::default();
            p.anti_alias = true;
            let c = if light { [20, 20, 22, 255] } else { [255, 255, 255, 255] };
            p.set_color(tiny_skia::Color::from_rgba8(c[0], c[1], c[2], c[3]));
            pm.fill_path(&path, &p, tiny_skia::FillRule::Winding, tiny_skia::Transform::identity(), None);
            let edge = if light { [246, 246, 248, 255] } else { [28, 28, 32, 255] };
            p.set_color(tiny_skia::Color::from_rgba8(edge[0], edge[1], edge[2], edge[3]));
            let st = tiny_skia::Stroke { width: 0.9 * s, ..tiny_skia::Stroke::default() };
            pm.stroke_path(&path, &p, &st, tiny_skia::Transform::identity(), None);
        }
    }
}

// ---------- menus ----------

fn system_menu(hwnd: HWND, x: i32, y: i32) {
    use MenuItem::*;
    let items = [
        Item(1, "Menú Inicio"),
        Item(2, "Acerca de este equipo"),
        Sep,
        Item(3, "Configuración"),
        Item(10, "Monitor de Actividad"),
        Item(4, "Administrador de tareas"),
        Sep,
        Item(5, "Suspender"),
        Item(6, "Reiniciar…"),
        Item(7, "Apagar…"),
        Sep,
        Item(8, "Bloquear pantalla"),
        Item(9, "Cerrar sesión…"),
    ];
    match ui::popup(hwnd, &items, x, y, true) {
        1 => ui::press(&[VK_LWIN]),
        2 => ui::open("ms-settings:about"),
        3 => ui::open("ms-settings:"),
        4 => ui::open("taskmgr.exe"),
        10 => crate::activity::open(),
        5 => unsafe {
            SetSuspendState(0, 0, 0);
        },
        6 => {
            if ui::confirm(hwnd, "¿Seguro que quieres reiniciar? Guarda tu trabajo antes.") {
                ui::run_hidden("shutdown.exe", "/r /t 0");
            }
        }
        7 => {
            if ui::confirm(hwnd, "¿Seguro que quieres apagar? Guarda tu trabajo antes.") {
                ui::run_hidden("shutdown.exe", "/s /t 0");
            }
        }
        8 => ui::press(&[VK_LWIN, b'L']),
        9 => {
            if ui::confirm(hwnd, "¿Seguro que quieres cerrar sesión? Guarda tu trabajo antes.") {
                ui::run_hidden("shutdown.exe", "/l");
            }
        }
        _ => {}
    }
}

fn app_menu(hwnd: HWND, target: HWND, x: i32, y: i32) {
    use MenuItem::*;
    if target.is_null() || unsafe { IsWindow(target) } == 0 {
        return;
    }
    let zoomed = unsafe { IsZoomed(target) } != 0;
    let items = [
        Item(100, "Minimizar"),
        Item(101, if zoomed { "Restaurar tamaño" } else { "Maximizar" }),
        Sep,
        Item(102, "Cerrar ventana"),
    ];
    unsafe {
        match ui::popup(hwnd, &items, x, y, true) {
            100 => { ShowWindow(target, SW_MINIMIZE); }
            101 => { ShowWindow(target, if zoomed { SW_RESTORE } else { SW_MAXIMIZE }); }
            102 => { PostMessageW(target, WM_CLOSE, 0, 0); }
            _ => {}
        }
    }
}

fn window_menu(hwnd: HWND, target: HWND, x: i32, y: i32) {
    if target.is_null() || unsafe { IsWindow(target) } == 0 {
        return;
    }
    let mut items: Vec<MenuItem> = Vec::new();
    for (i, (id, t)) in ui::TILE_MODES.iter().enumerate() {
        if i == 2 || i == 6 {
            items.push(MenuItem::Sep);
        }
        items.push(MenuItem::Item(*id, t));
    }
    let id = ui::popup(hwnd, &items, x, y, true);
    if id > 0 {
        ui::tile(target, id);
        ui::bring_front(target);
    }
}

fn click(hwnd: HWND, x: f32) {
    let Some((hits, fg, dpi, light)) = with(|b| (b.hits.clone(), b.fg, b.dpi, b.light)) else { return };
    let Some(&(r, hit)) = hits.iter().find(|(r, _)| x >= r.0 && x <= r.0 + r.2) else { return };
    let m = ui::primary_monitor().rcMonitor;
    let (mx, my) = (m.left + r.0 as i32, m.top + height_px(dpi));
    match hit {
        Hit::Logo => system_menu(hwnd, mx, my),
        Hit::App => app_menu(hwnd, fg, mx, my),
        Hit::Window => window_menu(hwnd, fg, mx, my),
        Hit::Clock => crate::notifcenter::toggle(),
        Hit::Net | Hit::Volume | Hit::Battery | Hit::Control => crate::controlcenter::toggle(m.right - (8.0 * dpi) as i32, m.top + height_px(dpi)),
        Hit::Theme => {
            // se cambia en otro hilo: avisarle a todas las ventanas puede tardar
            std::thread::spawn(move || util::set_light_theme(!light));
        }
    }
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    match msg {
        WM_LBUTTONUP => {
            let (x, _) = ui::lparam_xy(lp);
            click(hwnd, x);
            0
        }
        WM_TIMER => {
            match wp {
                TIMER_CLOCK => {
                    // cada minuto: reloj, bateria y red
                    let net = sysinfo::network();
                    with(|b| b.net = net);
                    redraw(false);
                    SetTimer(hwnd, TIMER_CLOCK, sysinfo::ms_to_next_minute(), None);
                }
                TIMER_TITLE => {
                    KillTimer(hwnd, TIMER_TITLE);
                    if let Some(fg) = with(|b| b.fg) {
                        let t = winlist::title_of(fg);
                        with(|b| b.title = t);
                    }
                    redraw(false);
                }
                _ => {}
            }
            0
        }
        WM_POWERBROADCAST => {
            redraw(false);
            1
        }
        WM_APPBAR => {
            if wp as u32 == ABN_FULLSCREENAPP {
                set_full(lp != 0);
            }
            0
        }
        WM_DPICHANGED | WM_DISPLAYCHANGE => {
            with(|b| b.dpi = ui::dpi_of(hwnd));
            register_appbar(hwnd);
            redraw(true);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
