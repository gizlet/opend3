//! Terminal script flags can sometimes be tied to a fixed meeting in town.
//! Both interpretations stay inferred. A hub hint alone never advances a quest.
use super::{actor_id, ot, quests, Builder, ObjectiveKind, QuestPlan, Step, StepPlan, StoryActor};
use crate::model::AreaLayoutKind;
use crate::npc_role;
use opend3_formats::actor::{actor_type, Actor, EXPECTED_ACTOR_VERSION};
use opend3_formats::conversation::{Conversation, EXPECTED_CONVERSATION_VERSION};
use opend3_formats::markerset::{Marker, TAG_QUEST_RANGE};
use opend3_formats::{SnoGroup, NAV_CELL_SIZE};

pub(super) enum Event {
    Return(String),
    Talk(StoryActor, i32),
}

#[derive(Clone)]
pub(super) struct HubActor {
    source: (i32, i32),
    actor: i32,
    name: String,
    pos: [f32; 3],
    range: [i32; 4],
}

impl HubActor {
    pub(super) fn from_marker(
        m: &Marker,
        source: (i32, i32),
        pos: [f32; 3],
        ranges: &[[i32; 4]],
    ) -> Option<Self> {
        let [range] = ranges else { return None };
        if m.tags.iter().filter(|t| t.1 == TAG_QUEST_RANGE).count() != 1
            || !pos.into_iter().all(f32::is_finite)
        {
            return None;
        }
        Some(Self {
            source,
            actor: m.sno_id,
            name: m.name.clone(),
            pos,
            range: *range,
        })
    }
}

fn only<T>(mut matches: impl Iterator<Item = T>) -> Option<T> {
    let one = matches.next()?;
    matches.next().is_none().then_some(one)
}

fn return_subject<'a>(flag: &'a str, hub: &str) -> Option<&'a str> {
    let (actor, place) = flag.split_once("_Returned_To_")?;
    [actor, place]
        .iter()
        .all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric()))
        .then_some(actor)
        .filter(|_| {
            hub.to_ascii_lowercase()
                .ends_with(&place.to_ascii_lowercase())
        })
}

fn transition_pair(
    actors: &[HubActor],
    quest: i32,
    current: i32,
    previous: i32,
) -> Option<(&HubActor, &HubActor)> {
    let gate = only(actors.iter().filter(|m| {
        m.range == [quest, current, -1, -1]
            && matches!(m.name.as_str(), "ActTransition" | "ActTransitionObject")
    }))?;
    // The speaking actor appears at the preceding conversation. The action
    // point and speaker must be on the same scene and within one nav cell.
    let speaker = only(actors.iter().filter(|m| {
        let [q, step, end, last] = m.range;
        m.source == gate.source
            && m.actor != gate.actor
            && q == quest
            && step == previous
            && (end == -1 || end == quest)
            && last == -3
            && (m.pos[0] - gate.pos[0]).hypot(m.pos[1] - gate.pos[1]) <= NAV_CELL_SIZE
            && (m.pos[2] - gate.pos[2]).abs() <= NAV_CELL_SIZE
    }))?;
    Some((gate, speaker))
}

impl Builder<'_> {
    fn hub_actor(&self, m: &HubActor, kind: i32) -> Option<Actor> {
        let a = Actor::parse(&self.arc.read_sno(m.actor).ok()?).ok()?;
        (a.version == EXPECTED_ACTOR_VERSION && a.sno_id == m.actor && a.actor_type == kind)
            .then_some(a)
    }

    fn transition_talk(
        &self,
        gate: &HubActor,
        speaker: &HubActor,
        act: u8,
        area: &str,
    ) -> Option<Event> {
        self.hub_actor(gate, actor_type::GIZMO)?;
        let a = self.hub_actor(speaker, actor_type::MONSTER)?;
        let id = actor_id(self.model, speaker.actor);
        if speaker.name.is_empty()
            || !id.rsplit('_').next()?.eq_ignore_ascii_case(&speaker.name)
            || self.model.group_of(a.appearance_sno) != Some(SnoGroup::Appearance as i32)
            || self.arc.read_sno(a.appearance_sno).is_err()
            || self
                .out
                .npcs
                .iter()
                .any(|n| n.id == id && n.area_id == area)
        {
            return None;
        }
        let key = format!("A{act}_{}_ActTransition", speaker.name);
        let sno = only(self.arc.all_toc_entries().filter(|e| {
            e.group == SnoGroup::Conversation as i32 && e.name.eq_ignore_ascii_case(&key)
        }))?
        .sno_id;
        let header = Conversation::parse(&self.arc.read_sno(sno).ok()?).ok()?;
        if header.version != EXPECTED_CONVERSATION_VERSION
            || header.sno_id != sno
            || header.node_bytes == 0
        {
            return None;
        }
        let conv = quests::decode_conversation(self.arc, sno)?;
        if conv.npcs != [speaker.actor, -1, -1, -1, -1]
            || conv.lines.is_empty()
            || !conv.lines.iter().all(|line| {
                line.speaker == 1
                    && line
                        .texts
                        .iter()
                        .any(|(k, t)| k.is_empty() && !t.is_empty())
            })
        {
            return None;
        }
        Some(Event::Talk(
            StoryActor {
                id,
                actor_sno: speaker.actor,
                area_id: area.to_owned(),
                pos: Some(speaker.pos),
                label: String::new(),
                role: npc_role::STEP_SPEAKER,
            },
            sno,
        ))
    }

    pub(super) fn hub_handoff(
        &self,
        plan: &QuestPlan,
        step: &StepPlan,
        compiled: &[Step],
        here: &str,
        act: u8,
    ) -> Option<Event> {
        let [branch] = step.sets.as_slice() else {
            return None;
        };
        let [goal] = branch.objectives.as_slice() else {
            return None;
        };
        if !plan.completions.contains(&branch.next_step)
            || goal.kind != ot::CONDITION
            || goal.count != 1
            || [goal.sno1, goal.sno2, goal.gbid, goal.condition_item] != [-1; 4]
            || self
                .places
                .triggers
                .contains_key(&goal.trigger.to_ascii_lowercase())
        {
            return None;
        }
        let hub = self.graph.hub(act)?;
        let area = &hub.plan.id;
        if !hub.plan.is_hub
            || matches!(hub.plan.kind, AreaLayoutKind::Stitched { .. })
            || step.area_hint != Some(hub.plan.level_area_sno)
            || self.graph.get(here)?.act != act
            || self.places.distance(here, area) == u32::MAX
        {
            return None;
        }
        let order = &self.model.acts.iter().find(|a| a.number == act)?.quests;
        let at = only(order.iter().enumerate().filter(|(_, q)| **q == plan.sno))?.0;
        let actors = self.places.hub_actors.get(area)?;
        let prev = only(
            plan.chain()
                .into_iter()
                .filter(|s| s.sets.iter().any(|b| b.next_step == step.id)),
        )?;
        let done = compiled.iter().find(|s| s.id == prev.id)?;
        let [prior] = done.sets.as_slice() else {
            return None;
        };
        let [action] = prior.objectives.as_slice() else {
            return None;
        };
        if action.optional || action.area != here || prior.next_step != step.id {
            return None;
        }
        if goal.trigger == format!("Act{act}Done")
            && at + 1 == order.len()
            && here == area
            && prev.area_hint == step.area_hint
            && action.kind == ObjectiveKind::Talk
            && action.conversation > 0
        {
            let (gate, speaker) = transition_pair(actors, plan.sno, step.id, prev.id)?;
            return self.transition_talk(gate, speaker, act, area);
        }
        // A remote pickup is followed by a named return. The NPC's interval
        // must span the pickup and end exactly at the following quest's entry.
        let subject = return_subject(&goal.trigger, area)?;
        if action.kind != ObjectiveKind::CollectItem
            || here == area
            || prev.area_hint? == hub.plan.level_area_sno
        {
            return None;
        }
        let next = quests::decode(self.arc, *order.get(at + 1)?)?;
        if next.step(next.first_step)?.area_hint != step.area_hint {
            return None;
        }
        let owner = only(actors.iter().filter(|m| {
            let [q, start, end, last] = m.range;
            end == next.sno
                && last == next.first_step
                && order[..at].contains(&q)
                && self
                    .model
                    .name(m.actor)
                    .is_some_and(|n| n.eq_ignore_ascii_case(subject))
                && self
                    .out
                    .story
                    .quests
                    .iter()
                    .any(|p| p.act == act && p.sno == q && p.step(start).is_some())
        }))?;
        self.hub_actor(owner, actor_type::MONSTER)?;
        // The next quest must independently bring a conversation to the
        // same fixed scene. Leave that conversation as a separate input.
        let entry = only(
            next.entries
                .iter()
                .filter(|s| s.next_step == next.first_step),
        )?;
        let [talk] = entry.objectives.as_slice() else {
            return None;
        };
        if talk.kind != ot::CONVERSATION
            || talk.count != 1
            || talk.group1 != SnoGroup::Conversation as i32
        {
            return None;
        }
        let conv = quests::decode_conversation(self.arc, talk.sno1)?;
        if conv.npcs[0] <= 0
            || conv.lines.is_empty()
            || !actors.iter().any(|m| {
                m.source == owner.source && m.actor == conv.npcs[0] && m.range[2] == next.sno
            })
        {
            return None;
        }
        Some(Event::Return(area.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn return_requires_both_tokens_and_a_complete_boundary() {
        assert_eq!(
            return_subject("Guide_Returned_To_Home", "town_newhome"),
            Some("Guide")
        );
        for text in [
            "_Returned_To_Home",
            "Guide_Returned_To_",
            "GuideReturnedToHome",
            "Guide_Returned_To_Home_Extra",
            "Guide_Returned_To_Camp",
        ] {
            assert_eq!(return_subject(text, "town_newhome"), None);
        }
    }

    #[test]
    fn hub_markers_reject_duplicate_ranges_and_nonfinite_positions() {
        let mut m = Marker {
            name: "Meeting".into(),
            marker_type: 0,
            quat_xyzw: [0.; 4],
            pos: [0.; 3],
            sno_group: SnoGroup::Actor as i32,
            sno_id: 1,
            scale: 1.,
            tags: vec![(2, TAG_QUEST_RANGE, 4)],
        };
        let interval = [21, 22, -1, -1];
        let parse = |marker: &Marker, rows: &[[i32; 4]]| {
            HubActor::from_marker(marker, (7, 8), marker.pos, rows)
        };
        assert!(parse(&m, &[interval]).is_some());
        assert!(parse(&m, &[]).is_none());
        assert!(parse(&m, &[interval, interval]).is_none());
        m.tags.push((2, TAG_QUEST_RANGE, 5));
        assert!(parse(&m, &[interval]).is_none());
        m.tags.pop();
        m.pos[1] = f32::NAN;
        assert!(parse(&m, &[interval]).is_none());
    }

    #[test]
    fn paired_actors_require_one_gate_and_one_nearby_previous_speaker() {
        let gate = HubActor {
            source: (2, 4),
            actor: 1,
            name: "ActTransition".into(),
            pos: [10., 10., 1.],
            range: [55, 9, -1, -1],
        };
        let mut npc = gate.clone();
        npc.name = "Guide".into();
        npc.actor = 2;
        npc.range = [55, 8, 55, -3];
        npc.pos[0] += 2.;
        let valid = |rows: &[HubActor]| transition_pair(rows, 55, 9, 8).is_some();
        assert!(valid(&[gate.clone(), npc.clone()]));
        npc.range[2] = -1;
        assert!(valid(&[gate.clone(), npc.clone()]));
        assert!(!valid(&[gate.clone(), npc.clone(), npc.clone()]));
        assert!(!valid(&[gate.clone(), npc.clone(), gate.clone()]));
        for range in [
            [56, 8, -1, -3],
            [55, 7, -1, -3],
            [55, 8, 56, -3],
            [55, 8, -1, -1],
        ] {
            assert!(!valid(&[
                gate.clone(),
                HubActor {
                    range,
                    ..npc.clone()
                }
            ]));
        }
        assert!(!valid(&[
            gate.clone(),
            HubActor {
                source: (4, 2),
                ..npc.clone()
            }
        ]));
        npc.pos[2] += 10.;
        assert!(!valid(&[gate, npc]));
    }
}
