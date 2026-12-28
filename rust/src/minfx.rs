// Minimizar con animacion (opcional, apagado de entrada): una "foto" de la ventana se encoge y cae
// hacia el dock mientras la ventana de verdad ya se minimizo. Dura menos de medio segundo y no gasta
// nada cuando no se usa. Mientras dura, se apaga un momento la animacion de Windows para que no se encimen.

use std::cell::RefCell;
use std::time::Instant;

use windows_sys::Win32::Foundation::{HWND, POINT, RECT, SIZE};
use windows_sys::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::{ui, util};

const DURATION_MS: f64 = 300.0;
const TIMER_STEP: usize = 1;

struct Fx {
    hwnd: HWND,
    target: HWND,
    from: RECT,
    to: RECT,
    src_dc: HDC,
    src_bmp: HBITMAP,
    src_old: HGDIOBJ,
    dst_dc: HDC,
    dst_bmp: HBITMAP,
    dst_old: HGDIOBJ,
    start: Instant,
    restore_anim: bool,
}

thread_local! {
    static FX: RefCell<Option<Fx>> = const { RefCell::new(None) };
    static WINDOW: RefCell<HWND> = const { RefCell::new(std::ptr::null_mut()) };
}

pub fn enabled() -> bool {
    util::setting("animacion_minimizar", false)
}

fn frame(h: HWND) -> RECT {
    unsafe {
        let mut r: RECT = std::mem::zeroed();
        if DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS as u32, &mut r as *mut _ as *mut _, std::mem::size_of::<RECT>() as u32) != 0 {
            GetWindowRect(h, &mut r);
        }
        r
    }
}

fn plain_minimize(h: HWND) {
    unsafe { PostMessageW(h, WM_SYSCOMMAND, SC_MINIMIZE as usize, 0) };
}

/// minimiza la ventana; con la opcion prendida, con la animacion hacia el dock
pub fn minimize(h: HWND) {
    unsafe {
        if !enabled() || IsIconic(h) != 0 || FX.with(|f| f.borrow().is_some()) {
            return plain_minimize(h);
        }
    }
    let from = frame(h);
    let (w, hgt) = (from.right - from.left, from.bottom - from.top);
    if w < 50 || hgt < 50 {
        return plain_minimize(h);
    }
    let win = WINDOW.with(|w| {
        let mut w = w.borrow_mut();
        if w.is_null() {
            *w = ui::layered_window("MacDockRustMinFx", proc_, false);
            unsafe {
                let ex = GetWindowLongW(*w, GWL_EXSTYLE);
                SetWindowLongW(*w, GWL_EXSTYLE, ex | WS_EX_TRANSPARENT as i32); // el mouse pasa a traves
            }
        }
        *w
    });
    if win.is_null() {
        return plain_minimize(h);
    }
    let scr = ui::monitor_of(h).rcMonitor;
    let (tw, th) = ((w / 12).max(40), (hgt / 12).max(30));
    let cx = scr.left + (scr.right - scr.left) / 2;
    let to = RECT { left: cx - tw / 2, top: scr.bottom - th - 10, right: cx + tw / 2, bottom: scr.bottom - 10 };
    unsafe {
        // foto de la ventana a tamaño real (un solo copiado de pantalla)
        let screen = GetDC(std::ptr::null_mut());
        let src_dc = CreateCompatibleDC(screen);
        let src_bmp = CreateCompatibleBitmap(screen, w, hgt);
        let src_old = SelectObject(src_dc, src_bmp);
        BitBlt(src_dc, 0, 0, w, hgt, screen, from.left, from.top, SRCCOPY);
        let dst_dc = CreateCompatibleDC(screen);
        let dst_bmp = CreateCompatibleBitmap(screen, w, hgt);
        let dst_old = SelectObject(dst_dc, dst_bmp);
        SetStretchBltMode(dst_dc, HALFTONE);
        ReleaseDC(std::ptr::null_mut(), screen);
        let restore_anim = windows_anim(false);
        FX.with(|f| {
            *f.borrow_mut() = Some(Fx {
                hwnd: win, target: h, from, to, src_dc, src_bmp, src_old, dst_dc, dst_bmp, dst_old, start: Instant::now(), restore_anim,
            })
        });
        render(0.0); // la foto queda puesta antes de mostrarse...
        ShowWindow(win, SW_SHOWNOACTIVATE); // ...y aparece encima de la ventana, identica
        if ShowWindowAsync(h, SW_MINIMIZE) == 0 {
            plain_minimize(h);
        }
        SetTimer(win, TIMER_STEP, 10, None);
    }
}

#[repr(C)]
struct AnimInfo {
    cb: u32,
    min_animate: i32,
}

/// apaga (o regresa) un momento la animacion de minimizar de Windows; devuelve si estaba prendida
fn windows_anim(on: bool) -> bool {
    unsafe {
        let mut ai = AnimInfo { cb: 8, min_animate: 0 };
        if on {
            ai.min_animate = 1;
            SystemParametersInfoW(SPI_SETANIMATION, 8, &mut ai as *mut _ as *mut _, 0);
            true
        } else {
            SystemParametersInfoW(SPI_GETANIMATION, 8, &mut ai as *mut _ as *mut _, 0);
            let was = ai.min_animate != 0;
            if was {
                ai.min_animate = 0;
                SystemParametersInfoW(SPI_SETANIMATION, 8, &mut ai as *mut _ as *mut _, 0); // solo por este momento, no se guarda
            }
            was
        }
    }
}

fn render(t: f64) {
    FX.with(|f| {
        let f = f.borrow();
        let Some(fx) = f.as_ref() else { return };
        let (fw, fh) = ((fx.from.right - fx.from.left) as f64, (fx.from.bottom - fx.from.top) as f64);
        let (tw, th) = ((fx.to.right - fx.to.left) as f64, (fx.to.bottom - fx.to.top) as f64);
        let e = t * t; // empieza lento y acelera (cae)
        let (ew, eh) = (t.powf(0.75), t.powf(1.35)); // se angosta antes de achatarse
        let cxf = fx.from.left as f64 + fw / 2.0;
        let cxt = fx.to.left as f64 + tw / 2.0;
        let w = fw + (tw - fw) * ew;
        let h = fh + (th - fh) * eh;
        let cx = cxf + (cxt - cxf) * e;
        let bottom = fx.from.bottom as f64 + (fx.to.bottom - fx.from.bottom) as f64 * e;
        let (rw, rh) = (w.max(2.0) as i32, h.max(2.0) as i32);
        let (rl, rt) = ((cx - w / 2.0) as i32, (bottom - h) as i32);
        unsafe {
            if t <= 0.0 {
                BitBlt(fx.dst_dc, 0, 0, fw as i32, fh as i32, fx.src_dc, 0, 0, SRCCOPY);
            } else {
                StretchBlt(fx.dst_dc, 0, 0, rw, rh, fx.src_dc, 0, 0, fw as i32, fh as i32, SRCCOPY);
            }
            let alpha = (255.0 * if t < 0.65 { 1.0 } else { (1.0 - (t - 0.65) / 0.35).max(0.0) }) as u8;
            let screen = GetDC(std::ptr::null_mut());
            let size = SIZE { cx: rw, cy: rh };
            let src = POINT { x: 0, y: 0 };
            let dst = POINT { x: rl, y: rt };
            let bl = BLENDFUNCTION { BlendOp: 0, BlendFlags: 0, SourceConstantAlpha: alpha, AlphaFormat: 0 };
            UpdateLayeredWindow(fx.hwnd, screen, &dst, &size, fx.dst_dc, &src, 0, &bl, ULW_ALPHA);
            ReleaseDC(std::ptr::null_mut(), screen);
        }
    });
}

fn finish() {
    let Some(fx) = FX.with(|f| f.borrow_mut().take()) else { return };
    unsafe {
        KillTimer(fx.hwnd, TIMER_STEP);
        ShowWindow(fx.hwnd, SW_HIDE);
        SelectObject(fx.src_dc, fx.src_old);
        DeleteObject(fx.src_bmp);
        DeleteDC(fx.src_dc);
        SelectObject(fx.dst_dc, fx.dst_old);
        DeleteObject(fx.dst_bmp);
        DeleteDC(fx.dst_dc);
        if IsIconic(fx.target) == 0 {
            ShowWindowAsync(fx.target, SW_MINIMIZE); // por si la app no hizo caso
        }
    }
    if fx.restore_anim {
        // un momento despues, para que no la alcance a hacer Windows tambien
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(150));
            windows_anim(true);
        });
    }
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    match msg {
        WM_TIMER if wp == TIMER_STEP => {
            let t = FX.with(|f| f.borrow().as_ref().map(|fx| (fx.start.elapsed().as_secs_f64() * 1000.0 / DURATION_MS).min(1.0))).unwrap_or(1.0);
            render(t);
            if t >= 1.0 {
                finish();
            }
            0
        }
        WM_MOUSEACTIVATE => MA_NOACTIVATE as isize,
        WM_DPICHANGED => 0,
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
