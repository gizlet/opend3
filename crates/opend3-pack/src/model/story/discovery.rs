//! A discovery followed by a marked ambush can identify its own fixed room.
//! The arrival event is an inference, so it remains visible in coverage.
use super::{group_tags, ot, quests, Builder, ObjectivePlan, QuestPlan, StepPlan};
use crate::model::{actors, AreaLayoutKind};
use opend3_formats::gamebalance::gbid_hash;
use opend3_formats::markerset::{Marker, MarkerSet, TAG_QUEST_RANGE};
use opend3_formats::SnoGroup;
use std::collections::{BTreeMap, BTreeSet};

fn subject(goal: &ObjectivePlan) -> Option<String> {
    if goal.kind != ot::CONDITION
        || goal.count != 1
        || goal.sno1 != -1
        || goal.sno2 != -1
        || goal.gbid != -1
        || goal.condition_item != -1
    {
        return None;
    }
    let name = goal.trigger.to_ascii_lowercase();
    let token = name
        .strip_prefix("found")
        .or_else(|| name.strip_suffix("found"))?;
    (!token.is_empty() && token.bytes().all(|c| c.is_ascii_alphanumeric()))
        .then(|| token.to_owned())
}

fn battle_groups(step: &StepPlan) -> Option<BTreeSet<i32>> {
    let [set] = step.sets.as_slice() else {
        return None;
    };
    if set.next_step == -2 || set.objectives.is_empty() {
        return None;
    }
    let mut ids = BTreeSet::new();
    for o in &set.objectives {
        if o.kind != ot::KILL_GROUP
            || o.count != 1
            || o.trigger.is_empty()
            || !ids.insert(gbid_hash(&o.trigger.to_ascii_lowercase()))
        {
            return None;
        }
    }
    Some(ids)
}

impl Builder<'_> {
    fn exact_range(&self, marker: &Marker, expected: [i32; 4]) -> bool {
        let mut ranges = marker.tags.iter().filter(|t| t.1 == TAG_QUEST_RANGE);
        let Some(&(2, _, id)) = ranges.next() else {
            return false;
        };
        let id = id as i32;
        ranges.next().is_none()
            && self.model.group_of(id) == Some(SnoGroup::QuestRange as i32)
            && self
                .arc
                .read_sno(id)
                .is_ok_and(|raw| quests::encounter_ranges(&raw) == [expected])
    }

    pub(super) fn discovery_room(
        &self,
        plan: &QuestPlan,
        step: &StepPlan,
        context: &str,
        act: u8,
    ) -> Option<String> {
        let [branch] = step.sets.as_slice() else {
            return None;
        };
        let [goal] = branch.objectives.as_slice() else {
            return None;
        };
        let actor = subject(goal)?;
        let groups = battle_groups(plan.step(branch.next_step)?)?;
        let short = [plan.sno, step.id, plan.sno, step.id];
        let until_fight = [plan.sno, step.id, plan.sno, branch.next_step];
        let mut room = None;
        for node in self.graph.nodes.iter().filter(|n| {
            n.act == act
                && n.plan.kind == AreaLayoutKind::Single
                && self.places.distance(context, &n.plan.id) != u32::MAX
        }) {
            let area = &node.plan.id;
            let [tile] = node.plan.tiles.as_slice() else {
                continue;
            };
            if !groups.iter().all(|hash| {
                self.content
                    .fixed_groups
                    .get(hash)
                    .and_then(|areas| areas.get(area))
                    .is_some_and(|g| {
                        g.complete() && g.members.iter().all(|id| self.places.enemies.contains(id))
                    })
            }) {
                continue;
            }
            let scene = self.model.scenes.get(tile.scene_sno)?;
            for &id in &scene.marker_sets {
                let ms = MarkerSet::parse(&self.arc.read_sno(id).ok()?).ok()?;
                if ms.sno_id != id {
                    return None;
                }
                let mut owners = ms.markers.iter().filter(|m| {
                    m.marker_type == 0
                        && m.sno_group == SnoGroup::Actor as i32
                        && self.model.group_of(m.sno_id) == Some(m.sno_group)
                        && m.pos.into_iter().all(f32::is_finite)
                        && self
                            .model
                            .name(m.sno_id)
                            .and_then(|n| n.split('_').next())
                            .is_some_and(|n| n.eq_ignore_ascii_case(&actor))
                        && self.exact_range(m, short)
                });
                if owners.next().is_none() {
                    continue;
                }
                if owners.next().is_some() || room.is_some() || area == context {
                    return None;
                }
                // Compare the complete source membership, including counts
                // from spawners, with this one marker set and interval.
                let mut members = BTreeMap::<i32, Vec<i32>>::new();
                for marker in &ms.markers {
                    for hash in group_tags(marker).filter(|h| groups.contains(h)) {
                        if !self.exact_range(marker, until_fight) {
                            return None;
                        }
                        let source = actors::fixed_spawn(self.arc, self.model, marker)?;
                        let count = source.count? as usize;
                        let v = members.entry(hash).or_default();
                        if count == 0 || count > 256 - v.len() {
                            return None;
                        }
                        v.extend(std::iter::repeat_n(source.actor_sno, count));
                    }
                }
                if !groups
                    .iter()
                    .all(|h| members.get(h) == Some(&self.content.fixed_groups[h][area].members))
                {
                    return None;
                }
                room = Some(area.clone());
            }
        }
        room
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::quests::ObjectiveSetPlan;

    fn goal(kind: i32, key: &str) -> ObjectivePlan {
        ObjectivePlan {
            id: 1,
            kind,
            count: 1,
            group1: -1,
            sno1: -1,
            group2: -1,
            sno2: -1,
            gbid: -1,
            condition_item: -1,
            trigger: key.into(),
            text: String::new(),
        }
    }

    #[test]
    fn discovery_needs_a_full_subject_and_a_single_unambiguous_battle() {
        assert_eq!(
            subject(&goal(ot::CONDITION, "ScoutFound")).as_deref(),
            Some("scout")
        );
        assert_eq!(
            subject(&goal(ot::CONDITION, "FoundScout")).as_deref(),
            Some("scout")
        );
        for bad in ["Found", "Not_Found", "FollowScout", "ScoutFoundAgain"] {
            assert_eq!(subject(&goal(ot::CONDITION, bad)), None);
        }
        let mut step = StepPlan {
            id: 2,
            area_hint: None,
            name: String::new(),
            title: String::new(),
            sets: vec![ObjectiveSetPlan {
                next_step: 3,
                objectives: vec![goal(ot::KILL_GROUP, "north"), goal(ot::KILL_GROUP, "south")],
            }],
        };
        assert_eq!(battle_groups(&step).unwrap().len(), 2);
        step.sets[0].objectives[0].trigger = "SOUTH".into();
        assert!(battle_groups(&step).is_none());
        step.sets[0].objectives[0] = goal(ot::CONVERSATION, "north");
        assert!(battle_groups(&step).is_none());
    }
}
