// Centro de Control, como en Mac: se abre desde los iconos de la derecha de la barra de arriba.
// Wi-Fi y Bluetooth (abren su ajuste), No molestar y Modo oscuro (de verdad), brillo y volumen
// con barras que se arrastran, y la musica que esta sonando con sus botones.

use std::cell::RefCell;
use std::time::Instant;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, SetFocus};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::render::{self, Surface};
use crate::text::{self, Face};
use crate::{menu, sysctl, sysinfo, ui, util};

const WM_BRIGHT: u32 = WM_APP + 30;
const TIMER_MUSIC: usize = 1;

#[derive(Clone, Copy, PartialEq)]
enum Hit {
    Wifi,
    Bluetooth,
    Dnd,
    Dark,
    Bright,
    Volume,
    Mute,
    Prev,
    Play,
    Next,
    Settings,
    More,
}

struct Cc {
    hwnd: HWND,
    open: bool,
    closed_at: Option<Instant>,
    anchor: (i32, i32),
    light: bool,
    net: (bool, bool),
    dnd: bool,
    volume: f32,
    muted: bool,
    bright: Option<f32>,
    music: Option<sysctl::NowPlaying>,
    hits: Vec<((f32, f32, f32, f32), Hit)>,
    drag: Option<Hit>,
    surface: Option<Surface>,
    pos: (i32, i32),
}

thread_local! {
    static CC: RefCell<Option<Cc>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut Cc) -> R) -> Option<R> {
    CC.with(|b| b.try_borrow_mut().ok().and_then(|mut b| b.as_mut().map(f)))
}

fn ensure() -> HWND {
    if let Some(h) = with(|c| c.hwnd) {
        return h;
    }
    let hwnd = ui::layered_window("MacDockRustCC", proc_, true);
    CC.with(|b| {
        *b.borrow_mut() = Some(Cc {
            hwnd, open: false, closed_at: None, anchor: (0, 0), light: false, net: (false, false), dnd: false, volume: 0.5, muted: false,
            bright: None, music: None, hits: Vec::new(), drag: None, surface: None, pos: (0, 0),
        })
    });
    hwnd
}

/// abre o cierra; (x, y) = esquina de arriba a la derecha donde debe quedar
pub fn toggle(right: i32, top: i32) {
    let hwnd = ensure();
    let (open, recently) = with(|c| (c.open, c.closed_at.map(|t| t.elapsed().as_millis() < 300).unwrap_or(false))).unwrap_or((false, false));
    if open {
        close();
        return;
    }
    if recently {
        return; // el clic que lo cerro fue en el mismo icono: se queda cerrado
    }
    with(|c| {
        c.open = true;
        c.anchor = (right, top);
        c.light = util::light_theme();
        c.net = sysinfo::network();
        c.dnd = sysctl::dnd();
        let (v, m) = sysctl::volume();
        c.volume = v;
        c.muted = m;
        c.music = sysctl::now_playing();
    });
    // el brillo puede tardar (los monitores contestan lento): se pide aparte
    let h = hwnd as usize;
    std::thread::spawn(move || {
        let b = sysctl::brightness();
        unsafe { PostMessageW(h as HWND, WM_BRIGHT, b.map(|v| (v * 1000.0) as usize + 1).unwrap_or(0), 0) };
    });
    draw();
    unsafe {
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        SetFocus(hwnd);
        SetTimer(hwnd, TIMER_MUSIC, 3000, None);
    }
}

fn close() {
    let h = with(|c| {
        c.open = false;
        c.closed_at = Some(Instant::now());
        c.surface = None;
        c.drag = None;
        c.hwnd
    });
    if let Some(h) = h {
        unsafe {
            KillTimer(h, TIMER_MUSIC);
            ReleaseCapture();
            ShowWindow(h, SW_HIDE);
        }
    }
}

fn card_bg(light: bool) -> [u8; 4] {
    if light { [255, 255, 255, 190] } else { [255, 255, 255, 22] }
}

fn draw() {
    with(|c| {
        if !c.open {
            return;
        }
        let d = ui::dpi_of_monitor(&ui::monitor_at(c.anchor.0 - 2, c.anchor.1).rcMonitor);
        let th = render::theme(c.light);
        let m = 14.0 * d; // sombra
        let pw = 330.0 * d;
        let pad = 12.0 * d;
        let gap = 10.0 * d;
        let cw = pw - pad * 2.0;
        let row = 62.0 * d;
        let music_h = 64.0 * d;
        let ph = pad + row * 2.0 + gap + row + gap + row + gap + music_h + gap + 30.0 * d + pad;
        let (w, h) = ((pw + m * 2.0).ceil() as u32, (ph + m * 2.0).ceil() as u32);
        let surf = c.surface.get_or_insert_with(|| Surface::new(w, h));
        if surf.width() != w || surf.height() != h {
            *surf = Surface::new(w, h);
        }
        let pm = surf.canvas();
        pm.fill(tiny_skia::Color::TRANSPARENT);
        let panel = (m, m, pw, ph);
        menu::shadow(pm, panel, 16.0 * d, d);
        render::fill_rounded(pm, panel, 16.0 * d, if c.light { [238, 238, 242, 248] } else { [36, 36, 40, 248] });
        render::stroke_rounded(pm, panel, 16.0 * d, 1.0, th.edge);
        let cb = card_bg(c.light);
        let blue = [10, 132, 255, 255];
        let purple = [94, 92, 230, 255];
        let off = if c.light { [0, 0, 0, 30] } else { [255, 255, 255, 40] };
        let mut hits = Vec::new();
        let x0 = m + pad;
        let mut y = m + pad;

        // tarjeta grande: Wi-Fi y Bluetooth
        let half = (cw - gap) / 2.0;
        let big = (x0, y, half, row * 2.0);
        render::fill_rounded(pm, big, 12.0 * d, cb);
        let toggles: [(char, &str, String, bool, Hit); 2] = [
            (if c.net.0 && !c.net.1 { '\u{E839}' } else { '\u{E701}' }, if c.net.0 && !c.net.1 { "Ethernet" } else { "Wi-Fi" }, if c.net.0 { "Conectado".into() } else { "Sin conexión".into() }, c.net.0, Hit::Wifi),
            ('\u{E702}', "Bluetooth", "Ajustes".into(), false, Hit::Bluetooth),
        ];
        for (i, (g, name, sub, on, hit)) in toggles.iter().enumerate() {
            let ry = y + 14.0 * d + i as f32 * row;
            let r = 15.0 * d;
            let (cx, cy) = (x0 + 12.0 * d + r, ry + r);
            render::fill_circle(pm, cx, cy, r, if *on { blue } else { off });
            text::draw_centered(pm, Face::Icons, *g, cx, cy, 14.0 * d, if *on { [255, 255, 255, 255] } else { th.fg });
            text::draw(pm, Face::Semibold, name, cx + r + 10.0 * d, cy - 1.0 * d, 13.0 * d, th.fg);
            text::draw(pm, Face::Regular, sub, cx + r + 10.0 * d, cy + 13.0 * d, 11.5 * d, th.dim);
            hits.push(((x0, ry - 8.0 * d, half, row), *hit));
        }
        // dos chiquitas: No molestar y Modo oscuro
        let small: [(char, &str, bool, [u8; 4], Hit); 2] = [('\u{E708}', "No molestar", c.dnd, purple, Hit::Dnd), ('\u{E793}', "Modo oscuro", !c.light, blue, Hit::Dark)];
        for (i, (g, name, on, col, hit)) in small.iter().enumerate() {
            let r = (x0 + half + gap, y + i as f32 * (row + 0.0), half, row - if i == 0 { gap / 2.0 } else { 0.0 });
            let r = if i == 1 { (r.0, y + row + gap / 2.0, r.2, row - gap / 2.0) } else { r };
            render::fill_rounded(pm, r, 12.0 * d, cb);
            let rr = 14.0 * d;
            let (cx, cy) = (r.0 + 12.0 * d + rr, r.1 + r.3 / 2.0);
            render::fill_circle(pm, cx, cy, rr, if *on { *col } else { off });
            text::draw_centered(pm, Face::Icons, *g, cx, cy, 13.0 * d, if *on { [255, 255, 255, 255] } else { th.fg });
            let label = text::ellipsize(Face::Semibold, name, 12.5 * d, r.2 - rr * 2.0 - 30.0 * d);
            text::draw_mid(pm, Face::Semibold, &label, cx + rr + 9.0 * d, r.1, r.3, 12.5 * d, th.fg);
            hits.push((r, *hit));
        }
        y += row * 2.0 + gap;

        // brillo y volumen
        let sliders: [(&str, char, Option<f32>, Hit); 2] = [
            ("Pantalla", '\u{E706}', c.bright, Hit::Bright),
            ("Sonido", if c.muted { '\u{E74F}' } else { '\u{E767}' }, Some(if c.muted { 0.0 } else { c.volume }), Hit::Volume),
        ];
        for (name, g, val, hit) in sliders {
            let card = (x0, y, cw, row);
            render::fill_rounded(pm, card, 12.0 * d, cb);
            text::draw(pm, Face::Semibold, name, x0 + 12.0 * d, y + 20.0 * d, 12.5 * d, th.fg);
            let track = (x0 + 12.0 * d, y + 28.0 * d, cw - 24.0 * d, 22.0 * d);
            render::fill_rounded(pm, track, 11.0 * d, if c.light { [0, 0, 0, 22] } else { [255, 255, 255, 30] });
            match val {
                Some(v) => {
                    let fw = (track.2 * v).max(track.3);
                    render::fill_rounded(pm, (track.0, track.1, fw, track.3), 11.0 * d, [255, 255, 255, 245]);
                    render::fill_circle(pm, track.0 + fw - track.3 / 2.0, track.1 + track.3 / 2.0, track.3 / 2.0 - 1.0, [255, 255, 255, 255]);
                    render::stroke_rounded(pm, (track.0, track.1, fw, track.3), 11.0 * d, 1.0, [0, 0, 0, 25]);
                    text::draw_centered(pm, Face::Icons, g, track.0 + 13.0 * d, track.1 + track.3 / 2.0, 12.0 * d, [90, 90, 96, 255]);
                    hits.push((track, hit));
                }
                None => {
                    let msg = "Esta pantalla no deja cambiar el brillo desde aquí";
                    text::draw_mid(pm, Face::Regular, msg, track.0 + 10.0 * d, track.1, track.3, 11.5 * d, th.dim);
                }
            }
            if hit == Hit::Volume {
                // clic en el nombre: silenciar
                hits.push(((x0, y, cw, 26.0 * d), Hit::Mute));
            }
            y += row + gap;
        }

        // musica
        let card = (x0, y, cw, music_h);
        render::fill_rounded(pm, card, 12.0 * d, cb);
        let art = (x0 + 10.0 * d, y + 10.0 * d, music_h - 20.0 * d, music_h - 20.0 * d);
        render::fill_rounded(pm, art, 8.0 * d, [255, 55, 95, 255]);
        text::draw_centered(pm, Face::Icons, '\u{E8D6}', art.0 + art.2 / 2.0, art.1 + art.3 / 2.0, 18.0 * d, [255, 255, 255, 255]);
        let tx = art.0 + art.2 + 10.0 * d;
        let btn_w = 30.0 * d;
        let tmax = x0 + cw - tx - btn_w * 3.0 - 10.0 * d;
        let (t1, t2) = match &c.music {
            Some(mu) => (mu.title.clone(), if mu.artist.is_empty() { mu.app.clone() } else { format!("{} · {}", mu.artist, mu.app) }),
            None => ("Nada sonando".to_string(), "Spotify, YouTube…".to_string()),
        };
        text::draw(pm, Face::Semibold, &text::ellipsize(Face::Semibold, &t1, 13.0 * d, tmax), tx, y + music_h / 2.0 - 2.0 * d, 13.0 * d, th.fg);
        text::draw(pm, Face::Regular, &text::ellipsize(Face::Regular, &t2, 11.5 * d, tmax), tx, y + music_h / 2.0 + 14.0 * d, 11.5 * d, th.dim);
        let playing = c.music.is_some();
        for (i, (g, hit)) in [('\u{E892}', Hit::Prev), (if playing { '\u{E769}' } else { '\u{E768}' }, Hit::Play), ('\u{E893}', Hit::Next)].iter().enumerate() {
            let bx = x0 + cw - 10.0 * d - btn_w * (3 - i) as f32;
            text::draw_centered(pm, Face::Icons, *g, bx + btn_w / 2.0, y + music_h / 2.0, if *hit == Hit::Play { 17.0 } else { 14.0 } * d, th.fg);
            hits.push(((bx, y, btn_w, music_h), *hit));
        }
        y += music_h + gap;

        // abajo: ajustes
        let fs = 12.0 * d;
        let a = "Configuración…";
        let aw = text::draw_mid(pm, Face::Regular, a, x0 + 4.0 * d, y, 30.0 * d, fs, th.dim);
        hits.push(((x0, y, aw + 10.0 * d, 30.0 * d), Hit::Settings));
        let b = "Más de Windows…";
        let bw = text::measure(Face::Regular, b, fs);
        text::draw_mid(pm, Face::Regular, b, x0 + cw - bw - 4.0 * d, y, 30.0 * d, fs, th.dim);
        hits.push(((x0 + cw - bw - 10.0 * d, y, bw + 10.0 * d, 30.0 * d), Hit::More));

        c.hits = hits;
        let mon = ui::monitor_at(c.anchor.0 - 2, c.anchor.1).rcMonitor;
        let left = (c.anchor.0 - w as i32 + m as i32).max(mon.left).min(mon.right - w as i32);
        c.pos = (left, c.anchor.1 - m as i32 + (4.0 * d) as i32);
        surf.show(c.hwnd, c.pos.0, c.pos.1);
    });
}

fn hit_at(x: f32, y: f32) -> Option<(Hit, (f32, f32, f32, f32))> {
    with(|c| c.hits.iter().find(|(r, _)| x >= r.0 && x <= r.0 + r.2 && y >= r.1 && y <= r.1 + r.3).map(|(r, h)| (*h, *r))).flatten()
}

fn slide(hit: Hit, r: (f32, f32, f32, f32), x: f32) {
    let v = ((x - r.0) / r.2).clamp(0.0, 1.0);
    match hit {
        Hit::Bright => {
            let v = v.max(0.1);
            with(|c| c.bright = Some(v));
            sysctl::set_brightness(v);
        }
        Hit::Volume => {
            with(|c| {
                c.volume = v;
                c.muted = false;
            });
            sysctl::set_volume(Some(v), Some(false));
        }
        _ => {}
    }
    draw();
}

fn click(hit: Hit) {
    match hit {
        Hit::Wifi => {
            close();
            ui::open("ms-settings:network-wifi");
        }
        Hit::Bluetooth => {
            close();
            ui::open("ms-settings:bluetooth");
        }
        Hit::Dnd => {
            let on = !with(|c| c.dnd).unwrap_or(false);
            if sysctl::set_dnd(on) {
                with(|c| c.dnd = on);
            } else {
                close();
                ui::open("ms-settings:notifications");
                return;
            }
            draw();
        }
        Hit::Dark => {
            let light = with(|c| {
                c.light = !c.light;
                c.light
            })
            .unwrap_or(false);
            std::thread::spawn(move || util::set_light_theme(light));
            draw();
        }
        Hit::Mute => {
            let m = !with(|c| c.muted).unwrap_or(false);
            with(|c| c.muted = m);
            sysctl::set_volume(None, Some(m));
            draw();
        }
        Hit::Prev => sysctl::media_key(sysctl::PREV),
        Hit::Next => sysctl::media_key(sysctl::NEXT),
        Hit::Play => sysctl::media_key(sysctl::PLAY_PAUSE),
        Hit::Settings => {
            close();
            ui::open("ms-settings:");
        }
        Hit::More => {
            close();
            ui::press(&[ui::VK_LWIN, b'A']);
        }
        Hit::Bright | Hit::Volume => {}
    }
    if matches!(hit, Hit::Prev | Hit::Next | Hit::Play) {
        // el titulo cambia un momento despues
        if let Some(h) = with(|c| c.hwnd) {
            unsafe { SetTimer(h, TIMER_MUSIC, 700, None) };
        }
    }
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    match msg {
        WM_LBUTTONDOWN => {
            let (x, y) = ui::lparam_xy(lp);
            if let Some((h @ (Hit::Bright | Hit::Volume), r)) = hit_at(x, y) {
                with(|c| c.drag = Some(h));
                SetCapture(hwnd);
                slide(h, r, x);
            }
            0
        }
        WM_MOUSEMOVE => {
            let drag = with(|c| c.drag).flatten();
            if let Some(h) = drag {
                let (x, _) = ui::lparam_xy(lp);
                let r = with(|c| c.hits.iter().find(|(_, hh)| *hh == h).map(|(r, _)| *r)).flatten();
                if let Some(r) = r {
                    slide(h, r, x);
                }
            }
            0
        }
        WM_LBUTTONUP => {
            let was = with(|c| c.drag.take()).flatten();
            ReleaseCapture();
            if was.is_none() {
                let (x, y) = ui::lparam_xy(lp);
                if let Some((h, _)) = hit_at(x, y) {
                    click(h);
                }
            }
            0
        }
        WM_TIMER if wp == TIMER_MUSIC => {
            SetTimer(hwnd, TIMER_MUSIC, 3000, None);
            let mu = sysctl::now_playing();
            with(|c| c.music = mu);
            draw();
            0
        }
        WM_BRIGHT => {
            with(|c| c.bright = if wp == 0 { None } else { Some((wp - 1) as f32 / 1000.0) });
            draw();
            0
        }
        WM_KEYDOWN if wp == 0x1B => {
            close();
            0
        }
        WM_ACTIVATE => {
            if wp & 0xFFFF == 0 && with(|c| c.drag.is_none()).unwrap_or(true) {
                close();
            }
            0
        }
        WM_DPICHANGED => 0, // otra escala de pantalla: el dibujo ya va al tamaño correcto
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
