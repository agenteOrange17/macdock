// Lista de apps instaladas para Spotlight y Launchpad. Se arma en segundo plano (no traba nada)
// y se guarda 10 minutos; despues se vuelve a leer por si instalaste algo.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tiny_skia::Pixmap;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::{shell, util::data_dir};

#[derive(Clone)]
pub struct AppEntry {
    pub name: String,
    pub path: String,
    pub key: String, // nombre en minusculas y sin acentos, para buscar
}

struct State {
    apps: Option<Arc<Vec<AppEntry>>>,
    built: Option<Instant>,
    building: bool,
    waiting: Vec<(usize, u32)>, // ventanas a avisar cuando este lista (hwnd como numero, mensaje)
}

static STATE: Mutex<State> = Mutex::new(State { apps: None, built: None, building: false, waiting: Vec::new() });

pub fn current() -> Option<Arc<Vec<AppEntry>>> {
    STATE.lock().ok().and_then(|s| s.apps.clone())
}

/// pide la lista; si hay que (re)armarla, avisa con `msg` a `hwnd` al terminar
pub fn ensure(hwnd: HWND, msg: u32) {
    let Ok(mut s) = STATE.lock() else { return };
    let fresh = s.apps.is_some() && s.built.map(|b| b.elapsed() < Duration::from_secs(600)).unwrap_or(false);
    if fresh {
        return;
    }
    s.waiting.push((hwnd as usize, msg));
    if s.building {
        return;
    }
    s.building = true;
    drop(s);
    std::thread::spawn(|| {
        unsafe { CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32) };
        let list = build();
        unsafe { CoUninitialize() };
        let waiting = {
            let Ok(mut s) = STATE.lock() else { return };
            s.apps = Some(Arc::new(list));
            s.built = Some(Instant::now());
            s.building = false;
            std::mem::take(&mut s.waiting)
        };
        for (h, m) in waiting {
            unsafe { PostMessageW(h as HWND, m, 0, 0) };
        }
    });
}

pub fn search_key(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| match c {
            'á' | 'à' | 'ä' | 'â' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            'ñ' => 'n',
            c => c,
        })
        .collect()
}

fn skip(name: &str) -> bool {
    let low = search_key(name);
    ["uninstall", "desinstal", "readme", "leame", "help", "ayuda", "documentation", "documentacion", "release notes", "website", "sitio web"]
        .iter()
        .any(|w| low.contains(w))
}

fn build() -> Vec<AppEntry> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (name, path) in shell::apps_folder() {
        let low = path.to_lowercase();
        if low.contains("://") || [".url", ".chm", ".txt", ".pdf", ".html", ".htm"].iter().any(|e| low.ends_with(e)) || skip(&name) {
            continue;
        }
        if seen.insert(search_key(&name)) {
            out.push(AppEntry { key: search_key(&name), name, path });
        }
    }
    // ademas (o si lo de arriba fallo): accesos directos del Escritorio, del dock y del menu Inicio
    let mut dirs: Vec<(PathBuf, bool)> = Vec::new();
    if let Ok(up) = std::env::var("USERPROFILE") {
        dirs.push((Path::new(&up).join("Desktop"), false));
        dirs.push((Path::new(&up).join("OneDrive").join("Desktop"), false));
        dirs.push((Path::new(&up).join("OneDrive").join("Escritorio"), false));
    }
    dirs.push((data_dir().join("Apps"), false));
    if out.len() < 5 {
        if let Ok(pd) = std::env::var("ProgramData") {
            dirs.push((Path::new(&pd).join(r"Microsoft\Windows\Start Menu\Programs"), true));
        }
        if let Ok(ad) = std::env::var("APPDATA") {
            dirs.push((Path::new(&ad).join(r"Microsoft\Windows\Start Menu\Programs"), true));
        }
    }
    for (d, deep) in dirs {
        let mut files = Vec::new();
        find_links(&d, &mut files, if deep { 0 } else { 99 });
        for f in files {
            let name = f.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            if name.is_empty() || skip(&name) || !seen.insert(search_key(&name)) {
                continue;
            }
            out.push(AppEntry { key: search_key(&name), name, path: f.to_string_lossy().into_owned() });
        }
    }
    out.sort_by(|a, b| a.key.cmp(&b.key));
    out
}

fn find_links(dir: &Path, out: &mut Vec<PathBuf>, depth: u32) {
    if depth > 6 && depth < 99 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_file() {
            let ext = p.extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default();
            if ext == "lnk" {
                out.push(p);
            }
        } else if ft.is_dir() && !ft.is_symlink() && depth < 99 {
            find_links(&p, out, depth + 1);
        }
    }
}

/// que tan bien coincide un nombre con lo que escribiste (0 = nada; mas = mejor)
pub fn score(key: &str, q: &str) -> u32 {
    if q.is_empty() {
        return 1;
    }
    if key == q {
        return 1000;
    }
    if key.starts_with(q) {
        return 800 - key.len().min(200) as u32;
    }
    // empieza una palabra ("code" en "visual studio code")
    if key.split(|c: char| !c.is_alphanumeric()).any(|w| w.starts_with(q)) {
        return 600 - key.len().min(200) as u32;
    }
    if key.contains(q) {
        return 400 - key.len().min(200) as u32;
    }
    // iniciales ("vsc" = Visual Studio Code)
    let initials: String = key.split(|c: char| !c.is_alphanumeric()).filter_map(|w| w.chars().next()).collect();
    if initials.starts_with(q) && q.len() >= 2 {
        return 350;
    }
    // las letras en orden aunque haya otras en medio
    let mut it = key.chars();
    if q.chars().all(|c| it.any(|k| k == c)) && q.len() >= 3 {
        return 100;
    }
    0
}

// ---------- iconos chicos para listas (se sueltan cuando ya no se usan) ----------

pub struct IconCache {
    map: HashMap<String, Option<Pixmap>>,
    size: i32,
}

impl IconCache {
    pub fn new(size: i32) -> IconCache {
        IconCache { map: HashMap::new(), size }
    }
    pub fn has(&self, path: &str) -> bool {
        self.map.contains_key(path)
    }
    pub fn get(&self, path: &str) -> Option<&Pixmap> {
        self.map.get(path).and_then(|o| o.as_ref())
    }
    pub fn load(&mut self, path: &str) {
        if !self.map.contains_key(path) {
            let px = shell::image(path, self.size).map(crate::icons::trim);
            self.map.insert(path.to_string(), px);
        }
    }
    pub fn clear(&mut self) {
        self.map.clear();
    }
    pub fn set_size(&mut self, size: i32) {
        if size != self.size {
            self.size = size;
            self.map.clear();
        }
    }
}
