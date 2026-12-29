// Widgets del escritorio, como en Mac: Reloj, Calendario, Bateria, Sistema, Notas, Concentracion y Musica.
// Quedan encima del fondo y debajo de tus ventanas (Windows + D no los esconde). Se arrastran para moverlos.
// Usa el mismo archivo que el clasico (widgets.ini), asi aparecen donde ya los tenias.
// Solo se redibujan cuando su informacion cambia, y en juegos se detienen.

use std::cell::RefCell;

use windows_sys::Win32::Foundation::{FILETIME, HWND};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::System::Threading::GetSystemTimes;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::render::{self, Surface};
use crate::text::{self, Face};
use crate::{menu, procs, sysctl, sysinfo, ui, util};

pub const KINDS: [&str; 7] = ["clock", "calendar", "battery", "system", "notes", "focus", "music"];
const DEFAULT_ON: [&str; 4] = ["clock", "battery", "calendar", "system"];
const SMALL: f32 = 158.0;
const GAP: f32 = 18.0;
const TIMER: usize = 1;

pub fn name_of(kind: &str) -> &'static str {
    match kind {
        "clock" => "Reloj",
        "calendar" => "Calendario",
        "battery" => "Batería",
        "system" => "Sistema (CPU y RAM)",
        "notes" => "Notas",
        "focus" => "Concentración (Pomodoro)",
        "music" => "Música",
        _ => "Widget",
    }
}

fn wide(kind: &str) -> bool {
    matches!(kind, "calendar" | "music")
}

struct Widget {
    kind: &'static str,
    hwnd: HWND,
    pos: (i32, i32), // esquina de la tarjeta (sin sombra)
    surface: Option<Surface>,
    last_key: String,
    hits: Vec<((f32, f32, f32, f32), u8)>, // botones dentro (musica, etc.)
}

struct Wm {
    list: Vec<Widget>,
    saved: Vec<(String, bool, Option<(i32, i32)>)>,
    paused: bool,
    drag: Option<(usize, (i32, i32), (i32, i32), bool)>, // widget, mouse al bajar, pos al bajar, se movio
    cpu_last: Option<(u64, u64)>,
    cpu: f32,
    timer_hwnd: HWND,
}

thread_local! {
    static WM: RefCell<Option<Wm>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut Wm) -> R) -> Option<R> {
    WM.with(|b| b.try_borrow_mut().ok().and_then(|mut b| b.as_mut().map(f)))
}

fn ini() -> std::path::PathBuf {
    util::data_dir().join("widgets.ini")
}

fn load_saved() -> Vec<(String, bool, Option<(i32, i32)>)> {
    let mut v = Vec::new();
    if let Ok(s) = std::fs::read_to_string(ini()) {
        for line in s.lines() {
            let Some((k, rest)) = line.split_once('=') else { continue };
            let p: Vec<&str> = rest.split(',').collect();
            let pos = if p.len() >= 3 { p[1].trim().parse().ok().zip(p[2].trim().parse().ok()) } else { None };
            v.push((k.trim().to_string(), p[0].trim() == "1", pos));
        }
    }
    if v.is_empty() {
        for k in DEFAULT_ON {
            v.push((k.to_string(), true, None));
        }
    }
    v
}

fn save(w: &Wm) {
    let mut lines = vec!["# Widgets del escritorio: encendido(1/0), x, y. Borra este archivo para volver a lo de fabrica.".to_string()];
    for k in KINDS {
        if let Some((_, on, pos)) = w.saved.iter().find(|s| s.0 == k) {
            lines.push(match pos {
                Some((x, y)) => format!("{}={},{},{}", k, *on as u8, x, y),
                None => format!("{}={}", k, *on as u8),
            });
        }
    }
    let _ = std::fs::create_dir_all(util::data_dir());
    let _ = std::fs::write(ini(), lines.join("\r\n") + "\r\n");
}

pub fn is_on(kind: &str) -> bool {
    with(|w| w.saved.iter().any(|s| s.0 == kind && s.1)).unwrap_or(false)
}

fn scale() -> f32 {
    ui::dpi_of_monitor(&ui::monitor_at(0, 0).rcMonitor)
}

fn default_pos(kind: &str) -> (i32, i32) {
    let wa = ui::monitor_at(0, 0).rcWork;
    let s = scale();
    let (x0, y0) = (wa.left + (24.0 * s) as i32, wa.top + (24.0 * s) as i32);
    let st = ((SMALL + GAP) * s) as i32;
    match kind {
        "battery" => (x0 + st, y0),
        "calendar" => (x0, y0 + st),
        "system" => (x0, y0 + st * 2),
        "notes" => (x0 + st, y0 + st * 2),
        "focus" => (x0, y0 + st * 3),
        "music" => (x0 + st, y0 + st * 3),
        _ => (x0, y0),
    }
}

pub fn start() {
    let timer_hwnd = ui::layered_window("MacDockRustWidgetTimer", timer_proc, false);
    WM.with(|b| *b.borrow_mut() = Some(Wm { list: Vec::new(), saved: load_saved(), paused: false, drag: None, cpu_last: None, cpu: 0.0, timer_hwnd }));
    for k in KINDS {
        if is_on(k) {
            open(k);
        }
    }
    unsafe { SetTimer(timer_hwnd, TIMER, 5000, None) };
}

fn card_size(kind: &str) -> (f32, f32) {
    let s = scale();
    let sm = SMALL * s;
    (if wide(kind) { sm * 2.0 + GAP * s } else { sm }, sm)
}

fn open(kind: &'static str) {
    if with(|w| w.list.iter().any(|x| x.kind == kind)).unwrap_or(true) {
        return;
    }
    let hwnd = unsafe {
        let h = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            util::wide("MacDockRustWidget").as_ptr(),
            util::wide("MacDockWidget").as_ptr(),
            WS_POPUP,
            0, 0, 1, 1,
            std::ptr::null_mut(), std::ptr::null_mut(),
            windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()), std::ptr::null(),
        );
        if h.is_null() {
            // la clase todavia no existe: se registra y se intenta otra vez
            let hinst = windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null());
            let cls = util::wide("MacDockRustWidget");
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(proc_),
                hInstance: hinst,
                hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
                lpszClassName: cls.as_ptr(),
                ..std::mem::zeroed()
            };
            RegisterClassExW(&wc);
            CreateWindowExW(WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, cls.as_ptr(), util::wide("MacDockWidget").as_ptr(), WS_POPUP, 0, 0, 1, 1, std::ptr::null_mut(), std::ptr::null_mut(), hinst, std::ptr::null())
        } else {
            h
        }
    };
    if hwnd.is_null() {
        return;
    }
    // la "dueña" es el escritorio: encima del fondo, debajo de las ventanas, y Windows + D no lo esconde
    unsafe {
        let desk = FindWindowW(util::wide("Progman").as_ptr(), std::ptr::null());
        if !desk.is_null() {
            SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, desk as isize);
        }
    }
    let saved_pos = with(|w| w.saved.iter().find(|s| s.0 == kind).and_then(|s| s.2)).flatten();
    let pos = clamp(saved_pos.unwrap_or_else(|| default_pos(kind)), kind);
    with(|w| w.list.push(Widget { kind, hwnd, pos, surface: None, last_key: String::new(), hits: Vec::new() }));
    redraw_one(hwnd, true);
    unsafe {
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        SetWindowPos(hwnd, HWND_BOTTOM, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
}

fn clamp(p: (i32, i32), kind: &str) -> (i32, i32) {
    let mon = ui::monitor_at(p.0 + 10, p.1 + 10).rcMonitor;
    let (cw, ch) = card_size(kind);
    (p.0.clamp(mon.left, mon.right - cw as i32), p.1.clamp(mon.top, mon.bottom - ch as i32))
}

pub fn set_enabled(kind: &str, on: bool) {
    let Some(k) = KINDS.iter().find(|k| **k == kind).copied() else { return };
    with(|w| {
        match w.saved.iter_mut().find(|s| s.0 == k) {
            Some(s) => s.1 = on,
            None => w.saved.push((k.to_string(), on, None)),
        }
        save(w);
    });
    if on {
        open(k);
    } else if let Some(h) = with(|w| {
        let i = w.list.iter().position(|x| x.kind == k)?;
        Some(w.list.remove(i).hwnd)
    })
    .flatten()
    {
        unsafe { DestroyWindow(h) };
    }
}

fn reset_positions() {
    with(|w| {
        for s in w.saved.iter_mut() {
            s.2 = None;
        }
        save(w);
        for x in w.list.iter_mut() {
            x.pos = default_pos(x.kind);
        }
    });
    redraw_all(true);
}

pub fn set_paused(p: bool) {
    let changed = with(|w| {
        let c = w.paused != p;
        w.paused = p;
        c
    })
    .unwrap_or(false);
    if changed && !p {
        redraw_all(false);
    }
}

pub fn refresh_theme() {
    redraw_all(true);
}

fn redraw_all(force: bool) {
    let hs: Vec<HWND> = with(|w| w.list.iter().map(|x| x.hwnd).collect()).unwrap_or_default();
    for h in hs {
        redraw_one(h, force);
    }
}

fn cpu_now(w: &mut Wm) -> f32 {
    unsafe {
        let (mut i, mut k, mut u): (FILETIME, FILETIME, FILETIME) = std::mem::zeroed();
        if GetSystemTimes(&mut i, &mut k, &mut u) != 0 {
            let f = |t: FILETIME| ((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64;
            let total = f(k) + f(u);
            let busy = total - f(i);
            if let Some((b0, t0)) = w.cpu_last {
                let dt = total.saturating_sub(t0);
                if dt > 0 {
                    w.cpu = (busy.saturating_sub(b0) as f32 / dt as f32 * 100.0).clamp(0.0, 100.0);
                }
            }
            w.cpu_last = Some((busy, total));
        }
        w.cpu
    }
}

fn now() -> windows_sys::Win32::Foundation::SYSTEMTIME {
    unsafe {
        let mut t = std::mem::zeroed();
        GetLocalTime(&mut t);
        t
    }
}

const DAYS: [&str; 7] = ["domingo", "lunes", "martes", "miércoles", "jueves", "viernes", "sábado"];
const MONTHS: [&str; 12] = ["enero", "febrero", "marzo", "abril", "mayo", "junio", "julio", "agosto", "septiembre", "octubre", "noviembre", "diciembre"];

fn notes_text() -> String {
    std::fs::read_to_string(util::data_dir().join("notas.txt")).unwrap_or_default()
}

fn redraw_one(hwnd: HWND, force: bool) {
    let light = util::light_theme();
    let t = now();
    with(|w| {
        if w.paused && !force {
            return;
        }
        let Some(i) = w.list.iter().position(|x| x.hwnd == hwnd) else { return };
        let kind = w.list[i].kind;
        // los datos del widget (si no cambian, no se redibuja)
        let bat = if kind == "battery" { sysinfo::battery() } else { None };
        let cpu = if kind == "system" { cpu_now(w) } else { 0.0 };
        let mem = if kind == "system" { procs::memory() } else { (0, 0) };
        let music = if kind == "music" { crate::media::current() } else { None };
        let focus = if kind == "focus" { crate::focus::status() } else { None };
        let notes = if kind == "notes" { notes_text() } else { String::new() };
        let key = match kind {
            "clock" => format!("{}:{}", t.wHour, t.wMinute),
            "calendar" => format!("{}-{}-{}", t.wYear, t.wMonth, t.wDay),
            "battery" => format!("{:?}", bat.as_ref().map(|b| (b.pct, b.plugged))),
            "system" => format!("{:.0}|{}", cpu, mem.0 / (64 * 1024 * 1024)),
            "music" => format!("{:?}", music.as_ref().map(|m| (m.title.clone(), m.artist.clone(), m.playing, m.cover.is_some()))),
            "focus" => format!("{:?}", focus),
            _ => notes.clone(),
        } + if light { "|c" } else { "|o" };
        let wd = &mut w.list[i];
        if !force && key == wd.last_key && wd.surface.is_some() {
            return;
        }
        wd.last_key = key;
        let s = scale();
        let m = 14.0 * s;
        let (cw, ch) = card_size(kind);
        let (ww, hh) = ((cw + m * 2.0).ceil() as u32, (ch + m * 2.0).ceil() as u32);
        let surf = wd.surface.get_or_insert_with(|| Surface::new(ww, hh));
        if surf.width() != ww || surf.height() != hh {
            *surf = Surface::new(ww, hh);
        }
        let th = render::theme(light);
        let pm = surf.canvas();
        pm.fill(tiny_skia::Color::TRANSPARENT);
        let card = (m, m, cw, ch);
        menu::shadow(pm, card, 22.0 * s, s);
        render::fill_rounded(pm, card, 22.0 * s, if light { [250, 250, 252, 225] } else { [30, 30, 34, 215] });
        render::stroke_rounded(pm, card, 22.0 * s, 1.0, th.edge);
        let red = [255, 59, 48, 255];
        let mut hits = Vec::new();
        let (x0, y0) = (m, m);
        match kind {
            "clock" => {
                let (cx, cy) = (x0 + cw / 2.0, y0 + ch / 2.0 - 6.0 * s);
                let r = cw * 0.36;
                render::fill_circle(pm, cx, cy, r, if light { [255, 255, 255, 255] } else { [18, 18, 20, 255] });
                for k in 0..12 {
                    let a = k as f32 / 12.0 * std::f32::consts::TAU;
                    let (sx, sy) = (a.sin(), -a.cos());
                    let l = if k % 3 == 0 { 0.16 } else { 0.08 };
                    line(pm, cx + sx * r * (0.92 - l), cy + sy * r * (0.92 - l), cx + sx * r * 0.92, cy + sy * r * 0.92, if k % 3 == 0 { 2.0 * s } else { 1.2 * s }, th.dim);
                }
                let mins = t.wMinute as f32;
                let hrs = (t.wHour % 12) as f32 + mins / 60.0;
                let ha = hrs / 12.0 * std::f32::consts::TAU;
                let ma = mins / 60.0 * std::f32::consts::TAU;
                line(pm, cx, cy, cx + ha.sin() * r * 0.5, cy - ha.cos() * r * 0.5, 3.6 * s, th.fg);
                line(pm, cx, cy, cx + ma.sin() * r * 0.78, cy - ma.cos() * r * 0.78, 2.4 * s, th.fg);
                render::fill_circle(pm, cx, cy, 3.5 * s, red);
                let short: String = DAYS[(t.wDayOfWeek as usize) % 7].chars().take(3).collect();
                let label = format!("{} {}", short, t.wDay);
                let lw = text::measure(Face::Semibold, &label, 12.0 * s);
                text::draw(pm, Face::Semibold, &label, x0 + (cw - lw) / 2.0, y0 + ch - 12.0 * s, 12.0 * s, th.dim);
            }
            "battery" => {
                let (cx, cy) = (x0 + cw / 2.0, y0 + ch / 2.0 - 8.0 * s);
                let r = cw * 0.3;
                ring(pm, cx, cy, r, 9.0 * s, 1.0, if light { [0, 0, 0, 20] } else { [255, 255, 255, 26] });
                match &bat {
                    Some(b) => {
                        let col = if b.pct <= 20 && !b.plugged { [255, 69, 58, 255] } else { [52, 199, 89, 255] };
                        ring(pm, cx, cy, r, 9.0 * s, b.pct as f32 / 100.0, col);
                        let p = format!("{}%", b.pct);
                        let pw = text::measure(Face::Semibold, &p, 22.0 * s);
                        text::draw(pm, Face::Semibold, &p, cx - pw / 2.0, cy + 8.0 * s, 22.0 * s, th.fg);
                        let l = if b.charging { "Cargando" } else if b.plugged { "Conectada" } else { "Batería" };
                        let lw = text::measure(Face::Regular, l, 12.0 * s);
                        text::draw(pm, Face::Regular, l, cx - lw / 2.0, y0 + ch - 14.0 * s, 12.0 * s, th.dim);
                    }
                    None => {
                        text::draw_centered(pm, Face::Icons, '\u{E83E}', cx, cy, 26.0 * s, th.fg);
                        let l = "Conectada a la luz";
                        let lw = text::measure(Face::Regular, l, 12.0 * s);
                        text::draw(pm, Face::Regular, l, cx - lw / 2.0, y0 + ch - 14.0 * s, 12.0 * s, th.dim);
                    }
                }
            }
            "system" => {
                let rows = [("Procesador", cpu / 100.0, [10, 132, 255, 255]), ("Memoria", if mem.1 > 0 { mem.0 as f32 / mem.1 as f32 } else { 0.0 }, [191, 90, 242, 255])];
                for (k, (label, v, col)) in rows.iter().enumerate() {
                    let y = y0 + 28.0 * s + k as f32 * 62.0 * s;
                    text::draw(pm, Face::Semibold, label, x0 + 16.0 * s, y, 12.5 * s, th.fg);
                    let p = format!("{:.0}%", v * 100.0);
                    let pw = text::measure(Face::Regular, &p, 12.5 * s);
                    text::draw(pm, Face::Regular, &p, x0 + cw - 16.0 * s - pw, y, 12.5 * s, th.dim);
                    let bar = (x0 + 16.0 * s, y + 12.0 * s, cw - 32.0 * s, 8.0 * s);
                    render::fill_rounded(pm, bar, 4.0 * s, if light { [0, 0, 0, 22] } else { [255, 255, 255, 26] });
                    render::fill_rounded(pm, (bar.0, bar.1, (bar.2 * v).max(bar.3), bar.3), 4.0 * s, *col);
                }
                let note = format!("{} de {}", procs::fmt_bytes(mem.0), procs::fmt_bytes(mem.1));
                let nw = text::measure(Face::Regular, &note, 11.0 * s);
                text::draw(pm, Face::Regular, &note, x0 + (cw - nw) / 2.0, y0 + ch - 14.0 * s, 11.0 * s, th.dim);
            }
            "calendar" => {
                let left_w = cw * 0.38;
                let day = DAYS[(t.wDayOfWeek as usize) % 7].to_uppercase();
                text::draw(pm, Face::Semibold, &day, x0 + 18.0 * s, y0 + 30.0 * s, 12.0 * s, red);
                text::draw(pm, Face::Semibold, &t.wDay.to_string(), x0 + 16.0 * s, y0 + 86.0 * s, 52.0 * s, th.fg);
                text::draw(pm, Face::Regular, MONTHS[((t.wMonth as usize).max(1) - 1) % 12], x0 + 18.0 * s, y0 + 110.0 * s, 13.0 * s, th.dim);
                // mes chiquito
                let gx = x0 + left_w;
                let gw = cw - left_w - 14.0 * s;
                let cell = gw / 7.0;
                let rh = (ch - 40.0 * s) / 7.0;
                for (k, hd) in ["D", "L", "M", "M", "J", "V", "S"].iter().enumerate() {
                    let tw = text::measure(Face::Semibold, hd, 9.5 * s);
                    text::draw(pm, Face::Semibold, hd, gx + cell * (k as f32 + 0.5) - tw / 2.0, y0 + 26.0 * s, 9.5 * s, th.dim);
                }
                let (yy, mm) = (t.wYear as i32, t.wMonth as u32);
                let first = weekday(yy, mm, 1);
                let n = days_in(yy, mm);
                for dday in 1..=n {
                    let idx = first + dday - 1;
                    let (c, r) = (idx % 7, idx / 7);
                    let cx = gx + cell * (c as f32 + 0.5);
                    let cy = y0 + 30.0 * s + rh * (r as f32 + 0.9);
                    let sd = dday.to_string();
                    let tw = text::measure(Face::Regular, &sd, 10.5 * s);
                    let today = dday == t.wDay as u32;
                    if today {
                        render::fill_circle(pm, cx, cy, rh * 0.48, red);
                    }
                    text::draw_mid(pm, Face::Regular, &sd, cx - tw / 2.0, cy - rh / 2.0, rh, 10.5 * s, if today { [255, 255, 255, 255] } else { th.fg });
                }
            }
            "music" => {
                let art = (x0 + 16.0 * s, y0 + 16.0 * s, 64.0 * s, 64.0 * s);
                render::music_art(pm, art, music.as_ref().and_then(|m| m.cover.as_ref()), 12.0 * s, 24.0 * s);
                let tx = art.0 + art.2 + 14.0 * s;
                let tmax = x0 + cw - tx - 14.0 * s;
                let (t1, t2) = match &music {
                    Some(mu) => (mu.title.clone(), if mu.artist.is_empty() { mu.app.clone() } else { mu.artist.clone() }),
                    None => ("Nada sonando".into(), "Spotify, YouTube…".into()),
                };
                text::draw(pm, Face::Semibold, &text::ellipsize(Face::Semibold, &t1, 15.0 * s, tmax), tx, y0 + 44.0 * s, 15.0 * s, th.fg);
                text::draw(pm, Face::Regular, &text::ellipsize(Face::Regular, &t2, 12.5 * s, tmax), tx, y0 + 64.0 * s, 12.5 * s, th.dim);
                let playing = music.as_ref().map(|m| m.playing).unwrap_or(false);
                let bw = 46.0 * s;
                let bx0 = x0 + (cw - bw * 3.0) / 2.0;
                for (k, g) in ['\u{E892}', if playing { '\u{E769}' } else { '\u{E768}' }, '\u{E893}'].iter().enumerate() {
                    let r = (bx0 + bw * k as f32, y0 + ch - 54.0 * s, bw, 40.0 * s);
                    text::draw_centered(pm, Face::Icons, *g, r.0 + bw / 2.0, r.1 + r.3 / 2.0, if k == 1 { 22.0 } else { 17.0 } * s, th.fg);
                    hits.push((r, k as u8 + 1));
                }
            }
            "focus" => {
                let (cx, cy) = (x0 + cw / 2.0, y0 + ch / 2.0 - 8.0 * s);
                let r = cw * 0.3;
                ring(pm, cx, cy, r, 9.0 * s, 1.0, [255, 69, 58, 60]);
                let label = focus.clone().unwrap_or_else(|| "25:00".into());
                let lw = text::measure(Face::Semibold, &label, 22.0 * s);
                text::draw(pm, Face::Semibold, &label, cx - lw / 2.0, cy + 8.0 * s, 22.0 * s, th.fg);
                let l = if focus.is_some() { "Concentrado" } else { "Toca para empezar" };
                let w2 = text::measure(Face::Regular, l, 12.0 * s);
                text::draw(pm, Face::Regular, l, cx - w2 / 2.0, y0 + ch - 14.0 * s, 12.0 * s, th.dim);
            }
            _ => {
                // notas
                render::fill_rounded(pm, (x0, y0, cw, 34.0 * s), 22.0 * s, [255, 204, 0, 255]);
                render::fill_rect(pm, (x0, y0 + 18.0 * s, cw, 16.0 * s), [255, 204, 0, 255]);
                text::draw_mid(pm, Face::Semibold, "Notas", x0 + 16.0 * s, y0, 34.0 * s, 13.0 * s, [60, 45, 0, 255]);
                let body = if notes.trim().is_empty() { "Toca para escribir…".to_string() } else { notes.clone() };
                let mut ly = y0 + 54.0 * s;
                for l in body.lines().take(6) {
                    if ly > y0 + ch - 10.0 * s {
                        break;
                    }
                    let t2 = text::ellipsize(Face::Regular, l, 12.5 * s, cw - 30.0 * s);
                    text::draw(pm, Face::Regular, &t2, x0 + 16.0 * s, ly, 12.5 * s, if notes.trim().is_empty() { th.dim } else { th.fg });
                    ly += 18.0 * s;
                }
            }
        }
        wd.hits = hits;
        surf.show(wd.hwnd, wd.pos.0 - m as i32, wd.pos.1 - m as i32);
    });
}

fn line(pm: &mut tiny_skia::Pixmap, x1: f32, y1: f32, x2: f32, y2: f32, w: f32, c: [u8; 4]) {
    let mut pb = tiny_skia::PathBuilder::new();
    pb.move_to(x1, y1);
    pb.line_to(x2, y2);
    if let Some(p) = pb.finish() {
        let mut paint = tiny_skia::Paint::default();
        paint.anti_alias = true;
        paint.set_color(tiny_skia::Color::from_rgba8(c[0], c[1], c[2], c[3]));
        let st = tiny_skia::Stroke { width: w, line_cap: tiny_skia::LineCap::Round, ..Default::default() };
        pm.stroke_path(&p, &paint, &st, tiny_skia::Transform::identity(), None);
    }
}

fn ring(pm: &mut tiny_skia::Pixmap, cx: f32, cy: f32, r: f32, width: f32, frac: f32, c: [u8; 4]) {
    if frac <= 0.0 {
        return;
    }
    let mut pb = tiny_skia::PathBuilder::new();
    let steps = (120.0 * frac).ceil().max(2.0) as usize;
    for i in 0..=steps {
        let a = -std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * frac.min(1.0) * i as f32 / steps as f32;
        let (x, y) = (cx + r * a.cos(), cy + r * a.sin());
        if i == 0 { pb.move_to(x, y) } else { pb.line_to(x, y) }
    }
    if let Some(p) = pb.finish() {
        let mut paint = tiny_skia::Paint::default();
        paint.anti_alias = true;
        paint.set_color(tiny_skia::Color::from_rgba8(c[0], c[1], c[2], c[3]));
        let st = tiny_skia::Stroke { width, line_cap: tiny_skia::LineCap::Round, ..Default::default() };
        pm.stroke_path(&p, &paint, &st, tiny_skia::Transform::identity(), None);
    }
}

fn days_in(year: i32, month: u32) -> u32 {
    match month {
        2 => if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 { 29 } else { 28 },
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

fn weekday(y: i32, m: u32, d: u32) -> u32 {
    let t = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y = if m < 3 { y - 1 } else { y };
    ((y + y / 4 - y / 100 + y / 400 + t[(m - 1) as usize] + d as i32) % 7) as u32
}

/// menu de los widgets (desde el dock o con clic derecho en uno)
pub fn menu_at(owner: HWND, x: i32, y: i32, on_widget: Option<&'static str>) {
    use ui::MenuItem::*;
    let mut items: Vec<ui::MenuItem> = Vec::new();
    let states: Vec<(usize, &str, bool)> = KINDS.iter().enumerate().map(|(i, k)| (i + 1, name_of(k), is_on(k))).collect();
    if let Some(k) = on_widget {
        match k {
            "clock" => items.push(Item(50, "Abrir Reloj…")),
            "focus" => items.push(Item(51, "Abrir Concentración…")),
            "notes" => items.push(Item(52, "Editar nota")),
            "music" => {
                items.push(Item(53, "Anterior"));
                items.push(Item(54, "Reproducir / pausar"));
                items.push(Item(55, "Siguiente"));
            }
            _ => {}
        }
        items.push(Item(40, "Quitar este widget"));
        items.push(Sep);
    }
    items.push(Disabled("Widgets en el escritorio"));
    for (id, name, on) in &states {
        items.push(Checked(*id, name, *on));
    }
    items.push(Sep);
    items.push(Item(41, "Acomodar como al principio"));
    let id = ui::popup(owner, &items, x, y, true);
    match id {
        1..=7 => {
            let k = KINDS[id - 1];
            set_enabled(k, !is_on(k));
        }
        40 => {
            if let Some(k) = on_widget {
                set_enabled(k, false);
            }
        }
        41 => reset_positions(),
        50 => crate::clockapp::open(),
        51 => crate::focus::open(),
        52 => edit_notes(),
        53 => sysctl::media_key(sysctl::PREV),
        54 => sysctl::media_key(sysctl::PLAY_PAUSE),
        55 => sysctl::media_key(sysctl::NEXT),
        _ => {}
    }
}

fn edit_notes() {
    let p = util::data_dir().join("notas.txt");
    if !p.exists() {
        let _ = std::fs::create_dir_all(util::data_dir());
        let _ = std::fs::write(&p, "");
    }
    ui::run("notepad.exe", &format!("\"{}\"", p.to_string_lossy()));
}

fn click(i: usize, x: f32, y: f32) {
    let Some((kind, hits, hwnd)) = with(|w| w.list.get(i).map(|x| (x.kind, x.hits.clone(), x.hwnd))).flatten() else { return };
    let s = scale();
    let m = 14.0 * s;
    let (cx, cy) = (x, y); // ya en coordenadas de la ventana
    let _ = m;
    match kind {
        "clock" => crate::clockapp::open(),
        "focus" => crate::focus::open(),
        "notes" => edit_notes(),
        "calendar" => {
            let mon = ui::monitor_of(hwnd).rcMonitor;
            let d = ui::dpi_of_monitor(&mon);
            crate::notifcenter::toggle(mon.right - (8.0 * d) as i32, mon.top + crate::menubar::height_px(d));
        }
        "battery" => ui::open("ms-settings:batterysaver"),
        "system" => crate::activity::open(),
        "music" => {
            if let Some((_, b)) = hits.iter().find(|(r, _)| cx >= r.0 && cx <= r.0 + r.2 && cy >= r.1 && cy <= r.1 + r.3) {
                sysctl::media_key([sysctl::PREV, sysctl::PLAY_PAUSE, sysctl::NEXT][(*b - 1) as usize]);
                // el titulo cambia un momento despues
                if let Some(th) = with(|w| w.timer_hwnd) {
                    unsafe { SetTimer(th, 2, 800, None) };
                }
            }
        }
        _ => {}
    }
}

unsafe extern "system" fn timer_proc(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    if msg == WM_TIMER {
        if wp == 2 {
            KillTimer(hwnd, 2);
        }
        // la Concentracion corriendo necesita cada segundo; si no, cada 5
        let fast = is_on("focus") && crate::focus::status().is_some();
        SetTimer(hwnd, TIMER, if fast { 1000 } else { 5000 }, None);
        if !with(|w| w.paused).unwrap_or(true) {
            redraw_all(false);
        }
        return 0;
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    match msg {
        WM_WINDOWPOSCHANGING => {
            // siempre al fondo: nunca encima de tus ventanas
            let p = lp as *mut WINDOWPOS;
            if !p.is_null() && (*p).flags & SWP_NOZORDER == 0 {
                (*p).hwndInsertAfter = HWND_BOTTOM;
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_MOUSEACTIVATE => MA_NOACTIVATE as isize,
        WM_LBUTTONDOWN => {
            let i = with(|w| w.list.iter().position(|x| x.hwnd == hwnd)).flatten();
            if let Some(i) = i {
                let start = ui::cursor();
                let pos = with(|w| w.list.get(i).map(|x| x.pos)).flatten().unwrap_or((0, 0));
                with(|w| w.drag = Some((i, start, pos, false)));
                SetCapture(hwnd);
            }
            0
        }
        WM_MOUSEMOVE => {
            let info = with(|w| w.drag).flatten();
            if let Some((i, start, pos, moved)) = info {
                let (cx, cy) = ui::cursor();
                let (dx, dy) = (cx - start.0, cy - start.1);
                if moved || dx.abs() > 4 || dy.abs() > 4 {
                    let kind = with(|w| w.list.get(i).map(|x| x.kind)).flatten().unwrap_or("clock");
                    let np = clamp((pos.0 + dx, pos.1 + dy), kind);
                    with(|w| {
                        w.drag = Some((i, start, pos, true));
                        if let Some(x) = w.list.get_mut(i) {
                            x.pos = np;
                        }
                    });
                    let m = (14.0 * scale()) as i32;
                    SetWindowPos(hwnd, std::ptr::null_mut(), np.0 - m, np.1 - m, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
                }
            }
            0
        }
        WM_LBUTTONUP => {
            let info = with(|w| w.drag.take()).flatten();
            ReleaseCapture();
            if let Some((i, _, _, moved)) = info {
                if moved {
                    // se acomoda a una cuadricula invisible para que queden alineados
                    let snapped = with(|w| {
                        let x = w.list.get_mut(i)?;
                        if !crate::util::setting("widgets_alinear", true) {
                            return Some(x.pos);
                        }
                        let g = (12.0 * scale()).max(4.0) as i32;
                        let mon = ui::monitor_at(x.pos.0, x.pos.1).rcWork;
                        let snap = |v: i32, o: i32| o + ((v - o) as f32 / g as f32).round() as i32 * g;
                        x.pos = (snap(x.pos.0, mon.left), snap(x.pos.1, mon.top));
                        Some(x.pos)
                    })
                    .flatten();
                    if let Some(p) = snapped {
                        let m = (14.0 * scale()) as i32;
                        SetWindowPos(hwnd, std::ptr::null_mut(), p.0 - m, p.1 - m, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
                    }
                    with(|w| {
                        let Some((kind, pos)) = w.list.get(i).map(|x| (x.kind, x.pos)) else { return };
                        match w.saved.iter_mut().find(|s| s.0 == kind) {
                            Some(s) => s.2 = Some(pos),
                            None => w.saved.push((kind.to_string(), true, Some(pos))),
                        }
                        save(w);
                    });
                } else {
                    let (x, y) = ui::lparam_xy(lp);
                    click(i, x, y);
                }
            }
            0
        }
        WM_RBUTTONUP => {
            let kind = with(|w| w.list.iter().find(|x| x.hwnd == hwnd).map(|x| x.kind)).flatten();
            let (x, y) = ui::cursor();
            menu_at(hwnd, x, y, kind);
            0
        }
        WM_DPICHANGED => 0, // otra escala de pantalla: el dibujo ya va al tamaño correcto
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
