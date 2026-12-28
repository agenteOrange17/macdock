// Servicios de Windows que se pueden apagar sin romper nada (lista revisada a mano), explicados en palabras
// simples para que TU decidas segun lo que usas. Nada se apaga solo.
// - Antes de cambiar uno, se guarda como estaba (servicios-originales.txt) y "Regresar todo" lo deja igual.
// - Cambiar servicios pide permiso de administrador: Windows pregunta una vez por cada grupo de cambios.
// - Nunca se tocan los servicios importantes del sistema.

use std::cell::RefCell;
use std::collections::HashMap;

use windows_sys::Win32::Foundation::{CloseHandle, HWND};
use windows_sys::Win32::System::Services::{
    CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceConfigW, QueryServiceStatus, QUERY_SERVICE_CONFIGW, SERVICE_STATUS,
};
use windows_sys::Win32::System::Threading::{WaitForSingleObject, INFINITE};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::macwin::{self, R};
use crate::render::{self, Surface};
use crate::text::{self, Face};
use crate::{ui, util};

const WM_APPLIED: u32 = WM_APP + 60;

/// (nombre, explicacion, servicios de Windows que lo forman)
const LIST: &[(&str, &str, &[&str])] = &[
    ("Datos de uso que se envían a Microsoft", "Telemetría. No afecta nada que tú uses.", &["DiagTrack", "dmwappushservice"]),
    ("Servicios de Xbox", "Apágalo si no juegas con la app Xbox o Game Pass ni usas control de Xbox. Steam y Riot no lo necesitan.", &["XblAuthManager", "XblGameSave", "XboxNetApiSvc", "XboxGipSvc"]),
    ("Impresoras", "Apágalo si no tienes impresora ni imprimes a PDF desde el menú Imprimir.", &["Spooler"]),
    ("Fax", "Casi nadie lo usa.", &["Fax"]),
    ("Precarga de apps (SysMain)", "Con disco rápido (SSD) casi no ayuda y a veces usa mucho disco.", &["SysMain"]),
    ("Índice de búsqueda de Windows", "Acelera la búsqueda del menú Inicio. Spotlight de MacDock no lo necesita.", &["WSearch"]),
    ("Mapas sin conexión", "Descarga mapas para la app Mapas de Windows.", &["MapsBroker"]),
    ("Ubicación", "Apágalo si ninguna app necesita saber dónde estás (mapas, clima automático).", &["lfsvc"]),
    ("Bluetooth", "Apágalo solo si no usas audífonos, controles, mouse ni teclado Bluetooth.", &["bthserv", "BTAGService"]),
    ("Informes de errores a Microsoft", "Manda reportes cuando una app se cierra sola.", &["WerSvc"]),
    ("Asistente de compatibilidad", "Avisos sobre programas viejos.", &["PcaSvc"]),
    ("Compartir internet (zona Wi-Fi)", "Para convertir esta compu en un punto de acceso Wi-Fi.", &["icssvc"]),
    ("Pagos y NFC", "Pagos con NFC; las compus casi nunca lo tienen.", &["SEMgrSvc"]),
    ("Modo demostración de tienda", "Solo para compus de exhibición.", &["RetailDemo"]),
    ("Compartir música de Windows Media Player", "Comparte tu biblioteca en la red de la casa.", &["WMPNetworkSvc"]),
    ("Programa Windows Insider", "Versiones de prueba de Windows.", &["wisvc"]),
    ("Registro remoto", "Cambiar ajustes de esta compu desde otra; casi nadie lo usa.", &["RemoteRegistry"]),
    ("Seguimiento de accesos directos en red", "Arregla accesos directos a archivos de otras compus de la red.", &["TrkWks"]),
];

#[derive(Clone)]
struct Item {
    exists: Vec<&'static str>,
    on: bool,      // no esta deshabilitado
    running: bool, // corriendo ahorita
    want: Option<bool>,
}

struct Sv {
    hwnd: HWND,
    open: bool,
    items: Vec<Item>,
    scroll: usize,
    hits: Vec<(R, i32)>, // >=0 fila, -1 cerrar, -2 aplicar, -3 regresar todo
    hover_close: bool,
    working: bool,
    surface: Option<Surface>,
    pos: (i32, i32),
    d: f32,
}

thread_local! {
    static SV: RefCell<Option<Sv>> = const { RefCell::new(None) };
}

fn with<R2>(f: impl FnOnce(&mut Sv) -> R2) -> Option<R2> {
    SV.with(|b| b.try_borrow_mut().ok().and_then(|mut b| b.as_mut().map(f)))
}

fn backup_path() -> std::path::PathBuf {
    util::data_dir().join("servicios-originales.txt")
}

fn backup() -> HashMap<String, u32> {
    std::fs::read_to_string(backup_path())
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_once('=').and_then(|(k, v)| v.trim().parse().ok().map(|n| (k.trim().to_string(), n))))
        .collect()
}

fn save_backup(b: &HashMap<String, u32>) {
    let lines: Vec<String> = b.iter().map(|(k, v)| format!("{}={}", k, v)).collect();
    let _ = std::fs::create_dir_all(util::data_dir());
    let _ = std::fs::write(backup_path(), lines.join("\r\n") + "\r\n");
}

/// (como arranca: 2 solo, 3 a mano, 4 deshabilitado; si esta corriendo). None = no existe en esta compu
fn query(name: &str) -> Option<(u32, bool)> {
    unsafe {
        let scm = OpenSCManagerW(std::ptr::null(), std::ptr::null(), 0x0001 /* conectar */);
        if scm.is_null() {
            return None;
        }
        let svc = OpenServiceW(scm, util::wide(name).as_ptr(), 0x0001 | 0x0004 /* leer config y estado */);
        if svc.is_null() {
            CloseServiceHandle(scm);
            return None;
        }
        let mut buf = vec![0u8; 8192];
        let mut need = 0u32;
        let mut start = 3;
        if QueryServiceConfigW(svc, buf.as_mut_ptr() as *mut QUERY_SERVICE_CONFIGW, buf.len() as u32, &mut need) != 0 {
            start = (*(buf.as_ptr() as *const QUERY_SERVICE_CONFIGW)).dwStartType;
        }
        let mut st: SERVICE_STATUS = std::mem::zeroed();
        let running = QueryServiceStatus(svc, &mut st) != 0 && st.dwCurrentState == 4;
        CloseServiceHandle(svc);
        CloseServiceHandle(scm);
        Some((start, running))
    }
}

fn read_all() -> Vec<Item> {
    LIST.iter()
        .map(|(_, _, names)| {
            let mut exists = Vec::new();
            let (mut on, mut running) = (false, false);
            for n in names.iter() {
                if let Some((start, run)) = query(n) {
                    exists.push(*n);
                    on |= start != 4;
                    running |= run;
                }
            }
            Item { exists, on, running, want: None }
        })
        .collect()
}

const W: f32 = 640.0;
const H: f32 = 720.0;

pub fn open() {
    let hwnd = match with(|s| s.hwnd) {
        Some(h) => h,
        None => {
            let h = ui::layered_window("MacDockRustServices", proc_, true);
            macwin::not_topmost(h);
            SV.with(|b| *b.borrow_mut() = Some(Sv { hwnd: h, open: false, items: Vec::new(), scroll: 0, hits: Vec::new(), hover_close: false, working: false, surface: None, pos: (0, 0), d: 1.0 }));
            h
        }
    };
    let mon = ui::cursor_monitor().rcWork;
    let d = ui::dpi_of_monitor(&mon);
    let items = read_all();
    with(|s| {
        s.open = true;
        s.d = d;
        s.items = items;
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
        s.hwnd
    }) {
        unsafe { ShowWindow(h, SW_HIDE) };
    }
}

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
        let mut hits = vec![(macwin::paint_frame(pm, m, pw, ph, d, light, "Servicios de Windows", s.hover_close), -1)];
        let x0 = m + 18.0 * d;
        let cw = pw - 36.0 * d;
        let mut y = m + macwin::BAR_H * d + 12.0 * d;
        text::draw(pm, Face::Regular, "Cosas de Windows que corren aunque no las uses. Apaga solo las que no", x0, y + 14.0 * d, 12.5 * d, th.dim);
        text::draw(pm, Face::Regular, "necesites; se guarda cómo estaba cada una para poder regresarla.", x0, y + 32.0 * d, 12.5 * d, th.dim);
        y += 46.0 * d;
        // mientras juegas
        {
            let card = (x0 - 10.0 * d, y, cw + 20.0 * d, 64.0 * d);
            render::fill_rounded(pm, card, 10.0 * d, if light { [0, 0, 0, 14] } else { [255, 255, 255, 16] });
            let on = crate::gamemode::services_pause_enabled();
            text::draw(pm, Face::Semibold, "Pausar cosas de Windows mientras juegas", x0, y + 24.0 * d, 13.5 * d, th.fg);
            text::draw(pm, Face::Regular, "Búsqueda, actualizaciones y descargas de fondo se pausan al jugar", x0, y + 42.0 * d, 11.5 * d, th.dim);
            text::draw(pm, Face::Regular, "y regresan solas al terminar. No se apaga nada para siempre.", x0, y + 57.0 * d, 11.5 * d, th.dim);
            let r = macwin::switch(pm, x0 + cw - 38.0 * d, y + 22.0 * d, on, d, light);
            hits.push((r, -4));
            y += 76.0 * d;
        }
        let row_h = 58.0 * d;
        let foot = 58.0 * d;
        let rows = ((m + ph - foot - y) / row_h).floor().max(1.0) as usize;
        let shown: Vec<usize> = (0..LIST.len()).filter(|i| !s.items.get(*i).map(|it| it.exists.is_empty()).unwrap_or(true)).collect();
        s.scroll = s.scroll.min(shown.len().saturating_sub(rows));
        for (row, &i) in shown.iter().enumerate().skip(s.scroll).take(rows) {
            let it = &s.items[i];
            let ry = y + (row - s.scroll) as f32 * row_h;
            let (name, desc, _) = LIST[i];
            let on = it.want.unwrap_or(it.on);
            text::draw(pm, Face::Semibold, name, x0, ry + 22.0 * d, 13.5 * d, th.fg);
            let desc = text::ellipsize(Face::Regular, desc, 11.5 * d, cw - 150.0 * d);
            text::draw(pm, Face::Regular, &desc, x0, ry + 41.0 * d, 11.5 * d, th.dim);
            let state = match it.want {
                Some(true) => "Se prenderá",
                Some(false) => "Se apagará",
                None if !it.on => "Apagado",
                None if it.running => "Corriendo",
                None => "Prendido",
            };
            let col = if it.want.is_some() { [255, 149, 0, 255] } else { th.dim };
            let sw = text::measure(Face::Regular, state, 11.5 * d);
            text::draw(pm, Face::Regular, state, x0 + cw - 50.0 * d - sw, ry + 33.0 * d, 11.5 * d, col);
            let r = macwin::switch(pm, x0 + cw - 38.0 * d, ry + 18.0 * d, on, d, light);
            hits.push((r, i as i32));
            render::fill_rect(pm, (x0, ry + row_h - 1.0, cw, 1.0), th.edge);
        }
        if shown.len() > rows {
            let more = "(rueda del mouse para ver más)";
            let mw = text::measure(Face::Regular, more, 11.0 * d);
            text::draw(pm, Face::Regular, more, x0 + cw - mw, m + ph - foot + 4.0 * d, 11.0 * d, th.dim);
        }
        // botones
        let by = m + ph - 44.0 * d;
        let pending = s.items.iter().filter(|i| i.want.is_some()).count();
        if s.working {
            text::draw_mid(pm, Face::Regular, "Aplicando… (acepta el permiso de Windows)", x0, by, 28.0 * d, 12.5 * d, th.fg);
        } else {
            let label = if pending > 0 { format!("Aplicar {} cambio{}", pending, if pending == 1 { "" } else { "s" }) } else { "Aplicar cambios".into() };
            let b = macwin::button(pm, x0 + cw - text::measure(Face::Regular, &label, 12.5 * d) - 24.0 * d, by, &label, d, pending > 0, light);
            if pending > 0 {
                hits.push((b, -2));
            }
            if !backup().is_empty() {
                let b2 = macwin::button(pm, x0, by, "Regresar todo como estaba", d, false, light);
                hits.push((b2, -3));
            }
        }
        s.hits = hits;
        surf.show(s.hwnd, s.pos.0, s.pos.1);
    });
}

/// corre los comandos con permiso de administrador (Windows pregunta) y espera en otro hilo
fn run_elevated(cmds: Vec<String>) {
    if cmds.is_empty() {
        return;
    }
    run_elevated_file("cmd.exe".into(), format!("/c {}", cmds.join(" & ")));
}

fn run_elevated_file(file: String, args: String) {
    let Some(h) = with(|s| {
        s.working = true;
        s.hwnd
    }) else { return };
    draw();
    let hu = h as usize;
    std::thread::spawn(move || unsafe {
        let verb = util::wide("runas");
        let file = util::wide(&file);
        let params = util::wide(&args);
        let mut sei: SHELLEXECUTEINFOW = std::mem::zeroed();
        sei.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        sei.fMask = SEE_MASK_NOCLOSEPROCESS;
        sei.lpVerb = verb.as_ptr();
        sei.lpFile = file.as_ptr();
        sei.lpParameters = params.as_ptr();
        sei.nShow = SW_HIDE;
        let ok = ShellExecuteExW(&mut sei) != 0;
        if ok && !sei.hProcess.is_null() {
            WaitForSingleObject(sei.hProcess, INFINITE);
            CloseHandle(sei.hProcess);
        }
        PostMessageW(hu as HWND, WM_APPLIED, ok as usize, 0);
    });
}

fn start_word(start: u32) -> &'static str {
    match start {
        2 => "auto",
        4 => "disabled",
        _ => "demand",
    }
}

fn apply() {
    let Some(items) = with(|s| s.items.clone()) else { return };
    let changes: Vec<(usize, bool)> = items.iter().enumerate().filter_map(|(i, it)| it.want.map(|w| (i, w))).collect();
    if changes.is_empty() {
        return;
    }
    let names: Vec<String> = changes.iter().map(|(i, w)| format!("• {}: {}", LIST[*i].0, if *w { "prender" } else { "apagar" })).collect();
    let Some(h) = with(|s| s.hwnd) else { return };
    if !ui::confirm(h, &format!("Se van a hacer estos cambios en Windows:\n\n{}\n\nWindows te pedirá permiso de administrador. Puedes regresarlos cuando quieras.\n¿Continuar?", names.join("\n"))) {
        return;
    }
    let mut b = backup();
    let mut cmds = Vec::new();
    for (i, want) in changes {
        for n in &items[i].exists {
            let cur = query(n).map(|q| q.0).unwrap_or(3);
            if want {
                let orig = b.get(*n).copied().filter(|v| *v != 4).unwrap_or(3);
                cmds.push(format!("sc config {} start= {}", n, start_word(orig)));
                if orig == 2 {
                    cmds.push(format!("sc start {}", n));
                }
            } else {
                b.entry(n.to_string()).or_insert(cur); // como estaba antes de apagarlo
                cmds.push(format!("sc config {} start= disabled", n));
                cmds.push(format!("sc stop {}", n));
            }
        }
    }
    save_backup(&b);
    run_elevated(cmds);
}

/// da (o quita) permiso para que MacDock pueda pausar esas cosas de Windows mientras juegas sin preguntar cada vez.
/// Se guardan los permisos originales para regresarlos tal cual.
fn toggle_game_pause() {
    let Some(h) = with(|s| s.hwnd) else { return };
    let perms = crate::gamemode::perms_file();
    let enable = !crate::gamemode::services_pause_enabled();
    let q = if enable {
        "Mientras juegas, MacDock pausará la búsqueda de Windows, las actualizaciones, las descargas de fondo, la telemetría y los informes de errores. Al terminar de jugar regresan solas.\n\nPara poder hacerlo sin preguntarte en medio del juego, Windows te pedirá permiso de administrador una sola vez. Lo puedes quitar cuando quieras.\n¿Activarlo?"
    } else {
        "¿Quitar la pausa de cosas de Windows al jugar? Los permisos regresan como estaban.\n\nWindows te pedirá permiso de administrador."
    };
    if !ui::confirm(h, q) {
        return;
    }
    let names = crate::gamemode::PAUSE_SERVICES.iter().map(|n| format!("'{}'", n)).collect::<Vec<_>>().join(",");
    let out = perms.to_string_lossy().replace('\'', "''");
    let script = if enable {
        format!(
            r#"$ErrorActionPreference = 'SilentlyContinue'
$ace = '(A;;RPWPLCRC;;;IU)'
$lines = @()
foreach ($n in @({names})) {{
  $sd = ((& sc.exe sdshow $n) | Where-Object {{ $_ -match 'D:' }} | Select-Object -First 1)
  if (-not $sd) {{ continue }}
  $sd = $sd.Trim()
  $orig = $sd.Replace($ace, '')
  $i = $orig.IndexOf('S:(')
  if ($i -ge 0) {{ $new = $orig.Substring(0, $i) + $ace + $orig.Substring($i) }} else {{ $new = $orig + $ace }}
  & sc.exe sdset $n $new | Out-Null
  if ($LASTEXITCODE -eq 0) {{ $lines += "$n=$orig" }}
}}
if ($lines.Count -gt 0) {{ Set-Content -LiteralPath '{out}' -Value $lines -Encoding ASCII }}
"#
        )
    } else {
        format!(
            r#"$ErrorActionPreference = 'SilentlyContinue'
foreach ($l in (Get-Content -LiteralPath '{out}')) {{
  $p = $l.Split('=', 2)
  if ($p.Count -eq 2) {{ & sc.exe sdset $p[0] $p[1] | Out-Null }}
}}
Remove-Item -LiteralPath '{out}'
"#
        )
    };
    let _ = std::fs::create_dir_all(util::data_dir());
    let ps1 = util::data_dir().join("permisos-juego.ps1");
    if std::fs::write(&ps1, script).is_err() {
        return;
    }
    if !enable {
        crate::gamemode::resume_services_now(); // lo que estuviera pausado regresa antes de quitar el permiso
    }
    run_elevated_file("powershell.exe".into(), format!("-NoProfile -ExecutionPolicy Bypass -File \"{}\"", ps1.to_string_lossy()));
}

fn restore_all() {
    let b = backup();
    if b.is_empty() {
        return;
    }
    let Some(h) = with(|s| s.hwnd) else { return };
    if !ui::confirm(h, "¿Regresar todos los servicios como estaban antes de que MacDock los cambiara?\n\nWindows te pedirá permiso de administrador.") {
        return;
    }
    let mut cmds = Vec::new();
    for (n, start) in &b {
        cmds.push(format!("sc config {} start= {}", n, start_word(*start)));
        if *start == 2 {
            cmds.push(format!("sc start {}", n));
        }
    }
    // cuando termine bien, el respaldo ya no hace falta
    let _ = std::fs::write(util::data_dir().join("servicios-regresar.txt"), "1");
    run_elevated(cmds);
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
            let hit = with(|s| if s.working { None } else { s.hits.iter().find(|(r, _)| macwin::inside(*r, x, y)).map(|h| h.1) }).flatten();
            match hit {
                Some(-1) => close(),
                Some(-2) => apply(),
                Some(-3) => restore_all(),
                Some(-4) => toggle_game_pause(),
                Some(i) if i >= 0 => {
                    with(|s| {
                        if let Some(it) = s.items.get_mut(i as usize) {
                            let now = it.want.unwrap_or(it.on);
                            let next = !now;
                            it.want = if next == it.on { None } else { Some(next) };
                        }
                    });
                    draw();
                }
                _ => {}
            }
            0
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp >> 16) & 0xFFFF) as i16;
            with(|s| {
                if delta > 0 {
                    s.scroll = s.scroll.saturating_sub(1);
                } else {
                    s.scroll += 1;
                }
            });
            draw();
            0
        }
        WM_KEYDOWN if wp == 0x1B => {
            close();
            0
        }
        WM_APPLIED => {
            let restored = util::data_dir().join("servicios-regresar.txt");
            if restored.exists() {
                let _ = std::fs::remove_file(&restored);
                if wp != 0 {
                    let _ = std::fs::remove_file(backup_path());
                }
            }
            let items = read_all();
            with(|s| {
                s.working = false;
                s.items = items;
            });
            draw();
            if wp == 0 {
                ui::confirm(hwnd, "No se hicieron los cambios (no se dio el permiso de administrador).");
            }
            0
        }
        WM_DPICHANGED => 0,
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
