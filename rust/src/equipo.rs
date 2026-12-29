// "Tu equipo": que compu es (laptop o de escritorio), sus caracteristicas, recomendaciones para que vaya mas
// rapido y, en laptop, mas potencia cuando esta con el cargador (y regresar a como estaba al desconectarlo).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows_sys::core::GUID;

use crate::{procs, sysinfo, util};

// ---------- tipo de compu ----------

/// si tiene bateria es laptop; si no, de escritorio (ahi no se muestran las opciones de bateria)
pub fn is_laptop() -> bool {
    sysinfo::battery().is_some()
}

// ---------- modo de energia de Windows (el de Configuracion > Energia) ----------

const BEST: GUID = GUID::from_u128(0xded574b5_45a0_4f42_8737_46345c09c238); // maximo rendimiento
const BALANCED: GUID = GUID::from_u128(0); // equilibrado
const SAVER: GUID = GUID::from_u128(0x961cc777_2547_4f9d_8174_7d86181b8a7a); // mayor ahorro

fn same(a: &GUID, b: &GUID) -> bool {
    a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
}

unsafe fn powrprof(name: &[u8]) -> Option<usize> {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    let m = LoadLibraryW(util::wide("powrprof.dll").as_ptr());
    if m.is_null() {
        return None;
    }
    GetProcAddress(m, name.as_ptr()).map(|f| f as usize)
}

fn get_mode() -> Option<GUID> {
    unsafe {
        let f = powrprof(b"PowerGetActualOverlayScheme\0")?;
        let f: unsafe extern "system" fn(*mut GUID) -> u32 = std::mem::transmute(f);
        let mut g: GUID = std::mem::zeroed();
        if f(&mut g) == 0 { Some(g) } else { None }
    }
}

fn set_mode(g: &GUID) -> bool {
    unsafe {
        let Some(f) = powrprof(b"PowerSetActiveOverlayScheme\0") else { return false };
        let f: unsafe extern "system" fn(GUID) -> u32 = std::mem::transmute(f);
        f(*g) == 0
    }
}

fn mode_name(g: &GUID) -> &'static str {
    if same(g, &BEST) {
        "Máximo rendimiento"
    } else if same(g, &SAVER) {
        "Ahorro de energía"
    } else {
        "Equilibrado"
    }
}

fn saved_file() -> std::path::PathBuf {
    util::data_dir().join("rust-modo-energia.txt")
}

fn guid_hex(g: &GUID) -> String {
    let d4: String = g.data4.iter().map(|b| format!("{:02x}", b)).collect();
    format!("{:08x}{:04x}{:04x}{}", g.data1, g.data2, g.data3, d4)
}

fn guid_from_hex(s: &str) -> Option<GUID> {
    u128::from_str_radix(s.trim(), 16).ok().map(GUID::from_u128)
}

/// laptop con cargador: maximo rendimiento. Al desconectarla (o al apagar la opcion) regresa el modo que tenias.
/// Se llama al iniciar y cada vez que conectas o desconectas el cargador. En PC de escritorio no hace nada.
pub fn apply_power() {
    let Some(bat) = sysinfo::battery() else { return };
    let file = saved_file();
    if util::setting("potencia_cargador", true) && bat.plugged {
        if let Some(cur) = get_mode() {
            if !same(&cur, &BEST) && set_mode(&BEST) {
                let _ = std::fs::create_dir_all(util::data_dir());
                let _ = std::fs::write(&file, guid_hex(&cur));
                util::log("con cargador: máximo rendimiento");
            }
        }
    } else {
        restore_power();
    }
}

/// regresa el modo de energia que tenias antes de que MacDock lo subiera
pub fn restore_power() {
    let file = saved_file();
    if let Some(g) = std::fs::read_to_string(&file).ok().and_then(|s| guid_from_hex(&s)) {
        if set_mode(&g) {
            util::log(&format!("modo de energía de vuelta: {}", mode_name(&g)));
        }
    }
    let _ = std::fs::remove_file(&file);
}

/// con bateria y en maximo rendimiento (lo puso alguien a mano): bajarlo a equilibrado
pub fn set_balanced() {
    set_mode(&BALANCED);
    let _ = std::fs::remove_file(saved_file());
}

// ---------- caracteristicas ----------

pub struct Info {
    pub laptop: bool,
    pub cpu: String,
    pub cores: usize,
    pub ram: u64,
    pub ram_used: u64,
    pub gpus: Vec<String>,
    pub disk: (u64, u64), // (libre, total)
    pub plugged: bool,
    pub battery: u8,
    pub mode: String,
}

fn cpu_name() -> String {
    util::reg_string_values(true, r"HARDWARE\DESCRIPTION\System\CentralProcessor\0")
        .into_iter()
        .find(|(k, _)| k == "ProcessorNameString")
        .map(|(_, v)| v.split_whitespace().collect::<Vec<_>>().join(" "))
        .unwrap_or_else(|| "Desconocido".into())
}

fn gpu_names() -> Vec<String> {
    use windows_sys::Win32::Graphics::Gdi::{EnumDisplayDevicesW, DISPLAY_DEVICEW};
    let mut out: Vec<String> = Vec::new();
    unsafe {
        let mut i = 0;
        loop {
            let mut dev: DISPLAY_DEVICEW = std::mem::zeroed();
            dev.cb = std::mem::size_of::<DISPLAY_DEVICEW>() as u32;
            if EnumDisplayDevicesW(std::ptr::null(), i, &mut dev, 0) == 0 {
                break;
            }
            i += 1;
            let n = util::from_wide(&dev.DeviceString);
            let low = n.to_lowercase();
            // los adaptadores falsos (escritorio remoto, pantallas virtuales) no cuentan
            if n.is_empty() || low.contains("basic") || low.contains("remote") || low.contains("virtual") || low.contains("indirect") {
                continue;
            }
            if !out.contains(&n) {
                out.push(n);
            }
        }
    }
    out
}

fn read_info() -> Info {
    let bat = sysinfo::battery();
    let (ram_used, ram) = procs::memory();
    Info {
        laptop: bat.is_some(),
        cpu: cpu_name(),
        cores: std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1),
        ram,
        ram_used,
        gpus: gpu_names(),
        disk: crate::optimize::disk_c(),
        plugged: bat.as_ref().map(|b| b.plugged).unwrap_or(true),
        battery: bat.as_ref().map(|b| b.pct).unwrap_or(0),
        mode: get_mode().map(|g| mode_name(&g).to_string()).unwrap_or_default(),
    }
}

// ---------- recomendaciones ----------

#[derive(Clone, Copy, PartialEq)]
pub enum TipAct {
    None,
    Optimize,
    Activity,
    CablePower,
    Balanced,
    Light,
}

pub struct Tip {
    pub title: String,
    pub desc: String,
    pub act: TipAct,
}

impl TipAct {
    pub fn label(self) -> &'static str {
        match self {
            TipAct::None => "",
            TipAct::Optimize => "Optimizar…",
            TipAct::Activity => "Ver apps",
            TipAct::CablePower => "Activar",
            TipAct::Balanced => "Bajar a equilibrado",
            TipAct::Light => "Activar",
        }
    }
}

const GB: u64 = 1024 * 1024 * 1024;

fn tips(info: &Info) -> Vec<Tip> {
    let mut v = Vec::new();
    let tip = |t: &str, d: &str, a| Tip { title: t.into(), desc: d.into(), act: a };
    if info.laptop {
        if !util::setting("potencia_cargador", true) {
            v.push(tip("Más potencia con el cargador", "Cuando la conectes, Windows va a máximo rendimiento.", TipAct::CablePower));
        }
        if !info.plugged && info.mode == "Máximo rendimiento" {
            v.push(tip("Con batería en máximo rendimiento", "La batería se va a acabar mucho más rápido.", TipAct::Balanced));
        }
    }
    // programas que se quedan gastando memoria sin tener ventana
    let with_window: std::collections::HashSet<String> = crate::winlist::app_windows().into_iter().map(|w| w.exe).collect();
    let me = util::process_path(util::my_pid()).to_lowercase();
    let mut heavy: Vec<procs::Group> = procs::Sampler::new()
        .sample()
        .into_iter()
        .filter(|g| {
            let path = g.path.to_lowercase();
            let file = std::path::Path::new(&path).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
            g.mem > 400 * 1024 * 1024
                && !procs::is_critical(g)
                && !crate::gamemode::always_kept(&file)
                && !with_window.contains(&path)
                && path != me
                && !path.contains(r"\windows\")
                && file != "msmpeng.exe"
        })
        .collect();
    heavy.sort_by(|a, b| b.mem.cmp(&a.mem));
    for g in heavy.iter().take(2) {
        v.push(tip(&format!("{} gasta mucha memoria de fondo", g.name), "No tiene ninguna ventana abierta. Si no lo usas, ciérralo.", TipAct::Activity));
    }
    if info.ram > 0 && info.ram_used * 100 / info.ram >= 85 {
        v.push(tip("La memoria está casi llena", "Cierra las apps que no estés usando.", TipAct::Activity));
    }
    let startup = crate::optimize::startup_on_count();
    if startup >= 6 {
        v.push(tip(&format!("{} apps se abren solas al prender", startup), "Apagar las que no uses hace que arranque más rápido.", TipAct::Optimize));
    }
    if info.disk.1 > 0 && info.disk.0 * 100 / info.disk.1 < 10 {
        v.push(tip("Tu disco C está casi lleno", "Eso hace lenta la compu. Libera espacio.", TipAct::Optimize));
    }
    if crate::optimize::temp_size() > GB {
        v.push(tip("Hay basura de archivos temporales", "Archivos viejos que dejan las apps y ya no sirven.", TipAct::Optimize));
    }
    if info.ram <= 8 * GB && util::animations() {
        v.push(tip("Tu compu tiene poca memoria", "El Modo ligero apaga lo que más gasta de MacDock.", TipAct::Light));
    }
    if v.is_empty() {
        v.push(tip("Todo se ve bien", "No hay nada que esté haciendo lenta tu compu.", TipAct::None));
    }
    v.truncate(5);
    v
}

// ---------- se calcula aparte (para no trabar la ventana) ----------

pub struct Data {
    pub info: Info,
    pub tips: Vec<Tip>,
}

static DATA: Mutex<Option<(Instant, Data)>> = Mutex::new(None);
static BUSY: AtomicBool = AtomicBool::new(false);

/// la ventana de Ajustes recibe este aviso cuando hay datos nuevos
pub const WM_EQUIPO_READY: u32 = windows_sys::Win32::UI::WindowsAndMessaging::WM_APP + 50;

/// pide revisar la compu (si lo ultimo tiene mas de unos segundos); avisa a `hwnd` al terminar
pub fn request(hwnd: windows_sys::Win32::Foundation::HWND, force: bool) {
    let fresh = DATA.lock().ok().and_then(|d| d.as_ref().map(|(t, _)| t.elapsed() < Duration::from_secs(15))).unwrap_or(false);
    if (fresh && !force) || BUSY.swap(true, Ordering::SeqCst) {
        return;
    }
    let h = hwnd as usize;
    std::thread::spawn(move || {
        let info = read_info();
        let tips = tips(&info);
        if let Ok(mut d) = DATA.lock() {
            *d = Some((Instant::now(), Data { info, tips }));
        }
        BUSY.store(false, Ordering::SeqCst);
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(h as _, WM_EQUIPO_READY, 0, 0) };
    });
}

/// lee lo ultimo calculado (None si todavia no hay)
pub fn with_data<R>(f: impl FnOnce(&Data) -> R) -> Option<R> {
    DATA.lock().ok().and_then(|d| d.as_ref().map(|(_, x)| f(x)))
}

pub fn fmt_gb(b: u64) -> String {
    let gb = b as f64 / GB as f64;
    if gb >= 10.0 { format!("{:.0} GB", gb) } else { format!("{:.1} GB", gb) }
}
