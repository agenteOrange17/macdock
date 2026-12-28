// Concentracion (Pomodoro): 25 minutos de trabajo, 5 de descanso, y uno largo cada 4 rondas.
// Mientras te concentras, Windows se pone en No molestar (y se quita al terminar).
// El tiempo se ve en la barra de arriba. Tareas: en que estas trabajando y cuantas rondas le llevas.
// Usa los mismos archivos de tareas que el MacDock clasico.

use std::cell::RefCell;
use std::time::Instant;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::Diagnostics::Debug::MessageBeep;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::banner::{self, OnClick};
use crate::input::LineInput;
use crate::macwin::{self, R};
use crate::render::{self, Surface};
use crate::text::{self, Face};
use crate::{sysctl, ui, util};

const TIMER_TICK: usize = 1;

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Focus,
    Short,
    Long,
}

impl Mode {
    fn minutes(self) -> u64 {
        match self {
            Mode::Focus => 25,
            Mode::Short => 5,
            Mode::Long => 15,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Mode::Focus => "Concentración",
            Mode::Short => "Descanso",
            Mode::Long => "Descanso largo",
        }
    }
}

struct Task {
    text: String,
    done: bool,
    count: u32,
}

#[derive(Clone, Copy, PartialEq)]
enum Hit {
    Close,
    Mode(usize),
    StartPause,
    Reset,
    Skip,
    Check(usize),
    Current(usize),
    Remove(usize),
    Dnd,
    Input,
}

struct Fc {
    hwnd: HWND,
    open: bool,
    mode: Mode,
    round: u32,
    running: bool,
    ends_at: Option<Instant>,
    left_secs: u64, // cuando esta en pausa
    tasks: Vec<Task>,
    current: Option<usize>,
    today: u32,
    input: LineInput,
    typing: bool,
    hits: Vec<(R, Hit)>,
    hover_close: bool,
    surface: Option<Surface>,
    pos: (i32, i32),
    d: f32,
    dnd_on: bool,
}

thread_local! {
    static FC: RefCell<Option<Fc>> = const { RefCell::new(None) };
}

fn with<R2>(f: impl FnOnce(&mut Fc) -> R2) -> Option<R2> {
    FC.with(|b| b.try_borrow_mut().ok().and_then(|mut b| b.as_mut().map(f)))
}

fn tasks_path() -> std::path::PathBuf {
    util::data_dir().join("concentracion-tareas.txt")
}
fn today_path() -> std::path::PathBuf {
    util::data_dir().join("concentracion-hoy.txt")
}
fn silence_flag() -> std::path::PathBuf {
    util::data_dir().join("no-molestar-por-concentracion.txt")
}

fn today_str() -> String {
    unsafe {
        let mut t: windows_sys::Win32::Foundation::SYSTEMTIME = std::mem::zeroed();
        windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t);
        format!("{:04}-{:02}-{:02}", t.wYear, t.wMonth, t.wDay)
    }
}

fn load_tasks() -> (Vec<Task>, Option<usize>) {
    let mut v = Vec::new();
    let mut cur = None;
    if let Ok(s) = std::fs::read_to_string(tasks_path()) {
        for line in s.lines() {
            let p: Vec<&str> = line.splitn(4, '|').collect();
            if p.len() < 4 {
                continue;
            }
            if p[0] == "*" {
                cur = Some(v.len());
            }
            v.push(Task { done: p[1] == "1", count: p[2].parse().unwrap_or(0), text: p[3].to_string() });
        }
    }
    (v, cur)
}

fn save_tasks(f: &Fc) {
    let lines: Vec<String> = f.tasks.iter().enumerate().map(|(i, t)| format!("{}|{}|{}|{}", if Some(i) == f.current { "*" } else { "-" }, t.done as u8, t.count, t.text.replace(['\r', '\n'], " "))).collect();
    let _ = std::fs::create_dir_all(util::data_dir());
    let _ = std::fs::write(tasks_path(), lines.join("\n") + "\n");
}

fn load_today() -> u32 {
    let s = std::fs::read_to_string(today_path()).unwrap_or_default();
    match s.trim().split_once('|') {
        Some((d, n)) if d == today_str() => n.parse().unwrap_or(0),
        _ => 0,
    }
}

/// al abrir MacDock: si se quedo puesto el No molestar de una concentracion anterior, se quita
pub fn fix_leftover() {
    if silence_flag().exists() {
        sysctl::set_dnd(false);
        let _ = std::fs::remove_file(silence_flag());
    }
}

fn ensure() -> HWND {
    if let Some(h) = with(|f| f.hwnd) {
        return h;
    }
    let h = ui::layered_window("MacDockRustFocus", proc_, true);
    macwin::not_topmost(h);
    let (tasks, current) = load_tasks();
    FC.with(|b| {
        *b.borrow_mut() = Some(Fc {
            hwnd: h, open: false, mode: Mode::Focus, round: 1, running: false, ends_at: None, left_secs: 25 * 60, tasks, current,
            today: load_today(), input: LineInput::default(), typing: false, hits: Vec::new(), hover_close: false, surface: None, pos: (0, 0), d: 1.0,
            dnd_on: util::setting("concentracion_no_molestar", true),
        })
    });
    h
}

const W: f32 = 420.0;
const H: f32 = 640.0;

pub fn open() {
    let hwnd = ensure();
    if !with(|f| f.open).unwrap_or(false) {
        let mon = ui::cursor_monitor().rcWork;
        let d = ui::dpi_of_monitor(&mon);
        with(|f| {
            f.open = true;
            f.d = d;
            f.pos = (mon.left + ((mon.right - mon.left) as f32 - W * d) as i32 / 2, mon.top + ((mon.bottom - mon.top) as f32 - H * d) as i32 / 2);
        });
    }
    draw();
    unsafe {
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        SetFocus(hwnd);
    }
}

fn close() {
    if let Some(h) = with(|f| {
        f.open = false;
        f.typing = false;
        f.surface = None;
        f.hwnd
    }) {
        unsafe { ShowWindow(h, SW_HIDE) };
    }
}

fn remaining(f: &Fc) -> u64 {
    match (f.running, f.ends_at) {
        (true, Some(e)) => e.saturating_duration_since(Instant::now()).as_secs() + if e > Instant::now() { 1 } else { 0 },
        _ => f.left_secs,
    }
}

/// para la barra de arriba: "Concentración 24:59" mientras corre
pub fn status() -> Option<String> {
    with(|f| {
        if !f.running {
            return None;
        }
        let r = remaining(f);
        Some(format!("{:02}:{:02}", r / 60, r % 60))
    })
    .flatten()
}

fn set_silence(on: bool) {
    let use_dnd = with(|f| f.dnd_on).unwrap_or(true);
    if on && use_dnd {
        if sysctl::set_dnd(true) {
            let _ = std::fs::write(silence_flag(), "1");
        }
    } else if !on && silence_flag().exists() {
        sysctl::set_dnd(false);
        let _ = std::fs::remove_file(silence_flag());
    }
}

fn start_pause() {
    let Some((running, mode, h)) = with(|f| (f.running, f.mode, f.hwnd)) else { return };
    if running {
        with(|f| {
            f.left_secs = remaining(f);
            f.running = false;
            f.ends_at = None;
        });
        unsafe { KillTimer(h, TIMER_TICK) };
        set_silence(false);
    } else {
        with(|f| {
            f.running = true;
            f.ends_at = Some(Instant::now() + std::time::Duration::from_secs(f.left_secs));
        });
        unsafe { SetTimer(h, TIMER_TICK, 1000, None) };
        if mode == Mode::Focus {
            set_silence(true);
        }
    }
    crate::menubar::refresh_status();
    draw();
}

fn set_mode(m: Mode) {
    let h = with(|f| {
        f.mode = m;
        f.running = false;
        f.ends_at = None;
        f.left_secs = m.minutes() * 60;
        f.hwnd
    });
    if let Some(h) = h {
        unsafe { KillTimer(h, TIMER_TICK) };
    }
    set_silence(false);
    crate::menubar::refresh_status();
    draw();
}

/// se acabo el tiempo (o le diste "Saltar")
fn finish(natural: bool) {
    let (mode, round) = with(|f| (f.mode, f.round)).unwrap_or((Mode::Focus, 1));
    if mode == Mode::Focus && natural {
        with(|f| {
            f.today += 1;
            let _ = std::fs::write(today_path(), format!("{}|{}", today_str(), f.today));
            if let Some(i) = f.current {
                if let Some(t) = f.tasks.get_mut(i) {
                    t.count += 1;
                }
            }
            save_tasks(f);
        });
    }
    let next = if mode == Mode::Focus {
        if round >= 4 { Mode::Long } else { Mode::Short }
    } else {
        with(|f| f.round = if mode == Mode::Long { 1 } else { f.round + 1 });
        Mode::Focus
    };
    set_mode(next);
    if natural {
        unsafe { MessageBeep(MB_ICONASTERISK) };
        let (t, x) = if next == Mode::Focus { ("Se acabó el descanso", "¿Listo para otra ronda de concentración?") } else { ("¡Buen trabajo!", "Toma un descanso") };
        banner::show(t, x, '\u{E916}', OnClick::Focus);
    }
}

fn draw() {
    with(|f| {
        if !f.open {
            return;
        }
        let d = f.d;
        let light = util::light_theme();
        let th = render::theme(light);
        let m = 14.0 * d;
        let (pw, ph) = (W * d, H * d);
        let (w, h) = ((pw + m * 2.0).ceil() as u32, (ph + m * 2.0).ceil() as u32);
        let left = remaining(f);
        let surf = f.surface.get_or_insert_with(|| Surface::new(w, h));
        if surf.width() != w || surf.height() != h {
            *surf = Surface::new(w, h);
        }
        let pm = surf.canvas();
        pm.fill(tiny_skia::Color::TRANSPARENT);
        let mut hits = Vec::new();
        hits.push((macwin::paint_frame(pm, m, pw, ph, d, light, "Concentración", f.hover_close), Hit::Close));
        let x0 = m + 18.0 * d;
        let cw = pw - 36.0 * d;
        let mut y = m + macwin::BAR_H * d + 16.0 * d;

        // modos
        let modes = [Mode::Focus, Mode::Short, Mode::Long];
        let seg_w = cw / 3.0;
        render::fill_rounded(pm, (x0, y, cw, 30.0 * d), 8.0 * d, if light { [0, 0, 0, 16] } else { [255, 255, 255, 20] });
        for (i, md) in modes.iter().enumerate() {
            let r = (x0 + seg_w * i as f32, y, seg_w, 30.0 * d);
            if *md == f.mode {
                render::fill_rounded(pm, (r.0 + 2.0 * d, r.1 + 2.0 * d, r.2 - 4.0 * d, r.3 - 4.0 * d), 7.0 * d, if light { [255, 255, 255, 255] } else { [80, 80, 88, 255] });
            }
            let lw = text::measure(Face::Regular, md.name(), 12.0 * d);
            text::draw_mid(pm, Face::Regular, md.name(), r.0 + (r.2 - lw) / 2.0, r.1, r.3, 12.0 * d, th.fg);
            hits.push((r, Hit::Mode(i)));
        }
        y += 44.0 * d;

        // circulo con el tiempo
        let total = (f.mode.minutes() * 60) as f32;
        let frac = (left as f32 / total).clamp(0.0, 1.0);
        let r = 92.0 * d;
        let (cx, cy) = (m + pw / 2.0, y + r + 6.0 * d);
        let col = if f.mode == Mode::Focus { [255, 69, 58, 255] } else { [52, 199, 89, 255] };
        ring(pm, cx, cy, r, 9.0 * d, 1.0, if light { [0, 0, 0, 20] } else { [255, 255, 255, 24] });
        ring(pm, cx, cy, r, 9.0 * d, frac, col);
        let tstr = format!("{:02}:{:02}", left / 60, left % 60);
        let tw = text::measure(Face::Semibold, &tstr, 44.0 * d);
        text::draw(pm, Face::Semibold, &tstr, cx - tw / 2.0, cy + 14.0 * d, 44.0 * d, th.fg);
        let sub = if f.mode == Mode::Focus { format!("Ronda {} de 4", f.round) } else { f.mode.name().to_string() };
        let sw = text::measure(Face::Regular, &sub, 12.5 * d);
        text::draw(pm, Face::Regular, &sub, cx - sw / 2.0, cy + 40.0 * d, 12.5 * d, th.dim);
        y = cy + r + 20.0 * d;

        // botones
        let main_label = if f.running { "Pausar" } else if left < total as u64 { "Seguir" } else { "Iniciar" };
        let bw = text::measure(Face::Regular, main_label, 12.5 * d) + 24.0 * d;
        let rw = text::measure(Face::Regular, "Reiniciar", 12.5 * d) + 24.0 * d;
        let kw = text::measure(Face::Regular, "Saltar", 12.5 * d) + 24.0 * d;
        let gap = 10.0 * d;
        let bx = m + (pw - (bw + rw + kw + gap * 2.0)) / 2.0;
        hits.push((macwin::button(pm, bx, y, main_label, d, true, light), Hit::StartPause));
        hits.push((macwin::button(pm, bx + bw + gap, y, "Reiniciar", d, false, light), Hit::Reset));
        hits.push((macwin::button(pm, bx + bw + rw + gap * 2.0, y, "Saltar", d, false, light), Hit::Skip));
        y += 42.0 * d;

        // no molestar
        text::draw_mid(pm, Face::Regular, "Activar No molestar mientras me concentro", x0, y, 26.0 * d, 12.5 * d, th.fg);
        hits.push((macwin::switch(pm, x0 + cw - 38.0 * d, y + 2.0 * d, f.dnd_on, d, light), Hit::Dnd));
        y += 34.0 * d;

        // tareas
        let hoy = format!("Tareas · hoy llevas {} {}", f.today, if f.today == 1 { "ronda" } else { "rondas" });
        text::draw_mid(pm, Face::Semibold, &hoy, x0, y, 24.0 * d, 13.5 * d, th.fg);
        y += 28.0 * d;
        let list_h = m + ph - y - 58.0 * d;
        let row_h = 30.0 * d;
        let rows = (list_h / row_h).floor().max(0.0) as usize;
        for (i, t) in f.tasks.iter().enumerate().take(rows) {
            let ry = y + i as f32 * row_h;
            let cur = Some(i) == f.current && !t.done;
            if cur {
                render::fill_rounded(pm, (x0 - 6.0 * d, ry, cw + 12.0 * d, row_h), 7.0 * d, if light { [255, 69, 58, 22] } else { [255, 69, 58, 40] });
            }
            let cbx = (x0, ry + 7.0 * d, 16.0 * d, 16.0 * d);
            if t.done {
                render::fill_circle(pm, cbx.0 + 8.0 * d, cbx.1 + 8.0 * d, 8.0 * d, [52, 199, 89, 255]);
                text::draw_centered(pm, Face::Icons, '\u{E73E}', cbx.0 + 8.0 * d, cbx.1 + 8.0 * d, 9.0 * d, [255, 255, 255, 255]);
            } else {
                render::stroke_rounded(pm, cbx, 8.0 * d, 1.4 * d, th.dim);
            }
            hits.push(((cbx.0 - 4.0 * d, ry, 26.0 * d, row_h), Hit::Check(i)));
            let label = if t.count > 0 { format!("{}  ·  {}", t.text, t.count) } else { t.text.clone() };
            let label = text::ellipsize(Face::Regular, &label, 13.0 * d, cw - 70.0 * d);
            text::draw_mid(pm, Face::Regular, &label, x0 + 26.0 * d, ry, row_h, 13.0 * d, if t.done { th.dim } else { th.fg });
            hits.push(((x0 + 24.0 * d, ry, cw - 60.0 * d, row_h), Hit::Current(i)));
            text::draw_centered(pm, Face::Icons, '\u{E711}', x0 + cw - 10.0 * d, ry + row_h / 2.0, 10.0 * d, th.dim);
            hits.push(((x0 + cw - 24.0 * d, ry, 28.0 * d, row_h), Hit::Remove(i)));
        }
        if f.tasks.is_empty() {
            text::draw_mid(pm, Face::Regular, "Sin tareas. Escribe una abajo y Enter.", x0, y, row_h, 12.5 * d, th.dim);
        }
        // cajita para agregar
        let ib = (x0, m + ph - 48.0 * d, cw, 32.0 * d);
        render::fill_rounded(pm, ib, 8.0 * d, if light { [0, 0, 0, 14] } else { [255, 255, 255, 20] });
        if f.typing {
            render::stroke_rounded(pm, ib, 8.0 * d, 1.5 * d, th.select);
        }
        if f.input.text.is_empty() {
            text::draw_mid(pm, Face::Regular, "Agregar tarea…", ib.0 + 12.0 * d, ib.1, ib.3, 13.0 * d, th.dim);
        } else {
            let t = text::ellipsize(Face::Regular, &f.input.text, 13.0 * d, cw - 30.0 * d);
            let tw = text::draw_mid(pm, Face::Regular, &t, ib.0 + 12.0 * d, ib.1, ib.3, 13.0 * d, th.fg);
            if f.typing {
                render::fill_rect(pm, (ib.0 + 13.0 * d + tw, ib.1 + 8.0 * d, 1.5 * d, ib.3 - 16.0 * d), th.select);
            }
        }
        hits.push((ib, Hit::Input));
        f.hits = hits;
        surf.show(f.hwnd, f.pos.0, f.pos.1);
    });
}

/// arco desde arriba, en sentido del reloj; `frac` = cuanto se dibuja (1 = completo)
fn ring(pm: &mut tiny_skia::Pixmap, cx: f32, cy: f32, r: f32, width: f32, frac: f32, c: [u8; 4]) {
    if frac <= 0.0 {
        return;
    }
    let mut pb = tiny_skia::PathBuilder::new();
    let steps = (120.0 * frac).ceil().max(2.0) as usize;
    for i in 0..=steps {
        let a = -std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * frac * i as f32 / steps as f32;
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

fn click(hit: Hit) {
    if hit != Hit::Input {
        with(|f| f.typing = false);
    }
    match hit {
        Hit::Close => close(),
        Hit::Mode(i) => set_mode([Mode::Focus, Mode::Short, Mode::Long][i]),
        Hit::StartPause => start_pause(),
        Hit::Reset => {
            let m = with(|f| f.mode).unwrap_or(Mode::Focus);
            set_mode(m);
        }
        Hit::Skip => finish(false),
        Hit::Check(i) => {
            with(|f| {
                if let Some(t) = f.tasks.get_mut(i) {
                    t.done = !t.done;
                    if t.done && f.current == Some(i) {
                        f.current = f.tasks.iter().position(|t| !t.done);
                    }
                }
                save_tasks(f);
            });
            draw();
        }
        Hit::Current(i) => {
            with(|f| {
                f.current = Some(i);
                save_tasks(f);
            });
            draw();
        }
        Hit::Remove(i) => {
            with(|f| {
                if i < f.tasks.len() {
                    f.tasks.remove(i);
                    f.current = match f.current {
                        Some(c) if c == i => None,
                        Some(c) if c > i => Some(c - 1),
                        c => c,
                    };
                    save_tasks(f);
                }
            });
            draw();
        }
        Hit::Dnd => {
            let on = with(|f| {
                f.dnd_on = !f.dnd_on;
                f.dnd_on
            })
            .unwrap_or(true);
            util::set_setting("concentracion_no_molestar", on);
            draw();
        }
        Hit::Input => {
            with(|f| f.typing = true);
            draw();
        }
    }
}

fn add_task() {
    with(|f| {
        let t = f.input.text.trim().to_string();
        if t.is_empty() {
            return;
        }
        f.tasks.push(Task { text: t, done: false, count: 0 });
        if f.current.map(|c| f.tasks.get(c).map(|t| t.done).unwrap_or(true)).unwrap_or(true) {
            f.current = Some(f.tasks.len() - 1);
        }
        f.input.clear();
        save_tasks(f);
    });
    draw();
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    match msg {
        WM_NCHITTEST => {
            let (sx, sy) = ui::lparam_xy(lp);
            let cap = with(|f| {
                let ctrls: Vec<R> = f.hits.iter().map(|h| h.0).collect();
                macwin::is_caption(f.pos, 14.0 * f.d, W * f.d, f.d, sx, sy, &ctrls)
            })
            .unwrap_or(false);
            if cap { HTCAPTION as isize } else { HTCLIENT as isize }
        }
        WM_MOVE => {
            let p = macwin::window_pos(hwnd);
            with(|f| f.pos = p);
            0
        }
        WM_MOUSEMOVE => {
            let (x, y) = ui::lparam_xy(lp);
            let ch = with(|f| {
                let h = f.hits.first().map(|c| macwin::inside(c.0, x, y)).unwrap_or(false);
                let c = h != f.hover_close;
                f.hover_close = h;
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
            let h = with(|f| f.hits.iter().find(|(r, _)| macwin::inside(*r, x, y)).map(|x| x.1)).flatten();
            match h {
                Some(h) => click(h),
                None => {
                    with(|f| f.typing = false);
                    draw();
                }
            }
            0
        }
        WM_CHAR => {
            let typing = with(|f| f.typing).unwrap_or(false);
            if typing {
                if wp == 0x0D {
                    add_task();
                } else if with(|f| f.input.on_char(hwnd, wp as u32)).unwrap_or(false) {
                    draw();
                }
            } else if wp == 0x20 {
                start_pause(); // barra espaciadora: iniciar/pausar
            }
            0
        }
        WM_KEYDOWN if wp == 0x1B => {
            let typing = with(|f| f.typing).unwrap_or(false);
            if typing {
                with(|f| f.typing = false);
                draw();
            } else {
                close();
            }
            0
        }
        WM_TIMER if wp == TIMER_TICK => {
            let done = with(|f| f.running && remaining(f) == 0).unwrap_or(false);
            if done {
                finish(true);
            } else {
                crate::menubar::refresh_status();
                draw();
            }
            0
        }
        WM_DPICHANGED => 0, // otra escala de pantalla: el dibujo ya va al tamaño correcto
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
