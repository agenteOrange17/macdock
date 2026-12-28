// Una cajita de texto de una linea, hecha a mano (las ventanas transparentes no pueden usar la de Windows).
// Tambien: copiar y pegar.

use windows_sys::Win32::Foundation::{GlobalFree, HANDLE, HWND};
use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData};
use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};

const CF_UNICODETEXT: u32 = 13;

#[derive(Default)]
pub struct LineInput {
    pub text: String,
    pending: Option<u16>, // primera mitad de un emoji
}

impl LineInput {
    pub fn clear(&mut self) {
        self.text.clear();
        self.pending = None;
    }

    /// una tecla de WM_CHAR; devuelve si cambio el texto
    pub fn on_char(&mut self, owner: HWND, c: u32) -> bool {
        match c {
            0x08 => self.text.pop().is_some(), // borrar
            0x7F => {
                // Ctrl + borrar: la palabra completa
                let had = !self.text.is_empty();
                let t = self.text.trim_end().to_string();
                let cut = t.rfind(' ').map(|i| i + 1).unwrap_or(0);
                self.text.truncate(cut);
                had
            }
            0x16 => {
                // Ctrl + V
                let p = clipboard_text(owner).unwrap_or_default();
                let p: String = p.chars().filter(|c| !c.is_control()).collect();
                if p.is_empty() {
                    return false;
                }
                self.text.push_str(&p);
                true
            }
            0x0D | 0x1B | 0x09 => false,
            c if c < 0x20 => false,
            c if (0xD800..0xDC00).contains(&c) => {
                self.pending = Some(c as u16);
                false
            }
            c if (0xDC00..0xE000).contains(&c) => {
                if let Some(hi) = self.pending.take() {
                    if let Some(Ok(ch)) = char::decode_utf16([hi, c as u16]).next() {
                        self.text.push(ch);
                        return true;
                    }
                }
                false
            }
            c => match char::from_u32(c) {
                Some(ch) if self.text.chars().count() < 200 => {
                    self.text.push(ch);
                    true
                }
                _ => false,
            },
        }
    }
}

pub fn clipboard_text(owner: HWND) -> Option<String> {
    unsafe {
        if OpenClipboard(owner) == 0 {
            return None;
        }
        let h = GetClipboardData(CF_UNICODETEXT);
        let mut out = None;
        if !h.is_null() {
            let p = GlobalLock(h) as *const u16;
            if !p.is_null() {
                let mut n = 0;
                while *p.add(n) != 0 && n < 100_000 {
                    n += 1;
                }
                out = Some(String::from_utf16_lossy(std::slice::from_raw_parts(p, n)));
                GlobalUnlock(h);
            }
        }
        CloseClipboard();
        out
    }
}

pub fn set_clipboard_text(owner: HWND, s: &str) {
    unsafe {
        if OpenClipboard(owner) == 0 {
            return;
        }
        EmptyClipboard();
        let w: Vec<u16> = s.encode_utf16().chain(std::iter::once(0)).collect();
        let mem = GlobalAlloc(GMEM_MOVEABLE, w.len() * 2);
        if !mem.is_null() {
            let p = GlobalLock(mem) as *mut u16;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(w.as_ptr(), p, w.len());
                GlobalUnlock(mem);
                if SetClipboardData(CF_UNICODETEXT, mem as HANDLE).is_null() {
                    GlobalFree(mem);
                }
            } else {
                GlobalFree(mem);
            }
        }
        CloseClipboard();
    }
}
