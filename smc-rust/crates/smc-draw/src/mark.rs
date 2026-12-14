//! The things that can lie on a picture: lines, hidden parts, words.

use std::rc::Rc;

use crate::ink::{bounds, bright, Field, Square, Trail};
use crate::{Base, Dot, Pen, Rgb};

/// Words as a picture of how much of each point they cover.
#[derive(Clone, Debug, PartialEq)]
pub struct Words {
    pub text: String,
    pub size: f32,
    pub wide: usize,
    pub high: usize,
    pub cover: Vec<u8>,
}

/// What is behind words.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Back {
    #[default]
    Shadow,
    /// A box in the chosen colour.
    Filled,
    Dark,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Mark {
    /// One or more lines. `smooth`: drawn by hand, not a shape.
    Line { pen: Pen, color: Rgb, size: f32, lines: Vec<Vec<Dot>>, smooth: bool },
    /// Nobody can read what was there: left, top, right, bottom.
    Hide { area: [f32; 4], grain: f32 },
    /// `x`, `y`: the first corner before it is turned and made bigger, both around its middle.
    Text { x: f32, y: f32, color: Rgb, back: Back, words: Rc<Words>, turn: f32, zoom: f32 },
}

/// Moving, turning and growing, all at once.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Change {
    pub dx: f32,
    pub dy: f32,
    /// Clockwise, around `middle`.
    pub turn: f32,
    pub zoom: f32,
    pub middle: (f32, f32),
}

impl Change {
    pub fn by(dx: f32, dy: f32) -> Change {
        Change { dx, dy, turn: 0.0, zoom: 1.0, middle: (0.0, 0.0) }
    }
    fn at(&self, x: f32, y: f32) -> (f32, f32) {
        let ((s, c), (mx, my)) = (self.turn.sin_cos(), self.middle);
        let (u, v) = ((x - mx) * self.zoom, (y - my) * self.zoom);
        (mx + u * c - v * s + self.dx, my + u * s + v * c + self.dy)
    }
}

/// The room between words and the edge of their box.
fn pad(w: &Words) -> f32 {
    (w.size * 0.36).round()
}

fn join(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]
}

impl Mark {
    /// Left, top, right, bottom of everything it colours.
    pub(crate) fn bounds(&self) -> [f32; 4] {
        match self {
            Mark::Line { pen, size, lines, .. } => lines.iter().map(|l| bounds(l, *pen, *size)).reduce(join).unwrap_or_default(),
            Mark::Hide { area, .. } => *area,
            Mark::Text { x, y, words, turn, zoom, .. } => {
                let (w, h) = (words.wide as f32 / 2.0, words.high as f32 / 2.0);
                let (hw, hh, (s, c)) = ((w + pad(words)) * zoom, (h + pad(words)) * zoom, turn.sin_cos());
                let (rx, ry) = (hw * c.abs() + hh * s.abs(), hw * s.abs() + hh * c.abs());
                [x + w - rx, y + h - ry, x + w + rx, y + h + ry]
            }
        }
    }

    /// Hidden parts stay upright: turned blocks would show what is below them.
    pub fn changed(&self, by: &Change) -> Mark {
        let mut m = self.clone();
        match &mut m {
            Mark::Line { lines, size, .. } => {
                *size = (*size * by.zoom).max(1.0);
                lines.iter_mut().flatten().for_each(|d| (d.x, d.y) = by.at(d.x, d.y));
            }
            Mark::Hide { area: [l, t, r, b], .. } => {
                let (x, y) = by.at((*l + *r) / 2.0, (*t + *b) / 2.0);
                let (w, h) = ((*r - *l) / 2.0 * by.zoom, (*b - *t) / 2.0 * by.zoom);
                (*l, *t, *r, *b) = (x - w, y - h, x + w, y + h);
            }
            Mark::Text { x, y, words, turn, zoom, .. } => {
                let (w, h) = (words.wide as f32 / 2.0, words.high as f32 / 2.0);
                let to = by.at(*x + w, *y + h);
                (*x, *y) = ((to.0 - w).round(), (to.1 - h).round());
                *turn += by.turn;
                *zoom *= by.zoom;
            }
        }
        m
    }

    /// The same in another colour.
    pub fn painted(&self, to: Rgb) -> Mark {
        let mut m = self.clone();
        if let Mark::Line { color, .. } | Mark::Text { color, .. } = &mut m {
            *color = to;
        }
        m
    }

    /// Is the mouse on it?
    pub(crate) fn hit(&self, x: f32, y: f32) -> bool {
        let (lines, size) = match self {
            Mark::Line { lines, size, .. } => (lines, size),
            Mark::Hide { area: b, .. } => return x >= b[0] && x <= b[2] && y >= b[1] && y <= b[3],
            Mark::Text { x: left, y: top, words, turn, zoom, .. } => {
                let (u, v) = inside(words, (*left, *top), *turn, *zoom, x, y);
                let p = pad(words);
                return u >= -p && v >= -p && u <= words.wide as f32 + p && v <= words.high as f32 + p;
            }
        };
        let at = Dot::new(x, y);
        let near = |a: Dot, b: Dot| {
            let long = a.far(b).powi(2);
            let t = if long > 0.0 { ((x - a.x) * (b.x - a.x) + (y - a.y) * (b.y - a.y)) / long } else { 0.0 };
            at.far(a.mix(b, t.clamp(0.0, 1.0))) < size / 2.0 + 8.0
        };
        lines.iter().any(|l| (l.len() == 1 && near(l[0], l[0])) || l.windows(2).any(|w| near(w[0], w[1])))
    }

    pub(crate) fn draw(&self, from: &Base, to: &mut Square) {
        let (left, top) = (to.left as f32, to.top as f32);
        match self {
            Mark::Line { pen, color, size, lines, smooth } => {
                let mut f = Field::new();
                for p in lines.iter().flat_map(|l| Trail::whole(*pen, *size, l, *smooth)) {
                    f.add(&p, *pen, *size, left, top);
                }
                f.lay(*pen, *size, *color, to);
            }
            Mark::Hide { area, grain } => hide(area.map(|v| v.round() as i32), grain.max(4.0) as i32, from, to),
            Mark::Text { x, y, color, back, words, turn, zoom } => write(words, (*x, *y), (*turn, *zoom), self.bounds(), *color, *back, to),
        }
    }
}

/// Blocks of one colour each: the middle of what was there.
fn hide([l, t, r, b]: [i32; 4], g: i32, from: &Base, to: &mut Square) {
    let (x0, y0) = (l.max(to.left), t.max(to.top));
    for y in y0..b.min(to.top + to.high as i32) {
        for x in x0..r.min(to.left + to.wide as i32) {
            let (bx, by) = (l + (x - l) / g * g, t + (y - t) / g * g);
            let (sx, sy) = ((x - to.left) as usize, (y - to.top) as usize);
            // Found once for a block, then copied from the neighbour.
            let c = if x > bx.max(x0) {
                to.at(sx - 1, sy)
            } else if y > by.max(y0) {
                to.at(sx, sy - 1)
            } else {
                from.middle(bx, by, (bx + g).min(r), (by + g).min(b))
            };
            to.blend(sx, sy, c, 1.0);
        }
    }
}

/// A point of the picture as a point of the words, which may be turned and bigger.
fn inside(w: &Words, (left, top): (f32, f32), turn: f32, zoom: f32, x: f32, y: f32) -> (f32, f32) {
    let (hw, hh, (s, c)) = (w.wide as f32 / 2.0, w.high as f32 / 2.0, turn.sin_cos());
    let (dx, dy) = ((x - left - hw) / zoom, (y - top - hh) / zoom);
    (dx * c + dy * s + hw, dy * c - dx * s + hh)
}

fn write(w: &Words, at: (f32, f32), (turn, zoom): (f32, f32), [l, t, r, b]: [f32; 4], color: Rgb, back: Back, to: &mut Square) {
    let dark = bright(color) < 140.0;
    let (ink, sheet) = match back {
        Back::Shadow => (color, None),
        Back::Filled => (if dark { [255; 3] } else { [17; 3] }, Some((color, 1.0))),
        Back::Dark => (color, Some(if dark { ([255; 3], 0.82) } else { ([12; 3], 0.62) })),
    };
    let point = |x: i32, y: i32| {
        let there = x >= 0 && y >= 0 && (x as usize) < w.wide && (y as usize) < w.high;
        if there { f32::from(w.cover[y as usize * w.wide + x as usize]) / 255.0 } else { 0.0 }
    };
    // Between four points, so that turned letters stay smooth.
    let cover = |u: f32, v: f32| {
        let (u, v) = (u - 0.5, v - 0.5);
        let (x, y) = (u.floor(), v.floor());
        let (fx, fy, x, y) = (u - x, v - y, x as i32, y as i32);
        if fx < 0.002 && fy < 0.002 {
            return point(x, y);
        }
        let row = |y: i32| point(x, y) * (1.0 - fx) + point(x + 1, y) * fx;
        row(y) * (1.0 - fy) + row(y + 1) * fy
    };
    let p = pad(w);
    let (round, right, low) = (p * 0.9, w.wide as f32 + p, w.high as f32 + p);
    let cut = |v: f32, from: i32, size: usize| (v as i32 - from).clamp(0, size as i32) as usize;
    for sy in cut(t.floor(), to.top, to.high)..cut(b.ceil(), to.top, to.high) {
        for sx in cut(l.floor(), to.left, to.wide)..cut(r.ceil(), to.left, to.wide) {
            let (px, py) = ((to.left + sx as i32) as f32 + 0.5, (to.top + sy as i32) as f32 + 0.5);
            let look = |dx: f32, dy: f32| inside(w, at, turn, zoom, px + dx, py + dy);
            let (u, v) = look(0.0, 0.0);
            if let Some((c, a)) = sheet {
                let dx = (round - p - u).max(u - right + round).max(0.0);
                let dy = (round - p - v).max(v - low + round).max(0.0);
                to.blend(sx, sy, c, ((round - dx.hypot(dy)) * zoom + 0.5).clamp(0.0, 1.0) * a);
            } else {
                let soft = [(-1.0, -2.0), (0.0, -2.0), (1.0, -1.0), (-1.0, 0.0)].map(|(x, y)| look(x, y));
                let soft = soft.iter().map(|(u, v)| cover(*u, *v)).fold(0.0, f32::max);
                to.blend(sx, sy, if dark { [255; 3] } else { [0; 3] }, soft * 0.55);
            }
            to.blend(sx, sy, ink, cover(u, v));
        }
    }
}
