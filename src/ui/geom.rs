//! Points, sizes and rectangles in DIP (1/96 inch), and ways to cut a rectangle into parts.

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Size {
    pub w: f32,
    pub h: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w: w.max(0.0), h: h.max(0.0) }
    }

    /// A rectangle of `inner` size in the middle of `outer`, which starts at 0,0.
    pub fn centered(outer: Size, inner: Size) -> Rect {
        Rect { x: (outer.w - inner.w) / 2.0, y: (outer.h - inner.h) / 2.0, w: inner.w, h: inner.h }
    }

    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    /// The left and top edges are inside, the right and bottom ones are not.
    pub fn contains(&self, p: Point) -> bool {
        p.x >= self.x && p.x < self.right() && p.y >= self.y && p.y < self.bottom()
    }

    pub fn inset(&self, d: f32) -> Rect {
        Rect { x: self.x + d, y: self.y + d, w: (self.w - 2.0 * d).max(0.0), h: (self.h - 2.0 * d).max(0.0) }
    }

    pub fn translate(&self, dx: f32, dy: f32) -> Rect {
        Rect { x: self.x + dx, y: self.y + dy, ..*self }
    }

    pub fn intersects(&self, o: &Rect) -> bool {
        self.x < o.right() && o.x < self.right() && self.y < o.bottom() && o.y < self.bottom()
    }

    /// The part both cover; empty (zero size) when they do not meet.
    pub fn intersection(&self, o: &Rect) -> Rect {
        let (x, y) = (self.x.max(o.x), self.y.max(o.y));
        Rect::new(x, y, self.right().min(o.right()) - x, self.bottom().min(o.bottom()) - y)
    }

    pub fn take_left(&mut self, w: f32) -> Rect {
        let w = w.clamp(0.0, self.w);
        let part = Rect { w, ..*self };
        self.x += w;
        self.w -= w;
        part
    }

    pub fn take_right(&mut self, w: f32) -> Rect {
        let w = w.clamp(0.0, self.w);
        self.w -= w;
        Rect { x: self.right(), w, ..*self }
    }

    pub fn take_top(&mut self, h: f32) -> Rect {
        let h = h.clamp(0.0, self.h);
        let part = Rect { h, ..*self };
        self.y += h;
        self.h -= h;
        part
    }

    pub fn take_bottom(&mut self, h: f32) -> Rect {
        let h = h.clamp(0.0, self.h);
        self.h -= h;
        Rect { y: self.bottom(), h, ..*self }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_helpers_split_and_hit() {
        let r = Rect { x: 10.0, y: 20.0, w: 100.0, h: 50.0 };
        assert!(r.contains(Point { x: 10.0, y: 20.0 }));
        assert!(!r.contains(Point { x: 110.0, y: 40.0 }), "the right edge is outside");
        assert_eq!(r.inset(5.0), Rect { x: 15.0, y: 25.0, w: 90.0, h: 40.0 });
        assert_eq!(r.inset(60.0).w, 0.0, "never negative");
        assert!(r.intersects(&Rect { x: 100.0, y: 60.0, w: 20.0, h: 20.0 }));
        assert!(!r.intersects(&Rect { x: 110.0, y: 20.0, w: 5.0, h: 5.0 }), "touching is not overlapping");
        let mut rest = r;
        assert_eq!(rest.take_left(30.0), Rect { x: 10.0, y: 20.0, w: 30.0, h: 50.0 });
        assert_eq!(rest.take_right(20.0), Rect { x: 90.0, y: 20.0, w: 20.0, h: 50.0 });
        assert_eq!(rest.take_top(10.0), Rect { x: 40.0, y: 20.0, w: 50.0, h: 10.0 });
        assert_eq!(rest.take_bottom(15.0), Rect { x: 40.0, y: 55.0, w: 50.0, h: 15.0 });
        assert_eq!(rest, Rect { x: 40.0, y: 30.0, w: 50.0, h: 25.0 });
        assert_eq!(rest.take_left(500.0).w, 50.0, "takes at most what is there");
        assert_eq!(rest.w, 0.0);
        assert_eq!(r.right(), 110.0);
        assert_eq!(r.bottom(), 70.0);
        assert_eq!(r.translate(0.0, -20.0).y, 0.0);
        assert_eq!(Rect::centered(Size { w: 200.0, h: 100.0 }, Size { w: 50.0, h: 20.0 }), Rect { x: 75.0, y: 40.0, w: 50.0, h: 20.0 });
    }
}
