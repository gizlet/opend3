//! Story content decoded from game data (quests, objectives, conversations) and the generic
//! quest runner that advances it. Nothing here names a quest, NPC or area: every step,
//! objective target and line comes from the packed story.

use crate::items::ItemRarity;
use crate::skills::HeroClass;

/// What an objective asks of the player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjectiveKind {
    /// Talk to `target` (an NPC id); `conversation` plays.
    Talk = 0,
    /// Enter area `target`.
    EnterArea = 1,
    /// Use gizmo `target`.
    Interact = 2,
    /// Kill `target` (a boss or monster archetype id).
    KillActor = 3,
    /// Kill `needed` monsters in area `target`.
    KillCount = 4,
    /// Server-scripted event: completes after the player spends a moment in area `target`.
    Scripted = 5,
}

impl ObjectiveKind {
    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Talk,
            1 => Self::EnterArea,
            2 => Self::Interact,
            3 => Self::KillActor,
            4 => Self::KillCount,
            _ => Self::Scripted,
        }
    }

    /// Objectives the player completes by acting (not by a script firing).
    pub fn is_concrete(self) -> bool {
        self != Self::Scripted
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Objective {
    pub id: i32,
    pub kind: ObjectiveKind,
    pub needed: u32,
    /// Does not gate its set (count `0` in data).
    pub optional: bool,
    pub target: String,
    /// Conversation SNO played by this objective (`-1` none).
    pub conversation: i32,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ObjectiveSet {
    /// Step entered when this set completes (`-1` / unknown id: quest ends).
    pub next_step: i32,
    pub objectives: Vec<Objective>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub id: i32,
    pub title: String,
    /// Area the step plays out in (where its targets are; empty when unknown).
    pub area: String,
    pub sets: Vec<ObjectiveSet>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Quest {
    pub sno: i32,
    pub id: String,
    pub act: u8,
    pub title: String,
    pub description: String,
    pub first_step: i32,
    pub steps: Vec<Step>,
}

impl Quest {
    pub fn step(&self, id: i32) -> Option<&Step> {
        self.steps.iter().find(|s| s.id == id)
    }
}

/// One spoken line with its text and voice variants (`""` = default, else a hero variant
/// key such as `barbm`, or the NPC voice suffix).
#[derive(Clone, Debug, PartialEq)]
pub struct ConvLine {
    pub line_id: i32,
    /// `0` the player, `1` the primary NPC, `2..` alternate NPC slots.
    pub speaker: u8,
    pub texts: Vec<(String, String)>,
    pub voices: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Conversation {
    pub sno: i32,
    pub id: String,
    /// NPC id per speaker slot (`npcs[0]` unused; empty when the slot has no actor).
    pub npcs: Vec<String>,
    pub lines: Vec<ConvLine>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Story {
    /// Quests in play order (acts ascending, each act's quest list order).
    pub quests: Vec<Quest>,
    pub conversations: Vec<Conversation>,
}

impl Story {
    pub fn conversation(&self, sno: i32) -> Option<&Conversation> {
        self.conversations.iter().find(|c| c.sno == sno)
    }
}

/// Hero variant key prefix used by localized line / voice names.
pub fn hero_variant_prefix(class: HeroClass) -> &'static str {
    match class {
        HeroClass::Barbarian => "barb",
        HeroClass::DemonHunter => "dhunter",
        HeroClass::Wizard => "wiz",
        HeroClass::WitchDoctor => "witchdoc",
        HeroClass::Monk => "monk",
        HeroClass::Crusader => "crusader",
        HeroClass::Necromancer => "necromancer",
    }
}

/// Packed heroes use the male rigs.
pub const HERO_GENDER_SUFFIX: &str = "m";

fn pick<'a>(variants: &'a [(String, String)], keys: &[String]) -> Option<&'a str> {
    for k in keys {
        if let Some((_, v)) = variants.iter().find(|(vk, _)| vk == k) {
            return Some(v);
        }
    }
    variants.first().map(|(_, v)| v.as_str())
}

impl ConvLine {
    fn keys(&self, class: HeroClass) -> Vec<String> {
        let p = hero_variant_prefix(class);
        if self.speaker == 0 {
            vec![
                format!("{p}{HERO_GENDER_SUFFIX}"),
                p.to_string(),
                String::new(),
            ]
        } else {
            vec![String::new()]
        }
    }

    pub fn text_for(&self, class: HeroClass) -> &str {
        pick(&self.texts, &self.keys(class)).unwrap_or("")
    }

    pub fn voice_for(&self, class: HeroClass) -> &str {
        if self.speaker == 0 {
            let p = hero_variant_prefix(class);
            let want = format!("{p}{HERO_GENDER_SUFFIX}");
            return self
                .voices
                .iter()
                .find(|(k, _)| *k == want)
                .map_or("", |(_, v)| v.as_str());
        }
        self.voices.first().map_or("", |(_, v)| v.as_str())
    }
}

/// Spoken line ready for the dialogue box.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DialogueLine {
    pub speaker: String,
    pub text: String,
    pub voice_key: String,
}

/// Resolve a conversation's lines for `class`, naming speakers via `npc_name`.
pub fn dialogue_lines<F: Fn(&str) -> String>(
    conv: &Conversation,
    class: HeroClass,
    hero_name: &str,
    npc_name: F,
) -> Vec<DialogueLine> {
    conv.lines
        .iter()
        .filter_map(|l| {
            let text = l.text_for(class).trim();
            if text.is_empty() {
                return None;
            }
            let speaker = if l.speaker == 0 {
                hero_name.to_string()
            } else {
                conv.npcs
                    .get(l.speaker as usize)
                    .filter(|s| !s.is_empty())
                    .map(|id| npc_name(id))
                    .unwrap_or_default()
            };
            Some(DialogueLine {
                speaker,
                text: text.to_string(),
                voice_key: l.voice_for(class).to_string(),
            })
        })
        .collect()
}

/// Seconds a scripted objective waits in its area before firing.
pub const SCRIPTED_DELAY: f32 = 1.5;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QuestEvent {
    StepAdvanced {
        quest_title: String,
        step_title: String,
    },
    QuestCompleted {
        quest_id: String,
        quest_title: String,
        xp: u32,
        gold: u32,
        item_rarity: ItemRarity,
    },
}

/// Something the world should spawn for the active step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpawnRequest {
    /// A boss or unique monster archetype id.
    Actor(String),
    /// `count` regular monsters of the area.
    Wave(u32),
}

/// Progress through the story.
#[derive(Clone, Debug, Default)]
pub struct QuestLog {
    pub story: Story,
    /// Index of the active quest (`story.quests.len()` once everything is done).
    pub quest_idx: usize,
    pub step_id: i32,
    /// Done counts per set, per objective.
    progress: Vec<Vec<u32>>,
    pub completed: Vec<String>,
    pub activated_gizmos: Vec<String>,
    scripted_timer: f32,
    spawned: bool,
    pub lore: Vec<crate::quest::LoreEntry>,
    pub dialogue: Vec<DialogueLine>,
    pub dialogue_idx: usize,
    /// NPC whose talk objective completes when the open dialogue closes.
    pub pending_talk_npc: Option<String>,
}

impl QuestLog {
    pub fn new(story: Story) -> Self {
        let mut q = Self {
            story,
            ..Self::default()
        };
        q.enter_quest(0);
        q
    }

    fn enter_quest(&mut self, idx: usize) {
        self.quest_idx = idx;
        while self.quest_idx < self.story.quests.len()
            && self
                .completed
                .contains(&self.story.quests[self.quest_idx].id)
        {
            self.quest_idx += 1;
        }
        let first = self.active_quest().map(|q| q.first_step);
        match first {
            Some(f) => self.enter_step(f),
            None => self.progress.clear(),
        }
    }

    fn enter_step(&mut self, id: i32) {
        self.step_id = id;
        self.scripted_timer = 0.0;
        self.spawned = false;
        self.progress = self
            .current_step()
            .map(|s| {
                s.sets
                    .iter()
                    .map(|set| vec![0; set.objectives.len()])
                    .collect()
            })
            .unwrap_or_default();
    }

    /// Mark quests done (e.g. from a save) and move to the first unfinished one.
    pub fn restore_completed(&mut self, done: &[String]) {
        self.completed = done.to_vec();
        self.enter_quest(0);
    }

    pub fn is_completed(&self, quest_id: &str) -> bool {
        self.completed.iter().any(|q| q == quest_id)
    }

    pub fn active_quest(&self) -> Option<&Quest> {
        self.story.quests.get(self.quest_idx)
    }

    pub fn current_step(&self) -> Option<&Step> {
        self.active_quest().and_then(|q| q.step(self.step_id))
    }

    /// Sets that can complete the step: those with concrete objectives when any exist,
    /// otherwise the scripted ones.
    fn live_sets(&self) -> Vec<usize> {
        let Some(step) = self.current_step() else {
            return Vec::new();
        };
        let concrete: Vec<usize> = step
            .sets
            .iter()
            .enumerate()
            .filter(|(_, s)| s.objectives.iter().any(|o| o.kind.is_concrete()))
            .map(|(i, _)| i)
            .collect();
        if concrete.is_empty() {
            (0..step.sets.len()).collect()
        } else {
            concrete
        }
    }

    /// Live objectives of the active step with their done counts.
    pub fn objectives(&self) -> Vec<(&Objective, u32)> {
        let Some(step) = self.current_step() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for si in self.live_sets() {
            for (oi, o) in step.sets[si].objectives.iter().enumerate() {
                let done = self.progress.get(si).and_then(|p| p.get(oi)).copied();
                out.push((o, done.unwrap_or(0)));
            }
        }
        out
    }

    /// One-line tracker text: step title plus the first counted objective's progress.
    pub fn step_label(&self) -> String {
        let Some(step) = self.current_step() else {
            return String::new();
        };
        let mut s = step.title.clone();
        if let Some((o, done)) = self
            .objectives()
            .into_iter()
            .find(|(o, _)| !o.optional && o.needed > 1)
        {
            s.push_str(&format!(" ({}/{})", done.min(o.needed), o.needed));
        }
        s
    }

    /// Sum of done counts on the active step (to tell progress from a stall).
    pub fn progress_total(&self) -> u32 {
        self.progress.iter().flatten().sum()
    }

    /// Position of the active step in its quest's step list.
    pub fn step_index(&self) -> usize {
        self.active_quest()
            .and_then(|q| q.steps.iter().position(|s| s.id == self.step_id))
            .unwrap_or(0)
    }

    /// Area the active step plays out in.
    pub fn step_area(&self) -> &str {
        self.current_step().map_or("", |s| s.area.as_str())
    }

    fn wants(&self, kind: ObjectiveKind, target: &str) -> bool {
        self.objectives()
            .iter()
            .any(|(o, done)| o.kind == kind && o.target == target && *done < o.needed.max(1))
    }

    pub fn npc_marker(&self, npc_id: &str) -> Option<char> {
        self.wants(ObjectiveKind::Talk, npc_id).then_some('!')
    }

    pub fn wants_gizmo(&self, gizmo_id: &str) -> bool {
        self.wants(ObjectiveKind::Interact, gizmo_id)
    }

    /// Conversation to play when talking to `npc_id` for the active step.
    pub fn talk_conversation(&self, npc_id: &str) -> Option<i32> {
        self.objectives()
            .into_iter()
            .find(|(o, _)| o.kind == ObjectiveKind::Talk && o.target == npc_id)
            .map(|(o, _)| o.conversation)
            .filter(|&c| c > 0)
    }

    /// First conversation a talk objective of the active step plays.
    pub fn first_talk_conversation(&self) -> Option<i32> {
        self.objectives()
            .into_iter()
            .find(|(o, _)| o.kind == ObjectiveKind::Talk && o.conversation > 0)
            .map(|(o, _)| o.conversation)
    }

    /// Conversation an NPC holds outside of the active step: the first one it leads.
    pub fn idle_conversation(&self, npc_id: &str) -> Option<i32> {
        self.story
            .conversations
            .iter()
            .find(|c| c.npcs.get(1).is_some_and(|n| n == npc_id))
            .map(|c| c.sno)
    }

    /// Spawns the active step needs in `area_id`, handed out once per step.
    pub fn take_spawns(&mut self, area_id: &str) -> Vec<SpawnRequest> {
        let out = self.pending_spawns(area_id);
        if !out.is_empty() {
            self.spawned = true;
        }
        out
    }

    /// What [`Self::take_spawns`] would hand out, without consuming it.
    pub fn pending_spawns(&self, area_id: &str) -> Vec<SpawnRequest> {
        if self.spawned {
            return Vec::new();
        }
        let Some(step) = self.current_step() else {
            return Vec::new();
        };
        if !step.area.is_empty() && step.area != area_id {
            return Vec::new();
        }
        let mut out = Vec::new();
        for (o, done) in self.objectives() {
            if done >= o.needed.max(1) || o.optional {
                continue;
            }
            match o.kind {
                ObjectiveKind::KillActor => out.push(SpawnRequest::Actor(o.target.clone())),
                ObjectiveKind::KillCount => out.push(SpawnRequest::Wave(o.needed - done)),
                _ => {}
            }
        }
        out
    }

    /// Boss id the active step wants killed in `area_id` (without consuming spawns).
    pub fn wants_boss_in_area(&self, area_id: &str) -> Option<&str> {
        let step = self.current_step()?;
        if !step.area.is_empty() && step.area != area_id {
            return None;
        }
        self.objectives()
            .into_iter()
            .find(|(o, d)| o.kind == ObjectiveKind::KillActor && *d < o.needed.max(1))
            .map(|(o, _)| o.target.as_str())
    }

    /// Conversation a scripted objective plays when it fires (none for most).
    pub fn scripted_conversation(&self) -> Option<i32> {
        self.objectives()
            .into_iter()
            .find(|(o, _)| o.kind == ObjectiveKind::Scripted && o.conversation > 0)
            .map(|(o, _)| o.conversation)
    }

    fn bump<F: Fn(&Objective) -> bool>(&mut self, amount: u32, f: F) -> Option<QuestEvent> {
        let live = self.live_sets();
        let mut hit = false;
        if let Some(step) = self.current_step().cloned() {
            for si in live {
                for (oi, o) in step.sets[si].objectives.iter().enumerate() {
                    if f(o) {
                        if let Some(p) = self.progress.get_mut(si).and_then(|p| p.get_mut(oi)) {
                            let cap = o.needed.max(1);
                            if *p < cap {
                                *p = (*p + amount).min(cap);
                                hit = true;
                            }
                        }
                    }
                }
            }
        }
        if hit {
            self.check_step()
        } else {
            None
        }
    }

    fn check_step(&mut self) -> Option<QuestEvent> {
        let step = self.current_step()?.clone();
        let done_set = self.live_sets().into_iter().find(|&si| {
            step.sets[si]
                .objectives
                .iter()
                .enumerate()
                .all(|(oi, o)| o.optional || self.progress[si][oi] >= o.needed.max(1))
        })?;
        let quest = self.active_quest()?.clone();
        let mut next = step.sets[done_set].next_step;
        if quest.step(next).is_none() {
            next = step
                .sets
                .iter()
                .map(|s| s.next_step)
                .find(|&n| quest.step(n).is_some())
                .unwrap_or(-1);
        }
        if let Some(ns) = quest.step(next) {
            let title = ns.title.clone();
            self.enter_step(next);
            Some(QuestEvent::StepAdvanced {
                quest_title: quest.title.clone(),
                step_title: title,
            })
        } else {
            self.completed.push(quest.id.clone());
            let steps = quest.steps.len() as u32;
            let last_of_act = self
                .story
                .quests
                .get(self.quest_idx + 1)
                .is_none_or(|n| n.act != quest.act);
            self.enter_quest(self.quest_idx + 1);
            Some(QuestEvent::QuestCompleted {
                quest_id: quest.id,
                quest_title: quest.title,
                xp: 60 * steps,
                gold: 40 * steps,
                item_rarity: if last_of_act {
                    ItemRarity::Legendary
                } else {
                    ItemRarity::Rare
                },
            })
        }
    }

    pub fn on_talk_npc(&mut self, npc_id: &str) -> Option<QuestEvent> {
        self.bump(1, |o| o.kind == ObjectiveKind::Talk && o.target == npc_id)
    }

    pub fn on_enter_area(&mut self, area_id: &str) -> Option<QuestEvent> {
        self.scripted_timer = 0.0;
        self.bump(1, |o| {
            o.kind == ObjectiveKind::EnterArea && o.target == area_id
        })
    }

    pub fn on_interact_gizmo(&mut self, gizmo_id: &str) -> Option<QuestEvent> {
        if !self.activated_gizmos.iter().any(|g| g == gizmo_id) {
            self.activated_gizmos.push(gizmo_id.to_string());
        }
        self.bump(1, |o| {
            o.kind == ObjectiveKind::Interact && o.target == gizmo_id
        })
    }

    /// `count` monsters died in `area_id`.
    pub fn on_kill_monster(&mut self, area_id: &str, count: u32) -> Option<QuestEvent> {
        if count == 0 {
            return None;
        }
        self.bump(count, |o| {
            o.kind == ObjectiveKind::KillCount && (o.target.is_empty() || o.target == area_id)
        })
    }

    /// A boss or unique monster archetype `actor_id` died.
    pub fn on_defeat_boss(&mut self, actor_id: &str) -> Option<QuestEvent> {
        self.bump(1, |o| {
            o.kind == ObjectiveKind::KillActor && o.target == actor_id
        })
    }

    /// Advance scripted objectives while the hero stands in `area_id`.
    pub fn tick(&mut self, area_id: &str, dt: f32) -> Option<QuestEvent> {
        let step = self.current_step()?;
        if !step.area.is_empty() && step.area != area_id {
            return None;
        }
        let has_scripted = self
            .objectives()
            .iter()
            .any(|(o, d)| o.kind == ObjectiveKind::Scripted && *d < o.needed.max(1));
        if !has_scripted {
            return None;
        }
        self.scripted_timer += dt;
        if self.scripted_timer < SCRIPTED_DELAY {
            return None;
        }
        self.scripted_timer = 0.0;
        self.bump(1, |o| o.kind == ObjectiveKind::Scripted)
    }

    pub fn start_dialogue(
        &mut self,
        lines: Vec<DialogueLine>,
        talk_npc: Option<String>,
    ) -> Option<&str> {
        if lines.is_empty() {
            return None;
        }
        self.dialogue = lines;
        self.dialogue_idx = 0;
        self.pending_talk_npc = talk_npc;
        self.current_dialogue_line()
            .filter(|l| !l.voice_key.is_empty())
            .map(|l| l.voice_key.as_str())
    }

    pub fn current_dialogue_line(&self) -> Option<&DialogueLine> {
        self.dialogue.get(self.dialogue_idx)
    }

    /// Advance to the next line: `(still_open, voice_key)`.
    pub fn advance_dialogue(&mut self) -> (bool, Option<String>) {
        if self.dialogue_idx + 1 < self.dialogue.len() {
            self.dialogue_idx += 1;
            let vk = self
                .current_dialogue_line()
                .filter(|l| !l.voice_key.is_empty())
                .map(|l| l.voice_key.clone());
            (true, vk)
        } else {
            self.close_dialogue();
            (false, None)
        }
    }

    pub fn close_dialogue(&mut self) {
        self.dialogue.clear();
        self.dialogue_idx = 0;
    }

    /// Complete the first live set of the active step (debug / headless tests).
    pub fn force_complete_step(&mut self) -> Option<QuestEvent> {
        let si = *self.live_sets().first()?;
        let step = self.current_step()?.clone();
        for (oi, o) in step.sets[si].objectives.iter().enumerate() {
            self.progress[si][oi] = o.needed.max(1);
        }
        self.check_step()
    }

    pub fn all_done(&self) -> bool {
        self.quest_idx >= self.story.quests.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obj(kind: ObjectiveKind, target: &str, needed: u32) -> Objective {
        Objective {
            id: 0,
            kind,
            needed,
            optional: false,
            target: target.into(),
            conversation: -1,
            text: String::new(),
        }
    }

    fn step(id: i32, area: &str, sets: Vec<(i32, Vec<Objective>)>) -> Step {
        Step {
            id,
            title: format!("step{id}"),
            area: area.into(),
            sets: sets
                .into_iter()
                .map(|(next_step, objectives)| ObjectiveSet {
                    next_step,
                    objectives,
                })
                .collect(),
        }
    }

    fn sample() -> Story {
        Story {
            quests: vec![
                Quest {
                    sno: 1,
                    id: "q1".into(),
                    act: 1,
                    title: "Q1".into(),
                    description: String::new(),
                    first_step: 10,
                    steps: vec![
                        step(
                            10,
                            "town",
                            vec![(11, vec![obj(ObjectiveKind::KillCount, "town", 3)])],
                        ),
                        step(
                            11,
                            "town",
                            vec![
                                (12, vec![obj(ObjectiveKind::Scripted, "", 1)]),
                                (-2, vec![obj(ObjectiveKind::Talk, "npc", 1)]),
                            ],
                        ),
                        step(
                            12,
                            "cave",
                            vec![(13, vec![obj(ObjectiveKind::Scripted, "", 1)])],
                        ),
                        step(
                            13,
                            "cave",
                            vec![(99, vec![obj(ObjectiveKind::KillActor, "boss", 1)])],
                        ),
                    ],
                },
                Quest {
                    sno: 2,
                    id: "q2".into(),
                    act: 1,
                    title: "Q2".into(),
                    description: String::new(),
                    first_step: 1,
                    steps: vec![step(
                        1,
                        "",
                        vec![(-1, vec![obj(ObjectiveKind::EnterArea, "x", 1)])],
                    )],
                },
            ],
            conversations: Vec::new(),
        }
    }

    #[test]
    fn data_quest_chain_runs() {
        let mut log = QuestLog::new(sample());
        assert_eq!(log.take_spawns("town"), vec![SpawnRequest::Wave(3)]);
        assert!(log.on_kill_monster("cave", 3).is_none());
        assert!(log.on_kill_monster("town", 2).is_none());
        assert!(log.on_kill_monster("town", 1).is_some());
        // Concrete talk set wins over the scripted one, and the scripted next id is used.
        assert_eq!(log.npc_marker("npc"), Some('!'));
        assert!(log.tick("town", 5.0).is_none());
        assert!(log.on_talk_npc("npc").is_some());
        assert_eq!(log.step_id, 12);
        assert!(log.tick("town", 5.0).is_none());
        assert!(log.tick("cave", 1.0).is_none());
        assert!(log.tick("cave", 1.0).is_some());
        assert_eq!(log.wants_boss_in_area("cave"), Some("boss"));
        let ev = log.on_defeat_boss("boss").unwrap();
        assert!(matches!(ev, QuestEvent::QuestCompleted { ref quest_id, .. } if quest_id == "q1"));
        assert_eq!(log.active_quest().unwrap().id, "q2");
        assert!(log.on_enter_area("x").is_some());
        assert!(log.all_done());
    }

    #[test]
    fn restore_skips_completed() {
        let mut log = QuestLog::new(sample());
        log.restore_completed(&["q1".into()]);
        assert_eq!(log.active_quest().unwrap().id, "q2");
    }
}
