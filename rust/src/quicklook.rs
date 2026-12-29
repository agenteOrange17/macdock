// Vista rapida completa (Espacio): para PDF, Word, Excel, PowerPoint, correos, fuentes, etc. usa los visores
// que ya trae Windows (los del panel de vista previa del Explorador); para texto y codigo muestra el archivo
// tal cual. Fotos y videos los sigue mostrando el Finder/la pila con su miniatura grande.
// La ventana solo existe mientras la ves: al cerrarla se suelta el visor y todo.

use std::cell::RefCell;
use std::ffi::c_void;
use std::path::Path;

use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::{ui, util};

const IID_IPREVIEWHANDLER: GUID = GUID { data1: 0x8895b1c6, data2: 0xb41f, data3: 0x4c1c, data4: [0xa5, 0x62, 0x0d, 0x56, 0x42, 0x50, 0x83, 0x6f] };
const IID_INIT_FILE: GUID = GUID { data1: 0xb7d14566, data2: 0x0509, data3: 0x4cce, data4: [0xa7, 0x1f, 0x0a, 0x55, 0x42, 0x33, 0xbd, 0x9b] };
const IID_INIT_STREAM: GUID = GUID { data1: 0xb824b49d, data2: 0x22ac, data3: 0x4161, data4: [0xac, 0x8a, 0x99, 0x16, 0xe8, 0xfa, 0x3f, 0x7f] };
const IID_INIT_ITEM: GUID = GUID { data1: 0x7f73be3f, data2: 0xfb79, data3: 0x493c, data4: [0xa6, 0xc7, 0x7e, 0xe1, 0x4e, 0x24, 0x58, 0x41] };
const IID_ISHELLITEM: GUID = GUID { data1: 0x43826d1e, data2: 0xe718, data3: 0x42ee, data4: [0xbc, 0x55, 0xa1, 0xe2, 0x61, 0xc3, 0x7b, 0xfe] };

enum Body {
    Handler(*mut c_void),
    Text(Vec<u16>),
}

struct Ql {
    hwnd: HWND,
    body: Body,
    font: HFONT,
    scroll: i32,
}

thread_local! {
    static QL: RefCell<Option<Ql>> = const { RefCell::new(None) };
}

unsafe fn vfn(obj: *mut c_void, idx: usize) -> usize {
    *(*(obj as *const *const usize)).add(idx)
}
unsafe fn release(obj: *mut c_void) {
    if !obj.is_null() {
        let f: unsafe extern "system" fn(*mut c_void) -> u32 = std::mem::transmute(vfn(obj, 2));
        f(obj);
    }
}
unsafe fn qi(obj: *mut c_void, iid: &GUID) -> *mut c_void {
    let f: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32 = std::mem::transmute(vfn(obj, 0));
    let mut out: *mut c_void = std::ptr::null_mut();
    if f(obj, iid, &mut out) != 0 {
        return std::ptr::null_mut();
    }
    out
}

fn hkcr(key: &str) -> Option<String> {
    unsafe {
        let mut hk: HKEY = std::ptr::null_mut();
        if RegOpenKeyExW(HKEY_CLASSES_ROOT, util::wide(key).as_ptr(), 0, KEY_READ, &mut hk) != 0 {
            return None;
        }
        let mut buf = vec![0u16; 260];
        let mut size = (buf.len() * 2) as u32;
        let r = RegQueryValueExW(hk, std::ptr::null(), std::ptr::null(), std::ptr::null_mut(), buf.as_mut_ptr() as *mut u8, &mut size);
        RegCloseKey(hk);
        if r == 0 { Some(util::from_wide(&buf)).filter(|s| !s.is_empty()) } else { None }
    }
}

/// el visor de Windows para ese tipo de archivo, si hay
fn handler_clsid(ext: &str) -> Option<GUID> {
    let sub = r"\ShellEx\{8895b1c6-b41f-4c1c-a562-0d564250836f}";
    let id = hkcr(&format!("{}{}", ext, sub))
        .or_else(|| hkcr(ext).and_then(|prog| hkcr(&format!("{}{}", prog, sub))))
        .or_else(|| hkcr(&format!(r"SystemFileAssociations\{}{}", ext, sub)))?;
    parse_guid(&id)
}

fn parse_guid(s: &str) -> Option<GUID> {
    let t = s.trim().trim_start_matches('{').trim_end_matches('}');
    let p: Vec<&str> = t.split('-').collect();
    if p.len() != 5 || p[3].len() != 4 || p[4].len() != 12 {
        return None;
    }
    let d4hex = format!("{}{}", p[3], p[4]);
    let mut d4 = [0u8; 8];
    for (i, b) in d4.iter_mut().enumerate() {
        *b = u8::from_str_radix(&d4hex[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(GUID { data1: u32::from_str_radix(p[0], 16).ok()?, data2: u16::from_str_radix(p[1], 16).ok()?, data3: u16::from_str_radix(p[2], 16).ok()?, data4: d4 })
}

const TEXT_EXT: &[&str] = &[
    "txt", "md", "log", "ini", "cfg", "conf", "json", "xml", "yml", "yaml", "toml", "csv", "tsv", "rs", "js", "ts", "jsx", "tsx", "vue", "php", "py", "java",
    "c", "h", "cpp", "hpp", "cs", "go", "rb", "kt", "swift", "sql", "html", "htm", "css", "scss", "sh", "bat", "cmd", "ps1", "env", "gitignore", "lua", "dart",
];

fn read_text(p: &Path) -> Option<Vec<u16>> {
    let meta = std::fs::metadata(p).ok()?;
    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if !TEXT_EXT.contains(&ext.as_str()) && meta.len() > 256 * 1024 {
        return None;
    }
    let mut bytes = std::fs::read(p).ok()?;
    bytes.truncate(512 * 1024); // archivos enormes: solo el principio
    if !TEXT_EXT.contains(&ext.as_str()) {
        // otros: solo si de verdad parece texto
        let bad = bytes.iter().take(4096).filter(|b| **b == 0).count();
        if bad > 0 {
            return None;
        }
    }
    let s = String::from_utf8_lossy(&bytes).replace('\t', "    ").replace("\r\n", "\n").replace('\n', "\r\n");
    Some(s.encode_utf16().collect())
}

/// abre la vista rapida si hay como mostrar ese archivo; false si mejor la miniatura grande (fotos, videos)
pub fn open(path: &Path) -> bool {
    let ext = path.extension().map(|e| format!(".{}", e.to_string_lossy().to_lowercase())).unwrap_or_default();
    if matches!(ext.as_str(), ".jpg" | ".jpeg" | ".png" | ".gif" | ".bmp" | ".webp" | ".heic" | ".tif" | ".tiff" | ".ico" | ".mp4" | ".mkv" | ".mov" | ".avi" | ".webm" | ".wmv") {
        return false;
    }
    close();
    let body = if let Some(text) = read_text(path) {
        Body::Text(text)
    } else {
        match handler_clsid(&ext) {
            Some(clsid) => {
                let h = unsafe { create_handler(&clsid, path) };
                if h.is_null() {
                    return false;
                }
                Body::Handler(h)
            }
            None => return false,
        }
    };
    let hwnd = window(path);
    if hwnd.is_null() {
        if let Body::Handler(h) = body {
            unsafe { release(h) };
        }
        return false;
    }
    let font = unsafe {
        CreateFontW((-15.0 * ui::dpi_of(hwnd)) as i32, 0, 0, 0, 400, 0, 0, 0, 0, 0, 0, 5 /* ClearType */, 0, util::wide("Consolas").as_ptr())
    };
    QL.with(|q| *q.borrow_mut() = Some(Ql { hwnd, body, font, scroll: 0 }));
    unsafe {
        if let Some(h) = QL.with(|q| q.borrow().as_ref().and_then(|q| if let Body::Handler(h) = q.body { Some(h) } else { None })) {
            let mut rc: RECT = std::mem::zeroed();
            GetClientRect(hwnd, &mut rc);
            // IPreviewHandler::SetWindow (3) y DoPreview (5)
            let set_window: unsafe extern "system" fn(*mut c_void, HWND, *const RECT) -> i32 = std::mem::transmute(vfn(h, 3));
            set_window(h, hwnd, &rc);
            let do_preview: unsafe extern "system" fn(*mut c_void) -> i32 = std::mem::transmute(vfn(h, 5));
            if do_preview(h) != 0 {
                close();
                return false;
            }
        }
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        SetFocus(hwnd);
    }
    true
}

unsafe fn create_handler(clsid: &GUID, path: &Path) -> *mut c_void {
    use windows_sys::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER, CLSCTX_LOCAL_SERVER};
    let mut h: *mut c_void = std::ptr::null_mut();
    if CoCreateInstance(clsid, std::ptr::null_mut(), CLSCTX_INPROC_SERVER | CLSCTX_LOCAL_SERVER, &IID_IPREVIEWHANDLER, &mut h) != 0 || h.is_null() {
        return std::ptr::null_mut();
    }
    let wpath = util::wide(&path.to_string_lossy());
    // cada visor se prepara de una de tres formas: con la ruta, con el archivo abierto o con el objeto del Explorador
    let init = qi(h, &IID_INIT_FILE);
    if !init.is_null() {
        let f: unsafe extern "system" fn(*mut c_void, *const u16, u32) -> i32 = std::mem::transmute(vfn(init, 3));
        let hr = f(init, wpath.as_ptr(), 0);
        release(init);
        if hr == 0 {
            return h;
        }
    }
    let init = qi(h, &IID_INIT_STREAM);
    if !init.is_null() {
        let mut stream: *mut c_void = std::ptr::null_mut();
        let ok = windows_sys::Win32::UI::Shell::SHCreateStreamOnFileEx(wpath.as_ptr(), 0x20 /* leer, compartir */, 0, 0, std::ptr::null_mut(), &mut stream) == 0;
        let mut hr = -1;
        if ok && !stream.is_null() {
            let f: unsafe extern "system" fn(*mut c_void, *mut c_void, u32) -> i32 = std::mem::transmute(vfn(init, 3));
            hr = f(init, stream, 0);
            release(stream);
        }
        release(init);
        if hr == 0 {
            return h;
        }
    }
    let init = qi(h, &IID_INIT_ITEM);
    if !init.is_null() {
        let mut item: *mut c_void = std::ptr::null_mut();
        let mut hr = -1;
        if windows_sys::Win32::UI::Shell::SHCreateItemFromParsingName(wpath.as_ptr(), std::ptr::null_mut(), &IID_ISHELLITEM, &mut item) == 0 && !item.is_null() {
            let f: unsafe extern "system" fn(*mut c_void, *mut c_void, u32) -> i32 = std::mem::transmute(vfn(init, 3));
            hr = f(init, item, 0);
            release(item);
        }
        release(init);
        if hr == 0 {
            return h;
        }
    }
    release(h);
    std::ptr::null_mut()
}

fn window(path: &Path) -> HWND {
    unsafe {
        let hinst = windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null());
        let cls = util::wide("MacDockRustQuickLook");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(proc_),
            hInstance: hinst,
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            lpszClassName: cls.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassExW(&wc);
        let mon = ui::cursor_monitor().rcWork;
        let (mw, mh) = (mon.right - mon.left, mon.bottom - mon.top);
        let (w, h) = (mw * 6 / 10, mh * 7 / 10);
        let title = format!("{} — Vista rápida", path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
        let hwnd = CreateWindowExW(
            0,
            cls.as_ptr(),
            util::wide(&title).as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            mon.left + (mw - w) / 2,
            mon.top + (mh - h) / 2,
            w,
            h,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        );
        // barra oscura si Windows esta en oscuro
        let dark: u32 = (!util::light_theme()) as u32;
        windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute(hwnd, 20, &dark as *const _ as *const _, 4);
        hwnd
    }
}

pub fn close() {
    let Some(q) = QL.with(|q| q.borrow_mut().take()) else { return };
    unsafe {
        if let Body::Handler(h) = q.body {
            let unload: unsafe extern "system" fn(*mut c_void) -> i32 = std::mem::transmute(vfn(h, 6));
            unload(h);
            release(h);
        }
        DeleteObject(q.font);
        DestroyWindow(q.hwnd);
    }
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    match msg {
        WM_SIZE => {
            QL.with(|q| {
                if let Some(Ql { body: Body::Handler(h), .. }) = q.borrow().as_ref() {
                    let mut rc: RECT = std::mem::zeroed();
                    GetClientRect(hwnd, &mut rc);
                    let set_rect: unsafe extern "system" fn(*mut c_void, *const RECT) -> i32 = std::mem::transmute(vfn(*h, 4));
                    set_rect(*h, &rc);
                }
            });
            InvalidateRect(hwnd, std::ptr::null(), 1);
            0
        }
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            QL.with(|q| {
                if let Some(Ql { body: Body::Text(t), font, scroll, .. }) = q.borrow().as_ref() {
                    let mut rc: RECT = std::mem::zeroed();
                    GetClientRect(hwnd, &mut rc);
                    let light = util::light_theme();
                    let bg = if light { 0x00FFFFFF } else { 0x001E1E1E };
                    let br = CreateSolidBrush(bg);
                    FillRect(hdc, &rc, br);
                    DeleteObject(br);
                    SetBkMode(hdc, 1);
                    SetTextColor(hdc, if light { 0x00202020 } else { 0x00E0E0E0 });
                    let old = SelectObject(hdc, *font);
                    let mut r = RECT { left: 16, top: 12 - *scroll, right: rc.right - 16, bottom: rc.bottom + *scroll + 100_000 };
                    DrawTextW(hdc, t.as_ptr(), t.len() as i32, &mut r, DT_LEFT | DT_NOPREFIX | DT_EXPANDTABS | DT_WORDBREAK);
                    SelectObject(hdc, old);
                }
            });
            EndPaint(hwnd, &ps);
            0
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp >> 16) & 0xFFFF) as i16 as i32;
            QL.with(|q| {
                if let Some(q) = q.borrow_mut().as_mut() {
                    q.scroll = (q.scroll - delta).max(0);
                }
            });
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_KEYDOWN if wp == 0x1B || wp == 0x20 => {
            // Esc o Espacio: se cierra, como en Mac
            close();
            0
        }
        WM_CLOSE => {
            close();
            0
        }
        WM_ERASEBKGND => 1,
        WM_DPICHANGED => {
            let r = &*(lp as *const RECT);
            SetWindowPos(hwnd, std::ptr::null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
