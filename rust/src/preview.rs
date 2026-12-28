// Vistas previas de ventanas (opcional, apagado de entrada): al dejar el mouse un momento sobre una app
// abierta del dock, salen miniaturas en vivo de sus ventanas (las dibuja Windows, no MacDock). Clic en una
// la trae al frente; la X la cierra. Mientras no se ven, no existen las miniaturas: no gastan nada.

use std::cell::RefCell;

use tiny_skia::Pixmap;
use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Dwm::*;
use windows_sys::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::render::{self, Surface};
use crate::text::{self, Face};
use crate::{ui, util, winlist};

pub fn enabled() -> bool {
    util::setting("vistas_previas", false)
}

/// lo que el dock pide mostrar
#[derive(Clone)]
pub struct Req {
    pub key: String,
    pub windows: Vec<HWND>,
    pub name: String,
    pub icon: Option<Pixmap>,
    pub anchor: (i32, i32), // centro de abajo, en pantalla (arriba del icono)
}

struct Card {
    hwnd: HWND,
    thumb: isize,
    title: String,
    rect: (f32, f32, f32, f32),
    close: (f32, f32, f32, f32),
}

struct Pv {
    hwnd: HWND,
    pending: Option<Req>,
    shown: Option<Req>,
    cards: Vec<Card>,
    hover: Option<usize>,
    hover_close: bool,
    surface: Option<Surface>,
    pos: (i32, i32),
    size: (i32, i32),
    d: f32,
}

thread_local! {
    static PV: RefCell<Option<Pv>> = const { RefCell::new(None) };
}

const T_SHOW: usize = 1;
const T_CHECK: usize = 2;

fn with<T>(f: impl FnOnce(&mut Pv) -> T) -> Option<T> {
    PV.with(|b| b.try_borrow_mut().ok().and_then(|mut b| b.as_mut().map(f)))
}

fn window() -> HWND {
    if let Some(h) = with(|p| p.hwnd) {
        return h;
    }
    unsafe {
        let hinst = windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null());
        let cls = util::wide("MacDockRustPreview");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(proc_),
            hInstance: hinst,
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            lpszClassName: cls.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassExW(&wc);
        // ventana normal (no transparente): asi Windows puede poner las miniaturas encima
        let h = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            cls.as_ptr(),
            util::wide("MacDock").as_ptr(),
            WS_POPUP,
            0, 0, 1, 1,
            std::ptr::null_mut(), std::ptr::null_mut(), hinst, std::ptr::null(),
        );
        let round: u32 = 2; // esquinas redondeadas (Windows 11)
        DwmSetWindowAttribute(h, 33, &round as *const _ as *const _, 4);
        PV.with(|b| {
            *b.borrow_mut() = Some(Pv {
                hwnd: h, pending: None, shown: None, cards: Vec::new(), hover: None, hover_close: false, surface: None, pos: (0, 0), size: (0, 0), d: 1.0,
            })
        });
        h
    }
}

/// el mouse esta sobre una app abierta del dock (Some) o ya no (None)
pub fn target(req: Option<Req>) {
    if !enabled() {
        return;
    }
    let h = window();
    match req {
        Some(r) => {
            let same = with(|p| p.shown.as_ref().map(|s| s.key == r.key).unwrap_or(false)).unwrap_or(false);
            if same {
                return;
            }
            with(|p| p.pending = Some(r));
            // se muestra si el mouse se queda un momento (no al pasar de largo)
            unsafe { SetTimer(h, T_SHOW, if with(|p| p.shown.is_some()).unwrap_or(false) { 60 } else { 360 }, None) };
        }
        None => {
            with(|p| p.pending = None);
            unsafe { KillTimer(h, T_SHOW) };
        }
    }
}

pub fn hide() {
    let Some(h) = with(|p| p.hwnd) else { return };
    let cards: Vec<isize> = with(|p| {
        p.shown = None;
        p.pending = None;
        p.hover = None;
        p.surface = None;
        p.cards.drain(..).map(|c| c.thumb).collect()
    })
    .unwrap_or_default();
    unsafe {
        for t in cards {
            DwmUnregisterThumbnail(t);
        }
        KillTimer(h, T_SHOW);
        KillTimer(h, T_CHECK);
        ShowWindow(h, SW_HIDE);
    }
}

fn show(req: Req) {
    hide();
    let h = window();
    let wins: Vec<HWND> = {
        let vis: Vec<HWND> = req.windows.iter().copied().filter(|w| unsafe { IsWindowVisible(*w) } != 0).take(4).collect();
        if vis.is_empty() { req.windows.iter().copied().take(4).collect() } else { vis }
    };
    if wins.is_empty() {
        return;
    }
    let mon = ui::monitor_at(req.anchor.0, req.anchor.1 - 4);
    let d = ui::dpi_of_monitor(&mon.rcMonitor);
    let (cw, chh, pad, gap) = (200.0 * d, 150.0 * d, 10.0 * d, 8.0 * d);
    let n = wins.len() as f32;
    let w = (pad * 2.0 + n * cw + (n - 1.0) * gap) as i32;
    let hgt = (pad * 2.0 + chh) as i32;
    let mut x = req.anchor.0 - w / 2;
    x = x.clamp(mon.rcMonitor.left + 6, mon.rcMonitor.right - w - 6);
    let y = req.anchor.1 - hgt;
    let mut cards = Vec::new();
    for (i, wh) in wins.iter().enumerate() {
        let cx = pad + i as f32 * (cw + gap);
        let mut title = winlist::title_of(*wh);
        if title.is_empty() {
            title = req.name.clone();
        }
        let mut thumb: isize = 0;
        unsafe {
            if DwmRegisterThumbnail(h, *wh, &mut thumb) != 0 {
                thumb = 0;
            }
        }
        cards.push(Card { hwnd: *wh, thumb, title, rect: (cx, pad, cw, chh), close: (cx + cw - 24.0 * d, pad + 4.0 * d, 20.0 * d, 20.0 * d) });
    }
    with(|p| {
        p.cards = cards;
        p.shown = Some(req);
        p.pos = (x, y);
        p.size = (w, hgt);
        p.d = d;
        p.hover = None;
    });
    unsafe {
        SetWindowPos(h, HWND_TOPMOST, x, y, w, hgt, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        InvalidateRect(h, std::ptr::null(), 0);
        SetTimer(h, T_CHECK, 200, None);
    }
    place_thumbs();
}

/// acomoda cada miniatura dentro de su tarjeta, sin deformarla
fn place_thumbs() {
    with(|p| {
        let d = p.d;
        for c in &p.cards {
            if c.thumb == 0 {
                continue;
            }
            unsafe {
                let mut sz: windows_sys::Win32::Foundation::SIZE = std::mem::zeroed();
                DwmQueryThumbnailSourceSize(c.thumb, &mut sz);
                let area = (c.rect.0 + 8.0 * d, c.rect.1 + 30.0 * d, c.rect.2 - 16.0 * d, c.rect.3 - 38.0 * d);
                let (sw, sh) = (sz.cx.max(1) as f32, sz.cy.max(1) as f32);
                let k = (area.2 / sw).min(area.3 / sh);
                let (tw, th) = (sw * k, sh * k);
                let (tx, ty) = (area.0 + (area.2 - tw) / 2.0, area.1 + (area.3 - th) / 2.0);
                let props = DWM_THUMBNAIL_PROPERTIES {
                    dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY | DWM_TNP_SOURCECLIENTAREAONLY,
                    rcDestination: RECT { left: tx as i32, top: ty as i32, right: (tx + tw) as i32, bottom: (ty + th) as i32 },
                    rcSource: std::mem::zeroed(),
                    opacity: 255,
                    fVisible: 1,
                    fSourceClientAreaOnly: 0,
                };
                DwmUpdateThumbnailProperties(c.thumb, &props);
            }
        }
    });
}

fn paint(hdc: windows_sys::Win32::Graphics::Gdi::HDC) {
    with(|p| {
        let (w, h) = (p.size.0.max(1) as u32, p.size.1.max(1) as u32);
        let surf = p.surface.get_or_insert_with(|| Surface::new(w, h));
        if surf.width() != w || surf.height() != h {
            *surf = Surface::new(w, h);
        }
        let d = p.d;
        let light = util::light_theme();
        let th = render::theme(light);
        let pm = surf.canvas();
        pm.fill(if light { tiny_skia::Color::from_rgba8(244, 244, 248, 255) } else { tiny_skia::Color::from_rgba8(34, 34, 40, 255) });
        let icon = p.shown.as_ref().and_then(|s| s.icon.clone());
        for (i, c) in p.cards.iter().enumerate() {
            let hot = p.hover == Some(i);
            if hot {
                render::fill_rounded(pm, c.rect, 10.0 * d, if light { [0, 0, 0, 18] } else { [255, 255, 255, 22] });
            }
            let tw = c.rect.2 - 40.0 * d;
            let t = text::ellipsize(Face::Regular, &c.title, 12.0 * d, tw);
            text::draw_mid(pm, Face::Regular, &t, c.rect.0 + 10.0 * d, c.rect.1, 30.0 * d, 12.0 * d, th.fg);
            if hot {
                let x = c.close;
                let col = if p.hover_close { [255, 69, 58, 255] } else if light { [0, 0, 0, 40] } else { [255, 255, 255, 50] };
                render::fill_circle(pm, x.0 + x.2 / 2.0, x.1 + x.3 / 2.0, x.2 / 2.0, col);
                let xt = "×";
                let xw = text::measure(Face::Semibold, xt, 13.0 * d);
                text::draw_mid(pm, Face::Semibold, xt, x.0 + (x.2 - xw) / 2.0, x.1, x.3, 13.0 * d, [255, 255, 255, 255]);
            }
            // minimizada o sin miniatura: el icono de la app en medio
            if c.thumb == 0 || unsafe { IsIconic(c.hwnd) } != 0 {
                if let Some(px) = &icon {
                    let s = 56.0 * d;
                    render::draw_icon(pm, px, (c.rect.0 + (c.rect.2 - s) / 2.0, c.rect.1 + 30.0 * d + (c.rect.3 - 38.0 * d - s) / 2.0, s, s), 1.0);
                }
            }
        }
        surf.blit(hdc);
    });
}

fn card_at(x: f32, y: f32) -> Option<(usize, bool)> {
    with(|p| {
        p.cards.iter().enumerate().find(|(_, c)| x >= c.rect.0 && x <= c.rect.0 + c.rect.2 && y >= c.rect.1 && y <= c.rect.1 + c.rect.3).map(|(i, c)| {
            let k = c.close;
            (i, x >= k.0 && x <= k.0 + k.2 && y >= k.1 && y <= k.1 + k.3)
        })
    })
    .flatten()
}

/// ¿el mouse sigue sobre la vista previa, o en el camino entre el icono y ella?
fn mouse_near() -> bool {
    let mut pt = POINT { x: 0, y: 0 };
    unsafe { GetCursorPos(&mut pt) };
    with(|p| {
        let (x, y, w, h) = (p.pos.0, p.pos.1, p.size.0, p.size.1);
        let inside = pt.x >= x && pt.x <= x + w && pt.y >= y && pt.y <= y + h;
        // puente: debajo de la vista previa hasta el dock
        let bridge = p.shown.as_ref().map(|s| (pt.x - s.anchor.0).abs() < (60.0 * p.d) as i32 && pt.y >= y + h && pt.y <= s.anchor.1 + (90.0 * p.d) as i32).unwrap_or(false);
        inside || bridge || p.pending.is_some()
    })
    .unwrap_or(false)
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    match msg {
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            paint(hdc);
            EndPaint(hwnd, &ps);
            0
        }
        WM_ERASEBKGND => 1,
        WM_TIMER => {
            match wp {
                T_SHOW => {
                    KillTimer(hwnd, T_SHOW);
                    if let Some(r) = with(|p| p.pending.take()).flatten() {
                        show(r);
                    }
                }
                T_CHECK => {
                    let still = with(|p| p.shown.as_ref().map(|s| s.windows.iter().any(|w| IsWindow(*w) != 0))).flatten().unwrap_or(false);
                    if !still || !mouse_near() {
                        hide();
                    }
                }
                _ => {}
            }
            0
        }
        WM_MOUSEMOVE => {
            let (x, y) = ui::lparam_xy(lp);
            let hit = card_at(x, y);
            let changed = with(|p| {
                let (hv, hc) = (hit.map(|h| h.0), hit.map(|h| h.1).unwrap_or(false));
                let c = p.hover != hv || p.hover_close != hc;
                p.hover = hv;
                p.hover_close = hc;
                c
            })
            .unwrap_or(false);
            if changed {
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            0
        }
        WM_LBUTTONUP => {
            let (x, y) = ui::lparam_xy(lp);
            if let Some((i, close)) = card_at(x, y) {
                let Some(target) = with(|p| p.cards.get(i).map(|c| c.hwnd)).flatten() else { return 0 };
                if close {
                    PostMessageW(target, WM_CLOSE, 0, 0);
                    hide();
                } else {
                    hide();
                    ui::bring_front(target);
                }
            }
            0
        }
        WM_MOUSEACTIVATE => MA_NOACTIVATE as isize,
        WM_DPICHANGED => 0,
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
