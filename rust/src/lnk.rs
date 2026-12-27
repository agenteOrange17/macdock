// Leer a que programa apunta un acceso directo (.lnk) sin usar COM:
// se lee el formato del archivo directamente (solo la parte "LinkInfo", que guarda la ruta local).

pub fn target(path: &std::path::Path) -> String {
    match std::fs::read(path) {
        Ok(b) => parse(&b).unwrap_or_default(),
        Err(_) => String::new(),
    }
}

fn u16_at(b: &[u8], i: usize) -> Option<usize> {
    b.get(i..i + 2).map(|s| u16::from_le_bytes([s[0], s[1]]) as usize)
}
fn u32_at(b: &[u8], i: usize) -> Option<usize> {
    b.get(i..i + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]) as usize)
}

fn parse(b: &[u8]) -> Option<String> {
    if b.len() < 0x4C || u32_at(b, 0)? != 0x4C {
        return None;
    }
    let flags = u32_at(b, 0x14)?;
    let mut pos = 0x4C;
    if flags & 0x1 != 0 {
        // HasLinkTargetIDList: se salta
        pos += 2 + u16_at(b, pos)?;
    }
    if flags & 0x2 == 0 {
        return None; // sin LinkInfo (p. ej. apps de la Tienda): no hay ruta de programa
    }
    let li = pos;
    let header = u32_at(b, li + 4)?;
    let li_flags = u32_at(b, li + 8)?;
    if li_flags & 0x1 == 0 {
        return None; // no es ruta local
    }
    // ruta en Unicode si el encabezado es largo; si no, en ANSI
    if header >= 0x24 {
        let off = u32_at(b, li + 0x1C)?;
        if off > 0 {
            let start = li + off;
            let mut chars = Vec::new();
            let mut i = start;
            while let Some(c) = u16_at(b, i) {
                if c == 0 {
                    break;
                }
                chars.push(c as u16);
                i += 2;
            }
            return Some(String::from_utf16_lossy(&chars));
        }
    }
    let off = u32_at(b, li + 0x10)?;
    let start = li + off;
    let end = b[start..].iter().position(|&c| c == 0)? + start;
    Some(b[start..end].iter().map(|&c| c as char).collect())
}
