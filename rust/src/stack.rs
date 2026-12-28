// Pila de Descargas en el dock, como en Mac: clic y salen tus descargas mas recientes en cuadricula.
// Clic en una la abre; abajo, "Abrir en el Explorador". Se cierra al dar clic en otra parte.

use std::cell::RefCell;
use std::path::PathBuf;
use std::time::SystemTime;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::applist::IconCache;
use crate::render::{self, Surface};
use crate::text::{self, Face};
use crate::{menu, ui, util};

const COLS: usize = 4;
const MAX: usize = 12;
const TIMER_ICONS: usize = 1;

struct St {
    hwnd: HWND,
    open: bool,
    files: Vec<(String, PathBuf)>,
    icons: IconCache,
    hits: Vec<((f32, f32, f32, f32), i32)>, // -1 = abrir carpeta
    hover: i32,
    anchor: (i32, i32),
    surface: Option<Surface>,
}

thread_local! {
    static ST: RefCell<Option<St>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut St) -> R) -> Option<R> {
    ST.with(|b| b.try_borrow_mut().ok().and_then(|mut b| b.as_mut().map(f)))
}

fn newest() -> Vec<(String, PathBuf)> {
    let dir = util::downloads_dir();
    let mut v: Vec<(SystemTime, String, PathBuf)> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let low = name.to_lowercase();
            // archivos a medio descargar o del sistema: no
            if low == "desktop.ini" || low.ends_with(".crdownload") || low.ends_with(".part") || low.ends_with(".tmp") || name.starts_with('~') {
                continue;
            }
            let t = e.metadata().and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
            v.push((t, name, e.path()));
        }
    }
    v.sort_by(|a, b| b.0.cmp(&a.0));
    v.into_iter().take(MAX).map(|(_, n, p)| (n, p)).collect()
}

/// abre (o cierra) la pila; (cx, bottom) = centro del icono del dock y parte de arriba del dock en pantalla
pub fn toggle(cx: i32, bottom: i32) {
    if with(|s| s.open).unwrap_or(false) {
        close();
        return;
    }
    let hwnd = match with(|s| s.hwnd) {
        Some(h) => h,
        None => {
            let h = ui::layered_window("MacDockRustStack", proc_, true);
            ST.with(|b| *b.borrow_mut() = Some(St { hwnd: h, open: false, files: Vec::new(), icons: IconCache::new(64), hits: Vec::new(), hover: -2, anchor: (0, 0), surface: None }));
            h
        }
    };
    let files = newest();
    with(|s| {
        s.open = true;
        s.files = files;
        s.anchor = (cx, bottom);
        s.hover = -2;
    });
    draw();
    unsafe {
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        SetFocus(hwnd);
    }
}

fn close() {
    if let Some(h) = with(|s| {
        s.open = false;
        s.surface = None;
        s.icons.clear();
        s.hwnd
    }) {
        unsafe { ShowWindow(h, SW_HIDE) };
    }
}

fn draw() {
    let missing = with(|s| {
        if !s.open {
            return false;
        }
        let mon = ui::monitor_at(s.anchor.0, s.anchor.1 - 5).rcMonitor;
        let d = ui::dpi_of_monitor(&mon);
        let light = util::light_theme();
        let th = render::theme(light);
        let m = 14.0 * d;
        let cell_w = 104.0 * d;
        let cell_h = 104.0 * d;
        let rows = s.files.len().div_ceil(COLS).max(1);
        let pw = cell_w * COLS as f32 + 24.0 * d;
        let ph = 44.0 * d + cell_h * rows as f32 + 50.0 * d;
        let (w, h) = ((pw + m * 2.0).ceil() as u32, (ph + m * 2.0 + 10.0 * d).ceil() as u32);
        let surf = s.surface.get_or_insert_with(|| Surface::new(w, h));
        if surf.width() != w || surf.height() != h {
            *surf = Surface::new(w, h);
        }
        let pm = surf.canvas();
        pm.fill(tiny_skia::Color::TRANSPARENT);
        let panel = (m, m, pw, ph);
        menu::shadow(pm, panel, 14.0 * d, d);
        render::fill_rounded(pm, panel, 14.0 * d, if light { [246, 246, 248, 248] } else { [38, 38, 42, 248] });
        render::stroke_rounded(pm, panel, 14.0 * d, 1.0, th.edge);
        // piquito hacia el icono
        let tip_x = pw / 2.0 + m;
        let mut pb = tiny_skia::PathBuilder::new();
        pb.move_to(tip_x - 9.0 * d, m + ph - 0.5);
        pb.line_to(tip_x, m + ph + 9.0 * d);
        pb.line_to(tip_x + 9.0 * d, m + ph - 0.5);
        pb.close();
        if let Some(p) = pb.finish() {
            let mut paint = tiny_skia::Paint::default();
            paint.anti_alias = true;
            let c = if light { [246, 246, 248, 248] } else { [38, 38, 42, 248] };
            paint.set_color(tiny_skia::Color::from_rgba8(c[0], c[1], c[2], c[3]));
            pm.fill_path(&p, &paint, tiny_skia::FillRule::Winding, tiny_skia::Transform::identity(), None);
        }
        text::draw_mid(pm, Face::Semibold, "Descargas", m + 16.0 * d, m, 40.0 * d, 15.0 * d, th.fg);
        let mut hits = Vec::new();
        let mut missing = false;
        if s.files.is_empty() {
            text::draw_mid(pm, Face::Regular, "No hay descargas", m + 16.0 * d, m + 44.0 * d, cell_h, 13.0 * d, th.dim);
        }
        for (i, (name, path)) in s.files.iter().enumerate() {
            let (c, r) = (i % COLS, i / COLS);
            let x = m + 12.0 * d + c as f32 * cell_w;
            let y = m + 44.0 * d + r as f32 * cell_h;
            let rr = (x + 4.0 * d, y, cell_w - 8.0 * d, cell_h - 6.0 * d);
            if s.hover == i as i32 {
                render::fill_rounded(pm, rr, 10.0 * d, if light { [0, 0, 0, 18] } else { [255, 255, 255, 22] });
            }
            let isz = 54.0 * d;
            let key = path.to_string_lossy().into_owned();
            match s.icons.get(&key) {
                Some(px) => render::draw_icon(pm, px, (x + (cell_w - isz) / 2.0, y + 8.0 * d, isz, isz), 1.0),
                None => {
                    if !s.icons.has(&key) {
                        missing = true;
                    }
                }
            }
            let label = text::ellipsize(Face::Regular, name, 11.5 * d, cell_w - 14.0 * d);
            let lw = text::measure(Face::Regular, &label, 11.5 * d);
            text::draw(pm, Face::Regular, &label, x + (cell_w - lw) / 2.0, y + isz + 26.0 * d, 11.5 * d, th.fg);
            hits.push((rr, i as i32));
        }
        let label = "Abrir en Finder";
        let bw = text::measure(Face::Regular, label, 12.5 * d) + 24.0 * d;
        let br = (m + (pw - bw) / 2.0, m + ph - 40.0 * d, bw, 28.0 * d);
        render::fill_rounded(pm, br, 14.0 * d, if s.hover == -1 { th.select } else if light { [0, 0, 0, 16] } else { [255, 255, 255, 24] });
        text::draw_mid(pm, Face::Regular, label, br.0 + 12.0 * d, br.1, br.3, 12.5 * d, if s.hover == -1 { [255, 255, 255, 255] } else { th.fg });
        hits.push((br, -1));
        s.hits = hits;
        let left = (s.anchor.0 - (w as i32) / 2).clamp(mon.left, mon.right - w as i32);
        let top = s.anchor.1 - h as i32 + m as i32 - (6.0 * d) as i32;
        surf.show(s.hwnd, left, top);
        missing
    })
    .unwrap_or(false);
    if missing {
        if let Some(h) = with(|s| s.hwnd) {
            unsafe { SetTimer(h, TIMER_ICONS, 1, None) };
        }
    }
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    match msg {
        WM_TIMER if wp == TIMER_ICONS => {
            KillTimer(hwnd, TIMER_ICONS);
            with(|s| {
                let todo: Vec<String> = s.files.iter().map(|f| f.1.to_string_lossy().into_owned()).filter(|k| !s.icons.has(k)).take(4).collect();
                for t in todo {
                    s.icons.load(&t);
                }
            });
            draw();
            0
        }
        WM_MOUSEMOVE => {
            let (x, y) = ui::lparam_xy(lp);
            let ch = with(|s| {
                let h = s.hits.iter().find(|(r, _)| x >= r.0 && x <= r.0 + r.2 && y >= r.1 && y <= r.1 + r.3).map(|h| h.1).unwrap_or(-2);
                let c = h != s.hover;
                s.hover = h;
                c
            })
            .unwrap_or(false);
            if ch {
                draw();
            }
            0
        }
        WM_LBUTTONUP => {
            let (x, y) = ui::lparam_xy(lp);
            let what = with(|s| s.hits.iter().find(|(r, _)| x >= r.0 && x <= r.0 + r.2 && y >= r.1 && y <= r.1 + r.3).map(|h| (h.1, s.files.get(h.1.max(0) as usize).map(|f| f.1.clone())))).flatten();
            match what {
                Some((-1, _)) => {
                    close();
                    crate::finder::open(Some(std::path::PathBuf::from(util::downloads_dir())));
                }
                Some((_, Some(p))) => {
                    close();
                    ui::open(&p.to_string_lossy());
                }
                _ => {}
            }
            0
        }
        WM_KEYDOWN if wp == 0x1B => {
            close();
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
