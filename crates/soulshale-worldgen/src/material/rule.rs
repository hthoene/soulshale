//! Material rules (`net.minecraft.world.level.levelgen.material.rule`): what block a rule puts
//! at a position, and their evaluation (`compile` + `RuleEvaluator.tryApply`).

use serde_json::Value;
use soulshale_base::random::{PositionalRandomFactory, RandomSource};
use soulshale_base::{jcast, math};
use soulshale_data::block::BlockState;

use super::condition::{CondId, Condition};
use super::context::MaterialRuleContext;
use super::rules::MaterialRules;
use super::system::OreVeinFns;
use crate::anchor::WorldGenerationContext;
use crate::random::AnyPositional;

/// Index of a rule in [`super::rules::MaterialRules::rules`].
pub(crate) type RuleId = u32;

/// A parsed material rule (`MaterialRule`); registry references are inlined, so every
/// occurrence is compiled on its own as Vanilla's `HolderHolder` does.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Rule {
    /// `BlockRule`.
    Block(BlockState),
    /// `BandlandsRule`: the badlands terracotta bands.
    Bandlands,
    /// `SequenceRule`: the first rule that places a block wins.
    Sequence(Box<[RuleId]>),
    /// `ConditionRule`.
    Condition { if_true: CondId, then_run: RuleId },
    /// `OreVeinRule`: index into `MaterialRules::ore_veins`.
    OreVein(u32),
}

/// `OreVeinRule`: copper and iron veins. The density functions stay JSON until
/// [`super::MaterialSystem::new`] compiles them.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct OreVein {
    pub ore_block: BlockState,
    pub raw_ore_block: BlockState,
    pub filler_block: BlockState,
    pub raw_ore_chance: f32,
    pub density: Value,
    pub richness: Value,
    pub filler_gap: Value,
}

/// The rule tree as `compile` leaves it for one chunk: conditions that are constant there
/// (biome conditions the chunk's possible biomes decide, and their negations) are folded away,
/// with the rules they gate, and sequences end at their first rule that always places a block.
/// Evaluating it gives the same blocks as the full tree: the folded conditions have no effects.
///
/// Each node also has the block Y range outside of which it never places a block (from Y-only
/// conditions and ore vein ranges), so sequences skip members without evaluating them.
#[derive(Clone, Debug, Default)]
pub(super) struct FoldedRules {
    nodes: Vec<Node>,
    /// Per node: `[min, max]` block Y where it may place a block.
    y_bounds: Vec<[i32; 2]>,
    /// Per node: whether it is gated by `above_preliminary_surface` (so it places nothing
    /// below the minimum surface level).
    above_surface: Vec<bool>,
    /// Members of the sequences, each a contiguous run.
    members: Vec<u32>,
    /// `None` when the root never places a block. Without the rules in [`Self::gradients`].
    root: Option<u32>,
    gradients: GradientRules,
}

/// The vertical gradients at both ends of the root sequence (bedrock at the bottom of the world,
/// deepslate for what no other rule wants). They choose block by block between two states, so
/// they are kept out of the tree: the rules between them then answer for whole runs.
#[derive(Clone, Debug, Default)]
struct GradientRules {
    /// The root sequence's first member: wins wherever its condition holds.
    first: Option<GradientRule>,
    /// Its last member, for the blocks no other rule placed.
    last: Option<GradientRule>,
    /// The block of the rule behind [`Self::last`], which always places it.
    otherwise: Option<BlockState>,
}

/// `state` where a [`Condition::VerticalGradient`] holds.
#[derive(Clone, Debug)]
struct GradientRule {
    state: BlockState,
    /// Index into `MaterialSystem::gradient_randoms`.
    random: u32,
    /// The condition holds at every block below this one.
    from: i32,
    /// The chance that it holds per block from `from` up; above them it does not hold.
    chances: Vec<f64>,
}

impl GradientRule {
    /// The rule `node` if it is one, with a random part of at most 64 blocks (one word).
    fn new(rules: &MaterialRules, generation: &WorldGenerationContext, node: Node) -> Option<Self> {
        let Node::ConditionBlock { if_true, state } = node else {
            return None;
        };
        let Condition::VerticalGradient {
            random,
            true_at_and_below,
            false_at_and_above,
        } = rules.conditions[if_true as usize]
        else {
            return None;
        };
        let below = true_at_and_below.resolve_y(generation);
        let above = false_at_and_above.resolve_y(generation);
        let from = below.checked_add(1)?;
        let rows = from..above;
        if i64::from(above) - i64::from(from) > 64 {
            return None;
        }
        let (below, above) = (f64::from(below), f64::from(above));
        let chance = |y: i32| math::map(f64::from(y), below, above, 1.0, 0.0);
        Some(Self {
            state,
            random,
            from,
            chances: rows.map(chance).collect(),
        })
    }

    /// In which of the rows from `from` up the condition holds at column `x`, `z`.
    fn column(&self, randoms: &AnyPositional, x: i32, z: i32) -> u64 {
        let rows = (self.from..).zip(&self.chances).enumerate();
        rows.fold(0, |rows, (row, (y, &chance))| {
            let value = randoms.at(x, y, z).next_float();
            rows | u64::from(f64::from(value) < chance) << row
        })
    }

    /// Whether the condition holds at `y`, and down to where it stays so, by the
    /// [`Self::column`] that `rows` gives.
    #[inline]
    fn at(&self, y: i32, rows: impl FnOnce() -> u64) -> (bool, i32) {
        if y < self.from {
            return (true, i32::MIN);
        }
        let row = i64::from(y) - i64::from(self.from);
        let height = jcast::len(self.chances.len());
        if row >= i64::from(height) {
            return (false, self.from + height);
        }
        let rows = rows();
        let holds = rows >> row & 1 != 0;
        // The rows below that differ.
        let others = (if holds { !rows } else { rows }) & ((1 << row) - 1);
        if others == 0 && holds {
            return (true, i32::MIN);
        }
        (
            holds,
            self.from + (64 - others.leading_zeros()).cast_signed(),
        )
    }
}

/// The [`GradientRule::column`]s of the column with a number, `[first, last]`.
pub(super) type GradientColumns = [Option<(u64, u64)>; 2];

/// A node of [`FoldedRules`].
#[derive(Clone, Copy, Debug)]
enum Node {
    Block(BlockState),
    Bandlands,
    OreVein(u32),
    /// `members[start..end]`, at least two.
    Sequence {
        start: u32,
        end: u32,
    },
    Condition {
        if_true: CondId,
        then_run: u32,
    },
    /// A [`Node::Condition`] whose rule is [`Node::Block`]`(state)`: places `state` where the
    /// condition holds.
    ConditionBlock {
        if_true: CondId,
        state: BlockState,
    },
}

/// What [`FoldedRules`] derives node Y ranges from: the chunk's generation context (to resolve
/// anchors) and the ore veins' density Y ranges.
pub(super) struct YBoundsInput<'a> {
    pub generation: &'a WorldGenerationContext,
    pub ore_veins: &'a [OreVeinFns],
}

/// No Y restriction.
const UNBOUNDED: [i32; 2] = [i32::MIN, i32::MAX];

impl FoldedRules {
    /// Folds `rules` with `biome_folds` (per biome set: its constant value, if any); node Y
    /// ranges are derived when `bounds` is given (unbounded otherwise).
    pub(super) fn new(
        rules: &MaterialRules,
        biome_folds: &[Option<bool>],
        bounds: Option<&YBoundsInput<'_>>,
    ) -> Self {
        let mut folded = Self::default();
        folded.root = folded.fold(rules, biome_folds, bounds, rules.root);
        if let Some(input) = bounds {
            folded.split_gradients(rules, input.generation);
        }
        folded
    }

    /// Moves the gradients at both ends of the root sequence into [`Self::gradients`].
    fn split_gradients(&mut self, rules: &MaterialRules, generation: &WorldGenerationContext) {
        let Some(root) = self.root else {
            return;
        };
        let Node::Sequence { mut start, mut end } = self.nodes[root as usize] else {
            return;
        };
        let member = |at: u32| self.nodes[self.members[at as usize] as usize];
        let gradient = |at: u32| GradientRule::new(rules, generation, member(at));
        let mut gradients = GradientRules {
            first: gradient(start),
            ..GradientRules::default()
        };
        if gradients.first.is_some() {
            start += 1;
        }
        let always = match member(end - 1) {
            Node::Block(state) => Some(state),
            _ => None,
        };
        let before = end - u32::from(always.is_some());
        if before > start {
            gradients.last = gradient(before - 1);
        }
        if gradients.last.is_some() {
            gradients.otherwise = always;
            end = before - 1;
        }
        self.gradients = gradients;
        self.root = match end - start {
            0 => None,
            1 => Some(self.members[start as usize]),
            _ => {
                self.nodes[root as usize] = Node::Sequence { start, end };
                Some(root)
            }
        };
    }

    /// Folds rule `id`; `None` when it never places a block.
    #[allow(
        clippy::cast_possible_truncation,
        reason = "registry, table and node indices stay far below the id type's range"
    )]
    fn fold(
        &mut self,
        rules: &MaterialRules,
        folds: &[Option<bool>],
        bounds: Option<&YBoundsInput<'_>>,
        id: RuleId,
    ) -> Option<u32> {
        let node = match &rules.rules[id as usize] {
            Rule::Block(state) => Node::Block(*state),
            Rule::Bandlands => Node::Bandlands,
            Rule::OreVein(vein) => Node::OreVein(*vein),
            Rule::Sequence(sequence) => {
                let mut members = Vec::with_capacity(sequence.len());
                for &rule in sequence {
                    if let Some(node) = self.fold(rules, folds, bounds, rule) {
                        match self.nodes[node as usize] {
                            Node::Sequence { start, end } => members
                                .extend_from_slice(&self.members[start as usize..end as usize]),
                            _ => members.push(node),
                        }
                        if self.always_places(node) {
                            break;
                        }
                    }
                }
                match members[..] {
                    [] => return None,
                    [single] => return Some(single),
                    _ => {
                        let start = self.members.len() as u32;
                        self.members.extend_from_slice(&members);
                        Node::Sequence {
                            start,
                            end: self.members.len() as u32,
                        }
                    }
                }
            }
            &Rule::Condition { if_true, then_run } => match fold_condition(rules, folds, if_true) {
                Some(false) => return None,
                Some(true) => return self.fold(rules, folds, bounds, then_run),
                None => {
                    let then_run = self.fold(rules, folds, bounds, then_run)?;
                    match self.nodes[then_run as usize] {
                        Node::Block(state) => Node::ConditionBlock { if_true, state },
                        _ => Node::Condition { if_true, then_run },
                    }
                }
            },
        };
        let y_bounds = match bounds {
            Some(input) => self.y_bounds_of(rules, input, node),
            None => UNBOUNDED,
        };
        // Only a node's own condition: testing it first is what evaluating the node does.
        let above_surface = matches!(
            node,
            Node::Condition { if_true, .. } | Node::ConditionBlock { if_true, .. }
                if matches!(
                    rules.conditions[if_true as usize],
                    Condition::AbovePreliminarySurface
                )
        );
        self.nodes.push(node);
        self.y_bounds.push(y_bounds);
        self.above_surface.push(above_surface);
        Some(self.nodes.len() as u32 - 1)
    }

    /// The block Y range where `node` (whose members are already folded) may place a block.
    fn y_bounds_of(&self, rules: &MaterialRules, input: &YBoundsInput<'_>, node: Node) -> [i32; 2] {
        match node {
            Node::Block(_) | Node::Bandlands => UNBOUNDED,
            Node::OreVein(vein) => match input.ore_veins[vein as usize].y_range {
                // Outside `[min, max)` the density is `<= 0`: no block.
                Some((min, max, _)) => [min, max - 1],
                None => UNBOUNDED,
            },
            Node::Sequence { start, end } => self.members[start as usize..end as usize]
                .iter()
                .map(|&member| self.y_bounds[member as usize])
                .fold([i32::MAX, i32::MIN], |[lo, hi], [min, max]| {
                    [lo.min(min), hi.max(max)]
                }),
            Node::Condition { if_true, then_run } => {
                let [lo, hi] = condition_y_bounds(rules, input.generation, if_true);
                let [min, max] = self.y_bounds[then_run as usize];
                [lo.max(min), hi.min(max)]
            }
            Node::ConditionBlock { if_true, .. } => {
                condition_y_bounds(rules, input.generation, if_true)
            }
        }
    }

    /// Whether `node` places a block wherever it is evaluated.
    fn always_places(&self, node: u32) -> bool {
        match self.nodes[node as usize] {
            Node::Block(_) | Node::Bandlands => true,
            // A sequence ends at its first member that always places a block.
            Node::Sequence { end, .. } => self.always_places(self.members[end as usize - 1]),
            Node::OreVein(_) | Node::Condition { .. } | Node::ConditionBlock { .. } => false,
        }
    }
}

/// The block Y range where condition `id` may be true (exact for Y-only conditions, unbounded
/// for the others), with anchors resolved as `test` does.
fn condition_y_bounds(
    rules: &MaterialRules,
    generation: &WorldGenerationContext,
    id: CondId,
) -> [i32; 2] {
    match rules.conditions[id as usize] {
        Condition::VerticalGradient {
            true_at_and_below,
            false_at_and_above,
            ..
        } => {
            // True at and below `true_at_and_below`, false at and above `false_at_and_above`
            // otherwise, random in between.
            let true_at_and_below = true_at_and_below.resolve_y(generation);
            let false_at_and_above = false_at_and_above.resolve_y(generation);
            [
                i32::MIN,
                true_at_and_below.max(false_at_and_above.saturating_sub(1)),
            ]
        }
        Condition::Y {
            anchor,
            surface_depth_multiplier: 0,
            add_stone_depth: false,
        } => [anchor.resolve_y(generation), i32::MAX],
        _ => UNBOUNDED,
    }
}

/// The constant condition `id` folds to with `folds`, if any.
fn fold_condition(rules: &MaterialRules, folds: &[Option<bool>], id: CondId) -> Option<bool> {
    match rules.conditions[id as usize] {
        Condition::Biome(set) => folds[set as usize],
        Condition::Not(target) => fold_condition(rules, folds, target).map(|value| !value),
        _ => None,
    }
}

impl MaterialRuleContext<'_> {
    /// `RuleEvaluator.tryApply(x, y, z)` of the root rule at the current block: the block to
    /// place, if any. The run of solid blocks gets the same down to [`Self::same_down_to`].
    pub(super) fn try_apply(&mut self, x: i32, y: i32, z: i32) -> Option<BlockState> {
        let state = self.apply_between_gradients(x, y, z);
        let (state, bottom) = self.with_gradients(state, y);
        self.limit(bottom);
        state
    }

    /// `tryApply` of the root rule for the current run of solid blocks, from the current block
    /// down: calls `place(bottom, top, state)` for the blocks that get one. Returns the lowest
    /// block it covered, at least `bottom`.
    #[inline]
    pub(super) fn apply_run(
        &mut self,
        (x, y, z): (i32, i32, i32),
        bottom: i32,
        mut place: impl FnMut(i32, i32, BlockState),
    ) -> i32 {
        let between = self.apply_between_gradients(x, y, z);
        let bottom = self.same_down_to().max(bottom);
        let mut top = y;
        while top >= bottom {
            let (state, to) = self.with_gradients(between, top);
            let to = to.max(bottom);
            if let Some(state) = state {
                place(to, top, state);
            }
            top = to - 1;
        }
        bottom
    }

    /// `tryApply` of the root rule without its [`GradientRules`].
    fn apply_between_gradients(&mut self, x: i32, y: i32, z: i32) -> Option<BlockState> {
        let rules = self.rules;
        rules.root.and_then(|root| self.apply(rules, root, x, y, z))
    }

    /// What the root rule places at the current column's block `y`, where the rules between its
    /// gradients place `between`, and down to where it does if they do.
    fn with_gradients(&mut self, between: Option<BlockState>, y: i32) -> (Option<BlockState>, i32) {
        let gradients = &self.rules.gradients;
        let mut bottom = i32::MIN;
        if let Some(rule) = &gradients.first {
            let (holds, same) = rule.at(y, || self.gradient_column(0, rule));
            if holds {
                return (Some(rule.state), same);
            }
            bottom = same;
        }
        let Some(rule) = gradients.last.as_ref().filter(|_| between.is_none()) else {
            return (between, bottom);
        };
        let (holds, same) = rule.at(y, || self.gradient_column(1, rule));
        let state = if holds {
            Some(rule.state)
        } else {
            gradients.otherwise
        };
        (state, bottom.max(same))
    }

    /// The [`GradientRule::column`] of `rule` at the current column, kept in `slot`.
    fn gradient_column(&mut self, slot: usize, rule: &GradientRule) -> u64 {
        if let Some((column, rows)) = self.gradient_columns[slot]
            && column == self.last_update_xz
        {
            return rows;
        }
        let randoms = &self.system.gradient_randoms[rule.random as usize];
        let rows = rule.column(randoms, self.block_x, self.block_z);
        self.gradient_columns[slot] = Some((self.last_update_xz, rows));
        rows
    }

    /// `tryApply` of folded node `node`.
    fn apply(
        &mut self,
        rules: &FoldedRules,
        mut node: u32,
        x: i32,
        y: i32,
        z: i32,
    ) -> Option<BlockState> {
        // Passed conditions and last sequence members continue in this frame; only the other
        // sequence members recurse.
        loop {
            match rules.nodes[node as usize] {
                Node::Block(state) => return Some(state),
                Node::Bandlands => return Some(self.band()),
                Node::OreVein(vein) => return self.ore_vein(vein as usize, x, y, z),
                Node::Condition { if_true, then_run } => {
                    if !self.test(if_true) {
                        return None;
                    }
                    node = then_run;
                }
                Node::ConditionBlock { if_true, state } => {
                    return self.test(if_true).then_some(state);
                }
                Node::Sequence { start, end } => {
                    let members = &rules.members[start as usize..end as usize];
                    let (&last, rest) = members.split_last()?;
                    for &member in rest {
                        let [min, max] = rules.y_bounds[member as usize];
                        if y > max {
                            self.limit(max + 1);
                            continue;
                        }
                        if y < min
                            || (rules.above_surface[member as usize]
                                && y < self.min_surface_level())
                        {
                            continue;
                        }
                        // Most members are gated by a condition that fails: test it here
                        // instead of in a call.
                        let state = match rules.nodes[member as usize] {
                            Node::Condition { if_true, then_run } => {
                                if !self.test(if_true) {
                                    continue;
                                }
                                self.apply(rules, then_run, x, y, z)
                            }
                            Node::ConditionBlock { if_true, state } => {
                                if !self.test(if_true) {
                                    continue;
                                }
                                return Some(state);
                            }
                            Node::OreVein(vein) => self.ore_vein(vein as usize, x, y, z),
                            _ => self.apply(rules, member, x, y, z),
                        };
                        if state.is_some() {
                            return state;
                        }
                    }
                    let [min, max] = rules.y_bounds[last as usize];
                    if y > max {
                        self.limit(max + 1);
                        return None;
                    }
                    if y < min {
                        return None;
                    }
                    node = last;
                }
            }
        }
    }

    /// The evaluator of `OreVeinRule.compile` (ore veins are never disabled outside debug).
    fn ore_vein(&mut self, vein: usize, x: i32, y: i32, z: i32) -> Option<BlockState> {
        let system = self.system;
        let rule = &system.rules.ore_veins[vein];
        if let Some((min, max, _)) = system.ore_vein_fns[vein].y_range {
            // The density is a constant `<= 0` outside.
            if y >= max {
                self.limit(max);
                return None;
            }
            if y < min {
                return None;
            }
        }
        let density = self.prefilled_density(vein, 0);
        if density <= 0.0 {
            self.limit_to_empty_vein(vein);
            return None;
        }
        self.limit(y);
        let mut random = system.ore_random.at(x, y, z);
        if random.next_float() > density {
            return None;
        }
        let richness = self.prefilled_density(vein, 1);
        if random.next_float() < richness && self.filler_gap(vein) < 0.0 {
            Some(if random.next_float() < rule.raw_ore_chance {
                rule.raw_ore_block
            } else {
                rule.ore_block
            })
        } else {
            Some(rule.filler_block)
        }
    }
}
