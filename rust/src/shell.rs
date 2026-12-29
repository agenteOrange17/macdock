// Cosas del Explorador de Windows: el icono de cualquier cosa (programa, acceso directo, app de la Tienda,
// carpeta, papelera) y la lista de apps instaladas (la misma que muestra el menu Inicio).

use std::ffi::c_void;
use tiny_skia::{IntSize, Pixmap};
use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::SIZE;
use windows_sys::Win32::Graphics::Gdi::{CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::UI::Shell::{SHCreateItemFromParsingName, SHGetKnownFolderItem};

use crate::util::{from_wide, wide};

const IID_ISHELLITEM: GUID = GUID { data1: 0x43826d1e, data2: 0xe718, data3: 0x42ee, data4: [0xbc, 0x55, 0xa1, 0xe2, 0x61, 0xc3, 0x7b, 0xfe] };
const IID_IMAGEFACTORY: GUID = GUID { data1: 0xbcc18b79, data2: 0xba16, data3: 0x442f, data4: [0x80, 0xc4, 0x8a, 0x59, 0xc3, 0x0c, 0x46, 0x3b] };
const IID_IENUMSHELLITEMS: GUID = GUID { data1: 0x70629033, data2: 0xe363, data3: 0x4a28, data4: [0xa5, 0x67, 0x0d, 0xb7, 0x80, 0x06, 0xe6, 0xd7] };
const BHID_ENUMITEMS: GUID = GUID { data1: 0x94f60519, data2: 0x2850, data3: 0x4924, data4: [0xaa, 0x5a, 0xd1, 0x5e, 0x84, 0x86, 0x80, 0x39] };
const FOLDERID_APPSFOLDER: GUID = GUID { data1: 0x1e87508d, data2: 0x89c2, data3: 0x42f0, data4: [0x8a, 0x7e, 0x64, 0x5a, 0x0f, 0x50, 0xca, 0x58] };

pub const RECYCLE_BIN: &str = "::{645FF040-5081-101B-9F08-00AA002F954E}";

// Interfaces COM llamadas a mano (solo los metodos que se usan, por su lugar en la tabla)
unsafe fn vfn(obj: *mut c_void, idx: usize) -> usize {
    let vtbl = *(obj as *const *const usize);
    *vtbl.add(idx)
}
unsafe fn release(obj: *mut c_void) {
    if !obj.is_null() {
        let f: unsafe extern "system" fn(*mut c_void) -> u32 = std::mem::transmute(vfn(obj, 2));
        f(obj);
    }
}

/// icono (o miniatura de icono) de cualquier cosa del Explorador, del tamaño pedido
pub fn image(path: &str, size: i32) -> Option<Pixmap> {
    image_flags(path, size, 0x4 | 0x1)
}

/// miniatura de verdad (fotos, videos, PDF...) o, si no tiene, su icono
pub fn thumbnail(path: &str, size: i32) -> Option<Pixmap> {
    image_flags(path, size, 0x1)
}

fn image_flags(path: &str, size: i32, flags: i32) -> Option<Pixmap> {
    unsafe {
        let mut fac: *mut c_void = std::ptr::null_mut();
        let p = wide(path);
        if SHCreateItemFromParsingName(p.as_ptr(), std::ptr::null_mut(), &IID_IMAGEFACTORY, &mut fac) != 0 || fac.is_null() {
            return None;
        }
        // IShellItemImageFactory::GetImage(tamaño, opciones, &imagen)  — 0x4 = solo icono, 0x1 = puede venir mas grande
        let get: unsafe extern "system" fn(*mut c_void, SIZE, i32, *mut HBITMAP) -> i32 = std::mem::transmute(vfn(fac, 3));
        let mut hb: HBITMAP = std::ptr::null_mut();
        let hr = get(fac, SIZE { cx: size, cy: size }, flags, &mut hb);
        release(fac);
        if hr != 0 || hb.is_null() {
            return None;
        }
        let px = bitmap_to_pixmap(hb);
        DeleteObject(hb);
        px
    }
}

unsafe fn bitmap_to_pixmap(hb: HBITMAP) -> Option<Pixmap> {
    let mut bm: BITMAP = std::mem::zeroed();
    GetObjectW(hb, std::mem::size_of::<BITMAP>() as i32, &mut bm as *mut BITMAP as *mut c_void);
    let (w, h) = (bm.bmWidth, bm.bmHeight.abs());
    if w <= 0 || h <= 0 || w > 2048 || h > 2048 {
        return None;
    }
    let mut bi: BITMAPINFO = std::mem::zeroed();
    bi.bmiHeader = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: w,
        biHeight: -h,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB,
        ..std::mem::zeroed()
    };
    let mut bgra = vec![0u8; (w * h * 4) as usize];
    let dc = CreateCompatibleDC(std::ptr::null_mut());
    let lines = GetDIBits(dc, hb, 0, h as u32, bgra.as_mut_ptr() as *mut c_void, &mut bi, DIB_RGB_COLORS);
    DeleteDC(dc);
    if lines == 0 {
        return None;
    }
    let has_alpha = bgra.chunks(4).any(|p| p[3] != 0);
    // a veces viene ya "premultiplicado" y a veces no: si algun color pasa a su transparencia, no lo esta
    let straight = has_alpha && bgra.chunks(4).any(|p| p[0] > p[3] || p[1] > p[3] || p[2] > p[3]);
    let mut rgba = Vec::with_capacity(bgra.len());
    for p in bgra.chunks(4) {
        let a = if has_alpha { p[3] } else { 255 };
        if straight {
            let pm = |c: u8| ((c as u16 * a as u16 + 127) / 255) as u8;
            rgba.extend_from_slice(&[pm(p[2]), pm(p[1]), pm(p[0]), a]);
        } else {
            rgba.extend_from_slice(&[p[2].min(a), p[1].min(a), p[0].min(a), a]);
        }
    }
    Pixmap::from_vec(rgba, IntSize::from_wh(w as u32, h as u32)?)
}

unsafe fn display_name(item: *mut c_void, sigdn: i32) -> Option<String> {
    let get: unsafe extern "system" fn(*mut c_void, i32, *mut *mut u16) -> i32 = std::mem::transmute(vfn(item, 5));
    let mut s: *mut u16 = std::ptr::null_mut();
    if get(item, sigdn, &mut s) != 0 || s.is_null() {
        return None;
    }
    let mut n = 0;
    while *s.add(n) != 0 {
        n += 1;
    }
    let out = from_wide(std::slice::from_raw_parts(s, n));
    CoTaskMemFree(s as *const c_void);
    Some(out)
}

/// nombre que muestra Windows para algo ("shell:AppsFolder\\..." -> "WhatsApp")
pub fn name_of(path: &str) -> Option<String> {
    unsafe {
        let mut item: *mut c_void = std::ptr::null_mut();
        let p = wide(path);
        if SHCreateItemFromParsingName(p.as_ptr(), std::ptr::null_mut(), &IID_ISHELLITEM, &mut item) != 0 || item.is_null() {
            return None;
        }
        let n = display_name(item, 0);
        release(item);
        n.filter(|s| !s.is_empty())
    }
}

/// SHGetPropertyStoreForWindow, cargada al usarse (asi compila igual con cualquier version de las librerias)
unsafe fn property_store_for_window(hwnd: windows_sys::Win32::Foundation::HWND, riid: *const GUID, ppv: *mut *mut c_void) -> i32 {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    let m = LoadLibraryW(wide("shell32.dll").as_ptr());
    if m.is_null() {
        return -1;
    }
    let Some(f) = GetProcAddress(m, b"SHGetPropertyStoreForWindow\0".as_ptr()) else { return -1 };
    let f: unsafe extern "system" fn(windows_sys::Win32::Foundation::HWND, *const GUID, *mut *mut c_void) -> i32 = std::mem::transmute(f);
    f(hwnd, riid, ppv)
}

const IID_IPROPERTYSTORE: GUID = GUID { data1: 0x886d8eeb, data2: 0x8cf2, data3: 0x4446, data4: [0x8d, 0x02, 0xcd, 0xba, 0x1d, 0xbd, 0xcf, 0x99] };

#[repr(C)]
struct PropKey {
    fmtid: GUID,
    pid: u32,
}

/// identidad de la app de una ventana (AppUserModelID). Las apps de la Tienda (WhatsApp, Calculadora...)
/// la tienen siempre; con ella se sacan su icono y su nombre de verdad
pub fn window_app_id(hwnd: windows_sys::Win32::Foundation::HWND) -> Option<String> {
    const PKEY_APPUSERMODEL_ID: PropKey = PropKey {
        fmtid: GUID { data1: 0x9f4c2855, data2: 0x9f79, data3: 0x4b39, data4: [0xa8, 0xd0, 0xe1, 0xd4, 0x2d, 0xe1, 0xd5, 0xf3] },
        pid: 5,
    };
    unsafe {
        let mut ps: *mut c_void = std::ptr::null_mut();
        if property_store_for_window(hwnd, &IID_IPROPERTYSTORE, &mut ps) != 0 || ps.is_null() {
            return None;
        }
        // IPropertyStore::GetValue (lugar 5) -> PROPVARIANT (tipo en los 2 primeros bytes, texto en el byte 8)
        let get: unsafe extern "system" fn(*mut c_void, *const PropKey, *mut [u64; 3]) -> i32 = std::mem::transmute(vfn(ps, 5));
        let mut pv = [0u64; 3];
        let hr = get(ps, &PKEY_APPUSERMODEL_ID, &mut pv);
        release(ps);
        if hr != 0 {
            return None;
        }
        let vt = (pv[0] & 0xFFFF) as u16;
        let s = pv[1] as *mut u16;
        if vt != 31 || s.is_null() {
            return None; // 31 = texto
        }
        let mut n = 0;
        while *s.add(n) != 0 {
            n += 1;
        }
        let out = from_wide(std::slice::from_raw_parts(s, n));
        CoTaskMemFree(s as *const c_void);
        Some(out).filter(|x| !x.is_empty())
    }
}

/// apps de la carpeta "Aplicaciones" de Windows: (nombre, lo que se abre)
pub fn apps_folder() -> Vec<(String, String)> {
    let mut out = Vec::new();
    unsafe {
        let mut folder: *mut c_void = std::ptr::null_mut();
        if SHGetKnownFolderItem(&FOLDERID_APPSFOLDER, 0, std::ptr::null_mut(), &IID_ISHELLITEM, &mut folder) != 0 || folder.is_null() {
            let p = wide("shell:AppsFolder");
            if SHCreateItemFromParsingName(p.as_ptr(), std::ptr::null_mut(), &IID_ISHELLITEM, &mut folder) != 0 || folder.is_null() {
                return out;
            }
        }
        // IShellItem::BindToHandler(null, BHID_EnumItems, IID_IEnumShellItems, &lista)
        let bind: unsafe extern "system" fn(*mut c_void, *mut c_void, *const GUID, *const GUID, *mut *mut c_void) -> i32 = std::mem::transmute(vfn(folder, 3));
        let mut en: *mut c_void = std::ptr::null_mut();
        let hr = bind(folder, std::ptr::null_mut(), &BHID_ENUMITEMS, &IID_IENUMSHELLITEMS, &mut en);
        release(folder);
        if hr != 0 || en.is_null() {
            return out;
        }
        let next: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void, *mut u32) -> i32 = std::mem::transmute(vfn(en, 3));
        loop {
            let mut item: *mut c_void = std::ptr::null_mut();
            let mut got = 0u32;
            if next(en, 1, &mut item, &mut got) != 0 || got == 0 || item.is_null() {
                break;
            }
            let name = display_name(item, 0); // nombre normal
            let id = display_name(item, 0x80018001u32 as i32); // id dentro de la carpeta
            release(item);
            if let (Some(n), Some(i)) = (name, id) {
                if !n.trim().is_empty() && !i.trim().is_empty() {
                    out.push((n, format!("shell:AppsFolder\\{}", i)));
                }
            }
            if out.len() > 3000 {
                break;
            }
        }
        release(en);
    }
    out
}

/// arrastrar archivos de MacDock a cualquier app o carpeta (copiar, mover o acceso directo: lo decide quien recibe)
pub fn drag_files(hwnd: windows_sys::Win32::Foundation::HWND, paths: &[std::path::PathBuf]) {
    use windows_sys::Win32::UI::Shell::{ILClone, ILFindLastID, ILFree, ILRemoveLastID, SHCreateDataObject, SHDoDragDrop, SHParseDisplayName};
    const IID_IDATAOBJECT: GUID = GUID { data1: 0x0000010e, data2: 0, data3: 0, data4: [0xc0, 0, 0, 0, 0, 0, 0, 0x46] };
    let Some(first) = paths.first() else { return };
    unsafe {
        // todos deben estar en la misma carpeta (la de la primera)
        let mut fulls = Vec::new();
        for p in paths.iter().filter(|p| p.parent() == first.parent()) {
            let mut full: *mut windows_sys::Win32::UI::Shell::Common::ITEMIDLIST = std::ptr::null_mut();
            if SHParseDisplayName(wide(&p.to_string_lossy()).as_ptr(), std::ptr::null_mut(), &mut full, 0, std::ptr::null_mut()) == 0 && !full.is_null() {
                fulls.push(full);
            }
        }
        if fulls.is_empty() {
            return;
        }
        let parent = ILClone(fulls[0]);
        ILRemoveLastID(parent);
        let children: Vec<*const windows_sys::Win32::UI::Shell::Common::ITEMIDLIST> = fulls.iter().map(|f| ILFindLastID(*f) as *const _).collect();
        let mut obj: *mut c_void = std::ptr::null_mut();
        if SHCreateDataObject(parent, children.len() as u32, children.as_ptr(), std::ptr::null_mut(), &IID_IDATAOBJECT, &mut obj) == 0 && !obj.is_null() {
            let mut effect: u32 = 0;
            SHDoDragDrop(hwnd, obj, std::ptr::null_mut(), 1 | 2 | 4, &mut effect);
            release(obj);
        }
        ILFree(parent);
        for f in fulls {
            ILFree(f);
        }
    }
}

/// busca archivos y carpetas con el indice que Windows ya tiene (rapido, sin recorrer el disco)
/// (nombre, ruta). Puede tardar un poquito: llamarla desde otro hilo.
pub fn search_files(query: &str, max: usize) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let home = std::env::var("USERPROFILE").unwrap_or_default();
    let enc: String = query.bytes().map(|b| if b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b'_' { (b as char).to_string() } else { format!("%{:02X}", b) }).collect();
    let src = format!("search-ms:query={}&crumb=location:{}", enc, home);
    unsafe {
        let mut folder: *mut c_void = std::ptr::null_mut();
        if SHCreateItemFromParsingName(wide(&src).as_ptr(), std::ptr::null_mut(), &IID_ISHELLITEM, &mut folder) != 0 || folder.is_null() {
            return out;
        }
        let bind: unsafe extern "system" fn(*mut c_void, *mut c_void, *const GUID, *const GUID, *mut *mut c_void) -> i32 = std::mem::transmute(vfn(folder, 3));
        let mut en: *mut c_void = std::ptr::null_mut();
        let hr = bind(folder, std::ptr::null_mut(), &BHID_ENUMITEMS, &IID_IENUMSHELLITEMS, &mut en);
        release(folder);
        if hr != 0 || en.is_null() {
            return out;
        }
        let next: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void, *mut u32) -> i32 = std::mem::transmute(vfn(en, 3));
        while out.len() < max {
            let mut item: *mut c_void = std::ptr::null_mut();
            let mut got = 0u32;
            if next(en, 1, &mut item, &mut got) != 0 || got == 0 || item.is_null() {
                break;
            }
            let path = display_name(item, 0x80058000u32 as i32); // ruta del archivo
            let name = display_name(item, 0);
            release(item);
            if let (Some(p), Some(n)) = (path, name) {
                out.push((n, p));
            }
        }
        release(en);
    }
    out
}
