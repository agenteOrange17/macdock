// App Reloj, como en Mac: reloj mundial, alarmas, cronometro y temporizador.
// Las alarmas y el temporizador suenan aunque la ventana este cerrada.
// Usa los mismos archivos de alarmas y ciudades que el MacDock clasico.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, SYSTEMTIME};
use windows_sys::Win32::System::Diagnostics::Debug::MessageBeep;
use windows_sys::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};
use windows_sys::Win32::System::Time::{SystemTimeToTzSpecificLocalTime, TIME_ZONE_INFORMATION};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::banner::{self, OnClick};
use crate::input::LineInput;
use crate::macwin::{self, R};
use crate::render::{self, Surface};
use crate::text::{self, Face};
use crate::{ui, util};

const TIMER_FAST: usize = 1; // cronometro y temporizador en pantalla
const TIMER_COUNTDOWN: usize = 2; // temporizador (aunque la ventana este cerrada)

const CITIES: &[(&str, &str)] = &[
    ("Ciudad de México", "Central Standard Time (Mexico)"), ("Tijuana", "Pacific Standard Time (Mexico)"), ("Ciudad Juárez", "Mountain Standard Time"),
    ("Cancún", "Eastern Standard Time (Mexico)"), ("Bogotá", "SA Pacific Standard Time"), ("Lima", "SA Pacific Standard Time"),
    ("Caracas", "Venezuela Standard Time"), ("Santiago", "Pacific SA Standard Time"), ("Buenos Aires", "Argentina Standard Time"),
    ("São Paulo", "E. South America Standard Time"), ("Nueva York", "Eastern Standard Time"), ("Chicago", "Central Standard Time"),
    ("Los Ángeles", "Pacific Standard Time"), ("Londres", "GMT Standard Time"), ("Madrid", "Romance Standard Time"),
    ("París", "Romance Standard Time"), ("Berlín", "W. Europe Standard Time"), ("Dubái", "Arabian Standard Time"),
    ("Shanghái", "China Standard Time"), ("Seúl", "Korea Standard Time"), ("Tokio", "Tokyo Standard Time"), ("Sídney", "AUS Eastern Standard Time"),
];

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    World,
    Alarms,
    Stopwatch,
    Timer,
}

struct Alarm {
    on: bool,
    h: u32,
    m: u32,
    repeat: u32,
    label: String,
}

#[derive(Clone, Copy, PartialEq)]
enum Hit {
    Close,
    Tab(usize),
    AddCity,
    RemoveCity(usize),
    AlarmSwitch(usize),
    RemoveAlarm(usize),
    AlarmInput,
    SwStart,
    SwLap,
    Preset(u64),
    TmStart,
    TmCancel,
}

struct Ck {
    hwnd: HWND,
    open: bool,
    tab: Tab,
    cities: Vec<(String, String)>,
    alarms: Vec<Alarm>,
    last_alarm_minute: String,
    input: LineInput,
    typing: bool,
    sw_start: Option<Instant>,
    sw_acc: Duration,
    laps: Vec<Duration>,
    tm_total: u64,
    tm_end: Option<Instant>,
    tm_left: u64,
    hits: Vec<(R, Hit)>,
    hover_close: bool,
    surface: Option<Surface>,
    pos: (i32, i32),
    d: f32,
}

thread_local! {
    static CK: RefCell<Option<Ck>> = const { RefCell::new(None) };
}

fn with<R2>(f: impl FnOnce(&mut Ck) -> R2) -> Option<R2> {
    CK.with(|b| b.try_borrow_mut().ok().and_then(|mut b| b.as_mut().map(f)))
}

fn alarms_path() -> std::path::PathBuf {
    util::data_dir().join("alarmas.txt")
}
fn cities_path() -> std::path::PathBuf {
    util::data_dir().join("relojes.txt")
}

fn load() -> (Vec<(String, String)>, Vec<Alarm>) {
    let mut cities = Vec::new();
    match std::fs::read_to_string(cities_path()) {
        Ok(s) => {
            for l in s.lines() {
                if let Some((n, z)) = l.split_once('|') {
                    cities.push((n.to_string(), z.to_string()));
                }
            }
        }
        Err(_) => {
            for n in ["Nueva York", "Madrid", "Tokio"] {
                if let Some((a, b)) = CITIES.iter().find(|c| c.0 == n) {
                    cities.push((a.to_string(), b.to_string()));
                }
            }
        }
    }
    let mut alarms = Vec::new();
    if let Ok(s) = std::fs::read_to_string(alarms_path()) {
        for l in s.lines() {
            let p: Vec<&str> = l.splitn(5, '|').collect();
            if p.len() == 5 {
                alarms.push(Alarm { on: p[0] == "1", h: p[1].parse().unwrap_or(7), m: p[2].parse().unwrap_or(0), repeat: p[3].parse().unwrap_or(0), label: p[4].to_string() });
            }
        }
    }
    (cities, alarms)
}

fn save(c: &Ck) {
    let _ = std::fs::create_dir_all(util::data_dir());
    let cl: Vec<String> = c.cities.iter().map(|(n, z)| format!("{}|{}", n, z)).collect();
    let _ = std::fs::write(cities_path(), cl.join("\n") + "\n");
    let al: Vec<String> = c.alarms.iter().map(|a| format!("{}|{}|{}|{}|{}", a.on as u8, a.h, a.m, a.repeat, a.label.replace(['\r', '\n'], " "))).collect();
    let _ = std::fs::write(alarms_path(), al.join("\n") + "\n");
}

/// la hora de ahorita en una zona horaria de Windows (por su nombre)
fn time_in(zone: &str) -> Option<SYSTEMTIME> {
    let key = format!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Time Zones\{}", zone);
    let tzi = util::reg_get_binary(true, &key, "TZI")?;
    if tzi.len() < 44 {
        return None;
    }
    let i32_at = |o: usize| i32::from_le_bytes([tzi[o], tzi[o + 1], tzi[o + 2], tzi[o + 3]]);
    let st_at = |o: usize| {
        let w = |k: usize| u16::from_le_bytes([tzi[o + k * 2], tzi[o + k * 2 + 1]]);
        SYSTEMTIME { wYear: w(0), wMonth: w(1), wDayOfWeek: w(2), wDay: w(3), wHour: w(4), wMinute: w(5), wSecond: w(6), wMilliseconds: w(7) }
    };
    unsafe {
        let mut tz: TIME_ZONE_INFORMATION = std::mem::zeroed();
        tz.Bias = i32_at(0);
        tz.StandardBias = i32_at(4);
        tz.DaylightBias = i32_at(8);
        tz.StandardDate = st_at(12);
        tz.DaylightDate = st_at(28);
        let mut utc: SYSTEMTIME = std::mem::zeroed();
        GetSystemTime(&mut utc);
        let mut local: SYSTEMTIME = std::mem::zeroed();
        if SystemTimeToTzSpecificLocalTime(&tz, &utc, &mut local) != 0 { Some(local) } else { None }
    }
}

fn now() -> SYSTEMTIME {
    unsafe {
        let mut t: SYSTEMTIME = std::mem::zeroed();
        GetLocalTime(&mut t);
        t
    }
}

fn ensure() -> HWND {
    if let Some(h) = with(|c| c.hwnd) {
        return h;
    }
    let h = ui::layered_window("MacDockRustClock", proc_, true);
    macwin::not_topmost(h);
    let (cities, alarms) = load();
    CK.with(|b| {
        *b.borrow_mut() = Some(Ck {
            hwnd: h, open: false, tab: Tab::World, cities, alarms, last_alarm_minute: String::new(), input: LineInput::default(), typing: false,
            sw_start: None, sw_acc: Duration::ZERO, laps: Vec::new(), tm_total: 300, tm_end: None, tm_left: 300, hits: Vec::new(), hover_close: false,
            surface: None, pos: (0, 0), d: 1.0,
        })
    });
    h
}

/// lo llama el dock al arrancar: las alarmas funcionan aunque nunca abras la ventana
pub fn init() {
    ensure();
}

const W: f32 = 500.0;
const H: f32 = 560.0;

pub fn open() {
    let hwnd = ensure();
    if !with(|c| c.open).unwrap_or(false) {
        let mon = ui::cursor_monitor().rcWork;
        let d = ui::dpi_of_monitor(&mon);
        with(|c| {
            c.open = true;
            c.d = d;
            c.pos = (mon.left + ((mon.right - mon.left) as f32 - W * d) as i32 / 2, mon.top + ((mon.bottom - mon.top) as f32 - H * d) as i32 / 2);
        });
    }
    update_fast_timer();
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
        c.typing = false;
        c.surface = None;
        c.hwnd
    }) {
        unsafe {
            KillTimer(h, TIMER_FAST);
            ShowWindow(h, SW_HIDE);
        }
    }
}

/// el reloj de pantalla rapido solo mientras se ve algo que cambia
fn update_fast_timer() {
    with(|c| unsafe {
        let need = c.open && ((c.tab == Tab::Stopwatch && c.sw_start.is_some()) || (c.tab == Tab::Timer && c.tm_end.is_some()) || c.tab == Tab::World);
        if need {
            let ms = if c.tab == Tab::Stopwatch { 50 } else { 1000 };
            SetTimer(c.hwnd, TIMER_FAST, ms, None);
        } else {
            KillTimer(c.hwnd, TIMER_FAST);
        }
    });
}

/// cada minuto (lo llama la barra de arriba): ¿suena alguna alarma?
pub fn check_alarms() {
    let t = now();
    let key = format!("{}-{}-{} {}:{}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute);
    let ring = with(|c| {
        if c.last_alarm_minute == key {
            return None;
        }
        c.last_alarm_minute = key.clone();
        let mut label = None;
        let mut changed = false;
        for a in c.alarms.iter_mut() {
            if a.on && a.h == t.wHour as u32 && a.m == t.wMinute as u32 {
                label = Some(if a.label.trim().is_empty() { "Alarma".to_string() } else { a.label.clone() });
                if a.repeat == 0 {
                    a.on = false; // de una sola vez
                    changed = true;
                }
            }
        }
        if changed {
            save(c);
        }
        label
    })
    .flatten();
    if let Some(l) = ring {
        beep(3);
        banner::show(&format!("{}  {:02}:{:02}", l, t.wHour, t.wMinute), "Alarma", '\u{E7ED}', OnClick::Clock);
        if with(|c| c.open).unwrap_or(false) {
            draw();
        }
    }
}

fn beep(times: u32) {
    std::thread::spawn(move || {
        for _ in 0..times {
            unsafe { MessageBeep(MB_ICONEXCLAMATION) };
            std::thread::sleep(Duration::from_millis(700));
        }
    });
}

fn fmt_dur(d: Duration, cents: bool) -> String {
    let s = d.as_secs();
    if cents {
        format!("{:02}:{:02},{:02}", s / 60, s % 60, d.subsec_millis() / 10)
    } else if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("{:02}:{:02}", s / 60, s % 60)
    }
}

fn sw_elapsed(c: &Ck) -> Duration {
    c.sw_acc + c.sw_start.map(|s| s.elapsed()).unwrap_or(Duration::ZERO)
}

fn tm_remaining(c: &Ck) -> u64 {
    match c.tm_end {
        Some(e) => e.saturating_duration_since(Instant::now()).as_secs() + if e > Instant::now() { 1 } else { 0 },
        None => c.tm_left,
    }
}

fn draw() {
    with(|c| {
        if !c.open {
            return;
        }
        let d = c.d;
        let light = util::light_theme();
        let th = render::theme(light);
        let m = 14.0 * d;
        let (pw, ph) = (W * d, H * d);
        let (w, h) = ((pw + m * 2.0).ceil() as u32, (ph + m * 2.0).ceil() as u32);
        let sw_e = sw_elapsed(c);
        let tm_left = tm_remaining(c);
        let surf = c.surface.get_or_insert_with(|| Surface::new(w, h));
        if surf.width() != w || surf.height() != h {
            *surf = Surface::new(w, h);
        }
        let pm = surf.canvas();
        pm.fill(tiny_skia::Color::TRANSPARENT);
        let mut hits = Vec::new();
        hits.push((macwin::paint_frame(pm, m, pw, ph, d, light, "Reloj", c.hover_close), Hit::Close));
        let x0 = m + 18.0 * d;
        let cw = pw - 36.0 * d;
        let mut y = m + macwin::BAR_H * d + 14.0 * d;
        // pestañas
        let tabs = [("Mundial", Tab::World), ("Alarmas", Tab::Alarms), ("Cronómetro", Tab::Stopwatch), ("Temporizador", Tab::Timer)];
        let tw = cw / 4.0;
        render::fill_rounded(pm, (x0, y, cw, 30.0 * d), 8.0 * d, if light { [0, 0, 0, 16] } else { [255, 255, 255, 20] });
        for (i, (label, t)) in tabs.iter().enumerate() {
            let r = (x0 + tw * i as f32, y, tw, 30.0 * d);
            if *t == c.tab {
                render::fill_rounded(pm, (r.0 + 2.0 * d, r.1 + 2.0 * d, r.2 - 4.0 * d, r.3 - 4.0 * d), 7.0 * d, if light { [255, 255, 255, 255] } else { [80, 80, 88, 255] });
            }
            let lw = text::measure(Face::Regular, label, 12.0 * d);
            text::draw_mid(pm, Face::Regular, label, r.0 + (r.2 - lw) / 2.0, r.1, r.3, 12.0 * d, th.fg);
            hits.push((r, Hit::Tab(i)));
        }
        y += 46.0 * d;
        let big = |pm: &mut tiny_skia::Pixmap, s: &str, y: f32| {
            let fs = 54.0 * d;
            let w = text::measure(Face::Semibold, s, fs);
            text::draw(pm, Face::Semibold, s, m + (pw - w) / 2.0, y, fs, th.fg);
        };
        match c.tab {
            Tab::World => {
                let row_h = 58.0 * d;
                let here = now();
                for (i, (name, zone)) in c.cities.iter().enumerate().take(6) {
                    let ry = y + i as f32 * row_h;
                    let t = time_in(zone);
                    text::draw(pm, Face::Semibold, name, x0, ry + 24.0 * d, 15.0 * d, th.fg);
                    let sub = match &t {
                        Some(t) => {
                            let diff = (t.wHour as i32 * 60 + t.wMinute as i32) - (here.wHour as i32 * 60 + here.wMinute as i32);
                            let day = if t.wDay != here.wDay { if (t.wDay > here.wDay && t.wMonth == here.wMonth) || t.wMonth > here.wMonth { " · mañana" } else { " · ayer" } } else { "" };
                            let diff = if day == " · mañana" { diff + 1440 } else if day == " · ayer" { diff - 1440 } else { diff };
                            let hrs = diff as f32 / 60.0;
                            if diff == 0 { format!("Misma hora{}", day) } else { format!("{}{} h{}", if hrs > 0.0 { "+" } else { "" }, if hrs.fract() == 0.0 { format!("{}", hrs as i32) } else { format!("{:.1}", hrs) }, day) }
                        }
                        None => "Zona no encontrada".into(),
                    };
                    text::draw(pm, Face::Regular, &sub, x0, ry + 42.0 * d, 12.0 * d, th.dim);
                    if let Some(t) = t {
                        let s = format!("{:02}:{:02}", t.wHour, t.wMinute);
                        let sw = text::measure(Face::Regular, &s, 30.0 * d);
                        text::draw(pm, Face::Regular, &s, x0 + cw - sw - 30.0 * d, ry + 40.0 * d, 30.0 * d, th.fg);
                    }
                    text::draw_centered(pm, Face::Icons, '\u{E711}', x0 + cw - 8.0 * d, ry + row_h / 2.0, 10.0 * d, th.dim);
                    hits.push(((x0 + cw - 22.0 * d, ry, 26.0 * d, row_h), Hit::RemoveCity(i)));
                    render::fill_rect(pm, (x0, ry + row_h - 1.0, cw, 1.0), th.edge);
                }
                let b = macwin::button(pm, x0, m + ph - 46.0 * d, "Agregar ciudad…", d, false, light);
                hits.push((b, Hit::AddCity));
            }
            Tab::Alarms => {
                let row_h = 62.0 * d;
                for (i, a) in c.alarms.iter().enumerate().take(5) {
                    let ry = y + i as f32 * row_h;
                    let s = format!("{:02}:{:02}", a.h, a.m);
                    text::draw(pm, Face::Regular, &s, x0, ry + 40.0 * d, 36.0 * d, if a.on { th.fg } else { th.dim });
                    let sub = format!("{}{}", if a.label.trim().is_empty() { "Alarma" } else { a.label.trim() }, if a.repeat != 0 { " · todos los días" } else { "" });
                    text::draw(pm, Face::Regular, &sub, x0 + 120.0 * d, ry + 36.0 * d, 12.5 * d, th.dim);
                    hits.push((macwin::switch(pm, x0 + cw - 76.0 * d, ry + 20.0 * d, a.on, d, light), Hit::AlarmSwitch(i)));
                    text::draw_centered(pm, Face::Icons, '\u{E711}', x0 + cw - 8.0 * d, ry + row_h / 2.0, 10.0 * d, th.dim);
                    hits.push(((x0 + cw - 22.0 * d, ry, 26.0 * d, row_h), Hit::RemoveAlarm(i)));
                    render::fill_rect(pm, (x0, ry + row_h - 1.0, cw, 1.0), th.edge);
                }
                if c.alarms.is_empty() {
                    text::draw_mid(pm, Face::Regular, "Sin alarmas", x0, y, 40.0 * d, 14.0 * d, th.dim);
                }
                // agregar: escribir la hora
                let ib = (x0, m + ph - 50.0 * d, cw, 32.0 * d);
                render::fill_rounded(pm, ib, 8.0 * d, if light { [0, 0, 0, 14] } else { [255, 255, 255, 20] });
                if c.typing {
                    render::stroke_rounded(pm, ib, 8.0 * d, 1.5 * d, th.select);
                }
                if c.input.text.is_empty() {
                    text::draw_mid(pm, Face::Regular, "Nueva alarma: escribe la hora (ej. 7:30 o 7:30 diaria) y Enter", ib.0 + 12.0 * d, ib.1, ib.3, 12.0 * d, th.dim);
                } else {
                    let tw = text::draw_mid(pm, Face::Regular, &c.input.text, ib.0 + 12.0 * d, ib.1, ib.3, 13.0 * d, th.fg);
                    if c.typing {
                        render::fill_rect(pm, (ib.0 + 13.0 * d + tw, ib.1 + 8.0 * d, 1.5 * d, ib.3 - 16.0 * d), th.select);
                    }
                }
                hits.push((ib, Hit::AlarmInput));
            }
            Tab::Stopwatch => {
                let e = sw_e;
                big(pm, &fmt_dur(e, true), y + 80.0 * d);
                let running = c.sw_start.is_some();
                let by = y + 110.0 * d;
                let l1 = if running { "Detener" } else if e > Duration::ZERO { "Seguir" } else { "Iniciar" };
                let l2 = if running { "Vuelta" } else { "Reiniciar" };
                let b1w = text::measure(Face::Regular, l1, 12.5 * d) + 24.0 * d;
                let b2w = text::measure(Face::Regular, l2, 12.5 * d) + 24.0 * d;
                let bx = m + (pw - b1w - b2w - 12.0 * d) / 2.0;
                hits.push((macwin::button(pm, bx, by, l2, d, false, light), Hit::SwLap));
                hits.push((macwin::button(pm, bx + b2w + 12.0 * d, by, l1, d, true, light), Hit::SwStart));
                let mut ly = by + 50.0 * d;
                let n = c.laps.len();
                for (i, lap) in c.laps.iter().enumerate().rev().take(7) {
                    let prev = if i == 0 { Duration::ZERO } else { c.laps[i - 1] };
                    text::draw_mid(pm, Face::Regular, &format!("Vuelta {}", i + 1), x0, ly, 30.0 * d, 13.0 * d, th.fg);
                    let s = fmt_dur(*lap - prev, true);
                    let sw = text::measure(Face::Regular, &s, 13.0 * d);
                    text::draw_mid(pm, Face::Regular, &s, x0 + cw - sw, ly, 30.0 * d, 13.0 * d, th.fg);
                    render::fill_rect(pm, (x0, ly + 30.0 * d, cw, 1.0), th.edge);
                    ly += 31.0 * d;
                }
                let _ = n;
            }
            Tab::Timer => {
                let left = tm_left;
                big(pm, &fmt_dur(Duration::from_secs(left), false), y + 80.0 * d);
                // minutos rapidos
                let presets = [1u64, 3, 5, 10, 15, 30, 60];
                let lbl = |p: u64| if p == 60 { "1 h".to_string() } else { format!("{} min", p) };
                // la fila va centrada y medida: antes el ultimo boton se salia por la orilla
                let gap = 6.0 * d;
                let total: f32 = presets.iter().map(|p| macwin::button_w(&lbl(*p), d)).sum::<f32>() + gap * (presets.len() - 1) as f32;
                let mut px = m + (pw - total) / 2.0;
                let py = y + 110.0 * d;
                for p in presets {
                    let label = lbl(p);
                    let sel = c.tm_total == p * 60 && c.tm_end.is_none();
                    let b = macwin::button(pm, px, py, &label, d, sel, light);
                    hits.push((b, Hit::Preset(p * 60)));
                    px += b.2 + gap;
                }
                let running = c.tm_end.is_some();
                let l1 = if running { "Pausar" } else if left < c.tm_total { "Seguir" } else { "Iniciar" };
                let by = py + 52.0 * d;
                let b1w = text::measure(Face::Regular, l1, 12.5 * d) + 24.0 * d;
                let b2w = text::measure(Face::Regular, "Cancelar", 12.5 * d) + 24.0 * d;
                let bx = m + (pw - b1w - b2w - 12.0 * d) / 2.0;
                hits.push((macwin::button(pm, bx, by, "Cancelar", d, false, light), Hit::TmCancel));
                hits.push((macwin::button(pm, bx + b2w + 12.0 * d, by, l1, d, true, light), Hit::TmStart));
                let note = "Suena aunque cierres esta ventana";
                let nw = text::measure(Face::Regular, note, 12.0 * d);
                text::draw(pm, Face::Regular, note, m + (pw - nw) / 2.0, by + 60.0 * d, 12.0 * d, th.dim);
            }
        }
        c.hits = hits;
        surf.show(c.hwnd, c.pos.0, c.pos.1);
    });
}

fn add_alarm_from_input() {
    with(|c| {
        let t = c.input.text.trim().to_lowercase();
        let repeat = t.contains("diari") || t.contains("todos");
        let time: String = t.chars().take_while(|ch| ch.is_ascii_digit() || *ch == ':' || *ch == '.').collect();
        let (h, m) = match time.split_once([':', '.']) {
            Some((h, m)) => (h.parse::<u32>().ok(), m.parse::<u32>().ok()),
            None => (time.parse::<u32>().ok(), Some(0)),
        };
        let mut h = h.unwrap_or(99);
        let m = m.unwrap_or(99);
        if t.contains("pm") && h < 12 {
            h += 12;
        }
        if h < 24 && m < 60 {
            let label = t.trim_start_matches(|ch: char| ch.is_ascii_digit() || ch == ':' || ch == '.').replace("pm", "").replace("am", "").replace("diaria", "").replace("diario", "").replace("todos los días", "").trim().to_string();
            c.alarms.push(Alarm { on: true, h, m, repeat: repeat as u32, label: if label.is_empty() { "Alarma".into() } else { label } });
            c.alarms.sort_by_key(|a| (a.h, a.m));
            c.input.clear();
            save(c);
        }
    });
    draw();
}

fn add_city_menu() {
    let Some((h, pos)) = with(|c| (c.hwnd, c.pos)) else { return };
    let items: Vec<ui::MenuItem> = CITIES.iter().enumerate().map(|(i, (n, _))| ui::MenuItem::Item(i + 1, n)).collect();
    let (x, y) = ui::cursor();
    let _ = pos;
    let id = ui::popup(h, &items, x, y, false);
    if id > 0 {
        with(|c| {
            let (n, z) = CITIES[id - 1];
            if !c.cities.iter().any(|x| x.0 == n) {
                c.cities.push((n.to_string(), z.to_string()));
                save(c);
            }
        });
        draw();
    }
}

fn timer_done() {
    with(|c| {
        c.tm_end = None;
        c.tm_left = c.tm_total;
        unsafe { KillTimer(c.hwnd, TIMER_COUNTDOWN) };
    });
    beep(4);
    banner::show("Se acabó el tiempo", "Temporizador", '\u{E916}', OnClick::Clock);
    update_fast_timer();
    draw();
}

fn click(hit: Hit) {
    if hit != Hit::AlarmInput {
        with(|c| c.typing = false);
    }
    match hit {
        Hit::Close => close(),
        Hit::Tab(i) => {
            with(|c| c.tab = [Tab::World, Tab::Alarms, Tab::Stopwatch, Tab::Timer][i]);
            update_fast_timer();
            draw();
        }
        Hit::AddCity => add_city_menu(),
        Hit::RemoveCity(i) => {
            with(|c| {
                if i < c.cities.len() {
                    c.cities.remove(i);
                    save(c);
                }
            });
            draw();
        }
        Hit::AlarmSwitch(i) => {
            with(|c| {
                if let Some(a) = c.alarms.get_mut(i) {
                    a.on = !a.on;
                }
                save(c);
            });
            draw();
        }
        Hit::RemoveAlarm(i) => {
            with(|c| {
                if i < c.alarms.len() {
                    c.alarms.remove(i);
                    save(c);
                }
            });
            draw();
        }
        Hit::AlarmInput => {
            with(|c| c.typing = true);
            draw();
        }
        Hit::SwStart => {
            with(|c| match c.sw_start.take() {
                Some(s) => c.sw_acc += s.elapsed(),
                None => c.sw_start = Some(Instant::now()),
            });
            update_fast_timer();
            draw();
        }
        Hit::SwLap => {
            with(|c| {
                if c.sw_start.is_some() {
                    let e = sw_elapsed(c);
                    c.laps.push(e);
                } else {
                    c.sw_acc = Duration::ZERO;
                    c.laps.clear();
                }
            });
            draw();
        }
        Hit::Preset(secs) => {
            with(|c| {
                if c.tm_end.is_none() {
                    c.tm_total = secs;
                    c.tm_left = secs;
                }
            });
            draw();
        }
        Hit::TmStart => {
            with(|c| unsafe {
                if c.tm_end.is_some() {
                    // pausa
                    c.tm_left = tm_remaining(c);
                    c.tm_end = None;
                    KillTimer(c.hwnd, TIMER_COUNTDOWN);
                } else {
                    if c.tm_left == 0 {
                        c.tm_left = c.tm_total;
                    }
                    c.tm_end = Some(Instant::now() + Duration::from_secs(c.tm_left));
                    SetTimer(c.hwnd, TIMER_COUNTDOWN, 500, None);
                }
            });
            update_fast_timer();
            draw();
        }
        Hit::TmCancel => {
            with(|c| {
                c.tm_end = None;
                c.tm_left = c.tm_total;
                unsafe { KillTimer(c.hwnd, TIMER_COUNTDOWN) };
            });
            update_fast_timer();
            draw();
        }
    }
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    match msg {
        WM_NCHITTEST => {
            let (sx, sy) = ui::lparam_xy(lp);
            let cap = with(|c| {
                let ctrls: Vec<R> = c.hits.iter().map(|h| h.0).collect();
                macwin::is_caption(c.pos, 14.0 * c.d, W * c.d, c.d, sx, sy, &ctrls)
            })
            .unwrap_or(false);
            if cap { HTCAPTION as isize } else { HTCLIENT as isize }
        }
        WM_MOVE => {
            let p = macwin::window_pos(hwnd);
            with(|c| c.pos = p);
            0
        }
        WM_MOUSEMOVE => {
            let (x, y) = ui::lparam_xy(lp);
            let ch = with(|c| {
                let h = c.hits.first().map(|cl| macwin::inside(cl.0, x, y)).unwrap_or(false);
                let ch = h != c.hover_close;
                c.hover_close = h;
                ch
            })
            .unwrap_or(false);
            if ch {
                draw();
            }
            0
        }
        WM_LBUTTONUP => {
            let (x, y) = ui::lparam_xy(lp);
            let h = with(|c| c.hits.iter().find(|(r, _)| macwin::inside(*r, x, y)).map(|x| x.1)).flatten();
            if let Some(h) = h {
                click(h);
            }
            0
        }
        WM_CHAR => {
            if with(|c| c.typing).unwrap_or(false) {
                if wp == 0x0D {
                    add_alarm_from_input();
                } else if with(|c| c.input.on_char(hwnd, wp as u32)).unwrap_or(false) {
                    draw();
                }
            }
            0
        }
        WM_KEYDOWN if wp == 0x1B => {
            if with(|c| c.typing).unwrap_or(false) {
                with(|c| c.typing = false);
                draw();
            } else {
                close();
            }
            0
        }
        WM_TIMER => {
            match wp {
                TIMER_FAST => draw(),
                TIMER_COUNTDOWN => {
                    if with(|c| c.tm_end.is_some() && tm_remaining(c) == 0).unwrap_or(false) {
                        timer_done();
                    }
                }
                _ => {}
            }
            0
        }
        WM_DPICHANGED => 0, // otra escala de pantalla: el dibujo ya va al tamaño correcto
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
