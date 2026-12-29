// Que esta sonando, con la funcion oficial de Windows (la misma que usa el control de volumen de Windows):
// funciona con cualquier app que avise que esta reproduciendo (Spotify, Apple Music, YouTube y YouTube Music
// en el navegador, VLC...) y trae la portada. Se pregunta en otro hilo y se guarda la respuesta, asi que
// pedirla nunca traba la pantalla. Si Windows no la tiene, se usa el titulo de la ventana como antes.

use std::ffi::c_void;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use tiny_skia::Pixmap;
use windows_sys::core::GUID;

use crate::util;

#[derive(Clone)]
pub struct NowPlaying {
    pub title: String,
    pub artist: String,
    pub app: String,
    pub playing: bool,
    pub cover: Option<Pixmap>,
}

struct Cache {
    value: Option<NowPlaying>,
    at: Option<Instant>,
    busy: bool,
    cover_key: String,
}

static CACHE: Mutex<Cache> = Mutex::new(Cache { value: None, at: None, busy: false, cover_key: String::new() });

/// lo ultimo que se sabe (al instante); si ya es viejo, se vuelve a preguntar en otro hilo
pub fn current() -> Option<NowPlaying> {
    let (value, stale) = {
        let Ok(mut c) = CACHE.lock() else { return None };
        let stale = !c.busy && c.at.map(|t| t.elapsed() > Duration::from_millis(1500)).unwrap_or(true);
        if stale {
            c.busy = true;
        }
        (c.value.clone(), stale)
    };
    if stale {
        std::thread::spawn(|| {
            let known = CACHE.lock().map(|c| c.cover_key.clone()).unwrap_or_default();
            // apagado en Ajustes: solo por el titulo de la ventana (Spotify y YouTube), sin portada
            let got = if util::setting("musica_windows", true) { unsafe { query(&known) } } else { None };
            if let Ok(mut c) = CACHE.lock() {
                match got {
                    Some((mut np, key)) => {
                        if key == c.cover_key && np.cover.is_none() {
                            // misma cancion: se queda la portada que ya habia
                            np.cover = c.value.as_ref().and_then(|v| v.cover.clone());
                        }
                        c.cover_key = key;
                        c.value = Some(np);
                    }
                    None => {
                        c.value = crate::sysctl::now_playing().map(|n| NowPlaying { title: n.title, artist: n.artist, app: n.app, playing: true, cover: None });
                        c.cover_key.clear();
                    }
                }
                c.at = Some(Instant::now());
                c.busy = false;
            }
        });
    }
    value
}

// ---------- WinRT a mano (funciones de combase/shcore cargadas al usarse) ----------

type Hstring = *mut c_void;

struct Rt {
    create: unsafe extern "system" fn(*const u16, u32, *mut Hstring) -> i32,
    delete: unsafe extern "system" fn(Hstring) -> i32,
    raw: unsafe extern "system" fn(Hstring, *mut u32) -> *const u16,
    factory: unsafe extern "system" fn(Hstring, *const GUID, *mut *mut c_void) -> i32,
    stream: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32,
}

unsafe fn load_rt() -> Option<Rt> {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    let combase = LoadLibraryW(util::wide("combase.dll").as_ptr());
    let shcore = LoadLibraryW(util::wide("shcore.dll").as_ptr());
    if combase.is_null() || shcore.is_null() {
        return None;
    }
    let f = |m, n: &[u8]| GetProcAddress(m, n.as_ptr());
    Some(Rt {
        create: std::mem::transmute(f(combase, b"WindowsCreateString\0")?),
        delete: std::mem::transmute(f(combase, b"WindowsDeleteString\0")?),
        raw: std::mem::transmute(f(combase, b"WindowsGetStringRawBuffer\0")?),
        factory: std::mem::transmute(f(combase, b"RoGetActivationFactory\0")?),
        stream: std::mem::transmute(f(shcore, b"CreateStreamOverRandomAccessStream\0")?),
    })
}

unsafe fn vfn(obj: *mut c_void, idx: usize) -> usize {
    *(*(obj as *const *const usize)).add(idx)
}
unsafe fn release(obj: *mut c_void) {
    if !obj.is_null() {
        let f: unsafe extern "system" fn(*mut c_void) -> u32 = std::mem::transmute(vfn(obj, 2));
        f(obj);
    }
}
unsafe fn call_out(obj: *mut c_void, idx: usize) -> *mut c_void {
    let f: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32 = std::mem::transmute(vfn(obj, idx));
    let mut out: *mut c_void = std::ptr::null_mut();
    if f(obj, &mut out) != 0 {
        return std::ptr::null_mut();
    }
    out
}
unsafe fn qi(obj: *mut c_void, iid: &GUID) -> *mut c_void {
    let f: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32 = std::mem::transmute(vfn(obj, 0));
    let mut out: *mut c_void = std::ptr::null_mut();
    if f(obj, iid, &mut out) != 0 {
        return std::ptr::null_mut();
    }
    out
}
unsafe fn hstr(rt: &Rt, obj: *mut c_void, idx: usize) -> String {
    let f: unsafe extern "system" fn(*mut c_void, *mut Hstring) -> i32 = std::mem::transmute(vfn(obj, idx));
    let mut h: Hstring = std::ptr::null_mut();
    if f(obj, &mut h) != 0 || h.is_null() {
        return String::new();
    }
    let mut n = 0u32;
    let p = (rt.raw)(h, &mut n);
    let s = if p.is_null() { String::new() } else { String::from_utf16_lossy(std::slice::from_raw_parts(p, n as usize)) };
    (rt.delete)(h);
    s
}

const IID_ASYNCINFO: GUID = GUID { data1: 0x00000036, data2: 0, data3: 0, data4: [0xc0, 0, 0, 0, 0, 0, 0, 0x46] };
const IID_STATICS: GUID = GUID { data1: 0x2050c4ee, data2: 0x11a0, data3: 0x57de, data4: [0xae, 0xd7, 0xc9, 0x7c, 0x70, 0x33, 0x82, 0x45] };
const IID_ISTREAM: GUID = GUID { data1: 0x0000000c, data2: 0, data3: 0, data4: [0xc0, 0, 0, 0, 0, 0, 0, 0x46] };

/// espera a que termine una operacion de Windows (como mucho 2 segundos) y da su resultado
unsafe fn await_op(op: *mut c_void) -> *mut c_void {
    if op.is_null() {
        return std::ptr::null_mut();
    }
    let info = qi(op, &IID_ASYNCINFO);
    if info.is_null() {
        release(op);
        return std::ptr::null_mut();
    }
    let status: unsafe extern "system" fn(*mut c_void, *mut i32) -> i32 = std::mem::transmute(vfn(info, 7));
    let start = Instant::now();
    let mut st = 0i32;
    loop {
        if status(info, &mut st) != 0 || st != 0 || start.elapsed() > Duration::from_secs(2) {
            break;
        }
        std::thread::sleep(Duration::from_millis(8));
    }
    release(info);
    let out = if st == 1 { call_out(op, 8) } else { std::ptr::null_mut() }; // 1 = completada; GetResults
    release(op);
    out
}

unsafe fn query(known_cover: &str) -> Option<(NowPlaying, String)> {
    use windows_sys::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
    CoInitializeEx(std::ptr::null(), COINIT_MULTITHREADED as u32);
    let r = query_inner(known_cover);
    CoUninitialize();
    r
}

unsafe fn query_inner(known_cover: &str) -> Option<(NowPlaying, String)> {
    let rt = load_rt()?;
    let name: Vec<u16> = "Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager".encode_utf16().collect();
    let mut hs: Hstring = std::ptr::null_mut();
    if (rt.create)(name.as_ptr(), name.len() as u32, &mut hs) != 0 {
        return None;
    }
    let mut statics: *mut c_void = std::ptr::null_mut();
    let hr = (rt.factory)(hs, &IID_STATICS, &mut statics);
    (rt.delete)(hs);
    if hr != 0 || statics.is_null() {
        return None;
    }
    let mgr = await_op(call_out(statics, 6)); // RequestAsync
    release(statics);
    if mgr.is_null() {
        return None;
    }
    let session = call_out(mgr, 6); // GetCurrentSession
    release(mgr);
    if session.is_null() {
        return None; // no suena nada
    }
    let app_id = hstr(&rt, session, 6);
    let mut playing = true;
    let pinfo = call_out(session, 9); // GetPlaybackInfo
    if !pinfo.is_null() {
        let f: unsafe extern "system" fn(*mut c_void, *mut i32) -> i32 = std::mem::transmute(vfn(pinfo, 7));
        let mut s = 0i32;
        if f(pinfo, &mut s) == 0 {
            playing = s == 4; // 4 = reproduciendo
        }
        release(pinfo);
    }
    let props = await_op(call_out(session, 7)); // TryGetMediaPropertiesAsync
    release(session);
    if props.is_null() {
        return None;
    }
    let title = hstr(&rt, props, 6);
    let mut artist = hstr(&rt, props, 9);
    if artist.is_empty() {
        artist = hstr(&rt, props, 8);
    }
    if title.is_empty() {
        release(props);
        return None;
    }
    let key = format!("{}|{}|{}", app_id, title, artist);
    // la portada solo se lee cuando cambia la cancion
    let cover = if key != known_cover {
        let tref = call_out(props, 15);
        let px = if tref.is_null() { None } else { read_cover(&rt, tref) };
        release(tref);
        px
    } else {
        None
    };
    release(props);
    Some((NowPlaying { title, artist, app: app_name(&app_id), playing, cover }, key))
}

/// nombre bonito de la app que suena
fn app_name(id: &str) -> String {
    let low = id.to_lowercase();
    for (k, n) in [("spotify", "Spotify"), ("chrome", "Chrome"), ("msedge", "Edge"), ("brave", "Brave"), ("firefox", "Firefox"), ("opera", "Opera"), ("vlc", "VLC"), ("applemusic", "Apple Music"), ("zunemusic", "Reproductor multimedia"), ("youtube", "YouTube Music")] {
        if low.contains(k) {
            return n.to_string();
        }
    }
    let base = id.rsplit(['\\', '!']).next().unwrap_or(id);
    base.trim_end_matches(".exe").to_string()
}

unsafe fn read_cover(rt: &Rt, tref: *mut c_void) -> Option<Pixmap> {
    let stream = await_op(call_out(tref, 6)); // OpenReadAsync
    if stream.is_null() {
        return None;
    }
    let mut istream: *mut c_void = std::ptr::null_mut();
    let hr = (rt.stream)(stream, &IID_ISTREAM, &mut istream);
    release(stream);
    if hr != 0 || istream.is_null() {
        return None;
    }
    let px = decode(istream);
    release(istream);
    px
}

/// lee la imagen (JPEG o PNG) con el decodificador de Windows y la deja chica (para no gastar memoria)
unsafe fn decode(istream: *mut c_void) -> Option<Pixmap> {
    use windows_sys::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
    const CLSID_WIC: GUID = GUID { data1: 0xcacaf262, data2: 0x9370, data3: 0x4615, data4: [0xa1, 0x3b, 0x9f, 0x55, 0x39, 0xda, 0x4c, 0x0a] };
    const IID_WIC: GUID = GUID { data1: 0xec5ec8a9, data2: 0xc395, data3: 0x4314, data4: [0x9c, 0x77, 0x54, 0xd7, 0xa9, 0x35, 0xff, 0x70] };
    const PBGRA: GUID = GUID { data1: 0x6fddc324, data2: 0x4e03, data3: 0x4bfe, data4: [0xb1, 0x85, 0x3d, 0x77, 0x76, 0x8d, 0xc9, 0x10] };
    let mut fac: *mut c_void = std::ptr::null_mut();
    if CoCreateInstance(&CLSID_WIC, std::ptr::null_mut(), CLSCTX_INPROC_SERVER, &IID_WIC, &mut fac) != 0 || fac.is_null() {
        return None;
    }
    let mut out = None;
    let from_stream: unsafe extern "system" fn(*mut c_void, *mut c_void, *const GUID, i32, *mut *mut c_void) -> i32 = std::mem::transmute(vfn(fac, 4));
    let mut dec: *mut c_void = std::ptr::null_mut();
    if from_stream(fac, istream, std::ptr::null(), 0, &mut dec) == 0 && !dec.is_null() {
        let get_frame: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32 = std::mem::transmute(vfn(dec, 13));
        let mut frame: *mut c_void = std::ptr::null_mut();
        if get_frame(dec, 0, &mut frame) == 0 && !frame.is_null() {
            let conv = call_out(fac, 10); // CreateFormatConverter
            if !conv.is_null() {
                let init: unsafe extern "system" fn(*mut c_void, *mut c_void, *const GUID, i32, *mut c_void, f64, i32) -> i32 = std::mem::transmute(vfn(conv, 8));
                if init(conv, frame, &PBGRA, 0, std::ptr::null_mut(), 0.0, 0) == 0 {
                    let size: unsafe extern "system" fn(*mut c_void, *mut u32, *mut u32) -> i32 = std::mem::transmute(vfn(conv, 3));
                    let (mut w, mut h) = (0u32, 0u32);
                    if size(conv, &mut w, &mut h) == 0 && w > 0 && h > 0 && w <= 4096 && h <= 4096 {
                        let mut buf = vec![0u8; (w * h * 4) as usize];
                        let copy: unsafe extern "system" fn(*mut c_void, *const c_void, u32, u32, *mut u8) -> i32 = std::mem::transmute(vfn(conv, 7));
                        if copy(conv, std::ptr::null(), w * 4, buf.len() as u32, buf.as_mut_ptr()) == 0 {
                            for p in buf.chunks_exact_mut(4) {
                                p.swap(0, 2); // BGRA -> RGBA (ya viene premultiplicado)
                            }
                            out = Pixmap::from_vec(buf, tiny_skia::IntSize::from_wh(w, h)?).map(|px| shrink(&px, 160));
                        }
                    }
                }
                release(conv);
            }
            release(frame);
        }
        release(dec);
    }
    release(fac);
    out
}

fn shrink(px: &Pixmap, max: u32) -> Pixmap {
    let (w, h) = (px.width(), px.height());
    if w <= max && h <= max {
        return px.clone();
    }
    let k = max as f32 / w.max(h) as f32;
    let (nw, nh) = (((w as f32 * k).round() as u32).max(1), ((h as f32 * k).round() as u32).max(1));
    let Some(mut out) = Pixmap::new(nw, nh) else { return px.clone() };
    let paint = tiny_skia::PixmapPaint { quality: tiny_skia::FilterQuality::Bicubic, ..Default::default() };
    out.draw_pixmap(0, 0, px.as_ref(), &paint, tiny_skia::Transform::from_scale(k, k), None);
    out
}
