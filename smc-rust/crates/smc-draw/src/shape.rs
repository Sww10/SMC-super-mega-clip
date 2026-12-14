//! What did the hand mean? A stroke that is held still at its end becomes the shape it looks like.

use std::f32::consts::{PI, TAU};

use crate::Dot;

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Line,
    /// A circle if both are equal.
    Round { x: f32, y: f32, rx: f32, ry: f32 },
    /// The corners, one after the other.
    Corners(Vec<Dot>),
}

fn length(p: &[Dot]) -> f32 {
    p.windows(2).map(|w| w[0].far(w[1])).sum()
}

/// `n` points at the same distance from each other along the line.
fn even(p: &[Dot], n: usize) -> Vec<Dot> {
    let step = length(p) / (n - 1) as f32;
    let (mut out, mut left) = (vec![p[0]], step);
    for w in p.windows(2) {
        let (mut a, b) = (w[0], w[1]);
        while a.far(b) >= left && out.len() < n {
            a = a.mix(b, left / a.far(b));
            out.push(a);
            left = step;
        }
        left -= a.far(b);
    }
    out.resize(n, p[p.len() - 1]);
    out
}

/// How far `p` is from the straight line through `a` and `b`.
fn off(p: Dot, a: Dot, b: Dot) -> f32 {
    let long = a.far(b);
    if long < 0.001 { p.far(a) } else { ((b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x)).abs() / long }
}

/// How far `p` is from a stretch between two points.
fn beside(p: Dot, a: Dot, b: Dot) -> f32 {
    let long = a.far(b).powi(2);
    let t = if long > 0.0 { ((p.x - a.x) * (b.x - a.x) + (p.y - a.y) * (b.y - a.y)) / long } else { 0.0 };
    p.far(a.mix(b, t.clamp(0.0, 1.0)))
}

/// How well an outline fits the hand: how far both are from each other on average, as a part of the size.
/// Both ways, so that a corner the hand never went to counts too.
fn misses(hand: &[Dot], outline: &[Dot], size: f32) -> f32 {
    let away = |p: &Dot, line: &[Dot]| line.windows(2).map(|w| beside(*p, w[0], w[1])).fold(f32::MAX, f32::min);
    let there: f32 = hand.iter().map(|p| away(p, outline)).sum::<f32>() / hand.len() as f32;
    let steps = even(outline, 48);
    let back: f32 = steps.iter().map(|p| away(p, hand)).sum::<f32>() / steps.len() as f32;
    (there * 0.65 + back * 0.35) / size
}

/// The four sides around the points, turned by `turn`. A few that went too far do not count.
fn boxed(p: &[Dot], turn: f32) -> Vec<Dot> {
    let (sin, cos) = turn.sin_cos();
    // The middle of the points near each edge: that is where the hand meant the side to be.
    let sides = |v: Vec<f32>| {
        let (lo, hi) = v.iter().fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(*v), b.max(*v)));
        let near = (hi - lo) * 0.12;
        let mean = |v: Vec<f32>| v.iter().sum::<f32>() / v.len().max(1) as f32;
        (mean(v.iter().copied().filter(|v| *v < lo + near).collect()), mean(v.iter().copied().filter(|v| *v > hi - near).collect()))
    };
    let (l, r) = sides(p.iter().map(|d| d.x * cos + d.y * sin).collect());
    let (t, b) = sides(p.iter().map(|d| d.y * cos - d.x * sin).collect());
    [(l, t), (r, t), (r, b), (l, b)].map(|(u, v)| Dot::new(u * cos - v * sin, u * sin + v * cos)).to_vec()
}

/// The best rectangle: upright unless the hand clearly meant another way, and a square if it is nearly one.
fn rectangle(p: &[Dot], size: f32) -> (f32, Vec<Dot>) {
    let closed = |c: &[Dot]| c.iter().chain(c.first()).copied().collect::<Vec<_>>();
    let at = |deg: i32| {
        let c = boxed(p, (deg as f32).to_radians());
        (misses(p, &closed(&c), size), c)
    };
    let (turn, best) = (-44..45).step_by(4).map(|d| (d, at(d))).min_by(|a, b| a.1 .0.total_cmp(&b.1 .0)).expect("some angles");
    let upright = at(0);
    let (miss, c) = if turn.abs() <= 14 || upright.0 < best.0 * 1.5 { upright } else { best };
    let (w, h) = (c[0].far(c[1]), c[1].far(c[2]));
    if (w / h.max(1.0)).ln().abs() > 0.16 {
        return (miss, c);
    }
    let mid = c[0].mix(c[2], 0.5);
    let side = (w + h) / 2.0;
    let grow = |d: &Dot| {
        // Along its own two directions.
        let (ux, uy) = ((c[1].x - c[0].x) / w, (c[1].y - c[0].y) / w);
        let (u, v) = ((d.x - mid.x) * ux + (d.y - mid.y) * uy, (d.y - mid.y) * ux - (d.x - mid.x) * uy);
        let (u, v) = (u.signum() * side / 2.0, v.signum() * side / 2.0);
        Dot::new(mid.x + u * ux - v * uy, mid.y + u * uy + v * ux)
    };
    (miss, c.iter().map(grow).collect())
}

/// The biggest triangle between points of the hand.
fn triangle(p: &[Dot]) -> Vec<Dot> {
    let p: Vec<Dot> = p.iter().step_by(3).copied().collect();
    let area = |a: Dot, b: Dot, c: Dot| ((b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)).abs();
    let (mut best, mut out) = (0.0, vec![p[0]; 3]);
    for i in 0..p.len() {
        for j in i + 1..p.len() {
            for k in j + 1..p.len() {
                let a = area(p[i], p[j], p[k]);
                if a > best {
                    (best, out) = (a, vec![p[i], p[j], p[k]]);
                }
            }
        }
    }
    out
}

/// `least`: how big it must be at least. Below that people write, not draw.
pub fn recognise(hand: &[Dot], least: f32) -> Option<Shape> {
    if hand.len() < 3 {
        return None;
    }
    let edges = |v: fn(&Dot) -> f32| hand.iter().map(v).fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(v), b.max(v)));
    let ((l, r), (t, b)) = (edges(|d| d.x), edges(|d| d.y));
    let size = (r - l).hypot(b - t);
    if size < least.max(8.0) {
        return None;
    }
    let p = even(hand, 96);
    let (first, last, long) = (p[0], p[95], length(&p));
    let chord = first.far(last);
    if chord > long * 0.8 && p.iter().all(|d| off(*d, first, last) < chord * 0.08) {
        return Some(Shape::Line);
    }
    // Open, or as flat as a line that went there and back.
    if chord > size * 0.45 || (r - l).min(b - t) < size * 0.12 {
        return None;
    }
    let corners = triangle(&p);
    let sharp: Vec<Dot> = corners.iter().chain(corners.first()).copied().collect();
    let (x, y, rx, ry) = ((l + r) / 2.0, (t + b) / 2.0, (r - l) / 2.0, (b - t) / 2.0);
    let round = Shape::Round { x, y, rx, ry };
    let (boxy, four) = rectangle(&p, size);
    // People draw boxes far more often than anything else with corners, and not carefully.
    let all = [
        (misses(&p, &round.dots(&[]), size), round),
        (boxy * 0.82, Shape::Corners(four)),
        (misses(&p, &sharp, size) * 1.05, Shape::Corners(corners)),
    ];
    let (miss, best) = all.into_iter().min_by(|a, b| a.0.total_cmp(&b.0))?;
    // A scribble runs around more often than once.
    let outline = length(&best.dots(&[]));
    if miss > 0.055 || !(0.72..1.4).contains(&(long / outline)) {
        return None;
    }
    Some(match best {
        Shape::Round { x, y, rx, ry } if (rx / ry).ln().abs() < 0.25 => Shape::Round { x, y, rx: (rx + ry) / 2.0, ry: (rx + ry) / 2.0 },
        other => other,
    })
}

/// A line that is nearly level, upright or halfway becomes exactly that.
pub fn straight(a: Dot, b: Dot) -> Dot {
    let (long, way) = (a.far(b), (b.y - a.y).atan2(b.x - a.x));
    let near = (way / (PI / 4.0)).round() * (PI / 4.0);
    let b = Dot { w: 1.0, ..b };
    if (way - near).abs() < 4f32.to_radians() { Dot::new(a.x + near.cos() * long, a.y + near.sin() * long) } else { b }
}

impl Shape {
    /// Its line. `hand`: for where a straight one begins and ends.
    pub fn dots(&self, hand: &[Dot]) -> Vec<Dot> {
        match self {
            Shape::Line => hand.first().zip(hand.last()).map_or(vec![], |(a, b)| vec![Dot::new(a.x, a.y), straight(*a, *b)]),
            Shape::Round { x, y, rx, ry } => {
                (0..=128).map(|i| i as f32 / 128.0 * TAU).map(|t| Dot::new(x + rx * t.cos(), y + ry * t.sin())).collect()
            }
            Shape::Corners(c) => c.iter().chain(c.first()).map(|d| Dot::new(d.x, d.y)).collect(),
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Shape::Line => "line",
            Shape::Round { rx, ry, .. } if rx == ry => "circle",
            Shape::Round { .. } => "oval",
            Shape::Corners(c) if c.len() == 3 => "triangle",
            Shape::Corners(_) => "rectangle",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A hand that trembles a little, always in the same way.
    fn shaky(points: impl Iterator<Item = (f32, f32)>) -> Vec<Dot> {
        let tremble = |(i, (x, y)): (usize, (f32, f32))| Dot::new(x + (i as f32 * 1.7).sin() * 3.0, y + (i as f32 * 2.3).cos() * 3.0);
        points.enumerate().map(tremble).collect()
    }

    fn along(corners: &[(f32, f32)]) -> Vec<Dot> {
        shaky(corners.windows(2).flat_map(|w| {
            let (a, b) = (w[0], w[1]);
            (0..20).map(move |i| i as f32 / 20.0).map(move |t| (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t))
        }))
    }

    fn name(hand: &[Dot]) -> Option<&'static str> {
        recognise(hand, 50.0).map(|s| s.name())
    }

    #[test]
    fn a_wobbly_circle_is_a_circle() {
        // It does not quite close, and is a little flat.
        let hand = shaky((0..60).map(|i| i as f32 / 60.0 * 6.1).map(|t| (300.0 + 100.0 * t.cos(), 200.0 + 88.0 * t.sin())));
        let Some(Shape::Round { x, y, rx, ry }) = recognise(&hand, 50.0) else { panic!("{:?}", recognise(&hand, 50.0)) };
        assert!((x - 300.0).abs() < 6.0 && (y - 200.0).abs() < 6.0 && rx == ry && (rx - 94.0).abs() < 6.0);
        let flat = shaky((0..60).map(|i| i as f32 / 60.0 * TAU).map(|t| (300.0 + 160.0 * t.cos(), 200.0 + 70.0 * t.sin())));
        assert_eq!(name(&flat), Some("oval"));
    }

    #[test]
    fn corners_are_found_wherever_the_hand_began() {
        let hand = along(&[(200.0, 100.0), (300.0, 104.0), (302.0, 220.0), (100.0, 217.0), (98.0, 100.0), (195.0, 98.0)]);
        let Some(Shape::Corners(c)) = recognise(&hand, 50.0) else { panic!("{:?}", recognise(&hand, 50.0)) };
        assert!(c.len() == 4 && c[0].y == c[1].y && c[1].x == c[2].x, "upright: {c:?}");
        assert_eq!(name(&along(&[(200.0, 100.0), (300.0, 260.0), (100.0, 255.0), (197.0, 104.0)])), Some("triangle"));
    }

    #[test]
    fn a_line_is_set_straight_and_a_scribble_stays() {
        let hand = along(&[(100.0, 100.0), (400.0, 108.0)]);
        assert_eq!(recognise(&hand, 50.0), Some(Shape::Line));
        let line = Shape::Line.dots(&hand);
        assert!(line.len() == 2 && (line[0].y - line[1].y).abs() < 0.01, "{line:?}");
        assert_eq!(name(&along(&[(100.0, 100.0), (300.0, 120.0), (110.0, 140.0), (300.0, 160.0), (110.0, 180.0)])), None);
        assert_eq!(name(&[Dot::new(1.0, 1.0); 9]), None);
    }

    #[test]
    fn careless_boxes_are_still_boxes() {
        // Round corners, sides that bulge, an end that went too far: what used to have five or six corners.
        let soft = |w: f32, h: f32, power: f32, turn: f32| {
            let at = move |i: i32| {
                let (s, c) = (i as f32 / 70.0 * TAU * 1.03 + 2.2).sin_cos();
                let one = |v: f32, half: f32| v.signum() * v.abs().powf(power) * half;
                let (u, v) = (one(c, w), one(s, h));
                (400.0 + u * turn.cos() - v * turn.sin(), 400.0 + u * turn.sin() + v * turn.cos())
            };
            shaky((0..70).map(at))
        };
        for (w, h) in [(90.0, 90.0), (160.0, 80.0), (60.0, 120.0)] {
            for turn in [0.0, 0.08, -0.12] {
                assert_eq!(name(&soft(w, h, 0.3, turn)), Some("rectangle"), "{w} {h} {turn}");
            }
            assert_ne!(name(&soft(w, h, 1.0, 0.0)), Some("rectangle"), "{w} {h}");
        }
        let crooked = along(&[(100.0, 100.0), (205.0, 92.0), (300.0, 108.0), (312.0, 210.0), (296.0, 300.0), (190.0, 308.0), (92.0, 296.0), (106.0, 200.0), (104.0, 96.0)]);
        let Some(Shape::Corners(c)) = recognise(&crooked, 50.0) else { panic!() };
        assert!(c.len() == 4 && (c[0].y - c[1].y).abs() < 0.01 && (c[0].far(c[1]) - c[1].far(c[2])).abs() < 0.01, "a square: {c:?}");
        // Letters stay letters.
        assert_eq!(recognise(&shaky((0..40).map(|i| i as f32 / 40.0 * TAU).map(|t| (50.0 + 14.0 * t.cos(), 50.0 + 14.0 * t.sin()))), 60.0), None);
    }
}
