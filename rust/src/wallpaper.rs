// Fondos de pantalla: elegir una imagen, o un fondo que cambia con la hora del dia
// (amanecer, dia, atardecer y noche), como el del MacDock clasico. Usa sus mismos archivos:
// las imagenes que el clasico ya genero (Imagenes\MacDock) y tu lista de "Mis imagenes" (mis-fondos.txt).

use std::path::PathBuf;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::UI::Controls::Dialogs::{GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_PATHMUSTEXIST, OPENFILENAMEW};
use windows_sys::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, SPI_SETDESKWALLPAPER};

use crate::ui::{self, MenuItem};
use crate::util;

const PERIODS: [&str; 4] = ["amanecer", "dia", "atardecer", "noche"];
const PERIOD_NAMES: [&str; 4] = ["el amanecer", "el día", "el atardecer", "la noche"];

fn pic_dir() -> PathBuf {
    let base = util::reg_get_string(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Shell Folders", "My Pictures")
        .unwrap_or_else(|| std::env::var("USERPROFILE").map(|u| format!(r"{}\Pictures", u)).unwrap_or_default());
    PathBuf::from(base).join("MacDock")
}

fn mine_file() -> PathBuf {
    util::data_dir().join("mis-fondos.txt")
}

fn period_now() -> usize {
    unsafe {
        let mut t: windows_sys::Win32::Foundation::SYSTEMTIME = std::mem::zeroed();
        GetLocalTime(&mut t);
        let m = t.wHour as u32 * 60 + t.wMinute as u32;
        // mismas horas que el clasico
        if m < 6 * 60 { 3 } else if m < 9 * 60 { 0 } else if m < 17 * 60 { 1 } else if m < 19 * 60 + 30 { 2 } else { 3 }
    }
}

fn mine() -> Vec<(String, String)> {
    std::fs::read_to_string(mine_file())
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_once('=').map(|(k, v)| (k.to_string(), v.to_string())))
        .filter(|(k, v)| PERIODS.contains(&k.as_str()) && !v.is_empty())
        .collect()
}

fn set_mine(period: &str, path: &str) {
    let mut lines: Vec<String> = std::fs::read_to_string(mine_file()).unwrap_or_else(|_| "pixel=1".into()).lines().filter(|l| !l.starts_with(&format!("{}=", period))).map(String::from).collect();
    lines.push(format!("{}={}", period, path));
    let _ = std::fs::create_dir_all(util::data_dir());
    let _ = std::fs::write(mine_file(), lines.join("\r\n") + "\r\n");
}

/// la imagen para ese momento del dia (tuya si elegiste una; si no, la que genero el clasico)
fn image_for(p: usize) -> Option<String> {
    let mine = mine();
    let order: [usize; 4] = match p {
        3 => [3, 2, 0, 1],
        2 => [2, 3, 1, 0],
        0 => [0, 1, 2, 3],
        _ => [1, 0, 2, 3],
    };
    for i in order {
        if let Some((_, v)) = mine.iter().find(|(k, _)| k == PERIODS[i]) {
            if std::path::Path::new(v).exists() {
                return Some(v.clone());
            }
        }
    }
    let f = pic_dir().join(format!("{}.png", PERIODS[p]));
    if f.exists() { Some(f.to_string_lossy().into_owned()) } else { None }
}

fn current() -> String {
    util::reg_get_string(r"Control Panel\Desktop", "WallPaper").unwrap_or_default()
}

pub fn set_wallpaper(path: &str) {
    util::reg_set_string(r"Control Panel\Desktop", "WallpaperStyle", "10"); // rellenar la pantalla
    util::reg_set_string(r"Control Panel\Desktop", "TileWallpaper", "0");
    let p = path.to_string();
    // avisarle a Windows puede tardar un poco: en otro hilo
    std::thread::spawn(move || unsafe {
        let w = util::wide(&p);
        SystemParametersInfoW(SPI_SETDESKWALLPAPER, 0, w.as_ptr() as *mut _, SPIF_UPDATEINIFILE | SPIF_SENDCHANGE);
    });
}

fn dynamic_on() -> bool {
    // si no lo has tocado: prendido si ya usabas el fondo que cambia del clasico
    let default = current().to_lowercase().starts_with(&pic_dir().to_string_lossy().to_lowercase()) && pic_dir().exists();
    util::setting("fondo_dinamico", default)
}

/// cada minuto (lo llama la barra de arriba): ¿toca cambiar el fondo por la hora?
pub fn tick() {
    if !dynamic_on() {
        return;
    }
    if let Some(img) = image_for(period_now()) {
        if !img.eq_ignore_ascii_case(&current()) {
            set_wallpaper(&img);
        }
    }
}

fn pick_image(owner: HWND) -> Option<String> {
    unsafe {
        let mut buf = vec![0u16; 1024];
        let filter: Vec<u16> = "Imágenes\0*.jpg;*.jpeg;*.png;*.bmp;*.webp;*.jfif\0Todos los archivos\0*.*\0\0".encode_utf16().collect();
        let title = util::wide("Elige una imagen para el fondo");
        let mut ofn: OPENFILENAMEW = std::mem::zeroed();
        ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
        ofn.hwndOwner = owner;
        ofn.lpstrFilter = filter.as_ptr();
        ofn.lpstrFile = buf.as_mut_ptr();
        ofn.nMaxFile = buf.len() as u32;
        ofn.lpstrTitle = title.as_ptr();
        ofn.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST;
        if GetOpenFileNameW(&mut ofn) == 0 {
            return None;
        }
        Some(util::from_wide(&buf))
    }
}

pub fn menu(owner: HWND, x: i32, y: i32) {
    use MenuItem::*;
    let dynamic = dynamic_on();
    let p = period_now();
    let mut labels: Vec<String> = Vec::new();
    for (i, n) in PERIOD_NAMES.iter().enumerate() {
        let has = mine().iter().any(|(k, _)| k == PERIODS[i]);
        labels.push(format!("Imagen para {}…{}", n, if has { "  ✓" } else { "" }));
    }
    let mut items = vec![
        Item(1, "Elegir una imagen…"),
        Sep,
        Checked(2, "Que cambie con la hora del día", dynamic),
    ];
    for (i, l) in labels.iter().enumerate() {
        items.push(Item(10 + i, l));
    }
    items.push(Disabled(match p { 0 => "Ahora: amanecer", 1 => "Ahora: día", 2 => "Ahora: atardecer", _ => "Ahora: noche" }));
    items.push(Sep);
    items.push(Item(3, "Más opciones de Windows…"));
    match ui::popup(owner, &items, x, y, false) {
        1 => {
            if let Some(f) = pick_image(owner) {
                util::set_setting("fondo_dinamico", false);
                set_wallpaper(&f);
            }
        }
        2 => {
            util::set_setting("fondo_dinamico", !dynamic);
            if !dynamic {
                if image_for(p).is_none() {
                    ui::confirm(owner, "Para que el fondo cambie con la hora, elige al menos una imagen\n(en \"Imagen para el día…\" y las demás).\n\n¿Entendido?");
                }
                tick();
            }
        }
        3 => ui::open("ms-settings:personalization-background"),
        id @ 10..=13 => {
            if let Some(f) = pick_image(owner) {
                set_mine(PERIODS[id - 10], &f);
                util::set_setting("fondo_dinamico", true);
                tick();
            }
        }
        _ => {}
    }
}
