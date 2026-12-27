// Dibuja el dock en memoria (con bordes suaves) y lo pone en pantalla de un jalon.

use std::ffi::c_void;
use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, PixmapPaint, Rect, Stroke, Transform};
use windows_sys::Win32::Foundation::{HWND, POINT, SIZE};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{UpdateLayeredWindow, ULW_ALPHA};

pub struct IconDraw<'a> {
    pub rect: (f32, f32, f32, f32),
    pub pixmap: Option<&'a Pixmap>,
    pub running: bool,
    pub active: bool,
    pub dot_y: f32,
}

pub struct Frame<'a> {
    pub light: bool,
    pub scale: f32,
    pub background: (f32, f32, f32, f32),
    pub separator: Option<(f32, f32, f32)>, // x, y, alto
    pub icons: Vec<IconDraw<'a>>,
}

/// Lienzo + la imagen de Windows donde se copia (se reusan, no se crean en cada cuadro)
pub struct Surface {
    canvas: Pixmap,
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
}

impl Surface {
    pub fn new(w: u32, h: u32) -> Surface {
        let (w, h) = (w.max(1), h.max(1));
        unsafe {
            let screen = GetDC(std::ptr::null_mut());
            let dc = CreateCompatibleDC(screen);
            ReleaseDC(std::ptr::null_mut(), screen);
            let mut bi: BITMAPINFO = std::mem::zeroed();
            bi.bmiHeader = BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..std::mem::zeroed()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            let bmp = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            let old = SelectObject(dc, bmp);
            Surface { canvas: Pixmap::new(w, h).expect("tamaño"), dc, bmp, old, bits: bits as *mut u8 }
        }
    }

    pub fn width(&self) -> u32 {
        self.canvas.width()
    }
    pub fn height(&self) -> u32 {
        self.canvas.height()
    }

    pub fn paint(&mut self, f: &Frame) {
        let c = &mut self.canvas;
        c.fill(Color::TRANSPARENT);
        let s = f.scale;
        let (bx, by, bw, bh) = f.background;
        let radius = 16.0 * s;

        // fondo tipo vidrio
        if let Some(path) = rounded(bx, by, bw, bh, radius) {
            let mut p = Paint::default();
            p.anti_alias = true;
            p.set_color(if f.light { Color::from_rgba8(246, 246, 248, 205) } else { Color::from_rgba8(36, 36, 40, 190) });
            c.fill_path(&path, &p, FillRule::Winding, Transform::identity(), None);
            // filo suave
            p.set_color(if f.light { Color::from_rgba8(0, 0, 0, 40) } else { Color::from_rgba8(255, 255, 255, 46) });
            let st = Stroke { width: 1.0 * s.max(1.0), ..Stroke::default() };
            c.stroke_path(&path, &p, &st, Transform::identity(), None);
        }

        if let Some((x, y, h)) = f.separator {
            if let Some(r) = Rect::from_xywh(x - 0.5 * s, y, 1.0 * s.max(1.0), h) {
                let mut p = Paint::default();
                p.set_color(if f.light { Color::from_rgba8(0, 0, 0, 50) } else { Color::from_rgba8(255, 255, 255, 60) });
                c.fill_rect(r, &p, Transform::identity(), None);
            }
        }

        for ic in &f.icons {
            let (x, y, w, h) = ic.rect;
            match ic.pixmap {
                Some(px) => {
                    let sx = w / px.width() as f32;
                    let sy = h / px.height() as f32;
                    let pp = PixmapPaint { quality: tiny_skia::FilterQuality::Bicubic, ..PixmapPaint::default() };
                    c.draw_pixmap(0, 0, px.as_ref(), &pp, Transform::from_row(sx, 0.0, 0.0, sy, x, y), None);
                }
                None => {
                    // sin icono: cuadrito gris para que se vea que ahi hay algo
                    if let Some(path) = rounded(x + w * 0.08, y + h * 0.08, w * 0.84, h * 0.84, w * 0.22) {
                        let mut p = Paint::default();
                        p.anti_alias = true;
                        p.set_color(Color::from_rgba8(140, 140, 150, 220));
                        c.fill_path(&path, &p, FillRule::Winding, Transform::identity(), None);
                    }
                }
            }
            if ic.running {
                let r = if ic.active { 2.6 } else { 2.0 } * s;
                if let Some(path) = PathBuilder::from_circle(x + w / 2.0, ic.dot_y, r) {
                    let mut p = Paint::default();
                    p.anti_alias = true;
                    p.set_color(if f.light { Color::from_rgba8(30, 30, 34, 230) } else { Color::from_rgba8(235, 235, 240, 230) });
                    c.fill_path(&path, &p, FillRule::Winding, Transform::identity(), None);
                }
            }
        }
    }

    /// copia el dibujo a la ventana (Windows quiere azul-verde-rojo; tiny-skia da rojo-verde-azul)
    pub fn show(&mut self, hwnd: HWND, x: i32, y: i32) {
        let (w, h) = (self.canvas.width(), self.canvas.height());
        let src = self.canvas.data();
        unsafe {
            let dst = std::slice::from_raw_parts_mut(self.bits, src.len());
            for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
                d[0] = s[2];
                d[1] = s[1];
                d[2] = s[0];
                d[3] = s[3];
            }
            let pos = POINT { x, y };
            let size = SIZE { cx: w as i32, cy: h as i32 };
            let zero = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
            UpdateLayeredWindow(hwnd, std::ptr::null_mut(), &pos, &size, self.dc, &zero, 0, &blend, ULW_ALPHA);
        }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bmp);
            DeleteDC(self.dc);
        }
    }
}

fn rounded(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    let r = r.min(w / 2.0).min(h / 2.0);
    let k = 0.5523 * r; // curva de circulo
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();
    pb.finish()
}
