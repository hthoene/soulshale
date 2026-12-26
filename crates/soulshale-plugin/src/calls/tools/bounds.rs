//! The bounds of a call: whom it is for, where it may change something and how much.

use soulshale_abi::BlockPos;

use super::{BY, Reply};
use crate::calls::Data;
use crate::error::{Error, ErrorCode, Result};

/// The fields of `_by` that bound nothing.
const NO_BOUNDS: [&str; 3] = ["agent", "confirmed", "preview"];

/// Something a call can be bound to ([`Tool::heeds`](super::Tool::heeds)).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum Bound {
    /// The agent acts for a player ([`ToolCall::player`](super::ToolCall::player)): the tool does
    /// what this player could do themself and never more. Their limits, their land and their rights
    /// count; a right of an operator that passes protection does not. What still runs stops when
    /// the player leaves.
    Player,
    /// Nothing outside an area may change ([`ToolCall::area`](super::ToolCall::area)).
    Area,
    /// Only so many blocks may change ([`ToolCall::blocks`](super::ToolCall::blocks)). A call that
    /// would change more is refused or stops there.
    Blocks,
}

impl Bound {
    /// All, with the names of their fields.
    const ALL: [(Bound, &str); 3] = [
        (Bound::Player, "player"),
        (Bound::Area, "area"),
        (Bound::Blocks, "blocks"),
    ];

    pub(super) fn words(heeds: &[Bound]) -> Vec<&'static str> {
        let all = Bound::ALL.iter();
        all.filter(|(bound, _)| heeds.contains(bound))
            .map(|(_, word)| *word)
            .collect()
    }
}

/// A box of blocks in a world, outside of which nothing may change.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Area {
    /// The id of the world, as [`World::dimension`](crate::World::dimension) tells it:
    /// `minecraft:overworld`.
    pub world: String,
    /// The lowest x, y and z that belong to it.
    pub from: BlockPos,
    /// The highest x, y and z that belong to it.
    pub to: BlockPos,
}

impl Area {
    /// Whether a block of the world with this id lies in it.
    pub fn contains(&self, world: &str, block: BlockPos) -> bool {
        self.world == world
            && (self.from.x..=self.to.x).contains(&block.x)
            && (self.from.y..=self.to.y).contains(&block.y)
            && (self.from.z..=self.to.z).contains(&block.z)
    }

    pub(super) fn read(by: &Data) -> Result<Option<Area>> {
        let Some(area) = by.get::<Option<Data>>("area")? else {
            return Ok(None);
        };
        let corner = |name: &str| -> Result<BlockPos> {
            let corner: Data = area.get(name)?;
            let (x, y, z) = (corner.get("x")?, corner.get("y")?, corner.get("z")?);
            Ok(BlockPos { x, y, z })
        };
        let (a, b) = (corner("from")?, corner("to")?);
        Ok(Some(Area {
            world: area.get("world")?,
            from: BlockPos {
                x: a.x.min(b.x),
                y: a.y.min(b.y),
                z: a.z.min(b.z),
            },
            to: BlockPos {
                x: a.x.max(b.x),
                y: a.y.max(b.y),
                z: a.z.max(b.z),
            },
        }))
    }
}

pub(super) fn blocks(by: &Data) -> Result<Option<u64>> {
    let most = by.get::<Option<i64>>("blocks")?;
    most.map(u64::try_from).transpose().map_err(|_| {
        Error::new(
            ErrorCode::InvalidArgument,
            "the field blocks: it is below 0",
        )
    })
}

/// The refusal when a call is bound to something the tool would pass over. What is not known here
/// may be a bound of a later version, so only a tool that every plugin may call passes over it.
pub(super) fn refusal(by: &Data, heeds: &[Bound], open: bool) -> Option<Reply> {
    let known = Bound::words(heeds);
    let is_bound = |name: &str| Bound::ALL.iter().any(|(_, word)| *word == name);
    let passes_over = |name: &str| {
        !NO_BOUNDS.contains(&name) && !known.contains(&name) && (is_bound(name) || !open)
    };
    let of_area = |name: &str| !open && !["world", "from", "to"].contains(&name);
    let name = first(by, passes_over)
        .map(str::to_owned)
        .or_else(|| first(by.field("area")?, of_area).map(|name| format!("area.{name}")))?;
    let text = format!(
        "This function cannot keep to the limit {BY}.{name} of the call. Nothing has changed."
    );
    Some(Reply::refused("not-heeded", text))
}

/// The first field that is set and that `is` holds for.
fn first(data: &Data, is: impl Fn(&str) -> bool) -> Option<&str> {
    let Data::Fields(fields) = data else {
        return None;
    };
    fields
        .iter()
        .find(|(name, value)| **value != Data::Null && is(name))
        .map(|(name, _)| name.as_str())
}
