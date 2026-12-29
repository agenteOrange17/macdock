// Ajustes de MacDock: una ventana como "Configuracion del Sistema" de Mac, con secciones a la izquierda
// e interruptores a la derecha, en vez de menus largos. Cada interruptor usa el mismo ajuste que el menu.

use std::cell::RefCell;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::macwin::{self, R};
use crate::render::{self, Surface};
use crate::text::{self, Face};
use crate::{ui, util};

#[derive(Clone, Copy)]
enum Act {
    /// opcion del dock: (id para apply_option, clave, valor de entrada)
    Opt(usize, &'static str, bool),
    /// ajuste simple (solo se guarda): (clave, valor de entrada)
    Flag(&'static str, bool),
    HideIcons,
    Animations,
    DarkNow,
    GameMode,
    MacButtons,
    Autostart,
    Light,
    DblClick,
    AltTab(&'static str, bool),
}

#[derive(Clone, Copy)]
enum Btn {
    MacApps,
    Wallpaper,
    Widgets,
    Turbo,
    MyGames,
    Optimize,
    Services,
    Activity,
    Spotlight,
    Launchpad,
    Finder,
    Focus,
    Clock,
    Classic,
    Quit,
}

enum RowK {
    Toggle(&'static str, &'static str, Act),
    Sizes,
    Buttons(&'static [(&'static str, Btn)]),
}

struct Section {
    name: &'static str,
    glyph: char,
    rows: &'static [RowK],
}

const SECTIONS: &[Section] = &[
    Section {
        name: "Dock",
        glyph: '\u{E8A9}',
        rows: &[
            RowK::Sizes,
            RowK::Toggle("Efecto lupa", "Los iconos crecen al pasar el mouse.", Act::Opt(5, "lupa", true)),
            RowK::Toggle("Vistas previas de ventanas", "Miniaturas de sus ventanas al dejar el mouse sobre una app.", Act::Flag("vistas_previas", false)),
            RowK::Toggle("Ocultar cuando una ventana lo tape", "Aparece al llevar el mouse abajo.", Act::Opt(6, "ocultar_dock", true)),
            RowK::Toggle("Reservar espacio", "Las ventanas no se meten debajo del dock.", Act::Opt(7, "reservar_espacio", false)),
            RowK::Toggle("Pila de Descargas", "Tus descargas recientes junto a la papelera.", Act::Opt(8, "pila_descargas", true)),
            RowK::Toggle("Apps fijadas en la barra de Windows", "Lo que fijes ahí aparece solo en el dock.", Act::Flag("importar_barra", true)),
            RowK::Toggle("Con dos pantallas, seguir al mouse", "El dock pasa a la pantalla donde llevas el mouse abajo.", Act::Opt(13, "dock_sigue_mouse", true)),
        ],
    },
    Section {
        name: "Escritorio",
        glyph: '\u{E7F4}',
        rows: &[
            RowK::Toggle("Pila de Escritorio", "Los archivos de tu escritorio, agrupados por fecha.", Act::Opt(18, "pila_escritorio", false)),
            RowK::Toggle("Ocultar iconos del escritorio", "El escritorio limpio, como en Mac.", Act::HideIcons),
            RowK::Toggle("Menú de Mac con clic derecho", "Cuando los iconos están ocultos.", Act::Opt(15, "menu_escritorio", true)),
            RowK::Toggle("Esquinas activas", "Arriba a la izquierda: tus ventanas. Abajo a la izquierda: el escritorio.", Act::Opt(9, "esquinas", false)),
            RowK::Toggle("Widgets alineados", "Al moverlos se acomodan a una cuadrícula.", Act::Flag("widgets_alinear", true)),
            RowK::Buttons(&[("Fondo de pantalla…", Btn::Wallpaper), ("Widgets…", Btn::Widgets)]),
        ],
    },
    Section {
        name: "Apariencia",
        glyph: '\u{E790}',
        rows: &[
            RowK::Toggle("Modo ligero", "Para gastar lo mínimo: apaga lupa, animaciones, widgets y botones de Mac.", Act::Light),
            RowK::Toggle("Modo oscuro", "Windows y MacDock en oscuro.", Act::DarkNow),
            RowK::Toggle("Claro de día, oscuro de noche", "Cambia solo con la hora.", Act::Opt(10, "tema_auto", false)),
            RowK::Toggle("Animaciones suaves", "Lupa, dock y Launchpad con movimiento suave.", Act::Animations),
            RowK::Toggle("Rebote al abrir una app", "El icono salta hasta que sale la ventana.", Act::Flag("rebote", false)),
            RowK::Toggle("Minimizar con animación", "La ventana se encoge y cae hacia el dock.", Act::Flag("animacion_minimizar", false)),
        ],
    },
    Section {
        name: "Ventanas",
        glyph: '\u{E737}',
        rows: &[
            RowK::Toggle("Botones de Mac en las ventanas", "Rojo, amarillo y verde arriba a la izquierda.", Act::MacButtons),
            RowK::Buttons(&[("Elegir apps con botones de Mac…", Btn::MacApps)]),
            RowK::Toggle("Doble clic en la barra para minimizar", "Como en Mac. Escucha el mouse mientras esté prendido.", Act::DblClick),
            RowK::Toggle("Alt+Tab estilo Mac", "Un icono por app; al soltar Alt, la app pasa al frente.", Act::AltTab("alt_tab_mac", true)),
            RowK::Toggle("Ctrl+Alt+Tab abre el de Windows", "Para cuando necesites ver ventana por ventana.", Act::AltTab("ctrl_alt_tab_windows", true)),
            RowK::Toggle("Finder se actualiza solo", "Ve los cambios de la carpeta sin recargar.", Act::Flag("finder_auto", true)),
            RowK::Toggle("Abrir Finder en vez del Explorador", "Al abrir carpetas desde el dock.", Act::Opt(14, "finder_en_vez_explorador", false)),
            RowK::Toggle("Apps en segundo plano en la barra de arriba", "Los iconos junto al reloj.", Act::Opt(11, "bandeja_en_barra", true)),
        ],
    },
    Section {
        name: "Juegos y rendimiento",
        glyph: '\u{E7FC}',
        rows: &[
            RowK::Toggle("Modo juego", "El juego primero; con cargador, alto rendimiento.", Act::GameMode),
            RowK::Buttons(&[("Turbo al jugar…", Btn::Turbo), ("Mis juegos…", Btn::MyGames), ("Servicios de Windows…", Btn::Services)]),
            RowK::Toggle("App Nap con batería", "Las apps que no usas gastan menos.", Act::Opt(12, "app_nap", true)),
            RowK::Toggle("Pantalla a 60 Hz con batería", "En laptop: ahorra mucha energía; con cargador, la máxima.", Act::Flag("pantalla_60hz_bateria", true)),
            RowK::Toggle("Avisarme si una app gasta mucho", "Si se queda gastando procesador un rato.", Act::Flag("avisos_apps", true)),
            RowK::Toggle("Limpiar temporales cada semana", "Borra la basura vieja que dejan las apps.", Act::Flag("limpieza_semanal", true)),
            RowK::Buttons(&[("Monitor de Actividad", Btn::Activity), ("Optimizar…", Btn::Optimize)]),
        ],
    },
    Section {
        name: "Apps de MacDock",
        glyph: '\u{E71D}',
        rows: &[
            RowK::Buttons(&[("Spotlight", Btn::Spotlight), ("Launchpad", Btn::Launchpad), ("Finder", Btn::Finder)]),
            RowK::Buttons(&[("Concentración", Btn::Focus), ("Reloj", Btn::Clock)]),
            RowK::Toggle("Archivos en Spotlight", "Busca también tus archivos y carpetas.", Act::Flag("spotlight_archivos", true)),
            RowK::Toggle("Launchpad con fondo desenfocado", "Tu fondo de pantalla borroso detrás de las apps.", Act::Flag("launchpad_desenfocado", true)),
            RowK::Toggle("Música con portada", "Lo que suena en cualquier app, con su portada.", Act::Flag("musica_windows", true)),
            RowK::Toggle("No molestar al concentrarte", "Silencia avisos mientras corre el Pomodoro.", Act::Flag("concentracion_no_molestar", true)),
        ],
    },
    Section {
        name: "General",
        glyph: '\u{E713}',
        rows: &[
            RowK::Toggle("Abrir al iniciar Windows", "En lugar del MacDock clásico.", Act::Autostart),
            RowK::Buttons(&[("Cambiar al MacDock clásico", Btn::Classic), ("Salir de MacDock", Btn::Quit)]),
        ],
    },
];

#[derive(Clone, Copy, PartialEq)]
enum Hit {
    Close,
    Section(usize),
    Row(usize),
    Size(usize),
    Button(Btn),
}

impl PartialEq for Btn {
    fn eq(&self, o: &Btn) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(o)
    }
}

struct St {
    hwnd: HWND,
    open: bool,
    section: usize,
    hits: Vec<(R, Hit)>,
    hover_close: bool,
    surface: Option<Surface>,
    pos: (i32, i32),
    d: f32,
}

thread_local! {
    static ST: RefCell<Option<St>> = const { RefCell::new(None) };
}

fn with<T>(f: impl FnOnce(&mut St) -> T) -> Option<T> {
    ST.with(|b| b.try_borrow_mut().ok().and_then(|mut b| b.as_mut().map(f)))
}

const W: f32 = 720.0;
const H: f32 = 620.0;
const SIDE: f32 = 200.0;

pub fn open() {
    let hwnd = match with(|s| s.hwnd) {
        Some(h) => h,
        None => {
            let h = ui::layered_window("MacDockRustSettings", proc_, true);
            macwin::not_topmost(h);
            ST.with(|b| {
                *b.borrow_mut() = Some(St { hwnd: h, open: false, section: 0, hits: Vec::new(), hover_close: false, surface: None, pos: (0, 0), d: 1.0 })
            });
            h
        }
    };
    let mon = ui::cursor_monitor().rcWork;
    let d = ui::dpi_of_monitor(&mon);
    with(|s| {
        if !s.open {
            s.d = d;
            s.pos = (mon.left + ((mon.right - mon.left) as f32 - W * d) as i32 / 2, mon.top + ((mon.bottom - mon.top) as f32 - H * d) as i32 / 2);
        }
        s.open = true;
    });
    draw();
    unsafe {
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        SetFocus(hwnd);
    }
}

fn close() {
    if let Some(h) = with(|s| {
        s.open = false;
        s.surface = None;
        s.hwnd
    }) {
        unsafe { ShowWindow(h, SW_HIDE) };
    }
}

fn is_on(a: Act) -> bool {
    match a {
        Act::Opt(_, k, def) | Act::Flag(k, def) => util::setting(k, def),
        Act::HideIcons => !crate::desktopmenu::icons_visible(),
        Act::Animations => util::animations(),
        Act::DarkNow => !util::light_theme(),
        Act::GameMode => util::setting("modo_juego", true),
        Act::MacButtons => crate::macbuttons::is_enabled(),
        Act::Autostart => crate::autostart_on(),
        Act::Light => light_file().exists(),
        Act::DblClick => crate::dblclick::enabled(),
        Act::AltTab(k, def) => util::setting(k, def),
    }
}

fn light_file() -> std::path::PathBuf {
    util::data_dir().join("rust-modo-ligero.txt")
}

/// modo ligero: apaga lo que mas gasta y guarda como estaba, para regresarlo tal cual al quitarlo
fn set_light(on: bool) {
    let dock = crate::dock_hwnd();
    if on {
        let widgets: Vec<&str> = crate::widgets::KINDS.iter().copied().filter(|k| crate::widgets::is_on(k)).collect();
        let saved = format!(
            "lupa={}\r\nrebote={}\r\nminimizar={}\r\nprevias={}\r\nanimaciones={}\r\nbotones_mac={}\r\nwidgets={}\r\n",
            util::setting("lupa", true) as u8,
            util::setting("rebote", false) as u8,
            util::setting("animacion_minimizar", false) as u8,
            util::setting("vistas_previas", false) as u8,
            util::animations() as u8,
            crate::macbuttons::is_enabled() as u8,
            widgets.join(",")
        );
        let _ = std::fs::write(light_file(), saved);
        if util::setting("lupa", true) {
            crate::apply_option(dock, 5);
        }
        util::set_animations(false);
        util::set_setting("rebote", false);
        util::set_setting("animacion_minimizar", false);
        util::set_setting("vistas_previas", false);
        crate::preview::hide();
        crate::macbuttons::set_enabled(false);
        util::set_setting("botones_mac", false);
        for k in widgets {
            crate::widgets::set_enabled(k, false);
        }
    } else {
        let s = std::fs::read_to_string(light_file()).unwrap_or_default();
        let get = |k: &str| s.lines().find_map(|l| l.strip_prefix(&format!("{}=", k)).map(|v| v.trim().to_string())).unwrap_or_default();
        if get("lupa") == "1" && !util::setting("lupa", true) {
            crate::apply_option(dock, 5);
        }
        util::set_animations(get("animaciones") == "1");
        util::set_setting("rebote", get("rebote") == "1");
        util::set_setting("animacion_minimizar", get("minimizar") == "1");
        util::set_setting("vistas_previas", get("previas") == "1");
        if get("botones_mac") == "1" {
            crate::macbuttons::set_enabled(true);
            util::set_setting("botones_mac", true);
        }
        for k in get("widgets").split(',').filter(|k| !k.is_empty()) {
            crate::widgets::set_enabled(k, true);
        }
        let _ = std::fs::remove_file(light_file());
    }
}

fn toggle(a: Act) {
    let dock = crate::dock_hwnd();
    match a {
        Act::Opt(id, _, _) => crate::apply_option(dock, id),
        Act::Flag(k, def) => util::set_setting(k, !util::setting(k, def)),
        Act::HideIcons => crate::apply_option(dock, 16),
        Act::Animations => util::set_animations(!util::animations()),
        Act::DarkNow => util::set_light_theme(!util::light_theme()),
        Act::GameMode => {
            let on = !util::setting("modo_juego", true);
            util::set_setting("modo_juego", on);
            if !on {
                crate::gamemode::shutdown();
            }
        }
        Act::MacButtons => {
            let on = !crate::macbuttons::is_enabled();
            crate::macbuttons::set_enabled(on);
            util::set_setting("botones_mac", on);
        }
        Act::Autostart => crate::set_autostart(!crate::autostart_on()),
        Act::Light => set_light(!light_file().exists()),
        Act::DblClick => {
            util::set_setting("doble_clic_minimizar", !crate::dblclick::enabled());
            crate::dblclick::sync();
        }
        Act::AltTab(k, def) => {
            util::set_setting(k, !util::setting(k, def));
            crate::switcher::apply_setting();
        }
    }
}

fn press(b: Btn) {
    let dock = crate::dock_hwnd();
    let (x, y) = ui::cursor();
    match b {
        Btn::MacApps => crate::macbuttons::choose_menu(dock, x, y),
        Btn::Wallpaper => crate::wallpaper::menu(dock, x, y),
        Btn::Widgets => crate::widgets::menu_at(dock, x, y, None),
        Btn::Turbo => crate::turbo::open(),
        Btn::MyGames => crate::winlist::edit_my_games(),
        Btn::Optimize => crate::optimize::open(),
        Btn::Services => crate::services::open(),
        Btn::Activity => crate::activity::open(),
        Btn::Spotlight => crate::spotlight::toggle(),
        Btn::Launchpad => crate::launchpad::toggle(),
        Btn::Finder => crate::finder::open(None),
        Btn::Focus => crate::focus::open(),
        Btn::Clock => crate::clockapp::open(),
        Btn::Classic => {
            close();
            crate::back_to_classic(dock);
        }
        Btn::Quit => {
            close();
            unsafe { DestroyWindow(dock) };
        }
    }
}

fn draw() {
    with(|s| {
        if !s.open {
            return;
        }
        let d = s.d;
        let light = util::light_theme();
        let th = render::theme(light);
        let m = 14.0 * d;
        let (pw, ph) = (W * d, H * d);
        let (w, h) = ((pw + m * 2.0).ceil() as u32, (ph + m * 2.0).ceil() as u32);
        let surf = s.surface.get_or_insert_with(|| Surface::new(w, h));
        if surf.width() != w || surf.height() != h {
            *surf = Surface::new(w, h);
        }
        let pm = surf.canvas();
        pm.fill(tiny_skia::Color::TRANSPARENT);
        let mut hits = vec![(macwin::paint_frame(pm, m, pw, ph, d, light, "Ajustes de MacDock", s.hover_close), Hit::Close)];
        let top = m + macwin::BAR_H * d;
        // barra lateral
        let side = SIDE * d;
        render::fill_rect(pm, (m, top + 1.0, side, ph - macwin::BAR_H * d - 13.0 * d), if light { [0, 0, 0, 8] } else { [255, 255, 255, 8] });
        render::fill_rect(pm, (m + side, top + 1.0, 1.0, ph - macwin::BAR_H * d - 1.0), th.edge);
        let mut y = top + 12.0 * d;
        for (i, sec) in SECTIONS.iter().enumerate() {
            let r = (m + 8.0 * d, y, side - 16.0 * d, 32.0 * d);
            let sel = i == s.section;
            if sel {
                render::fill_rounded(pm, r, 7.0 * d, th.select);
            }
            let fg = if sel { [255, 255, 255, 255] } else { th.fg };
            text::draw_mid(pm, Face::Icons, &sec.glyph.to_string(), r.0 + 10.0 * d, r.1, r.3, 14.0 * d, fg);
            text::draw_mid(pm, Face::Regular, sec.name, r.0 + 34.0 * d, r.1, r.3, 13.0 * d, fg);
            hits.push((r, Hit::Section(i)));
            y += 36.0 * d;
        }
        // contenido
        let sec = &SECTIONS[s.section];
        let x0 = m + side + 24.0 * d;
        let cw = pw - side - 48.0 * d;
        let mut y = top + 18.0 * d;
        text::draw(pm, Face::Semibold, sec.name, x0, y + 18.0 * d, 20.0 * d, th.fg);
        y += 40.0 * d;
        // las filas van en una tarjeta, como en Mac
        let row_h = |r: &RowK| match r {
            RowK::Toggle(..) => 58.0 * d,
            RowK::Sizes => 58.0 * d,
            RowK::Buttons(_) => 50.0 * d,
        };
        let card_h: f32 = sec.rows.iter().map(row_h).sum();
        render::fill_rounded(pm, (x0 - 4.0 * d, y, cw + 8.0 * d, card_h), 10.0 * d, if light { [0, 0, 0, 10] } else { [255, 255, 255, 12] });
        for (i, row) in sec.rows.iter().enumerate() {
            let rh = row_h(row);
            match row {
                RowK::Toggle(title, desc, act) => {
                    let sw_x = x0 + cw - 50.0 * d;
                    let tw = sw_x - x0 - 24.0 * d;
                    text::draw(pm, Face::Regular, &text::ellipsize(Face::Regular, title, 13.5 * d, tw), x0 + 12.0 * d, y + 25.0 * d, 13.5 * d, th.fg);
                    text::draw(pm, Face::Regular, &text::ellipsize(Face::Regular, desc, 11.5 * d, tw), x0 + 12.0 * d, y + 43.0 * d, 11.5 * d, th.dim);
                    let r = macwin::switch(pm, sw_x, y + (rh - 22.0 * d) / 2.0, is_on(*act), d, light);
                    hits.push(((x0, y, cw, rh), Hit::Row(i)));
                    let _ = r;
                }
                RowK::Sizes => {
                    text::draw(pm, Face::Regular, "Tamaño de los iconos", x0 + 12.0 * d, y + 25.0 * d, 13.5 * d, th.fg);
                    text::draw(pm, Face::Regular, "Qué tan grandes se ven en el dock.", x0 + 12.0 * d, y + 43.0 * d, 11.5 * d, th.dim);
                    let size = util::setting_num("tam_iconos", 48);
                    let opts = [("Chicos", 40), ("Medianos", 48), ("Grandes", 60), ("Enormes", 72)];
                    let seg_w = 64.0 * d;
                    let sx = x0 + cw - seg_w * 4.0 - 8.0 * d;
                    let seg = (sx, y + (rh - 28.0 * d) / 2.0, seg_w * 4.0, 28.0 * d);
                    render::fill_rounded(pm, seg, 8.0 * d, if light { [0, 0, 0, 16] } else { [255, 255, 255, 20] });
                    for (k, (label, v)) in opts.iter().enumerate() {
                        let r = (sx + seg_w * k as f32, seg.1, seg_w, seg.3);
                        let sel = size == *v;
                        if sel {
                            render::fill_rounded(pm, (r.0 + 2.0 * d, r.1 + 2.0 * d, r.2 - 4.0 * d, r.3 - 4.0 * d), 6.0 * d, th.select);
                        }
                        let lw = text::measure(Face::Regular, label, 12.0 * d);
                        text::draw_mid(pm, Face::Regular, label, r.0 + (r.2 - lw) / 2.0, r.1, r.3, 12.0 * d, if sel { [255, 255, 255, 255] } else { th.fg });
                        hits.push((r, Hit::Size(k)));
                    }
                }
                RowK::Buttons(list) => {
                    let mut bx = x0 + 12.0 * d;
                    for (label, b) in list.iter() {
                        let r = macwin::button(pm, bx, y + (rh - 28.0 * d) / 2.0, label, d, false, light);
                        hits.push((r, Hit::Button(*b)));
                        bx += r.2 + 8.0 * d;
                    }
                }
            }
            if i + 1 < sec.rows.len() {
                render::fill_rect(pm, (x0 + 12.0 * d, y + rh - 1.0, cw - 16.0 * d, 1.0), th.edge);
            }
            y += rh;
        }
        s.hits = hits;
        surf.show(s.hwnd, s.pos.0, s.pos.1);
    });
}

fn click(h: Hit) {
    match h {
        Hit::Close => close(),
        Hit::Section(i) => {
            with(|s| s.section = i);
        }
        Hit::Row(i) => {
            let sec = with(|s| s.section).unwrap_or(0);
            if let Some(RowK::Toggle(_, _, act)) = SECTIONS[sec].rows.get(i) {
                toggle(*act);
            }
        }
        Hit::Size(k) => crate::apply_option(crate::dock_hwnd(), k + 1),
        Hit::Button(b) => {
            press(b);
            return;
        }
    }
    draw();
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    match msg {
        WM_NCHITTEST => {
            let (sx, sy) = ui::lparam_xy(lp);
            let cap = with(|s| {
                let ctrls: Vec<R> = s.hits.iter().filter(|h| h.1 == Hit::Close).map(|h| h.0).collect();
                macwin::is_caption(s.pos, 14.0 * s.d, W * s.d, s.d, sx, sy, &ctrls)
            })
            .unwrap_or(false);
            if cap { HTCAPTION as isize } else { HTCLIENT as isize }
        }
        WM_MOVE => {
            let p = macwin::window_pos(hwnd);
            with(|s| s.pos = p);
            0
        }
        WM_MOUSEMOVE => {
            let (x, y) = ui::lparam_xy(lp);
            let ch = with(|s| {
                let hv = s.hits.first().map(|c| macwin::inside(c.0, x, y)).unwrap_or(false);
                let c = hv != s.hover_close;
                s.hover_close = hv;
                c
            })
            .unwrap_or(false);
            if ch {
                draw();
            }
            0
        }
        WM_LBUTTONUP => {
            let (x, y) = ui::lparam_xy(lp);
            // los botones y opciones de tamaño van antes que la fila completa
            let hit = with(|s| {
                s.hits.iter().rev().find(|(r, h)| !matches!(h, Hit::Row(_)) && macwin::inside(*r, x, y)).or_else(|| s.hits.iter().find(|(r, _)| macwin::inside(*r, x, y))).map(|h| h.1)
            })
            .flatten();
            if let Some(h) = hit {
                click(h);
            }
            0
        }
        WM_ACTIVATE => {
            // al volver a la ventana, los interruptores muestran como esta todo ahorita
            if wp & 0xFFFF != 0 {
                draw();
            }
            0
        }
        WM_KEYDOWN => {
            match wp as u32 {
                0x1B => close(),
                0x26 | 0x28 => {
                    with(|s| {
                        let n = SECTIONS.len();
                        s.section = if wp == 0x28 { (s.section + 1) % n } else { (s.section + n - 1) % n };
                    });
                    draw();
                }
                _ => {}
            }
            0
        }
        WM_DPICHANGED => 0,
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
