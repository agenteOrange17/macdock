// Iconos de apps en grande (256 px), convertidos a una imagen lista para dibujar.
// Se usa la lista de iconos de Windows (la misma del Explorador), asi funcionan .exe, .lnk y apps de la Tienda.

use std::ffi::c_void;
use tiny_skia::{IntSize, Pixmap};
use windows_sys::core::GUID;
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS,
};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL;
use windows_sys::Win32::UI::Shell::{SHGetFileInfoW, SHGetImageList, SHFILEINFOW, SHGFI_SYSICONINDEX};
use windows_sys::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};

use crate::util::wide;

const IID_IMAGELIST: GUID = GUID { data1: 0x46EB5926, data2: 0x582E, data3: 0x4017, data4: [0x9F, 0xDF, 0xE8, 0x99, 0x8D, 0xAA, 0x09, 0x50] };
const SHIL_JUMBO: i32 = 4;
const SHIL_EXTRALARGE: i32 = 2;

// IImageList (COM) a mano: solo usamos GetIcon (lugar 10 de su tabla) y Release (lugar 2)
type GetIconFn = unsafe extern "system" fn(this: *mut c_void, i: i32, flags: u32, icon: *mut HICON) -> i32;
type ReleaseFn = unsafe extern "system" fn(this: *mut c_void) -> u32;

pub fn load(path: &str) -> Option<Pixmap> {
    unsafe {
        let mut sfi: SHFILEINFOW = std::mem::zeroed();
        let p = wide(path);
        if SHGetFileInfoW(p.as_ptr(), FILE_ATTRIBUTE_NORMAL, &mut sfi, std::mem::size_of::<SHFILEINFOW>() as u32, SHGFI_SYSICONINDEX) == 0 {
            return None;
        }
        for list in [SHIL_JUMBO, SHIL_EXTRALARGE] {
            let mut il: *mut c_void = std::ptr::null_mut();
            if SHGetImageList(list, &IID_IMAGELIST, &mut il) != 0 || il.is_null() {
                continue;
            }
            let vtbl = *(il as *const *const usize);
            let get_icon: GetIconFn = std::mem::transmute(*vtbl.add(10));
            let release: ReleaseFn = std::mem::transmute(*vtbl.add(2));
            let mut hicon: HICON = std::ptr::null_mut();
            let hr = get_icon(il, sfi.iIcon, 0x1 /* ILD_TRANSPARENT */, &mut hicon);
            release(il);
            if hr == 0 && !hicon.is_null() {
                let px = icon_to_pixmap(hicon);
                DestroyIcon(hicon);
                if px.is_some() {
                    return px;
                }
            }
        }
        None
    }
}

// HICON -> pixeles (premultiplicados, como los quiere tiny-skia)
unsafe fn icon_to_pixmap(hicon: HICON) -> Option<Pixmap> {
    let mut ii: ICONINFO = std::mem::zeroed();
    if GetIconInfo(hicon, &mut ii) == 0 {
        return None;
    }
    let result = (|| {
        if ii.hbmColor.is_null() {
            return None;
        }
        let mut bm: BITMAP = std::mem::zeroed();
        GetObjectW(ii.hbmColor, std::mem::size_of::<BITMAP>() as i32, &mut bm as *mut BITMAP as *mut c_void);
        let (w, h) = (bm.bmWidth, bm.bmHeight);
        if w <= 0 || h <= 0 {
            return None;
        }
        let mut bi: BITMAPINFO = std::mem::zeroed();
        bi.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h, // de arriba hacia abajo
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..std::mem::zeroed()
        };
        let mut bgra = vec![0u8; (w * h * 4) as usize];
        let dc = CreateCompatibleDC(std::ptr::null_mut());
        let lines = GetDIBits(dc, ii.hbmColor, 0, h as u32, bgra.as_mut_ptr() as *mut c_void, &mut bi, DIB_RGB_COLORS);
        DeleteDC(dc);
        if lines == 0 {
            return None;
        }
        // iconos viejos sin transparencia: todo opaco
        let has_alpha = bgra.chunks(4).any(|p| p[3] != 0);
        let mut rgba = Vec::with_capacity(bgra.len());
        for p in bgra.chunks(4) {
            let a = if has_alpha { p[3] } else { 255 };
            let pm = |c: u8| ((c as u16 * a as u16 + 127) / 255) as u8;
            rgba.extend_from_slice(&[pm(p[2]), pm(p[1]), pm(p[0]), a]);
        }
        Pixmap::from_vec(rgba, IntSize::from_wh(w as u32, h as u32)?)
    })();
    if !ii.hbmColor.is_null() {
        DeleteObject(ii.hbmColor);
    }
    if !ii.hbmMask.is_null() {
        DeleteObject(ii.hbmMask);
    }
    result
}

/// Iconos parejos como en Mac: recorta el margen transparente y todos ocupan el mismo espacio.
/// Los iconos viejos y chiquitos se dejan como estan (se ven centrados en su espacio).
pub fn trim(px: Pixmap) -> Pixmap {
    let (w, h) = (px.width() as usize, px.height() as usize);
    let data = px.data();
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0usize, 0usize);
    for y in 0..h {
        for x in 0..w {
            if data[(y * w + x) * 4 + 3] > 20 {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
        }
    }
    if x1 < x0 || y1 < y0 {
        return px;
    }
    let side = (x1 - x0 + 1).max(y1 - y0 + 1);
    let small = (side as f32) < w as f32 * 0.5;
    let cx = (x0 + x1 + 1) / 2;
    let cy = (y0 + y1 + 1) / 2;
    let half = side / 2;
    let sx = cx.saturating_sub(half).min(w.saturating_sub(side));
    let sy = cy.saturating_sub(half).min(h.saturating_sub(side));
    let Some(rect) = tiny_skia::IntRect::from_xywh(sx as i32, sy as i32, side as u32, side as u32) else { return px };
    let Some(crop) = px.clone_rect(rect) else { return px };
    if !small {
        return crop;
    }
    // icono viejo y chiquito (Windows lo deja en una esquina): va sobre una placa redondeada clara,
    // como hace macOS con los iconos que no siguen su forma; asi no se ve perdido ni gigante y borroso
    let big = (side as f32 * 1.7).max(24.0) as u32;
    let Some(mut out) = Pixmap::new(big, big) else { return crop };
    let inset = big as f32 * 0.04;
    let plate = (inset, inset, big as f32 - inset * 2.0, big as f32 - inset * 2.0);
    crate::render::fill_rounded(&mut out, plate, plate.2 * 0.225, [242, 242, 246, 255]);
    crate::render::stroke_rounded(&mut out, plate, plate.2 * 0.225, 1.0, [0, 0, 0, 28]);
    let off = ((big - side as u32) / 2) as i32;
    out.draw_pixmap(off, off, crop.as_ref(), &tiny_skia::PixmapPaint::default(), tiny_skia::Transform::identity(), None);
    out
}
