//! Drawing on a picture. The picture is kept as it was; what is drawn is a list of marks over it, so that each
//! one can be moved, removed and brought back. It is handed out in squares: only those that changed are new.

mod ink;
mod mark;
mod shape;

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use ink::{bounds, Field, Piece, Square, Trail};
pub use ink::{Pen, PENS, TILE};
pub use mark::{Back, Change, Mark, Words};
pub use shape::{recognise, Shape};

pub type Rgb = [u8; 3];

/// A point of a line. `w`: how thick it is there, 1 is all of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dot {
    pub x: f32,
    pub y: f32,
    pub w: f32,
}

impl Dot {
    pub fn new(x: f32, y: f32) -> Dot {
        Dot { x, y, w: 1.0 }
    }
    fn far(self, o: Dot) -> f32 {
        (self.x - o.x).hypot(self.y - o.y)
    }
    fn mix(self, o: Dot, t: f32) -> Dot {
        Dot { x: self.x + (o.x - self.x) * t, y: self.y + (o.y - self.y) * t, w: self.w + (o.w - self.w) * t }
    }
}

/// The picture below: red, green, blue, 255.
struct Base {
    wide: usize,
    high: usize,
    data: Vec<u8>,
}

impl Base {
    /// The colour of an area, all mixed together.
    fn middle(&self, l: i32, t: i32, r: i32, b: i32) -> Rgb {
        let cut = |v: i32, most: usize| v.clamp(0, most as i32) as usize;
        let (l, r, t, b) = (cut(l, self.wide), cut(r, self.wide), cut(t, self.high), cut(b, self.high));
        let (mut sum, mut n) = ([0u64; 3], 0u64);
        for y in t..b {
            for p in self.data[(y * self.wide + l) * 4..(y * self.wide + r.max(l)) * 4].chunks_exact(4) {
                (0..3).for_each(|i| sum[i] += u64::from(p[i]));
                n += 1;
            }
        }
        sum.map(|s| (s / n.max(1)) as u8)
    }
}

/// The line that is being drawn.
struct Live {
    pen: Pen,
    color: Rgb,
    size: f32,
    dots: Vec<Dot>,
    trail: Trail,
    fields: BTreeMap<usize, Field>,
    /// It became a shape; its size and end still follow the hand, from here.
    shape: Option<(Shape, Dot)>,
}

/// An arrow: the line, and the two sides of its head.
fn arrow(a: Dot, b: Dot, size: f32) -> Vec<Vec<Dot>> {
    let b = shape::straight(a, b);
    let (long, way) = (a.far(b), (b.y - a.y).atan2(b.x - a.x));
    let side = (size * 3.4 + 10.0).min(long * 0.55);
    let wing = |turn: f32| Dot::new(b.x - (way + turn).cos() * side, b.y - (way + turn).sin() * side);
    vec![vec![a, b], vec![wing(0.52), b, wing(-0.52)]]
}

pub struct Sheet {
    base: Base,
    /// Every state so far, and which of them is shown.
    states: Vec<Vec<Rc<Mark>>>,
    at: usize,
    live: Option<Live>,
    /// Being pulled about: an arrow, a hidden part, or marks that are moved. They lie over the others.
    held: Vec<Mark>,
    /// Those below that are not shown, because they are being moved or written again.
    lifted: Vec<Rc<Mark>>,
    /// The squares that look different since they were asked for last.
    changed: BTreeSet<usize>,
}

impl Sheet {
    /// `data`: blue, green, red, 255, as Windows hands it over.
    pub fn new(wide: usize, high: usize, data: &[u8]) -> Sheet {
        let data = data.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], 255]).collect();
        let base = Base { wide: wide.max(1), high: high.max(1), data };
        let mut s = Sheet { base, states: vec![vec![]], at: 0, live: None, held: vec![], lifted: vec![], changed: BTreeSet::new() };
        s.changed = (0..s.count()).collect();
        s
    }

    fn across(&self) -> usize {
        self.base.wide.div_ceil(TILE)
    }

    pub fn count(&self) -> usize {
        self.across() * self.base.high.div_ceil(TILE)
    }

    /// Left, top, width, height of a square.
    pub fn place(&self, i: usize) -> [usize; 4] {
        let (l, t) = (i % self.across() * TILE, i / self.across() * TILE);
        [l, t, TILE.min(self.base.wide - l), TILE.min(self.base.high - t)]
    }

    pub fn marks(&self) -> &[Rc<Mark>] {
        &self.states[self.at]
    }

    pub fn can_undo(&self) -> bool {
        self.at > 0
    }

    pub fn can_redo(&self) -> bool {
        self.at + 1 < self.states.len()
    }

    /// The squares an area lies in.
    fn squares(&self, [l, t, r, b]: [f32; 4]) -> Vec<usize> {
        let (wide, high) = (self.base.wide as f32, self.base.high as f32);
        if r < 0.0 || b < 0.0 || l >= wide || t >= high || r < l {
            return vec![];
        }
        let cut = |v: f32, most: f32| (v.clamp(0.0, most - 1.0) / TILE as f32) as usize;
        let (x, across) = (cut(l, wide)..=cut(r, wide), self.across());
        (cut(t, high)..=cut(b, high)).flat_map(|y| x.clone().map(move |x| y * across + x)).collect()
    }

    fn touch(&mut self, area: [f32; 4]) {
        let s = self.squares(area);
        self.changed.extend(s);
    }

    fn set(&mut self, marks: Vec<Rc<Mark>>) {
        self.states.truncate(self.at + 1);
        self.states.push(marks);
        self.go_to(self.at + 1);
    }

    /// Show another state; what differs is drawn again.
    fn go_to(&mut self, to: usize) {
        let only = |x: &[Rc<Mark>], y: &[Rc<Mark>]| -> Vec<[f32; 4]> {
            x.iter().filter(|m| !y.iter().any(|o| Rc::ptr_eq(m, o))).map(|m| m.bounds()).collect()
        };
        let (a, b) = (&self.states[self.at], &self.states[to]);
        let areas = [only(a, b), only(b, a)].concat();
        self.at = to;
        areas.into_iter().for_each(|b| self.touch(b));
    }

    pub fn undo(&mut self) {
        if self.can_undo() {
            self.go_to(self.at - 1);
        }
    }

    pub fn redo(&mut self) {
        if self.can_redo() {
            self.go_to(self.at + 1);
        }
    }

    pub fn clear(&mut self) {
        if !self.marks().is_empty() {
            self.set(vec![]);
        }
    }

    pub fn add(&mut self, m: Mark) {
        let mut all = self.marks().to_vec();
        all.push(Rc::new(m));
        self.set(all);
    }

    /// The mark on top at this place.
    pub fn find(&self, x: f32, y: f32) -> Option<Rc<Mark>> {
        self.marks().iter().rev().find(|m| m.hit(x, y)).cloned()
    }

    /// All that lie in an area, or partly.
    pub fn within(&self, [l, t, r, b]: [f32; 4]) -> Vec<Rc<Mark>> {
        let touches = |m: &&Rc<Mark>| {
            let o = m.bounds();
            o[0] < r && o[2] > l && o[1] < b && o[3] > t
        };
        self.marks().iter().filter(touches).cloned().collect()
    }

    pub fn remove(&mut self, list: &[Rc<Mark>]) {
        let left: Vec<_> = self.marks().iter().filter(|o| !list.iter().any(|m| Rc::ptr_eq(o, m))).cloned().collect();
        if left.len() < self.marks().len() {
            self.set(left);
        }
    }

    /// Show something over the others that is not decided yet.
    pub fn hold(&mut self, m: Vec<Mark>) {
        let areas: Vec<_> = self.held.iter().chain(&m).map(Mark::bounds).collect();
        areas.into_iter().for_each(|b| self.touch(b));
        self.held = m;
    }

    pub fn hold_arrow(&mut self, pen: Pen, color: Rgb, size: f32, a: Dot, b: Dot) {
        self.hold((a.far(b) > 6.0).then(|| Mark::Line { pen, color, size, lines: arrow(a, b, size), smooth: false }).into_iter().collect());
    }

    /// Keep what is held. Those that were lifted from the others take their old places again.
    pub fn keep(&mut self) -> Vec<Rc<Mark>> {
        let (lifted, held) = (self.lift(vec![]), std::mem::take(&mut self.held));
        if held.is_empty() {
            return lifted;
        }
        held.iter().map(Mark::bounds).collect::<Vec<_>>().into_iter().for_each(|b| self.touch(b));
        if held.len() == lifted.len() && held.iter().zip(&lifted).all(|(a, b)| *a == **b) {
            return lifted; // only touched: nothing to undo
        }
        let new: Vec<_> = held.into_iter().map(Rc::new).collect();
        let mut all = self.marks().to_vec();
        for (i, m) in new.iter().enumerate() {
            match lifted.get(i).and_then(|old| all.iter().position(|o| Rc::ptr_eq(o, old))) {
                Some(at) => all[at] = m.clone(),
                None => all.push(m.clone()),
            }
        }
        self.set(all);
        new
    }

    /// Leave some out of the picture for now. Gives those that were left out before.
    pub fn lift(&mut self, list: Vec<Rc<Mark>>) -> Vec<Rc<Mark>> {
        let areas: Vec<_> = self.lifted.iter().chain(&list).map(|m| m.bounds()).collect();
        areas.into_iter().for_each(|b| self.touch(b));
        std::mem::replace(&mut self.lifted, list)
    }

    /// The lifted ones follow the mouse. Says where they are now.
    pub fn pull(&mut self, by: &Change) -> Option<[f32; 4]> {
        let new: Vec<Mark> = self.lifted.iter().map(|m| m.changed(by)).collect();
        let place = frame(new.iter());
        self.hold(new);
        place
    }

    /// Words that grew are written again in their new size, so that they are sharp. `write`: how wide and high
    /// they are then, and what they cover.
    pub fn redo_words(&mut self, write: impl Fn(&str, f32) -> Option<(usize, usize, Vec<u8>)>) {
        for m in &mut self.held {
            let Mark::Text { x, y, words, zoom, .. } = m else { continue };
            let size = (words.size * *zoom).clamp(6.0, 600.0);
            if (*zoom - 1.0).abs() < 0.01 {
                continue;
            }
            if let Some((wide, high, cover)) = write(&words.text, size) {
                *x = (*x + (words.wide as f32 - wide as f32) / 2.0).round();
                *y = (*y + (words.high as f32 - high as f32) / 2.0).round();
                *words = Rc::new(Words { text: words.text.clone(), size, wide, high, cover });
                *zoom = 1.0;
            }
        }
    }

    pub fn begin(&mut self, pen: Pen, color: Rgb, size: f32, x: f32, y: f32) {
        let w = if pen == Pen::Brush { 0.55 } else { 1.0 };
        let trail = Trail::new(pen, size);
        self.live = Some(Live { pen, color, size, dots: vec![], trail, fields: BTreeMap::new(), shape: None });
        self.push(Dot { x, y, w });
    }

    fn push(&mut self, d: Dot) {
        let Some(mut l) = self.live.take() else { return };
        l.dots.push(d);
        let mut new: Vec<Piece> = vec![];
        l.trail.grow(&l.dots, false, &mut new);
        // Up to the mouse itself, not only halfway there. The finished line is drawn anew, without this.
        if let (true, [.., a, b]) = (l.pen != Pen::Dots, &l.dots[..]) {
            let half = a.mix(*b, 0.5);
            new.extend(Trail::whole(l.pen, l.size, &[half, *b], false));
        }
        for i in self.squares(bounds(&l.dots[l.dots.len().saturating_sub(3)..], l.pen, l.size)) {
            let [x, y, ..] = self.place(i);
            let f = l.fields.entry(i).or_insert_with(Field::new);
            for p in &new {
                f.add(p, l.pen, l.size, x as f32, y as f32);
            }
            self.changed.insert(i);
        }
        self.live = Some(l);
    }

    /// The hand moved. Returns false if it hardly did.
    pub fn go(&mut self, x: f32, y: f32) -> bool {
        let Some(l) = &self.live else { return false };
        let to = Dot::new(x, y);
        if l.shape.is_some() {
            self.form(to);
            return true;
        }
        let last = l.dots.last().copied().unwrap_or(to);
        let step = last.far(to);
        if step < 1.5 {
            return false;
        }
        // A fast hand draws a thin line.
        let w = if l.pen == Pen::Brush { last.w + ((1.12 - step / 42.0).clamp(0.28, 1.0) - last.w) * 0.3 } else { 1.0 };
        self.push(Dot { w, ..to });
        step > 3.0
    }

    /// The shape follows the hand: a line with its end, the others grow and shrink around their middle.
    fn form(&mut self, to: Dot) {
        let Some((l, (shape, from))) = self.live.as_ref().and_then(|l| Some((l, l.shape.as_ref()?))) else { return };
        let dots = if *shape == Shape::Line {
            vec![Dot { w: 1.0, ..l.dots[0] }, shape::straight(l.dots[0], to)]
        } else {
            let all = shape.dots(&l.dots);
            let n = all.len() as f32 - 1.0;
            let sum = all[1..].iter().fold((0.0, 0.0), |s, d| (s.0 + d.x, s.1 + d.y));
            let mid = Dot::new(sum.0 / n, sum.1 / n);
            let by = (mid.far(to) / mid.far(*from).max(1.0)).clamp(0.1, 8.0);
            all.iter().map(|d| Dot::new(mid.x + (d.x - mid.x) * by, mid.y + (d.y - mid.y) * by)).collect()
        };
        let m = Mark::Line { pen: l.pen, color: l.color, size: l.size, lines: vec![dots], smooth: false };
        self.hold(vec![m]);
    }

    /// The hand rests without letting go: if the line looks like a shape, it becomes one.
    /// `least`: smaller ones stay as they are, they may be letters.
    pub fn rest(&mut self, least: f32) -> Option<&'static str> {
        let l = self.live.as_mut().filter(|l| l.shape.is_none())?;
        let (shape, here) = (recognise(&l.dots, least)?, *l.dots.last()?);
        let name = shape.name();
        l.shape = Some((shape, here));
        self.changed.extend(std::mem::take(&mut l.fields).into_keys());
        self.form(here);
        Some(name)
    }

    /// The hand let go.
    pub fn end(&mut self) {
        let Some(l) = self.live.take() else { return };
        if l.shape.is_some() {
            self.keep();
            return;
        }
        self.changed.extend(l.fields.into_keys());
        self.add(Mark::Line { pen: l.pen, color: l.color, size: l.size, lines: vec![l.dots], smooth: true });
    }

    /// Stop whatever is under way, without a trace.
    pub fn stop(&mut self) {
        if let Some(l) = self.live.take() {
            self.changed.extend(l.fields.into_keys());
        }
        self.hold(vec![]);
        self.lift(vec![]);
    }

    /// Which squares must be shown again.
    pub fn take_changed(&mut self) -> Vec<usize> {
        std::mem::take(&mut self.changed).into_iter().collect()
    }

    /// One square as it looks now: red, green, blue, 255.
    pub fn square(&self, i: usize) -> Vec<u8> {
        let [l, t, w, h] = self.place(i);
        let row = |y: usize| &self.base.data[((t + y) * self.base.wide + l) * 4..][..w * 4];
        let mut data: Vec<u8> = (0..h).flat_map(row).copied().collect();
        let mut to = Square { wide: w, high: h, left: l as i32, top: t as i32, data: &mut data };
        let here = |b: [f32; 4]| b[0] < (l + w) as f32 && b[2] > l as f32 && b[1] < (t + h) as f32 && b[3] > t as f32;
        let lifted = |m: &Rc<Mark>| self.lifted.iter().any(|o| Rc::ptr_eq(m, o));
        for m in self.marks().iter().filter(|m| !lifted(m) && here(m.bounds())) {
            m.draw(&self.base, &mut to);
        }
        if let Some((live, f)) = self.live.as_ref().and_then(|l| Some((l, l.fields.get(&i)?))) {
            f.lay(live.pen, live.size, live.color, &mut to);
        }
        for m in self.held.iter().filter(|m| here(m.bounds())) {
            m.draw(&self.base, &mut to);
        }
        data
    }

    /// The whole picture with everything on it: blue, green, red, 255.
    pub fn finished(&self) -> Vec<u8> {
        let mut out = vec![255u8; self.base.data.len()];
        for i in 0..self.count() {
            let ([l, t, w, _], s) = (self.place(i), self.square(i));
            for (y, row) in s.chunks_exact(w * 4).enumerate() {
                let to = &mut out[((t + y) * self.base.wide + l) * 4..][..w * 4];
                to.chunks_exact_mut(4).zip(row.chunks_exact(4)).for_each(|(to, p)| to.copy_from_slice(&[p[2], p[1], p[0], 255]));
            }
        }
        out
    }
}

/// The area around several marks.
pub fn frame<'a>(list: impl Iterator<Item = &'a Mark>) -> Option<[f32; 4]> {
    list.map(Mark::bounds).reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])])
}

/// How a pen looks: a small wave with it. Red, green, blue, and how much of each point is covered.
pub fn sample(pen: Pen, color: Rgb, wide: usize, high: usize, size: f32) -> Vec<u8> {
    use std::f32::consts::{PI, TAU};
    let (w, h) = (wide as f32, high as f32);
    let edge = size / 2.0 + if pen == Pen::Neon { size * 0.9 } else { 3.0 };
    let wave = |i: u8| {
        let t = f32::from(i) / 24.0;
        let thick = if pen == Pen::Brush { 0.3 + 0.9 * (t * PI).sin().powi(2) } else { 1.0 };
        Dot { x: edge + (w - 2.0 * edge) * t, y: h / 2.0 - (t * TAU).sin() * (h / 2.0 - edge), w: thick }
    };
    let mark = Mark::Line { pen, color, size, lines: vec![(0..=24).map(wave).collect()], smooth: true };
    let on = |back: u8| {
        let base = Base { wide, high, data: [back, back, back, 255].repeat(wide * high) };
        let mut data = base.data.clone();
        mark.draw(&base, &mut Square { wide, high, left: 0, top: 0, data: &mut data });
        data
    };
    // Drawn on black and on white: the difference tells how much shines through.
    let mix = |(b, w): (&[u8], &[u8])| {
        let a = 255 - (0..3).map(|i| w[i].saturating_sub(b[i])).max().unwrap_or(0);
        let c = |i: usize| if a == 0 { 0 } else { (u32::from(b[i]) * 255 / u32::from(a)).min(255) as u8 };
        [c(0), c(1), c(2), a]
    };
    on(0).chunks_exact(4).zip(on(255).chunks_exact(4)).flat_map(mix).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: Rgb = [255, 0, 0];

    fn grey(w: usize, h: usize) -> Sheet {
        let mut s = Sheet::new(w, h, &[90u8, 90, 90, 255].repeat(w * h));
        assert_eq!(s.take_changed().len(), s.count());
        s
    }

    fn at(s: &Sheet, x: usize, y: usize) -> Rgb {
        let all = s.finished();
        let i = (y * s.base.wide + x) * 4;
        [all[i + 2], all[i + 1], all[i]]
    }

    #[test]
    fn a_line_is_where_the_hand_was_and_undo_removes_it() {
        let mut s = grey(600, 400);
        assert_eq!(s.count(), 6);
        s.begin(Pen::Pen, RED, 10.0, 200.0, 100.0);
        for x in (210..=320).step_by(10) {
            s.go(x as f32, 100.0);
        }
        assert_eq!(s.take_changed(), [0, 1], "only the squares with the line");
        assert!(s.square(1).chunks(4).any(|p| p[..3] == RED), "seen while it is drawn");
        s.end();
        assert_eq!((at(&s, 260, 100), at(&s, 260, 120), at(&s, 318, 100)), (RED, [90; 3], RED));
        s.undo();
        assert_eq!((at(&s, 260, 100), s.can_undo(), s.can_redo()), ([90; 3], false, true));
        s.redo();
        assert_eq!(at(&s, 260, 100), RED);
        s.clear();
        s.undo();
        assert_eq!(at(&s, 260, 100), RED, "clearing can be taken back too");
    }

    #[test]
    fn a_marker_is_not_darker_where_it_crosses_itself() {
        let mut s = grey(300, 300);
        s.begin(Pen::Marker, [255, 255, 0], 20.0, 50.0, 100.0);
        for (x, y) in [(150.0, 100.0), (250.0, 100.0), (250.0, 200.0), (150.0, 200.0), (150.0, 100.0), (150.0, 20.0)] {
            s.go(x, y);
        }
        s.end();
        assert_eq!(at(&s, 150, 60), at(&s, 100, 100));
        assert!(at(&s, 100, 100)[0] < 200);
    }

    #[test]
    fn a_circle_becomes_perfect_and_still_follows_the_hand() {
        let mut s = grey(512, 512);
        s.begin(Pen::Pen, RED, 8.0, 350.0, 256.0);
        for i in 1..=40 {
            let t = i as f32 / 40.0 * std::f32::consts::TAU;
            s.go(256.0 + 94.0 * t.cos(), 256.0 + (84.0 + 5.0 * (t * 3.0).sin()) * t.sin());
        }
        assert_eq!(s.rest(400.0), None, "too small for a shape");
        assert_eq!(s.rest(50.0), Some("circle"));
        assert_eq!(s.rest(50.0), None, "only once");
        s.go(256.0 + 188.0, 256.0);
        s.end();
        assert_eq!(s.marks().len(), 1);
        let Mark::Line { lines, .. } = &*s.marks()[0] else { panic!() };
        let far: Vec<f32> = lines[0].iter().map(|d| d.far(Dot::new(256.0, 256.0))).collect();
        assert!(far.iter().all(|f| (165.0..200.0).contains(f)), "twice as big: {far:?}");
    }

    #[test]
    fn marks_can_be_moved_and_removed() {
        let mut s = grey(400, 300);
        s.hold_arrow(Pen::Pen, RED, 6.0, Dot::new(50.0, 50.0), Dot::new(150.0, 50.0));
        s.keep();
        assert!(s.find(100.0, 80.0).is_none());
        let m = s.find(100.0, 52.0).unwrap();
        s.lift(vec![m]);
        s.pull(&Change::by(0.0, 100.0));
        assert_eq!((at(&s, 100, 50), at(&s, 100, 150)), ([90; 3], RED), "while it is moved");
        s.keep();
        assert_eq!((at(&s, 100, 50), at(&s, 100, 150), s.marks().len()), ([90; 3], RED, 1));
        let m = s.find(100.0, 150.0).unwrap();
        s.remove(&[m]);
        assert!(s.marks().is_empty() && at(&s, 100, 150) == [90; 3]);
    }

    #[test]
    fn several_are_moved_turned_and_grow_together() {
        let words = Rc::new(Words { text: "x".into(), size: 20.0, wide: 40, high: 20, cover: vec![255; 800] });
        let mut s = grey(600, 600);
        s.add(Mark::Line { pen: Pen::Pen, color: RED, size: 10.0, lines: vec![vec![Dot::new(200.0, 300.0), Dot::new(400.0, 300.0)]], smooth: false });
        s.add(Mark::Text { x: 180.0, y: 290.0, color: RED, back: Back::Filled, words, turn: 0.0, zoom: 1.0 });
        s.add(Mark::Hide { area: [0.0, 500.0, 50.0, 550.0], grain: 8.0 });
        let both = s.within([100.0, 100.0, 500.0, 400.0]);
        assert_eq!(both.len(), 2);
        s.lift(both);
        let quarter = Change { turn: std::f32::consts::FRAC_PI_2, zoom: 2.0, middle: (300.0, 300.0), ..Change::by(0.0, 0.0) };
        s.pull(&quarter);
        let new = s.keep();
        assert_eq!((new.len(), s.marks().len()), (2, 3));
        assert_eq!((at(&s, 300, 480), at(&s, 308, 420), at(&s, 380, 300)), (RED, RED, [90; 3]), "upright and twice as long");
        // The words stood at the left end, so they are at the upper one now: 80 high, 40 wide.
        assert_eq!((at(&s, 300, 100), at(&s, 310, 130), at(&s, 338, 100)), ([255; 3], [255; 3], [90; 3]));
        assert!(s.find(300.0, 70.0).is_some_and(|m| matches!(*m, Mark::Text { .. })));
        s.undo();
        assert_eq!(at(&s, 380, 300), RED);
    }

    #[test]
    fn hidden_parts_have_one_colour_for_each_block() {
        // Black and white lines, like words.
        let data: Vec<u8> = (0..300 * 300).flat_map(|i| [if i % 300 % 2 == 0 { 0 } else { 255 }; 4]).collect();
        let mut s = Sheet::new(300, 300, &data);
        s.hold(vec![Mark::Hide { area: [20.0, 20.0, 280.0, 280.0], grain: 16.0 }]);
        s.keep();
        assert_eq!((at(&s, 10, 10), at(&s, 11, 10)), ([0; 3], [255; 3]));
        for (x, y) in [(20, 20), (255, 255), (256, 256), (257, 100), (270, 270), (30, 270)] {
            assert_eq!(at(&s, x, y), [127; 3], "{x} {y}");
        }
    }

    #[test]
    fn words_stand_in_their_box() {
        let words = Rc::new(Words { text: "x".into(), size: 20.0, wide: 40, high: 20, cover: vec![255; 800] });
        let mut s = grey(300, 300);
        s.add(Mark::Text { x: 100.0, y: 100.0, color: RED, back: Back::Filled, words, turn: 0.0, zoom: 1.0 });
        assert_eq!((at(&s, 110, 110), at(&s, 96, 110), at(&s, 85, 110)), ([255; 3], RED, [90; 3]));
        assert!(s.find(96.0, 110.0).is_some());
    }

    #[test]
    fn a_sample_is_see_through_beside_the_line() {
        for pen in PENS {
            let p = sample(pen, RED, 64, 32, 7.0);
            assert!(p.len() == 64 * 32 * 4 && p[3] < 60, "{pen:?}");
            assert!(p.chunks(4).any(|p| p[3] > 90), "{pen:?}");
        }
    }
}
