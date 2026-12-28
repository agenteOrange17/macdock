// Botones de Mac (rojo, amarillo, verde) encima de los botones de Windows en cada ventana:
// a color en la ventana activa y grises en las demas; al pasar el mouse salen los simbolos.
// Si dejas el mouse quieto sobre el verde, sale el menu para acomodar la ventana.
// Cada capa va "pegada" a su ventana (Windows la mantiene encima de ella), asi nunca flota sobre otras apps.
// No se mete en las apps: solo pone una capita encima.
// Usa la misma lista de apps que el clasico (%LOCALAPPDATA%\MacDock\botones-mac.txt).
// Los avisos de "se movio una ventana" llegan muchisimo: se filtran en otro hilo para no gastar.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::Mutex;

use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
use windows_sys::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DwmSetWindowAttribute, DWMWA_CAPTION_BUTTON_BOUNDS, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows_sys::Win32::Graphics::Gdi::{GetDC, GetPixel, ReleaseDC};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::render::{self, Surface};
use crate::{ui, util, winlist};

const WM_MB_EVENT: u32 = WM_APP + 20;
const WM_MB_MOVE: u32 = WM_APP + 21;
const TIMER_CLEANUP: usize = 1;
const TIMER_HOVER: usize = 2;
const TIMER_GREEN: usize = 3;

// lo que comparte el hilo de avisos con el principal
static TRACKED: Mutex<Option<HashSet<usize>>> = Mutex::new(None);
static PENDING: Mutex<Option<HashSet<usize>>> = Mutex::new(None);
static CTRL: AtomicUsize = AtomicUsize::new(0);
static HOOK_THREAD: AtomicU32 = AtomicU32::new(0);

struct Ov {
    hwnd: HWND,
    area: (i32, i32, i32, i32),
    bg: [u8; 3],
    active: bool,
    inside: bool,
    drawn: bool,
    dpi: f32,
    surface: Option<Surface>,
}

struct Rules {
    only_chosen: bool,
    border: bool,
    green_menu: bool,
    apps: HashMap<String, bool>,
}

struct Mb {
    ctrl: HWND,
    enabled: bool,
    paused: bool,
    active: HWND,
    overlays: HashMap<usize, Ov>,
    by_overlay: HashMap<usize, usize>,
    bordered: HashSet<usize>,
    rules: Rules,
    keys: HashMap<u32, String>,
    hover: Option<usize>,
    light: bool,
}

thread_local! {
    static MB: RefCell<Option<Mb>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut Mb) -> R) -> Option<R> {
    MB.with(|b| b.try_borrow_mut().ok().and_then(|mut b| b.as_mut().map(f)))
}

fn load_rules() -> Rules {
    let mut r = Rules { only_chosen: false, border: true, green_menu: true, apps: HashMap::new() };
    if let Ok(s) = std::fs::read_to_string(util::data_dir().join("botones-mac.txt")) {
        for line in s.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            match k.trim() {
                "modo" => r.only_chosen = v.trim() == "elegidas",
                "borde" => r.border = v.trim() == "1",
                "menuverde" => r.green_menu = v.trim() == "1",
                "app" => {
                    let p: Vec<&str> = v.split('|').collect();
                    if p.len() >= 2 && !p[0].is_empty() {
                        r.apps.insert(p[0].to_lowercase(), p[1] == "1");
                    }
                }
                _ => {}
            }
        }
    }
    r
}

pub fn create(enabled: bool) {
    let ctrl = ui::layered_window("MacDockRustMB", ctrl_proc, false);
    unsafe {
        let hinst = GetModuleHandleW(std::ptr::null());
        let cls = util::wide("MacDockRustMBOverlay");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(overlay_proc),
            hInstance: hinst,
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            lpszClassName: cls.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassExW(&wc);
    }
    CTRL.store(ctrl as usize, Ordering::SeqCst);
    MB.with(|b| {
        *b.borrow_mut() = Some(Mb {
            ctrl, enabled: false, paused: false, active: std::ptr::null_mut(), overlays: HashMap::new(), by_overlay: HashMap::new(),
            bordered: HashSet::new(), rules: load_rules(), keys: HashMap::new(), hover: None, light: util::light_theme(),
        })
    });
    if enabled {
        set_enabled(true);
    }
}

pub fn is_enabled() -> bool {
    with(|m| m.enabled).unwrap_or(false)
}

pub fn set_enabled(on: bool) {
    let Some((was, ctrl)) = with(|m| (m.enabled, m.ctrl)) else { return };
    if was == on {
        return;
    }
    with(|m| m.enabled = on);
    if on {
        *TRACKED.lock().unwrap() = Some(HashSet::new());
        *PENDING.lock().unwrap() = Some(HashSet::new());
        start_hooks();
        with(|m| {
            m.rules = load_rules();
            m.active = unsafe { GetForegroundWindow() };
        });
        ensure_all();
        unsafe { SetTimer(ctrl, TIMER_CLEANUP, 2000, None) };
    } else {
        stop_hooks();
        unsafe { KillTimer(ctrl, TIMER_CLEANUP) };
        let all: Vec<usize> = with(|m| m.overlays.keys().copied().collect()).unwrap_or_default();
        for t in all {
            remove(t as HWND);
        }
    }
}

/// con un juego o video a pantalla completa no se pone nada encima
pub fn set_paused(p: bool) {
    let changed = with(|m| {
        let c = m.paused != p;
        m.paused = p;
        c
    })
    .unwrap_or(false);
    if !changed {
        return;
    }
    let list: Vec<(usize, HWND, bool)> = with(|m| m.overlays.iter().map(|(t, o)| (*t, o.hwnd, *t == m.active as usize)).collect()).unwrap_or_default();
    for (t, ov, act) in list {
        if p {
            unsafe { ShowWindow(ov, SW_HIDE) };
        } else {
            place(t as HWND, act);
        }
    }
}

pub fn refresh_theme() {
    with(|m| m.light = util::light_theme());
    let list: Vec<usize> = with(|m| m.bordered.iter().copied().collect()).unwrap_or_default();
    for t in list {
        border(t as HWND, true);
    }
    let all: Vec<(usize, bool)> = with(|m| {
        for o in m.overlays.values_mut() {
            o.drawn = false;
        }
        m.overlays.keys().map(|t| (*t, *t == m.active as usize)).collect()
    })
    .unwrap_or_default();
    for (t, a) in all {
        place(t as HWND, a);
    }
}

// ---------- hilo de avisos ----------

unsafe extern "system" fn bg_event(_h: HWINEVENTHOOK, ev: u32, hwnd: HWND, obj: i32, child: i32, _t: u32, _ms: u32) {
    if obj != 0 || child != 0 || hwnd.is_null() {
        return;
    }
    let ctrl = CTRL.load(Ordering::Relaxed) as HWND;
    let tracked = || TRACKED.lock().map(|t| t.as_ref().map(|s| s.contains(&(hwnd as usize))).unwrap_or(false)).unwrap_or(false);
    if ev == EVENT_OBJECT_LOCATIONCHANGE {
        if !tracked() {
            return;
        }
        // muchos movimientos juntos = un solo aviso
        let first = PENDING.lock().map(|mut p| {
            let set = p.get_or_insert_with(HashSet::new);
            let was_empty = set.is_empty();
            set.insert(hwnd as usize);
            was_empty
        });
        if let Ok(true) = first {
            PostMessageW(ctrl, WM_MB_MOVE, 0, 0);
        }
        return;
    }
    let needs_tracked = matches!(ev, EVENT_SYSTEM_MOVESIZESTART | EVENT_SYSTEM_MINIMIZESTART | EVENT_OBJECT_DESTROY | EVENT_OBJECT_HIDE | EVENT_OBJECT_CLOAKED);
    if needs_tracked && !tracked() {
        return;
    }
    let interesting = matches!(
        ev,
        EVENT_SYSTEM_FOREGROUND | EVENT_SYSTEM_MOVESIZESTART | EVENT_SYSTEM_MOVESIZEEND | EVENT_SYSTEM_MINIMIZESTART | EVENT_SYSTEM_MINIMIZEEND
            | EVENT_OBJECT_CREATE | EVENT_OBJECT_DESTROY | EVENT_OBJECT_SHOW | EVENT_OBJECT_HIDE | EVENT_OBJECT_CLOAKED | EVENT_OBJECT_UNCLOAKED
    );
    if interesting {
        PostMessageW(ctrl, WM_MB_EVENT, ev as usize, hwnd as LPARAM);
    }
}

fn start_hooks() {
    std::thread::spawn(|| unsafe {
        HOOK_THREAD.store(GetCurrentThreadId(), Ordering::SeqCst);
        let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
        let hooks = [
            SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND, std::ptr::null_mut(), Some(bg_event), 0, 0, flags),
            SetWinEventHook(EVENT_OBJECT_CREATE, EVENT_OBJECT_HIDE, std::ptr::null_mut(), Some(bg_event), 0, 0, flags),
            SetWinEventHook(EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE, std::ptr::null_mut(), Some(bg_event), 0, 0, flags),
            SetWinEventHook(EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED, std::ptr::null_mut(), Some(bg_event), 0, 0, flags),
        ];
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            DispatchMessageW(&msg);
        }
        for h in hooks {
            if !h.is_null() {
                UnhookWinEvent(h);
            }
        }
    });
}

fn stop_hooks() {
    let t = HOOK_THREAD.swap(0, Ordering::SeqCst);
    if t != 0 {
        unsafe { PostThreadMessageW(t, WM_QUIT, 0, 0) };
    }
}

// ---------- que ventanas llevan botones ----------

fn key_of(m: &mut Mb, h: HWND) -> String {
    let pid = util::window_pid(h);
    if let Some(k) = m.keys.get(&pid) {
        return k.clone();
    }
    let path = util::process_path(pid);
    let k = std::path::Path::new(&path).file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
    if m.keys.len() > 300 {
        m.keys.clear();
    }
    m.keys.insert(pid, k.clone());
    k
}

fn eligible(h: HWND) -> bool {
    unsafe {
        if h.is_null() || IsWindowVisible(h) == 0 || GetAncestor(h, GA_ROOT) != h {
            return false;
        }
        let pid = util::window_pid(h);
        if pid == util::my_pid() {
            return false;
        }
        let st = GetWindowLongPtrW(h, GWL_STYLE) as u32;
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
        if st & (WS_MINIMIZEBOX | WS_MAXIMIZEBOX) == 0 {
            return false;
        }
        if st & WS_THICKFRAME == 0 && st & WS_CAPTION != WS_CAPTION {
            return false;
        }
        if ex & WS_EX_TOOLWINDOW != 0 {
            return false;
        }
        let mut cloaked = 0u32;
        if DwmGetWindowAttribute(h, DWMWA_CLOAKED as u32, &mut cloaked as *mut u32 as *mut _, 4) == 0 && cloaked != 0 {
            return false;
        }
        let c = winlist::class_of(h);
        if matches!(c.as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Windows.UI.Core.CoreWindow" | "XamlExplorerHostIslandWindow" | "#32770") {
            return false;
        }
        // a los juegos nunca se les pone nada encima (los puede sacar de pantalla completa)
        !winlist::is_game_path(&util::process_path(pid))
    }
}

fn allowed(m: &mut Mb, h: HWND) -> bool {
    let k = key_of(m, h);
    match m.rules.apps.get(&k) {
        Some(on) => *on,
        None => !m.rules.only_chosen,
    }
}

/// esquinas redondeadas y borde gris fino, como las ventanas de Mac (Windows 11)
fn border(h: HWND, on: bool) {
    unsafe {
        if on {
            let round: u32 = 2;
            DwmSetWindowAttribute(h, 33, &round as *const u32 as *const _, 4);
            let light = with(|m| m.light).unwrap_or(false);
            let col: u32 = if light { 0x00C8C6C4 } else { 0x00544F4C };
            DwmSetWindowAttribute(h, 34, &col as *const u32 as *const _, 4);
            with(|m| m.bordered.insert(h as usize));
        } else if with(|m| m.bordered.remove(&(h as usize))).unwrap_or(false) && IsWindow(h) != 0 {
            let def: u32 = 0;
            DwmSetWindowAttribute(h, 33, &def as *const u32 as *const _, 4);
            let dc: u32 = 0xFFFFFFFF;
            DwmSetWindowAttribute(h, 34, &dc as *const u32 as *const _, 4);
        }
    }
}

fn ensure(h: HWND) {
    let ok = with(|m| m.enabled && !m.overlays.contains_key(&(h as usize))).unwrap_or(false);
    if !ok || !eligible(h) || !with(|m| allowed(m, h)).unwrap_or(false) {
        return;
    }
    let ov = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            util::wide("MacDockRustMBOverlay").as_ptr(),
            util::wide("").as_ptr(),
            WS_POPUP,
            -200, -200, 1, 1,
            h, // "dueña": la ventana de la app (asi la capa siempre queda justo encima de ella)
            std::ptr::null_mut(),
            GetModuleHandleW(std::ptr::null()),
            std::ptr::null(),
        )
    };
    if ov.is_null() {
        return;
    }
    let use_border = with(|m| {
        m.overlays.insert(h as usize, Ov { hwnd: ov, area: (0, 0, 0, 0), bg: [0, 0, 0], active: false, inside: false, drawn: false, dpi: 1.0, surface: None });
        m.by_overlay.insert(ov as usize, h as usize);
        m.rules.border
    })
    .unwrap_or(false);
    if let Ok(mut t) = TRACKED.lock() {
        t.get_or_insert_with(HashSet::new).insert(h as usize);
    }
    if use_border {
        border(h, true);
    }
    let act = with(|m| m.active == h).unwrap_or(false);
    place(h, act);
}

fn remove(h: HWND) {
    let Some(ov) = with(|m| {
        let o = m.overlays.remove(&(h as usize))?;
        m.by_overlay.remove(&(o.hwnd as usize));
        if m.hover == Some(h as usize) {
            m.hover = None;
        }
        Some(o.hwnd)
    })
    .flatten() else { return };
    if let Ok(mut t) = TRACKED.lock() {
        if let Some(s) = t.as_mut() {
            s.remove(&(h as usize));
        }
    }
    border(h, false);
    unsafe { DestroyWindow(ov) };
}

fn ensure_all() {
    for w in all_windows() {
        ensure(w);
    }
}

fn all_windows() -> Vec<HWND> {
    unsafe extern "system" fn cb(h: HWND, l: LPARAM) -> i32 {
        let v = &mut *(l as *mut Vec<HWND>);
        if IsWindowVisible(h) != 0 {
            v.push(h);
        }
        1
    }
    let mut v: Vec<HWND> = Vec::new();
    unsafe { EnumWindows(Some(cb), &mut v as *mut Vec<HWND> as LPARAM) };
    v
}

// ---------- colocar y dibujar ----------

fn frame_of(h: HWND) -> RECT {
    unsafe {
        let mut fr: RECT = std::mem::zeroed();
        if DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS as u32, &mut fr as *mut RECT as *mut _, 16) != 0 {
            GetWindowRect(h, &mut fr);
        }
        fr
    }
}

fn keep_on_top(ov: HWND, target: HWND) {
    unsafe {
        if GetWindowLongPtrW(ov, GWLP_HWNDPARENT) as HWND != target {
            SetWindowLongPtrW(ov, GWLP_HWNDPARENT, target as isize);
        }
        let above = GetWindow(target, GW_HWNDPREV);
        if above == ov {
            return;
        }
        let topmost = !above.is_null() && GetWindowLongPtrW(above, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0;
        let after = if above.is_null() || topmost { HWND_TOP } else { above };
        SetWindowPos(ov, after, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
}

fn hide(ov: HWND) {
    unsafe { ShowWindow(ov, SW_HIDE) };
}

fn place(h: HWND, active: bool) {
    let Some((ov, paused)) = with(|m| m.overlays.get(&(h as usize)).map(|o| (o.hwnd, m.paused))).flatten() else { return };
    if paused {
        return hide(ov);
    }
    unsafe {
        if !eligible(h) || IsIconic(h) != 0 {
            return hide(ov);
        }
        let fr = frame_of(h);
        let mon = ui::monitor_of(h).rcMonitor;
        // ocupa todo el monitor sin estar maximizada = pantalla completa (juego o video): nada encima
        if IsZoomed(h) == 0 && fr.left <= mon.left + 2 && fr.top <= mon.top + 2 && fr.right >= mon.right - 2 && fr.bottom >= mon.bottom - 2 {
            return hide(ov);
        }
        let dpi = GetDpiForWindow(h).max(96) as f32 / 96.0;
        let mut wr: RECT = std::mem::zeroed();
        GetWindowRect(h, &mut wr);
        let mut cb: RECT = std::mem::zeroed();
        let a = if DwmGetWindowAttribute(h, DWMWA_CAPTION_BUTTON_BOUNDS as u32, &mut cb as *mut RECT as *mut _, 16) == 0 && (cb.right - cb.left) as f32 > 30.0 * dpi {
            (wr.left + cb.left, fr.top.max(wr.top + cb.top), cb.right - cb.left, (cb.bottom - cb.top).max(20))
        } else {
            let c = winlist::class_of(h);
            let tall = c == "WinUIDesktopWin32WindowClass" || c == "ApplicationFrameWindow";
            let w = (138.0 * dpi) as i32;
            let hh = ((if tall { 46.0 } else { 31.0 }) * dpi) as i32;
            (fr.right - w, fr.top + 1, w - 1, hh)
        };
        if a.2 < 40 || a.3 < 14 || fr.right - fr.left < 300 {
            return hide(ov);
        }
        // solo se movio: mover la capa sin volver a dibujar (rapido, sin trabarse)
        let quick = with(|m| {
            let o = m.overlays.get_mut(&(h as usize))?;
            if o.drawn && o.area.2 == a.2 && o.area.3 == a.3 && o.active == active && IsWindowVisible(ov) != 0 {
                if (o.area.0, o.area.1) != (a.0, a.1) {
                    o.area = a;
                    SetWindowPos(ov, std::ptr::null_mut(), a.0, a.1, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER);
                }
                return Some(true);
            }
            Some(false)
        })
        .flatten()
        .unwrap_or(false);
        if quick {
            keep_on_top(ov, h);
            return;
        }
        // color de la barra de la app, justo a la izquierda de sus botones
        let dc = GetDC(std::ptr::null_mut());
        let px = GetPixel(dc, a.0 - (6.0 * dpi) as i32, a.1 + ((2.0 * dpi) as i32).max(1));
        ReleaseDC(std::ptr::null_mut(), dc);
        with(|m| {
            if let Some(o) = m.overlays.get_mut(&(h as usize)) {
                o.area = a;
                o.active = active;
                o.drawn = true;
                o.dpi = dpi;
                if px != 0xFFFFFFFF {
                    o.bg = [(px & 0xFF) as u8, ((px >> 8) & 0xFF) as u8, ((px >> 16) & 0xFF) as u8];
                }
            }
        });
        render_ov(h);
        ShowWindow(ov, SW_SHOWNOACTIVATE);
        keep_on_top(ov, h);
    }
}

const D: f32 = 12.5;
const STEP: f32 = 20.0;

fn origin(o: &Ov) -> (f32, f32) {
    let s = o.dpi;
    let width = STEP * s * 2.0 + D * s;
    ((o.area.2 as f32 - width) / 2.0, (o.area.3 as f32 - D * s) / 2.0)
}

/// 0 cerrar, 1 minimizar, 2 agrandar
fn hit(o: &Ov, x: f32, y: f32) -> Option<usize> {
    let s = o.dpi;
    let (ox, oy) = origin(o);
    (0..3).find(|&i| {
        let cx = ox + D * s / 2.0 + i as f32 * STEP * s;
        let cy = oy + D * s / 2.0;
        let r = D * s / 2.0 + 3.0 * s;
        (x - cx).powi(2) + (y - cy).powi(2) <= r * r
    })
}

fn render_ov(h: HWND) {
    with(|m| {
        let Some(o) = m.overlays.get_mut(&(h as usize)) else { return };
        let (w, hh) = (o.area.2.max(1) as u32, o.area.3.max(1) as u32);
        let surf = o.surface.get_or_insert_with(|| Surface::new(w, hh));
        if surf.width() != w || surf.height() != hh {
            *surf = Surface::new(w, hh);
        }
        let s = o.dpi;
        let bright = (o.bg[0] as f32 * 0.299 + o.bg[1] as f32 * 0.587 + o.bg[2] as f32 * 0.114) > 140.0;
        let (ox, oy) = (((o.area.2 as f32) - (STEP * s * 2.0 + D * s)) / 2.0, ((o.area.3 as f32) - D * s) / 2.0);
        let pm = surf.canvas();
        pm.fill(tiny_skia::Color::from_rgba8(o.bg[0], o.bg[1], o.bg[2], 255));
        let fill = [[255, 95, 87, 255], [254, 188, 46, 255], [40, 200, 64, 255]];
        let edge = [[224, 68, 62, 255], [222, 161, 35, 255], [26, 171, 41, 255]];
        let sym = [[90, 0, 0, 215], [140, 70, 0, 215], [0, 92, 0, 215]];
        let off = if bright { [206, 206, 210, 255] } else { [78, 78, 84, 255] };
        let d = D * s;
        for i in 0..3 {
            let cx = ox + d / 2.0 + i as f32 * STEP * s;
            let cy = oy + d / 2.0;
            let on = o.active || o.inside;
            render::fill_circle(pm, cx, cy, d / 2.0, if on { edge[i] } else { [0, 0, 0, 40] });
            render::fill_circle(pm, cx, cy, d / 2.0 - (0.7 * s).max(0.8), if on { fill[i] } else { off });
            if !o.inside {
                continue;
            }
            let k = d * 0.21;
            let c = sym[i];
            let mut paint = tiny_skia::Paint::default();
            paint.anti_alias = true;
            paint.set_color(tiny_skia::Color::from_rgba8(c[0], c[1], c[2], c[3]));
            let st = tiny_skia::Stroke { width: (1.05 * s).max(1.0), line_cap: tiny_skia::LineCap::Round, ..Default::default() };
            let mut pb = tiny_skia::PathBuilder::new();
            match i {
                0 => {
                    pb.move_to(cx - k, cy - k);
                    pb.line_to(cx + k, cy + k);
                    pb.move_to(cx - k, cy + k);
                    pb.line_to(cx + k, cy - k);
                    if let Some(p) = pb.finish() {
                        pm.stroke_path(&p, &paint, &st, tiny_skia::Transform::identity(), None);
                    }
                }
                1 => {
                    pb.move_to(cx - k * 1.25, cy);
                    pb.line_to(cx + k * 1.25, cy);
                    if let Some(p) = pb.finish() {
                        pm.stroke_path(&p, &paint, &st, tiny_skia::Transform::identity(), None);
                    }
                }
                _ => {
                    // dos triangulos en diagonal (pantalla completa de Mac)
                    let q = k * 1.12;
                    pb.move_to(cx - q, cy - q);
                    pb.line_to(cx + q * 0.35, cy - q);
                    pb.line_to(cx - q, cy + q * 0.35);
                    pb.close();
                    pb.move_to(cx + q, cy + q);
                    pb.line_to(cx - q * 0.35, cy + q);
                    pb.line_to(cx + q, cy - q * 0.35);
                    pb.close();
                    if let Some(p) = pb.finish() {
                        pm.fill_path(&p, &paint, tiny_skia::FillRule::Winding, tiny_skia::Transform::identity(), None);
                    }
                }
            }
        }
        surf.show(o.hwnd, o.area.0, o.area.1);
    });
}

fn on_event(ev: u32, h: HWND) {
    if !with(|m| m.enabled && !m.paused).unwrap_or(false) {
        return;
    }
    let has = with(|m| m.overlays.contains_key(&(h as usize))).unwrap_or(false);
    let ov = with(|m| m.overlays.get(&(h as usize)).map(|o| o.hwnd)).flatten();
    match ev {
        EVENT_SYSTEM_FOREGROUND => {
            let old = with(|m| std::mem::replace(&mut m.active, h)).unwrap_or(std::ptr::null_mut());
            place(old, false);
            if !has {
                ensure(h);
            }
            place(h, true);
        }
        EVENT_SYSTEM_MINIMIZESTART | EVENT_OBJECT_CLOAKED => {
            if let Some(o) = ov {
                hide(o);
            }
        }
        EVENT_SYSTEM_MOVESIZEEND | EVENT_SYSTEM_MINIMIZEEND => {
            let a = with(|m| m.active == h).unwrap_or(false);
            place(h, a);
        }
        EVENT_OBJECT_CREATE | EVENT_OBJECT_SHOW => ensure(h),
        EVENT_OBJECT_DESTROY | EVENT_OBJECT_HIDE => remove(h),
        EVENT_OBJECT_UNCLOAKED => {
            if has {
                let a = with(|m| m.active == h).unwrap_or(false);
                place(h, a);
            } else {
                ensure(h);
            }
        }
        _ => {}
    }
}

fn cleanup() {
    let list: Vec<(usize, HWND)> = with(|m| m.overlays.iter().map(|(t, o)| (*t, o.hwnd)).collect()).unwrap_or_default();
    for (t, _) in &list {
        let h = *t as HWND;
        if unsafe { IsWindow(h) == 0 || IsWindowVisible(h) == 0 } {
            remove(h);
        }
    }
    if with(|m| m.paused).unwrap_or(true) {
        return;
    }
    // si a una ventana se le perdieron los botones (un aviso que no llego), se vuelven a poner
    for h in all_windows() {
        let info = with(|m| m.overlays.get(&(h as usize)).map(|o| (o.hwnd, m.active == h))).flatten();
        match info {
            None => ensure(h),
            Some((ov, act)) => unsafe {
                if IsWindowVisible(ov) == 0 && IsIconic(h) == 0 {
                    place(h, act);
                } else if IsWindowVisible(ov) != 0 {
                    keep_on_top(ov, h);
                }
            },
        }
    }
}

unsafe extern "system" fn ctrl_proc(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    match msg {
        WM_MB_EVENT => {
            on_event(wp as u32, lp as HWND);
            0
        }
        WM_MB_MOVE => {
            let list: Vec<usize> = PENDING.lock().map(|mut p| p.as_mut().map(|s| s.drain().collect()).unwrap_or_default()).unwrap_or_default();
            if !with(|m| m.paused).unwrap_or(true) {
                for t in list {
                    let a = with(|m| m.active as usize == t).unwrap_or(false);
                    place(t as HWND, a);
                }
            }
            0
        }
        WM_TIMER => {
            match wp {
                TIMER_CLEANUP => cleanup(),
                TIMER_HOVER => {
                    // el mouse se salio de los botones: se quitan los simbolos
                    let (cx, cy) = ui::cursor();
                    let gone = with(|m| {
                        let t = m.hover?;
                        let o = m.overlays.get_mut(&t)?;
                        let (x, y, w, h) = o.area;
                        if cx < x || cx >= x + w || cy < y || cy >= y + h {
                            o.inside = false;
                            m.hover = None;
                            return Some(t);
                        }
                        None
                    })
                    .flatten();
                    if let Some(t) = gone {
                        KillTimer(hwnd, TIMER_HOVER);
                        KillTimer(hwnd, TIMER_GREEN);
                        render_ov(t as HWND);
                    } else if with(|m| m.hover.is_none()).unwrap_or(true) {
                        KillTimer(hwnd, TIMER_HOVER);
                    }
                }
                TIMER_GREEN => {
                    KillTimer(hwnd, TIMER_GREEN);
                    green_menu();
                }
                _ => {}
            }
            0
        }
        WM_DPICHANGED => 0, // otra escala de pantalla: el dibujo ya va al tamaño correcto
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// mouse quieto sobre el verde: menu para acomodar la ventana
fn green_menu() {
    let (cx, cy) = ui::cursor();
    let Some((t, gx, gy)) = with(|m| {
        let t = m.hover?;
        let o = m.overlays.get(&t)?;
        if hit(o, (cx - o.area.0) as f32, (cy - o.area.1) as f32) != Some(2) {
            return None;
        }
        let (ox, oy) = origin(o);
        Some((t, o.area.0 + (ox + STEP * o.dpi * 2.0) as i32, o.area.1 + (oy + D * o.dpi + 6.0 * o.dpi) as i32))
    })
    .flatten() else { return };
    let ctrl = with(|m| m.ctrl).unwrap();
    let items: Vec<ui::MenuItem> = ui::TILE_MODES.iter().enumerate().flat_map(|(i, (id, txt))| {
        let mut v = Vec::new();
        if i == 2 || i == 6 {
            v.push(ui::MenuItem::Sep);
        }
        v.push(ui::MenuItem::Item(*id, txt));
        v
    }).collect();
    let id = ui::popup(ctrl, &items, gx, gy, true);
    if id > 0 {
        ui::tile(t as HWND, id);
        ui::bring_front(t as HWND);
    }
}

unsafe extern "system" fn overlay_proc(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    match msg {
        WM_MOUSEMOVE => {
            let (x, y) = ui::lparam_xy(lp);
            let Some(t) = with(|m| m.by_overlay.get(&(hwnd as usize)).copied()).flatten() else { return 0 };
            let (entered, over_green, green_on, ctrl) = with(|m| {
                let green_on = m.rules.green_menu;
                let ctrl = m.ctrl;
                let prev = m.hover;
                m.hover = Some(t);
                let o = m.overlays.get_mut(&t)?;
                let entered = !o.inside;
                o.inside = true;
                let g = hit(o, x, y) == Some(2);
                if let Some(p) = prev.filter(|p| *p != t) {
                    if let Some(po) = m.overlays.get_mut(&p) {
                        po.inside = false;
                    }
                }
                Some((entered, g, green_on, ctrl))
            })
            .flatten()
            .unwrap_or((false, false, false, std::ptr::null_mut()));
            if entered {
                render_ov(t as HWND);
                SetTimer(ctrl, TIMER_HOVER, 60, None);
            }
            if over_green && green_on {
                SetTimer(ctrl, TIMER_GREEN, 550, None);
            } else {
                KillTimer(ctrl, TIMER_GREEN);
            }
            0
        }
        WM_LBUTTONUP => {
            let (x, y) = ui::lparam_xy(lp);
            let Some((t, i)) = with(|m| {
                let t = *m.by_overlay.get(&(hwnd as usize))?;
                let o = m.overlays.get(&t)?;
                Some((t, hit(o, x, y)?))
            })
            .flatten() else { return 0 };
            if let Some(ctrl) = with(|m| m.ctrl) {
                KillTimer(ctrl, TIMER_GREEN);
            }
            let h = t as HWND;
            match i {
                0 => { PostMessageW(h, WM_SYSCOMMAND, SC_CLOSE as usize, 0); }
                1 => { PostMessageW(h, WM_SYSCOMMAND, SC_MINIMIZE as usize, 0); }
                _ => {
                    let fr = frame_of(h);
                    let wa = ui::monitor_of(h).rcWork;
                    let max = IsZoomed(h) != 0 || (fr.left <= wa.left + 2 && fr.top <= wa.top + 2 && fr.right >= wa.right - 2 && fr.bottom >= wa.bottom - 2);
                    PostMessageW(h, WM_SYSCOMMAND, if max { SC_RESTORE } else { SC_MAXIMIZE } as usize, 0);
                }
            }
            0
        }
        WM_MOUSEACTIVATE => MA_NOACTIVATE as isize,
        WM_DPICHANGED => 0, // otra escala de pantalla: el dibujo ya va al tamaño correcto
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

pub fn shutdown() {
    set_enabled(false);
}

/// "Elegir apps con botones de Mac…": las apps abiertas, con palomita las que llevan botones
pub fn choose_menu(owner: HWND, x: i32, y: i32) {
    use ui::MenuItem::*;
    // apps abiertas ahorita (una por programa)
    let mut keys: Vec<(String, String)> = Vec::new();
    let mut names = std::collections::HashMap::new();
    for w in winlist::app_windows() {
        let k = std::path::Path::new(&w.exe).file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
        if k.is_empty() || keys.iter().any(|x| x.0 == k) {
            continue;
        }
        keys.push((k, crate::sysinfo::app_name(&w.exe, &mut names)));
    }
    let rules = load_rules();
    let mut labels: Vec<String> = Vec::new();
    for (_, n) in &keys {
        labels.push(n.clone());
    }
    let mut items = vec![
        Checked(1, "Todas las apps (menos las que quites)", !rules.only_chosen),
        Checked(2, "Solo las apps que elija", rules.only_chosen),
        Checked(3, "Esquinas redondeadas y borde fino", rules.border),
        Checked(4, "Menú para acomodar al dejar el mouse en el verde", rules.green_menu),
        Sep,
        Disabled("Apps abiertas"),
    ];
    for (i, (k, _)) in keys.iter().enumerate() {
        let on = rules.apps.get(k).copied().unwrap_or(!rules.only_chosen);
        items.push(Checked(10 + i, &labels[i], on));
    }
    let id = ui::popup(owner, &items, x, y, false);
    if id == 0 {
        return;
    }
    let mut r = rules;
    match id {
        1 => r.only_chosen = false,
        2 => r.only_chosen = true,
        3 => r.border = !r.border,
        4 => r.green_menu = !r.green_menu,
        i if i >= 10 && i - 10 < keys.len() => {
            let k = keys[i - 10].0.clone();
            let cur = r.apps.get(&k).copied().unwrap_or(!r.only_chosen);
            r.apps.insert(k, !cur);
        }
        _ => return,
    }
    // se guarda en el mismo archivo del clasico (las lineas que no entiende se conservan)
    let path = util::data_dir().join("botones-mac.txt");
    let old = std::fs::read_to_string(&path).unwrap_or_default();
    let mut lines: Vec<String> = old
        .lines()
        .filter(|l| !(l.starts_with("modo=") || l.starts_with("borde=") || l.starts_with("menuverde=") || l.starts_with("app=")))
        .map(String::from)
        .collect();
    lines.push(format!("modo={}", if r.only_chosen { "elegidas" } else { "todas" }));
    lines.push(format!("borde={}", r.border as u8));
    lines.push(format!("menuverde={}", r.green_menu as u8));
    for (k, on) in &r.apps {
        let name = keys.iter().find(|x| &x.0 == k).map(|x| x.1.clone()).unwrap_or_default();
        lines.push(format!("app={}|{}|{}", k, *on as u8, name));
    }
    let _ = std::fs::create_dir_all(util::data_dir());
    let _ = std::fs::write(&path, lines.join("\r\n") + "\r\n");
    // aplicar: quitar todos y volver a ponerlos con las reglas nuevas
    if is_enabled() {
        set_enabled(false);
        set_enabled(true);
    }
}
