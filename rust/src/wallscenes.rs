// Fondos de MacDock dibujados por codigo (los mismos del clasico, pasados a Rust):
//  aurora, universo pixel, ciudad neon, azotea con gato y ciudad con montaña; cada uno en 4 versiones
//  (amanecer, dia, atardecer, noche). El pixel art se dibuja en pequeño y se agranda sin suavizar;
//  encima va una capa de resplandor suave. Usa el mismo generador de numeros al azar que el clasico
//  (el de .NET), asi que sale el mismo dibujo. Este archivo no usa nada de Windows.

pub const THEMES: [&str; 5] = ["aurora", "universo", "neon", "azotea", "montana"];

pub fn name_of(theme: &str) -> &'static str {
    match theme {
        "universo" => "Universo pixel",
        "neon" => "Ciudad neón",
        "azotea" => "Azotea con gato",
        "montana" => "Ciudad y montaña",
        _ => "Aurora (el de MacDock)",
    }
}

// ---------------- generador al azar de .NET (System.Random), para que salga igual que en el clasico ----------------

struct NetRandom {
    seeds: [i32; 56],
    inext: usize,
    inextp: usize,
}

impl NetRandom {
    fn new(seed: i32) -> NetRandom {
        const MBIG: i32 = i32::MAX;
        const MSEED: i32 = 161803398;
        let mut s = [0i32; 56];
        let sub = if seed == i32::MIN { i32::MAX } else { seed.abs() };
        let mut mj = MSEED - sub;
        s[55] = mj;
        let mut mk = 1i32;
        for i in 1..55 {
            let ii = (21 * i) % 55;
            s[ii] = mk;
            mk = mj.wrapping_sub(mk);
            if mk < 0 {
                mk = mk.wrapping_add(MBIG);
            }
            mj = s[ii];
        }
        for _ in 1..5 {
            for i in 1..56 {
                s[i] = s[i].wrapping_sub(s[1 + (i + 30) % 55]);
                if s[i] < 0 {
                    s[i] = s[i].wrapping_add(MBIG);
                }
            }
        }
        NetRandom { seeds: s, inext: 0, inextp: 21 }
    }

    fn internal(&mut self) -> i32 {
        self.inext += 1;
        if self.inext >= 56 {
            self.inext = 1;
        }
        self.inextp += 1;
        if self.inextp >= 56 {
            self.inextp = 1;
        }
        let mut r = self.seeds[self.inext].wrapping_sub(self.seeds[self.inextp]);
        if r == i32::MAX {
            r -= 1;
        }
        if r < 0 {
            r = r.wrapping_add(i32::MAX);
        }
        self.seeds[self.inext] = r;
        r
    }

    fn next_double(&mut self) -> f64 {
        self.internal() as f64 * (1.0 / i32::MAX as f64)
    }

    /// Next(max): 0..max
    fn next(&mut self, max: i32) -> i32 {
        (self.next_double() * max as f64) as i32
    }
}

// ---------------- colores ----------------

#[derive(Clone, Copy, PartialEq)]
struct C {
    a: u8,
    r: u8,
    g: u8,
    b: u8,
}

fn clamp(v: i32) -> u8 {
    v.clamp(0, 255) as u8
}

fn rgb(r: i32, g: i32, b: i32) -> C {
    C { a: 255, r: clamp(r), g: clamp(g), b: clamp(b) }
}

fn mix(a: C, b: C, t: f32) -> C {
    let t = t.clamp(0.0, 1.0);
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t) as i32;
    C { a: 255, r: clamp(f(a.r, b.r)), g: clamp(f(a.g, b.g)), b: clamp(f(a.b, b.b)) }
}

const BAYER_M: [f32; 16] = [0.0, 8.0, 2.0, 10.0, 12.0, 4.0, 14.0, 6.0, 3.0, 11.0, 1.0, 9.0, 15.0, 7.0, 13.0, 5.0];

fn bayer(x: i32, y: i32) -> f32 {
    (BAYER_M[((y & 3) * 4 + (x & 3)) as usize] + 0.5) / 16.0
}

/// degradado en escalones con tramado entre escalon y escalon
fn dither(a: C, b: C, t: f32, x: i32, y: i32, steps: i32) -> C {
    let v = t.clamp(0.0, 1.0) * steps as f32;
    let mut lo = v as i32;
    let frac = v - lo as f32;
    if frac > bayer(x, y) {
        lo += 1;
    }
    mix(a, b, lo as f32 / steps as f32)
}

fn hash(x: i32, y: i32) -> f32 {
    let mut n = x.wrapping_mul(374761393).wrapping_add(y.wrapping_mul(668265263));
    n = (n ^ (n >> 13)).wrapping_mul(1274126177);
    ((n ^ (n >> 16)) & 0x7fffffff) as f32 / 0x7fffffff as f32
}

fn noise(x: f32, y: f32) -> f32 {
    let xi = (x as f64).floor() as i32;
    let yi = (y as f64).floor() as i32;
    let xf = x - xi as f32;
    let yf = y - yi as f32;
    let u = xf * xf * (3.0 - 2.0 * xf);
    let v = yf * yf * (3.0 - 2.0 * yf);
    let a = hash(xi, yi);
    let b = hash(xi + 1, yi);
    let c = hash(xi, yi + 1);
    let d = hash(xi + 1, yi + 1);
    a + (b - a) * u + (c - a) * v + (a - b - c + d) * u * v
}

fn fbm(mut x: f32, mut y: f32) -> f32 {
    let mut sum = 0.0;
    let mut amp = 0.5;
    for _ in 0..4 {
        sum += noise(x, y) * amp;
        x *= 2.03;
        y *= 2.03;
        amp *= 0.5;
    }
    sum / 0.9375
}

// ---------------- lienzo pequeño de pixeles ----------------

struct Canvas {
    w: i32,
    h: i32,
    px: Vec<C>,
}

const EMPTY: C = C { a: 0, r: 0, g: 0, b: 0 };

impl Canvas {
    fn new(w: i32, h: i32) -> Canvas {
        Canvas { w, h, px: vec![EMPTY; (w * h) as usize] }
    }
    fn set(&mut self, x: i32, y: i32, c: C) {
        if x >= 0 && y >= 0 && x < self.w && y < self.h {
            self.px[(y * self.w + x) as usize] = c;
        }
    }
    fn get(&self, x: i32, y: i32) -> C {
        self.px[(y * self.w + x) as usize]
    }
    fn blend(&mut self, x: i32, y: i32, c: C, a: f32) {
        if x < 0 || y < 0 || x >= self.w || y >= self.h || a <= 0.0 {
            return;
        }
        let a = a.min(1.0);
        let i = (y * self.w + x) as usize;
        let d = self.px[i];
        if d.a == 0 {
            // capa vacia (resplandor): toma el color tal cual
            self.px[i] = C { a: (a * 255.0) as u8, r: c.r, g: c.g, b: c.b };
            return;
        }
        let na = (d.a as i32 + (a * 255.0 * (1.0 - d.a as f32 / 255.0)) as i32).min(255);
        let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * a) as i32;
        self.px[i] = C { a: na.max((a * 255.0) as i32).clamp(0, 255) as u8, r: clamp(f(d.r, c.r)), g: clamp(f(d.g, c.g)), b: clamp(f(d.b, c.b)) };
    }
    fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, c: C) {
        for yy in y.max(0)..(y + h).min(self.h) {
            for xx in x.max(0)..(x + w).min(self.w) {
                self.px[(yy * self.w + xx) as usize] = c;
            }
        }
    }
    fn clear(&mut self, x: i32, y: i32, w: i32, h: i32) {
        self.fill_rect(x, y, w, h, EMPTY);
    }
    fn rect(&mut self, x: i32, y: i32, w: i32, h: i32, c: C) {
        self.fill_rect(x, y, w, 1, c);
        self.fill_rect(x, y + h - 1, w, 1, c);
        self.fill_rect(x, y, 1, h, c);
        self.fill_rect(x + w - 1, y, 1, h, c);
    }
}

// ---------------- dibujo final ----------------

/// dibuja el fondo al tamaño de la pantalla; devuelve pixeles RGBA (de arriba a abajo)
pub fn render(theme: &str, period: &str, w_out: u32, h_out: u32) -> Vec<u8> {
    let (wo, ho) = (w_out as i32, h_out as i32);
    if theme == "aurora" {
        return aurora(period, wo, ho);
    }
    let fine = theme == "azotea" || theme == "montana"; // las escenas nuevas llevan pixeles mas finos
    let px = (if fine { 2 } else { 3 }).max((ho as f64 / if fine { 280.0 } else { 216.0 }).round() as i32);
    let w = (wo + px - 1) / px;
    let h = (ho + px - 1) / px;
    let mut art = Canvas::new(w, h);
    let mut glow = Canvas::new(w, h);
    let seed = match theme {
        "neon" => 2077,
        "azotea" => 1957,
        "montana" => 3776,
        _ => 4242,
    };
    let mut rnd = NetRandom::new(seed);
    match theme {
        "neon" => city(&mut art, &mut glow, period, &mut rnd),
        "azotea" => rooftop(&mut art, &mut glow, period, &mut rnd),
        "montana" => mountain(&mut art, &mut glow, period, &mut rnd),
        _ => universe(&mut art, &mut glow, period, &mut rnd),
    }

    // pixel art agrandado sin suavizar
    let mut out = vec![0u8; (wo * ho * 4) as usize];
    for y in 0..ho {
        let sy = (y / px).min(h - 1);
        for x in 0..wo {
            let c = art.get((x / px).min(w - 1), sy);
            let i = ((y * wo + x) * 4) as usize;
            out[i] = c.r;
            out[i + 1] = c.g;
            out[i + 2] = c.b;
            out[i + 3] = 255;
        }
    }
    // resplandor: la capa de luces se reduce a un tercio y se agranda suave, encima (al 85%)
    let gw = (w / 3).max(2);
    let gh = (h / 3).max(2);
    let mut soft = vec![[0f32; 4]; (gw * gh) as usize]; // premultiplicado
    for y in 0..gh {
        for x in 0..gw {
            let (x0, x1) = (x * w / gw, ((x + 1) * w / gw).max(x * w / gw + 1));
            let (y0, y1) = (y * h / gh, ((y + 1) * h / gh).max(y * h / gh + 1));
            let mut acc = [0f32; 4];
            let mut n = 0.0;
            for yy in y0..y1.min(h) {
                for xx in x0..x1.min(w) {
                    let c = glow.get(xx, yy);
                    let a = c.a as f32 / 255.0;
                    acc[0] += c.r as f32 * a;
                    acc[1] += c.g as f32 * a;
                    acc[2] += c.b as f32 * a;
                    acc[3] += a;
                    n += 1.0;
                }
            }
            if n > 0.0 {
                soft[(y * gw + x) as usize] = [acc[0] / n, acc[1] / n, acc[2] / n, acc[3] / n];
            }
        }
    }
    let sample = |fx: f32, fy: f32| -> [f32; 4] {
        let fx = fx.clamp(0.0, (gw - 1) as f32);
        let fy = fy.clamp(0.0, (gh - 1) as f32);
        let (x0, y0) = (fx.floor() as i32, fy.floor() as i32);
        let (x1, y1) = ((x0 + 1).min(gw - 1), (y0 + 1).min(gh - 1));
        let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
        let g = |x: i32, y: i32| soft[(y * gw + x) as usize];
        let (a, b, c, d) = (g(x0, y0), g(x1, y0), g(x0, y1), g(x1, y1));
        let mut r = [0f32; 4];
        for k in 0..4 {
            let top = a[k] + (b[k] - a[k]) * tx;
            let bot = c[k] + (d[k] - c[k]) * tx;
            r[k] = top + (bot - top) * ty;
        }
        r
    };
    let (sx, sy) = (gw as f32 / wo as f32, gh as f32 / ho as f32);
    for y in 0..ho {
        let fy = (y as f32 + 0.5) * sy - 0.5;
        for x in 0..wo {
            let s = sample((x as f32 + 0.5) * sx - 0.5, fy);
            let a = s[3] * 0.85;
            if a <= 0.001 {
                continue;
            }
            let i = ((y * wo + x) * 4) as usize;
            for k in 0..3 {
                let src = s[k] * 0.85; // ya premultiplicado
                out[i + k] = (src + out[i + k] as f32 * (1.0 - a)).clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

// ---------------- aurora (el fondo original de MacDock) ----------------

fn aurora(period: &str, w: i32, h: i32) -> Vec<u8> {
    let (c1, c2, blobs): ([f32; 3], [f32; 3], [[f32; 8]; 6]) = match period {
        "amanecer" => (
            [44.0, 46.0, 104.0],
            [246.0, 160.0, 132.0],
            [[20., 85., 80., 60., 255., 170., 120., 200.], [60., 95., 85., 50., 255., 120., 140., 170.], [85., 55., 60., 55., 255., 196., 150., 160.],
             [30., 25., 70., 50., 120., 130., 230., 150.], [80., 15., 55., 45., 190., 140., 240., 130.], [5., 35., 45., 40., 255., 150., 190., 110.]],
        ),
        "dia" => (
            [118.0, 170.0, 255.0],
            [196.0, 168.0, 255.0],
            [[20., 80., 80., 60., 255., 255., 255., 150.], [60., 95., 85., 50., 255., 196., 230., 170.], [85., 60., 60., 55., 160., 230., 255., 170.],
             [30., 25., 70., 50., 90., 150., 255., 140.], [80., 15., 55., 45., 210., 180., 255., 150.], [5., 35., 45., 40., 140., 220., 255., 120.]],
        ),
        "atardecer" => (
            [56.0, 20.0, 74.0],
            [236.0, 108.0, 64.0],
            [[20., 82., 80., 60., 255., 140., 50., 200.], [60., 95., 85., 50., 255., 90., 90., 180.], [85., 60., 60., 55., 240., 70., 150., 170.],
             [30., 25., 70., 50., 120., 60., 200., 150.], [80., 15., 55., 45., 255., 120., 80., 130.], [5., 35., 45., 40., 255., 190., 90., 110.]],
        ),
        _ => (
            [12.0, 18.0, 52.0],
            [58.0, 24.0, 92.0],
            [[18., 78., 75., 55., 255., 94., 58., 180.], [55., 95., 85., 50., 255., 140., 60., 170.], [85., 65., 65., 60., 236., 64., 160., 170.],
             [35., 30., 70., 50., 72., 110., 255., 150.], [80., 20., 55., 45., 150., 80., 255., 140.], [5., 25., 45., 40., 40., 160., 255., 110.]],
        ),
    };
    // degradado a 70 grados sobre toda la pantalla
    let (dx, dy) = (70f32.to_radians().cos(), 70f32.to_radians().sin());
    let proj = |x: f32, y: f32| x * dx + y * dy;
    let corners = [proj(0.0, 0.0), proj(w as f32, 0.0), proj(0.0, h as f32), proj(w as f32, h as f32)];
    let (pmin, pmax) = (corners.iter().cloned().fold(f32::MAX, f32::min), corners.iter().cloned().fold(f32::MIN, f32::max));
    let mut buf = vec![[0f32; 3]; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            let t = (proj(x as f32, y as f32) - pmin) / (pmax - pmin);
            let i = (y * w + x) as usize;
            for k in 0..3 {
                buf[i][k] = c1[k] + (c2[k] - c1[k]) * t;
            }
        }
    }
    // manchas de luz: el centro con color y se desvanece hasta la orilla de la elipse
    for b in blobs {
        let (cx, cy, rw, rh) = (b[0] / 100.0 * w as f32, b[1] / 100.0 * h as f32, b[2] / 100.0 * w as f32 / 2.0, b[3] / 100.0 * h as f32 / 2.0);
        let (x0, x1) = (((cx - rw).floor() as i32).max(0), ((cx + rw).ceil() as i32).min(w));
        let (y0, y1) = (((cy - rh).floor() as i32).max(0), ((cy + rh).ceil() as i32).min(h));
        for y in y0..y1 {
            for x in x0..x1 {
                let ex = (x as f32 + 0.5 - cx) / rw;
                let ey = (y as f32 + 0.5 - cy) / rh;
                let d = (ex * ex + ey * ey).sqrt();
                if d >= 1.0 {
                    continue;
                }
                let a = b[7] / 255.0 * (1.0 - d);
                let i = (y * w + x) as usize;
                for k in 0..3 {
                    buf[i][k] += (b[4 + k] - buf[i][k]) * a;
                }
            }
        }
    }
    let mut out = vec![0u8; (w * h * 4) as usize];
    for (i, c) in buf.iter().enumerate() {
        out[i * 4] = c[0].clamp(0.0, 255.0) as u8;
        out[i * 4 + 1] = c[1].clamp(0.0, 255.0) as u8;
        out[i * 4 + 2] = c[2].clamp(0.0, 255.0) as u8;
        out[i * 4 + 3] = 255;
    }
    out
}

// ---------------- universo pixel ----------------

fn universe(c: &mut Canvas, glow: &mut Canvas, period: &str, rnd: &mut NetRandom) {
    let (w, h) = (c.w, c.h);
    let (top, bottom, neb, planet_a, planet_b, ring) = match period {
        "amanecer" => (rgb(20, 14, 52), rgb(92, 40, 110), [rgb(120, 60, 160), rgb(220, 110, 170), rgb(255, 180, 170)], rgb(240, 150, 110), rgb(150, 70, 120), rgb(255, 210, 190)),
        "dia" => (rgb(22, 58, 120), rgb(60, 140, 190), [rgb(30, 130, 170), rgb(80, 200, 210), rgb(190, 250, 240)], rgb(110, 190, 230), rgb(40, 90, 160), rgb(210, 240, 255)),
        "atardecer" => (rgb(30, 10, 36), rgb(110, 30, 40), [rgb(160, 40, 70), rgb(240, 100, 60), rgb(255, 190, 110)], rgb(250, 170, 80), rgb(170, 60, 50), rgb(255, 220, 160)),
        _ => (rgb(6, 6, 20), rgb(24, 14, 56), [rgb(60, 30, 120), rgb(150, 60, 190), rgb(90, 170, 255)], rgb(200, 130, 230), rgb(70, 40, 140), rgb(220, 200, 255)),
    };
    for y in 0..h {
        for x in 0..w {
            c.set(x, y, dither(top, bottom, y as f32 / h as f32, x, y, 12));
        }
    }
    // nebulosa
    let ox = rnd.next_double() as f32 * 100.0;
    let oy = rnd.next_double() as f32 * 100.0;
    for y in 0..h {
        for x in 0..w {
            let band = 1.0 - ((y as f32 / h as f32) - (0.75 - 0.55 * x as f32 / w as f32)).abs() * 2.6;
            if band <= 0.0 {
                continue;
            }
            let n = fbm(x as f32 * 0.022 + ox, y as f32 * 0.034 + oy) * band;
            let lv = (n - 0.32) * 4.2 + bayer(x, y) * 0.9 - 0.45;
            if lv < 0.0 {
                continue;
            }
            let k = (neb.len() as i32 - 1).min(lv as i32) as usize;
            c.blend(x, y, neb[k], 0.35 + 0.18 * k as f32);
            if k == neb.len() - 1 {
                glow.blend(x, y, neb[k], 0.35);
            }
        }
    }
    // estrellas
    let stars = w * h / 70;
    for _ in 0..stars {
        let x = rnd.next(w);
        let y = rnd.next(h);
        let b = 120 + rnd.next(135);
        let col = if rnd.next(8) == 0 {
            rgb(b, b * 4 / 5, 255)
        } else if rnd.next(10) == 0 {
            rgb(255, b, b * 3 / 4)
        } else {
            rgb(b, b, b)
        };
        c.set(x, y, col);
        if rnd.next(28) == 0 {
            let hi = rgb(255, 255, 255);
            c.set(x, y, hi);
            for (ddx, ddy, a) in [(-1, 0, 0.8), (1, 0, 0.8), (0, -1, 0.8), (0, 1, 0.8), (-2, 0, 0.35), (2, 0, 0.35), (0, -2, 0.35), (0, 2, 0.35)] {
                c.blend(x + ddx, y + ddy, col, a);
            }
            glow.set(x, y, hi);
            glow.blend(x - 1, y, col, 0.8);
            glow.blend(x + 1, y, col, 0.8);
        }
    }
    // estrella fugaz
    {
        let (sx, sy, len) = ((w as f32 * 0.55) as i32, (h as f32 * 0.12) as i32, w / 9);
        for i in 0..len {
            let a = 1.0 - i as f32 / len as f32;
            c.blend(sx - i, sy + i / 3, rgb(255, 255, 255), a);
            glow.blend(sx - i, sy + i / 3, rgb(255, 255, 255), a * 0.7);
        }
    }
    planet(c, glow, w as f32 * 0.64, h as f32 * 0.38, h as f32 * 0.035, mix(planet_a, rgb(255, 255, 255), 0.3), planet_b, false, ring, rnd);
    moon(c, glow, w as f32 * 0.82, h as f32 * 0.2, h as f32 * 0.075, rnd);
    planet(c, glow, w as f32 * 0.22, h as f32 * 0.8, h as f32 * 0.32, planet_a, planet_b, true, ring, rnd);
}

#[allow(clippy::too_many_arguments)]
fn planet(c: &mut Canvas, glow: &mut Canvas, cx: f32, cy: f32, r: f32, a: C, b: C, rings: bool, ring: C, rnd: &mut NetRandom) {
    let (rx, ry, r_in) = (r * 2.05, r * 0.42, r * 1.25);
    let draw_ring = |c: &mut Canvas, front: bool| {
        if !rings {
            return;
        }
        let mut y = (cy - ry - 1.0) as i32;
        while y as f32 <= cy + ry + 1.0 {
            let mut x = (cx - rx - 1.0) as i32;
            while x as f32 <= cx + rx + 1.0 {
                let (dx, dy) = ((x as f32 - cx) / rx, (y as f32 - cy) / ry);
                let d = dx * dx + dy * dy;
                let (dxi, dyi) = ((x as f32 - cx) / r_in, (y as f32 - cy) / (ry * r_in / rx));
                let di = dxi * dxi + dyi * dyi;
                if !(d > 1.0 || di < 1.0 || ((y as f32 >= cy) != front)) {
                    let stripe = ((d as f64).sqrt() * 40.0).sin() as f32;
                    let col = if stripe > 0.6 { mix(ring, b, 0.45) } else { ring };
                    c.blend(x, y, col, if stripe < -0.7 { 0.35 } else { 0.85 });
                }
                x += 1;
            }
            y += 1;
        }
    };
    draw_ring(c, false);
    let mut y = (cy - r - 1.0) as i32;
    while y as f32 <= cy + r + 1.0 {
        let mut x = (cx - r - 1.0) as i32;
        while x as f32 <= cx + r + 1.0 {
            let (dx, dy) = ((x as f32 - cx) / r, (y as f32 - cy) / r);
            let d = dx * dx + dy * dy;
            if d <= 1.0 {
                let bands = ((dy * 9.0 + fbm(x as f32 * 0.08, y as f32 * 0.2) * 3.0) as f64).sin() as f32;
                let base = mix(a, b, 0.5 + 0.5 * bands * 0.6);
                let dz = (1.0 - d).sqrt();
                let light = (dx * 0.55 - dy * 0.6 + dz * 0.6).max(0.0);
                let lv = light * 4.0 + bayer(x, y) - 0.5;
                let shade = if lv < 1.0 { 0.25 } else if lv < 2.0 { 0.5 } else if lv < 3.0 { 0.78 } else { 1.0 };
                let mut col = mix(rgb(8, 6, 20), base, shade);
                if d > 0.9 && dx - dy > 0.2 {
                    col = mix(col, rgb(255, 255, 255), 0.35);
                }
                c.set(x, y, col);
            }
            x += 1;
        }
        y += 1;
    }
    draw_ring(c, true);
    for _ in 0..40 {
        let ang = -std::f64::consts::PI / 4.0 + (rnd.next_double() - 0.5) * 1.6;
        glow.blend((cx as f64 + ang.cos() * r as f64) as i32, (cy as f64 - ang.sin() * r as f64) as i32, a, 0.5);
    }
}

fn moon(c: &mut Canvas, glow: &mut Canvas, cx: f32, cy: f32, r: f32, rnd: &mut NetRandom) {
    let mut craters = Vec::new();
    for _ in 0..7 {
        let a = cx + (rnd.next_double() - 0.5) as f32 * r * 1.3;
        let b = cy + (rnd.next_double() - 0.5) as f32 * r * 1.3;
        let cr = r * (0.12 + rnd.next_double() as f32 * 0.2);
        craters.push((a, b, cr));
    }
    let mut y = (cy - r - 1.0) as i32;
    while y as f32 <= cy + r + 1.0 {
        let mut x = (cx - r - 1.0) as i32;
        while x as f32 <= cx + r + 1.0 {
            let (dx, dy) = ((x as f32 - cx) / r, (y as f32 - cy) / r);
            let d = dx * dx + dy * dy;
            if d <= 1.0 {
                let mut col = rgb(214, 210, 226);
                for (a, b, cr) in &craters {
                    let (ddx, ddy) = (x as f32 - a, y as f32 - b);
                    if ddx * ddx + ddy * ddy < cr * cr {
                        col = rgb(168, 164, 186);
                    }
                }
                let light = (-dx * 0.7 - dy * 0.3 + (1.0 - d).sqrt() * 0.5).max(0.0);
                let lv = light * 3.0 + bayer(x, y) - 0.5;
                col = mix(rgb(20, 16, 40), col, if lv < 0.8 { 0.3 } else if lv < 1.8 { 0.65 } else { 1.0 });
                c.set(x, y, col);
                glow.blend(x, y, rgb(200, 200, 255), 0.25);
            }
            x += 1;
        }
        y += 1;
    }
}

// ---------------- ciudad neon ----------------

fn city(c: &mut Canvas, glow: &mut Canvas, period: &str, rnd: &mut NetRandom) {
    let (w, h) = (c.w, c.h);
    let (top, mid, horizon, sun_a, sun_b, far, near, lights, rain, stars) = match period {
        "amanecer" => (rgb(24, 40, 90), rgb(120, 90, 160), rgb(255, 170, 150), rgb(255, 230, 160), rgb(255, 120, 150), rgb(90, 70, 130), rgb(24, 18, 44), 0.35, false, false),
        "dia" => (rgb(60, 140, 210), rgb(150, 190, 230), rgb(255, 200, 220), rgb(255, 250, 220), rgb(255, 190, 200), rgb(130, 140, 190), rgb(40, 44, 80), 0.12, false, false),
        "atardecer" => (rgb(40, 16, 70), rgb(200, 60, 120), rgb(255, 150, 60), rgb(255, 220, 90), rgb(255, 60, 140), rgb(110, 40, 110), rgb(26, 10, 40), 0.5, false, false),
        _ => (rgb(6, 4, 24), rgb(40, 14, 70), rgb(150, 30, 120), rgb(255, 120, 200), rgb(120, 40, 200), rgb(44, 22, 80), rgb(10, 6, 24), 0.75f32, true, true),
    };
    let horizon_y = (h as f32 * 0.66) as i32;
    for y in 0..h {
        let t = y as f32 / horizon_y as f32;
        for x in 0..w {
            c.set(x, y, if t < 0.6 { dither(top, mid, t / 0.6, x, y, 10) } else { dither(mid, horizon, ((t - 0.6) / 0.4).min(1.0), x, y, 10) });
        }
    }
    if stars {
        for _ in 0..w * h / 160 {
            let x = rnd.next(w);
            let y = rnd.next(horizon_y / 2 + 1);
            let b = 120 + rnd.next(120);
            c.set(x, y, rgb(b, b, b + 15.min(255 - b)));
        }
    }
    // sol retro con franjas
    let (scx, scy, sr) = (w as f32 * 0.62, horizon_y as f32 - h as f32 * 0.2, h as f32 * 0.21);
    let mut y = (scy - sr) as i32;
    while y as f32 <= scy + sr {
        let k = (y as f32 - (scy - sr)) / (sr * 2.0);
        let gap = k > 0.5 && (((k - 0.5) * 46.0) as i32 % 3 == 0);
        if !gap {
            let mut x = (scx - sr) as i32;
            while x as f32 <= scx + sr {
                let (dx, dy) = (x as f32 - scx, y as f32 - scy);
                if dx * dx + dy * dy <= sr * sr {
                    let col = dither(sun_a, sun_b, k, x, y, 8);
                    c.set(x, y, col);
                    glow.blend(x, y, col, 0.55);
                }
                x += 1;
            }
        }
        y += 1;
    }
    let far_base = horizon_y - (h as f32 * 0.02) as i32;
    let mid_base = horizon_y + (h as f32 * 0.12) as i32;
    let far_col = mix(far, horizon, 0.25);
    let mid_col = mix(far, near, 0.45);
    skyline(c, glow, rnd, far_base, 0.08, 0.22, 6, 14, far_col, lights * 0.3, false);
    c.fill_rect(0, far_base, w, h - far_base, mix(far_col, rgb(0, 0, 0), 0.15));
    glow.clear(0, far_base, w, h - far_base);
    skyline(c, glow, rnd, mid_base, 0.14, 0.32, 8, 20, mid_col, lights * 0.6, true);
    c.fill_rect(0, mid_base, w, h - mid_base, mix(mid_col, rgb(0, 0, 0), 0.2));
    glow.clear(0, mid_base, w, h - mid_base);
    skyline(c, glow, rnd, h + 2, 0.18, 0.40, 12, 30, near, lights, true);
    // autos voladores
    for _ in 0..9 {
        let y = (h as f32 * (0.25 + 0.35 * rnd.next_double() as f32)) as i32;
        let x = rnd.next(w);
        let len = 3 + rnd.next(5);
        let col = if rnd.next(2) == 0 { rgb(255, 80, 80) } else { rgb(255, 240, 200) };
        for k in 0..len {
            c.blend(x + k, y, col, 1.0 - k as f32 / len as f32);
            glow.blend(x + k, y, col, 0.6);
        }
    }
    if rain {
        for _ in 0..w * h / 150 {
            let x = rnd.next(w);
            let y = rnd.next(h);
            let len = 3 + rnd.next(4);
            for k in 0..len {
                c.blend(x - k / 2, y + k, rgb(170, 190, 255), 0.15);
            }
        }
    }
}

const NEON: [(i32, i32, i32); 6] = [(0, 240, 255), (255, 40, 180), (255, 220, 40), (120, 255, 90), (170, 90, 255), (255, 90, 60)];

#[allow(clippy::too_many_arguments)]
fn skyline(c: &mut Canvas, glow: &mut Canvas, rnd: &mut NetRandom, base_y: i32, min_h: f32, max_h: f32, min_w: i32, max_w: i32, body: C, lights: f32, signs: bool) {
    let (w, h) = (c.w, c.h);
    let mut x = -rnd.next(max_w);
    while x < w {
        let bw = min_w + rnd.next(max_w - min_w + 1);
        let bh = (h as f32 * (min_h + (max_h - min_h) * rnd.next_double() as f32)) as i32;
        let top = base_y - bh;
        let col = mix(body, rgb(0, 0, 0), rnd.next_double() as f32 * 0.25);
        c.fill_rect(x, top, bw, base_y - top, col);
        glow.clear(x, top, bw, base_y - top);
        let roof = rnd.next(3);
        if roof == 0 {
            c.fill_rect(x + bw / 4, top - 3, bw / 2, 3, col);
        } else if roof == 1 {
            let ax = x + bw / 2;
            let ah = 4 + rnd.next(8);
            c.fill_rect(ax, top - ah, 1, ah, col);
            c.set(ax, top - ah - 1, rgb(255, 50, 50));
            glow.set(ax, top - ah - 1, rgb(255, 50, 50));
        }
        c.fill_rect(x + bw - 1, top, 1, base_y - top, mix(col, rgb(255, 255, 255), 0.08));
        let win_a = if rnd.next(3) == 0 { rgb(120, 230, 255) } else { rgb(255, 210, 120) };
        let mut wy = top + 2;
        while wy < base_y - 1 {
            let mut wx = x + 2;
            while wx < x + bw - 2 {
                if rnd.next_double() < lights as f64 * 0.55 {
                    let wc = mix(win_a, col, rnd.next_double() as f32 * 0.5);
                    c.set(wx, wy, wc);
                    if rnd.next(4) == 0 {
                        glow.blend(wx, wy, wc, 0.4);
                    }
                }
                wx += 2 + if bw > 16 { 1 } else { 0 };
            }
            wy += 3;
        }
        if signs && rnd.next_double() < 0.55 {
            let n = NEON[rnd.next(NEON.len() as i32) as usize];
            let nc = rgb(n.0, n.1, n.2);
            if rnd.next(2) == 0 {
                let sx = if rnd.next(2) == 0 { x } else { x + bw - 2 };
                let sy = top + 3 + rnd.next(((base_y - top) / 3).max(1));
                let sl = 8 + rnd.next(12);
                c.fill_rect(sx, sy, 2, sl, nc);
                glow.fill_rect(sx - 1, sy - 1, 4, sl + 2, nc);
                let mut k = sy + 2;
                while k < sy + sl - 1 {
                    c.set(sx, k, mix(nc, rgb(255, 255, 255), 0.6));
                    k += 3;
                }
            } else if bw >= 12 {
                let bw2 = (bw - 4).min(10 + rnd.next(10));
                let bh2 = 5 + rnd.next(4);
                let bx = x + (bw - bw2) / 2;
                let by = top + 3 + rnd.next(((base_y - top) / 4).max(1));
                c.fill_rect(bx, by, bw2, bh2, mix(nc, rgb(0, 0, 0), 0.55));
                c.rect(bx, by, bw2, bh2, nc);
                let mut k = 0;
                while k < bw2 - 4 {
                    c.fill_rect(bx + 2 + k, by + 2, 1, bh2 - 4, mix(nc, rgb(255, 255, 255), 0.4));
                    k += 2;
                }
                glow.fill_rect(bx - 1, by - 1, bw2 + 2, bh2 + 2, nc);
            }
        }
        x += bw + if rnd.next(4) == 0 { rnd.next(3) } else { 0 };
    }
}

// ---------------- azotea con gato ----------------

fn rooftop(c: &mut Canvas, glow: &mut Canvas, period: &str, rnd: &mut NetRandom) {
    let (w, h) = (c.w, c.h);
    #[rustfmt::skip]
    let (top, mid, low, cloud_dark, cloud_mid, cloud_rim, far, mid_c, near, wall, win, sun, lights, stars, moon_on) = match period {
        "amanecer" => (rgb(62, 86, 150), rgb(176, 150, 196), rgb(255, 196, 160), rgb(96, 88, 140), rgb(160, 128, 170), rgb(255, 196, 150),
            rgb(150, 136, 180), rgb(96, 84, 130), rgb(52, 44, 76), rgb(70, 54, 78), rgb(255, 214, 150), rgb(255, 232, 180), 0.25f32, false, false),
        "dia" => (rgb(70, 140, 222), rgb(132, 186, 240), rgb(206, 230, 250), rgb(170, 188, 220), rgb(222, 232, 248), rgb(255, 255, 255),
            rgb(150, 176, 210), rgb(104, 124, 162), rgb(66, 74, 104), rgb(110, 76, 70), rgb(255, 226, 170), rgb(255, 252, 230), 0.04, false, false),
        "atardecer" => (rgb(64, 112, 150), rgb(150, 116, 160), rgb(250, 120, 120), rgb(66, 58, 92), rgb(116, 84, 120), rgb(246, 120, 128),
            rgb(136, 104, 150), rgb(78, 66, 104), rgb(40, 34, 58), rgb(56, 42, 62), rgb(255, 204, 140), rgb(255, 210, 160), 0.45, false, false),
        _ => (rgb(10, 14, 40), rgb(30, 36, 80), rgb(70, 62, 120), rgb(24, 26, 58), rgb(42, 46, 90), rgb(120, 130, 190),
            rgb(52, 52, 100), rgb(30, 30, 64), rgb(18, 18, 40), rgb(30, 24, 44), rgb(255, 196, 120), rgb(230, 236, 255), 0.8, true, true),
    };
    let horizon = (h as f32 * 0.70) as i32;
    for y in 0..h {
        let t = y as f32 / horizon as f32;
        for x in 0..w {
            c.set(x, y, if t < 0.55 { dither(top, mid, t / 0.55, x, y, 12) } else { dither(mid, low, ((t - 0.55) / 0.45).min(1.0), x, y, 12) });
        }
    }
    if stars || period == "atardecer" {
        for _ in 0..w * h / if stars { 90 } else { 400 } {
            let x = rnd.next(w);
            let y = rnd.next((horizon as f32 * 0.55) as i32);
            let b = 150 + rnd.next(100);
            c.set(x, y, rgb(b, b, (b + 20).min(255)));
            if stars && rnd.next(14) == 0 {
                for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                    c.set(x + dx, y + dy, rgb(b, b, b));
                }
            }
        }
    }
    // sol o luna
    let sx = w as f32 * 0.30;
    let sy = if moon_on { h as f32 * 0.18 } else if period == "dia" { h as f32 * 0.16 } else { horizon as f32 - h as f32 * 0.06 };
    let sr = if moon_on { h as f32 * 0.05 } else { h as f32 * 0.07 };
    let mut y = (sy - sr * 4.0) as i32;
    while y as f32 <= sy + sr * 4.0 {
        let mut x = (sx - sr * 4.0) as i32;
        while x as f32 <= sx + sr * 4.0 {
            let (fx, fy) = (x as f32, y as f32);
            let d = ((fx - sx) * (fx - sx) + (fy - sy) * (fy - sy)).sqrt();
            if d <= sr {
                let crescent = moon_on && (fx - sx + sr * 0.4) * (fx - sx + sr * 0.4) + (fy - sy - sr * 0.2) * (fy - sy - sr * 0.2) < sr * sr * 0.5;
                c.set(x, y, if crescent { mix(sun, top, 0.15) } else { sun });
                glow.blend(x, y, sun, 0.5);
            } else if d < sr * 4.0 {
                glow.blend(x, y, sun, 0.22 * (1.0 - d / (sr * 4.0)));
            }
            x += 1;
        }
        y += 1;
    }
    // nubes
    let ox = rnd.next_double() as f32 * 50.0;
    let oy = rnd.next_double() as f32 * 50.0;
    let dens = |x: i32, y: i32| -> f32 {
        let band = 1.0 - (y as f32 / horizon as f32 - 0.32).abs() * 2.4;
        let band2 = 1.0 - (y as f32 / horizon as f32 - 0.72).abs() * 6.0;
        let n = fbm(x as f32 * 0.012 + ox, y as f32 * 0.045 + oy);
        band.max(band2 * 0.8) * n
    };
    let dir = if period == "dia" { -1 } else { 1 };
    for y in 0..horizon {
        for x in 0..w {
            let d = dens(x, y);
            if d < 0.36 {
                continue;
            }
            let lit = dens(x, y + 3 * dir) < 0.36 || dens(x, y + 2 * dir) < 0.36 || dens(x, y + dir) < 0.36;
            let shade = d > 0.5;
            let col = if lit { cloud_rim } else if shade { cloud_dark } else { dither(cloud_mid, cloud_dark, (d - 0.36) / 0.14, x, y, 3) };
            c.set(x, y, col);
            if lit && period != "dia" {
                glow.blend(x, y, cloud_rim, 0.18);
            } else {
                glow.clear(x, y, 1, 1);
            }
        }
    }
    // ciudad lejana y media
    let far_base = horizon + 2;
    let mid_base = horizon + (h as f32 * 0.08) as i32;
    towers(c, glow, rnd, far_base, 0.06, 0.20, 4, 10, mix(far, low, 0.15), lights * 0.35, win, 0.35);
    c.fill_rect(0, far_base, w, h - far_base, mix(far, low, 0.05));
    glow.clear(0, far_base, w, h - far_base);
    towers(c, glow, rnd, mid_base, 0.06, 0.16, 6, 14, mid_c, lights * 0.7, win, 0.12);
    c.fill_rect(0, mid_base, w, h - mid_base, mid_c);
    glow.clear(0, mid_base, w, h - mid_base);
    // azoteas cercanas
    let x0 = (w as f32 * 0.36) as i32;
    let mut rx = x0;
    while rx < w {
        let bw = 14 + rnd.next(34);
        let bh = (h as f32 * (0.02 + 0.16 * rnd.next_double().powf(1.3) as f32)) as i32;
        let ty = h - (h as f32 * 0.14) as i32 - bh;
        let col = mix(near, rgb(0, 0, 0), rnd.next_double() as f32 * 0.2);
        c.fill_rect(rx, ty, bw, h - ty, col);
        glow.clear(rx, ty, bw, h - ty);
        c.fill_rect(rx, ty, bw, 1, mix(col, low, 0.25));
        let what = rnd.next(5);
        if what == 0 && bw > 14 {
            let tx = rx + 3 + rnd.next((bw - 12).max(1));
            water_tank(c, tx, ty, col, low);
        } else if what == 1 {
            let ax = rx + bw / 2;
            c.fill_rect(ax, ty - 9, 1, 9, col);
            c.fill_rect(ax - 3, ty - 7, 7, 1, col);
            c.fill_rect(ax - 2, ty - 5, 5, 1, col);
        }
        let mut wy = ty + 4;
        while wy < h - 2 {
            let mut wx = rx + 3;
            while wx < rx + bw - 4 {
                if rnd.next_double() < lights as f64 * 0.32 + 0.03 {
                    c.fill_rect(wx, wy, 3, 2, win);
                    c.set(wx + 2, wy + 1, mix(win, col, 0.4));
                    if rnd.next(3) == 0 {
                        glow.fill_rect(wx - 1, wy - 1, 5, 4, win);
                    }
                }
                wx += 6;
            }
            wy += 6;
        }
        rx += bw + rnd.next(3);
    }
    // edificio de enfrente: ladrillo, cornisa, gato y ventana con luz
    let bx1 = (w as f32 * 0.36) as i32;
    let roof_y = (h as f32 * 0.66) as i32;
    for y in roof_y..h {
        for x in 0..bx1 {
            let mortar_row = (y - roof_y) % 4 == 0;
            let mortar_col = ((x + (((y - roof_y) / 4) % 2) * 4) % 8) == 0;
            let bc = if mortar_row || mortar_col { mix(wall, rgb(0, 0, 0), 0.25) } else { mix(wall, rgb(255, 255, 255), hash(x / 8, y / 4) * 0.06) };
            c.set(x, y, bc);
        }
    }
    glow.clear(0, roof_y, bx1, h - roof_y);
    c.fill_rect(0, roof_y - 4, bx1 + 3, 4, mix(wall, rgb(0, 0, 0), 0.1));
    c.fill_rect(0, roof_y - 4, bx1 + 3, 1, mix(wall, low, 0.45));
    c.fill_rect(bx1 + 2, roof_y - 4, 1, 4, mix(wall, low, 0.3));
    for x in 0..bx1 {
        c.blend(x, roof_y, rgb(0, 0, 0), 0.35);
    }
    // aire acondicionado y antena de TV
    let (acx, acw, ach) = ((w as f32 * 0.04) as i32, 22, 18);
    c.fill_rect(acx, roof_y - 4 - ach, acw, ach, mix(wall, rgb(120, 120, 130), 0.4));
    let mut k = 3;
    while k < ach - 3 {
        c.fill_rect(acx + 3, roof_y - 4 - ach + k, acw - 6, 1, mix(wall, rgb(0, 0, 0), 0.2));
        k += 2;
    }
    c.fill_rect(acx, roof_y - 4 - ach, acw, 1, mix(wall, low, 0.5));
    let tx = acx + 8;
    c.fill_rect(tx, roof_y - 4 - ach - 30, 1, 30, mix(wall, rgb(0, 0, 0), 0.3));
    for k in 0..5 {
        let len = 12 - k * 2;
        c.fill_rect(tx - len / 2, roof_y - 4 - ach - 28 + k * 4, len, 1, mix(wall, rgb(0, 0, 0), 0.3));
    }
    cat(c, bx1 - 16, roof_y - 4, mix(near, rgb(0, 0, 0), 0.6));
    // ventana con luz calida
    let wx0 = (w as f32 * 0.14) as i32;
    let wy0 = roof_y + (h as f32 * 0.12) as i32;
    let (ww, wh) = (34, h - wy0 + 2);
    c.fill_rect(wx0 - 2, wy0 - 2, ww + 4, wh, mix(wall, rgb(0, 0, 0), 0.4));
    for y in wy0..h {
        for x in wx0..wx0 + ww {
            c.set(x, y, dither(mix(win, rgb(255, 255, 255), 0.25), win, (y - wy0) as f32 / wh.max(1) as f32, x, y, 4));
        }
    }
    c.fill_rect(wx0 + ww / 2 - 1, wy0, 2, wh, mix(wall, rgb(0, 0, 0), 0.4));
    c.fill_rect(wx0, wy0 + 12, ww, 2, mix(wall, rgb(0, 0, 0), 0.4));
    glow.fill_rect(wx0 - 6, wy0 - 6, ww + 12, wh + 6, win);
}

#[allow(clippy::too_many_arguments)]
fn towers(c: &mut Canvas, glow: &mut Canvas, rnd: &mut NetRandom, base_y: i32, min_h: f32, max_h: f32, min_w: i32, max_w: i32, body: C, lights: f32, win: C, spire: f32) {
    let (w, h) = (c.w, c.h);
    let mut x = -rnd.next(max_w);
    while x < w {
        let bw = min_w + rnd.next(max_w - min_w + 1);
        let bh = (h as f32 * (min_h + (max_h - min_h) * rnd.next_double().powf(1.6) as f32)) as i32;
        let top = base_y - bh;
        let col = mix(body, rgb(0, 0, 0), rnd.next_double() as f32 * 0.15);
        c.fill_rect(x, top, bw, bh, col);
        glow.clear(x, top, bw, bh);
        if rnd.next_double() < spire as f64 && bh as f32 > h as f32 * 0.1 {
            let s1 = (bw * 2 / 3).max(2);
            let s2 = (bw / 3).max(1);
            let sh = 2 + rnd.next(4);
            c.fill_rect(x + (bw - s1) / 2, top - sh, s1, sh, col);
            c.fill_rect(x + (bw - s2) / 2, top - sh * 2, s2, sh, col);
            let nx = x + bw / 2;
            let ny = top - sh * 2 - 8 - rnd.next(10);
            c.fill_rect(nx, ny, 1, 8 + 10, col);
        }
        c.fill_rect(x, top, 1, bh, mix(col, rgb(255, 255, 255), 0.06));
        let mut wy = top + 2;
        while wy < base_y - 1 {
            let mut wx = x + 1;
            while wx < x + bw - 1 {
                if rnd.next_double() < lights as f64 * 0.5 {
                    let wc = mix(win, col, rnd.next_double() as f32 * 0.45);
                    c.set(wx, wy, wc);
                    if rnd.next(5) == 0 {
                        glow.blend(wx, wy, wc, 0.35);
                    }
                }
                wx += 2;
            }
            wy += 3;
        }
        x += bw;
    }
}

fn water_tank(c: &mut Canvas, x: i32, roof: i32, col: C, light: C) {
    let dark = mix(col, rgb(0, 0, 0), 0.2);
    c.fill_rect(x + 1, roof - 4, 1, 4, dark);
    c.fill_rect(x + 7, roof - 4, 1, 4, dark);
    c.fill_rect(x, roof - 12, 9, 8, col);
    c.fill_rect(x + 1, roof - 14, 7, 2, col);
    c.fill_rect(x + 3, roof - 15, 3, 1, col);
    c.fill_rect(x, roof - 12, 1, 8, mix(col, light, 0.25));
    c.fill_rect(x, roof - 9, 9, 1, dark);
    c.fill_rect(x, roof - 6, 9, 1, dark);
}

/// gato sentado de espaldas, con la cola colgando por la orilla
fn cat(c: &mut Canvas, x: i32, ledge_y: i32, col: C) {
    const SPRITE: [&str; 14] = [
        "..X....X..", "..XX..XX..", "..XXXXXX..", "..XXXXXX..", "..XXXXXX..", "...XXXX...", "..XXXXXX..",
        ".XXXXXXXX.", ".XXXXXXXX.", "XXXXXXXXXX", "XXXXXXXXXX", "XXXXXXXXXX", "XXXXXXXXXX", ".XXXXXXXX.",
    ];
    let sh = SPRITE.len() as i32;
    for (y, row) in SPRITE.iter().enumerate() {
        for (k, ch) in row.chars().enumerate() {
            if ch == 'X' {
                c.set(x + k as i32, ledge_y - sh + y as i32, col);
            }
        }
    }
    let tail = [0, 1, 1, 1, 2, 2, 2, 1, 1, 0];
    for (i, t) in tail.iter().enumerate() {
        c.set(x + 9 + t, ledge_y + i as i32, col);
        c.set(x + 10 + t, ledge_y + i as i32, col);
    }
}

// ---------------- ciudad y montaña ----------------

fn mountain(c: &mut Canvas, glow: &mut Canvas, period: &str, rnd: &mut NetRandom) {
    let (w, h) = (c.w, c.h);
    #[rustfmt::skip]
    let (top, low, mtn, snow, snow_shade, city_c, city_dark, win, tree, tree_dark, ground, water, maple, maple_dark, lamp, lights, stars, lamp_on) = match period {
        "amanecer" => (rgb(92, 96, 170), rgb(250, 182, 170), rgb(150, 126, 176), rgb(255, 226, 222), rgb(196, 170, 206),
            rgb(132, 112, 170), rgb(96, 80, 138), rgb(255, 214, 150), rgb(78, 70, 124), rgb(56, 50, 98),
            rgb(70, 62, 112), rgb(120, 110, 170), rgb(236, 110, 90), rgb(170, 60, 70), rgb(255, 214, 120), 0.3f32, false, true),
        "dia" => (rgb(84, 156, 226), rgb(196, 226, 248), rgb(110, 136, 178), rgb(250, 252, 255), rgb(196, 214, 236),
            rgb(150, 168, 200), rgb(116, 132, 170), rgb(220, 236, 250), rgb(70, 130, 96), rgb(46, 96, 74),
            rgb(84, 120, 96), rgb(110, 170, 210), rgb(236, 96, 64), rgb(176, 52, 46), rgb(255, 230, 170), 0.03, false, false),
        "atardecer" => (rgb(70, 50, 120), rgb(255, 150, 96), rgb(120, 76, 120), rgb(255, 196, 160), rgb(176, 120, 150),
            rgb(110, 76, 130), rgb(80, 54, 104), rgb(255, 200, 120), rgb(64, 44, 92), rgb(46, 32, 72),
            rgb(58, 40, 84), rgb(150, 90, 130), rgb(240, 90, 60), rgb(160, 40, 50), rgb(255, 210, 110), 0.5, false, true),
        _ => (rgb(30, 26, 72), rgb(96, 82, 160), rgb(70, 62, 126), rgb(150, 140, 200), rgb(104, 96, 162),
            rgb(72, 64, 132), rgb(52, 46, 104), rgb(255, 196, 110), rgb(46, 40, 96), rgb(34, 30, 76),
            rgb(40, 34, 84), rgb(60, 52, 116), rgb(220, 70, 50), rgb(120, 30, 46), rgb(255, 220, 110), 0.75, true, true),
    };
    let horizon = (h as f32 * 0.58) as i32;
    for y in 0..h {
        for x in 0..w {
            c.set(x, y, dither(top, low, y as f32 / horizon as f32, x, y, 12));
        }
    }
    if stars {
        for _ in 0..w * h / 120 {
            let x = rnd.next(w);
            let y = rnd.next((horizon as f32 * 0.7) as i32);
            let b = 160 + rnd.next(90);
            c.set(x, y, rgb(b, b - 10, (b + 30).min(255)));
        }
    }
    // montaña
    let (peak_x, peak_y, base_y, half) = (w as f32 * 0.40, h as f32 * 0.09, horizon as f32 + h as f32 * 0.02, w as f32 * 0.40);
    for x in 0..w {
        let dx = (x as f32 - peak_x).abs() / half;
        let ridge = peak_y + (base_y - peak_y) * (dx * (0.9 + 0.1 * dx)).min(1.0) + (fbm(x as f32 * 0.06, 3.3) - 0.5) * 5.0 * (dx * 3.0).min(1.0);
        let left = (x as f32) < peak_x;
        let snow_y = peak_y + (base_y - peak_y) * (0.36 + (fbm(x as f32 * 0.09, 9.0) - 0.5) * 0.22);
        let mut y = ridge as i32;
        while (y as f32) < base_y {
            let k = ((y as f32 - peak_y) / (base_y - peak_y)).min(1.0);
            let mut col;
            if (y as f32) < snow_y {
                col = if left { snow } else { snow_shade };
                if !left && (x + y) % 3 == 0 {
                    col = snow;
                }
                if left && (x - y) % 7 == 0 && y as f32 > peak_y + 6.0 {
                    col = snow_shade;
                }
            } else {
                col = dither(mix(mtn, snow_shade, if left { 0.3 } else { 0.1 }), mix(mtn, low, 0.4), k, x, y, 6);
                if !left && (x + y) % 4 == 0 {
                    col = mix(col, rgb(0, 0, 0), 0.1);
                }
                if (y as f32) < snow_y + 4.0 && hash(x, y) > 0.6 {
                    col = snow_shade;
                }
            }
            c.set(x, y, col);
            y += 1;
        }
    }
    // ciudad
    towers(c, glow, rnd, horizon + (h as f32 * 0.10) as i32, 0.10, 0.34, 8, 18, city_c, lights, win, 0.08);
    let city_base = horizon + (h as f32 * 0.10) as i32;
    c.fill_rect(0, city_base, w, h - city_base, city_dark);
    glow.clear(0, city_base, w, h - city_base);
    let wall_y = city_base + (h as f32 * 0.03) as i32;
    c.fill_rect(0, wall_y, w, 3, mix(city_dark, low, 0.25));
    let mut x = 0;
    while x < w {
        c.fill_rect(x, wall_y - 4, 1, 4, mix(city_dark, low, 0.2));
        x += 6;
    }
    c.fill_rect(0, wall_y - 4, w, 1, mix(city_dark, low, 0.2));
    // estanque
    let pond_y = (h as f32 * 0.80) as i32;
    for y in wall_y + 3..h {
        for x in 0..w {
            if y < pond_y {
                c.set(x, y, dither(ground, city_dark, (pond_y - y) as f32 / (pond_y - wall_y) as f32, x, y, 4));
                continue;
            }
            let mut col = dither(water, mix(water, rgb(0, 0, 0), 0.35), (y - pond_y) as f32 / (h - pond_y) as f32, x, y, 6);
            if hash(x / 6, y) > 0.93 {
                col = mix(col, low, 0.4);
            }
            c.set(x, y, col);
        }
    }
    glow.clear(0, wall_y, w, h - wall_y);
    round_tree(c, (w as f32 * 0.10) as i32, pond_y, 22, tree, tree_dark, low);
    round_tree(c, (w as f32 * 0.30) as i32, pond_y + 2, 28, tree, tree_dark, low);
    round_tree(c, (w as f32 * 0.50) as i32, pond_y, 17, tree, tree_dark, low);
    // isla de roca con el farol
    let rock_x = (w as f32 * 0.68) as i32;
    for y in (h as f32 * 0.70) as i32..h {
        for x in rock_x..w {
            let edge = rock_x as f32 + (h - y) as f32 * 0.35 + (fbm(x as f32 * 0.1, y as f32 * 0.1) - 0.5) * 10.0;
            if (x as f32) < edge {
                continue;
            }
            c.set(x, y, dither(tree_dark, mix(tree_dark, rgb(0, 0, 0), 0.3), (y as f32 - h as f32 * 0.7) / (h as f32 * 0.3), x, y, 4));
        }
    }
    lantern(c, glow, (w as f32 * 0.80) as i32, (h as f32 * 0.74) as i32, mix(tree_dark, low, 0.15), lamp, lamp_on);
    // juncos
    let reed_y = (h as f32 * 0.93) as i32;
    for _ in 0..9 {
        let rx = (w as f32 * 0.70) as i32 + rnd.next((w as f32 * 0.28) as i32);
        let rh = 10 + rnd.next(16);
        for k in 0..rh {
            c.set(rx + if k > rh - 4 { 0 } else { (k / 6) % 2 }, reed_y - k, tree_dark);
        }
        c.fill_rect(rx, reed_y - rh - 4, 2, 5, mix(tree_dark, maple, 0.25));
    }
    // arce
    let trunk_x = (w as f32 * 0.93) as i32;
    let bark = mix(tree_dark, rgb(58, 36, 30), 0.55);
    for y in (h as f32 * 0.18) as i32..(h as f32 * 0.76) as i32 {
        let bend = ((y as f32 * 0.05) as f64).sin() as f32 * 3.0;
        c.fill_rect(trunk_x + bend as i32 - 4, y, 9, 1, bark);
    }
    for k in 0..40 {
        c.fill_rect(trunk_x - k, (h as f32 * 0.24) as i32 + k / 3, 3, 3, bark);
    }
    let blobs: [[f32; 3]; 6] = [[0.86, 0.04, 0.16], [0.74, 0.10, 0.12], [0.97, 0.12, 0.12], [0.80, 0.20, 0.10], [0.66, 0.04, 0.09], [0.92, 0.24, 0.08]];
    for y in 0..(h as f32 * 0.42) as i32 {
        for x in (w as f32 * 0.52) as i32..w {
            let mut best = 9f32;
            for b in &blobs {
                let (bx, by, br) = (w as f32 * b[0], h as f32 * b[1], h as f32 * b[2] * 1.15);
                best = best.min(((x as f32 - bx).powi(2) + (y as f32 - by).powi(2) * 1.3) / (br * br));
            }
            let n = fbm(x as f32 * 0.045, y as f32 * 0.045);
            let v = best + (0.5 - n) * 0.5;
            if v > 1.0 {
                continue;
            }
            let rim = v > 0.82 && fbm(x as f32 * 0.045, (y - 3) as f32 * 0.045) > 0.45;
            let col = if v > 0.78 {
                if rim { mix(maple, rgb(255, 220, 160), 0.3) } else { maple }
            } else if n > 0.56 {
                maple
            } else if n > 0.44 {
                mix(maple, maple_dark, 0.5)
            } else {
                maple_dark
            };
            c.set(x, y, col);
            if col == maple || rim {
                glow.blend(x, y, maple, if period == "dia" { 0.04 } else { 0.2 });
            }
        }
    }
}

fn round_tree(c: &mut Canvas, cx: i32, base_y: i32, r: i32, col: C, dark: C, light: C) {
    let trunk_h = r / 3 + 2;
    c.fill_rect(cx - 2, base_y - trunk_h - 4, 5, trunk_h + 4, dark);
    let cy = base_y - trunk_h - (r as f32 * 0.7) as i32;
    let lobes: [[f32; 3]; 5] = [[0.0, 0.0, 1.0], [-0.55, 0.2, 0.7], [0.55, 0.2, 0.7], [-0.25, -0.45, 0.65], [0.3, -0.4, 0.6]];
    let rf = r as f32;
    for y in cy - r - 4..=cy + (rf * 1.2) as i32 {
        for x in cx - (rf * 1.4) as i32..=cx + (rf * 1.4) as i32 {
            let mut inside = false;
            for l in &lobes {
                let (lx, ly, lr) = (cx as f32 + l[0] * rf, cy as f32 + l[1] * rf, l[2] * rf);
                let d = ((x as f32 - lx).powi(2) + (y as f32 - ly).powi(2)) / (lr * lr);
                if d < 1.0 {
                    inside = true;
                }
            }
            if !inside {
                continue;
            }
            let (ny, nx) = ((y - cy) as f32 / rf, (x - cx) as f32 / rf);
            let mut cc = dither(col, dark, (ny + 0.1) * 1.4, x, y, 3);
            if nx < -0.1 && ny < -0.1 && hash(x / 2, y / 2) > 0.55 {
                cc = mix(col, light, 0.18);
            }
            if ny > 0.1 && hash(x, y) > 0.8 {
                cc = dark;
            }
            c.set(x, y, cc);
        }
    }
}

/// farol de piedra japones: base, poste, caja de luz y techito
fn lantern(c: &mut Canvas, glow: &mut Canvas, x: i32, base_y: i32, stone: C, light: C, on: bool) {
    let dark = mix(stone, rgb(0, 0, 0), 0.3);
    c.fill_rect(x - 6, base_y - 3, 13, 3, dark);
    c.fill_rect(x - 2, base_y - 22, 5, 19, stone);
    c.fill_rect(x - 5, base_y - 25, 11, 3, dark);
    c.fill_rect(x - 4, base_y - 35, 9, 10, if on { light } else { mix(stone, light, 0.3) });
    c.fill_rect(x - 4, base_y - 35, 1, 10, dark);
    c.fill_rect(x + 4, base_y - 35, 1, 10, dark);
    c.fill_rect(x - 8, base_y - 38, 17, 3, dark);
    c.fill_rect(x - 6, base_y - 40, 13, 2, dark);
    c.fill_rect(x - 1, base_y - 43, 3, 3, dark);
    if on {
        c.fill_rect(x - 2, base_y - 33, 5, 6, mix(light, rgb(255, 255, 255), 0.5));
        for y in base_y - 60..base_y + 20 {
            for xx in x - 40..x + 40 {
                let d = (((xx - x) * (xx - x) + (y - (base_y - 30)) * (y - (base_y - 30))) as f32).sqrt();
                if d < 40.0 {
                    glow.blend(xx, y, light, 0.55 * (1.0 - d / 40.0));
                }
            }
        }
    }
}
