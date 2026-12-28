// Apps en segundo plano (los iconos de la bandeja, junto al reloj de Windows) dibujadas en la barra de arriba,
// como los iconos de la barra de Mac. Windows no deja "presionar" los iconos de otra app, asi que la lista sale
// de lo que Windows recuerda de cada icono (programa, nombre e imagen) y solo se muestran las apps abiertas.
// Clic: abrir la app (o su ventana) o forzar su salida.

use std::collections::HashMap;

use tiny_skia::Pixmap;
use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::{CloseHandle, HWND, LPARAM};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
use windows_sys::Win32::UI::Shell::SHGetKnownFolderPath;
use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindow, GetWindowTextLengthW, IsWindowVisible, GW_OWNER};

use crate::{shell, util};

const ROOT: &str = r"Control Panel\NotifyIconSettings";

type Prepared = (Option<(Pixmap, Pixmap)>, Option<Pixmap>);

thread_local! {
    static ICONS: std::cell::RefCell<HashMap<String, Prepared>> = std::cell::RefCell::new(HashMap::new());
}

pub struct TrayApp {
    pub name: String,
    pub exe: String,
    pub special: Option<&'static str>,
    pub pids: Vec<u32>,
    /// icono de un solo color (version para fondo claro y para fondo oscuro), o a color
    pub mono: Option<(Pixmap, Pixmap)>,
    pub color: Option<Pixmap>,
}

fn running() -> HashMap<String, Vec<u32>> {
    let mut map: HashMap<String, Vec<u32>> = HashMap::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap.is_null() || snap as isize == -1 {
            return map;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(snap, &mut e) != 0 {
            loop {
                if e.th32ProcessID > 4 {
                    let p = util::process_path(e.th32ProcessID).to_lowercase();
                    if !p.is_empty() {
                        map.entry(p).or_default().push(e.th32ProcessID);
                    }
                }
                if Process32NextW(snap, &mut e) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
    }
    map
}

fn parse_guid(s: &str) -> Option<GUID> {
    let s = s.trim_matches(|c| c == '{' || c == '}');
    let p: Vec<&str> = s.split('-').collect();
    if p.len() != 5 || p[3].len() != 4 || p[4].len() != 12 {
        return None;
    }
    let tail = format!("{}{}", p[3], p[4]);
    let mut d4 = [0u8; 8];
    for (i, b) in d4.iter_mut().enumerate() {
        *b = u8::from_str_radix(&tail[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(GUID { data1: u32::from_str_radix(p[0], 16).ok()?, data2: u16::from_str_radix(p[1], 16).ok()?, data3: u16::from_str_radix(p[2], 16).ok()?, data4: d4 })
}

/// las rutas vienen como "{carpeta conocida}\resto": se convierten a la ruta de verdad
fn resolve(p: &str) -> String {
    if p.starts_with('{') {
        if let Some(end) = p.find('}') {
            if let Some(g) = parse_guid(&p[..=end]) {
                unsafe {
                    let mut out: *mut u16 = std::ptr::null_mut();
                    if SHGetKnownFolderPath(&g, 0, std::ptr::null_mut(), &mut out) == 0 && !out.is_null() {
                        let mut n = 0;
                        while *out.add(n) != 0 {
                            n += 1;
                        }
                        let folder = util::from_wide(std::slice::from_raw_parts(out, n));
                        CoTaskMemFree(out as *const _);
                        return format!("{}\\{}", folder, p[end + 1..].trim_start_matches('\\'));
                    }
                }
            }
        }
        return String::new();
    }
    // %variables%
    let mut s = p.to_string();
    for var in ["SystemRoot", "ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA", "APPDATA", "USERPROFILE", "windir"] {
        if let Ok(v) = std::env::var(var) {
            s = s.replace(&format!("%{}%", var), &v);
        }
    }
    s
}

/// icono con fondo transparente = se dibuja de un solo color (como en Mac); si es un cuadro lleno, a color
fn prepare(px: Pixmap) -> Prepared {
    let data = px.data();
    let total = (px.width() * px.height()) as usize;
    let opaque = data.chunks(4).filter(|p| p[3] > 200).count();
    if (opaque as f32) < total as f32 * 0.62 {
        let tint = |c: u8| {
            let mut out = px.clone();
            for p in out.data_mut().chunks_mut(4) {
                let a = p[3] as u16;
                let v = (c as u16 * a / 255) as u8;
                p[0] = v;
                p[1] = v;
                p[2] = v;
            }
            out
        };
        (Some((tint(30), tint(245))), None)
    } else {
        (None, Some(px))
    }
}

/// None = esta version de Windows no guarda la lista (Windows 10)
pub fn read() -> Option<Vec<TrayApp>> {
    let subs = util::reg_subkeys(ROOT);
    if subs.is_empty() {
        return None;
    }
    let run = running();
    let mut list: Vec<TrayApp> = Vec::new();
    let mut names = HashMap::new();
    for sub in subs {
        let key = format!(r"{}\{}", ROOT, sub);
        let exe = resolve(&util::reg_get_string(&key, "ExecutablePath").unwrap_or_default());
        if exe.is_empty() {
            continue;
        }
        let tip = util::reg_get_string(&key, "InitialTooltip").unwrap_or_default();
        let tip = tip.lines().next().unwrap_or("").trim().to_string();
        let file = std::path::Path::new(&exe).file_name().map(|f| f.to_string_lossy().to_lowercase()).unwrap_or_default();
        let mut special = None;
        let mut pids = Vec::new();
        let mut name = None;
        if file == "explorer.exe" {
            // los demas iconos del propio Windows ya estan en la barra (red, volumen, bateria)
            if !tip.to_lowercase().contains("bluetooth") {
                continue;
            }
            special = Some("ms-settings:bluetooth");
            name = Some("Bluetooth".to_string());
        } else {
            match run.get(&exe.to_lowercase()) {
                Some(p) => pids = p.clone(),
                None => continue, // solo apps abiertas
            }
            if file == "securityhealthsystray.exe" {
                special = Some("windowsdefender:");
                name = Some("Seguridad de Windows".into());
            }
        }
        let id = special.map(String::from).unwrap_or_else(|| exe.to_lowercase());
        if list.iter().any(|a| a.special.map(String::from).unwrap_or_else(|| a.exe.to_lowercase()) == id) {
            continue;
        }
        let name = name.unwrap_or_else(|| {
            let n = crate::sysinfo::app_name(&exe, &mut names);
            if n.chars().count() > 24 && !tip.is_empty() && tip.chars().count() <= 24 { tip.clone() } else { n }
        });
        // Windows guarda una imagen PNG de cada icono; se prepara una sola vez y se guarda
        let (mono, color) = ICONS.with(|c| {
            let mut c = c.borrow_mut();
            c.entry(sub.clone())
                .or_insert_with(|| {
                    let px = util::reg_get_binary(false, &key, "IconSnapshot").and_then(|b| Pixmap::decode_png(&b).ok()).or_else(|| shell::image(&exe, 32));
                    match px {
                        Some(p) => prepare(p),
                        None => (None, None),
                    }
                })
                .clone()
        });
        list.push(TrayApp { name, exe, special, pids, mono, color });
        if list.len() >= 12 {
            break;
        }
    }
    list.sort_by_key(|a| a.name.to_lowercase());
    Some(list)
}

fn window_of(pids: &[u32]) -> Option<HWND> {
    struct C<'a> {
        pids: &'a [u32],
        found: HWND,
    }
    unsafe extern "system" fn cb(h: HWND, l: LPARAM) -> i32 {
        let c = &mut *(l as *mut C);
        if IsWindowVisible(h) != 0 && GetWindowTextLengthW(h) > 0 && GetWindow(h, GW_OWNER).is_null() && c.pids.contains(&util::window_pid(h)) {
            c.found = h;
            return 0;
        }
        1
    }
    let mut c = C { pids, found: std::ptr::null_mut() };
    unsafe { EnumWindows(Some(cb), &mut c as *mut C as LPARAM) };
    if c.found.is_null() { None } else { Some(c.found) }
}

/// abrir: si tiene ventana, al frente; si no, se vuelve a abrir (asi las apps de la bandeja muestran su ventana)
pub fn open(a: &TrayApp) {
    if let Some(s) = a.special {
        crate::ui::open(s);
        return;
    }
    match window_of(&a.pids) {
        Some(h) => crate::ui::bring_front(h),
        None => crate::ui::open(&a.exe),
    }
}
