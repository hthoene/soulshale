//! `PoiCompetitorScan`: the villagers sharing a job site keep it for the one with the most
//! experience.

use soulshale_world::entity::EntityId;

use super::ai::global_pos;
use super::villager::{self as v, vs};
use crate::mob::brain::{MemValue, MemoryType as M, brain_ref};
use crate::mob::{Kind, Tick};

/// `PoiCompetitorScan` (the trigger of the behaviour): always runs once the mob has a job site.
pub(super) fn poi_competitor_scan(t: &mut Tick<'_, '_>) -> bool {
    let Some(job) = global_pos(t, M::JobSite) else {
        return false;
    };
    // Hardly ever do two hold the same one: only then the neighbours are looked at.
    let shared = (t.ents.job_sites.at(job.pos).iter())
        .any(|&id| id != t.id && t.ents.job_site(id) == Some(job.pos));
    if !shared {
        debug_assert!(
            !(brain_ref(t).entities(M::NearestLivingEntities).iter())
                .any(|&id| id != t.id && t.ents.job_site(id) == Some(job.pos)),
            "a mob got a job site without Entities::note_job_site"
        );
        return true;
    }
    let Some(ty) = t.ents.poi.get_type(job.pos) else {
        return true;
    };
    let nearby: Vec<EntityId> = brain_ref(t).entities(M::NearestLivingEntities).to_vec();
    prefetch(t, &nearby);
    let mut winner = t.id;
    for id in nearby {
        if id == t.id {
            continue;
        }
        // A living villager with the same job site whose profession holds it.
        let competes = t.ents.mob(id).is_some_and(|m| {
            m.kind == Kind::Villager
                && m.is_alive()
                && matches!(
                    m.brain.as_deref().and_then(|b| b.get(M::JobSite)),
                    Some(MemValue::GlobalPos(g))
                        if g.pos == job.pos && g.dimension == job.dimension
                )
                && v::held_job_site(vs(m).profession, ty)
        });
        if !competes {
            continue;
        }
        let xp = |e: EntityId| {
            t.ents
                .mob(e)
                .map_or(0, |m| super::state(m).merchant.villager_xp)
        };
        let (win, lose) = if xp(winner) > xp(id) {
            (winner, id)
        } else {
            (id, winner)
        };
        if let Some(b) = t.ents.mob_mut(lose).and_then(|m| m.brain.as_deref_mut()) {
            b.erase(M::JobSite);
        }
        winner = win;
    }
    true
}

/// Fetches what the scan reads of the neighbours ahead, in passes along the pointers (their
/// mob data, their brains, their job site memories): the scan then no longer waits for one
/// cache miss after the other (#592). Only hints: nothing changes.
fn prefetch(t: &Tick<'_, '_>, ids: &[EntityId]) {
    use soulshale_base::prefetch::{lines, read};
    let mobs = || ids.iter().filter_map(|&id| t.ents.mob(id));
    for m in mobs() {
        read(&raw const m.kind);
        read(&raw const m.health);
        read(&raw const m.removed);
        read(&raw const m.brain);
    }
    for b in mobs().filter_map(|m| m.brain.as_deref()) {
        lines(b);
    }
    for b in mobs().filter_map(|m| m.brain.as_deref()) {
        b.prefetch_memory(M::JobSite);
    }
}

#[cfg(test)]
mod tests {
    use soulshale_base::BlockPos;

    /// A job site is known however a villager got it: loaded with it, or by `/data`.
    #[test]
    fn a_job_site_from_data_is_listed() {
        let with_job = |uuid: i32| {
            soulshale_nbt::snbt::parse_compound(&format!(
                r#"{{id:"minecraft:villager",UUID:[I;0,0,0,{uuid}],Pos:[2.5d,1.0d,0.5d],Brain:{{memories:{{"minecraft:job_site":{{value:{{dimension:"minecraft:overworld",pos:[I;5,1,6]}}}}}}}}}}"#
            ))
            .unwrap()
        };
        let mut level = crate::level::tests::flat_level();
        let mut plain = with_job(8);
        plain.remove("Brain");
        assert!(level.load_entity(with_job(7)) && level.load_entity(plain));
        let ents = &mut level.entities;
        let ids = [7, 8].map(|uuid| ents.store.by_uuid(uuid).unwrap());
        let pos = BlockPos::new(5, 1, 6);
        assert_eq!(ents.job_sites.at(pos), &ids[..1]);
        crate::mob::apply_mob(ents, ids[1], &with_job(8));
        assert_eq!(ents.job_site(ids[1]), Some(pos));
        assert_eq!(ents.job_sites.at(pos), &ids);
    }
}
