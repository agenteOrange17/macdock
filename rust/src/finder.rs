// Finder, como en Mac: explorador de archivos con barra lateral (Favoritos y Ubicaciones), vista de
// iconos (con miniaturas de fotos y videos) o de lista, buscador, y Vista rapida con la barra espaciadora.
// Teclas: Enter abre, Retroceso sube de carpeta, flechas para moverte, Espacio = vista rapida,
// Supr = a la papelera (pregunta antes), F2 = cambiar nombre, escribir = buscar en la carpeta.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};

use tiny_skia::Pixmap;
use windows_sys::Win32::Foundation::{FILETIME, HWND, SYSTEMTIME};
use windows_sys::Win32::Storage::FileSystem::{FileTimeToLocalFileTime, GetLogicalDrives, GetVolumeInformationW};
use windows_sys::Win32::System::Time::FileTimeToSystemTime;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetDoubleClickTime, GetKeyState, ReleaseCapture, SetCapture, SetFocus};
use windows_sys::Win32::UI::Shell::{SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_SILENT, FO_DELETE, SHFILEOPSTRUCTW};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::input::{self, LineInput};
use crate::macwin::{self, R};
use crate::render::{self, Surface};
use crate::text::{self, Face};
use crate::{shell, ui, util};

const TIMER_ICONS: usize = 1;
const TIMER_WATCH: usize = 2; // mira si la carpeta cambio (solo con Finder abierto)
const SIDEBAR_W: f32 = 190.0;
const FOOT_H: f32 = 30.0;

#[derive(Clone, Copy, PartialEq)]
enum View {
    Icons,
    List,
}

#[derive(Clone)]
struct Entry {
    name: String,
    path: PathBuf,
    is_dir: bool,
    size: u64,
    modified: Option<SystemTime>,
}

#[derive(Clone, Copy, PartialEq)]
enum Hit {
    Close,
    Back,
    Fwd,
    ViewIcons,
    ViewList,
    Search,
    Side(usize),
    Item(usize),
    Resize,
}

struct Fd {
    hwnd: HWND,
    open: bool,
    pos: (i32, i32),
    size: (f32, f32), // en pixeles "normales" (se multiplica por la escala)
    d: f32,
    path: PathBuf,
    back: Vec<PathBuf>,
    fwd: Vec<PathBuf>,
    entries: Vec<Entry>,
    shown: Vec<usize>,
    view: View,
    sel: Option<usize>, // indice en shown
    scroll: f32,
    icons: HashMap<String, Option<Pixmap>>,
    search: LineInput,
    searching: bool,
    rename: Option<LineInput>,
    quicklook: Option<(usize, Option<Pixmap>)>,
    hits: Vec<(R, Hit)>,
    side: Vec<(String, PathBuf, char)>,
    hover_close: bool,
    last_click: Option<(usize, Instant)>,
    resizing: Option<((i32, i32), (f32, f32))>,
    surface: Option<Surface>,
    error: Option<String>,
    dir_stamp: Option<SystemTime>,       // ultima vez que cambio la carpeta (para actualizar sola)
    press: Option<(usize, f32, f32)>,    // para arrastrar archivos hacia afuera
}

thread_local! {
    static FD: RefCell<Option<Fd>> = const { RefCell::new(None) };
}

fn with<R2>(f: impl FnOnce(&mut Fd) -> R2) -> Option<R2> {
    FD.with(|b| b.try_borrow_mut().ok().and_then(|mut b| b.as_mut().map(f)))
}

fn shell_folder(name: &str) -> Option<PathBuf> {
    util::reg_get_string(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Shell Folders", name).map(PathBuf::from).filter(|p| p.exists())
}

fn sidebar() -> Vec<(String, PathBuf, char)> {
    let mut v = Vec::new();
    let home = std::env::var("USERPROFILE").map(PathBuf::from).unwrap_or_default();
    let favs: [(&str, &str, char); 6] = [
        ("Escritorio", "Desktop", '\u{E8FC}'),
        ("Descargas", "{374DE290-123F-4565-9164-39C4925E467B}", '\u{E896}'),
        ("Documentos", "Personal", '\u{E8A5}'),
        ("Imágenes", "My Pictures", '\u{EB9F}'),
        ("Música", "My Music", '\u{EC4F}'),
        ("Videos", "My Video", '\u{E714}'),
    ];
    for (n, key, g) in favs {
        if let Some(p) = shell_folder(key) {
            v.push((n.to_string(), p, g));
        }
    }
    let user = home.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or("Inicio".into());
    v.push((user, home, '\u{E80F}'));
    // discos
    unsafe {
        let mask = GetLogicalDrives();
        for i in 0..26u32 {
            if mask & (1 << i) == 0 {
                continue;
            }
            let letter = (b'A' + i as u8) as char;
            let root = format!("{}:\\", letter);
            let mut label = vec![0u16; 64];
            let label = if GetVolumeInformationW(util::wide(&root).as_ptr(), label.as_mut_ptr(), label.len() as u32, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), 0) != 0 {
                util::from_wide(&label)
            } else {
                String::new()
            };
            if !Path::new(&root).exists() {
                continue;
            }
            let name = if label.is_empty() { format!("Disco ({}:)", letter) } else { format!("{} ({}:)", label, letter) };
            v.push((name, PathBuf::from(root), '\u{EDA2}'));
        }
    }
    v
}

fn is_hidden(md: &std::fs::Metadata, name: &str) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if md.file_attributes() & 0x6 != 0 {
            return true; // oculto o del sistema
        }
    }
    let _ = md;
    name.eq_ignore_ascii_case("desktop.ini") || name.eq_ignore_ascii_case("thumbs.db")
}

fn list(dir: &Path) -> Result<Vec<Entry>, String> {
    let rd = std::fs::read_dir(dir).map_err(|_| "No se pudo abrir esta carpeta (puede pedir permisos de administrador).".to_string())?;
    let mut v = Vec::new();
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Ok(md) = e.metadata() else { continue };
        if is_hidden(&md, &name) {
            continue;
        }
        v.push(Entry { name, path: e.path(), is_dir: md.is_dir(), size: md.len(), modified: md.modified().ok() });
        if v.len() >= 5000 {
            break;
        }
    }
    sort_entries(&mut v);
    Ok(v)
}

/// carpetas primero; luego por nombre, fecha (lo mas nuevo arriba), tipo o tamaño (lo mas grande arriba)
fn sort_entries(v: &mut [Entry]) {
    let mode = util::setting_num("finder_orden", 0);
    let ext = |e: &Entry| std::path::Path::new(&e.name).extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default();
    v.sort_by(|a, b| {
        b.is_dir.cmp(&a.is_dir).then_with(|| match mode {
            1 => b.modified.cmp(&a.modified),
            2 => ext(a).cmp(&ext(b)).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())),
            3 => b.size.cmp(&a.size),
            _ => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
        })
    });
}

fn dir_stamp(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

/// la carpeta cambio (algo se agrego, borro o renombro): se vuelve a leer sin perder lo que estabas viendo
fn refresh_if_changed() {
    let Some((path, old)) = with(|f| (f.path.clone(), f.dir_stamp)) else { return };
    let now = dir_stamp(&path);
    if now == old {
        return;
    }
    if let Ok(v) = list(&path) {
        with(|f| {
            let sel_name = f.sel.and_then(|k| f.shown.get(k).and_then(|&i| f.entries.get(i))).map(|e| e.name.clone());
            f.entries = v;
            f.dir_stamp = now;
            refilter_in(f);
            f.sel = sel_name.and_then(|n| f.shown.iter().position(|&i| f.entries[i].name == n));
        });
        draw();
    }
}

/// archivos soltados en el Finder: van a la carpeta de abajo del mouse o a la que estas viendo.
/// En el mismo disco se mueven, en otro se copian (como el Explorador)
unsafe fn dropped(_hwnd: HWND, hdrop: windows_sys::Win32::UI::Shell::HDROP) {
    use windows_sys::Win32::UI::Shell::{DragFinish, DragQueryFileW, DragQueryPoint, FO_COPY, FO_MOVE};
    let n = DragQueryFileW(hdrop, 0xFFFF_FFFF, std::ptr::null_mut(), 0);
    let mut files: Vec<PathBuf> = Vec::new();
    for i in 0..n {
        let len = DragQueryFileW(hdrop, i, std::ptr::null_mut(), 0) as usize;
        let mut buf = vec![0u16; len + 1];
        DragQueryFileW(hdrop, i, buf.as_mut_ptr(), buf.len() as u32);
        files.push(PathBuf::from(String::from_utf16_lossy(&buf[..len])));
    }
    let mut pt: windows_sys::Win32::Foundation::POINT = std::mem::zeroed();
    DragQueryPoint(hdrop, &mut pt);
    DragFinish(hdrop);
    let (x, y) = (pt.x as f32, pt.y as f32);
    let target = with(|f| {
        let over = f.hits.iter().rev().find(|(r, _)| macwin::inside(*r, x, y)).map(|h| h.1);
        match over {
            Some(Hit::Item(k)) => f.shown.get(k).and_then(|&i| f.entries.get(i)).filter(|e| e.is_dir).map(|e| e.path.clone()),
            _ => None,
        }
        .unwrap_or_else(|| f.path.clone())
    });
    let Some(target) = target else { return };
    let files: Vec<PathBuf> = files.into_iter().filter(|p| p.parent() != Some(target.as_path()) && *p != target).collect();
    if files.is_empty() {
        return;
    }
    let drive = |p: &Path| p.components().next().map(|c| c.as_os_str().to_string_lossy().to_lowercase());
    let same = files.iter().all(|p| drive(p) == drive(&target));
    file_op(if same { FO_MOVE } else { FO_COPY }, &files, &target, false);
    refresh_if_changed();
}

fn open_terminal(dir: &Path) {
    let d = dir.to_string_lossy();
    // Terminal de Windows si esta; si no, PowerShell
    let wt = std::env::var("LOCALAPPDATA").map(|l| std::path::Path::new(&l).join(r"Microsoft\WindowsApps\wt.exe")).ok();
    if wt.map(|p| p.exists()).unwrap_or(false) {
        ui::run("wt.exe", &format!("-d \"{}\"", d));
    } else {
        ui::run("powershell.exe", &format!("-NoExit -Command \"Set-Location -LiteralPath '{}'\"", d.replace('\'', "''")));
    }
}

fn fmt_date(t: Option<SystemTime>) -> String {
    let Some(t) = t else { return String::new() };
    let Ok(dur) = t.duration_since(SystemTime::UNIX_EPOCH) else { return String::new() };
    let ft = (dur.as_secs() + 11_644_473_600) * 10_000_000 + dur.subsec_nanos() as u64 / 100;
    unsafe {
        let f = FILETIME { dwLowDateTime: ft as u32, dwHighDateTime: (ft >> 32) as u32 };
        let mut lf: FILETIME = std::mem::zeroed();
        let mut st: SYSTEMTIME = std::mem::zeroed();
        if FileTimeToLocalFileTime(&f, &mut lf) == 0 || FileTimeToSystemTime(&lf, &mut st) == 0 {
            return String::new();
        }
        let m = ["ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sept", "oct", "nov", "dic"];
        format!("{} {} {}, {:02}:{:02}", st.wDay, m[((st.wMonth as usize).max(1) - 1) % 12], st.wYear, st.wHour, st.wMinute)
    }
}

fn kind_of(e: &Entry) -> String {
    if e.is_dir {
        return "Carpeta".into();
    }
    match e.path.extension().map(|x| x.to_string_lossy().to_lowercase()).as_deref() {
        Some("jpg" | "jpeg" | "png" | "gif" | "bmp" | "webp" | "heic") => "Imagen".into(),
        Some("mp4" | "mkv" | "avi" | "mov" | "webm") => "Video".into(),
        Some("mp3" | "wav" | "flac" | "m4a" | "ogg") => "Audio".into(),
        Some("pdf") => "PDF".into(),
        Some("doc" | "docx") => "Word".into(),
        Some("xls" | "xlsx" | "csv") => "Hoja de cálculo".into(),
        Some("ppt" | "pptx") => "Presentación".into(),
        Some("zip" | "rar" | "7z") => "Comprimido".into(),
        Some("exe" | "msi") => "Programa".into(),
        Some("lnk") => "Acceso directo".into(),
        Some(x) => x.to_uppercase(),
        None => "Archivo".into(),
    }
}

fn fmt_size(e: &Entry) -> String {
    if e.is_dir {
        return "—".into();
    }
    let b = e.size as f64;
    if b < 1024.0 { format!("{} B", e.size) } else if b < 1024.0 * 1024.0 { format!("{:.0} KB", b / 1024.0) } else if b < 1024.0 * 1024.0 * 1024.0 { format!("{:.1} MB", b / 1048576.0) } else { format!("{:.1} GB", b / 1073741824.0) }
}

// ---------- abrir, navegar ----------

/// abre Finder (en esa carpeta, o en Descargas si no se dice)
pub fn open(at: Option<PathBuf>) {
    let hwnd = match with(|f| f.hwnd) {
        Some(h) => h,
        None => {
            let h = ui::layered_window("MacDockRustFinder", proc_, true);
            macwin::not_topmost(h);
            FD.with(|b| {
                *b.borrow_mut() = Some(Fd {
                    hwnd: h, open: false, pos: (0, 0), size: (980.0, 620.0), d: 1.0, path: PathBuf::new(), back: Vec::new(), fwd: Vec::new(),
                    entries: Vec::new(), shown: Vec::new(), view: View::Icons, sel: None, scroll: 0.0, icons: HashMap::new(), search: LineInput::default(),
                    searching: false, rename: None, quicklook: None, hits: Vec::new(), side: sidebar(), hover_close: false, last_click: None,
                    resizing: None, surface: None, error: None, dir_stamp: None, press: None,
                })
            });
            h
        }
    };
    if !with(|f| f.open).unwrap_or(false) {
        let mon = ui::cursor_monitor().rcWork;
        let d = ui::dpi_of_monitor(&mon);
        let view = if util::setting("finder_lista", false) { View::List } else { View::Icons };
        with(|f| {
            f.open = true;
            f.d = d;
            f.view = view;
            f.side = sidebar();
            let (w, h) = (f.size.0 * d, f.size.1 * d);
            f.pos = (mon.left + ((mon.right - mon.left) as f32 - w) as i32 / 2, mon.top + ((mon.bottom - mon.top) as f32 - h) as i32 / 2);
        });
    }
    let target = at.unwrap_or_else(|| PathBuf::from(util::downloads_dir()));
    go(target, true);
    unsafe {
        windows_sys::Win32::UI::Shell::DragAcceptFiles(hwnd, 1); // soltar archivos en el Finder
        SetTimer(hwnd, TIMER_WATCH, 1500, None);
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        SetFocus(hwnd);
    }
}

fn close() {
    if let Some(h) = with(|f| {
        f.open = false;
        f.surface = None;
        f.icons.clear();
        f.quicklook = None;
        f.rename = None;
        f.hwnd
    }) {
        unsafe {
            KillTimer(h, TIMER_WATCH);
            ShowWindow(h, SW_HIDE);
        }
    }
}

fn go(dir: PathBuf, remember: bool) {
    let res = list(&dir);
    with(|f| {
        match res {
            Ok(v) => {
                if remember && !f.path.as_os_str().is_empty() && f.path != dir {
                    f.back.push(f.path.clone());
                    f.fwd.clear();
                }
                f.dir_stamp = dir_stamp(&dir);
                f.path = dir;
                f.entries = v;
                f.error = None;
            }
            Err(e) => f.error = Some(e),
        }
        f.search.clear();
        f.searching = false;
        f.rename = None;
        f.quicklook = None;
        f.sel = None;
        f.scroll = 0.0;
        if f.icons.len() > 600 {
            f.icons.clear();
        }
    });
    refilter();
    draw();
}

fn refilter() {
    with(refilter_in);
}

fn refilter_in(f: &mut Fd) {
    let q = crate::applist::search_key(f.search.text.trim());
    f.shown = f.entries.iter().enumerate().filter(|(_, e)| q.is_empty() || crate::applist::search_key(&e.name).contains(&q)).map(|(i, _)| i).collect();
    if f.sel.map(|s| s >= f.shown.len()).unwrap_or(false) {
        f.sel = None;
    }
}

fn selected() -> Option<Entry> {
    with(|f| f.sel.and_then(|s| f.shown.get(s)).and_then(|i| f.entries.get(*i)).cloned()).flatten()
}

fn open_entry(e: &Entry) {
    if e.is_dir {
        go(e.path.clone(), true);
    } else {
        ui::open(&e.path.to_string_lossy());
    }
}

fn up() {
    if let Some(p) = with(|f| f.path.parent().map(|p| p.to_path_buf())).flatten() {
        go(p, true);
    }
}

fn history(back: bool) {
    let target = with(|f| {
        let t = if back { f.back.pop() } else { f.fwd.pop() }?;
        let cur = f.path.clone();
        if back { f.fwd.push(cur) } else { f.back.push(cur) }
        Some(t)
    })
    .flatten();
    if let Some(t) = target {
        go(t, false);
    }
}

fn trash(e: &Entry) {
    let Some(h) = with(|f| f.hwnd) else { return };
    if !ui::confirm(h, &format!("¿Mover \"{}\" a la papelera?\n\nLa puedes recuperar desde la Papelera.", e.name)) {
        return;
    }
    unsafe {
        let mut from: Vec<u16> = e.path.to_string_lossy().encode_utf16().collect();
        from.push(0);
        from.push(0); // la lista termina con dos ceros
        let mut op: SHFILEOPSTRUCTW = std::mem::zeroed();
        op.hwnd = h;
        op.wFunc = FO_DELETE;
        op.pFrom = from.as_ptr();
        op.fFlags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT) as u16;
        SHFileOperationW(&mut op);
    }
    let p = with(|f| f.path.clone()).unwrap_or_default();
    go(p, false);
}

// ---------- copiar / cortar / pegar (compatible con el Explorador) ----------

/// pone archivos en el portapapeles como lo hace el Explorador (asi se pueden pegar alla tambien)
fn to_clipboard(paths: &[PathBuf], cut: bool) {
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData};
    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE, GMEM_ZEROINIT};
    let Some(h) = with(|f| f.hwnd) else { return };
    // DROPFILES (20 bytes) + rutas separadas por cero + un cero extra al final
    let mut list: Vec<u16> = Vec::new();
    for p in paths {
        list.extend(p.to_string_lossy().encode_utf16());
        list.push(0);
    }
    list.push(0);
    unsafe {
        if OpenClipboard(h) == 0 {
            return;
        }
        EmptyClipboard();
        let size = 20 + list.len() * 2;
        let mem = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, size);
        if !mem.is_null() {
            let p = GlobalLock(mem) as *mut u8;
            if !p.is_null() {
                *(p as *mut u32) = 20; // donde empiezan las rutas
                *(p.add(16) as *mut u32) = 1; // rutas en Unicode
                std::ptr::copy_nonoverlapping(list.as_ptr() as *const u8, p.add(20), list.len() * 2);
                GlobalUnlock(mem);
                if SetClipboardData(15 /* CF_HDROP */, mem as _).is_null() {
                    GlobalFree(mem);
                }
            }
        }
        // copiar (5) o cortar (2)
        let fmt = RegisterClipboardFormatW(util::wide("Preferred DropEffect").as_ptr());
        let mem = GlobalAlloc(GMEM_MOVEABLE, 4);
        if !mem.is_null() {
            let p = GlobalLock(mem) as *mut u32;
            if !p.is_null() {
                *p = if cut { 2 } else { 5 };
                GlobalUnlock(mem);
                if SetClipboardData(fmt, mem as _).is_null() {
                    GlobalFree(mem);
                }
            }
        }
        CloseClipboard();
    }
}

/// (archivos del portapapeles, si estaban cortados)
fn from_clipboard() -> Option<(Vec<PathBuf>, bool)> {
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW};
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalUnlock};
    use windows_sys::Win32::UI::Shell::{DragQueryFileW, HDROP};
    let h = with(|f| f.hwnd)?;
    unsafe {
        if IsClipboardFormatAvailable(15) == 0 || OpenClipboard(h) == 0 {
            return None;
        }
        let mut files = Vec::new();
        let hd = GetClipboardData(15) as HDROP;
        if !hd.is_null() {
            let n = DragQueryFileW(hd, 0xFFFF_FFFF, std::ptr::null_mut(), 0);
            for i in 0..n {
                let len = DragQueryFileW(hd, i, std::ptr::null_mut(), 0) as usize;
                let mut buf = vec![0u16; len + 1];
                DragQueryFileW(hd, i, buf.as_mut_ptr(), buf.len() as u32);
                files.push(PathBuf::from(String::from_utf16_lossy(&buf[..len])));
            }
        }
        let mut cut = false;
        let fmt = RegisterClipboardFormatW(util::wide("Preferred DropEffect").as_ptr());
        let mem = GetClipboardData(fmt);
        if !mem.is_null() {
            let p = GlobalLock(mem as _) as *const u32;
            if !p.is_null() {
                cut = *p & 2 != 0;
                GlobalUnlock(mem as _);
            }
        }
        CloseClipboard();
        if files.is_empty() { None } else { Some((files, cut)) }
    }
}

fn can_paste() -> bool {
    unsafe { windows_sys::Win32::System::DataExchange::IsClipboardFormatAvailable(15) != 0 }
}

/// copia o mueve con el motor del Explorador (ventana de progreso, se puede deshacer con Ctrl+Z en el Explorador)
fn file_op(func: u32, from: &[PathBuf], to: &Path, rename_on_collision: bool) -> bool {
    use windows_sys::Win32::UI::Shell::{FOF_NOCONFIRMMKDIR, FOF_RENAMEONCOLLISION};
    let Some(h) = with(|f| f.hwnd) else { return false };
    let mut src: Vec<u16> = Vec::new();
    for p in from {
        src.extend(p.to_string_lossy().encode_utf16());
        src.push(0);
    }
    src.push(0);
    let mut dst: Vec<u16> = to.to_string_lossy().encode_utf16().collect();
    dst.push(0);
    dst.push(0);
    unsafe {
        let mut op: SHFILEOPSTRUCTW = std::mem::zeroed();
        op.hwnd = h;
        op.wFunc = func;
        op.pFrom = src.as_ptr();
        op.pTo = dst.as_ptr();
        let mut flags = FOF_ALLOWUNDO | FOF_NOCONFIRMMKDIR;
        if rename_on_collision {
            flags |= FOF_RENAMEONCOLLISION;
        }
        op.fFlags = flags as u16;
        SHFileOperationW(&mut op) == 0 && op.fAnyOperationsAborted == 0
    }
}

fn paste() {
    use windows_sys::Win32::UI::Shell::{FO_COPY, FO_MOVE};
    let Some(dir) = with(|f| f.path.clone()) else { return };
    let Some((files, cut)) = from_clipboard() else { return };
    if cut {
        // pegar lo cortado en la misma carpeta no hace nada
        let files: Vec<PathBuf> = files.into_iter().filter(|p| p.parent() != Some(dir.as_path())).collect();
        if !files.is_empty() && file_op(FO_MOVE, &files, &dir, false) {
            unsafe {
                use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard};
                if let Some(h) = with(|f| f.hwnd) {
                    if OpenClipboard(h) != 0 {
                        EmptyClipboard();
                        CloseClipboard();
                    }
                }
            }
        }
    } else {
        // copiar en la misma carpeta: Windows le pone "- copia" al nombre
        let same = files.iter().any(|p| p.parent() == Some(dir.as_path()));
        file_op(FO_COPY, &files, &dir, same);
    }
    go(dir, false);
}

/// ventana de Propiedades de Windows
fn properties(p: &Path) {
    use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SHELLEXECUTEINFOW};
    let verb = util::wide("properties");
    let file = util::wide(&p.to_string_lossy());
    unsafe {
        let mut sei: SHELLEXECUTEINFOW = std::mem::zeroed();
        sei.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        sei.fMask = 0x0000_000C; // SEE_MASK_INVOKEIDLIST
        sei.hwnd = with(|f| f.hwnd).unwrap_or(std::ptr::null_mut());
        sei.lpVerb = verb.as_ptr();
        sei.lpFile = file.as_ptr();
        sei.nShow = SW_SHOWNORMAL;
        ShellExecuteExW(&mut sei);
    }
}

fn new_folder() {
    let Some(dir) = with(|f| f.path.clone()) else { return };
    let mut name = "Carpeta nueva".to_string();
    let mut n = 2;
    while dir.join(&name).exists() {
        name = format!("Carpeta nueva ({})", n);
        n += 1;
    }
    if std::fs::create_dir(dir.join(&name)).is_err() {
        if let Some(h) = with(|f| f.hwnd) {
            ui::confirm(h, "No se pudo crear la carpeta aquí (puede pedir permisos de administrador).");
        }
        return;
    }
    go(dir, false);
    // seleccionarla y empezar a cambiarle el nombre
    with(|f| {
        if let Some(pos) = f.shown.iter().position(|&i| f.entries[i].name == name) {
            f.sel = Some(pos);
            let mut li = LineInput::default();
            li.text = name.clone();
            f.rename = Some(li);
        }
    });
    draw();
}

fn finish_rename() {
    let Some((entry, newname, dir)) = with(|f| {
        let li = f.rename.take()?;
        let e = f.sel.and_then(|s| f.shown.get(s)).and_then(|i| f.entries.get(*i)).cloned()?;
        Some((e, li.text.trim().to_string(), f.path.clone()))
    })
    .flatten() else { return };
    if !newname.is_empty() && newname != entry.name && !newname.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|']) {
        let _ = std::fs::rename(&entry.path, dir.join(&newname));
    }
    go(dir, false);
}

// ---------- dibujo ----------

fn content_rect(f: &Fd) -> R {
    let d = f.d;
    let m = 14.0 * d;
    let (pw, ph) = (f.size.0 * d, f.size.1 * d);
    let top = m + macwin::BAR_H * d;
    (m + SIDEBAR_W * d, top, pw - SIDEBAR_W * d, ph - macwin::BAR_H * d - FOOT_H * d)
}

/// donde va cada archivo (segun la vista) — sin contar el desplazamiento
fn layout(f: &Fd) -> (Vec<R>, f32) {
    let d = f.d;
    let c = content_rect(f);
    let mut v = Vec::with_capacity(f.shown.len());
    match f.view {
        View::Icons => {
            let cell = 112.0 * d;
            let cols = ((c.2 - 20.0 * d) / cell).floor().max(1.0) as usize;
            for k in 0..f.shown.len() {
                let (col, row) = (k % cols, k / cols);
                v.push((c.0 + 10.0 * d + col as f32 * cell, c.1 + 10.0 * d + row as f32 * (cell + 6.0 * d), cell, cell + 6.0 * d));
            }
            let rows = f.shown.len().div_ceil(cols);
            (v, rows as f32 * (cell + 6.0 * d) + 20.0 * d)
        }
        View::List => {
            let rh = 26.0 * d;
            let head = 26.0 * d;
            for k in 0..f.shown.len() {
                v.push((c.0, c.1 + head + k as f32 * rh, c.2, rh));
            }
            (v, head + f.shown.len() as f32 * rh + 10.0 * d)
        }
    }
}

fn draw() {
    let missing = with(|f| {
        if !f.open {
            return false;
        }
        let d = f.d;
        let light = util::light_theme();
        let th = render::theme(light);
        let m = 14.0 * d;
        let (pw, ph) = (f.size.0 * d, f.size.1 * d);
        let (w, h) = ((pw + m * 2.0).ceil() as u32, (ph + m * 2.0).ceil() as u32);
        let (items, total_h) = layout(f);
        let c = content_rect(f);
        f.scroll = f.scroll.clamp(0.0, (total_h - c.3).max(0.0));
        let surf = f.surface.get_or_insert_with(|| Surface::new(w, h));
        if surf.width() != w || surf.height() != h {
            *surf = Surface::new(w, h);
        }
        let pm = surf.canvas();
        pm.fill(tiny_skia::Color::TRANSPARENT);
        // carpetas conocidas con su nombre en español (Downloads -> Descargas), como en la barra lateral
        let title = f
            .side
            .iter()
            .find(|(_, p, _)| p == &f.path)
            .map(|(n, _, _)| n.clone())
            .unwrap_or_else(|| f.path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| f.path.to_string_lossy().into_owned()));
        let mut hits = Vec::new();
        // marco (el titulo lo dibujamos nosotros, despues de las flechas)
        hits.push((macwin::paint_frame(pm, m, pw, ph, d, light, "", f.hover_close), Hit::Close));
        let bar = macwin::BAR_H * d;
        // barra lateral
        render::fill_rect(pm, (m + 1.0, m + bar + 1.0, SIDEBAR_W * d - 1.0, ph - bar - 2.0), if light { [236, 236, 240, 255] } else { [38, 38, 42, 255] });
        render::fill_rect(pm, (m + SIDEBAR_W * d, m + bar, 1.0, ph - bar), th.edge);
        let mut sy = m + bar + 12.0 * d;
        let n_fav = f.side.iter().filter(|s| !s.1.to_string_lossy().ends_with(":\\")).count();
        for (i, (name, path, g)) in f.side.iter().enumerate() {
            if i == 0 || i == n_fav {
                let head = if i == 0 { "Favoritos" } else { "Ubicaciones" };
                text::draw(pm, Face::Semibold, head, m + 14.0 * d, sy + 12.0 * d, 11.0 * d, th.dim);
                sy += 20.0 * d;
            }
            let r = (m + 8.0 * d, sy, SIDEBAR_W * d - 16.0 * d, 26.0 * d);
            let active = *path == f.path;
            if active {
                render::fill_rounded(pm, r, 6.0 * d, if light { [0, 0, 0, 22] } else { [255, 255, 255, 26] });
            }
            text::draw_centered(pm, Face::Icons, *g, r.0 + 14.0 * d, r.1 + r.3 / 2.0, 13.0 * d, th.select);
            let label = text::ellipsize(Face::Regular, name, 13.0 * d, r.2 - 36.0 * d);
            text::draw_mid(pm, Face::Regular, &label, r.0 + 30.0 * d, r.1, r.3, 13.0 * d, th.fg);
            hits.push((r, Hit::Side(i)));
            sy += 27.0 * d;
        }
        // barra de arriba: atras/adelante, titulo, vistas y buscador
        let ax = m + 92.0 * d;
        let can_back = !f.back.is_empty();
        let can_fwd = !f.fwd.is_empty();
        text::draw_centered(pm, Face::Icons, '\u{E76B}', ax + 12.0 * d, m + bar / 2.0, 13.0 * d, if can_back { th.fg } else { th.dim });
        hits.push(((ax, m + 10.0 * d, 24.0 * d, bar - 20.0 * d), Hit::Back));
        text::draw_centered(pm, Face::Icons, '\u{E76C}', ax + 40.0 * d, m + bar / 2.0, 13.0 * d, if can_fwd { th.fg } else { th.dim });
        hits.push(((ax + 28.0 * d, m + 10.0 * d, 24.0 * d, bar - 20.0 * d), Hit::Fwd));
        let t = text::ellipsize(Face::Semibold, &title, 14.0 * d, pw * 0.35);
        text::draw_mid(pm, Face::Semibold, &t, ax + 64.0 * d, m, bar, 14.0 * d, th.fg);
        // buscador
        let sw = 200.0 * d;
        let sr = (m + pw - sw - 14.0 * d, m + 12.0 * d, sw, bar - 24.0 * d);
        render::fill_rounded(pm, sr, 7.0 * d, if light { [0, 0, 0, 14] } else { [255, 255, 255, 20] });
        if f.searching {
            render::stroke_rounded(pm, sr, 7.0 * d, 1.5 * d, th.select);
        }
        text::draw_centered(pm, Face::Icons, '\u{E721}', sr.0 + 14.0 * d, sr.1 + sr.3 / 2.0, 11.0 * d, th.dim);
        if f.search.text.is_empty() {
            text::draw_mid(pm, Face::Regular, "Buscar", sr.0 + 28.0 * d, sr.1, sr.3, 12.5 * d, th.dim);
        } else {
            let st = text::ellipsize(Face::Regular, &f.search.text, 12.5 * d, sw - 40.0 * d);
            let tw = text::draw_mid(pm, Face::Regular, &st, sr.0 + 28.0 * d, sr.1, sr.3, 12.5 * d, th.fg);
            if f.searching {
                render::fill_rect(pm, (sr.0 + 29.0 * d + tw, sr.1 + 6.0 * d, 1.5 * d, sr.3 - 12.0 * d), th.select);
            }
        }
        hits.push((sr, Hit::Search));
        // vistas
        let vx = sr.0 - 76.0 * d;
        let seg = (vx, sr.1, 64.0 * d, sr.3);
        render::fill_rounded(pm, seg, 7.0 * d, if light { [0, 0, 0, 14] } else { [255, 255, 255, 20] });
        for (k, (g, v)) in [('\u{F0E2}', View::Icons), ('\u{E8FD}', View::List)].iter().enumerate() {
            let r = (vx + 32.0 * d * k as f32, sr.1, 32.0 * d, sr.3);
            if f.view == *v {
                render::fill_rounded(pm, (r.0 + 2.0 * d, r.1 + 2.0 * d, r.2 - 4.0 * d, r.3 - 4.0 * d), 6.0 * d, if light { [255, 255, 255, 255] } else { [80, 80, 88, 255] });
            }
            text::draw_centered(pm, Face::Icons, *g, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, 12.0 * d, th.fg);
            hits.push((r, if *v == View::Icons { Hit::ViewIcons } else { Hit::ViewList }));
        }

        // contenido (recortado a su area)
        let mut missing = false;
        let mut content = Pixmap::new(c.2.max(1.0) as u32, c.3.max(1.0) as u32).unwrap_or_else(|| Pixmap::new(1, 1).unwrap());
        let (ox, oy) = (c.0, c.1 + f.scroll);
        if let Some(err) = &f.error {
            text::draw_mid(&mut content, Face::Regular, err, 20.0 * d, 20.0 * d, 30.0 * d, 13.0 * d, th.dim);
        } else if f.shown.is_empty() {
            let msg = if f.search.text.is_empty() { "Esta carpeta está vacía" } else { "Nada con ese nombre aquí" };
            let mw = text::measure(Face::Regular, msg, 14.0 * d);
            text::draw_mid(&mut content, Face::Regular, msg, (c.2 - mw) / 2.0, 30.0 * d, 30.0 * d, 14.0 * d, th.dim);
        }
        if f.view == View::List && f.error.is_none() {
            let cols = [("Nombre", 0.0), ("Fecha de modificación", 0.46), ("Tamaño", 0.72), ("Tipo", 0.84)];
            for (label, fx) in cols {
                text::draw_mid(&mut content, Face::Semibold, label, 14.0 * d + c.2 * fx, 0.0, 26.0 * d, 11.5 * d, th.dim);
            }
            render::fill_rect(&mut content, (0.0, 26.0 * d - 1.0, c.2, 1.0), th.edge);
        }
        for (k, r) in items.iter().enumerate() {
            let (x, y) = (r.0 - ox, r.1 - oy);
            if y + r.3 < 0.0 || y > c.3 {
                continue; // no se ve
            }
            if f.view == View::List && y < 26.0 * d {
                continue; // debajo del encabezado
            }
            let e = &f.entries[f.shown[k]];
            let sel = f.sel == Some(k);
            let key = e.path.to_string_lossy().into_owned();
            let icon = f.icons.get(&key);
            if icon.is_none() {
                missing = true;
            }
            let renaming = sel && f.rename.is_some();
            match f.view {
                View::Icons => {
                    let isz = 64.0 * d;
                    let ix = x + (r.2 - isz) / 2.0;
                    if sel {
                        render::fill_rounded(&mut content, (ix - 6.0 * d, y - 2.0 * d, isz + 12.0 * d, isz + 8.0 * d), 8.0 * d, if light { [0, 0, 0, 24] } else { [255, 255, 255, 30] });
                    }
                    if let Some(Some(px)) = icon {
                        // miniatura dentro del cuadro sin deformarla
                        let sc = (isz / px.width() as f32).min(isz / px.height() as f32);
                        let (iw, ih) = (px.width() as f32 * sc, px.height() as f32 * sc);
                        render::draw_icon(&mut content, px, (ix + (isz - iw) / 2.0, y + 2.0 * d + (isz - ih) / 2.0, iw, ih), 1.0);
                    }
                    let fs = 12.0 * d;
                    let label = if renaming { f.rename.as_ref().map(|l| l.text.clone()).unwrap_or_default() } else { text::ellipsize(Face::Regular, &e.name, fs, r.2 - 8.0 * d) };
                    let lw = text::measure(Face::Regular, &label, fs).min(r.2 - 4.0 * d);
                    let ly = y + isz + 10.0 * d;
                    if sel {
                        render::fill_rounded(&mut content, (x + (r.2 - lw) / 2.0 - 5.0 * d, ly, lw + 10.0 * d, 20.0 * d), 5.0 * d, if renaming { [255, 255, 255, 255] } else { th.select });
                    }
                    let col = if renaming { [20, 20, 22, 255] } else if sel { [255, 255, 255, 255] } else { th.fg };
                    text::draw_mid(&mut content, Face::Regular, &label, x + (r.2 - lw) / 2.0, ly, 20.0 * d, fs, col);
                }
                View::List => {
                    if sel {
                        render::fill_rect(&mut content, (x, y, r.2, r.3), th.select);
                    } else if k % 2 == 1 {
                        render::fill_rect(&mut content, (x, y, r.2, r.3), if light { [0, 0, 0, 8] } else { [255, 255, 255, 8] });
                    }
                    let col = if sel { [255, 255, 255, 255] } else { th.fg };
                    let dim = if sel { [255, 255, 255, 200] } else { th.dim };
                    let isz = 18.0 * d;
                    if let Some(Some(px)) = icon {
                        render::draw_icon(&mut content, px, (x + 12.0 * d, y + (r.3 - isz) / 2.0, isz, isz), 1.0);
                    }
                    let fs = 12.5 * d;
                    let label = if renaming { f.rename.as_ref().map(|l| l.text.clone()).unwrap_or_default() + "▏" } else { text::ellipsize(Face::Regular, &e.name, fs, c.2 * 0.44 - 40.0 * d) };
                    text::draw_mid(&mut content, Face::Regular, &label, x + 38.0 * d, y, r.3, fs, col);
                    text::draw_mid(&mut content, Face::Regular, &fmt_date(e.modified), x + 14.0 * d + c.2 * 0.46, y, r.3, 12.0 * d, dim);
                    text::draw_mid(&mut content, Face::Regular, &fmt_size(e), x + 14.0 * d + c.2 * 0.72, y, r.3, 12.0 * d, dim);
                    text::draw_mid(&mut content, Face::Regular, &kind_of(e), x + 14.0 * d + c.2 * 0.84, y, r.3, 12.0 * d, dim);
                }
            }
            hits.push(((r.0, r.1 - f.scroll, r.2, r.3), Hit::Item(k)));
        }
        pm.draw_pixmap(c.0 as i32, c.1 as i32, content.as_ref(), &tiny_skia::PixmapPaint::default(), tiny_skia::Transform::identity(), None);
        // los archivos solo responden dentro de su area
        hits.retain(|(r, h)| !matches!(h, Hit::Item(_)) || (r.1 + r.3 > c.1 && r.1 < c.1 + c.3));

        // pie: ruta y cuantos hay
        let fy = m + ph - FOOT_H * d;
        render::fill_rect(pm, (c.0, fy, c.2, 1.0), th.edge);
        let mut parts: Vec<String> = Vec::new();
        let mut acc = PathBuf::new();
        for comp in f.path.components() {
            acc.push(comp.as_os_str());
            let raw = comp.as_os_str().to_string_lossy().trim_end_matches('\\').to_string();
            if raw.is_empty() {
                continue;
            }
            let shown = f.side.iter().find(|(_, p, _)| p == &acc).filter(|(_, p, _)| p.parent().is_some()).map(|(n, _, _)| n.clone()).unwrap_or(raw);
            parts.push(shown);
        }
        let crumbs = text::ellipsize(Face::Regular, &parts.join("  ›  "), 12.0 * d, c.2 * 0.7);
        text::draw_mid(pm, Face::Regular, &crumbs, c.0 + 12.0 * d, fy, FOOT_H * d, 12.0 * d, th.dim);
        let count = if f.rename.is_some() { "Escribe el nombre nuevo y Enter".to_string() } else { format!("{} elementos", f.shown.len()) };
        let cw = text::measure(Face::Regular, &count, 12.0 * d);
        text::draw_mid(pm, Face::Regular, &count, c.0 + c.2 - cw - 26.0 * d, fy, FOOT_H * d, 12.0 * d, th.dim);
        // agarradera para cambiar el tamaño
        let rz = (m + pw - 18.0 * d, m + ph - 18.0 * d, 18.0 * d, 18.0 * d);
        for i in 0..3 {
            let o = i as f32 * 4.0 * d;
            render::fill_rect(pm, (rz.0 + 12.0 * d - o, rz.1 + 14.0 * d, 2.0 * d, 2.0 * d), th.dim);
            render::fill_rect(pm, (rz.0 + 12.0 * d, rz.1 + 14.0 * d - o, 2.0 * d, 2.0 * d), th.dim);
        }
        hits.push((rz, Hit::Resize));

        // vista rapida encima de todo
        if let Some((k, px)) = &f.quicklook {
            render::fill_rounded(pm, (m, m, pw, ph), 12.0 * d, [0, 0, 0, 150]);
            let qr = (m + pw * 0.1, m + ph * 0.08, pw * 0.8, ph * 0.84);
            render::fill_rounded(pm, qr, 14.0 * d, if light { [250, 250, 252, 255] } else { [36, 36, 40, 255] });
            if let Some(e) = f.shown.get(*k).and_then(|i| f.entries.get(*i)) {
                text::draw_mid(pm, Face::Semibold, &text::ellipsize(Face::Semibold, &e.name, 14.0 * d, qr.2 - 40.0 * d), qr.0 + 20.0 * d, qr.1, 40.0 * d, 14.0 * d, th.fg);
                let info = format!("{} · {} · {}", kind_of(e), fmt_size(e), fmt_date(e.modified));
                let iw = text::measure(Face::Regular, &info, 12.0 * d);
                text::draw_mid(pm, Face::Regular, &info, qr.0 + qr.2 - iw - 20.0 * d, qr.1, 40.0 * d, 12.0 * d, th.dim);
                let area = (qr.0 + 20.0 * d, qr.1 + 44.0 * d, qr.2 - 40.0 * d, qr.3 - 64.0 * d);
                match px {
                    Some(img) => {
                        let sc = (area.2 / img.width() as f32).min(area.3 / img.height() as f32).min(4.0);
                        let (iw, ih) = (img.width() as f32 * sc, img.height() as f32 * sc);
                        render::draw_icon(pm, img, (area.0 + (area.2 - iw) / 2.0, area.1 + (area.3 - ih) / 2.0, iw, ih), 1.0);
                    }
                    None => {
                        let msg = "Sin vista previa";
                        let mw = text::measure(Face::Regular, msg, 14.0 * d);
                        text::draw_mid(pm, Face::Regular, msg, area.0 + (area.2 - mw) / 2.0, area.1, area.3, 14.0 * d, th.dim);
                    }
                }
                let hint = "Espacio o Esc para cerrar · Enter para abrir";
                let hw = text::measure(Face::Regular, hint, 11.5 * d);
                text::draw(pm, Face::Regular, hint, qr.0 + (qr.2 - hw) / 2.0, qr.1 + qr.3 - 10.0 * d, 11.5 * d, th.dim);
            }
        }
        f.hits = hits;
        surf.show(f.hwnd, f.pos.0, f.pos.1);
        missing
    })
    .unwrap_or(false);
    if missing {
        if let Some(h) = with(|f| f.hwnd) {
            unsafe { SetTimer(h, TIMER_ICONS, 1, None) };
        }
    }
}

/// carga los iconos/miniaturas que se ven (de a poquito para no trabar)
fn load_icons() {
    with(|f| {
        let (items, _) = layout(f);
        let c = content_rect(f);
        let size = (96.0 * f.d.min(2.0)) as i32;
        let mut n = 0;
        for (k, r) in items.iter().enumerate() {
            let y = r.1 - f.scroll;
            if y + r.3 < c.1 || y > c.1 + c.3 {
                continue;
            }
            let e = &f.entries[f.shown[k]];
            let key = e.path.to_string_lossy().into_owned();
            if f.icons.contains_key(&key) {
                continue;
            }
            let px = if f.view == View::Icons { shell::thumbnail(&key, size) } else { shell::image(&key, 32) };
            f.icons.insert(key, px);
            n += 1;
            if n >= 6 {
                break;
            }
        }
    });
    draw();
}

fn toggle_quicklook() {
    let target = with(|f| {
        if f.quicklook.is_some() {
            f.quicklook = None;
            return None;
        }
        let k = f.sel?;
        let e = f.entries.get(*f.shown.get(k)?)?;
        Some((k, e.path.to_string_lossy().into_owned()))
    })
    .flatten();
    if let Some((k, path)) = target {
        // PDF, Office, texto y codigo: con los visores de Windows en su propia ventana
        if crate::quicklook::open(std::path::Path::new(&path)) {
            return;
        }
        // fotos y videos: la miniatura grande
        let px = shell::thumbnail(&path, 1024).or_else(|| shell::image(&path, 256));
        with(|f| f.quicklook = Some((k, px)));
    }
    draw();
}

fn move_sel(dx: i32, dy: i32) {
    with(|f| {
        let n = f.shown.len() as i32;
        if n == 0 {
            return;
        }
        let cols = if f.view == View::Icons {
            let c = content_rect(f);
            ((c.2 - 20.0 * f.d) / (112.0 * f.d)).floor().max(1.0) as i32
        } else {
            1
        };
        let cur = f.sel.map(|s| s as i32).unwrap_or(-1);
        let next = if cur < 0 { 0 } else { (cur + dx + dy * cols).clamp(0, n - 1) };
        f.sel = Some(next as usize);
        // que se vea
        let (items, _) = layout(f);
        let c = content_rect(f);
        if let Some(r) = items.get(next as usize) {
            let top = r.1 - c.1 - if f.view == View::List { 26.0 * f.d } else { 0.0 };
            if top < f.scroll {
                f.scroll = top.max(0.0);
            } else if r.1 + r.3 - c.1 > f.scroll + c.3 {
                f.scroll = r.1 + r.3 - c.1 - c.3;
            }
        }
        if let Some((_, _)) = f.quicklook {
            f.quicklook = None;
        }
    });
    draw();
}

fn context_menu(item: Option<usize>) {
    use ui::MenuItem::*;
    let Some(h) = with(|f| f.hwnd) else { return };
    let (x, y) = ui::cursor();
    if let Some(k) = item {
        with(|f| f.sel = Some(k));
        draw();
        let items = [
            Item(1, "Abrir"),
            Item(7, "Abrir con…"),
            Item(2, "Vista rápida (Espacio)"),
            Sep,
            Item(8, "Copiar (Ctrl+C)"),
            Item(9, "Cortar (Ctrl+X)"),
            Item(3, "Cambiar nombre (F2)"),
            Item(4, "Copiar la ruta"),
            Item(5, "Mostrar en el Explorador"),
            Item(15, "Propiedades"),
            Sep,
            Item(6, "Mover a la papelera…"),
        ];
        let Some(e) = selected() else { return };
        match ui::popup(h, &items, x, y, true) {
            1 => open_entry(&e),
            7 => ui::run("rundll32.exe", &format!("shell32.dll,OpenAs_RunDLL {}", e.path.to_string_lossy())),
            8 => to_clipboard(&[e.path.clone()], false),
            9 => to_clipboard(&[e.path.clone()], true),
            15 => properties(&e.path),
            2 => toggle_quicklook(),
            3 => start_rename(),
            4 => input::set_clipboard_text(h, &e.path.to_string_lossy()),
            5 => ui::run("explorer.exe", &format!("/select,\"{}\"", e.path.to_string_lossy())),
            6 => trash(&e),
            _ => {}
        }
    } else {
        let view = with(|f| f.view).unwrap_or(View::Icons);
        let paste_ok = can_paste();
        let order = util::setting_num("finder_orden", 0);
        let sort_items = [
            Checked(20, "Nombre", order == 0),
            Checked(21, "Fecha", order == 1),
            Checked(22, "Tipo", order == 2),
            Checked(23, "Tamaño", order == 3),
        ];
        let items = [
            Item(10, "Nueva carpeta"),
            if paste_ok { Item(16, "Pegar (Ctrl+V)") } else { Disabled("Pegar (Ctrl+V)") },
            Item(18, "Abrir terminal aquí"),
            Item(11, "Abrir esta carpeta en el Explorador"),
            Item(17, "Propiedades de la carpeta"),
            Sep,
            Checked(12, "Ver como iconos", view == View::Icons),
            Checked(13, "Ver como lista", view == View::List),
            Sub("Ordenar por", &sort_items),
            Item(14, "Actualizar"),
        ];
        match ui::popup(h, &items, x, y, true) {
            10 => new_folder(),
            16 => paste(),
            18 => {
                let p = with(|f| f.path.clone()).unwrap_or_default();
                open_terminal(&p);
            }
            id @ 20..=23 => {
                util::set_setting_num("finder_orden", (id - 20) as i32);
                with(|f| {
                    sort_entries(&mut f.entries);
                    refilter_in(f);
                    f.sel = None;
                });
                draw();
            }
            17 => {
                let p = with(|f| f.path.clone()).unwrap_or_default();
                properties(&p);
            }
            11 => {
                let p = with(|f| f.path.clone()).unwrap_or_default();
                ui::run("explorer.exe", &format!("\"{}\"", p.to_string_lossy()));
            }
            12 => set_view(View::Icons),
            13 => set_view(View::List),
            14 => {
                let p = with(|f| f.path.clone()).unwrap_or_default();
                go(p, false);
            }
            _ => {}
        }
    }
}

fn set_view(v: View) {
    with(|f| {
        f.view = v;
        f.scroll = 0.0;
        f.icons.clear(); // iconos chicos o miniaturas segun la vista
    });
    util::set_setting("finder_lista", v == View::List);
    draw();
}

fn start_rename() {
    with(|f| {
        if let Some(e) = f.sel.and_then(|s| f.shown.get(s)).and_then(|i| f.entries.get(*i)) {
            let mut li = LineInput::default();
            li.text = e.name.clone();
            f.rename = Some(li);
            f.searching = false;
        }
    });
    draw();
}

fn click(hit: Hit) {
    match hit {
        Hit::Close => close(),
        Hit::Back => history(true),
        Hit::Fwd => history(false),
        Hit::ViewIcons => set_view(View::Icons),
        Hit::ViewList => set_view(View::List),
        Hit::Search => {
            with(|f| {
                f.searching = true;
                f.rename = None;
            });
            draw();
        }
        Hit::Side(i) => {
            if let Some(p) = with(|f| f.side.get(i).map(|s| s.1.clone())).flatten() {
                go(p, true);
            }
        }
        Hit::Item(k) => {
            // doble clic = abrir
            let dbl = with(|f| {
                let t = unsafe { GetDoubleClickTime() } as u128;
                let is = f.last_click.map(|(i, at)| i == k && at.elapsed().as_millis() <= t).unwrap_or(false);
                f.last_click = Some((k, Instant::now()));
                f.sel = Some(k);
                f.searching = false;
                is
            })
            .unwrap_or(false);
            if with(|f| f.rename.is_some()).unwrap_or(false) {
                finish_rename();
                return;
            }
            if dbl {
                if let Some(e) = selected() {
                    open_entry(&e);
                    return;
                }
            }
            draw();
        }
        Hit::Resize => {}
    }
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    match msg {
        WM_NCHITTEST => {
            let (sx, sy) = ui::lparam_xy(lp);
            let cap = with(|f| {
                let ctrls: Vec<R> = f.hits.iter().map(|h| h.0).collect();
                f.quicklook.is_none() && macwin::is_caption(f.pos, 14.0 * f.d, f.size.0 * f.d, f.d, sx, sy, &ctrls)
            })
            .unwrap_or(false);
            if cap { HTCAPTION as isize } else { HTCLIENT as isize }
        }
        WM_MOVE => {
            let p = macwin::window_pos(hwnd);
            with(|f| f.pos = p);
            0
        }
        WM_LBUTTONDOWN => {
            let (x, y) = ui::lparam_xy(lp);
            let h = with(|f| f.hits.iter().rev().find(|(r, _)| macwin::inside(*r, x, y)).map(|h| h.1)).flatten();
            if h == Some(Hit::Resize) {
                let start = ui::cursor();
                with(|f| f.resizing = Some((start, f.size)));
                SetCapture(hwnd);
            } else if let Some(Hit::Item(k)) = h {
                with(|f| f.press = Some((k, x, y)));
            }
            0
        }
        WM_MOUSEMOVE => {
            let (x, y) = ui::lparam_xy(lp);
            // arrastrar un archivo hacia otra app o carpeta
            if wp & 0x0001 != 0 {
                if let Some((k, px, py)) = with(|f| f.press).flatten() {
                    if (x - px).abs() > 6.0 || (y - py).abs() > 6.0 {
                        with(|f| f.press = None);
                        let path = with(|f| f.shown.get(k).and_then(|&i| f.entries.get(i)).map(|e| e.path.clone())).flatten();
                        if let Some(p) = path {
                            shell::drag_files(hwnd, &[p]);
                            refresh_if_changed();
                        }
                        return 0;
                    }
                }
            } else {
                with(|f| f.press = None);
            }
            let resize = with(|f| f.resizing).flatten();
            if let Some((start, size)) = resize {
                let (cx, cy) = ui::cursor();
                with(|f| {
                    f.size = ((size.0 + (cx - start.0) as f32 / f.d).max(640.0), (size.1 + (cy - start.1) as f32 / f.d).max(420.0));
                });
                draw();
                return 0;
            }
            let ch = with(|f| {
                let hv = f.hits.first().map(|c| macwin::inside(c.0, x, y)).unwrap_or(false);
                let c = hv != f.hover_close;
                f.hover_close = hv;
                c
            })
            .unwrap_or(false);
            if ch {
                draw();
            }
            0
        }
        WM_LBUTTONUP => {
            with(|f| f.press = None);
            if with(|f| f.resizing.take()).flatten().is_some() {
                ReleaseCapture();
                return 0;
            }
            let (x, y) = ui::lparam_xy(lp);
            if with(|f| f.quicklook.is_some()).unwrap_or(false) {
                with(|f| f.quicklook = None);
                draw();
                return 0;
            }
            let h = with(|f| f.hits.iter().rev().find(|(r, _)| macwin::inside(*r, x, y)).map(|h| h.1)).flatten();
            match h {
                Some(h) => click(h),
                None => {
                    // clic en lo vacio: quitar seleccion
                    let renaming = with(|f| f.rename.is_some()).unwrap_or(false);
                    if renaming {
                        finish_rename();
                    } else {
                        with(|f| {
                            f.sel = None;
                            f.searching = false;
                        });
                        draw();
                    }
                }
            }
            0
        }
        WM_RBUTTONUP => {
            let (x, y) = ui::lparam_xy(lp);
            let h = with(|f| f.hits.iter().rev().find(|(r, _)| macwin::inside(*r, x, y)).map(|h| h.1)).flatten();
            match h {
                Some(Hit::Item(k)) => context_menu(Some(k)),
                Some(_) => {}
                None => context_menu(None),
            }
            0
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp >> 16) & 0xFFFF) as i16 as f32;
            with(|f| f.scroll -= delta / 120.0 * 60.0 * f.d);
            draw();
            0
        }
        WM_CHAR => {
            let c = wp as u32;
            let (renaming, searching) = with(|f| (f.rename.is_some(), f.searching)).unwrap_or((false, false));
            if renaming {
                if c == 0x0D {
                    finish_rename();
                } else if with(|f| f.rename.as_mut().map(|li| li.on_char(hwnd, c)).unwrap_or(false)).unwrap_or(false) {
                    draw();
                }
                return 0;
            }
            if c == 0x20 && !searching {
                toggle_quicklook();
                return 0;
            }
            if c == 0x0D || c == 0x1B || (c == 0x08 && !searching) {
                return 0; // los atiende WM_KEYDOWN
            }
            // escribir = buscar en esta carpeta
            let changed = with(|f| {
                f.searching = true;
                f.search.on_char(hwnd, c)
            })
            .unwrap_or(false);
            if changed {
                with(|f| f.sel = None);
                refilter();
            }
            draw();
            0
        }
        WM_KEYDOWN => {
            let (renaming, searching, ql) = with(|f| (f.rename.is_some(), f.searching, f.quicklook.is_some())).unwrap_or((false, false, false));
            let ctrl = GetKeyState(0x11) as u16 & 0x8000 != 0;
            match wp as u32 {
                0x1B => {
                    if ql {
                        with(|f| f.quicklook = None);
                    } else if renaming {
                        with(|f| f.rename = None);
                    } else if searching || with(|f| !f.search.text.is_empty()).unwrap_or(false) {
                        with(|f| {
                            f.search.clear();
                            f.searching = false;
                        });
                        refilter();
                    } else {
                        close();
                        return 0;
                    }
                    draw();
                }
                0x0D if !renaming => {
                    if let Some(e) = selected() {
                        open_entry(&e);
                    } else if searching {
                        // Enter en el buscador: abrir el primero
                        with(|f| if !f.shown.is_empty() { f.sel = Some(0) });
                        if let Some(e) = selected() {
                            open_entry(&e);
                        }
                    }
                }
                0x08 if !renaming && !searching => up(),
                0x25 if !renaming => move_sel(-1, 0),
                0x27 if !renaming => move_sel(1, 0),
                0x26 if !renaming => move_sel(0, -1),
                0x28 if !renaming => move_sel(0, 1),
                0x2E if !renaming && !searching => {
                    if let Some(e) = selected() {
                        trash(&e);
                    }
                }
                0x71 => start_rename(), // F2
                0x74 => {
                    let p = with(|f| f.path.clone()).unwrap_or_default();
                    go(p, false); // F5
                }
                0x46 if ctrl => {
                    with(|f| f.searching = true);
                    draw();
                }
                0x43 if ctrl && !renaming && !searching => {
                    if let Some(e) = selected() {
                        to_clipboard(&[e.path.clone()], false);
                    }
                }
                0x58 if ctrl && !renaming && !searching => {
                    if let Some(e) = selected() {
                        to_clipboard(&[e.path.clone()], true);
                    }
                }
                0x56 if ctrl && !renaming && !searching => paste(),
                _ => return DefWindowProcW(hwnd, msg, wp, lp),
            }
            0
        }
        WM_TIMER if wp == TIMER_WATCH => {
            if with(|f| f.open && f.rename.is_none() && f.error.is_none()).unwrap_or(false) && util::setting("finder_auto", true) {
                refresh_if_changed();
            }
            0
        }
        WM_DROPFILES => {
            dropped(hwnd, wp as windows_sys::Win32::UI::Shell::HDROP);
            0
        }
        WM_TIMER if wp == TIMER_ICONS => {
            KillTimer(hwnd, TIMER_ICONS);
            load_icons();
            0
        }
        WM_ACTIVATE => {
            // al volver a Finder, se actualiza la carpeta (por si cambio algo)
            if wp & 0xFFFF != 0 && with(|f| f.open && f.rename.is_none()).unwrap_or(false) {
                let (p, sel) = with(|f| (f.path.clone(), f.sel)).unwrap_or_default();
                if let Ok(v) = list(&p) {
                    with(|f| f.entries = v);
                    refilter();
                    with(|f| f.sel = sel.filter(|s| *s < f.shown.len()));
                    draw();
                }
            }
            0
        }
        WM_DPICHANGED => 0,
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
