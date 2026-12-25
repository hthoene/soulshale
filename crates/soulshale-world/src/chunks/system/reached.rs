//! The status every chunk reached, one byte per chunk in square pages.
//!
//! A generation step needs the status of up to 288 chunks around its chunk, and every check of
//! it asks again. The holders are spread over the whole heap; here the checks read four small
//! pages. A byte may say too little (the check then looks at the holder), never too much:
//! [`ChunkSystem::wake`](super::ChunkSystem::wake), which follows every step a chunk makes,
//! raises it, and a chunk that leaves memory clears it.

use soulshale_base::ChunkPos;
use soulshale_base::hash::FxHashMap;
use soulshale_chunk::ChunkStatus;

/// Chunks along a page's side.
const SIDE: i32 = 16;

/// The largest radius [`Reached::around`] takes, the one of the structure starts.
pub(super) const MAX_RADIUS: i32 = 8;

/// A square of `2 * MAX_RADIUS + 1` chunks.
const WINDOW: usize = 17 * 17;

/// The statuses reached: 0 for a chunk that is not known, else [`mark`].
#[derive(Debug, Default)]
pub(super) struct Reached {
    pages: FxHashMap<(i32, i32), Page>,
}

#[derive(Debug)]
struct Page {
    marks: Box<[u8; (SIDE * SIDE) as usize]>,
    /// How many of them are not 0.
    used: u16,
}

/// The byte of a status.
#[allow(clippy::cast_possible_truncation, reason = "there are ten statuses")]
pub(super) const fn mark(status: ChunkStatus) -> u8 {
    status.index() as u8 + 1
}

/// The page of a chunk and its place in it.
fn place(pos: ChunkPos) -> ((i32, i32), usize) {
    let page = (pos.x.div_euclid(SIDE), pos.z.div_euclid(SIDE));
    let index = pos.z.rem_euclid(SIDE) * SIDE + pos.x.rem_euclid(SIDE);
    (page, index.unsigned_abs() as usize)
}

impl Reached {
    /// Notes the status of a chunk; `None` if it has none or is gone.
    pub(super) fn set(&mut self, pos: ChunkPos, status: Option<ChunkStatus>) {
        let (key, index) = place(pos);
        let Some(status) = status else {
            if let Some(page) = self.pages.get_mut(&key)
                && std::mem::take(&mut page.marks[index]) != 0
            {
                page.used -= 1;
                if page.used == 0 {
                    self.pages.remove(&key);
                }
            }
            return;
        };
        let page = self.pages.entry(key).or_insert_with(|| Page {
            marks: Box::new([0; (SIDE * SIDE) as usize]),
            used: 0,
        });
        if std::mem::replace(&mut page.marks[index], mark(status)) == 0 {
            page.used += 1;
        }
    }

    /// The marks of the square of `radius` chunks (at most [`MAX_RADIUS`]) around `center`, row
    /// after row (z, then x).
    pub(super) fn around(&self, center: ChunkPos, radius: i32) -> [u8; WINDOW] {
        debug_assert!(radius <= MAX_RADIUS);
        let mut out = [0; WINDOW];
        let side = 2 * radius + 1;
        let (min_x, min_z) = (center.x - radius, center.z - radius);
        let (max_x, max_z) = (center.x + radius, center.z + radius);
        for page_z in min_z.div_euclid(SIDE)..=max_z.div_euclid(SIDE) {
            for page_x in min_x.div_euclid(SIDE)..=max_x.div_euclid(SIDE) {
                let Some(page) = self.pages.get(&(page_x, page_z)) else {
                    continue;
                };
                let (from_x, to_x) = (min_x.max(page_x * SIDE), max_x.min(page_x * SIDE + 15));
                let len = (to_x - from_x + 1).unsigned_abs() as usize;
                for z in min_z.max(page_z * SIDE)..=max_z.min(page_z * SIDE + 15) {
                    let (_, from) = place(ChunkPos::new(from_x, z));
                    let to = ((z - min_z) * side + from_x - min_x).unsigned_abs() as usize;
                    out[to..to + len].copy_from_slice(&page.marks[from..from + len]);
                }
            }
        }
        out
    }

    /// Frees spare room of the table.
    pub(super) fn shrink_to_fit(&mut self) {
        self.pages.shrink_to_fit();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_across_pages_holds_the_marks_of_its_chunks() {
        let mut reached = Reached::default();
        let center = ChunkPos::new(-3, 14);
        let status = |x: i32, z: i32| {
            (x.wrapping_mul(7) + z)
                .rem_euclid(3)
                .checked_sub(1)
                .and_then(|s| ChunkStatus::ALL.get(usize::try_from(s).ok()? + 4).copied())
        };
        for z in -10..40 {
            for x in -30..20 {
                reached.set(ChunkPos::new(x, z), Some(ChunkStatus::Full));
                reached.set(ChunkPos::new(x, z), status(x, z));
            }
        }
        for radius in [1, 8] {
            let mut window = reached.around(center, radius).into_iter();
            for z in center.z - radius..=center.z + radius {
                for x in center.x - radius..=center.x + radius {
                    assert_eq!(window.next(), Some(status(x, z).map_or(0, mark)));
                }
            }
        }
        for z in -10..40 {
            for x in -30..20 {
                reached.set(ChunkPos::new(x, z), None);
            }
        }
        assert!(reached.pages.is_empty());
    }
}
