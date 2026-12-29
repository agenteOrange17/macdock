// Optimizar la compu: apps que abren con Windows (prender/apagar), archivos temporales, disco, memoria
// y cuanto lleva encendida. Ademas, en segundo plano (si los dejas prendidos):
//  - aviso cuando una app se queda gastando mucho procesador (no la que estas usando, ni juegos)
//  - limpieza semanal de archivos temporales viejos

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::banner::{self, OnClick};
use crate::macwin::{self, R};
use crate::procs::{self, Sampler};
use crate::render::{self, Surface};
use crate::text::{self, Face};
use crate::{ui, util, winlist};

const WM_TEMP_SIZE: u32 = WM_APP + 40;
const WM_CLEANED: u32 = WM_APP + 41;
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const APPROVED_RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const APPROVED_FOLDER: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\StartupFolder";

// ---------- apps al iniciar ----------

#[derive(Clone)]
struct StartupApp {
    name: String,
    approved_key: &'static str,
    value: String, // nombre en StartupApproved
    machine: bool, // de todo el equipo: solo se muestra (cambiarla necesita permisos de administrador)
    on: bool,
}

fn approved_on(machine: bool, key: &str, name: &str) -> bool {
    // primer byte impar = apagada
    util::reg_get_binary(machine, key, name).map(|b| b.first().map(|x| x % 2 == 0).unwrap_or(true)).unwrap_or(true)
}

fn startup_apps() -> Vec<StartupApp> {
    let mut v = Vec::new();
    for (name, _) in util::reg_string_values(false, RUN) {
        let on = approved_on(false, APPROVED_RUN, &name);
        v.push(StartupApp { name: name.clone(), approved_key: APPROVED_RUN, value: name, machine: false, on });
    }
    for key in [RUN, r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run"] {
        for (name, _) in util::reg_string_values(true, key) {
            let on = approved_on(true, APPROVED_RUN, &name);
            v.push(StartupApp { name: name.clone(), approved_key: APPROVED_RUN, value: name, machine: true, on });
        }
    }
    if let Ok(ad) = std::env::var("APPDATA") {
        let dir = Path::new(&ad).join(r"Microsoft\Windows\Start Menu\Programs\Startup");
        if let Ok(rd) = std::fs::read_dir(dir) {
            for e in rd.flatten() {
                let file = e.file_name().to_string_lossy().into_owned();
                if file.eq_ignore_ascii_case("desktop.ini") {
                    continue;
                }
                let name = Path::new(&file).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or(file.clone());
                let on = approved_on(false, APPROVED_FOLDER, &file);
                v.push(StartupApp { name, approved_key: APPROVED_FOLDER, value: file, machine: false, on });
            }
        }
    }
    v.sort_by_key(|a| (a.machine, a.name.to_lowercase()));
    v
}

fn set_startup(a: &StartupApp, on: bool) {
    if a.machine {
        return;
    }
    let mut data = vec![if on { 2u8 } else { 3u8 }, 0, 0, 0];
    // las apagadas llevan la hora (como lo hace Windows)
    let t = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();
    let ft: u64 = if on { 0 } else { (t.as_secs() + 11_644_473_600) * 10_000_000 };
    data.extend_from_slice(&ft.to_le_bytes());
    util::reg_set_binary(a.approved_key, &a.value, &data);
}

/// cuantas apps se abren solas al prender (para las recomendaciones de "Tu equipo")
pub fn startup_on_count() -> usize {
    startup_apps().iter().filter(|a| a.on).count()
}

// ---------- archivos temporales ----------

fn temp_dirs() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    if let Ok(t) = std::env::var("TEMP") {
        v.push(PathBuf::from(t));
    }
    if let Ok(l) = std::env::var("LOCALAPPDATA") {
        let p = Path::new(&l).join("Temp");
        if !v.iter().any(|x| x.to_string_lossy().eq_ignore_ascii_case(&p.to_string_lossy())) {
            v.push(p);
        }
    }
    v
}

fn dir_size(p: &Path, depth: u32) -> u64 {
    let Ok(rd) = std::fs::read_dir(p) else { return 0 };
    let mut total = 0;
    for e in rd.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_file() {
            total += e.metadata().map(|m| m.len()).unwrap_or(0);
        } else if ft.is_dir() && !ft.is_symlink() && depth < 12 {
            total += dir_size(&e.path(), depth + 1);
        }
    }
    total
}

/// borra archivos con mas de `days` dias sin tocarse; los que estan en uso se saltan. Devuelve bytes liberados.
fn clean_dir(p: &Path, older: Duration, depth: u32) -> u64 {
    let Ok(rd) = std::fs::read_dir(p) else { return 0 };
    let mut freed = 0;
    for e in rd.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        let path = e.path();
        if ft.is_file() {
            let Ok(md) = e.metadata() else { continue };
            let old = md.modified().ok().and_then(|m| m.elapsed().ok()).map(|a| a > older).unwrap_or(false);
            if old && std::fs::remove_file(&path).is_ok() {
                freed += md.len();
            }
        } else if ft.is_dir() && !ft.is_symlink() && depth < 12 {
            freed += clean_dir(&path, older, depth + 1);
            let _ = std::fs::remove_dir(&path); // solo se borra si quedo vacia
        }
    }
    freed
}

/// cuanto ocupan los temporales
pub fn temp_size() -> u64 {
    temp_dirs().iter().map(|d| dir_size(d, 0)).sum()
}

fn clean_temp(older: Duration) -> u64 {
    temp_dirs().iter().map(|d| clean_dir(d, older, 0)).sum()
}

pub fn disk_c() -> (u64, u64) {
    unsafe {
        let (mut free, mut total, mut tf) = (0u64, 0u64, 0u64);
        if GetDiskFreeSpaceExW(util::wide("C:\\").as_ptr(), &mut free, &mut total, &mut tf) != 0 {
            (free, total)
        } else {
            (0, 0)
        }
    }
}

// ---------- ventana ----------

#[derive(Clone, Copy, PartialEq)]
enum Hit {
    Close,
    Recheck,
    Startup(usize),
    Clean,
    Storage,
    Activity,
    Restart,
    HogAlerts,
    WeeklyClean,
    Services,
}

struct Op {
    hwnd: HWND,
    open: bool,
    pos: (i32, i32),
    apps: Vec<StartupApp>,
    temp: Option<u64>,
    cleaning: bool,
    scroll: usize,
    hits: Vec<(R, Hit)>,
    hover_close: bool,
    surface: Option<Surface>,
    d: f32,
}

thread_local! {
    static OP: RefCell<Option<Op>> = const { RefCell::new(None) };
    static WATCH: RefCell<Watch> = RefCell::new(Watch { sampler: None, counts: HashMap::new(), alerted: HashMap::new(), last_clean_check: None });
}

fn with<R2>(f: impl FnOnce(&mut Op) -> R2) -> Option<R2> {
    OP.with(|b| b.try_borrow_mut().ok().and_then(|mut b| b.as_mut().map(f)))
}

const W: f32 = 620.0;
const H: f32 = 690.0;

pub fn open() {
    if with(|o| o.open).unwrap_or(false) {
        if let Some(h) = with(|o| o.hwnd) {
            unsafe { SetForegroundWindow(h) };
        }
        return;
    }
    let hwnd = match with(|o| o.hwnd) {
        Some(h) => h,
        None => {
            let h = ui::layered_window("MacDockRustOptimize", proc_, true);
            macwin::not_topmost(h);
            OP.with(|b| {
                *b.borrow_mut() = Some(Op {
                    hwnd: h, open: false, pos: (0, 0), apps: Vec::new(), temp: None, cleaning: false, scroll: 0, hits: Vec::new(),
                    hover_close: false, surface: None, d: 1.0,
                })
            });
            h
        }
    };
    let mon = ui::cursor_monitor().rcWork;
    let d = ui::dpi_of_monitor(&mon);
    with(|o| {
        o.open = true;
        o.d = d;
        o.pos = (mon.left + ((mon.right - mon.left) as f32 - W * d) as i32 / 2, mon.top + ((mon.bottom - mon.top) as f32 - H * d) as i32 / 2);
    });
    recheck();
    unsafe {
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        SetFocus(hwnd);
    }
}

fn recheck() {
    let apps = startup_apps();
    let h = with(|o| {
        o.apps = apps;
        o.temp = None;
        o.hwnd
    });
    // medir los temporales puede tardar: en otro hilo
    if let Some(h) = h {
        let hu = h as usize;
        std::thread::spawn(move || {
            let size: u64 = temp_dirs().iter().map(|d| dir_size(d, 0)).sum();
            let mb = (size / (1024 * 1024)) as usize;
            unsafe { PostMessageW(hu as HWND, WM_TEMP_SIZE, mb + 1, 0) };
        });
    }
    draw();
}

fn close() {
    if let Some(h) = with(|o| {
        o.open = false;
        o.surface = None;
        o.hwnd
    }) {
        unsafe { ShowWindow(h, SW_HIDE) };
    }
}

fn card(pm: &mut tiny_skia::Pixmap, r: R, d: f32, light: bool) {
    render::fill_rounded(pm, r, 12.0 * d, if light { [0, 0, 0, 10] } else { [255, 255, 255, 14] });
}

fn draw() {
    with(|o| {
        if !o.open {
            return;
        }
        let d = o.d;
        let light = util::light_theme();
        let th = render::theme(light);
        let m = 14.0 * d;
        let (pw, ph) = (W * d, H * d);
        let (w, h) = ((pw + m * 2.0).ceil() as u32, (ph + m * 2.0).ceil() as u32);
        let surf = o.surface.get_or_insert_with(|| Surface::new(w, h));
        if surf.width() != w || surf.height() != h {
            *surf = Surface::new(w, h);
        }
        let pm = surf.canvas();
        pm.fill(tiny_skia::Color::TRANSPARENT);
        let mut hits = Vec::new();
        let close_r = macwin::paint_frame(pm, m, pw, ph, d, light, "Optimizar", o.hover_close);
        hits.push((close_r, Hit::Close));
        // botones de arriba, de derecha a izquierda, cada uno medido para que no se encimen
        let rb = macwin::button_right(pm, m + pw - 14.0 * d, m + 12.0 * d, "Revisar otra vez", d, false, light);
        hits.push((rb, Hit::Recheck));
        let sb = macwin::button_right(pm, rb.0 - 8.0 * d, m + 12.0 * d, "Servicios de Windows…", d, true, light);
        hits.push((sb, Hit::Services));

        let x0 = m + 16.0 * d;
        let cw = pw - 32.0 * d;
        let mut y = m + macwin::BAR_H * d + 14.0 * d;
        let fs = 13.0 * d;

        // apps al iniciar
        let on_count = o.apps.iter().filter(|a| a.on).count();
        let list_rows = 6usize;
        let row_h = 30.0 * d;
        let head = 54.0 * d;
        let ch = head + row_h * list_rows as f32 + 14.0 * d;
        card(pm, (x0, y, cw, ch), d, light);
        // titulo arriba y el consejo abajo (en la misma linea se encimaban)
        let title = format!("Apps que abren con Windows: {} prendidas", on_count);
        text::draw(pm, Face::Semibold, &title, x0 + 14.0 * d, y + 24.0 * d, 14.0 * d, th.fg);
        let tip = if on_count > 8 { "Son muchas: apaga las que no uses al prender la compu" } else { "Apaga las que no necesites al prender" };
        text::draw(pm, Face::Regular, tip, x0 + 14.0 * d, y + 42.0 * d, 11.5 * d, if on_count > 8 { [255, 149, 0, 255] } else { th.dim });
        let max_scroll = o.apps.len().saturating_sub(list_rows);
        o.scroll = o.scroll.min(max_scroll);
        for (i, a) in o.apps.iter().enumerate().skip(o.scroll).take(list_rows) {
            let ry = y + head + (i - o.scroll) as f32 * row_h;
            let label = text::ellipsize(Face::Regular, &a.name, fs, cw - 200.0 * d);
            text::draw_mid(pm, Face::Regular, &label, x0 + 14.0 * d, ry, row_h, fs, th.fg);
            if a.machine {
                let note = if a.on { "de todo el equipo · prendida" } else { "de todo el equipo · apagada" };
                let nw = text::measure(Face::Regular, note, 11.5 * d);
                text::draw_mid(pm, Face::Regular, note, x0 + cw - nw - 14.0 * d, ry, row_h, 11.5 * d, th.dim);
            } else {
                let sr = macwin::switch(pm, x0 + cw - 52.0 * d, ry + 4.0 * d, a.on, d, light);
                hits.push((sr, Hit::Startup(i)));
            }
        }
        if o.apps.is_empty() {
            text::draw_mid(pm, Face::Regular, "Ninguna app abre sola. ¡Bien!", x0 + 14.0 * d, y + head, row_h, fs, th.dim);
        } else if max_scroll > 0 {
            let more = "(rueda del mouse para ver más)";
            let mw = text::measure(Face::Regular, more, 11.0 * d);
            text::draw(pm, Face::Regular, more, x0 + cw - mw - 14.0 * d, y + ch - 6.0 * d, 11.0 * d, th.dim);
        }
        y += ch + 10.0 * d;

        // fila de datos con boton
        let info_row = |pm: &mut tiny_skia::Pixmap, y: &mut f32, title: &str, sub: &str, warn: bool, btn: Option<(&str, Hit)>, hits: &mut Vec<(R, Hit)>| {
            let r = (x0, *y, cw, 58.0 * d);
            card(pm, r, d, light);
            text::draw(pm, Face::Semibold, title, x0 + 14.0 * d, *y + 25.0 * d, 14.0 * d, if warn { [255, 149, 0, 255] } else { th.fg });
            text::draw(pm, Face::Regular, sub, x0 + 14.0 * d, *y + 44.0 * d, 12.0 * d, th.dim);
            if let Some((label, hit)) = btn {
                let b = macwin::button_right(pm, x0 + cw - 14.0 * d, *y + 15.0 * d, label, d, warn, light);
                hits.push((b, hit));
            }
            *y += 58.0 * d + 10.0 * d;
        };

        let temp_txt = match (o.cleaning, o.temp) {
            (true, _) => "Limpiando…".to_string(),
            (_, None) => "Midiendo…".to_string(),
            (_, Some(mb)) => format!("{}", if mb >= 1024 { format!("{:.1} GB", mb as f64 / 1024.0) } else { format!("{} MB", mb) }),
        };
        let temp_warn = o.temp.map(|mb| mb > 1024).unwrap_or(false);
        info_row(pm, &mut y, &format!("Archivos temporales: {}", temp_txt), "Basura que dejan las apps al instalar y abrir cosas", temp_warn, if o.cleaning { None } else { Some(("Limpiar", Hit::Clean)) }, &mut hits);

        let (free, total) = disk_c();
        let low = total > 0 && free * 10 < total;
        info_row(pm, &mut y, &format!("Disco C: {} libres de {}", procs::fmt_bytes(free), procs::fmt_bytes(total)), if low { "Queda poco espacio: la compu se pone lenta" } else { "Hay espacio suficiente" }, low, Some(("Liberar espacio", Hit::Storage)), &mut hits);

        let (used, mtotal) = procs::memory();
        let high = mtotal > 0 && used * 100 / mtotal > 85;
        info_row(pm, &mut y, &format!("Memoria: {} de {} en uso", procs::fmt_bytes(used), procs::fmt_bytes(mtotal)), if high { "Casi llena: cierra apps que no uses" } else { "Va bien" }, high, Some(("Ver apps", Hit::Activity)), &mut hits);

        let days = unsafe { GetTickCount64() } / 86_400_000;
        let up = if days == 0 { "Encendida hoy".to_string() } else if days == 1 { "Encendida desde hace 1 día".to_string() } else { format!("Encendida desde hace {} días", days) };
        info_row(pm, &mut y, &up, if days >= 7 { "Reiniciar de vez en cuando la deja más rápida" } else { "No hace falta reiniciar" }, days >= 7, if days >= 7 { Some(("Reiniciar…", Hit::Restart)) } else { None }, &mut hits);

        // interruptores de los avisos automaticos
        let toggles = [
            ("Avisarme si una app se queda gastando mucho", util::setting("avisos_apps", true), Hit::HogAlerts),
            ("Limpiar temporales viejos cada semana", util::setting("limpieza_semanal", true), Hit::WeeklyClean),
        ];
        for (label, on, hit) in toggles {
            text::draw_mid(pm, Face::Regular, label, x0 + 4.0 * d, y, 30.0 * d, fs, th.fg);
            let sr = macwin::switch(pm, x0 + cw - 42.0 * d, y + 4.0 * d, on, d, light);
            hits.push((sr, hit));
            y += 32.0 * d;
        }
        o.hits = hits;
        surf.show(o.hwnd, o.pos.0, o.pos.1);
    });
}

fn click(hit: Hit) {
    match hit {
        Hit::Close => close(),
        Hit::Recheck => recheck(),
        Hit::Services => crate::services::open(),
        Hit::Startup(i) => {
            let app = with(|o| o.apps.get(i).cloned()).flatten();
            if let Some(a) = app {
                set_startup(&a, !a.on);
                with(|o| {
                    if let Some(x) = o.apps.get_mut(i) {
                        x.on = !a.on;
                    }
                });
                draw();
            }
        }
        Hit::Clean => {
            let Some(h) = with(|o| o.hwnd) else { return };
            if !ui::confirm(h, "¿Borrar los archivos temporales de más de un día?\n\nNo toca tus documentos. Los que estén en uso se saltan.") {
                return;
            }
            with(|o| o.cleaning = true);
            draw();
            let hu = h as usize;
            std::thread::spawn(move || {
                let freed = clean_temp(Duration::from_secs(86_400));
                unsafe { PostMessageW(hu as HWND, WM_CLEANED, (freed / (1024 * 1024)) as usize, 0) };
            });
        }
        Hit::Storage => ui::open("ms-settings:storagesense"),
        Hit::Activity => crate::activity::open(),
        Hit::Restart => {
            if let Some(h) = with(|o| o.hwnd) {
                if ui::confirm(h, "¿Reiniciar la compu ahora? Guarda tu trabajo antes.") {
                    ui::run_hidden("shutdown.exe", "/r /t 0");
                }
            }
        }
        Hit::HogAlerts => {
            util::set_setting("avisos_apps", !util::setting("avisos_apps", true));
            draw();
        }
        Hit::WeeklyClean => {
            util::set_setting("limpieza_semanal", !util::setting("limpieza_semanal", true));
            draw();
        }
    }
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    match msg {
        WM_NCHITTEST => {
            let (sx, sy) = ui::lparam_xy(lp);
            let cap = with(|o| {
                let ctrls: Vec<R> = o.hits.iter().map(|h| h.0).collect();
                macwin::is_caption(o.pos, 14.0 * o.d, W * o.d, o.d, sx, sy, &ctrls)
            })
            .unwrap_or(false);
            if cap { HTCAPTION as isize } else { HTCLIENT as isize }
        }
        WM_MOVE => {
            let p = macwin::window_pos(hwnd);
            with(|o| o.pos = p);
            0
        }
        WM_MOUSEMOVE => {
            let (x, y) = ui::lparam_xy(lp);
            let ch = with(|o| {
                let h = o.hits.first().map(|c| macwin::inside(c.0, x, y)).unwrap_or(false);
                let c = h != o.hover_close;
                o.hover_close = h;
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
            if let Some(Some(h)) = with(|o| o.hits.iter().find(|(r, _)| macwin::inside(*r, x, y)).map(|x| x.1)) {
                click(h);
            }
            0
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp >> 16) & 0xFFFF) as i16;
            with(|o| {
                if delta > 0 {
                    o.scroll = o.scroll.saturating_sub(1);
                } else {
                    o.scroll += 1;
                }
            });
            draw();
            0
        }
        WM_KEYDOWN if wp == 0x1B => {
            close();
            0
        }
        WM_TEMP_SIZE => {
            with(|o| o.temp = Some(wp.saturating_sub(1) as u64));
            draw();
            0
        }
        WM_CLEANED => {
            with(|o| o.cleaning = false);
            banner::show("Limpieza lista", &format!("Se liberaron {} MB", wp), '\u{E74D}', OnClick::Nothing);
            recheck();
            0
        }
        WM_DPICHANGED => 0, // otra escala de pantalla: el dibujo ya va al tamaño correcto
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

// ---------- en segundo plano: avisos y limpieza semanal ----------

struct Watch {
    sampler: Option<Sampler>,
    counts: HashMap<String, u32>,
    alerted: HashMap<String, Instant>,
    last_clean_check: Option<Instant>,
}

fn clean_file() -> PathBuf {
    util::data_dir().join("ultima-limpieza.txt")
}

/// cada 30 segundos (lo llama el dock); `paused` = hay un juego o pantalla completa
pub fn watchdog_tick(paused: bool) {
    if paused {
        return;
    }
    // ¿alguna app en segundo plano se quedo gastando mucho?
    if util::setting("avisos_apps", true) {
        let fg = unsafe { GetForegroundWindow() };
        let fg_path = util::process_path(util::window_pid(fg)).to_lowercase();
        let alert = WATCH.with(|w| {
            let mut w = w.borrow_mut();
            let groups = w.sampler.get_or_insert_with(Sampler::new).sample();
            let mut alert = None;
            let mut hot = Vec::new();
            for g in &groups {
                if g.cpu < 20.0 || procs::is_critical(g) || g.key == fg_path || winlist::is_game_path(&g.path) || g.path.is_empty() {
                    continue;
                }
                hot.push(g.key.clone());
                let c = w.counts.entry(g.key.clone()).or_insert(0);
                *c += 1;
                // 4 revisiones seguidas (unos 2 minutos) y no mas de un aviso por hora por app
                if *c >= 4 && w.alerted.get(&g.key).map(|t| t.elapsed() > Duration::from_secs(3600)).unwrap_or(true) {
                    alert = Some((g.key.clone(), g.name.clone()));
                }
            }
            w.counts.retain(|k, _| hot.contains(k));
            if let Some((k, _)) = &alert {
                w.alerted.insert(k.clone(), Instant::now());
                w.counts.remove(k);
            }
            alert.map(|a| a.1)
        });
        if let Some(name) = alert {
            banner::show(&format!("{} está gastando mucho", name), "Toca para ver el Monitor de Actividad", '\u{E9D9}', OnClick::Activity);
        }
    } else {
        WATCH.with(|w| w.borrow_mut().sampler = None);
    }

    // limpieza semanal (se revisa cada 6 horas)
    let due = WATCH.with(|w| {
        let mut w = w.borrow_mut();
        let due = w.last_clean_check.map(|t| t.elapsed() > Duration::from_secs(6 * 3600)).unwrap_or(true);
        if due {
            w.last_clean_check = Some(Instant::now());
        }
        due
    });
    if due && util::setting("limpieza_semanal", true) {
        let last = std::fs::metadata(clean_file()).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
        if last.map(|e| e > Duration::from_secs(7 * 86_400)).unwrap_or(true) {
            let _ = std::fs::create_dir_all(util::data_dir());
            let _ = std::fs::write(clean_file(), "ok");
            std::thread::spawn(|| {
                let freed = clean_temp(Duration::from_secs(3 * 86_400));
                if freed > 50 * 1024 * 1024 {
                    crate::post_banner_cleaned((freed / (1024 * 1024)) as usize);
                }
            });
        }
    }
}
