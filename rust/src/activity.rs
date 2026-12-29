// Monitor de Actividad, como en Mac: que apps gastan mas memoria o procesador, y "Forzar salida".
// Abajo, dos donas que se mueven cada segundo: cuanto procesador y cuanta memoria se usan ahorita.
// Cada app de la lista trae una barra para ver de un vistazo cual gasta mas.
// Solo mide mientras esta abierto (cerrado no gasta nada).

use std::cell::RefCell;
use std::collections::HashMap;

use tiny_skia::Pixmap;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::procs::{self, Group, Sampler};
use crate::render::{self, Surface};
use crate::text::{self, Face};
use crate::ui::MenuItem;
use crate::{menu, shell, ui, util};

const TIMER_SAMPLE: usize = 1;
const TIMER_ICONS: usize = 2;
const TIMER_FAST: usize = 3; // donas: cada segundo
const TIMER_ANIM: usize = 4; // la dona se mueve suave hasta el valor nuevo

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
    quit_btn: (f32, f32, f32, f32), // "Cerrar app": como darle a la X (pregunta si hay algo sin guardar)
    close_btn: (f32, f32, f32, f32),
    hover_lights: bool,
    margin: f32,
    sys_last: Option<(u64, u64)>, // (ocupado, total) del procesador
    cpu: f32,       // 0..100 ahorita
    mem: f32,       // 0..100 ahorita
    cpu_shown: f32, // lo que dibuja la dona (va alcanzando a cpu)
    mem_shown: f32,
}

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
                    surface: None, pos: (0, 0), size: (0.0, 0.0), rows: Vec::new(), tabs: [(0.0, 0.0, 0.0, 0.0); 2], kill_btn: (0.0, 0.0, 0.0, 0.0), quit_btn: (0.0, 0.0, 0.0, 0.0),
                    close_btn: (0.0, 0.0, 0.0, 0.0), hover_lights: false, margin: 0.0,
                    sys_last: None, cpu: 0.0, mem: 0.0, cpu_shown: 0.0, mem_shown: 0.0,
                })
            });
            h
        }
    };
    let d = ui::dpi_of(hwnd);
    let mon = ui::cursor_monitor().rcWork;
    let (w, h) = (680.0 * d, 700.0 * d);
    with(|a| {
        a.open = true;
        a.size = (w, h);
        a.margin = 14.0 * d;
        a.pos = (mon.left + ((mon.right - mon.left) as f32 - w) as i32 / 2, mon.top + ((mon.bottom - mon.top) as f32 - h) as i32 / 2);
        a.sampler = Sampler::new();
        a.groups = a.sampler.sample();
        a.sys_last = None;
        measure(a);
        a.cpu = a.sampler.cpu_total;
        a.cpu_shown = a.cpu;
        a.mem_shown = a.mem;
    });
    sort();
    draw();
    unsafe {
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        SetFocus(hwnd);
        SetTimer(hwnd, TIMER_SAMPLE, 2000, None);
        SetTimer(hwnd, TIMER_FAST, 1000, None);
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
            KillTimer(h, TIMER_FAST);
            KillTimer(h, TIMER_ANIM);
            ShowWindow(h, SW_HIDE);
        }
    }
}

fn ft(f: windows_sys::Win32::Foundation::FILETIME) -> u64 {
    ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64
}

/// procesador y memoria de toda la compu (barato: se puede cada segundo)
fn measure(a: &mut Am) {
    let (used, total) = procs::memory();
    a.mem = if total > 0 { used as f32 * 100.0 / total as f32 } else { 0.0 };
    unsafe {
        let (mut idle, mut kern, mut user) = (std::mem::zeroed(), std::mem::zeroed(), std::mem::zeroed());
        if windows_sys::Win32::System::Threading::GetSystemTimes(&mut idle, &mut kern, &mut user) != 0 {
            let total = ft(kern) + ft(user);
            let busy = total - ft(idle);
            if let Some((b0, t0)) = a.sys_last {
                let dt = total.saturating_sub(t0);
                if dt > 0 {
                    a.cpu = (busy.saturating_sub(b0) as f32 / dt as f32 * 100.0).clamp(0.0, 100.0);
                }
            }
            a.sys_last = Some((busy, total));
        }
    }
}

/// color segun que tan ocupado: verde, amarillo, rojo
fn level_color(v: f32) -> [u8; 4] {
    if v < 60.0 {
        [52, 199, 89, 255]
    } else if v < 85.0 {
        [255, 179, 0, 255]
    } else {
        [255, 69, 58, 255]
    }
}

/// un arco (para las donas): de `from` a `to` en fracciones de vuelta, empezando arriba
fn arc(cx: f32, cy: f32, r: f32, from: f32, to: f32) -> Option<tiny_skia::Path> {
    let mut pb = tiny_skia::PathBuilder::new();
    let steps = ((to - from).abs() * 96.0).ceil().max(2.0) as usize;
    for i in 0..=steps {
        let t = from + (to - from) * i as f32 / steps as f32;
        let ang = t * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
        let (x, y) = (cx + r * ang.cos(), cy + r * ang.sin());
        if i == 0 {
            pb.move_to(x, y);
        } else {
            pb.line_to(x, y);
        }
    }
    pb.finish()
}

/// dona: aro gris de fondo y la parte usada en color, con el porcentaje en medio
fn donut(pm: &mut Pixmap, cx: f32, cy: f32, r: f32, v: f32, track: [u8; 4], fg: [u8; 4], d: f32) {
    let w = 12.0 * d;
    let mut paint = tiny_skia::Paint::default();
    paint.anti_alias = true;
    let st = tiny_skia::Stroke { width: w, line_cap: tiny_skia::LineCap::Round, ..tiny_skia::Stroke::default() };
    if let Some(p) = arc(cx, cy, r, 0.0, 1.0) {
        paint.set_color_rgba8(track[0], track[1], track[2], track[3]);
        pm.stroke_path(&p, &paint, &tiny_skia::Stroke { line_cap: tiny_skia::LineCap::Butt, ..st.clone() }, tiny_skia::Transform::identity(), None);
    }
    let frac = (v / 100.0).clamp(0.0, 1.0);
    if frac > 0.004 {
        if let Some(p) = arc(cx, cy, r, 0.0, frac) {
            let c = level_color(v);
            paint.set_color_rgba8(c[0], c[1], c[2], c[3]);
            pm.stroke_path(&p, &paint, &st, tiny_skia::Transform::identity(), None);
        }
    }
    let t = format!("{:.0}%", v);
    let fs = 22.0 * d;
    let tw = text::measure(Face::Semibold, &t, fs);
    text::draw_mid(pm, Face::Semibold, &t, cx - tw / 2.0, cy - r, r * 2.0, fs, fg);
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
        let ql = "Cerrar app";
        let qw = text::measure(Face::Regular, ql, 12.5 * d) + 24.0 * d;
        let qb = (kb.0 - qw - 8.0 * d, kb.1, qw, kb.3);
        render::fill_rounded(pm, qb, 7.0 * d, if can_kill { th.select } else if light { [0, 0, 0, 18] } else { [255, 255, 255, 22] });
        text::draw_mid(pm, Face::Regular, ql, qb.0 + 12.0 * d, qb.1, qb.3, 12.5 * d, if can_kill { [255, 255, 255, 255] } else { th.dim });
        a.quit_btn = qb;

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
        let foot_h = 150.0 * d; // abajo van las donas
        let row_h = 30.0 * d;
        let list_top = hy + head_h + 1.0;
        let visible = ((ph - bar_h - head_h - foot_h) / row_h).floor() as usize;
        let max_scroll = a.groups.len().saturating_sub(visible);
        a.scroll = a.scroll.min(max_scroll);
        let mut rows = Vec::new();
        let mut missing = false;
        // barras: la app que mas gasta llena la barra; las demas, en proporcion
        let top_mem = a.groups.iter().map(|g| g.mem).max().unwrap_or(1).max(1) as f32;
        let top_cpu = a.groups.iter().map(|g| g.cpu).fold(0.0f32, f32::max).max(1.0);
        let bar_x = col_mem - 150.0 * d;
        let bar_w = 130.0 * d;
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
            let name = text::ellipsize(Face::Regular, &name, 13.0 * d, bar_x - m - 52.0 * d);
            let frac = match a.sort {
                Sort::Mem => g.mem as f32 / top_mem,
                Sort::Cpu => g.cpu / top_cpu,
            }
            .clamp(0.0, 1.0);
            let bh = 8.0 * d;
            let by = y + (row_h - bh) / 2.0;
            render::fill_rounded(pm, (bar_x, by, bar_w, bh), bh / 2.0, if selected { [255, 255, 255, 50] } else if light { [0, 0, 0, 16] } else { [255, 255, 255, 18] });
            if frac > 0.01 {
                let col = if selected { [255, 255, 255, 230] } else if a.sort == Sort::Mem { [175, 82, 222, 255] } else { [10, 132, 255, 255] };
                render::fill_rounded(pm, (bar_x, by, (bar_w * frac).max(bh), bh), bh / 2.0, col);
            }
            text::draw_mid(pm, Face::Regular, &name, m + 42.0 * d, y, row_h, 13.0 * d, fg);
            text::draw_mid(pm, Face::Regular, &procs::fmt_bytes(g.mem), col_mem, y, row_h, 13.0 * d, fg);
            text::draw_mid(pm, Face::Regular, &format!("{:.1}", g.cpu), col_cpu, y, row_h, 13.0 * d, fg);
            rows.push(((m, y, pw, row_h), g.key.clone()));
        }
        a.rows = rows;
        // abajo: donas de procesador y memoria
        let fy = m + ph - foot_h;
        render::fill_rect(pm, (m, fy, pw, 1.0), th.edge);
        let (used, total) = procs::memory();
        let half = pw / 2.0;
        let r = 46.0 * d;
        let track = if light { [0, 0, 0, 22] } else { [255, 255, 255, 26] };
        let cy = fy + foot_h / 2.0;
        // procesador
        let cx = m + 28.0 * d + r;
        donut(pm, cx, cy, r, a.cpu_shown, track, th.fg, d);
        let tx = cx + r + 24.0 * d;
        text::draw(pm, Face::Semibold, "Procesador", tx, cy - 14.0 * d, 15.0 * d, th.fg);
        let cpu_word = if a.cpu < 30.0 { "Tranquilo" } else if a.cpu < 70.0 { "Trabajando" } else { "Muy ocupado" };
        text::draw(pm, Face::Regular, cpu_word, tx, cy + 8.0 * d, 12.5 * d, level_color(a.cpu));
        // memoria
        render::fill_rect(pm, (m + half, fy + 20.0 * d, 1.0, foot_h - 40.0 * d), th.edge);
        let mx = m + half + 28.0 * d + r;
        donut(pm, mx, cy, r, a.mem_shown, track, th.fg, d);
        let tx = mx + r + 24.0 * d;
        text::draw(pm, Face::Semibold, "Memoria", tx, cy - 14.0 * d, 15.0 * d, th.fg);
        let tmax = m + pw - tx - 12.0 * d;
        let l1 = format!("{} de {}", procs::fmt_bytes(used), procs::fmt_bytes(total));
        text::draw(pm, Face::Regular, &text::ellipsize(Face::Regular, &l1, 12.0 * d, tmax), tx, cy + 8.0 * d, 12.0 * d, th.dim);
        // resumen: lo que usan tus apps y lo que usa Windows (lo demas que esta ocupado)
        let apps: u64 = a.groups.iter().filter(|g| !procs::is_critical(g)).map(|g| g.mem).sum::<u64>().min(used);
        let l2 = format!("Apps {} · Windows {}", procs::fmt_bytes(apps), procs::fmt_bytes(used.saturating_sub(apps)));
        text::draw(pm, Face::Regular, &text::ellipsize(Face::Regular, &l2, 12.0 * d, tmax), tx, cy + 25.0 * d, 12.0 * d, th.dim);
        // presion de memoria, en palabras
        let phrase = if a.mem < 70.0 { "Va bien" } else if a.mem < 85.0 { "Se está llenando" } else { "Está llena: cierra algo" };
        text::draw(pm, Face::Semibold, phrase, tx, cy + 43.0 * d, 12.0 * d, level_color(a.mem));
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

/// cada proceso de la app elegida (nombre, numero y memoria), con Cerrar y Forzar ahi mismo
fn show_processes(hwnd: HWND) {
    let Some((name, pids, crit)) = with(|a| {
        let g = a.groups.iter().find(|g| Some(&g.key) == a.sel.as_ref())?;
        Some((g.name.clone(), g.pids.clone(), procs::is_critical(g)))
    })
    .flatten() else { return };
    let mut rows: Vec<(u64, String)> = pids
        .iter()
        .map(|&p| {
            let file = std::path::Path::new(&util::process_path(p)).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| "?".into());
            let m = procs::pid_mem(p);
            (m, format!("{}  ·  {}  ·  {}", file, p, procs::fmt_bytes(m)))
        })
        .collect();
    rows.sort_by(|a, b| b.0.cmp(&a.0));
    rows.truncate(25);
    let title = format!("{} ({} procesos)", name, pids.len());
    let mut items: Vec<MenuItem> = vec![MenuItem::Disabled(&title), MenuItem::Sep];
    for (_, r) in &rows {
        items.push(MenuItem::Disabled(r.as_str()));
    }
    if !crit {
        items.push(MenuItem::Sep);
        items.push(MenuItem::Item(1, "Cerrar app"));
        items.push(MenuItem::Item(2, "Forzar salida…"));
    }
    let (x, y) = ui::cursor();
    match ui::popup(hwnd, &items, x, y, true) {
        1 => quit_app(),
        2 => force_quit(),
        _ => {}
    }
}

/// cerrar la app con calma: se le pide a cada ventana que se cierre (si hay algo sin guardar, la app pregunta)
fn quit_app() {
    let Some((pids, crit)) = with(|a| {
        let g = a.groups.iter().find(|g| Some(&g.key) == a.sel.as_ref())?;
        Some((g.pids.clone(), procs::is_critical(g)))
    })
    .flatten() else { return };
    if crit {
        return;
    }
    let set: std::collections::HashSet<u32> = pids.into_iter().collect();
    for w in crate::winlist::app_windows_all() {
        if set.contains(&util::window_pid(w.hwnd)) {
            unsafe { PostMessageW(w.hwnd, WM_CLOSE, 0, 0) };
        }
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
                let on_ctrl = inside(a.close_btn, x, y) || a.tabs.iter().any(|t| inside(*t, x, y)) || inside(a.kill_btn, x, y) || inside(a.quit_btn, x, y);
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
            enum Act { Close, Tab(Sort), Kill, Quit, Row(String), Nothing }
            let act = with(|a| {
                if inside(a.close_btn, x, y) { return Act::Close; }
                if inside(a.tabs[0], x, y) { return Act::Tab(Sort::Mem); }
                if inside(a.tabs[1], x, y) { return Act::Tab(Sort::Cpu); }
                if inside(a.kill_btn, x, y) { return Act::Kill; }
                if inside(a.quit_btn, x, y) { return Act::Quit; }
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
                Act::Quit => quit_app(),
                Act::Row(k) => {
                    // clic en la que ya estaba elegida: se ven sus procesos
                    let again = with(|a| a.sel.as_deref() == Some(k.as_str())).unwrap_or(false);
                    with(|a| a.sel = Some(k));
                    draw();
                    if again {
                        show_processes(hwnd);
                    }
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
                    with(|a| a.groups = gs);
                    sort();
                    draw();
                }
                TIMER_FAST => {
                    if util::animations() {
                        with(|a| measure(a));
                        SetTimer(hwnd, TIMER_ANIM, 16, None);
                    } else {
                        // sin animacion: un solo dibujo por segundo
                        with(|a| {
                            measure(a);
                            a.cpu_shown = a.cpu;
                            a.mem_shown = a.mem;
                        });
                        draw();
                    }
                }
                TIMER_ANIM => {
                    // la dona se acerca al valor nuevo poco a poco (un cuarto de segundo mas o menos)
                    let done = with(|a| {
                        a.cpu_shown += (a.cpu - a.cpu_shown) * 0.3;
                        a.mem_shown += (a.mem - a.mem_shown) * 0.3;
                        let fin = (a.cpu - a.cpu_shown).abs() < 0.3 && (a.mem - a.mem_shown).abs() < 0.3;
                        if fin {
                            a.cpu_shown = a.cpu;
                            a.mem_shown = a.mem;
                        }
                        fin
                    })
                    .unwrap_or(true);
                    if done {
                        KillTimer(hwnd, TIMER_ANIM);
                    }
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
