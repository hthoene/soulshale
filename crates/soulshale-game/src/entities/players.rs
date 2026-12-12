//! The player rows of a partition ([`PlayerRows`]): the kind store of the players, whose rows
//! a lane round lends out one by one (a player goes with the territory that holds it, see
//! [`super::Entities::begin_lanes`]) and takes back into the same rows, so that the players
//! keep their order and rows from round to round.

use soulshale_world::entity::{Dense, EntityId};

use crate::player::PlayerData;

/// A row of [`PlayerRows`]: the player's data, `None` while a lane round lends it out.
pub type PlayerRow = Option<Box<PlayerData>>;

/// The players' kind store of one partition. Like the other kind stores ([`Dense`]), except
/// that a row can be lent out for a round ([`PlayerRows::lend`]): it keeps its place and reads
/// as empty until [`PlayerRows::restore`] puts the data back. The data is boxed, so that
/// lending moves a pointer.
#[derive(Debug, Default)]
pub struct PlayerRows {
    rows: Dense<PlayerRow>,
    /// Rows lent out.
    lent: u32,
}

impl PlayerRows {
    /// Rows, lent ones included.
    #[inline]
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// Whether there are no rows.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Whether no row is lent out.
    #[inline]
    pub fn is_whole(&self) -> bool {
        self.lent == 0
    }

    /// Appends a player and returns its row.
    pub fn push(&mut self, id: EntityId, data: PlayerData) -> u32 {
        self.rows.push(id, Some(Box::new(data)))
    }

    /// Removes a row by swapping the last one in: the player's data and the entity that moved
    /// into `row`. A row lent out is never removed (players stay in a round): `None`.
    pub fn swap_remove(&mut self, row: u32) -> Option<(PlayerData, Option<EntityId>)> {
        let (data, moved) = self.take_row(row)?;
        Some((*data, moved))
    }

    /// The player in `row`; `None` for a row lent out.
    #[inline]
    pub fn get(&self, row: u32) -> Option<&PlayerData> {
        self.rows.get(row)?.as_deref()
    }

    /// The player in `row`, mutably; `None` for a row lent out.
    #[inline]
    pub fn get_mut(&mut self, row: u32) -> Option<&mut PlayerData> {
        self.rows.get_mut(row)?.as_deref_mut()
    }

    /// The players with their entities in row order, without the rows lent out.
    pub fn iter(&self) -> impl Iterator<Item = (EntityId, &PlayerData)> {
        self.rows
            .iter()
            .filter_map(|(id, p)| Some((id, p.as_deref()?)))
    }

    /// [`PlayerRows::iter`], mutably.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (EntityId, &mut PlayerData)> {
        self.rows
            .iter_mut()
            .filter_map(|(id, p)| Some((id, p.as_deref_mut()?)))
    }

    /// The entities and their rows side by side, for work that splits the rows between
    /// threads (a row lent out is `None`).
    pub fn rows(&self) -> (&[EntityId], &[PlayerRow]) {
        self.rows.rows()
    }

    /// [`PlayerRows::rows`] with the rows mutably.
    pub fn rows_mut(&mut self) -> (&[EntityId], &mut [PlayerRow]) {
        self.rows.rows_mut()
    }

    /// Gives back the room of removed rows.
    pub fn shrink_to_fit(&mut self) {
        self.rows.shrink_to_fit();
    }

    /// Takes the data of `row` out for a round; the row stays and reads as empty.
    pub(super) fn lend(&mut self, row: u32) -> Option<Box<PlayerData>> {
        let data = self.rows.get_mut(row)?.take()?;
        self.lent += 1;
        Some(data)
    }

    /// Puts lent data back into `row`. Returns it if the row is not lent out.
    pub(super) fn restore(
        &mut self,
        row: u32,
        data: Box<PlayerData>,
    ) -> Result<(), Box<PlayerData>> {
        match self.rows.get_mut(row) {
            Some(slot @ None) => {
                *slot = Some(data);
                self.lent -= 1;
                Ok(())
            }
            _ => Err(data),
        }
    }
}

/// What the kind store code of a partition needs of a kind store: [`Dense`] and
/// [`PlayerRows`].
pub(super) trait KindRows: Default {
    /// The data of a row as it moves between partitions.
    type Value;
    /// The entities in row order.
    fn row_ids(&self) -> &[EntityId];
    /// Appends a row; returns its index.
    fn push_row(&mut self, id: EntityId, value: Self::Value) -> u32;
    /// Removes a row by swapping the last one in: its data and the entity that moved in.
    fn take_row(&mut self, row: u32) -> Option<(Self::Value, Option<EntityId>)>;
    /// The rows, taken out.
    fn drain_rows(self) -> impl Iterator<Item = (EntityId, Self::Value)>;
}

impl<T> KindRows for Dense<T> {
    type Value = T;

    fn row_ids(&self) -> &[EntityId] {
        self.rows().0
    }

    fn push_row(&mut self, id: EntityId, value: T) -> u32 {
        self.push(id, value)
    }

    fn take_row(&mut self, row: u32) -> Option<(T, Option<EntityId>)> {
        self.swap_remove(row)
    }

    fn drain_rows(self) -> impl Iterator<Item = (EntityId, T)> {
        self.into_entries()
    }
}

impl KindRows for PlayerRows {
    type Value = Box<PlayerData>;

    fn row_ids(&self) -> &[EntityId] {
        self.rows.rows().0
    }

    fn push_row(&mut self, id: EntityId, value: Box<PlayerData>) -> u32 {
        self.rows.push(id, Some(value))
    }

    /// A row lent out is never removed (players stay in a round): `None`.
    fn take_row(&mut self, row: u32) -> Option<(Box<PlayerData>, Option<EntityId>)> {
        if self.rows.get(row).is_some_and(Option::is_none) {
            return None;
        }
        let (data, moved) = self.rows.swap_remove(row)?;
        Some((data?, moved))
    }

    fn drain_rows(self) -> impl Iterator<Item = (EntityId, Box<PlayerData>)> {
        self.rows
            .into_entries()
            .filter_map(|(id, data)| Some((id, data?)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use soulshale_base::slot_map::{RawKey, SlotKey};

    fn id(n: u64) -> EntityId {
        EntityId::from_raw(RawKey::from_bits(1 << 32 | n).expect("live key"))
    }

    #[test]
    fn a_lent_row_keeps_its_place_and_reads_empty() {
        let mut rows = PlayerRows::default();
        rows.push(id(1), PlayerData::placeholder());
        rows.push(id(2), PlayerData::placeholder());
        let lent = rows.lend(0).expect("row 0 lends");
        assert!(rows.get(0).is_none());
        assert_eq!(rows.iter().map(|(i, _)| i).collect::<Vec<_>>(), [id(2)]);
        assert!(!rows.is_whole());
        // A lent row is never removed; a second lend of it finds nothing.
        assert!(rows.take_row(0).is_none());
        assert!(rows.lend(0).is_none());
        assert!(
            rows.restore(1, Box::new(PlayerData::placeholder()))
                .is_err()
        );
        assert!(rows.restore(0, lent).is_ok());
        assert!(rows.is_whole());
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows.iter().map(|(i, _)| i).collect::<Vec<_>>(),
            [id(1), id(2)]
        );
    }
}
