//! Split layout: a tree of views. Leaves are view ids; inner nodes split
//! their area evenly between children.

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
    Split(SplitDir, Vec<Layout>),
}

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
            Layout::Split(_, children) => children.iter().flat_map(Layout::leaves).collect(),
        }
    }

    /// Split the leaf `target`, putting `new` after it. Returns false if
    /// `target` isn't in the tree.
    pub fn split(&mut self, target: usize, new: usize, dir: SplitDir) -> bool {
        match self {
            Layout::Leaf(v) if *v == target => {
                *self = Layout::Split(dir, vec![Layout::Leaf(target), Layout::Leaf(new)]);
                true
            }
            Layout::Leaf(_) => false,
            Layout::Split(d, children) => {
                // Same direction as this split: become a sibling, not a nested split.
                if *d == dir
                    && let Some(i) = children.iter().position(|c| *c == Layout::Leaf(target))
                {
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
        let Layout::Split(_, children) = self else {
            return false;
        };
        if let Some(i) = children.iter().position(|c| *c == Layout::Leaf(target)) {
            children.remove(i);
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
            Layout::Split(dir, children) => {
                let n = children.len() as u16;
                match dir {
                    SplitDir::Vertical => {
                        let avail = area.width.saturating_sub(n - 1);
                        let mut x = area.x;
                        for (i, c) in children.iter().enumerate() {
                            let last = i as u16 == n - 1;
                            let w = if last {
                                area.right().saturating_sub(x)
                            } else {
                                avail / n
                            };
                            c.collect_areas(Area::new(x, area.y, w, area.height), out);
                            x += w + 1;
                        }
                    }
                    SplitDir::Horizontal => {
                        let mut y = area.y;
                        for (i, c) in children.iter().enumerate() {
                            let last = i as u16 == n - 1;
                            let h = if last {
                                area.bottom().saturating_sub(y)
                            } else {
                                area.height / n
                            };
                            c.collect_areas(Area::new(area.x, y, area.width, h), out);
                            y += h;
                        }
                    }
                }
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
                vec![Layout::Leaf(0), Layout::Leaf(1), Layout::Leaf(2)]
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
}
