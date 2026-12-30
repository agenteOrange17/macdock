// Spotlight (Alt + Espacio): busca apps, ajustes de Windows, carpetas y acciones; hace cuentas;
// y si no encuentras nada, busca en tus archivos o en la web.

use std::cell::RefCell;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, SetFocus, MOD_ALT, MOD_NOREPEAT};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::applist::{self, IconCache};
use crate::input::{self, LineInput};
use crate::render::{self, Surface};
use crate::text::{self, Face};
use crate::{calc, ui, util};

const HK_SPOT: i32 = 7;
const WM_APPS_READY: u32 = WM_APP + 5;
const WM_ICONS_READY: u32 = WM_APP + 60;
const TIMER_ICONS: usize = 1;
const MAX_ROWS: usize = 8;

#[derive(Clone)]
enum Action {
    Open(String),
    Lock,
    Sleep,
    Restart,
    Shutdown,
    Copy(String),
}

#[derive(Clone)]
struct Row {
    title: String,
    sub: &'static str,
    glyph: char, // icono de la fuente de iconos (si no es app)
    icon_path: Option<String>,
    action: Action,
}

// (nombre, palabras para encontrarlo, que abre, icono)
const SETTINGS: &[(&str, &str, &str, char)] = &[
    ("Configuración", "configuracion ajustes settings opciones", "ms-settings:", '\u{E713}'),
    ("Wi-Fi", "wifi internet red inalambrica", "ms-settings:network-wifi", '\u{E701}'),
    ("Bluetooth", "bluetooth audifonos dispositivos", "ms-settings:bluetooth", '\u{E702}'),
    ("Pantalla", "pantalla resolucion brillo monitor escala", "ms-settings:display", '\u{E7F4}'),
    ("Sonido", "sonido volumen audio bocinas microfono", "ms-settings:sound", '\u{E767}'),
    ("Fondo de pantalla", "fondo pantalla wallpaper imagen", "ms-settings:personalization-background", '\u{E771}'),
    ("Modo claro y oscuro", "colores tema modo oscuro claro", "ms-settings:colors", '\u{E790}'),
    ("Apps instaladas", "apps aplicaciones desinstalar programas", "ms-settings:appsfeatures", '\u{E71D}'),
    ("Windows Update", "actualizaciones update windows", "ms-settings:windowsupdate", '\u{E895}'),
    ("Energía y batería", "energia bateria suspension ahorro", "ms-settings:powersleep", '\u{E83F}'),
    ("Mouse", "mouse raton touchpad", "ms-settings:mousetouchpad", '\u{E962}'),
    ("Idioma y teclado", "idioma teclado region", "ms-settings:regionlanguage", '\u{E765}'),
    ("Notificaciones", "notificaciones avisos", "ms-settings:notifications", '\u{E7E7}'),
    ("Impresoras", "impresoras imprimir escaner", "ms-settings:printers", '\u{E749}'),
    ("Almacenamiento", "almacenamiento disco espacio", "ms-settings:storagesense", '\u{EDA2}'),
    ("Apps al iniciar", "inicio arranque startup apps al iniciar", "ms-settings:startupapps", '\u{E7B5}'),
];

const PLACES: &[(&str, &str, &str, char)] = &[
    ("Finder", "finder archivos carpetas explorador mac", "::finder", '\u{E838}'),
    ("Explorador de archivos", "explorador archivos carpetas", "explorer.exe", '\u{E838}'),
    ("Descargas", "descargas downloads", "shell:Downloads", '\u{E896}'),
    ("Documentos", "documentos documents", "shell:Personal", '\u{E8A5}'),
    ("Imágenes", "imagenes fotos pictures", "shell:My Pictures", '\u{EB9F}'),
    ("Escritorio", "escritorio desktop", "shell:Desktop", '\u{E8FC}'),
    ("Papelera", "papelera basura reciclaje", "shell:RecycleBinFolder", '\u{E74D}'),
    ("Administrador de tareas", "administrador tareas procesos", "taskmgr.exe", '\u{E9D9}'),
    ("Monitor de Actividad", "monitor actividad memoria procesador cpu ram", "::activity", '\u{E9D9}'),
    ("Optimizar la compu", "optimizar limpiar lenta rapida temporales inicio", "::optimize", '\u{E945}'),
    ("Ajustes de MacDock", "ajustes opciones configurar macdock dock preferencias", "::settings", '\u{E713}'),
    ("Turbo al jugar", "turbo juego jugar gaming apps cerrar frenar", "::turbo", '\u{E7FC}'),
    ("Servicios de Windows", "servicios apagar desactivar telemetria xbox optimizar", "::services", '\u{E912}'),
    ("Concentración", "concentracion pomodoro enfoque estudiar tareas", "::focus", '\u{E916}'),
    ("Reloj", "reloj alarma alarmas cronometro temporizador mundial hora", "::clock", '\u{E917}'),
];

struct Spot {
    hwnd: HWND,
    open: bool,
    input: LineInput,
    rows: Vec<Row>,
    sel: usize,
    icons: IconCache,
    surface: Option<Surface>,
    row_rects: Vec<(f32, f32, f32, f32)>,
    mon: windows_sys::Win32::Foundation::RECT,
}

thread_local! {
    static SPOT: RefCell<Option<Spot>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut Spot) -> R) -> Option<R> {
    SPOT.with(|b| b.try_borrow_mut().ok().and_then(|mut b| b.as_mut().map(f)))
}

pub fn create() -> HWND {
    let hwnd = ui::layered_window("MacDockRustSpotlight", proc_, true);
    SPOT.with(|b| {
        *b.borrow_mut() = Some(Spot { hwnd, open: false, input: LineInput::default(), rows: Vec::new(), sel: 0, icons: IconCache::new(64), surface: None, row_rects: Vec::new(), mon: unsafe { std::mem::zeroed() } });
        if let Some(s) = b.borrow_mut().as_mut() {
            s.icons.set_notify(hwnd, WM_ICONS_READY);
        }
    });
    unsafe {
        if RegisterHotKey(hwnd, HK_SPOT, MOD_ALT | MOD_NOREPEAT, 0x20) == 0 {
            util::log("No se pudo apartar Alt+Espacio para Spotlight (otro programa lo usa).");
        }
    }
    hwnd
}

pub fn toggle() {
    if with(|s| s.open).unwrap_or(false) {
        close();
    } else {
        open();
    }
}

fn open() {
    let Some(h) = with(|s| {
        s.open = true;
        s.mon = ui::cursor_monitor().rcMonitor;
        s.input.clear();
        s.sel = 0;
        s.hwnd
    }) else { return };
    applist::ensure(h, WM_APPS_READY);
    recompute();
    draw();
    unsafe {
        ShowWindow(h, SW_SHOW);
        SetForegroundWindow(h);
        SetFocus(h);
    }
}

fn close() {
    let h = with(|s| {
        s.open = false;
        s.surface = None;
        s.rows.clear();
        s.icons.clear(); // se suelta la memoria de los iconos
        s.hwnd
    });
    if let Some(h) = h {
        unsafe { ShowWindow(h, SW_HIDE) };
    }
}

fn enc(q: &str) -> String {
    let mut out = String::new();
    for b in q.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

// archivos del indice de Windows: se buscan en otro hilo (un ratito despues de que dejas de escribir)
const WM_FILES_READY: u32 = WM_APP + 21;
static FILES: std::sync::Mutex<(String, Vec<(String, String)>)> = std::sync::Mutex::new((String::new(), Vec::new()));
static FILES_SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn search_files_later(q: String, hwnd: HWND) {
    use std::sync::atomic::Ordering;
    let id = FILES_SEQ.fetch_add(1, Ordering::SeqCst) + 1;
    let hw = hwnd as usize;
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(250));
        if FILES_SEQ.load(Ordering::SeqCst) != id {
            return; // seguiste escribiendo
        }
        unsafe {
            windows_sys::Win32::System::Com::CoInitializeEx(std::ptr::null(), windows_sys::Win32::System::Com::COINIT_APARTMENTTHREADED as u32);
        }
        let found = crate::shell::search_files(&q, 6);
        unsafe { windows_sys::Win32::System::Com::CoUninitialize() };
        if FILES_SEQ.load(Ordering::SeqCst) != id {
            return;
        }
        if let Ok(mut f) = FILES.lock() {
            *f = (q, found);
        }
        unsafe { PostMessageW(hw as HWND, WM_FILES_READY, 0, 0) };
    });
}

fn recompute() {
    with(|s| {
        let q_raw = s.input.text.trim().to_string();
        let q = applist::search_key(&q_raw);
        let mut rows: Vec<(u32, Row)> = Vec::new();
        if q.is_empty() {
            s.rows.clear();
            s.sel = 0;
            return;
        }
        if let Some(v) = calc::eval(&q_raw) {
            let r = calc::format(v);
            rows.push((5000, Row { title: format!("= {}", r), sub: "Enter para copiar el resultado", glyph: '\u{E8EF}', icon_path: None, action: Action::Copy(r) }));
        }
        if let Some(apps) = applist::current() {
            for a in apps.iter() {
                let sc = applist::score(&a.key, &q);
                if sc > 0 {
                    rows.push((sc + 50, Row { title: a.name.clone(), sub: "App", glyph: ' ', icon_path: Some(a.path.clone()), action: Action::Open(a.path.clone()) }));
                }
            }
        }
        for (name, words, target, g) in SETTINGS.iter().chain(PLACES.iter()) {
            let sc = applist::score(&applist::search_key(name), &q).max(words.split(' ').map(|w| applist::score(w, &q)).max().unwrap_or(0).saturating_sub(100));
            if sc > 0 {
                let sub = if target.starts_with("ms-settings") { "Configuración" } else if target.starts_with("::") { "MacDock" } else { "Lugar" };
                rows.push((sc, Row { title: name.to_string(), sub, glyph: *g, icon_path: None, action: Action::Open(target.to_string()) }));
            }
        }
        let cmds: [(&str, &str, Action, char); 4] = [
            ("Bloquear pantalla", "bloquear lock", Action::Lock, '\u{E72E}'),
            ("Suspender", "suspender dormir sleep", Action::Sleep, '\u{E708}'),
            ("Reiniciar", "reiniciar restart", Action::Restart, '\u{E777}'),
            ("Apagar", "apagar shutdown", Action::Shutdown, '\u{E7E8}'),
        ];
        for (name, words, act, g) in cmds {
            let sc = applist::score(&applist::search_key(name), &q).max(words.split(' ').map(|w| applist::score(w, &q)).max().unwrap_or(0).saturating_sub(100));
            if sc > 0 {
                rows.push((sc, Row { title: name.to_string(), sub: "Acción", glyph: g, icon_path: None, action: act }));
            }
        }
        // archivos y carpetas (del indice de Windows)
        if q_raw.chars().count() >= 2 && util::setting("spotlight_archivos", true) {
            let cached = FILES.lock().ok().filter(|f| f.0 == q_raw).map(|f| f.1.clone());
            match cached {
                Some(list) => {
                    for (k, (name, path)) in list.into_iter().enumerate() {
                        rows.push((40 - k as u32, Row { title: name, sub: "Archivo", glyph: ' ', icon_path: Some(path.clone()), action: Action::Open(path) }));
                    }
                }
                None => search_files_later(q_raw.clone(), s.hwnd),
            }
        }
        rows.sort_by(|a, b| b.0.cmp(&a.0));
        let mut out: Vec<Row> = rows.into_iter().map(|r| r.1).take(MAX_ROWS - 2).collect();
        out.push(Row { title: format!("Buscar “{}” en tus archivos", q_raw), sub: "Explorador", glyph: '\u{E8B7}', icon_path: None, action: Action::Open(format!("search-ms:query={}", enc(&q_raw))) });
        out.push(Row { title: format!("Buscar “{}” en la web", q_raw), sub: "Navegador", glyph: '\u{E774}', icon_path: None, action: Action::Open(format!("https://www.google.com/search?q={}", enc(&q_raw))) });
        s.rows = out;
        s.sel = 0;
    });
}

fn run(i: usize) {
    let Some((act, h)) = with(|s| s.rows.get(i).map(|r| (r.action.clone(), s.hwnd))).flatten() else { return };
    if let Action::Copy(v) = &act {
        input::set_clipboard_text(h, v);
        close();
        return;
    }
    close();
    match act {
        Action::Open(t) if t == "::activity" => crate::activity::open(),
        Action::Open(t) if t == "::finder" => crate::finder::open(None),
        Action::Open(t) if t == "::optimize" => crate::optimize::open(),
        Action::Open(t) if t == "::services" => crate::services::open(),
        Action::Open(t) if t == "::turbo" => crate::turbo::open(),
        Action::Open(t) if t == "::settings" => crate::settings::open(),
        Action::Open(t) if t == "::focus" => crate::focus::open(),
        Action::Open(t) if t == "::clock" => crate::clockapp::open(),
        Action::Open(t) => ui::open(&t),
        Action::Lock => ui::press(&[ui::VK_LWIN, b'L']),
        Action::Sleep => unsafe {
            windows_sys::Win32::System::Power::SetSuspendState(0, 0, 0);
        },
        Action::Restart => {
            if ui::confirm(std::ptr::null_mut(), "¿Seguro que quieres reiniciar? Guarda tu trabajo antes.") {
                ui::run_hidden("shutdown.exe", "/r /t 0");
            }
        }
        Action::Shutdown => {
            if ui::confirm(std::ptr::null_mut(), "¿Seguro que quieres apagar? Guarda tu trabajo antes.") {
                ui::run_hidden("shutdown.exe", "/s /t 0");
            }
        }
        Action::Copy(_) => {}
    }
}

fn draw() {
    let missing = with(|s| {
        if !s.open {
            return false;
        }
        let mi = s.mon;
        let dpi = ui::dpi_of_monitor(&mi);
        let light = util::light_theme();
        let th = render::theme(light);
        let w = 680.0 * dpi;
        let top_h = 58.0 * dpi;
        let row_h = 46.0 * dpi;
        let n = s.rows.len();
        let h = top_h + if n > 0 { 8.0 * dpi + n as f32 * row_h + 8.0 * dpi } else { 0.0 };
        let (wi, hi) = (w.ceil() as u32, h.ceil() as u32);
        let surf = s.surface.get_or_insert_with(|| Surface::new(wi, hi));
        if surf.width() != wi || surf.height() != hi {
            *surf = Surface::new(wi, hi);
        }
        let pm = surf.canvas();
        pm.fill(tiny_skia::Color::TRANSPARENT);
        let rad = 16.0 * dpi;
        render::fill_rounded(pm, (0.5, 0.5, w - 1.0, h - 1.0), rad, th.panel);
        render::stroke_rounded(pm, (0.5, 0.5, w - 1.0, h - 1.0), rad, 1.0, th.edge);
        // lupa + texto
        text::draw_centered(pm, Face::Icons, '\u{E721}', 30.0 * dpi, top_h / 2.0, 20.0 * dpi, th.dim);
        let fs = 22.0 * dpi;
        let tx = 56.0 * dpi;
        if s.input.text.is_empty() {
            text::draw_mid(pm, Face::Regular, "Buscar en Spotlight", tx, 0.0, top_h, fs, th.dim);
        } else {
            let shown = s.input.text.clone();
            let tw = text::measure(Face::Regular, &shown, fs);
            let max = w - tx - 20.0 * dpi;
            // si es muy largo, se ve el final (lo que vas escribiendo)
            let off = if tw > max { tw - max } else { 0.0 };
            text::draw_mid(pm, Face::Regular, &shown, tx - off, 0.0, top_h, fs, th.fg);
            // rayita donde escribes
            render::fill_rect(pm, (tx - off + tw + 2.0 * dpi, top_h * 0.28, 1.6 * dpi, top_h * 0.44), th.select);
        }
        let mut rects = Vec::new();
        let mut missing = false;
        if n > 0 {
            render::fill_rect(pm, (0.0, top_h, w, 1.0), th.edge);
            for (i, r) in s.rows.iter().enumerate() {
                let y = top_h + 8.0 * dpi + i as f32 * row_h;
                let rr = (8.0 * dpi, y, w - 16.0 * dpi, row_h);
                let selected = i == s.sel;
                if selected {
                    render::fill_rounded(pm, rr, 9.0 * dpi, th.select);
                }
                let fg = if selected { [255, 255, 255, 255] } else { th.fg };
                let dim = if selected { [255, 255, 255, 190] } else { th.dim };
                let isz = 30.0 * dpi;
                let ix = 20.0 * dpi;
                let iy = y + (row_h - isz) / 2.0;
                match &r.icon_path {
                    Some(p) => {
                        if let Some(px) = s.icons.get(p) {
                            render::draw_icon(pm, &px, (ix, iy, isz, isz), 1.0);
                        } else if !s.icons.has(p) {
                            missing = true;
                        }
                    }
                    None => text::draw_centered(pm, Face::Icons, r.glyph, ix + isz / 2.0, iy + isz / 2.0, 18.0 * dpi, fg),
                }
                let fs = 15.0 * dpi;
                let sub_w = text::measure(Face::Regular, r.sub, 13.0 * dpi);
                let title = text::ellipsize(Face::Regular, &r.title, fs, w - 90.0 * dpi - sub_w - 30.0 * dpi);
                text::draw_mid(pm, Face::Regular, &title, ix + isz + 14.0 * dpi, y, row_h, fs, fg);
                text::draw_mid(pm, Face::Regular, r.sub, w - 24.0 * dpi - sub_w, y, row_h, 13.0 * dpi, dim);
                rects.push(rr);
            }
        }
        s.row_rects = rects;
        let x = mi.left + ((mi.right - mi.left) - wi as i32) / 2;
        let y = mi.top + ((mi.bottom - mi.top) as f32 * 0.22) as i32;
        surf.show(s.hwnd, x, y);
        missing
    })
    .unwrap_or(false);
    if missing {
        if let Some(h) = with(|s| s.hwnd) {
            unsafe { SetTimer(h, TIMER_ICONS, 1, None) };
        }
    }
}

/// carga unos cuantos iconos que faltan (de a poquito para que escribir no se trabe)
fn load_some_icons() {
    with(|s| {
        let dpi = ui::dpi_of(s.hwnd);
        s.icons.set_size((64.0 * dpi.min(2.0)) as i32);
        let paths: Vec<String> = s.rows.iter().filter_map(|r| r.icon_path.clone()).filter(|p| !s.icons.has(p)).collect();
        for p in paths {
            s.icons.load(&p);
        }
    });
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    match msg {
        WM_HOTKEY if wp as i32 == HK_SPOT => {
            toggle();
            0
        }
        WM_FILES_READY => {
            // llegaron los archivos: se agregan sin mover lo que ya elegiste
            let sel = with(|s| s.sel).unwrap_or(0);
            recompute();
            with(|s| s.sel = sel.min(s.rows.len().saturating_sub(1)));
            draw();
            0
        }
        WM_ICONS_READY => {
            draw();
            0
        }
        WM_APPS_READY => {
            if with(|s| s.open).unwrap_or(false) {
                recompute();
                draw();
            }
            0
        }
        WM_TIMER if wp == TIMER_ICONS => {
            KillTimer(hwnd, TIMER_ICONS);
            load_some_icons();
            0
        }
        WM_CHAR => {
            let changed = with(|s| s.input.on_char(hwnd, wp as u32)).unwrap_or(false);
            if changed {
                recompute();
                draw();
            }
            0
        }
        WM_KEYDOWN => {
            match wp as u32 {
                0x1B => close(),
                0x0D => {
                    let i = with(|s| s.sel).unwrap_or(0);
                    run(i);
                }
                0x26 | 0x28 => {
                    with(|s| {
                        let n = s.rows.len();
                        if n > 0 {
                            s.sel = if wp == 0x28 { (s.sel + 1) % n } else { (s.sel + n - 1) % n };
                        }
                    });
                    draw();
                }
                _ => return DefWindowProcW(hwnd, msg, wp, lp),
            }
            0
        }
        WM_LBUTTONUP => {
            let (x, y) = ui::lparam_xy(lp);
            if let Some(Some(i)) = with(|s| s.row_rects.iter().position(|r| x >= r.0 && x <= r.0 + r.2 && y >= r.1 && y <= r.1 + r.3)) {
                run(i);
            }
            0
        }
        WM_ACTIVATE => {
            // le diste clic en otra parte: se cierra, como en Mac
            if wp & 0xFFFF == 0 {
                close();
            }
            0
        }
        WM_DPICHANGED => 0, // otra escala de pantalla: el dibujo ya va al tamaño correcto
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
