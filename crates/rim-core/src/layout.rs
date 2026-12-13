//! Split layout: a tree of views. Leaves are view ids; inner nodes split
//! their area between children in proportion to each child's weight.

/// A screen rectangle in terminal cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Area {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
}

impl Area {
    pub const fn new(x: u16, y: u16, width: u16, height: u16) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn right(&self) -> u16 {
        self.x + self.width
    }

    pub fn bottom(&self) -> u16 {
        self.y + self.height
    }

    pub fn contains(&self, x: u16, y: u16) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
}

/// `Vertical` puts views side by side (`|`), `Horizontal` stacks them (`—`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitDir {
    Vertical,
    Horizontal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Layout {
    Leaf(usize),
    /// Children and their weights (same length; sizes are proportional).
    Split(SplitDir, Vec<Layout>, Vec<u32>),
}

/// Weight of a fresh split's halves. Resizing turns weights into cells.
const EVEN: u32 = 1000;

/// Smallest a view may be resized to: columns, rows (header included).
const MIN_SIZE: (u16, u16) = (8, 3);

impl Default for Layout {
    fn default() -> Self {
        Layout::Leaf(0)
    }
}

impl Layout {
    /// View ids in reading order.
    pub fn leaves(&self) -> Vec<usize> {
        match self {
            Layout::Leaf(v) => vec![*v],
            Layout::Split(_, children, _) => children.iter().flat_map(Layout::leaves).collect(),
        }
    }

    /// Split the leaf `target`, putting `new` after it. Returns false if
    /// `target` isn't in the tree.
    pub fn split(&mut self, target: usize, new: usize, dir: SplitDir) -> bool {
        match self {
            Layout::Leaf(v) if *v == target => {
                *self = Layout::Split(
                    dir,
                    vec![Layout::Leaf(target), Layout::Leaf(new)],
                    vec![EVEN, EVEN],
                );
                true
            }
            Layout::Leaf(_) => false,
            Layout::Split(d, children, weights) => {
                // Same direction as this split: become a sibling, not a nested
                // split, sharing the target's space.
                if *d == dir
                    && let Some(i) = children.iter().position(|c| *c == Layout::Leaf(target))
                {
                    let half = weights[i].div_ceil(2).max(1);
                    weights[i] = (weights[i] - half).max(1);
                    weights.insert(i + 1, half);
                    children.insert(i + 1, Layout::Leaf(new));
                    return true;
                }
                children.iter_mut().any(|c| c.split(target, new, dir))
            }
        }
    }

    /// Remove leaf `target`, collapsing splits left with one child. Refuses
    /// (returns false) to remove the last leaf.
    pub fn remove(&mut self, target: usize) -> bool {
        let Layout::Split(_, children, weights) = self else {
            return false;
        };
        if let Some(i) = children.iter().position(|c| *c == Layout::Leaf(target)) {
            // The neighbour that takes over the space gets its weight.
            children.remove(i);
            let w = weights.remove(i);
            let heir = i.saturating_sub(1).min(weights.len() - 1);
            weights[heir] += w;
        } else if !children.iter_mut().any(|c| c.remove(target)) {
            return false;
        }
        if children.len() == 1 {
            *self = children.remove(0);
        }
        true
    }

    /// The area of every leaf. Side-by-side views are separated by a
    /// one-column border, which is not part of either view.
    pub fn areas(&self, area: Area) -> Vec<(usize, Area)> {
        let mut out = Vec::new();
        self.collect_areas(area, &mut out);
        out
    }

    fn collect_areas(&self, area: Area, out: &mut Vec<(usize, Area)>) {
        match self {
            Layout::Leaf(v) => out.push((*v, area)),
            Layout::Split(dir, children, weights) => {
                let sizes = child_sizes(*dir, area, weights);
                let mut at = match dir {
                    SplitDir::Vertical => area.x,
                    SplitDir::Horizontal => area.y,
                };
                for (c, size) in children.iter().zip(sizes) {
                    match dir {
                        SplitDir::Vertical => {
                            c.collect_areas(Area::new(at, area.y, size, area.height), out);
                            at += size + 1; // separator column
                        }
                        SplitDir::Horizontal => {
                            c.collect_areas(Area::new(area.x, at, area.width, size), out);
                            at += size;
                        }
                    }
                }
            }
        }
    }

    /// Grow (or with a negative `delta`, shrink) view `target` by `delta`
    /// cells along `dir`'s axis, taking the space from its neighbour in the
    /// nearest split that runs that way. Returns false if there's no such
    /// split or no room.
    pub fn resize(&mut self, area: Area, target: usize, dir: SplitDir, delta: i32) -> bool {
        match self {
            Layout::Leaf(_) => false,
            Layout::Split(d, children, weights) => {
                let sizes = child_sizes(*d, area, weights);
                let i = children.iter().position(|c| c.leaves().contains(&target));
                let Some(i) = i else { return false };
                // Deeper splits first: the innermost one that runs `dir`'s way wins.
                let child_area = child_area(*d, area, &sizes, i);
                if children[i].resize(child_area, target, dir, delta) {
                    return true;
                }
                if *d != dir || children.len() < 2 {
                    return false;
                }
                // Grow into the next sibling, or the previous one for the last.
                let other = if i + 1 < children.len() { i + 1 } else { i - 1 };
                let min = match dir {
                    SplitDir::Vertical => MIN_SIZE.0,
                    SplitDir::Horizontal => MIN_SIZE.1,
                } as i32;
                let (mine, theirs) = (sizes[i] as i32, sizes[other] as i32);
                let delta = delta.clamp(min - mine, theirs - min);
                if delta == 0 {
                    return false;
                }
                // Weights become cell counts, so the result is exact.
                for (w, s) in weights.iter_mut().zip(&sizes) {
                    *w = u32::from(*s).max(1);
                }
                weights[i] = (mine + delta) as u32;
                weights[other] = (theirs - delta) as u32;
                true
            }
        }
    }

    /// The view next to `from` in direction `dir`, if any: the nearest one
    /// on that side that overlaps it, preferring the one level with `at`
    /// (a cell inside `from`, usually the cursor).
    pub fn neighbor(
        &self,
        area: Area,
        from: usize,
        dir: Direction,
        at: (u16, u16),
    ) -> Option<usize> {
        let areas = self.areas(area);
        let a = areas.iter().find(|(v, _)| *v == from)?.1;
        let overlaps = |lo1: u16, hi1: u16, lo2: u16, hi2: u16| lo1 < hi2 && lo2 < hi1;
        let candidates = areas.iter().filter(|(v, b)| {
            *v != from
                && match dir {
                    Direction::Left => {
                        b.right() <= a.x && overlaps(a.y, a.bottom(), b.y, b.bottom())
                    }
                    Direction::Right => {
                        b.x >= a.right() && overlaps(a.y, a.bottom(), b.y, b.bottom())
                    }
                    Direction::Up => b.bottom() <= a.y && overlaps(a.x, a.right(), b.x, b.right()),
                    Direction::Down => {
                        b.y >= a.bottom() && overlaps(a.x, a.right(), b.x, b.right())
                    }
                }
        });
        candidates
            .min_by_key(|(_, b)| {
                let distance = match dir {
                    Direction::Left => a.x - b.right(),
                    Direction::Right => b.x - a.right(),
                    Direction::Up => a.y - b.bottom(),
                    Direction::Down => b.y - a.bottom(),
                };
                let level = match dir {
                    Direction::Left | Direction::Right => b.y <= at.1 && at.1 < b.bottom(),
                    Direction::Up | Direction::Down => b.x <= at.0 && at.0 < b.right(),
                };
                (distance, !level, b.y, b.x)
            })
            .map(|(v, _)| *v)
    }
}

/// Cells for each child of a split: proportional to weight, rounding
/// carried along so they add up exactly. Vertical splits lose one column per
/// separator.
fn child_sizes(dir: SplitDir, area: Area, weights: &[u32]) -> Vec<u16> {
    let n = weights.len() as u64;
    let avail = u64::from(match dir {
        SplitDir::Vertical => area.width.saturating_sub(n.saturating_sub(1) as u16),
        SplitDir::Horizontal => area.height,
    });
    let total: u64 = weights.iter().map(|&w| u64::from(w)).sum::<u64>().max(1);
    let mut cum = 0;
    weights
        .iter()
        .map(|&w| {
            let start = avail * cum / total;
            cum += u64::from(w);
            (avail * cum / total - start) as u16
        })
        .collect()
}

fn child_area(dir: SplitDir, area: Area, sizes: &[u16], i: usize) -> Area {
    let before: u16 = sizes[..i].iter().sum();
    match dir {
        SplitDir::Vertical => Area::new(area.x + before + i as u16, area.y, sizes[i], area.height),
        SplitDir::Horizontal => Area::new(area.x, area.y + before, area.width, sizes[i]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_and_remove() {
        let mut l = Layout::default();
        assert!(l.split(0, 1, SplitDir::Vertical));
        assert!(l.split(1, 2, SplitDir::Vertical)); // sibling, not nested
        assert_eq!(
            l,
            Layout::Split(
                SplitDir::Vertical,
                vec![Layout::Leaf(0), Layout::Leaf(1), Layout::Leaf(2)],
                vec![1000, 500, 500]
            )
        );
        assert!(l.split(1, 3, SplitDir::Horizontal));
        assert_eq!(l.leaves(), vec![0, 1, 3, 2]);
        assert!(l.remove(3));
        assert!(l.remove(2));
        assert!(l.remove(1));
        assert_eq!(l, Layout::Leaf(0));
        assert!(!l.remove(0));
    }

    #[test]
    fn areas_and_neighbors() {
        // [0 | (1 over 2)]
        let mut l = Layout::default();
        l.split(0, 1, SplitDir::Vertical);
        l.split(1, 2, SplitDir::Horizontal);
        let area = Area::new(0, 0, 81, 20);
        let areas = l.areas(area);
        assert_eq!(areas[0], (0, Area::new(0, 0, 40, 20)));
        assert_eq!(areas[1], (1, Area::new(41, 0, 40, 10)));
        assert_eq!(areas[2], (2, Area::new(41, 10, 40, 10)));

        assert_eq!(l.neighbor(area, 0, Direction::Right, (5, 15)), Some(2)); // level with row 15
        assert_eq!(l.neighbor(area, 0, Direction::Right, (5, 2)), Some(1));
        assert_eq!(l.neighbor(area, 2, Direction::Left, (50, 12)), Some(0));
        assert_eq!(l.neighbor(area, 1, Direction::Down, (50, 2)), Some(2));
        assert_eq!(l.neighbor(area, 1, Direction::Up, (50, 2)), None);
        assert_eq!(l.neighbor(area, 0, Direction::Left, (5, 2)), None);
    }

    #[test]
    fn resize_moves_space_between_neighbours() {
        // [0 | (1 over 2)]
        let mut l = Layout::default();
        l.split(0, 1, SplitDir::Vertical);
        l.split(1, 2, SplitDir::Horizontal);
        let area = Area::new(0, 0, 81, 20);
        assert!(l.resize(area, 0, SplitDir::Vertical, 5));
        let areas = l.areas(area);
        assert_eq!(areas[0].1, Area::new(0, 0, 45, 20));
        assert_eq!(areas[1].1, Area::new(46, 0, 35, 10));
        // The right column is last: growing it takes from the left.
        assert!(l.resize(area, 2, SplitDir::Vertical, 3));
        assert_eq!(l.areas(area)[0].1.width, 42);
        // Height: 2 is last in its column, so it grows upward.
        assert!(l.resize(area, 2, SplitDir::Horizontal, 4));
        assert_eq!(l.areas(area)[1].1, Area::new(43, 0, 38, 6));
        // Clamped to the minimum, then nothing more to give.
        assert!(l.resize(area, 1, SplitDir::Horizontal, -100));
        assert_eq!(l.areas(area)[1].1.height, 3);
        assert!(!l.resize(area, 1, SplitDir::Horizontal, -1));
        // No split runs that way for a lone view.
        assert!(!Layout::default().resize(area, 0, SplitDir::Vertical, 1));
        // Proportions survive a terminal resize.
        let wide = Area::new(0, 0, 161, 20);
        assert_eq!(l.areas(wide)[0].1.width, 84);
    }

    #[test]
    fn closing_gives_space_to_a_neighbour() {
        let mut l = Layout::default();
        l.split(0, 1, SplitDir::Vertical);
        l.split(1, 2, SplitDir::Vertical);
        l.remove(2);
        assert_eq!(
            l,
            Layout::Split(
                SplitDir::Vertical,
                vec![Layout::Leaf(0), Layout::Leaf(1)],
                vec![1000, 1000]
            )
        );
    }
}
