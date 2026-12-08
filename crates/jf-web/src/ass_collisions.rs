//! Collisions between events placed by their margins, as libass resolves
//! them within a layer: an event that would overlap another is moved up
//! (bottom and middle aligned) or down (top aligned) just past it, and
//! keeps its place for as long as it shows, so lines do not jump when
//! others come and go (ADR 0036).

/// Which way an event makes room.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
}

/// An event's box on the screen, before any shift.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bounds {
    pub left: f64,
    pub right: f64,
    pub top: f64,
    pub bottom: f64,
}

impl Bounds {
    #[must_use]
    pub fn shifted(self, shift: f64) -> Self {
        Self {
            top: self.top + shift,
            bottom: self.bottom + shift,
            ..self
        }
    }

    fn overlaps(self, other: Self) -> bool {
        self.left < other.right
            && other.left < self.right
            && self.top < other.bottom
            && other.top < self.bottom
    }
}

/// An event to place.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Candidate {
    pub bounds: Bounds,
    pub direction: Direction,
    /// The shift it was given when it first showed, if it shows already.
    pub kept: Option<f64>,
}

/// The vertical shift of each candidate (one layer's events, in drawing
/// order): kept shifts stay; the others move just past what they would
/// overlap.
pub fn place(candidates: &[Candidate]) -> Vec<f64> {
    let mut used: Vec<Bounds> = candidates
        .iter()
        .filter_map(|candidate| candidate.kept.map(|shift| candidate.bounds.shifted(shift)))
        .collect();
    let mut shifts = Vec::with_capacity(candidates.len());
    for candidate in candidates {
        if let Some(shift) = candidate.kept {
            shifts.push(shift);
            continue;
        }
        let bounds = candidate.bounds;
        let mut shift = 0.0;
        // Each pass moves the box past one more box at most.
        for _ in 0..=used.len() {
            let mut moved = false;
            for other in &used {
                if bounds.shifted(shift).overlaps(*other) {
                    shift = match candidate.direction {
                        Direction::Up => other.top - bounds.bottom,
                        Direction::Down => other.bottom - bounds.top,
                    };
                    moved = true;
                }
            }
            if !moved {
                break;
            }
        }
        used.push(bounds.shifted(shift));
        shifts.push(shift);
    }
    shifts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(top: f64, direction: Direction, kept: Option<f64>) -> Candidate {
        Candidate {
            bounds: Bounds {
                left: 100.0,
                right: 300.0,
                top,
                bottom: top + 40.0,
            },
            direction,
            kept,
        }
    }

    #[test]
    fn bottom_lines_stack_upwards() {
        let shifts = place(&[
            line(600.0, Direction::Up, None),
            line(600.0, Direction::Up, None),
            line(580.0, Direction::Up, None),
        ]);
        assert_eq!(shifts, [0.0, -40.0, -60.0]);
    }

    #[test]
    fn top_lines_stack_downwards_and_others_pass() {
        let shifts = place(&[
            line(20.0, Direction::Down, None),
            line(20.0, Direction::Down, None),
            Candidate {
                bounds: Bounds {
                    left: 400.0,
                    right: 500.0,
                    top: 20.0,
                    bottom: 60.0,
                },
                direction: Direction::Down,
                kept: None,
            },
        ]);
        assert_eq!(
            shifts,
            [0.0, 40.0, 0.0],
            "side by side boxes do not collide"
        );
    }

    #[test]
    fn shown_lines_keep_their_place() {
        // The second line came first and was moved; the new one goes
        // below it, the first line keeping its spot.
        let shifts = place(&[
            line(600.0, Direction::Up, Some(0.0)),
            line(600.0, Direction::Up, Some(-40.0)),
            line(600.0, Direction::Up, None),
        ]);
        assert_eq!(shifts, [0.0, -40.0, -80.0]);
    }
}
