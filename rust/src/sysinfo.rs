// Datos de la compu para la barra de arriba: nombre bonito de las apps, bateria, red y hora.

use std::collections::HashMap;
use std::ffi::c_void;

use windows_sys::Win32::NetworkManagement::IpHelper::{GetAdaptersAddresses, IP_ADAPTER_ADDRESSES_LH};
use windows_sys::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;

use crate::util::{from_wide, wide};

/// "Google Chrome" en lugar de "chrome.exe" (lo que dice el propio programa)
pub fn app_name(path: &str, cache: &mut HashMap<String, String>) -> String {
    if let Some(n) = cache.get(path) {
        return n.clone();
    }
    let stem = std::path::Path::new(path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let known = match stem.to_lowercase().as_str() {
        "explorer" => Some("Explorador de archivos"),
        "msedge" => Some("Microsoft Edge"),
        "snippingtool" | "screenclippinghost" => Some("Recortes"),
        "applicationframehost" => None,
        _ => None,
    };
    let name = known.map(String::from).or_else(|| file_description(path)).filter(|s| !s.trim().is_empty() && !s.to_lowercase().ends_with(".exe")).unwrap_or_else(|| {
        let mut c = stem.chars();
        match c.next() {
            Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
            None => String::new(),
        }
    });
    if cache.len() > 200 {
        cache.clear();
    }
    cache.insert(path.to_string(), name.clone());
    name
}

fn file_description(path: &str) -> Option<String> {
    unsafe {
        let p = wide(path);
        let size = GetFileVersionInfoSizeW(p.as_ptr(), std::ptr::null_mut());
        if size == 0 {
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        if GetFileVersionInfoW(p.as_ptr(), 0, size, buf.as_mut_ptr() as *mut c_void) == 0 {
            return None;
        }
        let mut tr: *mut c_void = std::ptr::null_mut();
        let mut len = 0u32;
        let mut langs: Vec<String> = Vec::new();
        if VerQueryValueW(buf.as_ptr() as *const c_void, wide("\\VarFileInfo\\Translation").as_ptr(), &mut tr, &mut len) != 0 && len >= 4 {
            let pairs = std::slice::from_raw_parts(tr as *const u16, (len / 2) as usize);
            for c in pairs.chunks(2) {
                if c.len() == 2 {
                    langs.push(format!("{:04x}{:04x}", c[0], c[1]));
                }
            }
        }
        langs.extend(["040904b0".to_string(), "040904e4".to_string(), "0c0a04b0".to_string()]);
        for l in langs {
            let mut v: *mut c_void = std::ptr::null_mut();
            let mut vlen = 0u32;
            let q = wide(&format!("\\StringFileInfo\\{}\\FileDescription", l));
            if VerQueryValueW(buf.as_ptr() as *const c_void, q.as_ptr(), &mut v, &mut vlen) != 0 && vlen > 1 {
                let s = from_wide(std::slice::from_raw_parts(v as *const u16, vlen as usize));
                let s = s.trim().to_string();
                if !s.is_empty() {
                    return Some(s);
                }
            }
        }
        None
    }
}

pub struct Battery {
    pub pct: u8,
    pub plugged: bool,
    pub charging: bool,
}

/// None si la compu no tiene bateria (de escritorio)
pub fn battery() -> Option<Battery> {
    unsafe {
        let mut st: SYSTEM_POWER_STATUS = std::mem::zeroed();
        if GetSystemPowerStatus(&mut st) == 0 {
            return None;
        }
        if st.BatteryFlag == 128 || st.BatteryFlag == 255 || st.BatteryLifePercent > 100 {
            return None;
        }
        Some(Battery { pct: st.BatteryLifePercent, plugged: st.ACLineStatus == 1, charging: st.BatteryFlag & 8 != 0 })
    }
}

/// (hay internet, es por Wi-Fi)
pub fn network() -> (bool, bool) {
    unsafe {
        let mut size: u32 = 16 * 1024;
        for _ in 0..3 {
            let mut buf = vec![0u8; size as usize];
            let p = buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH;
            // 0x80 = con puerta de enlace; 0x2|0x4|0x8 = sin datos que no usamos
            let r = GetAdaptersAddresses(0, 0x80 | 0x2 | 0x4 | 0x8, std::ptr::null(), p, &mut size);
            if r == 111 {
                continue; // no cupo: se pide mas grande
            }
            if r != 0 {
                return (false, false);
            }
            let mut a = p;
            let (mut any, mut wifi) = (false, false);
            while !a.is_null() {
                let ad = &*a;
                if ad.OperStatus == 1 && !ad.FirstGatewayAddress.is_null() && ad.IfType != 24 {
                    any = true;
                    if ad.IfType == 71 {
                        wifi = true;
                    } else {
                        // si hay cable, se muestra el cable
                        return (true, false);
                    }
                }
                a = ad.Next;
            }
            return (any, wifi);
        }
        (false, false)
    }
}

/// "dom 27 dic   17:50"
pub fn clock_text() -> String {
    unsafe {
        let mut t: windows_sys::Win32::Foundation::SYSTEMTIME = std::mem::zeroed();
        GetLocalTime(&mut t);
        let d = ["dom", "lun", "mar", "mié", "jue", "vie", "sáb"];
        let m = ["ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sept", "oct", "nov", "dic"];
        format!("{} {} {}   {:02}:{:02}", d[(t.wDayOfWeek as usize) % 7], t.wDay, m[((t.wMonth as usize).max(1) - 1) % 12], t.wHour, t.wMinute)
    }
}

/// milisegundos que faltan para el siguiente minuto (para que el reloj cambie justo a tiempo)
pub fn ms_to_next_minute() -> u32 {
    unsafe {
        let mut t: windows_sys::Win32::Foundation::SYSTEMTIME = std::mem::zeroed();
        GetLocalTime(&mut t);
        let ms = (60 - t.wSecond as u32) * 1000 - t.wMilliseconds as u32;
        ms.clamp(200, 60_000) + 50
    }
}
