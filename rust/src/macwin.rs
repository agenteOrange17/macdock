// Lo comun de las ventanas estilo Mac (Monitor de Actividad, Optimizar, Concentracion, Reloj):
// marco con sombra, barra de titulo con los botones de colores, y arrastrar desde la barra.

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowRect, SetWindowPos, HWND_NOTOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE};

use crate::render;
use crate::text::{self, Face};
use crate::menu;

pub const BAR_H: f32 = 52.0;

pub type R = (f32, f32, f32, f32);

pub fn inside(r: R, x: f32, y: f32) -> bool {
    x >= r.0 && x <= r.0 + r.2 && y >= r.1 && y <= r.1 + r.3
}

/// dibuja el marco y devuelve donde esta el boton rojo (cerrar)
pub fn paint_frame(pm: &mut tiny_skia::Pixmap, m: f32, pw: f32, ph: f32, d: f32, light: bool, title: &str, hover_close: bool) -> R {
    let th = render::theme(light);
    let win = (m, m, pw, ph);
    menu::shadow(pm, win, 12.0 * d, d);
    render::fill_rounded(pm, win, 12.0 * d, if light { [250, 250, 252, 255] } else { [30, 30, 34, 255] });
    render::stroke_rounded(pm, win, 12.0 * d, 1.0, th.edge);
    let bar = BAR_H * d;
    render::fill_rect(pm, (m, m + bar, pw, 1.0), th.edge);
    render::traffic_lights(pm, m + 16.0 * d, m + (bar - 12.5 * d) / 2.0, d, true, hover_close, light);
    text::draw_mid(pm, Face::Semibold, title, m + 90.0 * d, m, bar, 14.0 * d, th.fg);
    (m + 10.0 * d, m + 10.0 * d, 26.0 * d, bar - 20.0 * d)
}

/// ¿ese punto (de pantalla) es la barra de titulo, fuera de los controles? (para arrastrar la ventana)
pub fn is_caption(pos: (i32, i32), m: f32, pw: f32, d: f32, sx: f32, sy: f32, controls: &[R]) -> bool {
    let (x, y) = (sx - pos.0 as f32, sy - pos.1 as f32);
    let in_bar = y >= m && y <= m + BAR_H * d && x >= m && x <= m + pw;
    in_bar && !controls.iter().any(|r| inside(*r, x, y))
}

pub fn window_pos(h: HWND) -> (i32, i32) {
    unsafe {
        let mut rc = std::mem::zeroed();
        GetWindowRect(h, &mut rc);
        (rc.left, rc.top)
    }
}

/// las ventanas de apps no van siempre encima de todo
pub fn not_topmost(h: HWND) {
    unsafe { SetWindowPos(h, HWND_NOTOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) };
}

/// boton redondeado con texto; devuelve su rectangulo
pub fn button(pm: &mut tiny_skia::Pixmap, x: f32, y: f32, label: &str, d: f32, primary: bool, light: bool) -> R {
    let th = render::theme(light);
    let fs = 12.5 * d;
    let w = text::measure(Face::Regular, label, fs) + 24.0 * d;
    let r = (x, y, w, 28.0 * d);
    let bg = if primary { [10, 132, 255, 255] } else if light { [0, 0, 0, 16] } else { [255, 255, 255, 24] };
    render::fill_rounded(pm, r, 7.0 * d, bg);
    text::draw_mid(pm, Face::Regular, label, x + 12.0 * d, y, r.3, fs, if primary { [255, 255, 255, 255] } else { th.fg });
    r
}

/// ancho que ocupa un boton con ese texto
pub fn button_w(label: &str, d: f32) -> f32 {
    text::measure(Face::Regular, label, 12.5 * d) + 24.0 * d
}

/// boton pegado a la derecha (termina en `right`); asi el texto nunca se encima con lo de al lado
pub fn button_right(pm: &mut tiny_skia::Pixmap, right: f32, y: f32, label: &str, d: f32, primary: bool, light: bool) -> R {
    button(pm, right - button_w(label, d), y, label, d, primary, light)
}

/// interruptor de Mac (verde prendido)
pub fn switch(pm: &mut tiny_skia::Pixmap, x: f32, y: f32, on: bool, d: f32, light: bool) -> R {
    let r = (x, y, 38.0 * d, 22.0 * d);
    render::fill_rounded(pm, r, 11.0 * d, if on { [52, 199, 89, 255] } else if light { [0, 0, 0, 30] } else { [255, 255, 255, 40] });
    let kx = if on { x + r.2 - 11.0 * d } else { x + 11.0 * d };
    render::fill_circle(pm, kx, y + 11.0 * d, 9.0 * d, [255, 255, 255, 255]);
    r
}
