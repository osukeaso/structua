//! Streaming PDF path bounds in a fixed output space. Coordinates are mapped
//! when each segment is constructed. Only the CTM subset of graphics state
//! is tracked. Bounds describe segment loci (including zero-length segments),
//! before clipping, fill cancellation, stroke expansion, or rasterization.
//! Text, images, shading and glyph outlines need separate handling.
//! Cubic extrema are analytic, subject to f64 rounding, not outward-rounded.

pub type Point = [f64; 2];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GeometryError {
    NonFinite,
    MissingCurrentPoint,
    RestoreUnderflow,
}

type Checked<T> = Result<T, GeometryError>;

fn finite<const N: usize>(values: [f64; N]) -> Checked<[f64; N]> {
    if values.iter().all(|x| x.is_finite()) {
        Ok(values)
    } else {
        Err(GeometryError::NonFinite)
    }
}

/// PDF six-number matrix. In column notation the rows are (a,c,e), (b,d,f), (0,0,1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Matrix(pub [f64; 6]);

impl Matrix {
    pub const IDENTITY: Self = Self([1., 0., 0., 1., 0., 0.]);

    pub fn transform(self, [x, y]: Point) -> Checked<Point> {
        let [a, b, c, d, e, f] = self.0;
        finite([a * x + c * y + e, b * x + d * y + f])
    }

    /// PDF cm: apply the supplied local transform first, then the old CTM.
    pub fn concat(self, local: Matrix) -> Checked<Self> {
        let [a, b, c, d, e, f] = self.0;
        let [u, v, w, z, x, y] = local.0;
        Ok(Self(finite([
            a * u + c * v,
            b * u + d * v,
            a * w + c * z,
            b * w + d * z,
            a * x + c * y + e,
            b * x + d * y + f,
        ])?))
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bounds {
    pub min: Point,
    pub max: Point,
}

impl Bounds {
    fn include(&mut self, p: Point) {
        for (i, v) in p.into_iter().enumerate() {
            self.min[i] = self.min[i].min(v);
            self.max[i] = self.max[i].max(v);
        }
    }
}

// Roots of the derivative in one output coordinate. Normalize the first
// differences before computing the discriminant. The q formulation avoids
// subtracting nearly equal numbers for the smaller root.
fn extrema([p0, p1, p2, p3]: [f64; 4]) -> Checked<[f64; 2]> {
    let delta = finite([p1 - p0, p2 - p1, p3 - p2])?;
    let scale = delta.iter().map(|x| x.abs()).fold(0., f64::max);
    if scale == 0. {
        return Ok([0.; 2]);
    }
    let [u, v, w] = delta.map(|d| d / scale);
    let a = u - 2. * v + w;
    let b = 2. * (v - u);
    if a == 0. {
        return Ok(if b == 0. { [0.; 2] } else { [-u / b, 0.] });
    }
    let disc = b * b - 4. * a * u;
    if disc <= 0. {
        return Ok([0.; 2]);
    } // a double root cannot reverse direction
    let q = -0.5 * (b + disc.sqrt().copysign(b));
    Ok([q / a, u / q])
}

fn evaluate(mut points: [Point; 4], t: f64) -> Checked<Point> {
    // de Casteljau, using only convex combinations.
    for n in (1..4).rev() {
        for i in 0..n {
            for axis in 0..2 {
                points[i][axis] = (1. - t) * points[i][axis] + t * points[i + 1][axis];
            }
        }
    }
    finite(points[0])
}

#[derive(Debug, Default)]
pub struct Geometry {
    ctm: Matrix,
    stack: Vec<Matrix>,
    // The current path is not part of the graphics state (ISO 32000).
    subpath: Option<(Point, Point)>, // start, current
    bounds: Option<Bounds>,
}

impl Default for Matrix {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Geometry {
    pub fn save(&mut self) {
        self.stack.push(self.ctm);
    }

    pub fn restore(&mut self) -> Checked<()> {
        self.ctm = self.stack.pop().ok_or(GeometryError::RestoreUnderflow)?;
        Ok(())
    }

    pub fn ctm(&self) -> Matrix {
        self.ctm
    }

    pub fn concat(&mut self, local: Matrix) -> Checked<()> {
        self.ctm = self.ctm.concat(local)?;
        Ok(())
    }

    pub fn bounds(&self) -> Option<Bounds> {
        self.bounds
    }

    /// Consume the path at a painting operator or n. W/W* alone do not end it.
    pub fn end_path(&mut self) -> Option<Bounds> {
        self.subpath = None;
        self.bounds.take()
    }

    pub fn move_to(&mut self, p: Point) -> Checked<()> {
        let p = self.ctm.transform(p)?;
        self.subpath = Some((p, p));
        Ok(())
    }

    fn current(&self) -> Checked<(Point, Point)> {
        self.subpath.ok_or(GeometryError::MissingCurrentPoint)
    }

    fn segment(&mut self, end: Point) -> Checked<()> {
        let (start, p) = self.current()?;
        let b = self.bounds.get_or_insert(Bounds { min: p, max: p });
        b.include(p);
        b.include(end);
        self.subpath = Some((start, end));
        Ok(())
    }

    pub fn line_to(&mut self, p: Point) -> Checked<()> {
        self.segment(self.ctm.transform(p)?)
    }

    pub fn close(&mut self) -> Checked<()> {
        self.segment(self.current()?.0)
    }

    pub fn rect(&mut self, x: f64, y: f64, w: f64, h: f64) -> Checked<()> {
        // Validate all corners before committing any path changes.
        let a = self.ctm.transform([x, y])?;
        let b = self.ctm.transform([x + w, y])?;
        let c = self.ctm.transform([x + w, y + h])?;
        let d = self.ctm.transform([x, y + h])?;
        self.subpath = Some((a, a));
        for p in [b, c, d, a] {
            self.segment(p)?;
        }
        Ok(())
    }

    pub fn curve_to(&mut self, a: Point, b: Point, end: Point) -> Checked<()> {
        self.cubic(self.ctm.transform(a)?, b, end)
    }

    pub fn curve_v(&mut self, b: Point, end: Point) -> Checked<()> {
        self.cubic(self.current()?.1, b, end)
    }

    pub fn curve_y(&mut self, a: Point, end: Point) -> Checked<()> {
        self.curve_to(a, end, end)
    }

    fn cubic(&mut self, a: Point, b: Point, end: Point) -> Checked<()> {
        let (start, p) = self.current()?;
        let end = self.ctm.transform(end)?;
        let points = [p, a, self.ctm.transform(b)?, end];
        let mut bounds = self.bounds.unwrap_or(Bounds { min: p, max: p });
        bounds.include(p);
        bounds.include(end);
        for axis in 0..2 {
            for t in extrema(points.map(|pt| pt[axis]))? {
                if t > 0. && t < 1. {
                    bounds.include(evaluate(points, t)?);
                }
            }
        }
        self.subpath = Some((start, end));
        self.bounds = Some(bounds);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(g: &Geometry, min: Point, max: Point) {
        let b = g.bounds().unwrap();
        for i in 0..2 {
            assert!((b.min[i] - min[i]).abs() < 1e-12, "{b:?}");
            assert!((b.max[i] - max[i]).abs() < 1e-12, "{b:?}");
        }
    }

    #[test]
    fn cm_order_and_path_survive_restore() -> Checked<()> {
        let mut g = Geometry::default();
        g.concat(Matrix([1., 0., 0., 1., 10., 20.]))?;
        g.move_to([1., 1.])?;
        g.save();
        g.concat(Matrix([2., 0., 0., 3., 0., 0.]))?;
        g.save();
        g.concat(Matrix([0., 1., -1., 0., 0., 0.]))?;
        g.line_to([2., 1.])?;
        g.restore()?;
        assert_eq!(g.ctm().transform([1., 1.])?, [12., 23.]);
        g.restore()?;
        g.line_to([3., -1.])?;
        check(&g, [8., 19.], [13., 26.]);
        assert_eq!(g.restore(), Err(GeometryError::RestoreUnderflow));
        assert_eq!(g.ctm().transform([0., 0.])?, [10., 20.]);
        Ok(())
    }

    #[test]
    fn negative_rectangle_all_four_corners_and_close() -> Checked<()> {
        let mut g = Geometry::default();
        g.move_to([100., 100.])?;
        assert_eq!(g.bounds(), None);
        g.concat(Matrix([1., 1., -1., 1., 0., 0.]))?;
        g.rect(3., 4., -2., -3.)?;
        check(&g, [-3., 2.], [2., 7.]);
        assert_eq!(g.current()?.1, [-1., 7.]);
        assert!(g.end_path().is_some());
        assert_eq!(g.bounds(), None);
        assert_eq!(g.close(), Err(GeometryError::MissingCurrentPoint));
        Ok(())
    }

    #[test]
    fn cubic_rotated_extrema_are_tighter_than_rotated_local_box() -> Checked<()> {
        let mut g = Geometry::default();
        g.concat(Matrix([1., 1., -1., 1., 0., 0.]))?;
        g.move_to([0., 0.])?;
        g.curve_to([0., 4.], [4., 4.], [4., 0.])?;
        let k = 4. * 2f64.sqrt();
        check(&g, [4. - k, 0.], [4., k]);
        Ok(())
    }

    #[test]
    fn two_interior_extrema_and_linear_derivative() -> Checked<()> {
        let mut g = Geometry::default();
        g.move_to([0., 0.])?;
        g.curve_to([3., 4.], [-3., 4.], [0., 0.])?;
        let k = 3f64.sqrt() / 2.;
        check(&g, [-k, 0.], [k, 3.]);
        Ok(())
    }

    #[test]
    fn abbreviated_curves_and_multiple_subpaths() -> Checked<()> {
        let mut g = Geometry::default();
        g.move_to([0., 0.])?;
        g.curve_v([9., 0.], [0., 0.])?;
        g.move_to([-2., 1.])?;
        g.curve_y([-2., -8.], [-2., 1.])?;
        g.close()?;
        check(&g, [-2., -3.], [4., 1.]);
        Ok(())
    }

    #[test]
    fn singular_ctm_and_invalid_input_are_distinct() -> Checked<()> {
        let mut g = Geometry::default();
        assert_eq!(g.line_to([0., 0.]), Err(GeometryError::MissingCurrentPoint));
        g.concat(Matrix([0., 0., 0., 0., 5., 7.]))?;
        g.move_to([1., 1.])?;
        g.curve_to([2., 3.], [4., 5.], [6., 7.])?;
        assert_eq!(g.rect(1., 2., f64::NAN, 1.), Err(GeometryError::NonFinite));
        assert_eq!(
            g.concat(Matrix([f64::INFINITY; 6])),
            Err(GeometryError::NonFinite)
        );
        check(&g, [5., 7.], [5., 7.]);
        g.end_path();
        let mut g = Geometry::default();
        g.move_to([1., 2.])?;
        assert_eq!(
            g.rect(f64::MAX, 0., f64::MAX, 1.),
            Err(GeometryError::NonFinite)
        );
        assert_eq!(g.current()?.1, [1., 2.]);
        assert_eq!(g.bounds(), None);
        Ok(())
    }
}
