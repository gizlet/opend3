//! Bind script conditions to dialogue only with independent location and
//! speaker evidence. These inferences cannot add a new quest entry path.
use super::{
    actor_id, ot, Builder, Objective, ObjectiveKind, Quest, QuestPlan, StepPlan, StoryActor,
    ENTRY_STEP,
};
use crate::model::{quests, AreaLayoutKind};
use crate::npc_role;
use opend3_formats::{
    actor::{Actor, EXPECTED_ACTOR_VERSION},
    conversation::{Conversation, EXPECTED_CONVERSATION_VERSION},
    markerset::{MarkerSet, TAG_QUEST_RANGE},
    quest::QuestRange,
    SnoGroup,
};

fn only<T>(mut it: impl Iterator<Item = T>) -> Option<T> {
    let one = it.next()?;
    it.next().is_none().then_some(one)
}

fn flag(step: &StepPlan) -> Option<&str> {
    let [set] = step.sets.as_slice() else {
        return None;
    };
    let [o] = set.objectives.as_slice() else {
        return None;
    };
    (o.kind == ot::CONDITION
        && o.count == 1
        && !o.trigger.is_empty()
        && [o.group1, o.sno1, o.group2, o.sno2, o.gbid, o.condition_item] == [-1; 6])
        .then_some(o.trigger.as_str())
}

fn revised_key(name: &str, condition: &str) -> bool {
    let Some(base) = name.strip_suffix("_New") else {
        return false;
    };
    !condition.is_empty()
        && condition.bytes().all(|b| b.is_ascii_alphanumeric())
        && base.split('_').all(|s| !s.is_empty())
        && base.replace('_', "").eq_ignore_ascii_case(condition)
}

fn subject(step: &str, condition: &str) -> Option<String> {
    let a = step.strip_prefix("Talk")?;
    let b = condition.strip_suffix("TalkedTo")?;
    (!a.is_empty() && a.bytes().all(|b| b.is_ascii_alphanumeric()) && a.eq_ignore_ascii_case(b))
        .then(|| a.to_ascii_lowercase())
}

fn same_speaker(name: &str, actor: &str, conv: &str) -> bool {
    [actor, conv].iter().all(|key| {
        key.split('_')
            .next()
            .is_some_and(|s| s.eq_ignore_ascii_case(name))
    })
}

fn transition<'a>(q: &'a Quest, first: i32, area: &str) -> Option<&'a Objective> {
    if q.first_step != ENTRY_STEP || first < 0 || q.step(first).is_none() {
        return None;
    }
    let [branch] = q.step(ENTRY_STEP)?.sets.as_slice() else {
        return None;
    };
    let [o] = branch.objectives.as_slice() else {
        return None;
    };
    (branch.next_step == first
        && o.kind == ObjectiveKind::Talk
        && !o.optional
        && o.needed == 1
        && o.conversation > 0
        && !o.target.is_empty()
        && o.area == area
        && !area.is_empty())
    .then_some(o)
}

impl Builder<'_> {
    fn talk_actor(&self, id: i32, kind: i32) -> Option<i32> {
        let raw = self.arc.read_sno(id).ok()?;
        let header = Conversation::parse(&raw).ok()?;
        if header.version != EXPECTED_CONVERSATION_VERSION
            || header.sno_id != id
            || header.node_bytes == 0
            || header.conv_type != kind
        {
            return None;
        }
        let conv = quests::decode_conversation(self.arc, id)?;
        let [who, -1, -1, -1, -1] = conv.npcs else {
            return None;
        };
        if self.model.group_of(who) != Some(SnoGroup::Actor as i32)
            || conv.lines.is_empty()
            || (kind == 12 && (conv.lines.len() != 1 || conv.lines[0].speaker != 1))
            || !conv.lines.iter().any(|l| l.speaker == 1)
            || !conv
                .lines
                .iter()
                .all(|l| l.speaker <= 1 && l.texts.iter().any(|(_, v)| !v.trim().is_empty()))
        {
            return None;
        }
        let a = Actor::parse(&self.arc.read_sno(who).ok()?).ok()?;
        (a.sno_id == who
            && a.version == EXPECTED_ACTOR_VERSION
            && a.is_monster()
            && self.model.group_of(a.appearance_sno) == Some(SnoGroup::Appearance as i32))
        .then_some(who)
    }

    /// A revision suffix alone is insufficient. Require a unique fixed actor
    /// explicitly present until the successor of this step, plus an earlier
    /// conversation with the very same speaker in this quest.
    pub(super) fn revised_talk(
        &self,
        plan: &QuestPlan,
        step: &StepPlan,
        area: &str,
    ) -> Option<(StoryActor, i32)> {
        let condition = flag(step)?;
        let action = step.name.strip_prefix("Talk");
        if action.is_none() && !condition.ends_with("Attacks") {
            return None;
        }
        let exit = step.sets[0].next_step;
        let node = self.graph.get(area)?;
        if plan.step(exit).is_none()
            || !matches!(
                node.plan.kind,
                AreaLayoutKind::Single | AreaLayoutKind::Grid
            )
            || self
                .places
                .triggers
                .contains_key(&condition.to_ascii_lowercase())
        {
            return None;
        }
        let conv = only(self.arc.all_toc_entries().filter(|e| {
            e.group == SnoGroup::Conversation as i32 && revised_key(&e.name, condition)
        }))?;
        let Some(action) = action else {
            return self.before_battle(plan, step, area, conv.sno_id);
        };
        let who = self.talk_actor(conv.sno_id, 13)?;
        let id = actor_id(self.model, who);
        if id.is_empty()
            || self
                .out
                .npcs
                .iter()
                .any(|n| n.id == id && n.area_id == area)
        {
            return None;
        }
        let mut position = None;
        for tile in &node.plan.tiles {
            for &ms in &self.model.scenes.get(tile.scene_sno)?.marker_sets {
                let set = MarkerSet::parse(&self.arc.read_sno(ms).ok()?).ok()?;
                if set.sno_id != ms {
                    return None;
                }
                for m in set.markers.iter().filter(|m| {
                    m.marker_type == 0 && m.sno_group == SnoGroup::Actor as i32 && m.sno_id == who
                }) {
                    if position.is_some()
                        || m.name.is_empty()
                        || !id.split('_').any(|s| s.eq_ignore_ascii_case(&m.name))
                        || !condition.starts_with(&m.name)
                        || !action.starts_with(&m.name)
                    {
                        return None;
                    }
                    let (_, _, tag) = only(m.tags.iter().filter(|t| t.1 == TAG_QUEST_RANGE))?;
                    let range_id = *tag as i32;
                    if !m.tags.contains(&(2, TAG_QUEST_RANGE, *tag))
                        || self.model.group_of(range_id) != Some(SnoGroup::QuestRange as i32)
                    {
                        return None;
                    }
                    let range = QuestRange::parse(&self.arc.read_sno(range_id).ok()?).ok()?;
                    let &[[start, initial, end, at]] = range.intervals.as_slice() else {
                        return None;
                    };
                    if range.sno_id != range_id
                        || (end, at) != (plan.sno, exit)
                        || !self.out.story.quests.iter().any(|q| {
                            q.act == node.act && q.sno == start && q.step(initial).is_some()
                        })
                    {
                        return None;
                    }
                    let pos = [
                        m.pos[0] + tile.origin[0],
                        m.pos[1] + tile.origin[1],
                        m.pos[2],
                    ];
                    if !pos.into_iter().all(f32::is_finite) {
                        return None;
                    }
                    position = Some(pos);
                }
            }
        }
        let earlier = plan
            .chain()
            .into_iter()
            .take_while(|s| s.id != step.id)
            .flat_map(|s| &s.sets)
            .filter(|b| b.next_step >= 0)
            .flat_map(|b| &b.objectives)
            .any(|o| {
                o.kind == ot::CONVERSATION
                    && o.group1 == SnoGroup::Conversation as i32
                    && o.sno1 != conv.sno_id
                    && self
                        .conv_cache
                        .get(&o.sno1)
                        .and_then(Option::as_ref)
                        .is_some_and(|c| c.npcs[0] == who)
            });
        if !earlier {
            return None;
        }
        Some((
            StoryActor {
                id,
                actor_sno: who,
                area_id: area.to_owned(),
                pos: Some(position?),
                label: String::new(),
                role: npc_role::STEP_SPEAKER,
            },
            conv.sno_id,
        ))
    }

    /// A one-line battle callout needs a matching encounter and marker,
    /// bracketed by the explicit world entry and kill. Keep other callouts
    /// out of ordinary conversations, even for the same NPC.
    fn before_battle(
        &self,
        plan: &QuestPlan,
        step: &StepPlan,
        area: &str,
        conv: i32,
    ) -> Option<(StoryActor, i32)> {
        use opend3_formats::conversation::{BossEncounter, EXPECTED_BOSS_ENCOUNTER_VERSION};
        let node = self.graph.get(area)?;
        let [tile] = node.plan.tiles.as_slice() else {
            return None;
        };
        let who = self.talk_actor(conv, 12)?;
        let id = actor_id(self.model, who);
        let subject = flag(step)?.strip_suffix("Attacks")?;
        let from = only(
            plan.chain()
                .into_iter()
                .filter(|s| s.sets.iter().any(|b| b.next_step == step.id)),
        )?;
        let to = plan.step(step.sets[0].next_step)?;
        let ([enter], [kill]) = (from.sets.as_slice(), to.sets.as_slice()) else {
            return None;
        };
        let ([a], [b]) = (enter.objectives.as_slice(), kill.objectives.as_slice()) else {
            return None;
        };
        if subject.is_empty()
            || to.name.strip_prefix("Kill") != Some(subject)
            || !id.ends_with(&subject.to_ascii_lowercase())
            || to.area_hint != step.area_hint
            || from.area_hint != step.area_hint
            || (a.kind, a.group1, a.sno1, a.count)
                != (
                    ot::ENTER_WORLD,
                    SnoGroup::Worlds as i32,
                    node.plan.world_sno,
                    1,
                )
            || (b.kind, b.group1, b.sno1, b.count)
                != (ot::KILL_ACTOR, SnoGroup::Actor as i32, who, 1)
            || self
                .out
                .npcs
                .iter()
                .any(|n| n.id == id && n.area_id == area)
        {
            return None;
        }
        let boss = only(
            self.content
                .bosses
                .iter()
                .filter(|v| v.area_id == area && v.monster.info.actor_sno == who),
        )?;
        let source = BossEncounter::parse(&self.arc.read_sno(boss.encounter_sno).ok()?).ok()?;
        if source.sno_id != boss.encounter_sno
            || source.version != EXPECTED_BOSS_ENCOUNTER_VERSION
            || source.actor_sno != who
            || source.quest_range_sno != boss.quest_range_sno
            || source.world_sno != node.plan.world_sno
            || source.level_area_sno != step.area_hint?
            || self.model.group_of(source.quest_range_sno) != Some(SnoGroup::QuestRange as i32)
        {
            return None;
        }
        let range = QuestRange::parse(&self.arc.read_sno(source.quest_range_sno).ok()?).ok()?;
        if range.sno_id != source.quest_range_sno
            || range.intervals != [[plan.sno, from.id, plan.sno, to.id]]
        {
            return None;
        }
        let mut pos = None;
        for &ms in &self.model.scenes.get(tile.scene_sno)?.marker_sets {
            let set = MarkerSet::parse(&self.arc.read_sno(ms).ok()?).ok()?;
            if set.sno_id != ms {
                return None;
            }
            for m in set.markers.iter().filter(|m| {
                m.marker_type == 0 && m.sno_group == SnoGroup::Actor as i32 && m.sno_id == who
            }) {
                let &(ty, _, tag) = only(m.tags.iter().filter(|t| t.1 == TAG_QUEST_RANGE))?;
                if ty != 2 {
                    return None;
                }
                if tag as i32 != range.sno_id {
                    continue;
                }
                let p = [
                    m.pos[0] + tile.origin[0],
                    m.pos[1] + tile.origin[1],
                    m.pos[2],
                ];
                if !p.into_iter().all(f32::is_finite) || pos.replace(p).is_some() {
                    return None;
                }
            }
        }
        Some((
            StoryActor {
                id,
                actor_sno: who,
                area_id: area.into(),
                pos: Some(pos?),
                label: String::new(),
                role: npc_role::STEP_SPEAKER,
            },
            conv,
        ))
    }

    /// Only a terminal talk flag can reference the already compiled gate of
    /// the immediately following quest. Keep the normal gate for old saves.
    pub(super) fn shared_exit(
        &self,
        prev: &Quest,
        next: &Quest,
        plan: &QuestPlan,
    ) -> Option<(i32, i32, String, i32)> {
        if prev.act != next.act || next.sno != plan.sno {
            return None;
        }
        let order = &self
            .model
            .acts
            .iter()
            .find(|a| a.number == prev.act)?
            .quests;
        if order
            .windows(2)
            .filter(|w| *w == [prev.sno, next.sno])
            .count()
            != 1
        {
            return None;
        }
        let old = quests::decode(self.arc, prev.sno)?;
        let step = only(old.chain().into_iter().filter(|s| {
            s.sets
                .iter()
                .any(|b| old.completions.contains(&b.next_step))
        }))?;
        let key = flag(step)?;
        let name = subject(&step.name, key)?;
        let current = prev.step(step.id)?;
        let [set] = current.sets.as_slice() else {
            return None;
        };
        let [o] = set.objectives.as_slice() else {
            return None;
        };
        if set.next_step != -1
            || o.kind != ObjectiveKind::Trigger
            || o.target != key
            || o.optional
            || o.conversation > 0
            || o.needed != 1
            || o.approximation.is_empty()
            || self.places.triggers.contains_key(&key.to_ascii_lowercase())
        {
            return None;
        }
        let entry = transition(next, plan.first_step, &o.area)?;
        // A script-only skip flag is not a second conversation. Reject a
        // second raw dialogue even if compilation could not place its NPC.
        let raw = only(plan.entries.iter().filter(|b| {
            b.next_step == plan.first_step
                && b.objectives.iter().any(|o| o.kind == ot::CONVERSATION)
        }))?;
        let [start] = raw.objectives.as_slice() else {
            return None;
        };
        if start.kind != ot::CONVERSATION
            || start.group1 != SnoGroup::Conversation as i32
            || start.sno1 != entry.conversation
            || start.id != entry.id
        {
            return None;
        }
        let actor = self.talk_actor(entry.conversation, 13)?;
        if actor_id(self.model, actor) != entry.target
            || !same_speaker(&name, &entry.target, self.model.name(entry.conversation)?)
        {
            return None;
        }
        only(
            self.out
                .npcs
                .iter()
                .filter(|n| n.actor_sno == actor && n.area_id == o.area && n.id == entry.target),
        )?;
        let mut incoming = prev
            .steps
            .iter()
            .flat_map(|s| &s.sets)
            .filter(|b| b.next_step == step.id)
            .peekable();
        incoming.peek()?;
        if incoming.any(|b| {
            let mut required = b.objectives.iter().filter(|g| !g.optional).peekable();
            required.peek().is_none() || required.any(|g| g.area != o.area)
        }) {
            return None;
        }
        Some((step.id, o.id, entry.target.clone(), entry.conversation))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opend3_sim::story::{ObjectiveSet, Step};
    #[test]
    fn revised_conditions_need_exact_names_and_single_terminal_subjects() {
        assert!(revised_key("Guide_Safe_New", "GuideSafe"));
        for k in [
            "Guide_Safe",
            "Guide_Safe_New_Test",
            "Guide_Safer_New",
            "Guide__Safe_New",
        ] {
            assert!(!revised_key(k, "GuideSafe"));
        }
        assert_eq!(
            subject("TalkGuide", "GuideTalkedTo").as_deref(),
            Some("guide")
        );
        assert!(subject("TalkGuide", "GuiderTalkedTo").is_none());
        assert!(subject("TalkGuide", "OtherFlag").is_none());
        assert!(same_speaker("guide", "guide_npc", "Guide_Hello"));
        assert!(!same_speaker("guide", "guide_npc", "Guide2_Hello"));
    }
    #[test]
    fn conditions_with_extra_references_or_alternative_routes_are_not_bare_flags() {
        use crate::model::quests::{ObjectivePlan, ObjectiveSetPlan};
        let goal = ObjectivePlan {
            id: 4,
            kind: ot::CONDITION,
            count: 1,
            group1: -1,
            group2: -1,
            sno1: -1,
            sno2: -1,
            gbid: -1,
            condition_item: -1,
            trigger: "GuideSafe".to_owned(),
            text: String::new(),
        };
        let branch = ObjectiveSetPlan {
            next_step: 2,
            objectives: vec![goal],
        };
        let mut step = StepPlan {
            id: 1,
            name: "TalkGuide".to_owned(),
            title: String::new(),
            area_hint: None,
            sets: vec![branch.clone()],
        };
        assert_eq!(flag(&step), Some("GuideSafe"));
        step.sets[0].objectives[0].condition_item = -2;
        assert!(flag(&step).is_none());
        step.sets[0] = branch.clone();
        step.sets[0].objectives[0].group2 = 1;
        assert!(flag(&step).is_none());
        step.sets = vec![branch.clone(), branch];
        assert!(flag(&step).is_none());
        assert!(only([1, 1].into_iter()).is_none());
    }
    #[test]
    fn cross_quest_talk_must_be_unique_at_the_current_location() {
        let goal = Objective {
            id: 9,
            kind: ObjectiveKind::Talk,
            needed: 1,
            optional: false,
            scene: None,
            sites: Vec::new(),
            area: "cave".into(),
            target: "speaker".into(),
            text: String::new(),
            conversation: 25,
            approximation: String::new(),
        };
        let step = Step {
            id: ENTRY_STEP,
            title: String::new(),
            area: "cave".into(),
            sets: vec![ObjectiveSet {
                next_step: 3,
                objectives: vec![goal],
            }],
        };
        let mut quest = Quest {
            sno: 1,
            id: "next".into(),
            act: 1,
            title: String::new(),
            description: String::new(),
            first_step: ENTRY_STEP,
            steps: vec![step.clone(), Step { id: 3, ..step }],
        };
        assert!(transition(&quest, 3, "cave").is_some());
        assert!(transition(&quest, 3, "town").is_none());
        assert!(transition(&quest, 4, "cave").is_none());
        let alt = quest.steps[0].sets[0].clone();
        quest.steps[0].sets.push(alt);
        assert!(transition(&quest, 3, "cave").is_none());
    }
}
