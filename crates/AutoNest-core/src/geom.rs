//! Basic 2D geometry primitives used across the nesting engine.
//!
//! Convention: coordinates are plain mathematical coordinates (y up).
//! A ring is "positive" (counter-clockwise) when its signed area is > 0.

use std::ops::{Add, Mul, Sub};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }

    pub fn dot(self, other: Point) -> f64 {
        self.x * other.x + self.y * other.y
    }

    pub fn cross(self, other: Point) -> f64 {
        self.x * other.y - self.y * other.x
    }

    pub fn norm2(self) -> f64 {
        self.dot(self)
    }

    pub fn norm(self) -> f64 {
        self.norm2().sqrt()
    }

    pub fn dist(self, other: Point) -> f64 {
        (self - other).norm()
    }

    pub fn rotate(self, radians: f64) -> Point {
        let (s, c) = radians.sin_cos();
        Point::new(self.x * c - self.y * s, self.x * s + self.y * c)
    }

    pub fn almost_equal(self, other: Point, eps: f64) -> bool {
        (self.x - other.x).abs() < eps && (self.y - other.y).abs() < eps
    }
}

impl Add for Point {
    type Output = Point;
    fn add(self, rhs: Point) -> Point {
        Point::new(self.x + rhs.x, self.y + rhs.y)
    }
}

impl Sub for Point {
    type Output = Point;
    fn sub(self, rhs: Point) -> Point {
        Point::new(self.x - rhs.x, self.y - rhs.y)
    }
}

impl Mul<f64> for Point {
    type Output = Point;
    fn mul(self, rhs: f64) -> Point {
        Point::new(self.x * rhs, self.y * rhs)
    }
}

/// A closed ring of points (last point is implicitly connected to the first).
pub type Ring = Vec<Point>;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    pub fn min_x(&self) -> f64 {
        self.x
    }
    pub fn min_y(&self) -> f64 {
        self.y
    }
    pub fn max_x(&self) -> f64 {
        self.x + self.width
    }
    pub fn max_y(&self) -> f64 {
        self.y + self.height
    }
    pub fn center(&self) -> Point {
        Point::new(self.x + self.width * 0.5, self.y + self.height * 0.5)
    }
    pub fn union(&self, other: &Rect) -> Rect {
        let min_x = self.min_x().min(other.min_x());
        let min_y = self.min_y().min(other.min_y());
        let max_x = self.max_x().max(other.max_x());
        let max_y = self.max_y().max(other.max_y());
        Rect {
            x: min_x,
            y: min_y,
            width: max_x - min_x,
            height: max_y - min_y,
        }
    }
    pub fn expand(&self, margin: f64) -> Rect {
        Rect {
            x: self.x - margin,
            y: self.y - margin,
            width: self.width + 2.0 * margin,
            height: self.height + 2.0 * margin,
        }
    }
}

/// Signed area via the shoelace formula. Positive = counter-clockwise.
pub fn signed_area(ring: &[Point]) -> f64 {
    if ring.len() < 3 {
        return 0.0;
    }
    let mut sum = 0.0;
    for i in 0..ring.len() {
        let a = ring[i];
        let b = ring[(i + 1) % ring.len()];
        sum += a.x * b.y - b.x * a.y;
    }
    sum * 0.5
}

pub fn area_abs(ring: &[Point]) -> f64 {
    signed_area(ring).abs()
}

pub fn bounds(ring: &[Point]) -> Rect {
    if ring.is_empty() {
        return Rect::default();
    }
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for p in ring {
        if p.x < min_x {
            min_x = p.x;
        }
        if p.y < min_y {
            min_y = p.y;
        }
        if p.x > max_x {
            max_x = p.x;
        }
        if p.y > max_y {
            max_y = p.y;
        }
    }
    Rect {
        x: min_x,
        y: min_y,
        width: max_x - min_x,
        height: max_y - min_y,
    }
}

pub fn reverse_ring(ring: &mut [Point]) {
    ring.reverse();
}

pub fn rotate_ring(ring: &[Point], radians: f64) -> Ring {
    ring.iter().map(|p| p.rotate(radians)).collect()
}

/// Mirror a ring across the y axis (negate x).
pub fn mirror_x(ring: &[Point]) -> Ring {
    ring.iter().map(|p| Point::new(-p.x, p.y)).collect()
}

/// Mirror a ring across the x axis (negate y).
pub fn mirror_y(ring: &[Point]) -> Ring {
    ring.iter().map(|p| Point::new(p.x, -p.y)).collect()
}

pub fn translate_ring(ring: &[Point], offset: Point) -> Ring {
    ring.iter().map(|p| *p + offset).collect()
}

/// Ray-casting point in polygon test. Points exactly on the boundary are
/// reported as inside.
pub fn point_in_ring(point: Point, ring: &[Point]) -> bool {
    let n = ring.len();
    if n < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = n - 1;
    for i in 0..n {
        let a = ring[i];
        let b = ring[j];
        if point_on_segment(point, a, b, 1e-9) {
            return true;
        }
        let intersects = ((a.y > point.y) != (b.y > point.y))
            && (point.x < (b.x - a.x) * (point.y - a.y) / (b.y - a.y) + a.x);
        if intersects {
            inside = !inside;
        }
        j = i;
    }
    inside
}

pub fn point_on_segment(p: Point, a: Point, b: Point, eps: f64) -> bool {
    let ab = b - a;
    let ap = p - a;
    let cross = ab.cross(ap);
    let len = ab.norm();
    if len < eps {
        return p.dist(a) < eps;
    }
    if (cross / len).abs() > eps {
        return false;
    }
    let dot = ab.dot(ap);
    dot >= -eps * len && dot <= ab.norm2() + eps * len
}

/// Convex hull (monotone chain). Returns counter-clockwise ring.
pub fn convex_hull(points: &[Point]) -> Ring {
    if points.len() <= 1 {
        return points.to_vec();
    }
    let mut pts = points.to_vec();
    pts.sort_by(|a, b| {
        a.x.partial_cmp(&b.x)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.y.partial_cmp(&b.y).unwrap_or(std::cmp::Ordering::Equal))
    });
    pts.dedup_by(|a, b| a.almost_equal(*b, 1e-12));
    if pts.len() <= 2 {
        return pts;
    }
    let mut lower: Vec<Point> = Vec::with_capacity(pts.len());
    for &p in &pts {
        while lower.len() >= 2 {
            let o = lower[lower.len() - 2];
            let a = lower[lower.len() - 1];
            if (a - o).cross(p - o) <= 0.0 {
                lower.pop();
            } else {
                break;
            }
        }
        lower.push(p);
    }
    let mut upper: Vec<Point> = Vec::with_capacity(pts.len());
    for &p in pts.iter().rev() {
        while upper.len() >= 2 {
            let o = upper[upper.len() - 2];
            let a = upper[upper.len() - 1];
            if (a - o).cross(p - o) <= 0.0 {
                upper.pop();
            } else {
                break;
            }
        }
        upper.push(p);
    }
    lower.pop();
    upper.pop();
    lower.extend(upper);
    lower
}

/// A shape made of one outer boundary and zero or more holes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shape {
    pub outer: Ring,
    pub holes: Vec<Ring>,
}

impl Shape {
    pub fn new(outer: Ring) -> Self {
        Self {
            outer,
            holes: Vec::new(),
        }
    }

    pub fn with_holes(outer: Ring, holes: Vec<Ring>) -> Self {
        Self { outer, holes }
    }

    pub fn area(&self) -> f64 {
        let mut a = area_abs(&self.outer);
        for h in &self.holes {
            a -= area_abs(h);
        }
        a.max(0.0)
    }

    pub fn bounds(&self) -> Rect {
        bounds(&self.outer)
    }

    pub fn rotate(&self, radians: f64) -> Shape {
        Shape {
            outer: rotate_ring(&self.outer, radians),
            holes: self
                .holes
                .iter()
                .map(|h| rotate_ring(h, radians))
                .collect(),
        }
    }

    pub fn translate(&self, offset: Point) -> Shape {
        Shape {
            outer: translate_ring(&self.outer, offset),
            holes: self
                .holes
                .iter()
                .map(|h| translate_ring(h, offset))
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(x: f64, y: f64, w: f64, h: f64) -> Ring {
        vec![
            Point::new(x, y),
            Point::new(x + w, y),
            Point::new(x + w, y + h),
            Point::new(x, y + h),
        ]
    }

    #[test]
    fn area_of_ccw_square_is_positive() {
        assert!((signed_area(&square(0.0, 0.0, 10.0, 5.0)) - 50.0).abs() < 1e-9);
    }

    #[test]
    fn bounds_work() {
        let b = bounds(&square(2.0, 3.0, 10.0, 5.0));
        assert_eq!(b, Rect { x: 2.0, y: 3.0, width: 10.0, height: 5.0 });
    }

    #[test]
    fn point_in_ring_works() {
        let s = square(0.0, 0.0, 10.0, 10.0);
        assert!(point_in_ring(Point::new(5.0, 5.0), &s));
        assert!(!point_in_ring(Point::new(15.0, 5.0), &s));
        assert!(point_in_ring(Point::new(0.0, 0.0), &s));
    }

    #[test]
    fn hull_of_square_with_inner_point() {
        let mut pts = square(0.0, 0.0, 10.0, 10.0);
        pts.push(Point::new(5.0, 5.0));
        let hull = convex_hull(&pts);
        assert_eq!(hull.len(), 4);
        assert!((area_abs(&hull) - 100.0).abs() < 1e-9);
    }
}
