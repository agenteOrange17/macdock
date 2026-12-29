// Pilas del dock (Descargas y Escritorio), como en Mac: clic y sale un panel con tus archivos agrupados
// por fecha (Hoy, Ayer, Esta semana...), con miniaturas y buscador (solo escribe). Entra en las carpetas sin
// salir de la pila, arrastra archivos a cualquier app y usa Espacio para la vista rapida.
// Solo trabaja mientras esta abierta: al cerrarla suelta las miniaturas.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::SystemTime;

use tiny_skia::Pixmap;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, SetFocus};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::render::{self, Surface};
use crate::text::{self, Face};
use crate::{menu, shell, ui, util};

const COLS: usize = 5;
const MAX: usize = 300;
const TIMER_ICONS: usize = 1;

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Downloads,
    Desktop,
}

#[derive(Clone)]
struct Entry {
    name: String,
    path: PathBuf,
    dir: bool,
    time: SystemTime,
}

#[derive(Clone, Copy, PartialEq)]
enum Hit {
    Item(usize),
    Back,
    OpenFinder,
}

struct St {
    hwnd: HWND,
    open: bool,
    kind: Kind,
    root: PathBuf,
    dir: PathBuf,
    entries: Vec<Entry>,
    shown: Vec<usize>, // indices de entries que pasan el buscador
    query: String,
    thumbs: HashMap<String, Option<Pixmap>>,
    hits: Vec<((f32, f32, f32, f32), Hit)>,
    hover: Option<Hit>,
    scroll: f32,
    max_scroll: f32,
    anchor: (i32, i32),
    surface: Option<Surface>,
    pos: (i32, i32),
    press: Option<(usize, f32, f32)>,
    quicklook: Option<(usize, Option<Pixmap>)>,
}

thread_local! {
    static ST: RefCell<Option<St>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut St) -> R) -> Option<R> {
    ST.with(|b| b.try_borrow_mut().ok().and_then(|mut b| b.as_mut().map(f)))
}

pub fn desktop_dir() -> String {
    util::reg_get_string(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Shell Folders", "Desktop")
        .unwrap_or_else(|| std::env::var("USERPROFILE").map(|u| format!(r"{}\Desktop", u)).unwrap_or_default())
}

fn read(dir: &PathBuf) -> Vec<Entry> {
    let mut v: Vec<Entry> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let low = name.to_lowercase();
            // archivos a medio descargar o del sistema: no
            if low == "desktop.ini" || low.ends_with(".crdownload") || low.ends_with(".part") || low.ends_with(".tmp") || name.starts_with('~') || name.starts_with('.') {
                continue;
            }
            let md = e.metadata().ok();
            let dir = md.as_ref().map(|m| m.is_dir()).unwrap_or(false);
            let time = md.and_then(|m| m.modified().ok()).unwrap_or(SystemTime::UNIX_EPOCH);
            v.push(Entry { name, path: e.path(), dir, time });
        }
    }
    v.sort_by(|a, b| b.time.cmp(&a.time));
    v.truncate(MAX);
    v
}

/// grupo por fecha, como en Mac
fn group_of(t: SystemTime) -> &'static str {
    let age = SystemTime::now().duration_since(t).map(|d| d.as_secs()).unwrap_or(0);
    let today_secs = unsafe {
        let mut st: windows_sys::Win32::Foundation::SYSTEMTIME = std::mem::zeroed();
        windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut st);
        st.wHour as u64 * 3600 + st.wMinute as u64 * 60 + st.wSecond as u64
    };
    if age <= today_secs {
        "Hoy"
    } else if age <= today_secs + 86_400 {
        "Ayer"
    } else if age <= 7 * 86_400 {
        "Esta semana"
    } else if age <= 31 * 86_400 {
        "Este mes"
    } else {
        "Antes"
    }
}

fn filter(s: &mut St) {
    let q = s.query.to_lowercase();
    s.shown = s.entries.iter().enumerate().filter(|(_, e)| q.is_empty() || e.name.to_lowercase().contains(&q)).map(|(i, _)| i).collect();
    s.scroll = 0.0;
}

/// abre (o cierra) la pila; (cx, bottom) = centro del icono del dock y parte de arriba del dock en pantalla
pub fn toggle(kind: Kind, cx: i32, bottom: i32) {
    if with(|s| s.open && s.kind == kind).unwrap_or(false) {
        close();
        return;
    }
    let hwnd = match with(|s| s.hwnd) {
        Some(h) => h,
        None => {
            let h = ui::layered_window("MacDockRustStack", proc_, true);
            ST.with(|b| {
                *b.borrow_mut() = Some(St {
                    hwnd: h, open: false, kind, root: PathBuf::new(), dir: PathBuf::new(), entries: Vec::new(), shown: Vec::new(), query: String::new(),
                    thumbs: HashMap::new(), hits: Vec::new(), hover: None, scroll: 0.0, max_scroll: 0.0, anchor: (0, 0), surface: None, pos: (0, 0), press: None,
                    quicklook: None,
                })
            });
            h
        }
    };
    let root = PathBuf::from(if kind == Kind::Downloads { util::downloads_dir() } else { desktop_dir() });
    let entries = read(&root);
    with(|s| {
        s.open = true;
        s.kind = kind;
        s.dir = root.clone();
        s.root = root;
        s.entries = entries;
        s.query.clear();
        s.anchor = (cx, bottom);
        s.hover = None;
        s.quicklook = None;
        s.thumbs.clear();
        filter(s);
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
        s.thumbs.clear();
        s.entries.clear();
        s.quicklook = None;
        s.hwnd
    }) {
        unsafe { ShowWindow(h, SW_HIDE) };
    }
}

fn go(dir: PathBuf) {
    let entries = read(&dir);
    with(|s| {
        s.dir = dir;
        s.entries = entries;
        s.query.clear();
        s.thumbs.clear();
        s.quicklook = None;
        filter(s);
    });
    draw();
}

fn bg(light: bool) -> [u8; 4] {
    if light { [246, 246, 248, 252] } else { [38, 38, 42, 252] }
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
        let cell_w = 96.0 * d;
        let cell_h = 100.0 * d;
        let head_h = 50.0 * d;
        let foot_h = 46.0 * d;
        let group_h = 26.0 * d;
        let pw = cell_w * COLS as f32 + 24.0 * d;
        // alto: lo que quepa (hasta casi media pantalla)
        let max_ph = ((mon.bottom - mon.top) as f32 * 0.62).min(620.0 * d);
        // filas por grupo
        let mut layout: Vec<(Option<&'static str>, Option<usize>)> = Vec::new(); // (titulo de grupo) o (indice)
        let mut last = "";
        let grouped = s.query.is_empty() && s.dir == s.root;
        for &i in &s.shown {
            if grouped {
                let g = group_of(s.entries[i].time);
                if g != last {
                    layout.push((Some(g), None));
                    last = g;
                }
            }
            layout.push((None, Some(i)));
        }
        // alto del contenido
        let mut content_h = 0.0;
        let mut col = 0;
        for (g, _) in &layout {
            if g.is_some() {
                if col != 0 {
                    content_h += cell_h;
                    col = 0;
                }
                content_h += group_h;
            } else {
                col += 1;
                if col == COLS {
                    content_h += cell_h;
                    col = 0;
                }
            }
        }
        if col != 0 {
            content_h += cell_h;
        }
        let list_h = content_h.max(cell_h).min(max_ph - head_h - foot_h);
        let ph = head_h + list_h + foot_h;
        s.max_scroll = (content_h - list_h).max(0.0);
        s.scroll = s.scroll.clamp(0.0, s.max_scroll);
        let (w, h) = ((pw + m * 2.0).ceil() as u32, (ph + m * 2.0 + 10.0 * d).ceil() as u32);
        let surf = s.surface.get_or_insert_with(|| Surface::new(w, h));
        if surf.width() != w || surf.height() != h {
            *surf = Surface::new(w, h);
        }
        let pm = surf.canvas();
        pm.fill(tiny_skia::Color::TRANSPARENT);
        let panel = (m, m, pw, ph);
        menu::shadow(pm, panel, 14.0 * d, d);
        render::fill_rounded(pm, panel, 14.0 * d, bg(light));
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
            let c = bg(light);
            paint.set_color(tiny_skia::Color::from_rgba8(c[0], c[1], c[2], c[3]));
            pm.fill_path(&p, &paint, tiny_skia::FillRule::Winding, tiny_skia::Transform::identity(), None);
        }
        let mut hits = Vec::new();
        // encabezado: atras (si entraste a una carpeta), nombre y buscador
        let mut tx = m + 16.0 * d;
        if s.dir != s.root {
            let br = (m + 10.0 * d, m + 11.0 * d, 28.0 * d, 28.0 * d);
            if s.hover == Some(Hit::Back) {
                render::fill_rounded(pm, br, 7.0 * d, if light { [0, 0, 0, 18] } else { [255, 255, 255, 22] });
            }
            text::draw_mid(pm, Face::Semibold, "‹", br.0 + 9.0 * d, br.1, br.3, 20.0 * d, th.fg);
            hits.push((br, Hit::Back));
            tx = br.0 + br.2 + 6.0 * d;
        }
        let title = if s.dir == s.root {
            if s.kind == Kind::Downloads { "Descargas".to_string() } else { "Escritorio".to_string() }
        } else {
            s.dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
        };
        let sw = 170.0 * d;
        let title = text::ellipsize(Face::Semibold, &title, 15.0 * d, pw - sw - (tx - m) - 30.0 * d);
        text::draw_mid(pm, Face::Semibold, &title, tx, m, head_h, 15.0 * d, th.fg);
        let sr = (m + pw - sw - 14.0 * d, m + 12.0 * d, sw, 26.0 * d);
        render::fill_rounded(pm, sr, 7.0 * d, if light { [0, 0, 0, 14] } else { [255, 255, 255, 18] });
        text::draw_mid(pm, Face::Icons, "\u{E721}", sr.0 + 8.0 * d, sr.1, sr.3, 11.0 * d, th.dim);
        if s.query.is_empty() {
            text::draw_mid(pm, Face::Regular, "Escribe para buscar", sr.0 + 26.0 * d, sr.1, sr.3, 12.0 * d, th.dim);
        } else {
            let q = text::ellipsize(Face::Regular, &s.query, 12.0 * d, sr.2 - 34.0 * d);
            text::draw_mid(pm, Face::Regular, &q, sr.0 + 26.0 * d, sr.1, sr.3, 12.0 * d, th.fg);
        }
        // lista (recortada a su area con un lienzo aparte)
        let list_top = m + head_h;
        let mut missing = false;
        if let Some(mut list) = Pixmap::new(pw.ceil() as u32, list_h.ceil().max(1.0) as u32) {
            let mut y = -s.scroll;
            let mut col = 0usize;
            let x0 = 12.0 * d;
            for (g, idx) in &layout {
                if let Some(g) = g {
                    if col != 0 {
                        y += cell_h;
                        col = 0;
                    }
                    if y + group_h > 0.0 && y < list_h {
                        text::draw_mid(&mut list, Face::Semibold, g, x0 + 4.0 * d, y, group_h, 12.0 * d, th.dim);
                    }
                    y += group_h;
                    continue;
                }
                let i = idx.unwrap();
                let x = x0 + col as f32 * cell_w;
                if y + cell_h > 0.0 && y < list_h {
                    let e = &s.entries[i];
                    let rr = (x + 3.0 * d, y + 2.0 * d, cell_w - 6.0 * d, cell_h - 6.0 * d);
                    if s.hover == Some(Hit::Item(i)) {
                        render::fill_rounded(&mut list, rr, 10.0 * d, if light { [0, 0, 0, 18] } else { [255, 255, 255, 22] });
                    }
                    let isz = 56.0 * d;
                    let key = e.path.to_string_lossy().into_owned();
                    match s.thumbs.get(&key) {
                        Some(Some(px)) => {
                            // miniatura sin deformar, centrada en su cuadro
                            let k = (isz / px.width() as f32).min(isz / px.height() as f32);
                            let (iw, ih) = (px.width() as f32 * k, px.height() as f32 * k);
                            render::draw_icon(&mut list, px, (x + (cell_w - iw) / 2.0, y + 8.0 * d + (isz - ih) / 2.0, iw, ih), 1.0);
                        }
                        Some(None) => {}
                        None => missing = true,
                    }
                    let label = text::ellipsize(Face::Regular, &e.name, 11.5 * d, cell_w - 12.0 * d);
                    let lw = text::measure(Face::Regular, &label, 11.5 * d);
                    text::draw(&mut list, Face::Regular, &label, x + (cell_w - lw) / 2.0, y + isz + 26.0 * d, 11.5 * d, th.fg);
                    // solo la parte visible responde al mouse
                    let vy0 = (list_top + rr.1).max(list_top);
                    let vy1 = (list_top + rr.1 + rr.3).min(list_top + list_h);
                    if vy1 > vy0 {
                        hits.push(((m + rr.0, vy0, rr.2, vy1 - vy0), Hit::Item(i)));
                    }
                }
                col += 1;
                if col == COLS {
                    col = 0;
                    y += cell_h;
                }
            }
            if s.shown.is_empty() {
                let msg = if s.query.is_empty() { "No hay archivos" } else { "Nada con ese nombre" };
                text::draw_mid(&mut list, Face::Regular, msg, x0 + 4.0 * d, 0.0, cell_h, 13.0 * d, th.dim);
            }
            pm.draw_pixmap(m as i32, list_top as i32, list.as_ref(), &tiny_skia::PixmapPaint::default(), tiny_skia::Transform::identity(), None);
        }
        // vista rapida: la miniatura en grande encima de la lista (Espacio o Esc la cierran)
        if let Some((i, px)) = &s.quicklook {
            let area = (m + 8.0 * d, list_top, pw - 16.0 * d, list_h);
            render::fill_rounded(pm, area, 10.0 * d, if light { [236, 236, 240, 255] } else { [24, 24, 28, 255] });
            if let Some(px) = px {
                let k = ((area.2 - 20.0 * d) / px.width() as f32).min((area.3 - 44.0 * d) / px.height() as f32).min(1.0);
                let (iw, ih) = (px.width() as f32 * k, px.height() as f32 * k);
                render::draw_icon(pm, px, (area.0 + (area.2 - iw) / 2.0, area.1 + 10.0 * d + (area.3 - 44.0 * d - ih) / 2.0, iw, ih), 1.0);
            }
            if let Some(e) = s.entries.get(*i) {
                let n = text::ellipsize(Face::Regular, &e.name, 12.0 * d, area.2 - 20.0 * d);
                let nw = text::measure(Face::Regular, &n, 12.0 * d);
                text::draw_mid(pm, Face::Regular, &n, area.0 + (area.2 - nw) / 2.0, area.1 + area.3 - 32.0 * d, 24.0 * d, 12.0 * d, th.fg);
            }
        }
        // abajo: abrir la carpeta en Finder
        let label = "Abrir en Finder";
        let bw = text::measure(Face::Regular, label, 12.5 * d) + 24.0 * d;
        let br = (m + (pw - bw) / 2.0, m + ph - 37.0 * d, bw, 28.0 * d);
        let hot = s.hover == Some(Hit::OpenFinder);
        render::fill_rounded(pm, br, 14.0 * d, if hot { th.select } else if light { [0, 0, 0, 16] } else { [255, 255, 255, 24] });
        text::draw_mid(pm, Face::Regular, label, br.0 + 12.0 * d, br.1, br.3, 12.5 * d, if hot { [255, 255, 255, 255] } else { th.fg });
        hits.push((br, Hit::OpenFinder));
        s.hits = hits;
        let left = (s.anchor.0 - (w as i32) / 2).clamp(mon.left, mon.right - w as i32);
        let top = s.anchor.1 - h as i32 + m as i32 - (6.0 * d) as i32;
        s.pos = (left, top);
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

/// carga unas cuantas miniaturas de las que se ven (de a poquito, para no trabar)
fn load_some() {
    let todo: Vec<String> = with(|s| {
        s.hits
            .iter()
            .filter_map(|(_, h)| if let Hit::Item(i) = h { s.entries.get(*i).map(|e| e.path.to_string_lossy().into_owned()) } else { None })
            .filter(|k| !s.thumbs.contains_key(k))
            .take(4)
            .collect()
    })
    .unwrap_or_default();
    if todo.is_empty() {
        return;
    }
    let d = with(|s| ui::dpi_of_monitor(&ui::monitor_at(s.anchor.0, s.anchor.1 - 5).rcMonitor)).unwrap_or(1.0);
    let sz = (64.0 * d) as i32;
    for k in todo {
        let px = shell::thumbnail(&k, sz).or_else(|| shell::image(&k, sz).map(crate::icons::trim));
        with(|s| s.thumbs.insert(k, px));
    }
    draw();
}

fn hit_at(x: f32, y: f32) -> Option<Hit> {
    with(|s| s.hits.iter().find(|(r, _)| x >= r.0 && x <= r.0 + r.2 && y >= r.1 && y <= r.1 + r.3).map(|h| h.1)).flatten()
}

fn activate(h: Hit) {
    match h {
        Hit::Back => {
            let up = with(|s| s.dir.parent().map(|p| p.to_path_buf())).flatten();
            if let Some(p) = up {
                go(p);
            }
        }
        Hit::OpenFinder => {
            let dir = with(|s| s.dir.clone()).unwrap_or_default();
            close();
            crate::finder::open(Some(dir));
        }
        Hit::Item(i) => {
            let Some(e) = with(|s| s.entries.get(i).cloned()).flatten() else { return };
            if e.dir {
                go(e.path); // entra a la carpeta sin salir de la pila
            } else {
                close();
                ui::open(&e.path.to_string_lossy());
            }
        }
    }
}

fn toggle_quicklook() {
    let target = with(|s| {
        if s.quicklook.is_some() {
            s.quicklook = None;
            return None;
        }
        match s.hover {
            Some(Hit::Item(i)) => s.entries.get(i).map(|e| (i, e.path.to_string_lossy().into_owned())),
            _ => None,
        }
    })
    .flatten();
    if let Some((i, p)) = target {
        if crate::quicklook::open(std::path::Path::new(&p)) {
            return;
        }
        let px = shell::thumbnail(&p, 768).or_else(|| shell::image(&p, 256));
        with(|s| s.quicklook = Some((i, px)));
    }
    draw();
}

/// arrastrar un archivo de la pila a otra app (o al escritorio, a una carpeta...): lo hace Windows
fn drag_out(i: usize) {
    use windows_sys::Win32::UI::Shell::{ILFindLastID, ILFree, ILRemoveLastID, SHCreateDataObject, SHDoDragDrop, SHParseDisplayName};
    let Some((hwnd, path)) = with(|s| s.entries.get(i).map(|e| (s.hwnd, e.path.clone()))).flatten() else { return };
    const IID_IDATAOBJECT: windows_sys::core::GUID =
        windows_sys::core::GUID { data1: 0x0000010e, data2: 0, data3: 0, data4: [0xc0, 0, 0, 0, 0, 0, 0, 0x46] };
    unsafe {
        let mut full: *mut windows_sys::Win32::UI::Shell::Common::ITEMIDLIST = std::ptr::null_mut();
        if SHParseDisplayName(util::wide(&path.to_string_lossy()).as_ptr(), std::ptr::null_mut(), &mut full, 0, std::ptr::null_mut()) != 0 || full.is_null() {
            return;
        }
        let parent = windows_sys::Win32::UI::Shell::ILClone(full);
        ILRemoveLastID(parent);
        let child = ILFindLastID(full) as *const _;
        let mut obj: *mut std::ffi::c_void = std::ptr::null_mut();
        if SHCreateDataObject(parent, 1, &child, std::ptr::null_mut(), &IID_IDATAOBJECT, &mut obj) == 0 && !obj.is_null() {
            let mut effect: u32 = 0;
            // copiar, mover o hacer acceso directo: lo decide quien lo recibe
            SHDoDragDrop(hwnd, obj, std::ptr::null_mut(), 1 | 2 | 4, &mut effect);
            let release: unsafe extern "system" fn(*mut std::ffi::c_void) -> u32 = std::mem::transmute(*(*(obj as *const *const usize)).add(2));
            release(obj);
        }
        ILFree(parent);
        ILFree(full);
    }
    // por si lo moviste: se vuelve a leer la carpeta
    let dir = with(|s| s.dir.clone());
    if let Some(dir) = dir {
        if with(|s| s.open).unwrap_or(false) {
            let entries = read(&dir);
            with(|s| {
                s.entries = entries;
                filter(s);
            });
            draw();
        }
    }
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    match msg {
        WM_TIMER if wp == TIMER_ICONS => {
            KillTimer(hwnd, TIMER_ICONS);
            load_some();
            0
        }
        WM_MOUSEMOVE => {
            let (x, y) = ui::lparam_xy(lp);
            // arrastrar un archivo hacia afuera
            if let Some((i, px, py)) = with(|s| s.press).flatten() {
                if (x - px).abs() > 6.0 || (y - py).abs() > 6.0 {
                    with(|s| s.press = None);
                    ReleaseCapture();
                    drag_out(i);
                    return 0;
                }
            }
            let h = hit_at(x, y);
            let ch = with(|s| {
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
        WM_LBUTTONDOWN => {
            let (x, y) = ui::lparam_xy(lp);
            if let Some(Hit::Item(i)) = hit_at(x, y) {
                with(|s| s.press = Some((i, x, y)));
                SetCapture(hwnd);
            }
            0
        }
        WM_LBUTTONUP => {
            let (x, y) = ui::lparam_xy(lp);
            let pressed = with(|s| s.press.take()).flatten();
            ReleaseCapture();
            if with(|s| s.quicklook.is_some()).unwrap_or(false) {
                with(|s| s.quicklook = None);
                draw();
                return 0;
            }
            let _ = pressed;
            if let Some(h) = hit_at(x, y) {
                activate(h);
            }
            0
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp >> 16) & 0xFFFF) as i16 as f32;
            with(|s| s.scroll = (s.scroll - delta * 0.6).clamp(0.0, s.max_scroll));
            draw();
            0
        }
        WM_KEYDOWN => {
            match wp as u32 {
                0x1B => {
                    // Esc: cierra la vista rapida, borra la busqueda o cierra la pila
                    let state = with(|s| (s.quicklook.is_some(), !s.query.is_empty())).unwrap_or((false, false));
                    if state.0 {
                        with(|s| s.quicklook = None);
                        draw();
                    } else if state.1 {
                        with(|s| {
                            s.query.clear();
                            filter(s);
                        });
                        draw();
                    } else {
                        close();
                    }
                }
                0x08 => {
                    let had = with(|s| {
                        let had = s.query.pop().is_some();
                        if had {
                            filter(s);
                        }
                        had
                    })
                    .unwrap_or(false);
                    if had {
                        draw();
                    } else if with(|s| s.dir != s.root).unwrap_or(false) {
                        activate(Hit::Back);
                    }
                }
                0x0D => {
                    // Enter: abre lo que esta bajo el mouse, o el primero de la busqueda
                    let h = with(|s| s.hover.or_else(|| s.shown.first().map(|&i| Hit::Item(i)))).flatten();
                    if let Some(h) = h {
                        activate(h);
                    }
                }
                0x20 if with(|s| s.query.is_empty()).unwrap_or(true) => toggle_quicklook(),
                _ => {}
            }
            0
        }
        WM_CHAR => {
            let c = char::from_u32(wp as u32).unwrap_or('\0');
            // Espacio sin busqueda es la vista rapida (lo atiende WM_KEYDOWN)
            if !c.is_control() && !(c == ' ' && with(|s| s.query.is_empty()).unwrap_or(true)) {
                with(|s| {
                    s.query.push(c);
                    s.quicklook = None;
                    filter(s);
                });
                draw();
            }
            0
        }
        WM_ACTIVATE => {
            if wp & 0xFFFF == 0 && with(|s| s.press.is_none()).unwrap_or(true) {
                close();
            }
            0
        }
        WM_DPICHANGED => 0, // otra escala de pantalla: el dibujo ya va al tamaño correcto
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
