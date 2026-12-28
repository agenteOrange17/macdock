// Letras con orillas suaves, usando las fuentes que ya trae Windows (Segoe UI y la de iconos).
// Se cargan solo la primera vez que hacen falta, y cada letra dibujada se guarda para no volver a calcularla.

use std::cell::RefCell;
use std::collections::HashMap;

use fontdue::{Font, FontSettings, Metrics};
use tiny_skia::Pixmap;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Face {
    Regular,
    Semibold,
    Icons, // Segoe Fluent Icons (Windows 11) o Segoe MDL2 Assets (Windows 10)
}

struct Fonts {
    faces: HashMap<Face, Option<Font>>,
    glyphs: HashMap<(Face, char, u32), (Metrics, Vec<u8>)>,
}

thread_local! {
    static FONTS: RefCell<Fonts> = RefCell::new(Fonts { faces: HashMap::new(), glyphs: HashMap::new() });
}

fn fonts_dir() -> std::path::PathBuf {
    let win = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into());
    std::path::Path::new(&win).join("Fonts")
}

fn load(face: Face) -> Option<Font> {
    let names: &[&str] = match face {
        Face::Regular => &["segoeui.ttf", "arial.ttf"],
        Face::Semibold => &["seguisb.ttf", "segoeuib.ttf", "segoeui.ttf"],
        Face::Icons => &["SegoeIcons.ttf", "segmdl2.ttf"],
    };
    // la fuente Inter que instala el MacDock clasico (si esta), para que se vea igual que antes
    let local = std::env::var("LOCALAPPDATA").map(std::path::PathBuf::from).ok();
    let mut paths: Vec<std::path::PathBuf> = Vec::new();
    if let Some(l) = &local {
        let inter = match face {
            Face::Regular => Some("Inter-Regular.ttf"),
            Face::Semibold => Some("Inter-SemiBold.ttf"),
            Face::Icons => None,
        };
        if let Some(n) = inter {
            paths.push(l.join("MacDock").join(n));
            paths.push(l.join("Microsoft").join("Windows").join("Fonts").join(n));
        }
    }
    for n in names {
        paths.push(fonts_dir().join(n));
    }
    for p in paths {
        if let Ok(bytes) = std::fs::read(&p) {
            if let Ok(f) = Font::from_bytes(bytes, FontSettings::default()) {
                return Some(f);
            }
        }
    }
    None
}

fn with_glyph<R>(face: Face, ch: char, px: f32, f: impl FnOnce(&Metrics, &[u8]) -> R) -> Option<R> {
    FONTS.with(|cell| {
        let mut fs = cell.borrow_mut();
        let key = (face, ch, (px * 4.0) as u32);
        if !fs.glyphs.contains_key(&key) {
            if !fs.faces.contains_key(&face) {
                let loaded = load(face);
                fs.faces.insert(face, loaded);
            }
            let font = fs.faces.get(&face)?.as_ref()?;
            // si la fuente no tiene esa letra (emoji, otros idiomas), se usa la normal
            let g = if font.lookup_glyph_index(ch) == 0 && face != Face::Regular {
                None
            } else {
                Some(font.rasterize(ch, px))
            };
            let g = match g {
                Some(g) => g,
                None => {
                    if !fs.faces.contains_key(&Face::Regular) {
                        let loaded = load(Face::Regular);
                        fs.faces.insert(Face::Regular, loaded);
                    }
                    fs.faces.get(&Face::Regular)?.as_ref()?.rasterize(ch, px)
                }
            };
            // no juntar memoria sin fin (titulos de ventanas cambian mucho)
            if fs.glyphs.len() > 3000 {
                fs.glyphs.clear();
            }
            fs.glyphs.insert(key, g);
        }
        let (m, bmp) = fs.glyphs.get(&key)?;
        Some(f(m, bmp))
    })
}

pub fn measure(face: Face, text: &str, px: f32) -> f32 {
    text.chars().map(|c| with_glyph(face, c, px, |m, _| m.advance_width).unwrap_or(0.0)).sum()
}

/// alto de las mayusculas (para centrar el texto a lo alto)
pub fn cap_height(px: f32) -> f32 {
    px * 0.70
}

/// recorta con "…" para que quepa en `max` pixeles
pub fn ellipsize(face: Face, text: &str, px: f32, max: f32) -> String {
    if measure(face, text, px) <= max {
        return text.to_string();
    }
    let dots = measure(face, "…", px);
    let mut out = String::new();
    let mut w = 0.0;
    for c in text.chars() {
        let cw = measure(face, &c.to_string(), px);
        if w + cw + dots > max {
            break;
        }
        w += cw;
        out.push(c);
    }
    out.push('…');
    out
}

/// dibuja `text` con la linea base en `baseline`; devuelve el ancho
pub fn draw(pm: &mut Pixmap, face: Face, text: &str, x: f32, baseline: f32, px: f32, rgba: [u8; 4]) -> f32 {
    let (pw, ph) = (pm.width() as i32, pm.height() as i32);
    let data = pm.data_mut();
    let mut pen = x;
    for c in text.chars() {
        let adv = with_glyph(face, c, px, |m, cov| {
            let gx = (pen + m.xmin as f32).round() as i32;
            let gy = (baseline - m.height as f32 - m.ymin as f32).round() as i32;
            for row in 0..m.height as i32 {
                let y = gy + row;
                if y < 0 || y >= ph {
                    continue;
                }
                for col in 0..m.width as i32 {
                    let xx = gx + col;
                    if xx < 0 || xx >= pw {
                        continue;
                    }
                    let a = cov[(row * m.width as i32 + col) as usize] as u32 * rgba[3] as u32 / 255;
                    if a == 0 {
                        continue;
                    }
                    let i = ((y * pw + xx) * 4) as usize;
                    // mezcla "encima" con colores premultiplicados
                    let inv = 255 - a;
                    for k in 0..3 {
                        data[i + k] = ((rgba[k] as u32 * a + data[i + k] as u32 * inv) / 255) as u8;
                    }
                    data[i + 3] = (a + data[i + 3] as u32 * inv / 255) as u8;
                }
            }
            m.advance_width
        })
        .unwrap_or(0.0);
        pen += adv;
    }
    pen - x
}

/// dibuja centrado a lo alto dentro de una franja (top..top+h)
pub fn draw_mid(pm: &mut Pixmap, face: Face, text: &str, x: f32, top: f32, h: f32, px: f32, rgba: [u8; 4]) -> f32 {
    let baseline = top + h / 2.0 + cap_height(px) / 2.0;
    draw(pm, face, text, x, baseline, px, rgba)
}

/// dibuja una letra (o icono) centrada en (cx, cy), usando su tamaño real
pub fn draw_centered(pm: &mut Pixmap, face: Face, ch: char, cx: f32, cy: f32, px: f32, rgba: [u8; 4]) {
    let Some((w, h, xmin, ymin)) = with_glyph(face, ch, px, |m, _| (m.width as f32, m.height as f32, m.xmin as f32, m.ymin as f32)) else { return };
    // draw() pone la esquina de la letra en pen + xmin, y la parte de abajo en baseline - ymin
    let x = cx - w / 2.0 - xmin;
    let baseline = cy + h / 2.0 + ymin;
    draw(pm, face, &ch.to_string(), x, baseline, px, rgba);
}

