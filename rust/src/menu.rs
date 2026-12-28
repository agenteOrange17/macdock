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

struct Row {
    id: usize,
    text: String,
    enabled: bool,
    checked: bool,
    sep: bool,
    y: f32,
    h: f32,
}

struct Menu {
    hwnd: HWND,
    rows: Vec<Row>,
    hover: Option<usize>,
    done: Option<usize>,
    surface: Option<Surface>,
    panel: (f32, f32, f32, f32),
    pos: (i32, i32),
    light: bool,
    dpi: f32,
}

thread_local! {
    static MENU: RefCell<Option<Menu>> = const { RefCell::new(None) };
    static WINDOW: RefCell<HWND> = const { RefCell::new(std::ptr::null_mut()) };
}

fn with<R>(f: impl FnOnce(&mut Menu) -> R) -> Option<R> {
    MENU.with(|b| b.try_borrow_mut().ok().and_then(|mut b| b.as_mut().map(f)))
}

fn window() -> HWND {
    WINDOW.with(|w| {
        let mut w = w.borrow_mut();
        if w.is_null() {
            *w = ui::layered_window("MacDockRustMenu", proc_, true);
        }
        *w
    })
}

pub fn popup(owner: HWND, items: &[MenuItem], x: i32, y: i32, from_top: bool) -> usize {
    let _ = owner;
    // ya hay un menu abierto (no deberia pasar): no se abre otro encima
    if MENU.with(|m| m.borrow().is_some()) {
        return 0;
    }
    let hwnd = window();
    if hwnd.is_null() {
        return 0;
    }
    let dpi = ui::dpi_of(hwnd);
    let light = util::light_theme();
    let fs = 13.5 * dpi;
    let row_h = 24.0 * dpi;
    let sep_h = 9.0 * dpi;
    let pad_y = 5.0 * dpi;
    let check_w = 24.0 * dpi;
    let margin = 14.0 * dpi; // espacio para la sombra

    let mut rows = Vec::new();
    let mut yy = margin + pad_y;
    let mut text_w: f32 = 0.0;
    for it in items {
        let (id, t, enabled, checked, sep) = match it {
            MenuItem::Item(id, t) => (*id, t.to_string(), true, false, false),
            MenuItem::Checked(id, t, on) => (*id, t.to_string(), true, *on, false),
            MenuItem::Disabled(t) => (0, t.to_string(), false, false, false),
            MenuItem::Sep => (0, String::new(), false, false, true),
        };
        let h = if sep { sep_h } else { row_h };
        if !sep {
            text_w = text_w.max(text::measure(Face::Regular, &t, fs));
        }
        rows.push(Row { id, text: t, enabled, checked, sep, y: yy, h });
        yy += h;
    }
    let pw = (text_w + check_w + 22.0 * dpi).max(180.0 * dpi);
    let ph = yy - margin + pad_y;
    let (w, h) = ((pw + margin * 2.0).ceil() as i32, (ph + margin * 2.0).ceil() as i32);

    // que no se salga de la pantalla
    let mi = ui::monitor_of(hwnd);
    let mon: RECT = {
        let pt = windows_sys::Win32::Foundation::POINT { x, y };
        unsafe {
            let m = windows_sys::Win32::Graphics::Gdi::MonitorFromPoint(pt, windows_sys::Win32::Graphics::Gdi::MONITOR_DEFAULTTONEAREST);
            let mut info: windows_sys::Win32::Graphics::Gdi::MONITORINFO = std::mem::zeroed();
            info.cbSize = std::mem::size_of_val(&info) as u32;
            if windows_sys::Win32::Graphics::Gdi::GetMonitorInfoW(m, &mut info) != 0 { info.rcMonitor } else { mi.rcMonitor }
        }
    };
    let m = margin as i32;
    let mut left = x - m;
    let mut top = if from_top { y - m + (2.0 * dpi) as i32 } else { y - h + m };
    left = left.min(mon.right - w + m).max(mon.left - m);
    top = top.min(mon.bottom - h + m).max(mon.top - m);

    MENU.with(|b| {
        *b.borrow_mut() = Some(Menu {
            hwnd, rows, hover: None, done: None, surface: None, panel: (margin, margin, pw, ph), pos: (left, top), light, dpi,
        })
    });
    draw();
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

fn row_at(x: f32, y: f32) -> Option<usize> {
    with(|m| {
        let p = m.panel;
        if x < p.0 || x > p.0 + p.2 {
            return None;
        }
        m.rows.iter().position(|r| !r.sep && r.enabled && y >= r.y && y < r.y + r.h)
    })
    .flatten()
}

fn inside_panel(x: f32, y: f32) -> bool {
    with(|m| {
        let p = m.panel;
        x >= p.0 && x <= p.0 + p.2 && y >= p.1 && y <= p.1 + p.3
    })
    .unwrap_or(false)
}

/// mensajes de mouse y teclado del menu; true si ya se atendio
fn handle(msg: &MSG) -> bool {
    let (x, y) = ui::lparam_xy(msg.lParam);
    match msg.message {
        WM_MOUSEMOVE => {
            let hv = row_at(x, y);
            let changed = with(|m| {
                let c = m.hover != hv;
                m.hover = hv;
                c
            })
            .unwrap_or(false);
            if changed {
                draw();
            }
            true
        }
        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
            if !inside_panel(x, y) {
                with(|m| m.done = Some(0)); // clic afuera: se cierra
            }
            true
        }
        WM_LBUTTONUP | WM_RBUTTONUP => {
            if let Some(i) = row_at(x, y) {
                with(|m| m.done = Some(m.rows[i].id));
            }
            true
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            match msg.wParam as u32 {
                0x1B | 0x12 => {
                    with(|m| m.done = Some(0));
                }
                0x0D | 0x20 => {
                    with(|m| m.done = Some(m.hover.map(|i| m.rows[i].id).unwrap_or(0)));
                }
                0x26 | 0x28 => {
                    with(|m| {
                        let usable: Vec<usize> = m.rows.iter().enumerate().filter(|(_, r)| !r.sep && r.enabled).map(|(i, _)| i).collect();
                        if usable.is_empty() {
                            return;
                        }
                        let pos = m.hover.and_then(|h| usable.iter().position(|&u| u == h));
                        let n = usable.len();
                        let next = match (pos, msg.wParam == 0x28) {
                            (None, true) => 0,
                            (None, false) => n - 1,
                            (Some(p), true) => (p + 1) % n,
                            (Some(p), false) => (p + n - 1) % n,
                        };
                        m.hover = Some(usable[next]);
                    });
                    draw();
                }
                _ => {}
            }
            true
        }
        WM_CHAR | WM_SYSCHAR | WM_KEYUP | WM_SYSKEYUP => true,
        _ => false,
    }
}

fn draw() {
    with(|m| {
        let p = m.panel;
        let (w, h) = ((p.2 + p.0 * 2.0).ceil() as u32, (p.3 + p.1 * 2.0).ceil() as u32);
        let surf = m.surface.get_or_insert_with(|| Surface::new(w, h));
        if surf.width() != w || surf.height() != h {
            *surf = Surface::new(w, h);
        }
        let d = m.dpi;
        let th = render::theme(m.light);
        let pm = surf.canvas();
        pm.fill(tiny_skia::Color::TRANSPARENT);
        shadow(pm, p, 8.0 * d, d);
        let bg = if m.light { [246, 246, 248, 250] } else { [40, 40, 44, 250] };
        render::fill_rounded(pm, p, 8.0 * d, bg);
        render::stroke_rounded(pm, p, 8.0 * d, 1.0, th.edge);
        let fs = 13.5 * d;
        let sep_col = if m.light { [0, 0, 0, 28] } else { [255, 255, 255, 30] };
        for (i, r) in m.rows.iter().enumerate() {
            if r.sep {
                render::fill_rect(pm, (p.0 + 10.0 * d, r.y + r.h / 2.0, p.2 - 20.0 * d, 1.0), sep_col);
                continue;
            }
            let hot = m.hover == Some(i);
            if hot {
                render::fill_rounded(pm, (p.0 + 5.0 * d, r.y, p.2 - 10.0 * d, r.h), 5.0 * d, th.select);
            }
            let col = if !r.enabled { th.dim } else if hot { [255, 255, 255, 255] } else { th.fg };
            if r.checked {
                check(pm, p.0 + 13.0 * d, r.y + r.h / 2.0, d, col);
            }
            text::draw_mid(pm, Face::Regular, &r.text, p.0 + 26.0 * d, r.y, r.h, fs, col);
        }
        surf.show(m.hwnd, m.pos.0, m.pos.1);
    });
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
            if wp & 0xFFFF == 0 {
                with(|m| {
                    if m.done.is_none() {
                        m.done = Some(0);
                    }
                });
            }
            0
        }
        WM_CAPTURECHANGED | WM_CANCELMODE => {
            if lp as HWND != hwnd {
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
