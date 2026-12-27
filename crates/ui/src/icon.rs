//! The program icon and the tray icons, drawn for each size. `build.rs` uses this file too.
//! The shapes come from `docs/ux.md`, section 2.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
// `build.rs` uses only one of them.
#[allow(dead_code)]
pub enum Kind {
    /// The program itself. It never shows a state.
    Program,
    Frozen,
    Thawed,
    Problem,
    Unknown,
    Busy,
}

type Rgb = [u8; 3];

const WHITE: Rgb = [0xFF; 3];
const INK: Rgb = [0x16, 0x20, 0x2B];
const BLUE: Rgb = [0x0A, 0x4F, 0x8F];
const AMBER: Rgb = [0xFF, 0xC2, 0x0E];
const RED: Rgb = [0xB3, 0x20, 0x1F];
const SLATE: Rgb = [0x4A, 0x56, 0x63];

type Point = (f32, f32);

/// Straight RGBA, top row first.
pub fn rgba(kind: Kind, size: u32) -> Vec<u8> {
    const SAMPLES: u32 = 8;
    let shape = Shape::new(kind, size as f32);
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let (mut sum, mut hits) = ([0u32; 3], 0);
            for i in 0..SAMPLES * SAMPLES {
                let at = |pixel: u32, sub: u32| pixel as f32 + (sub as f32 + 0.5) / SAMPLES as f32;
                if let Some(color) = shape.color((at(x, i % SAMPLES), at(y, i / SAMPLES))) {
                    hits += 1;
                    for (sum, part) in sum.iter_mut().zip(color) {
                        *sum += u32::from(part);
                    }
                }
            }
            out.extend(sum.map(|part| (part / hits.max(1)) as u8));
            out.push((hits * 255 / (SAMPLES * SAMPLES)) as u8);
        }
    }
    out
}

/// The same picture as Windows stores it in icons: a 32-bit bitmap, bottom row first, followed by
/// an empty mask.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn bitmap(kind: Kind, size: u32) -> Vec<u8> {
    let mut out = Vec::new();
    for v in [40, size, size * 2] {
        out.extend(v.to_le_bytes());
    }
    out.extend([1, 0, 32, 0]);
    out.extend([0; 24]);
    for row in rgba(kind, size).chunks_exact(size as usize * 4).rev() {
        for [r, g, b, a] in row.as_chunks::<4>().0 {
            out.extend([b, g, r, a]);
        }
    }
    out.resize(out.len() + (size.div_ceil(32) * 4 * size) as usize, 0);
    out
}

struct Shape {
    kind: Kind,
    n: f32,
    /// The snowflake or the question mark as thick lines: start, end, half of the width.
    lines: Vec<(Point, Point, f32)>,
}

impl Shape {
    fn new(kind: Kind, n: f32) -> Self {
        let mut lines = Vec::new();
        if kind == Kind::Frozen {
            // Small sizes have no room for the side branches.
            let (margin, width, branches) = if n < 24.0 {
                (2.0, 0.145, false)
            } else {
                (2.5, 0.10, true)
            };
            let size = n - 2.0 * margin;
            for (a, b, w) in flake(width, branches) {
                let place = |p: Point| (margin + p.0 * size, margin + p.1 * size);
                lines.push((place(a), place(b), w * size / 2.0));
            }
        }
        if kind == Kind::Unknown {
            for (a, b, w) in question_mark() {
                lines.push(((a.0 * n, a.1 * n), (b.0 * n, b.1 * n), w * n / 2.0));
            }
        }
        Self { kind, n, lines }
    }

    fn color(&self, p: Point) -> Option<Rgb> {
        let n = self.n;
        let middle = n / 2.0;
        let disc = |radius: f32| (p.0 - middle).hypot(p.1 - middle) <= radius;
        let first =
            |layers: &[(bool, Rgb)]| layers.iter().find(|(hit, _)| *hit).map(|(_, color)| *color);
        match self.kind {
            Kind::Program => {
                let arrow = |tip: f32| {
                    let back = tip + 0.27;
                    let corner = |u: f32, v: f32| (u * n, v * n);
                    in_triangle(
                        p,
                        [corner(tip, 0.5), corner(back, 0.27), corner(back, 0.73)],
                    )
                };
                first(&[
                    (arrow(0.17) || arrow(0.45), WHITE),
                    (disc(middle - 1.0), INK),
                    // The dark disc would disappear on a dark taskbar.
                    (disc(middle), WHITE),
                ])
            }
            Kind::Frozen => first(&[
                (self.lines.iter().any(|line| near(p, *line)), WHITE),
                (in_square(p, 1.0, n - 1.0, 1.5), BLUE),
                (in_square(p, 0.0, n, 2.5), WHITE),
            ]),
            Kind::Thawed => {
                let size = 0.7 * n;
                let left = (n - size) / 2.0;
                let inside = in_drop(((p.0 - left) / size, (p.1 - left + 0.01 * n) / size));
                first(&[
                    (inside, INK),
                    (disc(middle - 1.0), AMBER),
                    (disc(middle), INK),
                ])
            }
            Kind::Problem => {
                let bottom = 0.94 * n;
                let mark = (p.0 - middle).abs() <= 0.065 * n
                    && ((0.36..=0.64).contains(&(p.1 / n)) || (0.70..=0.82).contains(&(p.1 / n)));
                let inner = [(middle, 1.9), (n - 1.6, bottom - 1.0), (1.6, bottom - 1.0)];
                let outer = [(middle, 0.0), (n, bottom), (0.0, bottom)];
                first(&[
                    (mark, WHITE),
                    (in_triangle(p, inner), RED),
                    (in_triangle(p, outer), WHITE),
                ])
            }
            // The other way round than `Busy`, so that the two are not mixed up.
            Kind::Unknown => first(&[
                (self.lines.iter().any(|line| near(p, *line)), SLATE),
                (disc(middle - 1.0), WHITE),
                (disc(middle), SLATE),
            ]),
            Kind::Busy => {
                let dot = |x: f32| (p.0 - x * n).hypot(p.1 - middle) <= 0.06 * n;
                first(&[
                    (dot(0.28) || dot(0.5) || dot(0.72), WHITE),
                    (disc(middle - 1.0), SLATE),
                    (disc(middle), WHITE),
                ])
            }
        }
    }
}

/// The lines of the snowflake in a unit square: start, end, width.
pub fn flake(width: f32, branches: bool) -> Vec<(Point, Point, f32)> {
    let mut lines = Vec::new();
    for arm in 0..6 {
        let angle = (90.0 + 60.0 * arm as f32).to_radians();
        let along = |length: f32| (0.5 + length * angle.cos(), 0.5 + length * angle.sin());
        lines.push(((0.5, 0.5), along(0.45), width));
        if branches {
            let from = along(0.24);
            for turn in [-45.0f32, 45.0] {
                let turned = angle + turn.to_radians();
                let to = (from.0 + 0.17 * turned.cos(), from.1 + 0.17 * turned.sin());
                lines.push((from, to, width * 0.8));
            }
        }
    }
    lines
}

/// In a unit square: start, end, width.
fn question_mark() -> Vec<(Point, Point, f32)> {
    const WIDTH: f32 = 0.13;
    const STEPS: u8 = 12;
    let bow = |step: u8| {
        let angle = (190.0 + 260.0 * f32::from(step) / f32::from(STEPS)).to_radians();
        (0.5 + 0.16 * angle.cos(), 0.37 + 0.16 * angle.sin())
    };
    let mut lines: Vec<_> = (0..STEPS)
        .map(|step| (bow(step), bow(step + 1), WIDTH))
        .collect();
    lines.push((bow(STEPS), (0.5, 0.61), WIDTH));
    // Not quite a point, because a line needs a length.
    lines.push(((0.5, 0.79), (0.5, 0.791), WIDTH * 1.15));
    lines
}

/// The drop in a unit square: a circle, and straight sides that touch it and meet at the tip.
pub const DROP_CENTRE: Point = (0.5, 0.64);
pub const DROP_RADIUS: f32 = 0.33;
pub const DROP_TIP: f32 = 0.02;

/// Half of the angle at the circle's centre between the two points where the sides touch.
pub fn drop_angle() -> f32 {
    (DROP_RADIUS / (DROP_CENTRE.1 - DROP_TIP)).acos()
}

fn in_drop(p: Point) -> bool {
    let (sin, cos) = drop_angle().sin_cos();
    let y = DROP_CENTRE.1 - DROP_RADIUS * cos;
    let side = DROP_RADIUS * sin;
    (p.0 - DROP_CENTRE.0).hypot(p.1 - DROP_CENTRE.1) <= DROP_RADIUS
        || in_triangle(p, [(0.5, DROP_TIP), (0.5 + side, y), (0.5 - side, y)])
}

fn near(p: Point, (a, b, distance): (Point, Point, f32)) -> bool {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let along = ((p.0 - a.0) * dx + (p.1 - a.1) * dy) / (dx * dx + dy * dy);
    let along = along.clamp(0.0, 1.0);
    (p.0 - a.0 - along * dx).hypot(p.1 - a.1 - along * dy) <= distance
}

fn in_square(p: Point, from: f32, to: f32, corner: f32) -> bool {
    let outside = |v: f32| (from + corner - v).max(v - to + corner).max(0.0);
    outside(p.0).hypot(outside(p.1)) <= corner
}

fn in_triangle(p: Point, [a, b, c]: [Point; 3]) -> bool {
    let side = |a: Point, b: Point| (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0);
    let sides = [side(a, b), side(b, c), side(c, a)];
    sides.iter().all(|s| *s >= 0.0) || sides.iter().all(|s| *s <= 0.0)
}
