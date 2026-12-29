// Controles de la compu para el Centro de Control: volumen, brillo, No molestar y musica.
// Todo con funciones propias de Windows (nada se instala).

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use windows_sys::core::GUID;
use windows_sys::Win32::Devices::Display::{
    DestroyPhysicalMonitors, GetMonitorBrightness, GetNumberOfPhysicalMonitorsFromHMONITOR, GetPhysicalMonitorsFromHMONITOR, SetMonitorBrightness, PHYSICAL_MONITOR,
};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, POINT};
use windows_sys::Win32::Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTOPRIMARY};
use windows_sys::Win32::Storage::FileSystem::{CreateFileW, OPEN_EXISTING};
use windows_sys::Win32::System::Com::CoCreateInstance;
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{keybd_event, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP};

use crate::util::wide;

// ---------- volumen (Core Audio) ----------

const CLSID_ENUM: GUID = GUID { data1: 0xBCDE0395, data2: 0xE52F, data3: 0x467C, data4: [0x8E, 0x3D, 0xC4, 0x57, 0x92, 0x91, 0x69, 0x2E] };
const IID_ENUM: GUID = GUID { data1: 0xA95664D2, data2: 0x9614, data3: 0x4F35, data4: [0xA7, 0x46, 0xDE, 0x8D, 0xB6, 0x36, 0x17, 0xE6] };
const IID_VOLUME: GUID = GUID { data1: 0x5CDF2C82, data2: 0x841E, data3: 0x4546, data4: [0x97, 0x22, 0x0C, 0xF7, 0x40, 0x78, 0x22, 0x9A] };

unsafe fn vfn(obj: *mut c_void, idx: usize) -> usize {
    *(*(obj as *const *const usize)).add(idx)
}
unsafe fn release(obj: *mut c_void) {
    if !obj.is_null() {
        let f: unsafe extern "system" fn(*mut c_void) -> u32 = std::mem::transmute(vfn(obj, 2));
        f(obj);
    }
}

/// el control de volumen de las bocinas/audifonos que se estan usando
unsafe fn endpoint_volume() -> *mut c_void {
    let mut en: *mut c_void = std::ptr::null_mut();
    if CoCreateInstance(&CLSID_ENUM, std::ptr::null_mut(), 0x17, &IID_ENUM, &mut en) != 0 || en.is_null() {
        return std::ptr::null_mut();
    }
    let get_default: unsafe extern "system" fn(*mut c_void, i32, i32, *mut *mut c_void) -> i32 = std::mem::transmute(vfn(en, 4));
    let mut dev: *mut c_void = std::ptr::null_mut();
    let hr = get_default(en, 0 /* salida */, 1 /* multimedia */, &mut dev);
    release(en);
    if hr != 0 || dev.is_null() {
        return std::ptr::null_mut();
    }
    let activate: unsafe extern "system" fn(*mut c_void, *const GUID, u32, *const c_void, *mut *mut c_void) -> i32 = std::mem::transmute(vfn(dev, 3));
    let mut ep: *mut c_void = std::ptr::null_mut();
    let hr = activate(dev, &IID_VOLUME, 0x17, std::ptr::null(), &mut ep);
    release(dev);
    if hr != 0 { std::ptr::null_mut() } else { ep }
}

/// (volumen 0..1, silenciado)
pub fn volume() -> (f32, bool) {
    unsafe {
        let ep = endpoint_volume();
        if ep.is_null() {
            return (0.5, false);
        }
        let get: unsafe extern "system" fn(*mut c_void, *mut f32) -> i32 = std::mem::transmute(vfn(ep, 9));
        let get_mute: unsafe extern "system" fn(*mut c_void, *mut i32) -> i32 = std::mem::transmute(vfn(ep, 15));
        let mut v = 0.5f32;
        let mut m = 0i32;
        get(ep, &mut v);
        get_mute(ep, &mut m);
        release(ep);
        (v.clamp(0.0, 1.0), m != 0)
    }
}

pub fn set_volume(level: Option<f32>, mute: Option<bool>) {
    unsafe {
        let ep = endpoint_volume();
        if ep.is_null() {
            return;
        }
        let ctx = GUID { data1: 0, data2: 0, data3: 0, data4: [0; 8] };
        if let Some(l) = level {
            let set: unsafe extern "system" fn(*mut c_void, f32, *const GUID) -> i32 = std::mem::transmute(vfn(ep, 7));
            set(ep, l.clamp(0.0, 1.0), &ctx);
        }
        if let Some(m) = mute {
            let set_mute: unsafe extern "system" fn(*mut c_void, i32, *const GUID) -> i32 = std::mem::transmute(vfn(ep, 14));
            set_mute(ep, m as i32, &ctx);
        }
        release(ep);
    }
}

// ---------- brillo: pantalla de laptop o monitor con DDC/CI ----------

static BRIGHT_TARGET: AtomicU32 = AtomicU32::new(u32::MAX);
static BRIGHT_BUSY: AtomicBool = AtomicBool::new(false);

unsafe fn lcd() -> Option<HANDLE> {
    let h = CreateFileW(wide("\\\\.\\LCD").as_ptr(), 0x80000000 | 0x40000000, 3, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut());
    if h.is_null() || h == INVALID_HANDLE_VALUE { None } else { Some(h) }
}

unsafe fn with_monitors<R>(f: impl FnOnce(&[PHYSICAL_MONITOR]) -> Option<R>) -> Option<R> {
    let mon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
    let mut n = 0u32;
    if GetNumberOfPhysicalMonitorsFromHMONITOR(mon, &mut n) == 0 || n == 0 || n > 8 {
        return None;
    }
    let mut v: Vec<PHYSICAL_MONITOR> = vec![std::mem::zeroed(); n as usize];
    if GetPhysicalMonitorsFromHMONITOR(mon, n, v.as_mut_ptr()) == 0 {
        return None;
    }
    let r = f(&v);
    DestroyPhysicalMonitors(n, v.as_ptr());
    r
}

/// brillo 0..1 (None si esta pantalla no deja cambiarlo). Puede tardar: llamalo fuera de la ventana.
pub fn brightness() -> Option<f32> {
    unsafe {
        if let Some(h) = lcd() {
            let mut buf = [0u8; 3];
            let mut ret = 0u32;
            let ok = DeviceIoControl(h, 0x230498, std::ptr::null(), 0, buf.as_mut_ptr() as *mut c_void, 3, &mut ret, std::ptr::null_mut()) != 0 && ret >= 3;
            CloseHandle(h);
            if ok {
                let on_battery = crate::sysinfo::battery().map(|b| !b.plugged).unwrap_or(false);
                let b = if on_battery { buf[2] } else { buf[1] };
                return Some((b as f32 / 100.0).clamp(0.05, 1.0));
            }
        }
        with_monitors(|ms| {
            let (mut min, mut cur, mut max) = (0u32, 0u32, 0u32);
            if GetMonitorBrightness(ms[0].hPhysicalMonitor, &mut min, &mut cur, &mut max) != 0 && max > min {
                return Some(((cur - min) as f32 / (max - min) as f32).clamp(0.05, 1.0));
            }
            None
        })
    }
}

unsafe fn apply_brightness(v: f32) {
    let b = (v.clamp(0.1, 1.0) * 100.0).round() as u8;
    if let Some(h) = lcd() {
        let buf = [3u8, b, b];
        let mut ret = 0u32;
        let ok = DeviceIoControl(h, 0x23049C, buf.as_ptr() as *const c_void, 3, std::ptr::null_mut(), 0, &mut ret, std::ptr::null_mut()) != 0;
        CloseHandle(h);
        if ok {
            return;
        }
    }
    with_monitors(|ms| {
        for m in ms {
            let (mut min, mut cur, mut max) = (0u32, 50u32, 100u32);
            GetMonitorBrightness(m.hPhysicalMonitor, &mut min, &mut cur, &mut max);
            if max <= min {
                min = 0;
                max = 100;
            }
            SetMonitorBrightness(m.hPhysicalMonitor, min + ((max - min) as f32 * v.clamp(0.1, 1.0)).round() as u32);
        }
        Some(())
    });
}

/// cambia el brillo en otro hilo (los monitores tardan en contestar); si mueves rapido, solo se manda el ultimo valor
pub fn set_brightness(v: f32) {
    BRIGHT_TARGET.store((v * 1000.0) as u32, Ordering::SeqCst);
    if BRIGHT_BUSY.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(|| {
        let mut last = u32::MAX;
        loop {
            let t = BRIGHT_TARGET.load(Ordering::SeqCst);
            if t == last {
                break;
            }
            last = t;
            unsafe { apply_brightness(t as f32 / 1000.0) };
        }
        BRIGHT_BUSY.store(false, Ordering::SeqCst);
        // por si llego otro valor justo al terminar
        if BRIGHT_TARGET.load(Ordering::SeqCst) != last {
            set_brightness(BRIGHT_TARGET.load(Ordering::SeqCst) as f32 / 1000.0);
        }
    });
}

// ---------- No molestar (el mismo interruptor que usa Windows 11) ----------

const QUIET_HOURS: u64 = 0x0D83063EA3BF1C75;
type QueryWnf = unsafe extern "system" fn(*const u64, *const c_void, *const c_void, *mut u32, *mut c_void, *mut u32) -> i32;
type UpdateWnf = unsafe extern "system" fn(*const u64, *const c_void, u32, *const c_void, *const c_void, u32, i32) -> i32;

unsafe fn ntdll(name: &str) -> Option<usize> {
    let m = GetModuleHandleW(wide("ntdll.dll").as_ptr());
    if m.is_null() {
        return None;
    }
    let n = std::ffi::CString::new(name).ok()?;
    GetProcAddress(m, n.as_ptr() as *const u8).map(|f| f as usize)
}

pub fn dnd() -> bool {
    unsafe {
        let Some(f) = ntdll("NtQueryWnfStateData") else { return false };
        let f: QueryWnf = std::mem::transmute(f);
        let mut stamp = 0u32;
        let mut buf = [0u8; 4];
        let mut size = 4u32;
        f(&QUIET_HOURS, std::ptr::null(), std::ptr::null(), &mut stamp, buf.as_mut_ptr() as *mut c_void, &mut size) == 0 && size >= 1 && buf[0] != 0
    }
}

pub fn set_dnd(on: bool) -> bool {
    unsafe {
        let Some(f) = ntdll("NtUpdateWnfStateData") else { return false };
        let f: UpdateWnf = std::mem::transmute(f);
        let buf = [on as u8, 0, 0, 0];
        f(&QUIET_HOURS, buf.as_ptr() as *const c_void, 4, std::ptr::null(), std::ptr::null(), 0, 0) == 0
    }
}

// ---------- musica ----------

pub fn media_key(vk: u8) {
    unsafe {
        keybd_event(vk, 0, KEYEVENTF_EXTENDEDKEY, 0);
        keybd_event(vk, 0, KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP, 0);
    }
}
pub const PLAY_PAUSE: u8 = 0xB3;
pub const NEXT: u8 = 0xB0;
pub const PREV: u8 = 0xB1;

pub struct NowPlaying {
    pub title: String,
    pub artist: String,
    pub app: String,
}

/// que esta sonando, por el titulo de la ventana (Spotify, YouTube y YouTube Music en el navegador)
pub fn now_playing() -> Option<NowPlaying> {
    for w in crate::winlist::app_windows_all() {
        let exe = std::path::Path::new(&w.exe).file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
        let title = crate::winlist::title_of(w.hwnd);
        if exe == "spotify" {
            let t = title.trim();
            if t.is_empty() || t.starts_with("Spotify") {
                continue; // en pausa: Spotify solo dice su nombre
            }
            let (artist, song) = t.split_once(" - ").unwrap_or(("", t));
            return Some(NowPlaying { title: song.to_string(), artist: artist.to_string(), app: "Spotify".into() });
        }
        if matches!(exe.as_str(), "chrome" | "msedge" | "brave" | "firefox" | "opera" | "vivaldi") {
            for (mark, app) in [(" - YouTube Music", "YouTube Music"), (" - YouTube", "YouTube")] {
                if let Some(i) = title.find(mark) {
                    let song = title[..i].trim_start_matches(|c: char| c == '(' || c.is_ascii_digit() || c == ')' || c == ' ');
                    return Some(NowPlaying { title: song.to_string(), artist: String::new(), app: app.into() });
                }
            }
        }
    }
    None
}

// ---------- que apps estan sonando (para no ponerlas en modo eficiencia) ----------

const IID_SESSION_MGR2: GUID = GUID { data1: 0x77AA99A0, data2: 0x1BD6, data3: 0x484F, data4: [0x8B, 0xC7, 0x2C, 0x65, 0x4C, 0x9A, 0x9B, 0x6F] };
const IID_SESSION_CTL2: GUID = GUID { data1: 0xbfb7ff88, data2: 0x7239, data3: 0x4fc9, data4: [0x8f, 0xa2, 0x07, 0xc9, 0x50, 0xbe, 0x9c, 0x6d] };

pub fn audible_pids() -> std::collections::HashSet<u32> {
    let mut out = std::collections::HashSet::new();
    unsafe {
        let mut en: *mut c_void = std::ptr::null_mut();
        if CoCreateInstance(&CLSID_ENUM, std::ptr::null_mut(), 0x17, &IID_ENUM, &mut en) != 0 || en.is_null() {
            return out;
        }
        let get_default: unsafe extern "system" fn(*mut c_void, i32, i32, *mut *mut c_void) -> i32 = std::mem::transmute(vfn(en, 4));
        let mut dev: *mut c_void = std::ptr::null_mut();
        let hr = get_default(en, 0, 1, &mut dev);
        release(en);
        if hr != 0 || dev.is_null() {
            return out;
        }
        let activate: unsafe extern "system" fn(*mut c_void, *const GUID, u32, *const c_void, *mut *mut c_void) -> i32 = std::mem::transmute(vfn(dev, 3));
        let mut mgr: *mut c_void = std::ptr::null_mut();
        let hr = activate(dev, &IID_SESSION_MGR2, 0x17, std::ptr::null(), &mut mgr);
        release(dev);
        if hr != 0 || mgr.is_null() {
            return out;
        }
        let get_enum: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32 = std::mem::transmute(vfn(mgr, 5));
        let mut se: *mut c_void = std::ptr::null_mut();
        let hr = get_enum(mgr, &mut se);
        release(mgr);
        if hr != 0 || se.is_null() {
            return out;
        }
        let count: unsafe extern "system" fn(*mut c_void, *mut i32) -> i32 = std::mem::transmute(vfn(se, 3));
        let get: unsafe extern "system" fn(*mut c_void, i32, *mut *mut c_void) -> i32 = std::mem::transmute(vfn(se, 4));
        let mut n = 0;
        count(se, &mut n);
        for i in 0..n.min(200) {
            let mut ctl: *mut c_void = std::ptr::null_mut();
            if get(se, i, &mut ctl) != 0 || ctl.is_null() {
                continue;
            }
            let state: unsafe extern "system" fn(*mut c_void, *mut i32) -> i32 = std::mem::transmute(vfn(ctl, 3));
            let mut st = 0;
            state(ctl, &mut st);
            if st == 1 {
                // sonando: ¿de que programa?
                let qi: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32 = std::mem::transmute(vfn(ctl, 0));
                let mut c2: *mut c_void = std::ptr::null_mut();
                if qi(ctl, &IID_SESSION_CTL2, &mut c2) == 0 && !c2.is_null() {
                    let pid_of: unsafe extern "system" fn(*mut c_void, *mut u32) -> i32 = std::mem::transmute(vfn(c2, 14));
                    let mut pid = 0u32;
                    if pid_of(c2, &mut pid) >= 0 && pid != 0 {
                        out.insert(pid);
                    }
                    release(c2);
                }
            }
            release(ctl);
        }
        release(se);
    }
    out
}

// ---------- pantalla a 60 Hz con bateria (laptops) ----------

/// con bateria, la pantalla de la laptop pasa a 60 Hz (es de lo que mas gasta); enchufada, a la maxima.
/// Solo toca pantallas que pueden ir a mas de 60 Hz, sin cambiar su resolucion. En una PC sin bateria no hace nada.
pub fn refresh_for_power() {
    use windows_sys::Win32::Graphics::Gdi::*;
    if !crate::util::setting("pantalla_60hz_bateria", true) {
        return;
    }
    let Some(bat) = crate::sysinfo::battery() else { return };
    let on_battery = !bat.plugged;
    unsafe {
        let mut i = 0u32;
        loop {
            let mut dev: DISPLAY_DEVICEW = std::mem::zeroed();
            dev.cb = std::mem::size_of::<DISPLAY_DEVICEW>() as u32;
            if EnumDisplayDevicesW(std::ptr::null(), i, &mut dev, 0) == 0 {
                break;
            }
            i += 1;
            if dev.StateFlags & DISPLAY_DEVICE_ATTACHED_TO_DESKTOP == 0 {
                continue;
            }
            let name = dev.DeviceName;
            let mut cur: DEVMODEW = std::mem::zeroed();
            cur.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
            if EnumDisplaySettingsW(name.as_ptr(), ENUM_CURRENT_SETTINGS, &mut cur) == 0 {
                continue;
            }
            // la frecuencia mas alta (y si existe 60) con la misma resolucion
            let (mut best, mut has60) = (0u32, false);
            let mut k = 0u32;
            loop {
                let mut m: DEVMODEW = std::mem::zeroed();
                m.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
                if EnumDisplaySettingsW(name.as_ptr(), k, &mut m) == 0 {
                    break;
                }
                k += 1;
                if m.dmPelsWidth == cur.dmPelsWidth && m.dmPelsHeight == cur.dmPelsHeight && m.dmBitsPerPel == cur.dmBitsPerPel {
                    best = best.max(m.dmDisplayFrequency);
                    has60 |= m.dmDisplayFrequency == 60;
                }
            }
            if best <= 60 || !has60 {
                continue;
            }
            let want = if on_battery { 60 } else { best };
            if cur.dmDisplayFrequency != want {
                cur.dmDisplayFrequency = want;
                cur.dmFields = DM_DISPLAYFREQUENCY;
                ChangeDisplaySettingsExW(name.as_ptr(), &cur, std::ptr::null_mut(), CDS_UPDATEREGISTRY, std::ptr::null());
            }
        }
    }
}
