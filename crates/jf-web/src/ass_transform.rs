//! `Affine`: a 2D affine map in the canvas's convention
//! (`x' = a x + c y + e`, `y' = b x + d y + f`), and the map libass
//! applies to a run's glyphs for `\fax`/`\fay`, `\frz`, `\frx` and
//! `\fry` around the event's origin. libass projects `\frx`/`\fry` with a camera 20000
//! pixels away; a canvas only draws affine maps, so the projection here
//! is orthographic, which is the same at the origin and differs little
//! near it (ADR 0036).

use crate::ass_tags::Point;

/// An affine map.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Affine {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub e: f64,
    pub f: f64,
}

/// A run's rotation and shear (degrees; shear factors).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rotation {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub shear_x: f64,
    pub shear_y: f64,
}

impl Affine {
    pub const IDENTITY: Self = Self {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        e: 0.0,
        f: 0.0,
    };

    pub const fn translation(x: f64, y: f64) -> Self {
        Self {
            e: x,
            f: y,
            ..Self::IDENTITY
        }
    }

    pub const fn scaling(x: f64, y: f64) -> Self {
        Self {
            a: x,
            d: y,
            ..Self::IDENTITY
        }
    }

    /// `rotation` about `origin`, as libass orders it: shear, then `\frz`,
    /// `\frx` and `\fry`.
    pub fn rotation_about(rotation: Rotation, origin: Point) -> Self {
        let radians = |degrees: f64| degrees.to_radians();
        let (sin_x, cos_x) = (-radians(rotation.x).sin(), radians(rotation.x).cos());
        let (sin_y, cos_y) = (radians(rotation.y).sin(), radians(rotation.y).cos());
        let (sin_z, cos_z) = (-radians(rotation.z).sin(), radians(rotation.z).cos());
        // Rows of the linear part applied to (x, y): libass's x1 and y1.
        let x1 = [1.0, rotation.shear_x];
        let y1 = [rotation.shear_y, 1.0];
        let x2 = [x1[0] * cos_z - y1[0] * sin_z, x1[1] * cos_z - y1[1] * sin_z];
        let y2 = [x1[0] * sin_z + y1[0] * cos_z, x1[1] * sin_z + y1[1] * cos_z];
        let y3 = [y2[0] * cos_x, y2[1] * cos_x];
        let z3 = [y2[0] * sin_x, y2[1] * sin_x];
        let x4 = [x2[0] * cos_y - z3[0] * sin_y, x2[1] * cos_y - z3[1] * sin_y];
        let linear = Self {
            a: x4[0],
            b: y3[0],
            c: x4[1],
            d: y3[1],
            e: 0.0,
            f: 0.0,
        };
        Self::translation(origin.x, origin.y)
            .then(linear)
            .then(Self::translation(-origin.x, -origin.y))
    }

    /// `self` after `inner` (`inner` applied first).
    #[must_use]
    pub fn then(self, inner: Self) -> Self {
        Self {
            a: self.a * inner.a + self.c * inner.b,
            b: self.b * inner.a + self.d * inner.b,
            c: self.a * inner.c + self.c * inner.d,
            d: self.b * inner.c + self.d * inner.d,
            e: self.a * inner.e + self.c * inner.f + self.e,
            f: self.b * inner.e + self.d * inner.f + self.f,
        }
    }

    pub fn apply(self, point: Point) -> Point {
        Point {
            x: self.a * point.x + self.c * point.y + self.e,
            y: self.b * point.x + self.d * point.y + self.f,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(point: Point, x: f64, y: f64) -> bool {
        (point.x - x).abs() < 1e-9 && (point.y - y).abs() < 1e-9
    }

    #[test]
    fn frz_turns_counterclockwise_on_screen() {
        let origin = Point { x: 100.0, y: 100.0 };
        let turn = Affine::rotation_about(
            Rotation {
                z: 90.0,
                ..Rotation::default()
            },
            origin,
        );
        // A point to the right of the origin goes up (y grows downwards).
        let moved = turn.apply(Point { x: 110.0, y: 100.0 });
        assert!(near(moved, 100.0, 90.0), "{moved:?}");
        assert!(near(turn.apply(origin), 100.0, 100.0), "the origin stays");
    }

    #[test]
    fn frx_and_fry_flatten_orthographically() {
        let flat_x = Affine::rotation_about(
            Rotation {
                x: 60.0,
                ..Rotation::default()
            },
            Point { x: 0.0, y: 0.0 },
        );
        let moved = flat_x.apply(Point { x: 10.0, y: 10.0 });
        assert!(near(moved, 10.0, 5.0), "\\frx shortens heights: {moved:?}");
        let flat_y = Affine::rotation_about(
            Rotation {
                y: 60.0,
                ..Rotation::default()
            },
            Point { x: 0.0, y: 0.0 },
        );
        let moved = flat_y.apply(Point { x: 10.0, y: 10.0 });
        assert!(near(moved, 5.0, 10.0), "\\fry shortens widths: {moved:?}");
    }

    #[test]
    fn shear_and_composition() {
        let shear = Affine::rotation_about(
            Rotation {
                shear_x: 0.5,
                ..Rotation::default()
            },
            Point { x: 0.0, y: 0.0 },
        );
        assert!(near(shear.apply(Point { x: 0.0, y: 10.0 }), 5.0, 10.0));
        let both = Affine::translation(1.0, 2.0).then(Affine::scaling(2.0, 3.0));
        assert!(
            near(both.apply(Point { x: 1.0, y: 1.0 }), 3.0, 5.0),
            "scale first"
        );
        assert_eq!(
            Affine::rotation_about(Rotation::default(), Point { x: 5.0, y: 5.0 }),
            Affine::IDENTITY
        );
    }
}
