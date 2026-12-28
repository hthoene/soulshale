use soulshale_base::Direction;

/// `Orientation`: the frame in which the `redstone_experiments` experiment orders neighbour
/// updates. `front` is never on the axis of `up`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Orientation {
    up: Direction,
    front: Direction,
    /// `SideBias.RIGHT`: the side on the right of the front comes before the one on its left.
    right: bool,
}

impl Orientation {
    /// How many orientations there are.
    pub(crate) const COUNT: i32 = 48;

    /// `Orientation.fromIndex(index)`, `index` below [`Self::COUNT`].
    pub(crate) fn from_index(index: i32) -> Orientation {
        use Direction::{Down, East, North, South, Up, West};
        // By the axis of `up`, then `frontKey`.
        const FRONTS: [[Direction; 4]; 3] = [
            [South, North, East, West],
            [East, West, Up, Down],
            [South, North, Up, Down],
        ];
        let index = usize::try_from(index).unwrap_or(0) % 48;
        let up = index >> 3;
        Orientation {
            up: Direction::ALL[up],
            front: FRONTS[up >> 1][(index >> 1) & 3],
            right: index & 1 != 0,
        }
    }

    /// `withUp(up)`: a front on that axis turns along.
    pub(crate) fn with_up(self, up: Direction) -> Orientation {
        let front = if up == self.front {
            self.up.opposite()
        } else if up == self.front.opposite() {
            self.up
        } else {
            self.front
        };
        Orientation { up, front, ..self }
    }

    /// `withFront(front)`: an up on that axis turns along.
    pub(crate) fn with_front(self, front: Direction) -> Orientation {
        let up = if front == self.up {
            self.front.opposite()
        } else if front == self.up.opposite() {
            self.front
        } else {
            self.up
        };
        Orientation { up, front, ..self }
    }

    /// `withFrontPreserveUp(front)`: unchanged for a front on the axis of `up`.
    pub(crate) fn with_front_preserve_up(self, front: Direction) -> Orientation {
        if front == self.up || front == self.up.opposite() {
            self
        } else {
            self.with_front(front)
        }
    }

    /// `withSideBias(SideBias.LEFT)`.
    pub(crate) fn with_left_bias(self) -> Orientation {
        Orientation {
            right: false,
            ..self
        }
    }

    /// `getDirections()`: back, front, the biased side, the other side, below, above. The first
    /// four are `getHorizontalDirections()`, the last two `getVerticalDirections()`.
    pub(crate) fn directions(self) -> [Direction; 6] {
        let ([fx, fy, fz], [ux, uy, uz]) = (self.front.normal(), self.up.normal());
        let cross = [fy * uz - fz * uy, fz * ux - fx * uz, fx * uy - fy * ux];
        let right = Direction::ALL
            .into_iter()
            .find(|d| d.normal() == cross)
            .unwrap_or(self.front);
        let side = if self.right { right } else { right.opposite() };
        [
            self.front.opposite(),
            self.front,
            side,
            side.opposite(),
            self.up.opposite(),
            self.up,
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `Orientation.generateIndex`.
    fn index(o: Orientation) -> i32 {
        let vertical = |d| matches!(d, Direction::Up | Direction::Down);
        let axis_key = if vertical(o.up) {
            matches!(o.front, Direction::West | Direction::East)
        } else {
            vertical(o.front)
        };
        let negative = o.front.normal().iter().sum::<i32>() < 0;
        let front = i32::from(axis_key) << 1 | i32::from(negative);
        (((o.up as i32) << 2) + front) << 1 | i32::from(o.right)
    }

    #[test]
    fn orientations_have_vanillas_index_and_stay_valid_when_turned() {
        for i in 0..Orientation::COUNT {
            let o = Orientation::from_index(i);
            assert_eq!(index(o), i, "{o:?}");
            for d in Direction::ALL {
                assert_eq!(o.with_up(d).up, d);
                assert_eq!(o.with_front(d).front, d);
                for turned in [o, o.with_up(d), o.with_front(d)] {
                    let mut all = turned.directions();
                    all.sort();
                    assert_eq!(all, Direction::ALL, "{turned:?}");
                }
            }
        }
        // Looking north with up above, east is on the right.
        let north = Orientation {
            up: Direction::Up,
            front: Direction::North,
            right: true,
        };
        assert_eq!(north.directions()[2], Direction::East);
        assert_eq!(north.with_left_bias().directions()[2], Direction::West);
    }
}
