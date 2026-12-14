//! How a line becomes points of colour. Every pen is drawn from one thing only: how far a point is from the
//! edge of the line. So a line may cross itself or grow while the hand moves, and never gets darker there.

use crate::{Dot, Rgb};

/// Side of a square that is drawn at once.
pub const TILE: usize = 256;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Pen {
    #[default]
    Pen,
    /// Thinner where the hand is fast, like a brush.
    Brush,
    Marker,
    Neon,
    Rainbow,
    /// In a white frame, like a sticker.
    Sticker,
    Dots,
}

pub const PENS: [Pen; 7] = [Pen::Pen, Pen::Brush, Pen::Marker, Pen::Neon, Pen::Rainbow, Pen::Sticker, Pen::Dots];

impl Pen {
    /// How far beyond its edge a line of this thickness still colours anything.
    fn reach(self, size: f32) -> f32 {
        match self {
            Pen::Neon => size * 1.6 + 6.0,
            Pen::Sticker => frame(size) + 1.5,
            _ => 1.5,
        }
    }
}

fn frame(size: f32) -> f32 {
    (size * 0.28).max(2.0)
}

/// A piece of a line, round at both ends. `along`: how long the line is until its beginning.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Piece {
    a: Dot,
    b: Dot,
    along: f32,
}

/// Turns the points of a hand into pieces, as they come.
#[derive(Clone, Debug)]
pub(crate) struct Trail {
    pen: Pen,
    size: f32,
    along: f32,
    next: f32,
}

impl Trail {
    pub fn new(pen: Pen, size: f32) -> Trail {
        Trail { pen, size, along: 0.0, next: 0.0 }
    }

    fn line(&mut self, a: Dot, b: Dot, out: &mut Vec<Piece>) {
        let long = a.far(b);
        if self.pen == Pen::Dots {
            while self.next <= self.along + long {
                let t = if long > 0.0 { (self.next - self.along) / long } else { 0.0 };
                let at = a.mix(b, t.clamp(0.0, 1.0));
                out.push(Piece { a: at, b: at, along: self.next });
                self.next += self.size * 2.1 + 2.0;
            }
        } else {
            out.push(Piece { a, b, along: self.along });
        }
        self.along += long;
    }

    /// A bend from `a` to `b`, pulled towards `by`.
    fn bend(&mut self, a: Dot, by: Dot, b: Dot, out: &mut Vec<Piece>) {
        let steps = ((a.far(by) + by.far(b)) / 5.0).ceil().clamp(1.0, 24.0) as usize;
        let mut from = a;
        for i in 1..=steps {
            let t = i as f32 / steps as f32;
            let to = a.mix(by, t).mix(by.mix(b, t), t);
            self.line(from, to, out);
            from = to;
        }
    }

    /// What the newest point of a smooth line adds to it. `end`: up to that point, not only towards it.
    pub fn grow(&mut self, dots: &[Dot], end: bool, out: &mut Vec<Piece>) {
        match *dots {
            [one] => self.line(one, one, out),
            [a, b] => self.line(a, a.mix(b, 0.5), out),
            [.., a, b, c] => self.bend(a.mix(b, 0.5), b, b.mix(c, 0.5), out),
            [] => {}
        }
        if let (true, [.., b, c]) = (end, dots) {
            self.line(b.mix(*c, 0.5), *c, out);
        }
    }

    pub fn whole(pen: Pen, size: f32, dots: &[Dot], smooth: bool) -> Vec<Piece> {
        let (mut t, mut out) = (Trail::new(pen, size), vec![]);
        if smooth {
            for n in 1..=dots.len() {
                t.grow(&dots[..n], n == dots.len(), &mut out);
            }
        } else {
            for w in dots.windows(2) {
                t.line(w[0], w[1], &mut out);
            }
            if let [one] = dots {
                t.line(*one, *one, &mut out);
            }
        }
        out
    }
}

const FAR: f32 = 1e9;

/// The distance of every point of one square to the line, and where along the line that is.
#[derive(Clone, Debug)]
pub(crate) struct Field {
    near: Vec<f32>,
    along: Vec<f32>,
}

impl Field {
    pub fn new() -> Field {
        Field { near: vec![FAR; TILE * TILE], along: vec![0.0; TILE * TILE] }
    }

    /// `left`, `top`: where this square begins in the picture. True if the piece colours something in it.
    pub fn add(&mut self, p: &Piece, pen: Pen, size: f32, left: f32, top: f32) -> bool {
        let Some((x0, y0, x1, y1)) = p.covers(pen, size, left, top) else { return false };
        let (dx, dy) = (p.b.x - p.a.x, p.b.y - p.a.y);
        let long2 = dx * dx + dy * dy;
        let long = long2.sqrt();
        for y in y0..y1 {
            let py = top + y as f32 + 0.5 - p.a.y;
            for x in x0..x1 {
                let px = left + x as f32 + 0.5 - p.a.x;
                let t = if long2 > 0.0 { ((px * dx + py * dy) / long2).clamp(0.0, 1.0) } else { 0.0 };
                let (ox, oy) = (px - dx * t, py - dy * t);
                let wide = (p.a.w + (p.b.w - p.a.w) * t) * size / 2.0;
                let d = (ox * ox + oy * oy).sqrt() - wide;
                let i = y * TILE + x;
                if d < self.near[i] {
                    self.near[i] = d;
                    self.along[i] = p.along + long * t;
                }
            }
        }
        true
    }

    /// Lay the line over a square of the picture.
    pub fn lay(&self, pen: Pen, size: f32, color: Rgb, to: &mut Square) {
        let reach = pen.reach(size);
        for y in 0..to.high {
            for x in 0..to.wide {
                let i = y * TILE + x;
                if self.near[i] < reach {
                    let (c, a) = shade(pen, size, color, self.near[i], self.along[i]);
                    to.blend(x, y, c, a);
                }
            }
        }
    }
}

impl Piece {
    /// Which points of a square it may colour.
    fn covers(&self, pen: Pen, size: f32, left: f32, top: f32) -> Option<(usize, usize, usize, usize)> {
        let r = self.a.w.max(self.b.w) * size / 2.0 + pen.reach(size);
        let cut = |v: f32| v.clamp(0.0, TILE as f32) as usize;
        let (x0, x1) = (cut((self.a.x.min(self.b.x) - r - left).floor()), cut((self.a.x.max(self.b.x) + r - left).ceil()));
        let (y0, y1) = (cut((self.a.y.min(self.b.y) - r - top).floor()), cut((self.a.y.max(self.b.y) + r - top).ceil()));
        (x1 > x0 && y1 > y0).then_some((x0, y0, x1, y1))
    }
}

/// Left, top, right, bottom of everything a line colours.
pub(crate) fn bounds(dots: &[Dot], pen: Pen, size: f32) -> [f32; 4] {
    let r = size / 2.0 + pen.reach(size);
    dots.iter().fold([FAR, FAR, -FAR, -FAR], |b, d| {
        [b[0].min(d.x - r), b[1].min(d.y - r), b[2].max(d.x + r), b[3].max(d.y + r)]
    })
}

fn shade(pen: Pen, size: f32, color: Rgb, d: f32, along: f32) -> (Rgb, f32) {
    let edge = |d: f32| (0.5 - d).clamp(0.0, 1.0);
    const WHITE: Rgb = [255; 3];
    match pen {
        Pen::Pen | Pen::Brush | Pen::Dots => (color, edge(d)),
        Pen::Marker => (color, edge(d) * 0.42),
        Pen::Rainbow => (hue(along / 260.0), edge(d)),
        Pen::Sticker => {
            // White has a black frame, every other colour a white one.
            let rim = if bright(color) > 225.0 { [24; 3] } else { WHITE };
            (mix(rim, color, edge(d)), edge(d - frame(size)))
        }
        Pen::Neon => {
            let half = size / 2.0;
            let heart = ((-d / half.max(1.0)) * 1.5).clamp(0.0, 1.0);
            let glow = (-(d.max(0.0) * 2.6) / (size * 0.8 + 3.0)).exp() * 0.72;
            let fade = ((Pen::Neon.reach(size) - d) / 4.0).clamp(0.0, 1.0);
            (mix(color, WHITE, heart * 0.9), edge(d).max(glow * fade))
        }
    }
}

pub(crate) fn bright(c: Rgb) -> f32 {
    0.299 * c[0] as f32 + 0.587 * c[1] as f32 + 0.114 * c[2] as f32
}

fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    std::array::from_fn(|i| (a[i] as f32 + (b[i] as f32 - a[i] as f32) * t) as u8)
}

fn hue(t: f32) -> Rgb {
    let t = t.rem_euclid(1.0) * 6.0;
    let one = |shift: f32| {
        let v = ((t + shift).rem_euclid(6.0) - 3.0).abs() - 1.0;
        (v.clamp(0.0, 1.0) * 215.0 + 40.0) as u8
    };
    [one(0.0), one(4.0), one(2.0)]
}

/// A square of the picture: red, green, blue, 255. At the edge of the picture it is smaller.
pub(crate) struct Square<'a> {
    pub wide: usize,
    pub high: usize,
    pub left: i32,
    pub top: i32,
    pub data: &'a mut [u8],
}

impl Square<'_> {
    pub fn blend(&mut self, x: usize, y: usize, c: Rgb, a: f32) {
        if a <= 0.0 {
            return;
        }
        let at = (y * self.wide + x) * 4;
        for (to, c) in self.data[at..at + 3].iter_mut().zip(c) {
            *to = (*to as f32 + (c as f32 - *to as f32) * a.min(1.0) + 0.5) as u8;
        }
    }

    pub fn at(&self, x: usize, y: usize) -> Rgb {
        let i = (y * self.wide + x) * 4;
        [self.data[i], self.data[i + 1], self.data[i + 2]]
    }
}
