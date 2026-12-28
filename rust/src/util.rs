// Pequeñas ayudas: texto de Windows (UTF-16), carpetas, registro y procesos.

use std::path::PathBuf;

use windows_sys::Win32::Foundation::{CloseHandle, HWND, MAX_PATH};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_SZ,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

/// texto de Rust -> texto de Windows terminado en cero
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn from_wide(buf: &[u16]) -> String {
    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..n])
}

/// %LOCALAPPDATA%\MacDock (la misma carpeta que usa el MacDock clasico: apps ancladas, orden, etc.)
pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    base.join("MacDock")
}

/// ruta completa del programa de un proceso
pub fn process_path(pid: u32) -> String {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return String::new();
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len) != 0;
        CloseHandle(h);
        if ok { from_wide(&buf[..len as usize]) } else { String::new() }
    }
}

pub fn window_pid(h: HWND) -> u32 {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(h, &mut pid) };
    pid
}

pub fn my_pid() -> u32 {
    unsafe { GetCurrentProcessId() }
}

/// ¿esta corriendo un programa con este nombre (sin contar este proceso)?
pub fn process_running(exe_name: &str) -> bool {
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap.is_null() || snap as isize == -1 {
            return false;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let me = my_pid();
        let mut found = false;
        if Process32FirstW(snap, &mut e) != 0 {
            loop {
                if e.th32ProcessID != me && from_wide(&e.szExeFile).eq_ignore_ascii_case(exe_name) {
                    found = true;
                    break;
                }
                if Process32NextW(snap, &mut e) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
        found
    }
}

// ---------- registro (solo HKEY_CURRENT_USER) ----------

pub fn reg_get_string(key: &str, name: &str) -> Option<String> {
    unsafe {
        let mut hk: HKEY = std::ptr::null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, wide(key).as_ptr(), 0, KEY_READ, &mut hk) != 0 {
            return None;
        }
        let mut buf = vec![0u16; MAX_PATH as usize * 2];
        let mut size = (buf.len() * 2) as u32;
        let mut kind = 0u32;
        let r = RegQueryValueExW(hk, wide(name).as_ptr(), std::ptr::null(), &mut kind, buf.as_mut_ptr() as *mut u8, &mut size);
        RegCloseKey(hk);
        if r == 0 { Some(from_wide(&buf)) } else { None }
    }
}

pub fn reg_get_dword(key: &str, name: &str) -> Option<u32> {
    unsafe {
        let mut hk: HKEY = std::ptr::null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, wide(key).as_ptr(), 0, KEY_READ, &mut hk) != 0 {
            return None;
        }
        let mut v = 0u32;
        let mut size = 4u32;
        let mut kind = 0u32;
        let r = RegQueryValueExW(hk, wide(name).as_ptr(), std::ptr::null(), &mut kind, &mut v as *mut u32 as *mut u8, &mut size);
        RegCloseKey(hk);
        if r == 0 { Some(v) } else { None }
    }
}

pub fn reg_set_string(key: &str, name: &str, value: &str) {
    unsafe {
        let mut hk: HKEY = std::ptr::null_mut();
        if RegCreateKeyExW(HKEY_CURRENT_USER, wide(key).as_ptr(), 0, std::ptr::null(), 0, KEY_WRITE, std::ptr::null(), &mut hk, std::ptr::null_mut()) != 0 {
            return;
        }
        let v = wide(value);
        RegSetValueExW(hk, wide(name).as_ptr(), 0, REG_SZ, v.as_ptr() as *const u8, (v.len() * 2) as u32);
        RegCloseKey(hk);
    }
}

pub fn reg_set_dword(key: &str, name: &str, value: u32) {
    unsafe {
        let mut hk: HKEY = std::ptr::null_mut();
        if RegCreateKeyExW(HKEY_CURRENT_USER, wide(key).as_ptr(), 0, std::ptr::null(), 0, KEY_WRITE, std::ptr::null(), &mut hk, std::ptr::null_mut()) != 0 {
            return;
        }
        RegSetValueExW(hk, wide(name).as_ptr(), 0, windows_sys::Win32::System::Registry::REG_DWORD, &value as *const u32 as *const u8, 4);
        RegCloseKey(hk);
    }
}

/// cambia Windows entero a modo claro u oscuro (como el sol/luna de la barra del clasico)
pub fn set_light_theme(light: bool) {
    let k = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
    reg_set_dword(k, "AppsUseLightTheme", light as u32);
    reg_set_dword(k, "SystemUsesLightTheme", light as u32);
    unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::{SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE};
        let s = wide("ImmersiveColorSet");
        let mut r = 0usize;
        SendMessageTimeoutW(HWND_BROADCAST, WM_SETTINGCHANGE, 0, s.as_ptr() as isize, SMTO_ABORTIFHUNG, 1000, &mut r);
    }
}

pub fn reg_delete(key: &str, name: &str) {
    unsafe {
        let mut hk: HKEY = std::ptr::null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, wide(key).as_ptr(), 0, KEY_WRITE, &mut hk) != 0 {
            return;
        }
        RegDeleteValueW(hk, wide(name).as_ptr());
        RegCloseKey(hk);
    }
}

/// tema de las apps: ¿claro?
pub fn light_theme() -> bool {
    reg_get_dword(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", "AppsUseLightTheme") == Some(1)
}

/// anota un error en %LOCALAPPDATA%\MacDock\error-rust.log (para poder revisarlo despues)
pub fn log(msg: &str) {
    use std::io::Write;
    let _ = std::fs::create_dir_all(data_dir());
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(data_dir().join("error-rust.log")) {
        let t = unsafe {
            let mut st: windows_sys::Win32::Foundation::SYSTEMTIME = std::mem::zeroed();
            windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut st);
            format!("{:02}/{:02} {:02}:{:02}", st.wDay, st.wMonth, st.wHour, st.wMinute)
        };
        let _ = writeln!(f, "[{}] {}", t, msg);
    }
}

// animaciones (lupa suave, dock que se desliza, Launchpad que aparece, donas): apagadas de entrada para gastar
// lo menos posible. Se guarda en memoria para no leer el archivo de ajustes en cada cuadro.
static ANIM: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(2); // 2 = aun no se lee

pub fn animations() -> bool {
    use std::sync::atomic::Ordering;
    match ANIM.load(Ordering::Relaxed) {
        2 => {
            let v = setting("animaciones", false);
            ANIM.store(v as u8, Ordering::Relaxed);
            v
        }
        v => v == 1,
    }
}

pub fn set_animations(on: bool) {
    ANIM.store(on as u8, std::sync::atomic::Ordering::Relaxed);
    set_setting("animaciones", on);
}

/// ajustes de la version Rust: %LOCALAPPDATA%\MacDock\rust-ajustes.txt (lineas "clave=valor")
pub fn setting(key: &str, default: bool) -> bool {
    let Ok(s) = std::fs::read_to_string(data_dir().join("rust-ajustes.txt")) else { return default };
    for l in s.lines() {
        if let Some((k, v)) = l.split_once('=') {
            if k.trim() == key {
                return v.trim() == "1";
            }
        }
    }
    default
}

pub fn set_setting(key: &str, on: bool) {
    let path = data_dir().join("rust-ajustes.txt");
    let s = std::fs::read_to_string(&path).unwrap_or_default();
    let mut lines: Vec<String> = s.lines().filter(|l| l.split_once('=').map(|(k, _)| k.trim() != key).unwrap_or(true)).map(String::from).collect();
    lines.push(format!("{}={}", key, on as u8));
    let _ = std::fs::create_dir_all(data_dir());
    let _ = std::fs::write(path, lines.join("\n") + "\n");
}

// ---------- registro: listas y valores binarios (tambien de todo el equipo, solo lectura) ----------

pub fn reg_root(machine: bool) -> HKEY {
    if machine { windows_sys::Win32::System::Registry::HKEY_LOCAL_MACHINE } else { HKEY_CURRENT_USER }
}

/// todos los valores de texto de una llave: (nombre, valor)
pub fn reg_string_values(machine: bool, key: &str) -> Vec<(String, String)> {
    use windows_sys::Win32::System::Registry::{RegEnumValueW, REG_EXPAND_SZ};
    let mut out = Vec::new();
    unsafe {
        let mut hk: HKEY = std::ptr::null_mut();
        if RegOpenKeyExW(reg_root(machine), wide(key).as_ptr(), 0, KEY_READ, &mut hk) != 0 {
            return out;
        }
        let mut i = 0;
        loop {
            let mut name = vec![0u16; 512];
            let mut nlen = name.len() as u32;
            let mut data = vec![0u8; 4096];
            let mut dlen = data.len() as u32;
            let mut kind = 0u32;
            let r = RegEnumValueW(hk, i, name.as_mut_ptr(), &mut nlen, std::ptr::null(), &mut kind, data.as_mut_ptr(), &mut dlen);
            if r != 0 {
                break;
            }
            if kind == REG_SZ || kind == REG_EXPAND_SZ {
                let w: Vec<u16> = data[..dlen as usize].chunks(2).map(|c| u16::from_le_bytes([c[0], *c.get(1).unwrap_or(&0)])).collect();
                out.push((from_wide(&name[..nlen as usize]), from_wide(&w)));
            }
            i += 1;
        }
        RegCloseKey(hk);
    }
    out
}

pub fn reg_get_binary(machine: bool, key: &str, name: &str) -> Option<Vec<u8>> {
    unsafe {
        let mut hk: HKEY = std::ptr::null_mut();
        if RegOpenKeyExW(reg_root(machine), wide(key).as_ptr(), 0, KEY_READ, &mut hk) != 0 {
            return None;
        }
        let n = wide(name);
        let mut size = 0u32;
        let mut kind = 0u32;
        // primero el tamaño, luego los datos (algunos valores, como las imagenes de la bandeja, son grandes)
        if RegQueryValueExW(hk, n.as_ptr(), std::ptr::null(), &mut kind, std::ptr::null_mut(), &mut size) != 0 || size > 4 * 1024 * 1024 {
            RegCloseKey(hk);
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        let r = RegQueryValueExW(hk, n.as_ptr(), std::ptr::null(), &mut kind, buf.as_mut_ptr(), &mut size);
        RegCloseKey(hk);
        if r == 0 {
            buf.truncate(size as usize);
            Some(buf)
        } else {
            None
        }
    }
}

/// nombres de las sub-llaves de una llave del usuario
pub fn reg_subkeys(key: &str) -> Vec<String> {
    use windows_sys::Win32::System::Registry::RegEnumKeyExW;
    let mut out = Vec::new();
    unsafe {
        let mut hk: HKEY = std::ptr::null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, wide(key).as_ptr(), 0, KEY_READ, &mut hk) != 0 {
            return out;
        }
        let mut i = 0;
        loop {
            let mut name = vec![0u16; 256];
            let mut len = name.len() as u32;
            if RegEnumKeyExW(hk, i, name.as_mut_ptr(), &mut len, std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) != 0 {
                break;
            }
            out.push(from_wide(&name[..len as usize]));
            i += 1;
            if i > 500 {
                break;
            }
        }
        RegCloseKey(hk);
    }
    out
}

pub fn reg_set_binary(key: &str, name: &str, data: &[u8]) {
    unsafe {
        let mut hk: HKEY = std::ptr::null_mut();
        if RegCreateKeyExW(HKEY_CURRENT_USER, wide(key).as_ptr(), 0, std::ptr::null(), 0, KEY_WRITE, std::ptr::null(), &mut hk, std::ptr::null_mut()) != 0 {
            return;
        }
        RegSetValueExW(hk, wide(name).as_ptr(), 0, windows_sys::Win32::System::Registry::REG_BINARY, data.as_ptr(), data.len() as u32);
        RegCloseKey(hk);
    }
}

/// ajuste con numero (por ejemplo el tamaño de los iconos)
pub fn setting_num(key: &str, default: i32) -> i32 {
    let Ok(s) = std::fs::read_to_string(data_dir().join("rust-ajustes.txt")) else { return default };
    for l in s.lines() {
        if let Some((k, v)) = l.split_once('=') {
            if k.trim() == key {
                return v.trim().parse().unwrap_or(default);
            }
        }
    }
    default
}

pub fn set_setting_num(key: &str, value: i32) {
    let path = data_dir().join("rust-ajustes.txt");
    let s = std::fs::read_to_string(&path).unwrap_or_default();
    let mut lines: Vec<String> = s.lines().filter(|l| l.split_once('=').map(|(k, _)| k.trim() != key).unwrap_or(true)).map(String::from).collect();
    lines.push(format!("{}={}", key, value));
    let _ = std::fs::create_dir_all(data_dir());
    let _ = std::fs::write(path, lines.join("\n") + "\n");
}

/// carpeta Descargas de verdad (aunque la hayas movido a otro disco)
pub fn downloads_dir() -> String {
    reg_get_string(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Shell Folders", "{374DE290-123F-4565-9164-39C4925E467B}")
        .unwrap_or_else(|| std::env::var("USERPROFILE").map(|u| format!(r"{}\Downloads", u)).unwrap_or_default())
}
