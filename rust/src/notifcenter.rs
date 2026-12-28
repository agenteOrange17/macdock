// Centro de Notificaciones (clic en la fecha de la barra de arriba): la fecha en grande, el calendario
// del mes (con flechas para ver otros meses), la musica, la bateria y un boton para las notificaciones de Windows.

use std::cell::RefCell;
use std::time::Instant;

use windows_sys::Win32::Foundation::{HWND, SYSTEMTIME};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::render::{self, Surface};
use crate::text::{self, Face};
use crate::{menu, sysctl, sysinfo, ui, util};

const DAYS: [&str; 7] = ["domingo", "lunes", "martes", "miércoles", "jueves", "viernes", "sábado"];
const MONTHS: [&str; 12] = ["enero", "febrero", "marzo", "abril", "mayo", "junio", "julio", "agosto", "septiembre", "octubre", "noviembre", "diciembre"];

#[derive(Clone, Copy, PartialEq)]
enum Hit {
    PrevMonth,
    NextMonth,
    Today,
    Prev,
    Play,
    Next,
    WinNotif,
}

struct Nc {
    hwnd: HWND,
    open: bool,
    closed_at: Option<Instant>,
    month: (i32, u32), // año, mes 1..12 que se esta viendo
    hits: Vec<((f32, f32, f32, f32), Hit)>,
    surface: Option<Surface>,
    music: Option<sysctl::NowPlaying>,
    anchor: (i32, i32),
}

thread_local! {
    static NC: RefCell<Option<Nc>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut Nc) -> R) -> Option<R> {
    NC.with(|b| b.try_borrow_mut().ok().and_then(|mut b| b.as_mut().map(f)))
}

fn now() -> SYSTEMTIME {
    unsafe {
        let mut t: SYSTEMTIME = std::mem::zeroed();
        GetLocalTime(&mut t);
        t
    }
}

fn days_in(year: i32, month: u32) -> u32 {
    match month {
        2 => {
            if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 { 29 } else { 28 }
        }
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// dia de la semana (0 = domingo) de un dia cualquiera
fn weekday(y: i32, m: u32, d: u32) -> u32 {
    let t = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y = if m < 3 { y - 1 } else { y };
    ((y + y / 4 - y / 100 + y / 400 + t[(m - 1) as usize] + d as i32) % 7) as u32
}

fn ensure() -> HWND {
    if let Some(h) = with(|c| c.hwnd) {
        return h;
    }
    let hwnd = ui::layered_window("MacDockRustNC", proc_, true);
    NC.with(|b| *b.borrow_mut() = Some(Nc { hwnd, open: false, closed_at: None, month: (2026, 1), hits: Vec::new(), surface: None, music: None, anchor: (0, 0) }));
    hwnd
}

/// (right, top) = esquina de arriba a la derecha donde debe quedar
pub fn toggle(right: i32, top: i32) {
    let hwnd = ensure();
    let (open, recently) = with(|c| (c.open, c.closed_at.map(|t| t.elapsed().as_millis() < 300).unwrap_or(false))).unwrap_or((false, false));
    if open {
        close();
        return;
    }
    if recently {
        return;
    }
    let t = now();
    with(|c| {
        c.open = true;
        c.anchor = (right, top);
        c.month = (t.wYear as i32, t.wMonth as u32);
        c.music = sysctl::now_playing();
    });
    draw();
    unsafe {
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        SetFocus(hwnd);
    }
}

fn close() {
    if let Some(h) = with(|c| {
        c.open = false;
        c.closed_at = Some(Instant::now());
        c.surface = None;
        c.hwnd
    }) {
        unsafe { ShowWindow(h, SW_HIDE) };
    }
}

fn draw() {
    with(|c| {
        if !c.open {
            return;
        }
        let d = ui::dpi_of_monitor(&ui::monitor_at(c.anchor.0 - 2, c.anchor.1).rcMonitor);
        let light = util::light_theme();
        let th = render::theme(light);
        let t = now();
        let bat = sysinfo::battery();
        let m = 14.0 * d;
        let pw = 350.0 * d;
        let pad = 14.0 * d;
        let gap = 10.0 * d;
        let cw = pw - pad * 2.0;
        let cell = cw / 7.0;
        let cal_h = 44.0 * d + 22.0 * d + cell * 0.82 * 6.0 + 8.0 * d;
        let music_h = 64.0 * d;
        let bat_h = if bat.is_some() { 52.0 * d + gap } else { 0.0 };
        let ph = pad + 70.0 * d + cal_h + gap + music_h + gap + bat_h + 34.0 * d + pad;
        let (w, h) = ((pw + m * 2.0).ceil() as u32, (ph + m * 2.0).ceil() as u32);
        let surf = c.surface.get_or_insert_with(|| Surface::new(w, h));
        if surf.width() != w || surf.height() != h {
            *surf = Surface::new(w, h);
        }
        let pm = surf.canvas();
        pm.fill(tiny_skia::Color::TRANSPARENT);
        let panel = (m, m, pw, ph);
        menu::shadow(pm, panel, 18.0 * d, d);
        render::fill_rounded(pm, panel, 18.0 * d, if light { [238, 238, 242, 248] } else { [36, 36, 40, 248] });
        render::stroke_rounded(pm, panel, 18.0 * d, 1.0, th.edge);
        let cb = if light { [255, 255, 255, 190] } else { [255, 255, 255, 22] };
        let red = [255, 59, 48, 255];
        let mut hits = Vec::new();
        let x0 = m + pad;
        let mut y = m + pad;

        // fecha grande
        let day = DAYS[(t.wDayOfWeek as usize) % 7];
        let mut cap = day.to_string();
        if let Some(f) = cap.get_mut(0..1) {
            f.make_ascii_uppercase();
        }
        text::draw(pm, Face::Regular, &cap, x0 + 4.0 * d, y + 18.0 * d, 15.0 * d, red);
        let big = format!("{} de {}", t.wDay, MONTHS[((t.wMonth as usize).max(1) - 1) % 12]);
        text::draw(pm, Face::Semibold, &big, x0 + 4.0 * d, y + 52.0 * d, 28.0 * d, th.fg);
        y += 70.0 * d;

        // calendario
        let card = (x0, y, cw, cal_h);
        render::fill_rounded(pm, card, 14.0 * d, cb);
        let (vy, vm) = c.month;
        let title = format!("{} {}", MONTHS[(vm as usize - 1) % 12], vy);
        let mut tcap = title.clone();
        if let Some(f) = tcap.get_mut(0..1) {
            f.make_ascii_uppercase();
        }
        text::draw_mid(pm, Face::Semibold, &tcap, x0 + 14.0 * d, y + 4.0 * d, 36.0 * d, 15.0 * d, th.fg);
        let aw = 30.0 * d;
        let ax = x0 + cw - aw * 3.0 - 6.0 * d;
        text::draw_centered(pm, Face::Icons, '\u{E76B}', ax + aw / 2.0, y + 22.0 * d, 11.0 * d, th.fg);
        hits.push(((ax, y, aw, 40.0 * d), Hit::PrevMonth));
        render::fill_circle(pm, ax + aw * 1.5, y + 22.0 * d, 3.5 * d, th.dim);
        hits.push(((ax + aw, y, aw, 40.0 * d), Hit::Today));
        text::draw_centered(pm, Face::Icons, '\u{E76C}', ax + aw * 2.5, y + 22.0 * d, 11.0 * d, th.fg);
        hits.push(((ax + aw * 2.0, y, aw, 40.0 * d), Hit::NextMonth));
        let gy = y + 44.0 * d;
        let heads = ["D", "L", "M", "M", "J", "V", "S"];
        for (i, hd) in heads.iter().enumerate() {
            let tw = text::measure(Face::Semibold, hd, 11.0 * d);
            text::draw(pm, Face::Semibold, hd, x0 + cell * (i as f32 + 0.5) - tw / 2.0, gy + 12.0 * d, 11.0 * d, th.dim);
        }
        let first = weekday(vy, vm, 1);
        let n = days_in(vy, vm);
        let rh = cell * 0.82;
        for day in 1..=n {
            let idx = first + day - 1;
            let (col, rowi) = (idx % 7, idx / 7);
            let cx = x0 + cell * (col as f32 + 0.5);
            let cy = gy + 22.0 * d + rh * (rowi as f32 + 0.5);
            let today = vy == t.wYear as i32 && vm == t.wMonth as u32 && day == t.wDay as u32;
            let s = day.to_string();
            let tw = text::measure(Face::Regular, &s, 13.0 * d);
            if today {
                render::fill_circle(pm, cx, cy, rh * 0.42, red);
            }
            let col_t = if today { [255, 255, 255, 255] } else if col == 0 || col == 6 { th.dim } else { th.fg };
            text::draw_mid(pm, if today { Face::Semibold } else { Face::Regular }, &s, cx - tw / 2.0, cy - rh / 2.0, rh, 13.0 * d, col_t);
        }
        y += cal_h + gap;

        // musica
        let card = (x0, y, cw, music_h);
        render::fill_rounded(pm, card, 14.0 * d, cb);
        let art = (x0 + 10.0 * d, y + 10.0 * d, music_h - 20.0 * d, music_h - 20.0 * d);
        render::fill_rounded(pm, art, 8.0 * d, [255, 55, 95, 255]);
        text::draw_centered(pm, Face::Icons, '\u{E8D6}', art.0 + art.2 / 2.0, art.1 + art.3 / 2.0, 18.0 * d, [255, 255, 255, 255]);
        let tx = art.0 + art.2 + 10.0 * d;
        let btn = 30.0 * d;
        let tmax = x0 + cw - tx - btn * 3.0 - 10.0 * d;
        let (t1, t2) = match &c.music {
            Some(mu) => (mu.title.clone(), if mu.artist.is_empty() { mu.app.clone() } else { format!("{} · {}", mu.artist, mu.app) }),
            None => ("Nada sonando".into(), "Spotify, YouTube…".into()),
        };
        text::draw(pm, Face::Semibold, &text::ellipsize(Face::Semibold, &t1, 13.0 * d, tmax), tx, y + music_h / 2.0 - 2.0 * d, 13.0 * d, th.fg);
        text::draw(pm, Face::Regular, &text::ellipsize(Face::Regular, &t2, 11.5 * d, tmax), tx, y + music_h / 2.0 + 14.0 * d, 11.5 * d, th.dim);
        let playing = c.music.is_some();
        for (i, (g, hit)) in [('\u{E892}', Hit::Prev), (if playing { '\u{E769}' } else { '\u{E768}' }, Hit::Play), ('\u{E893}', Hit::Next)].iter().enumerate() {
            let bx = x0 + cw - 10.0 * d - btn * (3 - i) as f32;
            text::draw_centered(pm, Face::Icons, *g, bx + btn / 2.0, y + music_h / 2.0, if *hit == Hit::Play { 17.0 } else { 14.0 } * d, th.fg);
            hits.push(((bx, y, btn, music_h), *hit));
        }
        y += music_h + gap;

        // bateria
        if let Some(b) = &bat {
            let card = (x0, y, cw, 52.0 * d);
            render::fill_rounded(pm, card, 14.0 * d, cb);
            let col = if b.pct <= 20 && !b.plugged { [255, 69, 58, 255] } else { [52, 199, 89, 255] };
            let bar = (x0 + 14.0 * d, y + 32.0 * d, cw - 28.0 * d, 8.0 * d);
            render::fill_rounded(pm, bar, 4.0 * d, if light { [0, 0, 0, 25] } else { [255, 255, 255, 30] });
            render::fill_rounded(pm, (bar.0, bar.1, (bar.2 * b.pct as f32 / 100.0).max(bar.3), bar.3), 4.0 * d, col);
            let label = format!("Batería {}%{}", b.pct, if b.charging { " · cargando" } else if b.plugged { " · conectada" } else { "" });
            text::draw(pm, Face::Semibold, &label, x0 + 14.0 * d, y + 22.0 * d, 13.0 * d, th.fg);
            y += 52.0 * d + gap;
        }

        // boton: notificaciones de Windows
        let label = "Ver notificaciones de Windows";
        let lw = text::measure(Face::Regular, label, 12.5 * d);
        let br = (x0 + (cw - lw - 28.0 * d) / 2.0, y + 2.0 * d, lw + 28.0 * d, 28.0 * d);
        render::fill_rounded(pm, br, 14.0 * d, cb);
        text::draw_mid(pm, Face::Regular, label, br.0 + 14.0 * d, br.1, br.3, 12.5 * d, th.fg);
        hits.push((br, Hit::WinNotif));

        c.hits = hits;
        let top = c.anchor.1 - m as i32 + (6.0 * d) as i32;
        let left = c.anchor.0 - w as i32 + m as i32;
        surf.show(c.hwnd, left, top);
    });
}

fn click(hit: Hit) {
    match hit {
        Hit::PrevMonth | Hit::NextMonth => {
            with(|c| {
                let (y, m) = c.month;
                c.month = if hit == Hit::PrevMonth {
                    if m == 1 { (y - 1, 12) } else { (y, m - 1) }
                } else if m == 12 {
                    (y + 1, 1)
                } else {
                    (y, m + 1)
                };
            });
            draw();
        }
        Hit::Today => {
            let t = now();
            with(|c| c.month = (t.wYear as i32, t.wMonth as u32));
            draw();
        }
        Hit::Prev => sysctl::media_key(sysctl::PREV),
        Hit::Next => sysctl::media_key(sysctl::NEXT),
        Hit::Play => sysctl::media_key(sysctl::PLAY_PAUSE),
        Hit::WinNotif => {
            close();
            ui::press(&[ui::VK_LWIN, b'N']);
        }
    }
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    match msg {
        WM_LBUTTONUP => {
            let (x, y) = ui::lparam_xy(lp);
            let h = with(|c| c.hits.iter().find(|(r, _)| x >= r.0 && x <= r.0 + r.2 && y >= r.1 && y <= r.1 + r.3).map(|x| x.1)).flatten();
            if let Some(h) = h {
                click(h);
            }
            0
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp >> 16) & 0xFFFF) as i16;
            click(if delta > 0 { Hit::PrevMonth } else { Hit::NextMonth });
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
