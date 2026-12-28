// Monitor de Actividad, como en Mac: que apps gastan mas memoria o procesador, y "Forzar salida".
// Abajo, dos graficas como las del Administrador de tareas: procesador y memoria en los ultimos minutos.
// Solo mide mientras esta abierto (cerrado no gasta nada).

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};

use tiny_skia::Pixmap;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::procs::{self, Group, Sampler};
use crate::render::{self, Surface};
use crate::text::{self, Face};
use crate::{menu, shell, ui, util};

const TIMER_SAMPLE: usize = 1;
const TIMER_ICONS: usize = 2;

#[derive(Clone, Copy, PartialEq)]
enum Sort {
    Mem,
    Cpu,
}

struct Am {
    hwnd: HWND,
    open: bool,
    sampler: Sampler,
    groups: Vec<Group>,
    sort: Sort,
    sel: Option<String>,
    scroll: usize,
    icons: HashMap<String, Option<Pixmap>>,
    surface: Option<Surface>,
    pos: (i32, i32),
    size: (f32, f32),
    rows: Vec<((f32, f32, f32, f32), String)>,
    tabs: [(f32, f32, f32, f32); 2],
    kill_btn: (f32, f32, f32, f32),
    close_btn: (f32, f32, f32, f32),
    hover_lights: bool,
    margin: f32,
    cpu_hist: VecDeque<f32>, // 0..100
    mem_hist: VecDeque<f32>, // 0..100
    samples: u32,
}

/// cuantos puntos guarda cada grafica (uno cada 2 segundos: unos 2 minutos)
const HIST: usize = 60;

thread_local! {
    static AM: RefCell<Option<Am>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut Am) -> R) -> Option<R> {
    AM.with(|b| b.try_borrow_mut().ok().and_then(|mut b| b.as_mut().map(f)))
}

pub fn open() {
    if with(|a| a.open).unwrap_or(false) {
        if let Some(h) = with(|a| a.hwnd) {
            unsafe { SetForegroundWindow(h) };
        }
        return;
    }
    let hwnd = match with(|a| a.hwnd) {
        Some(h) => h,
        None => {
            let h = ui::layered_window("MacDockRustActivity", proc_, true);
            unsafe {
                // que no quede siempre encima de todo: es una ventana normal
                SetWindowPos(h, HWND_NOTOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
            AM.with(|b| {
                *b.borrow_mut() = Some(Am {
                    hwnd: h, open: false, sampler: Sampler::new(), groups: Vec::new(), sort: Sort::Mem, sel: None, scroll: 0, icons: HashMap::new(),
                    surface: None, pos: (0, 0), size: (0.0, 0.0), rows: Vec::new(), tabs: [(0.0, 0.0, 0.0, 0.0); 2], kill_btn: (0.0, 0.0, 0.0, 0.0),
                    close_btn: (0.0, 0.0, 0.0, 0.0), hover_lights: false, margin: 0.0,
                    cpu_hist: VecDeque::new(), mem_hist: VecDeque::new(), samples: 0,
                })
            });
            h
        }
    };
    let d = ui::dpi_of(hwnd);
    let mon = ui::cursor_monitor().rcWork;
    let (w, h) = (680.0 * d, 720.0 * d);
    with(|a| {
        a.open = true;
        a.size = (w, h);
        a.margin = 14.0 * d;
        a.pos = (mon.left + ((mon.right - mon.left) as f32 - w) as i32 / 2, mon.top + ((mon.bottom - mon.top) as f32 - h) as i32 / 2);
        a.sampler = Sampler::new();
        a.groups = a.sampler.sample();
        a.cpu_hist.clear();
        a.mem_hist.clear();
        a.samples = 0;
        record(a);
    });
    sort();
    draw();
    unsafe {
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        SetFocus(hwnd);
        SetTimer(hwnd, TIMER_SAMPLE, 2000, None);
    }
}

fn close() {
    if let Some(h) = with(|a| {
        a.open = false;
        a.surface = None;
        a.groups.clear();
        a.icons.clear();
        a.hwnd
    }) {
        unsafe {
            KillTimer(h, TIMER_SAMPLE);
            ShowWindow(h, SW_HIDE);
        }
    }
}

/// anota un punto en las graficas (el primero del procesador no cuenta: aun no hay con que comparar)
fn record(a: &mut Am) {
    let (used, total) = procs::memory();
    let mem = if total > 0 { used as f32 * 100.0 / total as f32 } else { 0.0 };
    a.mem_hist.push_back(mem);
    if a.samples > 0 {
        a.cpu_hist.push_back(a.sampler.cpu_total.clamp(0.0, 100.0));
    }
    a.samples += 1;
    while a.mem_hist.len() > HIST {
        a.mem_hist.pop_front();
    }
    while a.cpu_hist.len() > HIST {
        a.cpu_hist.pop_front();
    }
}

/// una grafica estilo Administrador de tareas: cuadricula, linea y relleno suave
fn graph(pm: &mut Pixmap, r: (f32, f32, f32, f32), hist: &VecDeque<f32>, col: [u8; 3], light: bool, d: f32) {
    let (x, y, w, h) = r;
    render::fill_rect(pm, r, if light { [col[0], col[1], col[2], 10] } else { [col[0], col[1], col[2], 16] });
    let grid = [col[0], col[1], col[2], if light { 40 } else { 50 }];
    for i in 1..4 {
        render::fill_rect(pm, (x, y + h * i as f32 / 4.0, w, 1.0), grid);
    }
    for i in 1..6 {
        render::fill_rect(pm, (x + w * i as f32 / 6.0, y, 1.0, h), grid);
    }
    let border = [col[0], col[1], col[2], 160];
    render::fill_rect(pm, (x, y, w, 1.0), border);
    render::fill_rect(pm, (x, y + h - 1.0, w, 1.0), border);
    render::fill_rect(pm, (x, y, 1.0, h), border);
    render::fill_rect(pm, (x + w - 1.0, y, 1.0, h), border);
    if hist.len() < 2 {
        return;
    }
    // los puntos mas nuevos a la derecha, como en Windows
    let step = w / (HIST - 1) as f32;
    let x_of = |i: usize| x + w - (hist.len() - 1 - i) as f32 * step;
    let y_of = |v: f32| y + h - 1.0 - (v / 100.0) * (h - 2.0);
    let mut line = tiny_skia::PathBuilder::new();
    let mut fill = tiny_skia::PathBuilder::new();
    fill.move_to(x_of(0), y + h - 1.0);
    for (i, v) in hist.iter().enumerate() {
        let (px, py) = (x_of(i), y_of(*v));
        if i == 0 {
            line.move_to(px, py);
        } else {
            line.line_to(px, py);
        }
        fill.line_to(px, py);
    }
    fill.line_to(x + w - 1.0, y + h - 1.0);
    fill.close();
    let mut paint = tiny_skia::Paint::default();
    paint.anti_alias = true;
    if let Some(p) = fill.finish() {
        paint.set_color_rgba8(col[0], col[1], col[2], if light { 50 } else { 70 });
        pm.fill_path(&p, &paint, tiny_skia::FillRule::Winding, tiny_skia::Transform::identity(), None);
    }
    if let Some(p) = line.finish() {
        paint.set_color_rgba8(col[0], col[1], col[2], 255);
        let st = tiny_skia::Stroke { width: 1.5 * d, line_join: tiny_skia::LineJoin::Round, ..tiny_skia::Stroke::default() };
        pm.stroke_path(&p, &paint, &st, tiny_skia::Transform::identity(), None);
    }
}

fn sort() {
    with(|a| match a.sort {
        Sort::Mem => a.groups.sort_by(|x, y| y.mem.cmp(&x.mem)),
        Sort::Cpu => a.groups.sort_by(|x, y| y.cpu.partial_cmp(&x.cpu).unwrap_or(std::cmp::Ordering::Equal).then(y.mem.cmp(&x.mem))),
    });
}

fn draw() {
    let missing = with(|a| {
        if !a.open {
            return false;
        }
        let d = ui::dpi_of(a.hwnd);
        let light = util::light_theme();
        let th = render::theme(light);
        let m = a.margin;
        let (pw, ph) = a.size;
        let (w, h) = ((pw + m * 2.0).ceil() as u32, (ph + m * 2.0).ceil() as u32);
        let surf = a.surface.get_or_insert_with(|| Surface::new(w, h));
        if surf.width() != w || surf.height() != h {
            *surf = Surface::new(w, h);
        }
        let pm = surf.canvas();
        pm.fill(tiny_skia::Color::TRANSPARENT);
        let win = (m, m, pw, ph);
        menu::shadow(pm, win, 12.0 * d, d);
        render::fill_rounded(pm, win, 12.0 * d, if light { [250, 250, 252, 255] } else { [30, 30, 34, 255] });
        render::stroke_rounded(pm, win, 12.0 * d, 1.0, th.edge);
        // barra de titulo
        let bar_h = 52.0 * d;
        render::fill_rect(pm, (m, m + bar_h, pw, 1.0), th.edge);
        render::traffic_lights(pm, m + 16.0 * d, m + (bar_h - 12.5 * d) / 2.0, d, true, a.hover_lights, light);
        a.close_btn = (m + 10.0 * d, m + 10.0 * d, 26.0 * d, bar_h - 20.0 * d);
        text::draw_mid(pm, Face::Semibold, "Monitor de Actividad", m + 90.0 * d, m, bar_h, 14.0 * d, th.fg);
        // pestañas Memoria / CPU
        let tw = 90.0 * d;
        let tx = m + pw / 2.0 - tw + 30.0 * d;
        let seg = (tx, m + 12.0 * d, tw * 2.0, bar_h - 24.0 * d);
        render::fill_rounded(pm, seg, 7.0 * d, if light { [0, 0, 0, 18] } else { [255, 255, 255, 22] });
        for (i, (label, s)) in [("Memoria", Sort::Mem), ("CPU", Sort::Cpu)].iter().enumerate() {
            let r = (tx + tw * i as f32, seg.1, tw, seg.3);
            if a.sort == *s {
                render::fill_rounded(pm, (r.0 + 2.0 * d, r.1 + 2.0 * d, r.2 - 4.0 * d, r.3 - 4.0 * d), 6.0 * d, if light { [255, 255, 255, 255] } else { [80, 80, 88, 255] });
            }
            let lw = text::measure(Face::Regular, label, 12.5 * d);
            text::draw_mid(pm, Face::Regular, label, r.0 + (tw - lw) / 2.0, r.1, r.3, 12.5 * d, th.fg);
            a.tabs[i] = r;
        }
        // boton forzar salida
        let sel = a.sel.as_ref().and_then(|k| a.groups.iter().find(|g| &g.key == k));
        let can_kill = sel.map(|g| !procs::is_critical(g)).unwrap_or(false);
        let kl = "Forzar salida";
        let kw = text::measure(Face::Regular, kl, 12.5 * d) + 24.0 * d;
        let kb = (m + pw - kw - 14.0 * d, m + 12.0 * d, kw, bar_h - 24.0 * d);
        render::fill_rounded(pm, kb, 7.0 * d, if can_kill { [255, 59, 48, 255] } else if light { [0, 0, 0, 18] } else { [255, 255, 255, 22] });
        text::draw_mid(pm, Face::Regular, kl, kb.0 + 12.0 * d, kb.1, kb.3, 12.5 * d, if can_kill { [255, 255, 255, 255] } else { th.dim });
        a.kill_btn = kb;

        // encabezados
        let hy = m + bar_h;
        let head_h = 28.0 * d;
        let col_mem = m + pw - 220.0 * d;
        let col_cpu = m + pw - 100.0 * d;
        text::draw_mid(pm, Face::Semibold, "Nombre", m + 16.0 * d, hy, head_h, 12.0 * d, th.dim);
        text::draw_mid(pm, Face::Semibold, "Memoria", col_mem, hy, head_h, 12.0 * d, if a.sort == Sort::Mem { th.fg } else { th.dim });
        text::draw_mid(pm, Face::Semibold, "% CPU", col_cpu, hy, head_h, 12.0 * d, if a.sort == Sort::Cpu { th.fg } else { th.dim });
        render::fill_rect(pm, (m, hy + head_h, pw, 1.0), th.edge);
        // filas
        let foot_h = 170.0 * d; // abajo van las graficas
        let row_h = 30.0 * d;
        let list_top = hy + head_h + 1.0;
        let visible = ((ph - bar_h - head_h - foot_h) / row_h).floor() as usize;
        let max_scroll = a.groups.len().saturating_sub(visible);
        a.scroll = a.scroll.min(max_scroll);
        let mut rows = Vec::new();
        let mut missing = false;
        for (i, g) in a.groups.iter().skip(a.scroll).take(visible).enumerate() {
            let y = list_top + i as f32 * row_h;
            let selected = a.sel.as_deref() == Some(g.key.as_str());
            if selected {
                render::fill_rect(pm, (m, y, pw, row_h), th.select);
            } else if i % 2 == 1 {
                render::fill_rect(pm, (m, y, pw, row_h), if light { [0, 0, 0, 8] } else { [255, 255, 255, 8] });
            }
            let fg = if selected { [255, 255, 255, 255] } else { th.fg };
            let isz = 18.0 * d;
            match a.icons.get(&g.path) {
                Some(Some(px)) => render::draw_icon(pm, px, (m + 14.0 * d, y + (row_h - isz) / 2.0, isz, isz), 1.0),
                Some(None) => {}
                None => {
                    if !g.path.is_empty() {
                        missing = true;
                    }
                }
            }
            let mut name = g.name.clone();
            if g.pids.len() > 1 {
                name = format!("{} ({})", name, g.pids.len());
            }
            let name = text::ellipsize(Face::Regular, &name, 13.0 * d, col_mem - m - 60.0 * d);
            text::draw_mid(pm, Face::Regular, &name, m + 42.0 * d, y, row_h, 13.0 * d, fg);
            text::draw_mid(pm, Face::Regular, &procs::fmt_bytes(g.mem), col_mem, y, row_h, 13.0 * d, fg);
            text::draw_mid(pm, Face::Regular, &format!("{:.1}", g.cpu), col_cpu, y, row_h, 13.0 * d, fg);
            rows.push(((m, y, pw, row_h), g.key.clone()));
        }
        a.rows = rows;
        // abajo: graficas de procesador y memoria
        let fy = m + ph - foot_h;
        render::fill_rect(pm, (m, fy, pw, 1.0), th.edge);
        let pad = 16.0 * d;
        let gw = (pw - pad * 3.0) / 2.0;
        let gy = fy + 40.0 * d;
        let gh = foot_h - 40.0 * d - pad;
        let cpu_col = [17, 125, 187]; // azul del Administrador de tareas
        let mem_col = [139, 18, 174]; // morado de la memoria
        let cpu_now = a.cpu_hist.back().copied().unwrap_or(a.sampler.cpu_total);
        let (used, total) = procs::memory();
        let cx = m + pad;
        let mx = m + pad * 2.0 + gw;
        text::draw(pm, Face::Semibold, "Procesador", cx, fy + 22.0 * d, 13.0 * d, th.fg);
        let cpu_t = format!("{:.0}%", cpu_now);
        let ctw = text::measure(Face::Semibold, &cpu_t, 13.0 * d);
        text::draw(pm, Face::Semibold, &cpu_t, cx + gw - ctw, fy + 22.0 * d, 13.0 * d, [cpu_col[0], cpu_col[1], cpu_col[2], 255]);
        text::draw(pm, Face::Regular, "Últimos 2 minutos", cx, fy + 36.0 * d, 10.5 * d, th.dim);
        text::draw(pm, Face::Semibold, "Memoria", mx, fy + 22.0 * d, 13.0 * d, th.fg);
        let mem_t = format!("{} de {}", procs::fmt_bytes(used), procs::fmt_bytes(total));
        let mtw = text::measure(Face::Semibold, &mem_t, 13.0 * d);
        text::draw(pm, Face::Semibold, &mem_t, mx + gw - mtw, fy + 22.0 * d, 13.0 * d, [mem_col[0], mem_col[1], mem_col[2], 255]);
        text::draw(pm, Face::Regular, "Últimos 2 minutos", mx, fy + 36.0 * d, 10.5 * d, th.dim);
        let light_cpu = if light { cpu_col } else { [76, 175, 255] };
        let light_mem = if light { mem_col } else { [196, 110, 230] };
        graph(pm, (cx, gy, gw, gh), &a.cpu_hist, light_cpu, light, d);
        graph(pm, (mx, gy, gw, gh), &a.mem_hist, light_mem, light, d);
        surf.show(a.hwnd, a.pos.0, a.pos.1);
        missing
    })
    .unwrap_or(false);
    if missing {
        if let Some(h) = with(|a| a.hwnd) {
            unsafe { SetTimer(h, TIMER_ICONS, 1, None) };
        }
    }
}

fn load_icons() {
    with(|a| {
        let todo: Vec<String> = a.groups.iter().skip(a.scroll).take(25).map(|g| g.path.clone()).filter(|p| !p.is_empty() && !a.icons.contains_key(p)).take(8).collect();
        for p in todo {
            let px = shell::image(&p, 32);
            a.icons.insert(p, px);
        }
    });
    draw();
}

fn inside(r: (f32, f32, f32, f32), x: f32, y: f32) -> bool {
    x >= r.0 && x <= r.0 + r.2 && y >= r.1 && y <= r.1 + r.3
}

fn force_quit() {
    let Some((g_name, pids, crit, hwnd)) = with(|a| {
        let g = a.groups.iter().find(|g| Some(&g.key) == a.sel.as_ref())?;
        Some((g.name.clone(), g.pids.clone(), procs::is_critical(g), a.hwnd))
    })
    .flatten() else { return };
    if crit {
        return;
    }
    if ui::confirm(hwnd, &format!("¿Forzar la salida de {}?\n\nSe cierra de golpe: lo que no hayas guardado en esa app se pierde.", g_name)) {
        procs::kill(&pids);
        with(|a| a.sel = None);
        let gs = with(|a| a.sampler.sample()).unwrap_or_default();
        with(|a| a.groups = gs);
        sort();
        draw();
    }
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    match msg {
        WM_NCHITTEST => {
            // arrastrar desde la barra de titulo (menos los botones)
            let (sx, sy) = ui::lparam_xy(lp);
            let r = with(|a| {
                let (x, y) = (sx - a.pos.0 as f32, sy - a.pos.1 as f32);
                let in_bar = y >= a.margin && y <= a.margin + 52.0 * ui::dpi_of(a.hwnd) && x >= a.margin && x <= a.margin + a.size.0;
                let on_ctrl = inside(a.close_btn, x, y) || a.tabs.iter().any(|t| inside(*t, x, y)) || inside(a.kill_btn, x, y);
                in_bar && !on_ctrl
            })
            .unwrap_or(false);
            if r { HTCAPTION as isize } else { HTCLIENT as isize }
        }
        WM_MOVE => {
            // la ventana se movio arrastrando: recordar donde quedo
            let mut rc = std::mem::zeroed();
            GetWindowRect(hwnd, &mut rc);
            with(|a| a.pos = (rc.left, rc.top));
            0
        }
        WM_MOUSEMOVE => {
            let (x, y) = ui::lparam_xy(lp);
            let ch = with(|a| {
                let h = inside(a.close_btn, x, y);
                let c = h != a.hover_lights;
                a.hover_lights = h;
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
            enum Act { Close, Tab(Sort), Kill, Row(String), Nothing }
            let act = with(|a| {
                if inside(a.close_btn, x, y) { return Act::Close; }
                if inside(a.tabs[0], x, y) { return Act::Tab(Sort::Mem); }
                if inside(a.tabs[1], x, y) { return Act::Tab(Sort::Cpu); }
                if inside(a.kill_btn, x, y) { return Act::Kill; }
                a.rows.iter().find(|(r, _)| inside(*r, x, y)).map(|(_, k)| Act::Row(k.clone())).unwrap_or(Act::Nothing)
            })
            .unwrap_or(Act::Nothing);
            match act {
                Act::Close => close(),
                Act::Tab(s) => {
                    with(|a| a.sort = s);
                    sort();
                    draw();
                }
                Act::Kill => force_quit(),
                Act::Row(k) => {
                    with(|a| a.sel = Some(k));
                    draw();
                }
                Act::Nothing => {}
            }
            0
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp >> 16) & 0xFFFF) as i16 as i32;
            with(|a| {
                if delta > 0 {
                    a.scroll = a.scroll.saturating_sub(3);
                } else {
                    a.scroll += 3;
                }
            });
            draw();
            0
        }
        WM_KEYDOWN => {
            match wp as u32 {
                0x1B => close(),
                0x2E => force_quit(), // Supr
                _ => {}
            }
            0
        }
        WM_TIMER => {
            match wp {
                TIMER_SAMPLE => {
                    let gs = with(|a| a.sampler.sample()).unwrap_or_default();
                    with(|a| {
                        a.groups = gs;
                        record(a);
                    });
                    sort();
                    draw();
                }
                TIMER_ICONS => {
                    KillTimer(hwnd, TIMER_ICONS);
                    load_icons();
                }
                _ => {}
            }
            0
        }
        WM_DPICHANGED => 0, // otra escala de pantalla: el dibujo ya va al tamaño correcto
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
