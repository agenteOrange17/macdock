// Doble clic en la barra de titulo para minimizar (opcional, apagado de entrada), como en Mac.
// Para saber donde das doble clic hay que escuchar el mouse de toda la compu, asi que solo se prende si lo
// activas, y corre en su propio hilo (nunca atora el mouse aunque MacDock este ocupado).

use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};

use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

static RUNNING: AtomicBool = AtomicBool::new(false);
static THREAD_ID: AtomicU32 = AtomicU32::new(0);
static LAST_TIME: AtomicU32 = AtomicU32::new(0);
static LAST_PT: AtomicIsize = AtomicIsize::new(0);

pub fn enabled() -> bool {
    crate::util::setting("doble_clic_minimizar", false)
}

/// prende o apaga segun el ajuste
pub fn sync() {
    if enabled() {
        start();
    } else {
        stop();
    }
}

fn pack(p: POINT) -> isize {
    ((p.x as i64) << 32 | (p.y as u32 as i64)) as isize
}
fn unpack(v: isize) -> (i32, i32) {
    (((v as i64) >> 32) as i32, v as i64 as u32 as i32)
}

unsafe extern "system" fn hook(code: i32, wp: usize, lp: isize) -> isize {
    if code == 0 && wp == WM_LBUTTONDOWN as usize {
        let m = &*(lp as *const MSLLHOOKSTRUCT);
        let last_t = LAST_TIME.load(Ordering::Relaxed);
        let (lx, ly) = unpack(LAST_PT.load(Ordering::Relaxed));
        let dbl_t = windows_sys::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime();
        let (cx, cy) = (GetSystemMetrics(SM_CXDOUBLECLK), GetSystemMetrics(SM_CYDOUBLECLK));
        let is_double = last_t != 0 && m.time.wrapping_sub(last_t) <= dbl_t && (m.pt.x - lx).abs() <= cx && (m.pt.y - ly).abs() <= cy;
        LAST_TIME.store(if is_double { 0 } else { m.time }, Ordering::Relaxed);
        LAST_PT.store(pack(m.pt), Ordering::Relaxed);
        if is_double {
            let w = WindowFromPoint(m.pt);
            let root: HWND = if w.is_null() { w } else { GetAncestor(w, GA_ROOT) };
            if !root.is_null() && crate::util::window_pid(root) != crate::util::my_pid() {
                let lpp = ((m.pt.y as u16 as u32) << 16 | (m.pt.x as u16 as u32)) as isize;
                let mut res: usize = 0;
                let ok = SendMessageTimeoutW(root, WM_NCHITTEST, 0, lpp, SMTO_ABORTIFHUNG, 60, &mut res) != 0;
                if ok && res == HTCAPTION as usize {
                    PostMessageW(root, WM_SYSCOMMAND, SC_MINIMIZE as usize, 0);
                    return 1; // ya no llega el doble clic (que la maximizaria)
                }
            }
        }
    }
    CallNextHookEx(std::ptr::null_mut(), code, wp, lp)
}

fn start() {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(|| unsafe {
        THREAD_ID.store(windows_sys::Win32::System::Threading::GetCurrentThreadId(), Ordering::SeqCst);
        let hinst = windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null());
        let h = SetWindowsHookExW(WH_MOUSE_LL, Some(hook), hinst, 0);
        if h.is_null() {
            RUNNING.store(false, Ordering::SeqCst);
            return;
        }
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {}
        UnhookWindowsHookEx(h);
        RUNNING.store(false, Ordering::SeqCst);
    });
}

fn stop() {
    let id = THREAD_ID.swap(0, Ordering::SeqCst);
    if id != 0 {
        unsafe { PostThreadMessageW(id, WM_QUIT, 0, 0) };
    }
}
