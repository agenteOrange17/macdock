// "Turbo al jugar": tu eliges que pasa con cada app cuando empieza un juego.
// - Frenar (lo normal): sigue abierta pero en modo eficiencia y suelta la memoria que no usa.
// - Dejar normal: no se toca (por ejemplo, una app que tiene que seguir trabajando).
// - Cerrar: se cierra al empezar el juego (como si le dieras a la X; si pregunta algo, se queda abierta).
// Se guarda en %LOCALAPPDATA%\MacDock\rust-turbo-apps.txt ("programa.exe=frenar|normal|cerrar").

use std::cell::RefCell;
use std::collections::HashMap;

use tiny_skia::Pixmap;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::macwin::{self, R};
use crate::render::{self, Surface};
use crate::text::{self, Face};
use crate::{shell, ui, util};

#[derive(Clone, Copy, PartialEq)]
pub enum Choice {
    Calm,
    Normal,
    Close,
}

fn file() -> std::path::PathBuf {
    util::data_dir().join("rust-turbo-apps.txt")
}

/// lo que elegiste para cada programa (por nombre de archivo, en minusculas)
pub fn choices() -> HashMap<String, Choice> {
    std::fs::read_to_string(file())
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let (k, v) = l.split_once('=')?;
            let c = match v.trim() {
                "normal" => Choice::Normal,
                "cerrar" => Choice::Close,
                _ => Choice::Calm,
            };
            Some((k.trim().to_lowercase(), c))
        })
        .collect()
}

fn save(c: &HashMap<String, Choice>) {
    let mut lines: Vec<String> = c
        .iter()
        .filter(|(_, v)| **v != Choice::Calm)
        .map(|(k, v)| format!("{}={}", k, if *v == Choice::Normal { "normal" } else { "cerrar" }))
        .collect();
    lines.sort();
    let _ = std::fs::create_dir_all(util::data_dir());
    let _ = std::fs::write(file(), lines.join("\r\n") + "\r\n");
}

struct Row {
    file: String, // programa.exe
    name: String,
    icon: Option<Pixmap>,
    locked: bool, // nunca se frena (launchers, voz, teclado...)
}

struct Tb {
    hwnd: HWND,
    open: bool,
    rows: Vec<Row>,
    choices: HashMap<String, Choice>,
    scroll: usize,
    hits: Vec<(R, i32)>, // fila*3 + opcion, -1 cerrar ventana
    hover_close: bool,
    surface: Option<Surface>,
    pos: (i32, i32),
    d: f32,
}

thread_local! {
    static TB: RefCell<Option<Tb>> = const { RefCell::new(None) };
}

fn with<R2>(f: impl FnOnce(&mut Tb) -> R2) -> Option<R2> {
    TB.with(|b| b.try_borrow_mut().ok().and_then(|mut b| b.as_mut().map(f)))
}

const W: f32 = 640.0;
const H: f32 = 640.0;

/// las apps abiertas ahorita (con ventana o que gastan algo de memoria) mas las que ya tienen algo elegido
fn collect(choices: &HashMap<String, Choice>) -> Vec<Row> {
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into()).to_lowercase();
    let with_window: std::collections::HashSet<String> = crate::winlist::app_windows().into_iter().map(|w| w.exe).collect();
    let mut seen: HashMap<String, Row> = HashMap::new();
    for g in crate::procs::Sampler::new().sample() {
        let path = g.path.to_lowercase();
        if path.is_empty() || path.starts_with(&windir) {
            continue;
        }
        let f = std::path::Path::new(&path).file_name().map(|x| x.to_string_lossy().into_owned()).unwrap_or_default();
        if f.is_empty() || crate::procs::CRITICAL.contains(&f.as_str()) || f == "macdock-rust.exe" || f == "macdock.exe" {
            continue;
        }
        let relevant = with_window.contains(&path) || g.mem > 40 * 1024 * 1024 || choices.contains_key(&f);
        if !relevant || seen.contains_key(&f) {
            continue;
        }
        let locked = crate::gamemode::always_kept(&f);
        seen.insert(f.clone(), Row { file: f, name: g.name.clone(), icon: shell::image(&g.path, 32), locked });
    }
    // las que elegiste aunque no esten abiertas ahorita
    for k in choices.keys() {
        if !seen.contains_key(k) {
            let name = k.trim_end_matches(".exe").to_string();
            seen.insert(k.clone(), Row { file: k.clone(), name, icon: None, locked: crate::gamemode::always_kept(k) });
        }
    }
    let mut rows: Vec<Row> = seen.into_values().collect();
    rows.sort_by(|a, b| a.locked.cmp(&b.locked).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    rows
}

pub fn open() {
    let hwnd = match with(|s| s.hwnd) {
        Some(h) => h,
        None => {
            let h = ui::layered_window("MacDockRustTurbo", proc_, true);
            macwin::not_topmost(h);
            TB.with(|b| {
                *b.borrow_mut() = Some(Tb {
                    hwnd: h, open: false, rows: Vec::new(), choices: HashMap::new(), scroll: 0, hits: Vec::new(), hover_close: false,
                    surface: None, pos: (0, 0), d: 1.0,
                })
            });
            h
        }
    };
    let mon = ui::cursor_monitor().rcWork;
    let d = ui::dpi_of_monitor(&mon);
    let ch = choices();
    let rows = collect(&ch);
    with(|s| {
        s.open = true;
        s.d = d;
        s.rows = rows;
        s.choices = ch;
        s.scroll = 0;
        s.pos = (mon.left + ((mon.right - mon.left) as f32 - W * d) as i32 / 2, mon.top + ((mon.bottom - mon.top) as f32 - H * d) as i32 / 2);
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
        s.rows.clear(); // se sueltan los iconos
        s.hwnd
    }) {
        unsafe { ShowWindow(h, SW_HIDE) };
    }
}

const OPTS: [(&str, Choice); 3] = [("Frenar", Choice::Calm), ("Normal", Choice::Normal), ("Cerrar", Choice::Close)];

fn draw() {
    with(|s| {
        if !s.open {
            return;
        }
        let d = s.d;
        let light = util::light_theme();
        let th = render::theme(light);
        let m = 14.0 * d;
        let (pw, ph) = (W * d, H * d);
        let (w, h) = ((pw + m * 2.0).ceil() as u32, (ph + m * 2.0).ceil() as u32);
        let surf = s.surface.get_or_insert_with(|| Surface::new(w, h));
        if surf.width() != w || surf.height() != h {
            *surf = Surface::new(w, h);
        }
        let pm = surf.canvas();
        pm.fill(tiny_skia::Color::TRANSPARENT);
        let mut hits = vec![(macwin::paint_frame(pm, m, pw, ph, d, light, "Turbo al jugar", s.hover_close), -1)];
        let x0 = m + 18.0 * d;
        let cw = pw - 36.0 * d;
        let mut y = m + macwin::BAR_H * d + 12.0 * d;
        let lines = [
            "Qué pasa con cada app cuando empiezas a jugar. Frenar: sigue abierta pero gasta",
            "menos y le deja la memoria al juego. Normal: no se toca. Cerrar: se cierra sola.",
            "Al terminar el juego, las frenadas regresan normales.",
        ];
        for l in lines {
            text::draw(pm, Face::Regular, l, x0, y + 14.0 * d, 12.5 * d, th.dim);
            y += 18.0 * d;
        }
        y += 12.0 * d;
        let row_h = 46.0 * d;
        let foot = 30.0 * d;
        let rows_fit = ((m + ph - foot - y) / row_h).floor().max(1.0) as usize;
        s.scroll = s.scroll.min(s.rows.len().saturating_sub(rows_fit));
        if s.rows.is_empty() {
            text::draw(pm, Face::Regular, "No hay apps abiertas por ahora.", x0, y + 20.0 * d, 13.0 * d, th.dim);
        }
        let seg_w = 70.0 * d;
        for (i, row) in s.rows.iter().enumerate().skip(s.scroll).take(rows_fit) {
            let ry = y + (i - s.scroll) as f32 * row_h;
            let isz = 26.0 * d;
            if let Some(px) = &row.icon {
                render::draw_icon(pm, px, (x0, ry + (row_h - isz) / 2.0, isz, isz), 1.0);
            } else {
                render::fill_rounded(pm, (x0, ry + (row_h - isz) / 2.0, isz, isz), 6.0 * d, if light { [0, 0, 0, 20] } else { [255, 255, 255, 24] });
            }
            let name_w = cw - 44.0 * d - seg_w * 3.0 - 10.0 * d;
            let name = text::ellipsize(Face::Semibold, &row.name, 13.0 * d, name_w);
            if crate::gamemode::CANT_CLOSE.contains(&row.file.as_str()) {
                text::draw(pm, Face::Semibold, &name, x0 + 38.0 * d, ry + 20.0 * d, 13.0 * d, th.fg);
                text::draw(pm, Face::Regular, "Lo usan otras apps (WhatsApp...): solo se frena", x0 + 38.0 * d, ry + 36.0 * d, 10.5 * d, th.dim);
            } else {
                text::draw_mid(pm, Face::Semibold, &name, x0 + 38.0 * d, ry, row_h, 13.0 * d, th.fg);
            }
            let sx = x0 + cw - seg_w * 3.0;
            if row.locked {
                let t = "Siempre normal";
                let tw = text::measure(Face::Regular, t, 12.0 * d);
                text::draw_mid(pm, Face::Regular, t, x0 + cw - tw - 8.0 * d, ry, row_h, 12.0 * d, th.dim);
            } else {
                let no_close = crate::gamemode::CANT_CLOSE.contains(&row.file.as_str());
                let mut cur = s.choices.get(&row.file).copied().unwrap_or(Choice::Calm);
                if no_close && cur == Choice::Close {
                    cur = Choice::Calm;
                }
                let seg = (sx, ry + 9.0 * d, seg_w * 3.0, 28.0 * d);
                render::fill_rounded(pm, seg, 8.0 * d, if light { [0, 0, 0, 16] } else { [255, 255, 255, 20] });
                for (k, (label, c)) in OPTS.iter().enumerate() {
                    let r = (sx + seg_w * k as f32, seg.1, seg_w, seg.3);
                    let sel = cur == *c;
                    if sel {
                        let col = match c {
                            Choice::Calm => [10, 132, 255, 255],
                            Choice::Normal => [52, 199, 89, 255],
                            Choice::Close => [255, 69, 58, 255],
                        };
                        render::fill_rounded(pm, (r.0 + 2.0 * d, r.1 + 2.0 * d, r.2 - 4.0 * d, r.3 - 4.0 * d), 6.0 * d, col);
                    }
                    let lw = text::measure(Face::Regular, label, 12.0 * d);
                    let blocked = no_close && *c == Choice::Close;
                    let fg = if sel { [255, 255, 255, 255] } else if blocked { [th.dim[0], th.dim[1], th.dim[2], 90] } else { th.fg };
                    text::draw_mid(pm, Face::Regular, label, r.0 + (r.2 - lw) / 2.0, r.1, r.3, 12.0 * d, fg);
                    if !blocked {
                        hits.push((r, (i * 3 + k) as i32));
                    }
                }
            }
            render::fill_rect(pm, (x0, ry + row_h - 1.0, cw, 1.0), th.edge);
        }
        let more = if s.rows.len() > rows_fit { "Rueda del mouse para ver más. " } else { "" };
        let foot_t = format!("{}Los launchers, la música, las llamadas y tu teclado/mouse nunca se tocan.", more);
        text::draw(pm, Face::Regular, &foot_t, x0, m + ph - 12.0 * d, 11.0 * d, th.dim);
        s.hits = hits;
        surf.show(s.hwnd, s.pos.0, s.pos.1);
    });
}

fn pick(idx: usize) {
    let (row, opt) = (idx / 3, idx % 3);
    with(|s| {
        if let Some(r) = s.rows.get(row) {
            if OPTS[opt].1 == Choice::Close && crate::gamemode::CANT_CLOSE.contains(&r.file.as_str()) {
                return; // es parte de otras apps: no se puede cerrar
            }
            s.choices.insert(r.file.clone(), OPTS[opt].1);
            save(&s.choices);
        }
    });
    draw();
    // si estas jugando ahorita, se aplica ya
    crate::gamemode::apply_now();
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    match msg {
        WM_NCHITTEST => {
            let (sx, sy) = ui::lparam_xy(lp);
            let cap = with(|s| {
                let ctrls: Vec<R> = s.hits.iter().map(|h| h.0).collect();
                macwin::is_caption(s.pos, 14.0 * s.d, W * s.d, s.d, sx, sy, &ctrls)
            })
            .unwrap_or(false);
            if cap { HTCAPTION as isize } else { HTCLIENT as isize }
        }
        WM_MOVE => {
            let p = macwin::window_pos(hwnd);
            with(|s| s.pos = p);
            0
        }
        WM_MOUSEMOVE => {
            let (x, y) = ui::lparam_xy(lp);
            let ch = with(|s| {
                let hv = s.hits.first().map(|c| macwin::inside(c.0, x, y)).unwrap_or(false);
                let c = hv != s.hover_close;
                s.hover_close = hv;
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
            let hit = with(|s| s.hits.iter().find(|(r, _)| macwin::inside(*r, x, y)).map(|h| h.1)).flatten();
            match hit {
                Some(-1) => close(),
                Some(i) if i >= 0 => pick(i as usize),
                _ => {}
            }
            0
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp >> 16) & 0xFFFF) as i16;
            with(|s| {
                if delta > 0 {
                    s.scroll = s.scroll.saturating_sub(2);
                } else {
                    s.scroll += 2;
                }
            });
            draw();
            0
        }
        WM_KEYDOWN if wp == 0x1B => {
            close();
            0
        }
        WM_DPICHANGED => 0,
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
