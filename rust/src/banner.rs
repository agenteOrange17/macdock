// Avisos como los de Mac: una tarjetita arriba a la derecha que se va sola.
// Si estas jugando o en pantalla completa, se guardan y salen al terminar (para no sacarte del juego).

use std::cell::RefCell;
use std::collections::VecDeque;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::render::{self, Surface};
use crate::text::{self, Face};
use crate::{menu, ui, util};

const TIMER_HIDE: usize = 1;

#[derive(Clone, Copy, PartialEq)]
pub enum OnClick {
    Nothing,
    Activity,
    Optimize,
    Focus,
    Clock,
}

struct Item {
    title: String,
    text: String,
    click: OnClick,
    glyph: char,
}

struct Bn {
    hwnd: HWND,
    showing: Option<Item>,
    queue: VecDeque<Item>,
    quiet: bool,
    surface: Option<Surface>,
}

thread_local! {
    static BN: RefCell<Option<Bn>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut Bn) -> R) -> Option<R> {
    BN.with(|b| b.try_borrow_mut().ok().and_then(|mut b| b.as_mut().map(f)))
}

fn ensure() -> HWND {
    if let Some(h) = with(|b| b.hwnd) {
        return h;
    }
    let hwnd = ui::layered_window("MacDockRustBanner", proc_, false);
    BN.with(|b| *b.borrow_mut() = Some(Bn { hwnd, showing: None, queue: VecDeque::new(), quiet: false, surface: None }));
    hwnd
}

pub fn show(title: &str, text: &str, glyph: char, click: OnClick) {
    ensure();
    let busy = with(|b| {
        b.queue.push_back(Item { title: title.into(), text: text.into(), click, glyph });
        while b.queue.len() > 5 {
            b.queue.pop_front();
        }
        b.showing.is_some() || b.quiet
    })
    .unwrap_or(true);
    if !busy {
        next();
    }
}

/// en juegos y pantalla completa: los avisos esperan
pub fn set_quiet(q: bool) {
    ensure();
    let release = with(|b| {
        let was = b.quiet;
        b.quiet = q;
        was && !q && b.showing.is_none()
    })
    .unwrap_or(false);
    if release {
        next();
    }
}

fn next() {
    let Some(h) = with(|b| {
        if b.quiet {
            return None;
        }
        b.showing = b.queue.pop_front();
        b.showing.as_ref().map(|_| b.hwnd)
    })
    .flatten() else {
        with(|b| b.surface = None);
        return;
    };
    draw();
    unsafe {
        ShowWindow(h, SW_SHOWNOACTIVATE);
        SetTimer(h, TIMER_HIDE, 8000, None);
    }
}

fn hide() {
    if let Some(h) = with(|b| {
        b.showing = None;
        b.hwnd
    }) {
        unsafe {
            KillTimer(h, TIMER_HIDE);
            ShowWindow(h, SW_HIDE);
        }
    }
    next();
}

fn draw() {
    with(|b| {
        let Some(it) = &b.showing else { return };
        let mon = ui::cursor_monitor().rcMonitor;
        let d = ui::dpi_of_monitor(&mon);
        let light = util::light_theme();
        let th = render::theme(light);
        let m = 14.0 * d;
        let pw = 350.0 * d;
        let ph = 68.0 * d;
        let (w, h) = ((pw + m * 2.0).ceil() as u32, (ph + m * 2.0).ceil() as u32);
        let surf = b.surface.get_or_insert_with(|| Surface::new(w, h));
        if surf.width() != w || surf.height() != h {
            *surf = Surface::new(w, h);
        }
        let pm = surf.canvas();
        pm.fill(tiny_skia::Color::TRANSPARENT);
        let r = (m, m, pw, ph);
        menu::shadow(pm, r, 16.0 * d, d);
        render::fill_rounded(pm, r, 16.0 * d, if light { [246, 246, 248, 250] } else { [44, 44, 48, 250] });
        render::stroke_rounded(pm, r, 16.0 * d, 1.0, th.edge);
        let isz = 38.0 * d;
        let ix = m + 14.0 * d;
        let iy = m + (ph - isz) / 2.0;
        render::fill_rounded(pm, (ix, iy, isz, isz), 9.0 * d, [10, 132, 255, 255]);
        text::draw_centered(pm, Face::Icons, it.glyph, ix + isz / 2.0, iy + isz / 2.0, 18.0 * d, [255, 255, 255, 255]);
        let tx = ix + isz + 12.0 * d;
        let tmax = m + pw - tx - 14.0 * d;
        text::draw(pm, Face::Semibold, &text::ellipsize(Face::Semibold, &it.title, 13.5 * d, tmax), tx, m + ph / 2.0 - 3.0 * d, 13.5 * d, th.fg);
        text::draw(pm, Face::Regular, &text::ellipsize(Face::Regular, &it.text, 12.5 * d, tmax), tx, m + ph / 2.0 + 14.0 * d, 12.5 * d, th.dim);
        let top = mon.top + crate::menubar::height_px(d) + (6.0 * d) as i32 - m as i32;
        let left = mon.right - w as i32 - (8.0 * d) as i32 + m as i32;
        surf.show(b.hwnd, left, top);
    });
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    match msg {
        WM_TIMER if wp == TIMER_HIDE => {
            hide();
            0
        }
        WM_LBUTTONUP => {
            let click = with(|b| b.showing.as_ref().map(|i| i.click)).flatten().unwrap_or(OnClick::Nothing);
            hide();
            match click {
                OnClick::Activity => crate::activity::open(),
                OnClick::Optimize => crate::optimize::open(),
                OnClick::Focus => crate::focus::open(),
                OnClick::Clock => crate::clockapp::open(),
                OnClick::Nothing => {}
            }
            0
        }
        WM_RBUTTONUP => {
            hide();
            0
        }
        WM_DPICHANGED => 0, // otra escala de pantalla: el dibujo ya va al tamaño correcto
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
