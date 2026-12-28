// Menus con estilo de Mac: esquinas redondeadas, sombra suave, la opcion bajo el mouse en azul y palomita.
// Funciona como el menu de Windows: se abre, esperas la eleccion y regresa lo que elegiste (0 = nada).

use std::cell::RefCell;

use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, SetFocus};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::render::{self, Surface};
use crate::text::{self, Face};
use crate::ui::{self, MenuItem};
use crate::util;

#[derive(Clone)]
struct Def {
    id: usize,
    text: String,
    enabled: bool,
    checked: bool,
    sep: bool,
    sub: Vec<Def>, // si tiene: al pasar el mouse abre otro menu al lado (como el dock clasico)
}

fn defs(items: &[MenuItem]) -> Vec<Def> {
    items
        .iter()
        .map(|it| match it {
            MenuItem::Item(id, t) => Def { id: *id, text: t.to_string(), enabled: true, checked: false, sep: false, sub: Vec::new() },
            MenuItem::Checked(id, t, on) => Def { id: *id, text: t.to_string(), enabled: true, checked: *on, sep: false, sub: Vec::new() },
            MenuItem::Disabled(t) => Def { id: 0, text: t.to_string(), enabled: false, checked: false, sep: false, sub: Vec::new() },
            MenuItem::Sep => Def { id: 0, text: String::new(), enabled: false, checked: false, sep: true, sub: Vec::new() },
            MenuItem::Sub(t, inner) => Def { id: 0, text: t.to_string(), enabled: true, checked: false, sep: false, sub: defs(inner) },
        })
        .collect()
}

struct Row {
    def: Def,
    y: f32,
    h: f32,
}

/// un nivel del menu (el principal o un submenu), cada uno en su ventana
struct Level {
    hwnd: HWND,
    rows: Vec<Row>,
    hover: Option<usize>,
    surface: Option<Surface>,
    panel: (f32, f32, f32, f32),
    pos: (i32, i32),
    from: Option<usize>, // fila del nivel de atras que abrio este submenu
}

struct Menu {
    levels: Vec<Level>,
    done: Option<usize>,
    light: bool,
    dpi: f32,
}

thread_local! {
    static MENU: RefCell<Option<Menu>> = const { RefCell::new(None) };
    static WINDOWS: RefCell<Vec<HWND>> = const { RefCell::new(Vec::new()) };
}

fn with<R>(f: impl FnOnce(&mut Menu) -> R) -> Option<R> {
    MENU.with(|b| b.try_borrow_mut().ok().and_then(|mut b| b.as_mut().map(f)))
}

/// ventana para el nivel n (0 = principal, que recibe el teclado; las demas no se activan)
fn window(n: usize) -> HWND {
    WINDOWS.with(|w| {
        let mut w = w.borrow_mut();
        while w.len() <= n {
            let i = w.len();
            let h = if i == 0 { ui::layered_window("MacDockRustMenu", proc_, true) } else { ui::layered_window("MacDockRustSubMenu", proc_, false) };
            w.push(h);
        }
        w[n]
    })
}

fn monitor_at(x: i32, y: i32) -> RECT {
    let pt = windows_sys::Win32::Foundation::POINT { x, y };
    unsafe {
        let m = windows_sys::Win32::Graphics::Gdi::MonitorFromPoint(pt, windows_sys::Win32::Graphics::Gdi::MONITOR_DEFAULTTONEAREST);
        let mut info: windows_sys::Win32::Graphics::Gdi::MONITORINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of_val(&info) as u32;
        windows_sys::Win32::Graphics::Gdi::GetMonitorInfoW(m, &mut info);
        info.rcMonitor
    }
}

/// arma un nivel: filas, tamaño y lugar en pantalla
fn layout(hwnd: HWND, items: Vec<Def>, dpi: f32) -> (Vec<Row>, (f32, f32, f32, f32), i32, i32) {
    let fs = 13.5 * dpi;
    let row_h = 24.0 * dpi;
    let sep_h = 9.0 * dpi;
    let pad_y = 5.0 * dpi;
    let check_w = 24.0 * dpi;
    let arrow_w = 18.0 * dpi;
    let margin = 14.0 * dpi; // espacio para la sombra
    let _ = hwnd;
    let mut rows = Vec::new();
    let mut yy = margin + pad_y;
    let mut text_w: f32 = 0.0;
    let mut has_sub = false;
    for d in items {
        let h = if d.sep { sep_h } else { row_h };
        if !d.sep {
            text_w = text_w.max(text::measure(Face::Regular, &d.text, fs));
        }
        has_sub |= !d.sub.is_empty();
        rows.push(Row { def: d, y: yy, h });
        yy += h;
    }
    let pw = (text_w + check_w + 22.0 * dpi + if has_sub { arrow_w } else { 0.0 }).max(180.0 * dpi);
    let ph = yy - margin + pad_y;
    let (w, h) = ((pw + margin * 2.0).ceil() as i32, (ph + margin * 2.0).ceil() as i32);
    (rows, (margin, margin, pw, ph), w, h)
}

pub fn popup(owner: HWND, items: &[MenuItem], x: i32, y: i32, from_top: bool) -> usize {
    let _ = owner;
    // ya hay un menu abierto (no deberia pasar): no se abre otro encima
    if MENU.with(|m| m.borrow().is_some()) {
        return 0;
    }
    let hwnd = window(0);
    if hwnd.is_null() {
        return 0;
    }
    let dpi = ui::dpi_of(hwnd);
    let light = util::light_theme();
    let (rows, panel, w, h) = layout(hwnd, defs(items), dpi);
    let mon = monitor_at(x, y);
    let m = panel.0 as i32;
    let mut left = x - m;
    let mut top = if from_top { y - m + (2.0 * dpi) as i32 } else { y - h + m };
    left = left.min(mon.right - w + m).max(mon.left - m);
    top = top.min(mon.bottom - h + m).max(mon.top - m);

    MENU.with(|b| {
        *b.borrow_mut() = Some(Menu {
            levels: vec![Level { hwnd, rows, hover: None, surface: None, panel, pos: (left, top), from: None }],
            done: None,
            light,
            dpi,
        })
    });
    draw(0);
    // la ventana que estabas usando: se le regresa el foco al cerrar el menu
    let prev = unsafe { GetForegroundWindow() };
    unsafe {
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        SetFocus(hwnd);
        SetCapture(hwnd);
    }

    // esperar la eleccion (los demas mensajes siguen funcionando: el dock no se congela)
    let mut msg: MSG = unsafe { std::mem::zeroed() };
    loop {
        if with(|m| m.done.is_some()).unwrap_or(true) {
            break;
        }
        let r = unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) };
        if r <= 0 {
            unsafe { PostQuitMessage(0) };
            with(|m| m.done = Some(0));
            break;
        }
        if msg.hwnd == hwnd && handle(&msg) {
            continue;
        }
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    close_from(1);
    unsafe {
        ReleaseCapture();
        ShowWindow(hwnd, SW_HIDE);
        if !prev.is_null() && prev != hwnd && IsWindow(prev) != 0 && util::window_pid(prev) != util::my_pid() {
            SetForegroundWindow(prev);
        }
    }
    let id = with(|m| m.done.unwrap_or(0)).unwrap_or(0);
    MENU.with(|b| *b.borrow_mut() = None);
    id
}

/// cierra los submenus desde el nivel n
fn close_from(n: usize) {
    let hs: Vec<HWND> = with(|m| m.levels.drain(n.min(m.levels.len())..).map(|l| l.hwnd).collect()).unwrap_or_default();
    for h in hs {
        unsafe { ShowWindow(h, SW_HIDE) };
    }
}

/// abre el submenu de la fila `row` del nivel `n`, a un lado
fn open_sub(n: usize, row: usize) {
    let Some((sub, rx, ry, rw, dpi, already)) = with(|m| {
        let l = &m.levels[n];
        let r = &l.rows[row];
        let already = m.levels.get(n + 1).map(|_| true).unwrap_or(false);
        (r.def.sub.clone(), l.pos.0 as f32 + l.panel.0, l.pos.1 as f32 + r.y, l.panel.2, m.dpi, already)
    }) else { return };
    if sub.is_empty() {
        return;
    }
    if already {
        close_from(n + 1);
    }
    let hwnd = window(n + 1);
    let (rows, panel, w, h) = layout(hwnd, sub, dpi);
    let m = panel.0 as i32;
    let mon = monitor_at(rx as i32, ry as i32);
    // a la derecha del menu; si no cabe, a la izquierda
    let mut left = (rx + rw) as i32 - m - (4.0 * dpi) as i32;
    if left + w - m > mon.right {
        left = rx as i32 - w + m + (4.0 * dpi) as i32;
    }
    let mut top = ry as i32 - m - (5.0 * dpi) as i32;
    top = top.min(mon.bottom - h + m).max(mon.top - m);
    left = left.max(mon.left - m);
    with(|mm| mm.levels.push(Level { hwnd, rows, hover: None, surface: None, panel, pos: (left, top), from: Some(row) }));
    draw(n + 1);
    unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
}

/// (nivel, fila) bajo el punto de pantalla; el submenu de mas arriba gana
fn hit(sx: i32, sy: i32) -> Option<(usize, Option<usize>)> {
    with(|m| {
        for (n, l) in m.levels.iter().enumerate().rev() {
            let (x, y) = ((sx - l.pos.0) as f32, (sy - l.pos.1) as f32);
            let p = l.panel;
            if x >= p.0 && x <= p.0 + p.2 && y >= p.1 && y <= p.1 + p.3 {
                let row = l.rows.iter().position(|r| !r.def.sep && r.def.enabled && y >= r.y && y < r.y + r.h);
                return Some((n, row));
            }
        }
        None
    })
    .flatten()
}

fn screen_xy(msg: &MSG) -> (i32, i32) {
    let (x, y) = ui::lparam_xy(msg.lParam);
    let base = with(|m| m.levels[0].pos).unwrap_or((0, 0));
    (base.0 + x as i32, base.1 + y as i32)
}

fn set_hover(n: usize, row: Option<usize>) {
    let changed = with(|m| {
        let c = m.levels[n].hover != row;
        m.levels[n].hover = row;
        c
    })
    .unwrap_or(false);
    if changed {
        draw(n);
    }
}

fn activate(n: usize, row: usize) {
    let has_sub = with(|m| !m.levels[n].rows[row].def.sub.is_empty()).unwrap_or(false);
    if has_sub {
        open_sub(n, row);
    } else {
        with(|m| m.done = Some(m.levels[n].rows[row].def.id));
    }
}

/// mensajes de mouse y teclado del menu; true si ya se atendio
fn handle(msg: &MSG) -> bool {
    match msg.message {
        WM_MOUSEMOVE => {
            let (sx, sy) = screen_xy(msg);
            if let Some((n, row)) = hit(sx, sy) {
                set_hover(n, row);
                let depth = with(|m| m.levels.len()).unwrap_or(1);
                if let Some(r) = row {
                    let (has_sub, open_now) = with(|m| (!m.levels[n].rows[r].def.sub.is_empty(), m.levels.len() > n + 1)).unwrap_or((false, false));
                    if has_sub {
                        // ya esta abierto el de esta fila: no se vuelve a abrir
                        let same = open_now && with(|m| m.levels[n + 1].from == Some(r)).unwrap_or(false);
                        if !same {
                            open_sub(n, r);
                        }
                    } else if depth > n + 1 {
                        close_from(n + 1);
                    }
                }
            }
            true
        }
        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
            let (sx, sy) = screen_xy(msg);
            if hit(sx, sy).is_none() {
                with(|m| m.done = Some(0)); // clic afuera: se cierra
            }
            true
        }
        WM_LBUTTONUP | WM_RBUTTONUP => {
            let (sx, sy) = screen_xy(msg);
            if let Some((n, Some(r))) = hit(sx, sy) {
                activate(n, r);
            }
            true
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let deep = with(|m| m.levels.len() - 1).unwrap_or(0);
            match msg.wParam as u32 {
                0x1B | 0x25 if deep > 0 => close_from(deep), // Esc o flecha izquierda: cierra el submenu
                0x1B | 0x12 => {
                    with(|m| m.done = Some(0));
                }
                0x0D | 0x20 | 0x27 => {
                    if let Some(r) = with(|m| m.levels[deep].hover).flatten() {
                        if msg.wParam as u32 != 0x27 || with(|m| !m.levels[deep].rows[r].def.sub.is_empty()).unwrap_or(false) {
                            activate(deep, r);
                        }
                    } else if msg.wParam as u32 != 0x27 {
                        with(|m| m.done = Some(0));
                    }
                }
                0x26 | 0x28 => {
                    with(|m| {
                        let l = &mut m.levels[deep];
                        let usable: Vec<usize> = l.rows.iter().enumerate().filter(|(_, r)| !r.def.sep && r.def.enabled).map(|(i, _)| i).collect();
                        if usable.is_empty() {
                            return;
                        }
                        let pos = l.hover.and_then(|h| usable.iter().position(|&u| u == h));
                        let n = usable.len();
                        let next = match (pos, msg.wParam == 0x28) {
                            (None, true) => 0,
                            (None, false) => n - 1,
                            (Some(p), true) => (p + 1) % n,
                            (Some(p), false) => (p + n - 1) % n,
                        };
                        l.hover = Some(usable[next]);
                    });
                    draw(deep);
                }
                _ => {}
            }
            true
        }
        WM_CHAR | WM_SYSCHAR | WM_KEYUP | WM_SYSKEYUP => true,
        _ => false,
    }
}

fn draw(n: usize) {
    with(|m| {
        let (light, d) = (m.light, m.dpi);
        let Some(l) = m.levels.get_mut(n) else { return };
        let p = l.panel;
        let (w, h) = ((p.2 + p.0 * 2.0).ceil() as u32, (p.3 + p.1 * 2.0).ceil() as u32);
        let surf = l.surface.get_or_insert_with(|| Surface::new(w, h));
        if surf.width() != w || surf.height() != h {
            *surf = Surface::new(w, h);
        }
        let th = render::theme(light);
        let pm = surf.canvas();
        pm.fill(tiny_skia::Color::TRANSPARENT);
        shadow(pm, p, 8.0 * d, d);
        let bg = if light { [246, 246, 248, 252] } else { [40, 40, 44, 252] };
        render::fill_rounded(pm, p, 8.0 * d, bg);
        render::stroke_rounded(pm, p, 8.0 * d, 1.0, th.edge);
        let fs = 13.5 * d;
        let sep_col = if light { [0, 0, 0, 28] } else { [255, 255, 255, 30] };
        for (i, r) in l.rows.iter().enumerate() {
            if r.def.sep {
                render::fill_rect(pm, (p.0 + 10.0 * d, r.y + r.h / 2.0, p.2 - 20.0 * d, 1.0), sep_col);
                continue;
            }
            let hot = l.hover == Some(i);
            if hot {
                render::fill_rounded(pm, (p.0 + 5.0 * d, r.y, p.2 - 10.0 * d, r.h), 5.0 * d, th.select);
            }
            let col = if !r.def.enabled { th.dim } else if hot { [255, 255, 255, 255] } else { th.fg };
            if r.def.checked {
                check(pm, p.0 + 13.0 * d, r.y + r.h / 2.0, d, col);
            }
            text::draw_mid(pm, Face::Regular, &r.def.text, p.0 + 26.0 * d, r.y, r.h, fs, col);
            if !r.def.sub.is_empty() {
                arrow(pm, p.0 + p.2 - 14.0 * d, r.y + r.h / 2.0, d, col);
            }
        }
        surf.show(l.hwnd, l.pos.0, l.pos.1);
    });
}

/// flechita › de las opciones que abren otro menu
fn arrow(pm: &mut tiny_skia::Pixmap, cx: f32, cy: f32, d: f32, c: [u8; 4]) {
    let mut pb = tiny_skia::PathBuilder::new();
    pb.move_to(cx - 2.0 * d, cy - 4.0 * d);
    pb.line_to(cx + 2.0 * d, cy);
    pb.line_to(cx - 2.0 * d, cy + 4.0 * d);
    if let Some(path) = pb.finish() {
        let mut paint = tiny_skia::Paint::default();
        paint.anti_alias = true;
        paint.set_color(tiny_skia::Color::from_rgba8(c[0], c[1], c[2], c[3]));
        let st = tiny_skia::Stroke { width: 1.6 * d, line_cap: tiny_skia::LineCap::Round, line_join: tiny_skia::LineJoin::Round, ..Default::default() };
        pm.stroke_path(&path, &paint, &st, tiny_skia::Transform::identity(), None);
    }
}

/// sombra suave alrededor de un panel
pub fn shadow(pm: &mut tiny_skia::Pixmap, p: (f32, f32, f32, f32), radius: f32, d: f32) {
    for i in (1..=7).rev() {
        let g = i as f32 * 1.6 * d;
        let a = (14 - i * 2).max(2) as u8;
        render::fill_rounded(pm, (p.0 - g, p.1 - g + 3.0 * d, p.2 + g * 2.0, p.3 + g * 2.0), radius + g, [0, 0, 0, a]);
    }
}

fn check(pm: &mut tiny_skia::Pixmap, cx: f32, cy: f32, d: f32, c: [u8; 4]) {
    let mut pb = tiny_skia::PathBuilder::new();
    pb.move_to(cx - 4.5 * d, cy + 0.2 * d);
    pb.line_to(cx - 1.5 * d, cy + 3.2 * d);
    pb.line_to(cx + 4.5 * d, cy - 3.6 * d);
    if let Some(path) = pb.finish() {
        let mut paint = tiny_skia::Paint::default();
        paint.anti_alias = true;
        paint.set_color(tiny_skia::Color::from_rgba8(c[0], c[1], c[2], c[3]));
        let st = tiny_skia::Stroke { width: 1.8 * d, line_cap: tiny_skia::LineCap::Round, line_join: tiny_skia::LineJoin::Round, ..Default::default() };
        pm.stroke_path(&path, &paint, &st, tiny_skia::Transform::identity(), None);
    }
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    match msg {
        WM_ACTIVATE => {
            let main = WINDOWS.with(|w| w.borrow().first().copied() == Some(hwnd));
            if main && wp & 0xFFFF == 0 {
                with(|m| {
                    if m.done.is_none() {
                        m.done = Some(0);
                    }
                });
            }
            0
        }
        WM_CAPTURECHANGED | WM_CANCELMODE => {
            let main = WINDOWS.with(|w| w.borrow().first().copied() == Some(hwnd));
            if main && lp as HWND != hwnd {
                with(|m| {
                    if m.done.is_none() {
                        m.done = Some(0);
                    }
                });
            }
            0
        }
        WM_MOUSEACTIVATE => MA_NOACTIVATE as isize,
        WM_DPICHANGED => 0, // otra escala de pantalla: el dibujo ya va al tamaño correcto
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
