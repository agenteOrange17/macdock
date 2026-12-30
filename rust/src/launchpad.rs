// Launchpad (Alt + Shift + Espacio, o su icono en el dock): todas tus apps en cuadricula, por paginas,
// con buscador arriba. Al cerrarlo se suelta la memoria del dibujo (y la de los iconos al minuto).

use std::cell::RefCell;
use std::sync::Arc;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, SetFocus, MOD_ALT, MOD_NOREPEAT, MOD_SHIFT};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::applist::{self, AppEntry, IconCache};
use crate::input::LineInput;
use crate::render::{self, Surface};
use crate::text::{self, Face};
use crate::{ui, util};

const HK_LAUNCHPAD: i32 = 20;
const WM_APPS_READY: u32 = WM_APP + 6;
const WM_ICONS_READY: u32 = WM_APP + 60;
const TIMER_FADE: usize = 1;
const TIMER_ICONS: usize = 2;
const TIMER_FREE: usize = 3;
const COLS: usize = 7;
const ROWS: usize = 5;

struct Pad {
    hwnd: HWND,
    open: bool,
    input: LineInput,
    shown: Vec<AppEntry>,
    page: usize,
    hover: Option<usize>,
    icons: IconCache,
    surface: Option<Surface>,
    alpha: u8,
    items: Vec<((f32, f32, f32, f32), usize)>,
    dots: Vec<((f32, f32, f32, f32), usize)>,
    search_rect: (f32, f32, f32, f32),
    wheel: i32,
    mon: windows_sys::Win32::Foundation::RECT,
    bg: Option<tiny_skia::Pixmap>, // tu fondo de pantalla en chiquito: agrandado queda desenfocado
    press_x: Option<f32>,           // arrastrar para cambiar de pagina
}

thread_local! {
    static PAD: RefCell<Option<Pad>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut Pad) -> R) -> Option<R> {
    PAD.with(|b| b.try_borrow_mut().ok().and_then(|mut b| b.as_mut().map(f)))
}

pub fn create() -> HWND {
    let hwnd = ui::layered_window("MacDockRustLaunchpad", proc_, true);
    PAD.with(|b| {
        *b.borrow_mut() = Some(Pad {
            hwnd, open: false, input: LineInput::default(), shown: Vec::new(), page: 0, hover: None, icons: IconCache::new(128),
            surface: None, alpha: 0, items: Vec::new(), dots: Vec::new(), search_rect: (0.0, 0.0, 0.0, 0.0), wheel: 0, mon: unsafe { std::mem::zeroed() }, bg: None, press_x: None,
        })
    });
    with(|p| p.icons.set_notify(hwnd, WM_ICONS_READY));
    applist::ensure(hwnd, WM_APPS_READY); // la lista de apps se arma desde que inicia MacDock: Launchpad abre ya listo
    unsafe {
        if RegisterHotKey(hwnd, HK_LAUNCHPAD, MOD_ALT | MOD_SHIFT | MOD_NOREPEAT, 0x20) == 0 {
            util::log("No se pudo apartar Alt+Shift+Espacio para Launchpad.");
        }
    }
    hwnd
}

pub fn is_open() -> bool {
    with(|p| p.open).unwrap_or(false)
}

pub fn toggle() {
    if is_open() {
        close();
    } else {
        open();
    }
}

fn open() {
    let Some(h) = with(|p| {
        p.open = true;
        p.mon = ui::cursor_monitor().rcMonitor;
        p.input.clear();
        p.page = 0;
        p.hover = None;
        p.alpha = if crate::util::animations() { 60 } else { 255 }; // sin animacion aparece de una vez
        p.hwnd
    }) else { return };
    // fondo desenfocado, como en Mac: tu fondo de pantalla muy chiquito y luego agrandado (casi no gasta)
    let wp = crate::wallpaper::current();
    let small = if wp.is_empty() || !crate::util::setting("launchpad_desenfocado", true) { None } else { crate::shell::thumbnail(&wp, 48) };
    // se agranda una sola vez al abrir (antes se agrandaba en cada dibujo, y eso es lo que mas tardaba)
    let mon = with(|p| p.mon).unwrap_or(unsafe { std::mem::zeroed() });
    let (bw, bh) = ((mon.right - mon.left).max(1) as u32, (mon.bottom - mon.top).max(1) as u32);
    let bg = small.and_then(|bg| {
        let mut full = tiny_skia::Pixmap::new(bw, bh)?;
        let (wf, hf) = (bw as f32, bh as f32);
        let k = (wf / bg.width() as f32).max(hf / bg.height() as f32);
        let paint = tiny_skia::PixmapPaint { quality: tiny_skia::FilterQuality::Bilinear, ..Default::default() };
        let t = tiny_skia::Transform::from_row(k, 0.0, 0.0, k, (wf - bg.width() as f32 * k) / 2.0, (hf - bg.height() as f32 * k) / 2.0);
        full.fill(tiny_skia::Color::from_rgba8(12, 12, 16, 255));
        full.draw_pixmap(0, 0, bg.as_ref(), &paint, t, None);
        render::fill_rect(&mut full, (0.0, 0.0, wf, hf), [10, 10, 16, 150]); // un poco oscuro, para que se lean los nombres
        Some(full)
    });
    with(|p| p.bg = bg);
    unsafe { KillTimer(h, TIMER_FREE) };
    applist::ensure(h, WM_APPS_READY);
    refilter();
    draw();
    unsafe {
        ShowWindow(h, SW_SHOW);
        SetForegroundWindow(h);
        SetFocus(h);
        if crate::util::animations() {
            SetTimer(h, TIMER_FADE, 15, None);
        }
    }
}

pub fn close() {
    let h = with(|p| {
        let was = p.open;
        p.open = false;
        p.surface = None; // la imagen de pantalla completa pesa: se suelta al cerrar
        p.bg = None;
        p.shown.clear();
        (p.hwnd, was)
    });
    if let Some((h, true)) = h {
        unsafe {
            ShowWindow(h, SW_HIDE);
            KillTimer(h, TIMER_FADE);
            KillTimer(h, TIMER_ICONS);
            // si no lo vuelves a abrir en 10 minutos, tambien se sueltan los iconos
            SetTimer(h, TIMER_FREE, 600_000, None);
        }
    }
}

fn refilter() {
    with(|p| {
        let q = applist::search_key(p.input.text.trim());
        let Some(apps) = applist::current() else {
            p.shown.clear();
            return;
        };
        let apps: Arc<Vec<AppEntry>> = apps;
        if q.is_empty() {
            p.shown = apps.iter().cloned().collect();
        } else {
            let mut v: Vec<(u32, &AppEntry)> = apps.iter().map(|a| (applist::score(&a.key, &q), a)).filter(|x| x.0 > 0).collect();
            v.sort_by(|a, b| b.0.cmp(&a.0));
            p.shown = v.into_iter().map(|x| x.1.clone()).collect();
        }
        let pages = pages_of(p.shown.len());
        if p.page >= pages {
            p.page = pages - 1;
        }
        p.hover = None;
    });
}

fn pages_of(n: usize) -> usize {
    n.div_ceil(COLS * ROWS).max(1)
}

fn draw() {
    let missing = with(|p| {
        if !p.open {
            return false;
        }
        let mi = p.mon;
        let dpi = ui::dpi_of_monitor(&mi);
        let (w, h) = ((mi.right - mi.left) as u32, (mi.bottom - mi.top) as u32);
        let surf = p.surface.get_or_insert_with(|| Surface::new(w, h));
        if surf.width() != w || surf.height() != h {
            *surf = Surface::new(w, h);
        }
        let (wf, hf) = (w as f32, h as f32);
        let pm = surf.canvas();
        match &p.bg {
            Some(bg) if bg.width() == w && bg.height() == h => pm.data_mut().copy_from_slice(bg.data()),
            _ => pm.fill(tiny_skia::Color::from_rgba8(12, 12, 16, 228)),
        }
        let white = [255, 255, 255, 255];
        let soft = [255, 255, 255, 150];

        // buscador
        let sw = 280.0 * dpi;
        let sh = 34.0 * dpi;
        let sr = ((wf - sw) / 2.0, 46.0 * dpi, sw, sh);
        render::fill_rounded(pm, sr, 10.0 * dpi, [255, 255, 255, 38]);
        render::stroke_rounded(pm, sr, 10.0 * dpi, 1.0, [255, 255, 255, 50]);
        text::draw_centered(pm, Face::Icons, '\u{E721}', sr.0 + 18.0 * dpi, sr.1 + sh / 2.0, 14.0 * dpi, soft);
        let fs = 15.0 * dpi;
        if p.input.text.is_empty() {
            text::draw_mid(pm, Face::Regular, "Buscar", sr.0 + 36.0 * dpi, sr.1, sh, fs, soft);
        } else {
            let t = text::ellipsize(Face::Regular, &p.input.text, fs, sw - 50.0 * dpi);
            let tw = text::draw_mid(pm, Face::Regular, &t, sr.0 + 36.0 * dpi, sr.1, sh, fs, white);
            render::fill_rect(pm, (sr.0 + 38.0 * dpi + tw, sr.1 + sh * 0.25, 1.5 * dpi, sh * 0.5), white);
        }
        p.search_rect = sr;

        // cuadricula
        let top = sr.1 + sh + 40.0 * dpi;
        // abajo se deja lugar para el dock y los puntitos de pagina (antes se encimaban con el dock)
        let dock_h = (crate::util::setting_num("tam_iconos", 48) as f32 + 40.0) * dpi;
        let bottom = hf - dock_h - 56.0 * dpi;
        let left = wf * 0.10;
        let right = wf * 0.90;
        let cell_w = (right - left) / COLS as f32;
        let cell_h = (bottom - top) / ROWS as f32;
        let icon = (96.0 * dpi).min(cell_w * 0.58).min(cell_h * 0.62);
        let per = COLS * ROWS;
        let start = p.page * per;
        let mut items = Vec::new();
        let mut missing = false;
        if p.shown.is_empty() {
            let msg = if applist::current().is_none() { "Cargando apps…" } else { "No hay apps con ese nombre" };
            let tw = text::measure(Face::Regular, msg, 18.0 * dpi);
            text::draw_mid(pm, Face::Regular, msg, (wf - tw) / 2.0, top, cell_h, 18.0 * dpi, soft);
        }
        for (k, a) in p.shown.iter().skip(start).take(per).enumerate() {
            let (c, r) = (k % COLS, k / COLS);
            let cx = left + cell_w * (c as f32 + 0.5);
            let y = top + cell_h * r as f32 + (cell_h - icon - 30.0 * dpi) / 2.0;
            let ir = (cx - icon / 2.0, y, icon, icon);
            let idx = start + k;
            if p.hover == Some(idx) {
                render::fill_rounded(pm, (ir.0 - 10.0 * dpi, ir.1 - 8.0 * dpi, icon + 20.0 * dpi, icon + 40.0 * dpi), 14.0 * dpi, [255, 255, 255, 30]);
            }
            match p.icons.get(&a.path) {
                Some(px) => render::draw_icon(pm, &px, ir, 1.0),
                None => {
                    if !p.icons.has(&a.path) {
                        missing = true;
                    }
                    render::fill_rounded(pm, (ir.0 + icon * 0.1, ir.1 + icon * 0.1, icon * 0.8, icon * 0.8), icon * 0.22, [255, 255, 255, 40]);
                }
            }
            let lfs = 13.0 * dpi;
            let name = text::ellipsize(Face::Regular, &a.name, lfs, cell_w - 12.0 * dpi);
            let tw = text::measure(Face::Regular, &name, lfs);
            text::draw(pm, Face::Regular, &name, cx - tw / 2.0, y + icon + 20.0 * dpi, lfs, white);
            items.push(((ir.0 - 10.0 * dpi, ir.1 - 8.0 * dpi, icon + 20.0 * dpi, icon + 40.0 * dpi), idx));
        }
        // puntitos de pagina
        let pages = pages_of(p.shown.len());
        let mut dots = Vec::new();
        if pages > 1 {
            let gap = 18.0 * dpi;
            let x0 = wf / 2.0 - gap * (pages - 1) as f32 / 2.0;
            let y = hf - dock_h - 26.0 * dpi;
            for i in 0..pages.min(30) {
                let x = x0 + gap * i as f32;
                render::fill_circle(pm, x, y, 4.0 * dpi, if i == p.page { white } else { [255, 255, 255, 90] });
                dots.push(((x - 9.0 * dpi, y - 12.0 * dpi, 18.0 * dpi, 24.0 * dpi), i));
            }
        }
        p.items = items;
        p.dots = dots;
        surf.show_alpha(p.hwnd, mi.left, mi.top, p.alpha);
        missing
    })
    .unwrap_or(false);
    if missing {
        if let Some(h) = with(|p| p.hwnd) {
            unsafe { SetTimer(h, TIMER_ICONS, 1, None) };
        }
    }
}

fn load_some_icons() {
    with(|p| {
        let dpi = ui::dpi_of_monitor(&p.mon);
        p.icons.set_size((96.0 * dpi.min(2.0)) as i32);
        let per = COLS * ROWS;
        let todo: Vec<String> = p.shown.iter().skip(p.page * per).take(per).map(|a| a.path.clone()).filter(|x| !p.icons.has(x)).collect();
        for t in todo {
            p.icons.load(&t);
        }
        // la pagina siguiente tambien, para que al pasarla ya esten
        let next: Vec<String> = p.shown.iter().skip((p.page + 1) * per).take(per).map(|a| a.path.clone()).filter(|x| !p.icons.has(x)).collect();
        for t in next {
            p.icons.load(&t);
        }
    });
}

fn set_page(page: usize) {
    let changed = with(|p| {
        let pages = pages_of(p.shown.len());
        let np = page.min(pages - 1);
        let c = np != p.page;
        p.page = np;
        p.hover = None;
        c
    })
    .unwrap_or(false);
    if changed {
        draw();
    }
}

fn launch(idx: usize) {
    let target = with(|p| p.shown.get(idx).map(|a| a.path.clone())).flatten();
    close();
    if let Some(t) = target {
        ui::open(&t);
    }
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    match msg {
        WM_HOTKEY if wp as i32 == HK_LAUNCHPAD => {
            toggle();
            0
        }
        WM_ICONS_READY => {
            draw();
            0
        }
        WM_APPS_READY => {
            if is_open() {
                refilter();
                draw();
            }
            0
        }
        WM_TIMER => {
            match wp {
                TIMER_FADE => {
                    let done = with(|p| {
                        p.alpha = p.alpha.saturating_add(65);
                        p.alpha == 255
                    })
                    .unwrap_or(true);
                    // solo cambia la transparencia: no hace falta volver a dibujar todo
                    with(|p| {
                        if let Some(s) = p.surface.as_mut() {
                            s.show_alpha(p.hwnd, p.mon.left, p.mon.top, p.alpha);
                        }
                    });
                    if done {
                        KillTimer(hwnd, TIMER_FADE);
                    }
                }
                TIMER_ICONS => {
                    KillTimer(hwnd, TIMER_ICONS);
                    load_some_icons();
                }
                TIMER_FREE => {
                    KillTimer(hwnd, TIMER_FREE);
                    with(|p| p.icons.clear());
                }
                _ => {}
            }
            0
        }
        WM_CHAR => {
            let changed = with(|p| p.input.on_char(hwnd, wp as u32)).unwrap_or(false);
            if changed {
                with(|p| p.page = 0);
                refilter();
                draw();
            }
            0
        }
        WM_KEYDOWN => {
            match wp as u32 {
                0x1B => {
                    // Esc: primero borra la busqueda; si ya esta vacia, cierra
                    let had = with(|p| {
                        let h = !p.input.text.is_empty();
                        p.input.clear();
                        h
                    })
                    .unwrap_or(false);
                    if had {
                        refilter();
                        draw();
                    } else {
                        close();
                    }
                }
                0x0D => {
                    let first = with(|p| if p.shown.is_empty() { None } else { Some(p.hover.unwrap_or(p.page * COLS * ROWS)) }).flatten();
                    if let Some(i) = first {
                        launch(i);
                    }
                }
                0x25 | 0x21 => {
                    let pg = with(|p| p.page).unwrap_or(0);
                    set_page(pg.saturating_sub(1));
                }
                0x27 | 0x22 => {
                    let pg = with(|p| p.page).unwrap_or(0);
                    set_page(pg + 1);
                }
                _ => return DefWindowProcW(hwnd, msg, wp, lp),
            }
            0
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp >> 16) & 0xFFFF) as i16 as i32;
            let step = with(|p| {
                p.wheel += delta;
                if p.wheel.abs() >= 120 {
                    let s = if p.wheel > 0 { -1 } else { 1 };
                    p.wheel = 0;
                    Some((p.page as i32 + s).max(0) as usize)
                } else {
                    None
                }
            })
            .flatten();
            if let Some(pg) = step {
                set_page(pg);
            }
            0
        }
        WM_MOUSEMOVE => {
            let (x, y) = ui::lparam_xy(lp);
            let changed = with(|p| {
                let h = p.items.iter().find(|(r, _)| x >= r.0 && x <= r.0 + r.2 && y >= r.1 && y <= r.1 + r.3).map(|x| x.1);
                let c = h != p.hover;
                p.hover = h;
                c
            })
            .unwrap_or(false);
            if changed {
                draw();
            }
            0
        }
        WM_LBUTTONDOWN => {
            let (x, _) = ui::lparam_xy(lp);
            with(|p| p.press_x = Some(x));
            0
        }
        WM_LBUTTONUP => {
            let (x, y) = ui::lparam_xy(lp);
            // arrastrar a los lados: cambia de pagina (como deslizar en Mac)
            let dx = with(|p| p.press_x.take().map(|px| x - px)).flatten().unwrap_or(0.0);
            let dpi = with(|p| ui::dpi_of_monitor(&p.mon)).unwrap_or(1.0);
            if dx.abs() > 80.0 * dpi {
                let pg = with(|p| p.page).unwrap_or(0);
                set_page(if dx < 0.0 { pg + 1 } else { pg.saturating_sub(1) });
                return 0;
            }
            let inside = |r: &(f32, f32, f32, f32)| x >= r.0 && x <= r.0 + r.2 && y >= r.1 && y <= r.1 + r.3;
            let what = with(|p| {
                if let Some((_, i)) = p.items.iter().find(|(r, _)| inside(r)) {
                    return 1 + *i as i64;
                }
                if let Some((_, i)) = p.dots.iter().find(|(r, _)| inside(r)) {
                    return -(1 + *i as i64);
                }
                if inside(&p.search_rect) {
                    return 0;
                }
                i64::MIN
            })
            .unwrap_or(i64::MIN);
            if what == i64::MIN {
                close(); // clic en lo vacio: se cierra
            } else if what > 0 {
                launch((what - 1) as usize);
            } else if what < 0 {
                set_page((-what - 1) as usize);
            }
            0
        }
        WM_ACTIVATE => {
            if wp & 0xFFFF == 0 {
                close();
            }
            0
        }
        WM_DPICHANGED => 0, // otra escala de pantalla: el dibujo ya va al tamaño correcto
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
