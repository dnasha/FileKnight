//! Simple vector art drawn with egui's painter: castle, hydra, knight, and the
//! landscape banner on the Castle page.
//!
//! Each piece is drawn in a normalised 0..1 box mapped onto a `Rect`, so the
//! same drawing works as a big banner or a small nav icon. Below ~60 px tall
//! the fine detail is skipped.

use crate::theme::*;
use egui::epaint::Mesh;
use egui::{pos2, vec2, Color32, Painter, Pos2, Rect, Shape, Stroke};
use std::f32::consts::TAU;

// ------------------------------------------------------------------ helpers

fn lerp(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_unmultiplied(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()), l(a.a(), b.a()))
}

fn shade(c: Color32, f: f32) -> Color32 {
    if f >= 1.0 { lerp(c, Color32::WHITE, (f - 1.0).min(1.0)) } else { lerp(Color32::BLACK, c, f.max(0.0)) }
}

fn alpha(c: Color32, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)
}

fn bezier(p: [Pos2; 4], t: f32) -> Pos2 {
    let u = 1.0 - t;
    let v = p[0].to_vec2() * (u * u * u) + p[1].to_vec2() * (3.0 * u * u * t) + p[2].to_vec2() * (3.0 * u * t * t) + p[3].to_vec2() * (t * t * t);
    v.to_pos2()
}

/// Rectangle with a vertical (top→bottom) or horizontal (left→right) gradient.
fn grad(p: &Painter, r: Rect, a: Color32, b: Color32, vertical: bool) {
    let mut m = Mesh::default();
    let (c_tl, c_tr, c_br, c_bl) = if vertical { (a, a, b, b) } else { (a, b, b, a) };
    m.colored_vertex(r.left_top(), c_tl);
    m.colored_vertex(r.right_top(), c_tr);
    m.colored_vertex(r.right_bottom(), c_br);
    m.colored_vertex(r.left_bottom(), c_bl);
    m.add_triangle(0, 1, 2);
    m.add_triangle(0, 2, 3);
    p.add(Shape::mesh(m));
}

/// A tapered tube along `pts`: radius goes from `r0` to `r1`.
fn tube(p: &Painter, pts: &[Pos2], r0: f32, r1: f32, c: Color32) {
    let n = pts.len().max(2) as f32 - 1.0;
    for (i, q) in pts.iter().enumerate() {
        p.circle_filled(*q, r0 + (r1 - r0) * i as f32 / n, c);
    }
}

fn sample(b: [Pos2; 4], n: usize) -> Vec<Pos2> {
    (0..=n).map(|i| bezier(b, i as f32 / n as f32)).collect()
}

/// Convex polygon in pixels; winding is normalised for clean anti-aliasing.
fn convex(p: &Painter, mut pts: Vec<Pos2>, fill: Color32, stroke: Stroke) {
    let area: f32 = (0..pts.len())
        .map(|i| {
            let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
            a.x * b.y - b.x * a.y
        })
        .sum();
    if area < 0.0 {
        pts.reverse();
    }
    p.add(Shape::convex_polygon(pts, fill, stroke));
}

struct Canvas<'a> {
    p: &'a Painter,
    r: Rect,
}

impl Canvas<'_> {
    fn at(&self, x: f32, y: f32) -> Pos2 {
        pos2(self.r.left() + x * self.r.width(), self.r.top() + y * self.r.height())
    }
    /// Scale a length given as a fraction of the box height.
    fn s(&self, v: f32) -> f32 {
        v * self.r.height()
    }
    fn bx(&self, x0: f32, y0: f32, x1: f32, y1: f32) -> Rect {
        Rect::from_min_max(self.at(x0, y0), self.at(x1, y1))
    }
    fn rect(&self, x0: f32, y0: f32, x1: f32, y1: f32, c: Color32) {
        self.p.rect_filled(self.bx(x0, y0, x1, y1), 0.0, c);
    }
    fn vgrad(&self, x0: f32, y0: f32, x1: f32, y1: f32, a: Color32, b: Color32) {
        grad(self.p, self.bx(x0, y0, x1, y1), a, b, true);
    }
    fn hgrad(&self, x0: f32, y0: f32, x1: f32, y1: f32, a: Color32, b: Color32) {
        grad(self.p, self.bx(x0, y0, x1, y1), a, b, false);
    }
    fn poly(&self, pts: &[(f32, f32)], fill: Color32, stroke: Stroke) {
        convex(self.p, pts.iter().map(|&(x, y)| self.at(x, y)).collect(), fill, stroke);
    }
    fn circle(&self, x: f32, y: f32, r: f32, c: Color32) {
        self.p.circle_filled(self.at(x, y), self.s(r), c);
    }
    fn line(&self, a: (f32, f32), b: (f32, f32), w: f32, c: Color32) {
        self.p.line_segment([self.at(a.0, a.1), self.at(b.0, b.1)], Stroke::new(self.s(w).max(1.0), c));
    }
    fn ellipse(&self, cx: f32, cy: f32, rx: f32, ry: f32, c: Color32, stroke: Stroke) {
        let center = self.at(cx, cy);
        let (rx, ry) = (self.s(rx), self.s(ry));
        let pts = (0..32).map(|i| {
            let a = i as f32 / 32.0 * TAU;
            center + vec2(a.cos() * rx, a.sin() * ry)
        });
        convex(self.p, pts.collect(), c, stroke);
    }
    /// Rectangle topped with a semicircle (doors, windows).
    fn arch(&self, x0: f32, x1: f32, top: f32, bottom: f32, c: Color32) {
        let r = (x1 - x0) * self.r.width() / 2.0;
        let a = self.at(x0, top);
        self.p.rect_filled(Rect::from_min_max(a + vec2(0.0, r), self.at(x1, bottom)), 0.0, c);
        self.p.circle_filled(pos2((self.at(x0, 0.0).x + self.at(x1, 0.0).x) / 2.0, a.y + r), r, c);
    }
    /// Crenellated top edge (merlons) along y between x0..x1.
    #[allow(clippy::too_many_arguments)]
    fn merlons(&self, x0: f32, x1: f32, y: f32, h: f32, n: usize, c: Color32, hi: Color32) {
        let w = (x1 - x0) / (2 * n - 1) as f32;
        for i in 0..n {
            let x = x0 + i as f32 * 2.0 * w;
            self.rect(x, y - h, x + w, y + 0.002, c);
            self.rect(x, y - h, x + w * 0.35, y, hi);
        }
    }
    fn bricks(&self, x0: f32, y0: f32, x1: f32, y1: f32, rows: usize, c: Color32) {
        let h = (y1 - y0) / rows as f32;
        let bw = h * 1.9 * self.r.height() / self.r.width();
        for k in 1..rows {
            let y = y0 + k as f32 * h;
            self.line((x0, y), (x1, y), 0.003, c);
        }
        for k in 0..rows {
            let y = y0 + k as f32 * h;
            let mut x = x0 + if k % 2 == 0 { bw * 0.5 } else { bw };
            while x < x1 - 0.005 {
                self.line((x, y), (x, y + h), 0.003, c);
                x += bw;
            }
        }
    }
}

/// Fit a box of the given aspect (w/h) centred inside `r`.
pub fn fit(r: Rect, aspect: f32) -> Rect {
    let (w, h) = if r.width() / r.height() > aspect { (r.height() * aspect, r.height()) } else { (r.width(), r.width() / aspect) };
    Rect::from_center_size(r.center(), vec2(w, h))
}

/// A pennant waving in the wind, drawn as thin convex strips.
fn pennant(p: &Painter, pole_top: Pos2, len: f32, h: f32, t: f32, phase: f32, c: Color32) {
    let n = 10;
    let pt = |k: usize, side: f32| {
        let f = k as f32 / n as f32;
        let wave = (t * 4.0 + phase - f * 4.0).sin() * h * 0.35 * f;
        pos2(pole_top.x + f * len, pole_top.y + h / 2.0 + wave + side * h / 2.0 * (1.0 - f * 0.85))
    };
    for k in 0..n {
        let tone = if k % 2 == 0 { c } else { shade(c, 0.88) };
        convex(p, vec![pt(k, -1.0), pt(k + 1, -1.0), pt(k + 1, 1.0), pt(k, 1.0)], tone, Stroke::NONE);
    }
}

fn flame(p: &Painter, base: Pos2, size: f32, t: f32, seed: f32) {
    let flick = (t * 11.0 + seed).sin() * 0.12 + (t * 17.0 + seed * 2.0).sin() * 0.08;
    p.circle_filled(base + vec2(0.0, -size * 0.4), size * (2.6 + flick * 2.0), Color32::from_rgba_unmultiplied(255, 170, 60, 28));
    p.circle_filled(base + vec2(0.0, -size * 0.4), size * (1.4 + flick), Color32::from_rgba_unmultiplied(255, 170, 60, 40));
    let tip = base + vec2(flick * size, -size * (1.9 + flick));
    convex(p, vec![base + vec2(-size * 0.55, 0.0), tip, base + vec2(size * 0.55, 0.0), base + vec2(0.0, size * 0.5)], Color32::from_rgb(0xf0, 0x7a, 0x22), Stroke::NONE);
    let tip2 = base + vec2(flick * size * 0.6, -size * (1.1 + flick * 0.5));
    convex(p, vec![base + vec2(-size * 0.3, 0.0), tip2, base + vec2(size * 0.3, 0.0), base + vec2(0.0, size * 0.3)], Color32::from_rgb(0xff, 0xd9, 0x6a), Stroke::NONE);
}

// ------------------------------------------------------------------ castle

/// A castle on a hill with towers, pennants, glowing windows and torches.
/// Aspect ~1.6.
pub fn castle(p: &Painter, rect: Rect, t: f32, banner: Color32) {
    let c = Canvas { p, r: rect };
    let detailed = rect.height() > 60.0;
    let dark_slit = Color32::from_rgb(0x24, 0x1d, 0x18);
    let mortar = alpha(Color32::BLACK, 45);

    // Hill and path.
    c.ellipse(0.5, 1.06, 0.98, 0.2, Color32::from_rgb(0x3a, 0x4d, 0x2c), Stroke::NONE);
    c.ellipse(0.47, 1.1, 0.8, 0.17, Color32::from_rgb(0x4b, 0x62, 0x37), Stroke::NONE);
    if detailed {
        c.poly(&[(0.45, 0.93), (0.55, 0.93), (0.63, 1.0), (0.37, 1.0)], Color32::from_rgb(0x9c, 0x86, 0x62), Stroke::NONE);
    }

    // Curtain wall.
    c.vgrad(0.1, 0.56, 0.9, 0.94, STONE, STONE_DARK);
    c.merlons(0.1, 0.9, 0.56, 0.05, 11, STONE, STONE_LIGHT);
    if detailed {
        c.bricks(0.1, 0.58, 0.9, 0.94, 6, mortar);
    }

    // Outer towers: rounded shading, roofs, pennants.
    for (i, (x0, x1)) in [(0.05, 0.24), (0.76, 0.95)].into_iter().enumerate() {
        let mid = (x0 + x1) / 2.0;
        c.hgrad(x0, 0.3, mid, 0.94, STONE_LIGHT, STONE);
        c.hgrad(mid, 0.3, x1, 0.94, STONE, STONE_DARK);
        if detailed {
            c.bricks(x0, 0.34, x1, 0.94, 9, mortar);
        }
        // Corbelled ring.
        c.hgrad(x0 - 0.015, 0.27, x1 + 0.015, 0.33, STONE_LIGHT, STONE_DARK);
        // Roof: lit and shaded halves.
        c.poly(&[(x0 - 0.03, 0.285), (mid, 0.02), (mid, 0.285)], CRIMSON, Stroke::NONE);
        c.poly(&[(mid, 0.02), (x1 + 0.03, 0.285), (mid, 0.285)], shade(CRIMSON, 0.68), Stroke::NONE);
        if detailed {
            for k in 1..4 {
                let y = 0.02 + k as f32 * 0.066;
                let half = (x1 - x0 + 0.06) / 2.0 * (y - 0.02) / 0.265;
                c.line((mid - half, y), (mid + half, y), 0.004, alpha(Color32::BLACK, 50));
            }
            c.arch(mid - 0.012, mid + 0.012, 0.44, 0.54, dark_slit);
            c.arch(mid - 0.012, mid + 0.012, 0.66, 0.76, dark_slit);
        }
        c.circle(mid, 0.02, 0.014, BANNER_GOLD);
        c.line((mid, 0.02), (mid, -0.1), 0.007, STONE_DARK);
        pennant(p, c.at(mid, -0.1), c.s(0.14), c.s(0.06), t, i as f32 * 1.7, banner);
    }

    // Keep with a central turret.
    c.hgrad(0.34, 0.24, 0.5, 0.94, STONE_LIGHT, shade(STONE_LIGHT, 0.92));
    c.hgrad(0.5, 0.24, 0.66, 0.94, shade(STONE_LIGHT, 0.92), STONE);
    c.merlons(0.335, 0.665, 0.24, 0.05, 7, STONE_LIGHT, shade(STONE_LIGHT, 1.15));
    c.hgrad(0.44, 0.06, 0.5, 0.2, STONE_LIGHT, shade(STONE_LIGHT, 0.9));
    c.hgrad(0.5, 0.06, 0.56, 0.2, shade(STONE_LIGHT, 0.9), STONE);
    c.merlons(0.435, 0.565, 0.06, 0.035, 3, STONE_LIGHT, shade(STONE_LIGHT, 1.15));
    c.line((0.5, 0.025), (0.5, -0.14), 0.007, STONE_DARK);
    pennant(p, c.at(0.5, -0.14), c.s(0.2), c.s(0.08), t, 0.6, BANNER_GOLD);
    if detailed {
        c.bricks(0.34, 0.26, 0.66, 0.94, 12, mortar);
        // Glowing windows.
        let glow = 0.8 + 0.2 * (t * 1.7).sin();
        for (x, y) in [(0.41, 0.33), (0.59, 0.33), (0.5, 0.1)] {
            let w = if y < 0.2 { 0.018 } else { 0.022 };
            p.circle_filled(c.at(x, y + 0.04), c.s(0.07 * glow), alpha(BANNER_GOLD, 30));
            c.arch(x - w - 0.008, x + w + 0.008, y - 0.01, y + 0.1, STONE_DARK);
            c.arch(x - w, x + w, y, y + 0.09, Color32::from_rgb(0x3a, 0x25, 0x12));
            c.arch(x - w * 0.7, x + w * 0.7, y + 0.01, y + 0.085, lerp(Color32::from_rgb(0xe8, 0x8a, 0x2a), Color32::from_rgb(0xff, 0xd8, 0x7a), glow));
            c.line((x, y + 0.01), (x, y + 0.09), 0.004, Color32::from_rgb(0x3a, 0x25, 0x12));
        }
    }

    // Gate: stone ring, dark passage, portcullis.
    if detailed {
        c.arch(0.425, 0.575, 0.635, 0.94, STONE_DARK);
    }
    c.arch(0.44, 0.56, 0.67, 0.94, Color32::from_rgb(0x1c, 0x15, 0x10));
    if detailed {
        let lift = 0.02 + 0.02 * (t * 0.4).sin().max(0.0);
        let bars = Color32::from_rgb(0x55, 0x4a, 0x3c);
        for k in 0..5 {
            let x = 0.452 + k as f32 * 0.024;
            c.line((x, 0.69), (x, 0.94 - lift), 0.006, bars);
        }
        for y in [0.74, 0.8, 0.86] {
            c.line((0.444, y - lift), (0.556, y - lift), 0.006, bars);
        }
        // Torches either side.
        for x in [0.405, 0.595] {
            c.line((x, 0.82), (x, 0.74), 0.012, Color32::from_rgb(0x4a, 0x32, 0x1e));
            flame(p, c.at(x, 0.74), c.s(0.022), t, x * 40.0);
        }
    }
}

/// The Castle page banner: sky, hills and the castle. Night in dark mode,
/// day in light mode.
pub fn scene(p: &Painter, r: Rect, t: f32, light: bool) {
    let p = &p.with_clip_rect(r);
    let (sky_top, sky_bot) = if light {
        (Color32::from_rgb(0x7f, 0xad, 0xd8), Color32::from_rgb(0xf2, 0xe4, 0xc4))
    } else {
        (Color32::from_rgb(0x10, 0x14, 0x24), Color32::from_rgb(0x3a, 0x34, 0x40))
    };
    grad(p, r, sky_top, sky_bot, true);
    let (w, h) = (r.width(), r.height());
    let at = |x: f32, y: f32| pos2(r.left() + x * w, r.top() + y * h);

    if light {
        // Sun with soft rays.
        let sun = at(0.86, 0.24);
        for k in 0..3u8 {
            p.circle_filled(sun, h * (0.2 + 0.06 * k as f32), Color32::from_rgba_unmultiplied(255, 240, 200, 40 - k * 10));
        }
        p.circle_filled(sun, h * 0.1, Color32::from_rgb(0xff, 0xf0, 0xb8));
        // Drifting clouds.
        for (i, (x, y, s)) in [(0.12, 0.2, 1.0), (0.42, 0.12, 0.7), (0.66, 0.3, 0.85)].into_iter().enumerate() {
            let x = (x + t * 0.004 * (1.0 + i as f32 * 0.4)) % 1.2 - 0.1;
            let c = at(x, y);
            let u = h * 0.06 * s;
            let white = Color32::from_rgba_unmultiplied(255, 255, 255, 220);
            for (dx, dy, rr) in [(-1.6, 0.3, 0.8), (-0.6, -0.2, 1.1), (0.6, -0.1, 1.0), (1.6, 0.3, 0.75)] {
                p.circle_filled(c + vec2(dx * u, dy * u), rr * u, white);
            }
            p.rect_filled(Rect::from_min_max(c + vec2(-1.6 * u, 0.1 * u), c + vec2(1.6 * u, 1.05 * u)), u * 0.5, white);
        }
    } else {
        for i in 0..70 {
            let x = ((i * 97) % 1000) as f32 / 1000.0;
            let y = ((i * 61) % 560) as f32 / 1000.0;
            let tw = 0.35 + 0.65 * ((t * 1.3 + i as f32 * 0.7).sin() * 0.5 + 0.5);
            let size = if i % 9 == 0 { 1.8 } else { 1.1 };
            p.circle_filled(at(x, y), size, Color32::from_white_alpha((150.0 * tw) as u8));
        }
        let moon = at(0.86, 0.22);
        for k in 0..3u8 {
            p.circle_filled(moon, h * (0.14 + 0.05 * k as f32), Color32::from_rgba_unmultiplied(240, 230, 190, 18 - k * 5));
        }
        p.circle_filled(moon, h * 0.09, Color32::from_rgb(0xf2, 0xe9, 0xc8));
        p.circle_filled(moon + vec2(h * 0.035, -h * 0.025), h * 0.08, lerp(sky_top, sky_bot, 0.22));
    }

    // Distant mountains and rolling hills.
    let far = if light { Color32::from_rgb(0x9d, 0xae, 0xbf) } else { Color32::from_rgb(0x2c, 0x30, 0x42) };
    let snow = if light { Color32::from_rgb(0xf4, 0xf4, 0xf0) } else { Color32::from_rgb(0x55, 0x58, 0x68) };
    for (x, peak, half) in [(0.08, 0.38, 0.16), (0.27, 0.46, 0.2), (0.72, 0.42, 0.18), (0.95, 0.5, 0.17)] {
        convex(p, vec![at(x - half, 0.82), at(x, peak), at(x + half, 0.82)], far, Stroke::NONE);
        let f = 0.06 / (0.82 - peak);
        convex(p, vec![at(x - half * f, peak + 0.06), at(x, peak), at(x + half * f, peak + 0.06)], snow, Stroke::NONE);
    }
    let hill = |cx: f32, cy: f32, rx: f32, ry: f32, col: Color32| {
        let pts = (0..40).map(|i| {
            let a = i as f32 / 40.0 * TAU;
            at(cx + a.cos() * rx, cy + a.sin() * ry)
        });
        convex(p, pts.collect(), col, Stroke::NONE);
    };
    let (h1, h2) = if light {
        (Color32::from_rgb(0x8a, 0xa8, 0x5c), Color32::from_rgb(0x6d, 0x8f, 0x47))
    } else {
        (Color32::from_rgb(0x2a, 0x36, 0x26), Color32::from_rgb(0x22, 0x2d, 0x1f))
    };
    hill(0.15, 1.05, 0.4, 0.32, h1);
    hill(0.88, 1.08, 0.38, 0.34, h1);
    hill(0.5, 1.2, 0.7, 0.36, h2);
    // Little pines.
    let pine = if light { Color32::from_rgb(0x3e, 0x63, 0x34) } else { Color32::from_rgb(0x18, 0x24, 0x18) };
    for (x, s) in [(0.06, 1.0), (0.1, 0.8), (0.2, 0.9), (0.8, 0.85), (0.87, 1.0), (0.93, 0.75)] {
        let base = at(x, 0.86 - 0.02 * s);
        let th = h * 0.13 * s;
        for k in 0..3 {
            let y = base.y - th * (0.25 + 0.28 * k as f32);
            let hw = th * (0.38 - 0.09 * k as f32);
            convex(p, vec![pos2(base.x - hw, y + th * 0.2), pos2(base.x, y - th * 0.3), pos2(base.x + hw, y + th * 0.2)], pine, Stroke::NONE);
        }
    }

    // The castle itself.
    let cr = fit(Rect::from_center_size(at(0.5, 0.56), vec2(w * 0.5, h * 0.74)), 1.6);
    castle(p, cr, t, CRIMSON);

    // Night-time vignette keeps the eye on the castle.
    if !light {
        let edge = w * 0.12;
        grad(p, Rect::from_min_max(r.left_top(), pos2(r.left() + edge, r.bottom())), alpha(Color32::BLACK, 70), Color32::TRANSPARENT, false);
        grad(p, Rect::from_min_max(pos2(r.right() - edge, r.top()), r.right_bottom()), Color32::TRANSPARENT, alpha(Color32::BLACK, 70), false);
    }
}

// ------------------------------------------------------------------- hydra

/// Head-local drawing: `u` forward, `v` down, in units of the head size,
/// mirrored by `dir` and tilted by `rot`.
struct Head<'a> {
    p: &'a Painter,
    o: Pos2,
    s: f32,
    dir: f32,
    rot: f32,
}

impl Head<'_> {
    fn at(&self, u: f32, v: f32) -> Pos2 {
        let (sn, cs) = (self.rot * self.dir).sin_cos();
        let (x, y) = (u * self.dir * self.s, v * self.s);
        self.o + vec2(x * cs - y * sn, x * sn + y * cs)
    }
    fn poly(&self, pts: &[(f32, f32)], fill: Color32, stroke: Stroke) {
        convex(self.p, pts.iter().map(|&(u, v)| self.at(u, v)).collect(), fill, stroke);
    }
    fn ellipse(&self, cu: f32, cv: f32, ru: f32, rv: f32, fill: Color32, stroke: Stroke) {
        let pts = (0..28).map(|i| {
            let a = i as f32 / 28.0 * TAU;
            self.at(cu + a.cos() * ru, cv + a.sin() * rv)
        });
        convex(self.p, pts.collect(), fill, stroke);
    }
    fn circle(&self, u: f32, v: f32, r: f32, c: Color32) {
        self.p.circle_filled(self.at(u, v), r * self.s, c);
    }
}

const HEAD_DEFAULT: Color32 = Color32::from_rgb(0x6f, 0xb8, 0x6a);

/// A many-headed hydra. Each head's eyes (and a tint) show `heads[i]`.
/// Aspect ~1.3.
pub fn hydra(p: &Painter, rect: Rect, heads: &[Color32], t: f32) {
    let c = Canvas { p, r: rect };
    let detailed = rect.height() > 60.0;
    let body = Color32::from_rgb(0x46, 0x7a, 0x52);
    let body_hi = Color32::from_rgb(0x5f, 0x96, 0x66);
    let dark = Color32::from_rgb(0x22, 0x3c, 0x2a);
    let belly = Color32::from_rgb(0xc8, 0xc0, 0x84);
    let ivory = Color32::from_rgb(0xec, 0xe2, 0xc4);
    let n = heads.len().clamp(1, 9);
    let ol = c.s(0.012).max(1.0); // outline thickness

    // Shadow.
    c.ellipse(0.5, 0.96, 0.4, 0.035, alpha(Color32::BLACK, 70), Stroke::NONE);

    // Tail: tapered, ending in a spade.
    let sway = 0.03 * (t * 1.3).sin();
    let tail = [c.at(0.68, 0.84), c.at(0.98, 0.98), c.at(1.04, 0.7), c.at(0.9, 0.6 + sway)];
    let pts = sample(tail, 40);
    tube(p, &pts, c.s(0.06) + ol, c.s(0.012) + ol, dark);
    tube(p, &pts, c.s(0.06), c.s(0.012), body);
    let end = *pts.last().unwrap();
    let dirv = (end - pts[pts.len() - 4]).normalized();
    let nrm = vec2(-dirv.y, dirv.x);
    let sp = c.s(0.05);
    convex(p, vec![end - nrm * sp, end + dirv * sp * 1.6, end + nrm * sp, end - dirv * sp * 0.3], dark, Stroke::NONE);

    // Back legs.
    for x in [0.3, 0.66] {
        c.ellipse(x, 0.86, 0.075, 0.09, dark, Stroke::NONE);
        c.ellipse(x, 0.85, 0.06, 0.08, body, Stroke::NONE);
        c.ellipse(x + 0.01, 0.935, 0.07, 0.03, dark, Stroke::NONE);
        if detailed {
            for k in 0..3 {
                let cx = x - 0.035 + k as f32 * 0.035;
                c.poly(&[(cx - 0.01, 0.95), (cx + 0.01, 0.95), (cx + 0.002, 0.975)], ivory, Stroke::NONE);
            }
        }
    }

    // Neck layout: heads on an arc, outer ones lower.
    let spread = (0.2 + 0.085 * n as f32).min(0.86);
    let mut necks = Vec::new();
    for i in 0..n {
        let f = if n == 1 { 0.5 } else { i as f32 / (n - 1) as f32 };
        let sw = (t * 1.4 + i as f32 * 1.7).sin();
        let hx = 0.5 - spread / 2.0 + f * spread + sw * 0.012;
        let hy = 0.17 + (f - 0.5).abs() * 0.24 + (t * 2.0 + i as f32).cos() * 0.012;
        let bez = [c.at(0.4 + f * 0.2, 0.68), c.at(0.4 + f * 0.2, 0.46), c.at(hx + (f - 0.5) * 0.18, hy + 0.24), c.at(hx, hy + 0.05)];
        necks.push((bez, hx, hy, f));
    }
    let nw = (0.062 - n as f32 * 0.003).max(0.034);
    for (bez, ..) in &necks {
        tube(p, &sample(*bez, 36), c.s(nw * 1.25) + ol, c.s(nw * 0.8) + ol, dark);
    }
    for (bez, ..) in &necks {
        let pts = sample(*bez, 36);
        tube(p, &pts, c.s(nw * 1.25), c.s(nw * 0.8), body);
        if detailed {
            // Belly stripe down the front of the neck.
            let stripe: Vec<Pos2> = pts.iter().map(|q| *q + vec2(0.0, c.s(nw * 0.35))).collect();
            tube(p, &stripe[4..], c.s(nw * 0.5), c.s(nw * 0.3), shade(belly, 0.9));
            // Dorsal spikes.
            for k in (6..pts.len() - 4).step_by(6) {
                let d = (pts[k + 1] - pts[k - 1]).normalized();
                let mut nn = vec2(d.y, -d.x);
                if nn.y > 0.0 {
                    nn = -nn;
                }
                let r = c.s(nw * 1.1);
                let b = pts[k] + nn * r * 0.7;
                convex(p, vec![b - d * r * 0.35, b + nn * r * 0.75, b + d * r * 0.35], dark, Stroke::NONE);
            }
        }
    }

    // Body.
    c.ellipse(0.5, 0.74, 0.33, 0.18, body, Stroke::new(ol, dark));
    c.ellipse(0.46, 0.68, 0.22, 0.08, body_hi, Stroke::NONE);
    c.ellipse(0.5, 0.82, 0.24, 0.085, belly, Stroke::new(ol * 0.6, shade(belly, 0.7)));
    if detailed {
        for k in 0..5 {
            let x = 0.32 + k as f32 * 0.09;
            c.line((x, 0.765), (x + 0.01, 0.885), 0.004, shade(belly, 0.72));
        }
        // Scales on the flank.
        for row in 0..2 {
            for k in 0..(5 - row) {
                let x = 0.31 + k as f32 * 0.09 + row as f32 * 0.045;
                let y = 0.66 + row as f32 * 0.05;
                p.circle_stroke(c.at(x, y), c.s(0.018), Stroke::new(1.0, alpha(dark, 120)));
            }
        }
    }

    // Heads.
    let hs = c.s((0.092 - n as f32 * 0.0045).max(0.05));
    for (i, (_, hx, hy, f)) in necks.into_iter().enumerate() {
        let col = heads.get(i).copied().unwrap_or(HEAD_DEFAULT);
        let face = lerp(body, col, 0.35);
        let dir = if f < 0.5 { -1.0 } else { 1.0 };
        let h = Head { p, o: c.at(hx, hy), s: hs, dir, rot: 0.15 };
        let jaw = 0.12 + 0.22 * (t * 1.1 + i as f32 * 2.1).sin().max(0.0).powf(3.0);
        let edge = Stroke::new(ol, dark);

        if detailed {
            // Horns sweep back.
            for (k, (u0, v0)) in [(-0.4, -0.55), (-0.05, -0.65)].into_iter().enumerate() {
                let len = if k == 0 { 1.5 } else { 1.1 };
                let pts = sample([h.at(u0, v0), h.at(u0 - 0.6 * len, v0 - 0.4 * len), h.at(u0 - 1.1 * len, v0 - 0.2 * len), h.at(u0 - 1.3 * len, v0 + 0.15 * len)], 16);
                tube(p, &pts, hs * 0.2, hs * 0.04, shade(ivory, 0.75));
                tube(p, &pts, hs * 0.15, hs * 0.02, ivory);
            }
        }
        // Lower jaw (hinged), mouth, then upper snout.
        let (js, jc) = jaw.sin_cos();
        let jaw_pt = |u: f32, v: f32| (0.2 + (u - 0.2) * jc - (v - 0.2) * js, 0.2 + (u - 0.2) * js + (v - 0.2) * jc);
        if detailed {
            h.poly(&[(0.2, 0.15), jaw_pt(1.9, 0.25), (1.9, 0.18), (1.2, 0.05)], Color32::from_rgb(0x8a, 0x22, 0x26), Stroke::NONE);
        }
        h.poly(&[jaw_pt(0.0, 0.2), jaw_pt(1.85, 0.25), jaw_pt(1.8, 0.48), jaw_pt(0.2, 0.55)], shade(face, 0.85), edge);
        if detailed {
            for k in 0..3 {
                let u = 0.9 + k as f32 * 0.32;
                let (a, b) = (jaw_pt(u, 0.25), jaw_pt(u + 0.08, 0.06));
                h.poly(&[a, (a.0 + 0.16, a.1), b], ivory, Stroke::NONE);
            }
        }
        h.ellipse(0.0, 0.0, 1.0, 0.72, face, edge);
        h.poly(&[(0.3, -0.5), (1.65, -0.22), (2.0, 0.02), (1.95, 0.2), (0.3, 0.32)], face, edge);
        if detailed {
            for k in 0..3 {
                let u = 1.0 + k as f32 * 0.3;
                h.poly(&[(u, 0.18), (u + 0.18, 0.18), (u + 0.08, 0.4)], ivory, Stroke::NONE);
            }
            h.circle(1.75, -0.12, 0.07, dark);
            // Brow ridge.
            h.poly(&[(-0.15, -0.55), (0.75, -0.48), (0.7, -0.33), (-0.1, -0.36)], shade(face, 0.7), Stroke::NONE);
        }
        // Eye: glows in the head's status colour, blinks now and then.
        let blink = ((t * 0.7 + i as f32 * 2.3) % 5.0) < 0.12;
        h.circle(0.35, -0.18, 0.55, alpha(col, 60));
        if blink {
            p.line_segment([h.at(0.15, -0.18), h.at(0.55, -0.18)], Stroke::new(ol, dark));
        } else {
            h.ellipse(0.35, -0.18, 0.26, 0.2, Color32::from_rgb(0xff, 0xf6, 0xd2), Stroke::NONE);
            h.ellipse(0.38, -0.18, 0.18, 0.16, col, Stroke::NONE);
            h.ellipse(0.4, -0.18, 0.05, 0.14, Color32::from_rgb(0x14, 0x10, 0x0c), Stroke::NONE);
            if detailed {
                h.circle(0.32, -0.25, 0.05, Color32::WHITE);
            }
        }
    }
}

// ------------------------------------------------------------------ knight

/// A knight with cape, heater shield and raised sword. Aspect ~0.8.
pub fn knight(p: &Painter, rect: Rect, t: f32) {
    let c = Canvas { p, r: rect };
    let detailed = rect.height() > 60.0;
    let steel = Color32::from_rgb(0xc4, 0xcb, 0xd3);
    let steel_hi = Color32::from_rgb(0xe8, 0xed, 0xf2);
    let steel_mid = Color32::from_rgb(0x95, 0x9e, 0xa8);
    let steel_dark = Color32::from_rgb(0x5e, 0x66, 0x70);
    let line = Color32::from_rgb(0x2e, 0x32, 0x38);
    let edge = Stroke::new(c.s(0.008).max(1.0), line);
    let leather = Color32::from_rgb(0x5a, 0x3a, 0x22);
    let gold = BANNER_GOLD;

    // Shadow.
    c.ellipse(0.5, 0.975, 0.34, 0.03, alpha(Color32::BLACK, 80), Stroke::NONE);

    // Cape behind, rippling at the hem.
    let strips = 10;
    for k in 0..strips {
        let f0 = k as f32 / strips as f32;
        let f1 = (k + 1) as f32 / strips as f32;
        let x = |f: f32, y: f32| 0.5 + (f - 0.5) * (0.3 + (y - 0.38) * 0.6);
        let hem = |f: f32| 0.9 + (t * 2.0 + f * 9.0).sin() * 0.012;
        let tone = if k % 2 == 0 { CRIMSON } else { shade(CRIMSON, 0.82) };
        c.poly(&[(x(f0, 0.38), 0.38), (x(f1, 0.38), 0.38), (x(f1, hem(f1)), hem(f1)), (x(f0, hem(f0)), hem(f0))], tone, Stroke::NONE);
    }

    // Sword, raised to the upper right (behind the arm).
    let bob = (t * 1.5).sin() * 0.008;
    let hilt = (0.76, 0.5 + bob);
    let tip = (0.9, 0.03 + bob);
    let d = vec2(tip.0 - hilt.0, tip.1 - hilt.1);
    let dn = vec2(-d.y, d.x).normalized() * 0.018;
    let blade_end = (hilt.0 + d.x * 0.88, hilt.1 + d.y * 0.88);
    let bw = |x: f32, y: f32, s: f32| (x + dn.x * s, y + dn.y * s * 0.8);
    c.poly(&[bw(hilt.0, hilt.1, 1.0), bw(blade_end.0, blade_end.1, 1.0), tip, bw(blade_end.0, blade_end.1, -1.0), bw(hilt.0, hilt.1, -1.0)], steel_hi, edge);
    c.poly(&[hilt, blade_end, tip, bw(blade_end.0, blade_end.1, -1.0), bw(hilt.0, hilt.1, -1.0)], steel_mid, Stroke::NONE);
    if detailed {
        c.line((hilt.0 + d.x * 0.08, hilt.1 + d.y * 0.08), (hilt.0 + d.x * 0.7, hilt.1 + d.y * 0.7), 0.005, steel_dark);
        let g = (t * 0.45).fract();
        if g < 0.6 {
            let g = g / 0.6;
            let gp = c.at(hilt.0 + d.x * g, hilt.1 + d.y * g);
            p.circle_filled(gp, c.s(0.02), alpha(Color32::WHITE, 70));
            p.circle_filled(gp, c.s(0.008), Color32::WHITE);
        }
    }
    // Crossguard, grip, pommel.
    let cg = (dn.x * 5.0, dn.y * 4.0);
    c.line((hilt.0 - cg.0, hilt.1 - cg.1), (hilt.0 + cg.0, hilt.1 + cg.1), 0.026, shade(gold, 0.7));
    c.line((hilt.0 - cg.0, hilt.1 - cg.1), (hilt.0 + cg.0, hilt.1 + cg.1), 0.016, gold);
    c.circle(hilt.0 - cg.0, hilt.1 - cg.1, 0.016, gold);
    c.circle(hilt.0 + cg.0, hilt.1 + cg.1, 0.016, gold);
    let grip_end = (hilt.0 - d.x * 0.17, hilt.1 - d.y * 0.17);
    c.line(hilt, grip_end, 0.03, leather);
    c.circle(grip_end.0, grip_end.1, 0.022, gold);

    // Legs: greaves, knee cops, pointed sabatons.
    for (x0, x1, toe) in [(0.37, 0.47, -1.0f32), (0.53, 0.63, 1.0)] {
        let mid = (x0 + x1) / 2.0;
        c.hgrad(x0, 0.7, mid, 0.92, steel_hi, steel);
        c.hgrad(mid, 0.7, x1, 0.92, steel, steel_mid);
        c.ellipse(mid, 0.79, 0.058, 0.035, steel, edge);
        c.poly(&[(x0 - 0.01, 0.91), (x1 + 0.01, 0.91), (x1 + 0.01 + toe.max(0.0) * 0.06, 0.965), (x0 - 0.01 + toe.min(0.0) * 0.06, 0.965)], steel_dark, edge);
    }

    // Torso: breastplate with tabard.
    c.poly(&[(0.33, 0.37), (0.67, 0.37), (0.69, 0.6), (0.62, 0.72), (0.38, 0.72), (0.31, 0.6)], steel, edge);
    c.poly(&[(0.33, 0.37), (0.42, 0.37), (0.4, 0.6), (0.31, 0.6)], steel_hi, Stroke::NONE);
    c.poly(&[(0.4, 0.38), (0.6, 0.38), (0.62, 0.79), (0.5, 0.83), (0.38, 0.79)], CRIMSON, Stroke::new(c.s(0.008).max(1.0), gold));
    if detailed {
        // Heraldry: a gold tower.
        c.rect(0.465, 0.48, 0.535, 0.58, gold);
        for k in 0..3 {
            let x = 0.465 + k as f32 * 0.028;
            c.rect(x, 0.455, x + 0.014, 0.482, gold);
        }
        c.arch(0.488, 0.512, 0.53, 0.58, CRIMSON);
    }
    // Belt.
    c.rect(0.34, 0.62, 0.66, 0.655, leather);
    c.rect(0.475, 0.612, 0.525, 0.663, gold);
    c.rect(0.487, 0.622, 0.513, 0.653, leather);

    // Sword arm.
    c.poly(&[(0.62, 0.38), (0.7, 0.35), (0.8, 0.48), (0.74, 0.54)], steel, edge);
    c.ellipse(0.75, 0.51, 0.04, 0.035, steel_dark, edge); // gauntlet
    // Pauldrons, layered.
    for (x, s) in [(0.33, -1.0), (0.67, 1.0)] {
        c.ellipse(x + s * 0.01, 0.42, 0.075, 0.045, steel_mid, edge);
        c.ellipse(x, 0.395, 0.08, 0.05, steel, edge);
        if detailed {
            c.ellipse(x - 0.015, 0.383, 0.045, 0.02, steel_hi, Stroke::NONE);
            c.circle(x + s * 0.045, 0.4, 0.006, steel_dark);
        }
    }

    // Plume: three waving strands.
    for (k, col) in [CRIMSON, shade(CRIMSON, 1.2), shade(CRIMSON, 0.8)].into_iter().enumerate() {
        let w = (t * 2.2 + k as f32 * 0.6).sin() * 0.02;
        let dy = k as f32 * 0.025;
        let pts = sample([c.at(0.5, 0.11), c.at(0.48, dy), c.at(0.32 + w, dy), c.at(0.22 + w * 1.5, 0.14 + dy)], 22);
        tube(p, &pts, c.s(0.03), c.s(0.01), col);
    }

    // Great helm.
    c.poly(&[(0.39, 0.17), (0.61, 0.17), (0.62, 0.34), (0.5, 0.37), (0.38, 0.34)], steel, edge);
    c.ellipse(0.5, 0.175, 0.11, 0.075, steel, edge);
    c.poly(&[(0.4, 0.17), (0.45, 0.17), (0.44, 0.34), (0.39, 0.33)], steel_hi, Stroke::NONE);
    c.rect(0.395, 0.225, 0.605, 0.25, Color32::from_rgb(0x16, 0x18, 0x1c));
    c.rect(0.494, 0.12, 0.506, 0.36, steel_mid);
    c.rect(0.395, 0.195, 0.605, 0.21, gold);
    if detailed {
        for k in 0..3 {
            for j in 0..2 {
                c.circle(0.545 + k as f32 * 0.02, 0.28 + j as f32 * 0.025, 0.005, line);
            }
        }
    }

    // Heater shield on the left arm.
    let shield: Vec<(f32, f32)> = {
        let mut v = vec![(0.12, 0.4), (0.4, 0.4), (0.4, 0.56)];
        for k in 1..8 {
            let a = k as f32 / 8.0;
            v.push((0.4 - 0.14 * a.powf(0.7), 0.56 + 0.22 * a));
        }
        v.push((0.26, 0.79));
        for k in (1..8).rev() {
            let a = k as f32 / 8.0;
            v.push((0.12 + 0.14 * a.powf(0.7), 0.56 + 0.22 * a));
        }
        v.push((0.12, 0.56));
        v
    };
    let ring: Vec<(f32, f32)> = shield.iter().map(|&(x, y)| (0.26 + (x - 0.26) * 1.08, 0.56 + (y - 0.56) * 1.07)).collect();
    c.poly(&ring, shade(gold, 0.7), Stroke::NONE);
    c.poly(&shield, Color32::from_rgb(0x2c, 0x4d, 0x8c), Stroke::new(c.s(0.01).max(1.0), gold));
    // Left (lit) half: from the top centre down to the tip and back up the left edge.
    let mut lit = vec![(0.26, 0.4), (0.26, 0.79)];
    lit.extend(shield.iter().skip(11).copied());
    lit.push((0.12, 0.4));
    c.poly(&lit, Color32::from_rgb(0x3a, 0x60, 0xa6), Stroke::NONE);
    // Charge: a gold chevron with three bezants.
    c.poly(&[(0.14, 0.62), (0.26, 0.52), (0.26, 0.58), (0.15, 0.67)], gold, Stroke::NONE);
    c.poly(&[(0.26, 0.52), (0.38, 0.62), (0.37, 0.67), (0.26, 0.58)], gold, Stroke::NONE);
    if detailed {
        for (x, y) in [(0.19, 0.46), (0.33, 0.46), (0.26, 0.7)] {
            c.circle(x, y, 0.018, gold);
        }
        c.line((0.13, 0.415), (0.39, 0.415), 0.006, alpha(Color32::WHITE, 70));
    }
}

// -------------------------------------------------------------- nav icons

pub fn gear(p: &Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let r = rect.height() * 0.32;
    for i in 0..8 {
        let a = i as f32 / 8.0 * TAU;
        let d = vec2(a.cos(), a.sin());
        p.line_segment([c + d * r * 0.8, c + d * r * 1.3], Stroke::new(rect.height() * 0.14, color));
    }
    p.circle_filled(c, r, color);
    p.circle_filled(c, r * 0.45, panel());
}

/// A rolled parchment scroll (About).
pub fn scroll(p: &Painter, rect: Rect, color: Color32) {
    let r = fit(rect, 1.0).shrink(rect.height() * 0.08);
    let paper = Color32::from_rgb(0xe9, 0xdb, 0xb4);
    let body = Rect::from_min_max(r.left_top() + vec2(r.width() * 0.15, r.height() * 0.12), r.right_bottom() - vec2(r.width() * 0.15, r.height() * 0.12));
    p.rect_filled(body, 2.0, paper);
    let rr = r.height() * 0.12;
    for y in [body.top(), body.bottom()] {
        p.rect_filled(Rect::from_center_size(pos2(r.center().x, y), vec2(r.width() * 0.86, rr * 2.0)), rr, shade(paper, 0.82));
        p.circle_filled(pos2(r.left() + r.width() * 0.07, y), rr, color);
        p.circle_filled(pos2(r.right() - r.width() * 0.07, y), rr, color);
    }
    for k in 0..3 {
        let y = body.top() + body.height() * (0.33 + 0.2 * k as f32);
        p.line_segment([pos2(body.left() + 3.0, y), pos2(body.right() - 3.0 - k as f32 * 3.0, y)], Stroke::new(1.2, Color32::from_rgb(0x8a, 0x70, 0x48)));
    }
}

/// Draws a gold divider with a diamond in the middle.
pub fn divider(p: &Painter, y: f32, x0: f32, x1: f32) {
    let mid = (x0 + x1) / 2.0;
    p.line_segment([pos2(x0, y), pos2(mid - 10.0, y)], Stroke::new(1.0, gold_dark()));
    p.line_segment([pos2(mid + 10.0, y), pos2(x1, y)], Stroke::new(1.0, gold_dark()));
    let d = 5.0;
    p.add(Shape::convex_polygon(vec![pos2(mid, y - d), pos2(mid + d, y), pos2(mid, y + d), pos2(mid - d, y)], gold(), Stroke::NONE));
}

/// The app icon: the castle on a night-sky badge (corners are rounded off
/// when the .ico is made).
pub fn icon(p: &Painter, r: Rect) {
    let p = &p.with_clip_rect(r);
    grad(p, r, Color32::from_rgb(0x1a, 0x22, 0x3c), Color32::from_rgb(0x4a, 0x3c, 0x4e), true);
    p.circle_filled(r.center() - vec2(0.0, r.height() * 0.1), r.width() * 0.42, alpha(BANNER_GOLD, 22));
    let s = r.width();
    let c = Rect::from_min_size(pos2(r.left() - s * 0.02, r.top() + s * 0.24), vec2(s * 1.04, s * 0.65));
    castle(p, c, 0.0, CRIMSON);
    p.rect_stroke(r, s * 0.18, Stroke::new(s * 0.025, BANNER_GOLD), egui::StrokeKind::Inside);
}
