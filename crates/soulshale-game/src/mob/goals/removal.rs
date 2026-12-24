//! Plugin requests to remove a mob's Vanilla goals (`clear_goals`, `remove_vanilla_goals`,
//! `remove_vanilla_goal`).

use super::{MobData, NO_SLOT, Tick, Which, class_of, plugin, selector, selector_of, stop_slot};
use crate::state::mob::goals::plugin::Removal;

/// Which goals of a selector go: `all`, or for every key the first `count` that have it. Empty
/// when none is asked for.
pub(super) fn gone(mob: &MobData, which: Which, all: bool, removals: &[Removal]) -> Vec<bool> {
    if !all && removals.is_empty() {
        return Vec::new();
    }
    let mut left: Vec<usize> = removals.iter().map(|r| r.count).collect();
    let slots = &selector_of(mob, which).slots;
    slots
        .iter()
        .map(|s| {
            let class = class_of(mob, &s.goal);
            all || removals.iter().zip(&mut left).any(|(r, n)| {
                let goes = *n > 0 && class.is_some_and(|c| c.is(&r.key));
                *n -= usize::from(goes);
                goes
            })
        })
        .collect()
}

/// `GoalSelector.removeAllGoals` of the Vanilla goals a plugin cleared (`clear_goals`) or
/// removed by key (`remove_vanilla_goals`, `remove_vanilla_goal`): the running ones stop, the locks of the others
/// move with them.
pub(super) fn clear_vanilla(t: &mut Tick<'_, '_>, which: Which) {
    let all = plugin::take_clear(t, which);
    let removals = plugin::take_removals(t, which);
    if !all && removals.is_empty() {
        return;
    }
    let gone = gone(t.mob_ref(), which, all, &removals);
    let n = gone.len();
    for (i, _) in gone.iter().enumerate().filter(|(_, g)| **g) {
        if !t.exists() {
            return;
        }
        stop_slot(t, which, i);
    }
    if !t.exists() {
        return;
    }
    let mut kept = 0;
    let new_index: Vec<Option<usize>> = gone
        .iter()
        .map(|g| {
            (!g).then(|| {
                kept += 1;
                kept - 1
            })
        })
        .collect();
    let s = selector(t, which);
    let mut i = 0;
    s.slots.retain(|_| {
        i += 1;
        !gone[i - 1]
    });
    for l in &mut s.locked {
        if *l != NO_SLOT {
            let i = usize::from(*l);
            let to = if i < n {
                new_index[i]
            } else {
                Some(i - (n - kept))
            };
            *l = to.and_then(|x| u8::try_from(x).ok()).unwrap_or(NO_SLOT);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mob::Kind;

    #[test]
    fn a_removal_takes_as_many_goals_as_it_counts() {
        let zombie = MobData::new(Kind::Zombie, 0);
        let count = |all, removals: &[(&str, usize)]| {
            let removals: Vec<Removal> = removals
                .iter()
                .map(|(key, count)| Removal {
                    key: format!("minecraft:{key}"),
                    count: *count,
                })
                .collect();
            let gone = gone(&zombie, Which::Targets, all, &removals);
            gone.iter().filter(|g| **g).count()
        };
        assert_eq!(count(false, &[]), 0);
        assert_eq!(count(false, &[("nearest_attackable", 1)]), 1);
        assert_eq!(count(false, &[("nearest_attackable", usize::MAX)]), 4);
        assert_eq!(count(false, &[("hurt_by", 1), ("hurt_by_target", 1)]), 1);
        assert_eq!(count(true, &[]), 5);
    }
}
