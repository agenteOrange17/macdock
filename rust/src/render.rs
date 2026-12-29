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
    /// numerito rojo (descargas nuevas); 0 = no se dibuja
    pub badge: usize,
}

pub struct Frame<'a> {
    pub light: bool,
    pub scale: f32,
    pub background: (f32, f32, f32, f32),
    pub separator: Option<(f32, f32, f32)>, // x, y, alto
    pub icons: Vec<IconDraw<'a>>,
    pub label: Option<(String, f32, f32)>, // nombre, centro, parte de abajo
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
        let radius = 18.0 * s;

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
            if ic.badge > 0 {
                let t = if ic.badge > 99 { "99+".to_string() } else { ic.badge.to_string() };
                let fs = 11.0 * s;
                let tw = crate::text::measure(crate::text::Face::Semibold, &t, fs);
                let bh = 18.0 * s;
                let bw = (tw + 10.0 * s).max(bh);
                let (bx, by) = (x + w - bw * 0.75, y - bh * 0.2);
                if let Some(path) = rounded(bx, by, bw, bh, bh / 2.0) {
                    let mut p = Paint::default();
                    p.anti_alias = true;
                    p.set_color(Color::from_rgba8(255, 59, 48, 255));
                    c.fill_path(&path, &p, FillRule::Winding, Transform::identity(), None);
                }
                crate::text::draw_mid(c, crate::text::Face::Semibold, &t, bx + (bw - tw) / 2.0, by, bh, fs, [255, 255, 255, 255]);
            }
        }
        self.paint_label(f);
    }

    fn paint_label(&mut self, f: &Frame) {
        let Some((name, cx, bottom)) = &f.label else { return };
        let s = f.scale;
        let fs = 13.0 * s;
        let tw = crate::text::measure(crate::text::Face::Regular, name, fs);
        let (w, h) = (tw + 20.0 * s, 24.0 * s);
        let x = (cx - w / 2.0).clamp(2.0, self.canvas.width() as f32 - w - 2.0);
        let y = bottom - h;
        let th = theme(f.light);
        fill_rounded(&mut self.canvas, (x, y, w, h), 7.0 * s, th.panel);
        stroke_rounded(&mut self.canvas, (x, y, w, h), 7.0 * s, 1.0, th.edge);
        crate::text::draw_mid(&mut self.canvas, crate::text::Face::Regular, name, x + 10.0 * s, y, h, fs, th.fg);
    }

    /// copia el dibujo a la ventana (Windows quiere azul-verde-rojo; tiny-skia da rojo-verde-azul)
    pub fn canvas(&mut self) -> &mut Pixmap {
        &mut self.canvas
    }

    pub fn show(&mut self, hwnd: HWND, x: i32, y: i32) {
        self.show_alpha(hwnd, x, y, 255);
    }

    /// para ventanas normales (no transparentes): copia el dibujo al DC de la ventana en WM_PAINT
    pub fn blit(&mut self, hdc: windows_sys::Win32::Graphics::Gdi::HDC) {
        let (w, h) = (self.canvas.width(), self.canvas.height());
        let src = self.canvas.data();
        unsafe {
            let dst = std::slice::from_raw_parts_mut(self.bits, src.len());
            for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
                d[0] = s[2];
                d[1] = s[1];
                d[2] = s[0];
                d[3] = 255;
            }
            windows_sys::Win32::Graphics::Gdi::BitBlt(hdc, 0, 0, w as i32, h as i32, self.dc, 0, 0, windows_sys::Win32::Graphics::Gdi::SRCCOPY);
        }
    }

    /// igual que show, pero con toda la ventana mas o menos transparente (para aparecer suave)
    pub fn show_alpha(&mut self, hwnd: HWND, x: i32, y: i32, alpha: u8) {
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
            let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: alpha, AlphaFormat: AC_SRC_ALPHA as u8 };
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

/// cuadro de la musica: la portada (redondeada) o, si no hay, la notita en rosa
pub fn music_art(pm: &mut tiny_skia::Pixmap, art: (f32, f32, f32, f32), cover: Option<&tiny_skia::Pixmap>, radius: f32, glyph_px: f32) {
    match cover {
        Some(px) => {
            let Some(path) = rounded(art.0, art.1, art.2, art.3, radius) else { return };
            let Some(mut mask) = tiny_skia::Mask::new(pm.width(), pm.height()) else { return };
            mask.fill_path(&path, FillRule::Winding, true, Transform::identity());
            // la portada llena el cuadro (recortando lo que sobre si no es cuadrada)
            let k = (art.2 / px.width() as f32).max(art.3 / px.height() as f32);
            let (w, h) = (px.width() as f32 * k, px.height() as f32 * k);
            let t = Transform::from_row(k, 0.0, 0.0, k, art.0 + (art.2 - w) / 2.0, art.1 + (art.3 - h) / 2.0);
            let paint = tiny_skia::PixmapPaint { quality: tiny_skia::FilterQuality::Bicubic, ..Default::default() };
            pm.draw_pixmap(0, 0, px.as_ref(), &paint, t, Some(&mask));
        }
        None => {
            fill_rounded(pm, art, radius, [255, 55, 95, 255]);
            crate::text::draw_centered(pm, crate::text::Face::Icons, '\u{E8D6}', art.0 + art.2 / 2.0, art.1 + art.3 / 2.0, glyph_px, [255, 255, 255, 255]);
        }
    }
}

pub fn rounded(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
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

pub fn fill_rounded(pm: &mut Pixmap, r: (f32, f32, f32, f32), radius: f32, rgba: [u8; 4]) {
    if let Some(path) = rounded(r.0, r.1, r.2, r.3, radius) {
        let mut p = Paint::default();
        p.anti_alias = true;
        p.set_color(Color::from_rgba8(rgba[0], rgba[1], rgba[2], rgba[3]));
        pm.fill_path(&path, &p, FillRule::Winding, Transform::identity(), None);
    }
}

pub fn stroke_rounded(pm: &mut Pixmap, r: (f32, f32, f32, f32), radius: f32, width: f32, rgba: [u8; 4]) {
    if let Some(path) = rounded(r.0, r.1, r.2, r.3, radius) {
        let mut p = Paint::default();
        p.anti_alias = true;
        p.set_color(Color::from_rgba8(rgba[0], rgba[1], rgba[2], rgba[3]));
        let st = Stroke { width, ..Stroke::default() };
        pm.stroke_path(&path, &p, &st, Transform::identity(), None);
    }
}

pub fn fill_rect(pm: &mut Pixmap, r: (f32, f32, f32, f32), rgba: [u8; 4]) {
    if let Some(rect) = Rect::from_xywh(r.0, r.1, r.2.max(0.01), r.3.max(0.01)) {
        let mut p = Paint::default();
        p.set_color(Color::from_rgba8(rgba[0], rgba[1], rgba[2], rgba[3]));
        pm.fill_rect(rect, &p, Transform::identity(), None);
    }
}

pub fn fill_circle(pm: &mut Pixmap, cx: f32, cy: f32, r: f32, rgba: [u8; 4]) {
    if let Some(path) = PathBuilder::from_circle(cx, cy, r) {
        let mut p = Paint::default();
        p.anti_alias = true;
        p.set_color(Color::from_rgba8(rgba[0], rgba[1], rgba[2], rgba[3]));
        pm.fill_path(&path, &p, FillRule::Winding, Transform::identity(), None);
    }
}

/// dibuja un icono estirado al cuadro pedido
pub fn draw_icon(pm: &mut Pixmap, icon: &Pixmap, r: (f32, f32, f32, f32), opacity: f32) {
    let sx = r.2 / icon.width() as f32;
    let sy = r.3 / icon.height() as f32;
    let pp = PixmapPaint { quality: tiny_skia::FilterQuality::Bicubic, opacity, ..PixmapPaint::default() };
    pm.draw_pixmap(0, 0, icon.as_ref(), &pp, Transform::from_row(sx, 0.0, 0.0, sy, r.0, r.1), None);
}

/// colores del tema: (fondo de panel, texto, texto tenue, borde)
pub struct Theme {
    pub panel: [u8; 4],
    pub fg: [u8; 4],
    pub dim: [u8; 4],
    pub edge: [u8; 4],
    pub select: [u8; 4],
}

pub fn theme(light: bool) -> Theme {
    if light {
        Theme { panel: [246, 246, 248, 252], fg: [20, 20, 22, 255], dim: [20, 20, 22, 150], edge: [0, 0, 0, 40], select: [10, 110, 245, 255] }
    } else {
        Theme { panel: [34, 34, 38, 252], fg: [245, 245, 247, 255], dim: [245, 245, 247, 150], edge: [255, 255, 255, 46], select: [10, 110, 245, 255] }
    }
}

/// botones de ventana de Mac (rojo, amarillo, verde) en (x, y); `symbols`: con los dibujitos (mouse encima)
pub fn traffic_lights(pm: &mut Pixmap, x: f32, y: f32, s: f32, active: bool, symbols: bool, light: bool) {
    let fill = [[255, 95, 87, 255], [254, 188, 46, 255], [40, 200, 64, 255]];
    let edge = [[224, 68, 62, 255], [222, 161, 35, 255], [26, 171, 41, 255]];
    let off = if light { [206, 206, 210, 255] } else { [78, 78, 84, 255] };
    let d = 12.5 * s;
    for i in 0..3 {
        let cx = x + d / 2.0 + i as f32 * 20.0 * s;
        let cy = y + d / 2.0;
        let on = active || symbols;
        fill_circle(pm, cx, cy, d / 2.0, if on { edge[i] } else { [0, 0, 0, 40] });
        fill_circle(pm, cx, cy, d / 2.0 - (0.7 * s).max(0.8), if on { fill[i] } else { off });
        if symbols && i == 0 {
            let k = d * 0.21;
            let mut pb = PathBuilder::new();
            pb.move_to(cx - k, cy - k);
            pb.line_to(cx + k, cy + k);
            pb.move_to(cx - k, cy + k);
            pb.line_to(cx + k, cy - k);
            if let Some(p) = pb.finish() {
                let mut paint = Paint::default();
                paint.anti_alias = true;
                paint.set_color(Color::from_rgba8(90, 0, 0, 215));
                let st = Stroke { width: (1.05 * s).max(1.0), line_cap: tiny_skia::LineCap::Round, ..Default::default() };
                pm.stroke_path(&p, &paint, &st, Transform::identity(), None);
            }
        }
    }
}
