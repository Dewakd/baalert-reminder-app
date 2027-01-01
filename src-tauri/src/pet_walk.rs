//! Path planning for the pet when it runs by itself. Positions are panel origins
//! in AppKit points.

pub type Point = (f64, f64);

/// How far the panel's origin may move while staying on screen.
#[derive(Clone, Copy)]
pub struct Bounds {
    pub min: Point,
    pub max: Point,
}

impl Bounds {
    pub fn clamp(&self, (x, y): Point) -> Point {
        (
            x.clamp(self.min.0, self.max.0.max(self.min.0)),
            y.clamp(self.min.1, self.max.1.max(self.min.1)),
        )
    }

    /// The opposite side of the screen, at a height picked by `chance` (0 to 1).
    pub fn across(&self, (x, _): Point, chance: f64) -> Point {
        let middle = (self.min.0 + self.max.0) / 2.0;
        let target = if x < middle { self.max.0 } else { self.min.0 };
        self.clamp((target, self.min.1 + (self.max.1 - self.min.1) * chance))
    }
}

/// Moves towards `target` by at most `distance`, stopping exactly on it.
pub fn step(from: Point, target: Point, distance: f64) -> Point {
    let (dx, dy) = (target.0 - from.0, target.1 - from.1);
    let length = dx.hypot(dy);
    if length <= distance {
        return target;
    }
    (
        from.0 + dx / length * distance,
        from.1 + dy / length * distance,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOUNDS: Bounds = Bounds {
        min: (0.0, 50.0),
        max: (900.0, 600.0),
    };

    #[test]
    fn steps_stop_on_the_target() {
        assert_eq!(step((0.0, 0.0), (30.0, 40.0), 25.0), (15.0, 20.0));
        assert_eq!(step((15.0, 20.0), (30.0, 40.0), 25.0), (30.0, 40.0));
        assert_eq!(step((30.0, 40.0), (30.0, 40.0), 25.0), (30.0, 40.0));
    }

    #[test]
    fn crosses_the_screen_within_bounds() {
        assert_eq!(BOUNDS.across((10.0, 70.0), 0.0), (900.0, 50.0));
        assert_eq!(BOUNDS.across((900.0, 50.0), 1.0), (0.0, 600.0));
        assert_eq!(BOUNDS.clamp((-40.0, 700.0)), (0.0, 600.0));
    }

    #[test]
    fn a_panel_larger_than_the_screen_stays_put() {
        let tight = Bounds {
            min: (0.0, 0.0),
            max: (-50.0, -10.0),
        };
        assert_eq!(tight.clamp((20.0, 20.0)), (0.0, 0.0));
        assert_eq!(tight.across((0.0, 0.0), 0.5), (0.0, 0.0));
    }
}
