//! Declarative quest state machine, dialogue playback state, and lore journal for M4.

use crate::items::ItemRarity;
use crate::skills::HeroClass;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DialogueLine {
    pub speaker: String,
    pub text: String,
    pub voice_key: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoreEntry {
    pub id: String,
    pub sno_id: i32,
    pub title: String,
    pub body: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Objective {
    TalkToNpc { npc_id: String },
    EnterArea { area_id: String },
    InteractGizmo { gizmo_id: String },
    KillMonsters { count: u32 },
    DefeatBoss { boss_id: String },
}

#[derive(Clone, Debug)]
pub struct QuestStep {
    pub id: &'static str,
    pub title: &'static str,
    pub hint_area: &'static str,
    pub objective: Objective,
    pub progress: u32,
    pub target: u32,
}

impl QuestStep {
    pub fn progress_label(&self) -> String {
        if self.target > 1 {
            format!(
                "{} ({}/{})",
                self.title,
                self.progress.min(self.target),
                self.target
            )
        } else {
            self.title.to_string()
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct QuestReward {
    pub xp: u32,
    pub gold: u32,
    pub item_rarity: ItemRarity,
}

#[derive(Clone, Debug)]
pub struct ActiveQuest {
    pub id: String,
    pub title: String,
    pub steps: Vec<QuestStep>,
    pub step_idx: usize,
    pub reward: QuestReward,
}

impl ActiveQuest {
    pub fn current_step(&self) -> Option<&QuestStep> {
        self.steps.get(self.step_idx)
    }

    pub fn current_step_mut(&mut self) -> Option<&mut QuestStep> {
        self.steps.get_mut(self.step_idx)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QuestEvent {
    StepAdvanced {
        quest_title: String,
        next_step_id: &'static str,
        next_step_title: &'static str,
        should_spawn_boss: Option<String>,
    },
    QuestCompleted {
        quest_id: String,
        quest_title: String,
        xp: u32,
        gold: u32,
        item_rarity: ItemRarity,
    },
}

#[derive(Clone, Debug)]
pub struct QuestLog {
    pub active: Option<ActiveQuest>,
    pub completed: Vec<String>,
    pub activated_gizmos: Vec<String>,
    pub lore: Vec<LoreEntry>,
    pub dialogue: Vec<DialogueLine>,
    pub dialogue_idx: usize,
    /// Optional NPC id to advance when the current dialogue closes (or immediately on talk).
    pub pending_talk_npc: Option<String>,
}

impl Default for QuestLog {
    fn default() -> Self {
        Self::new()
    }
}

impl QuestLog {
    pub fn new() -> Self {
        Self {
            active: Some(act1_fallen_star()),
            completed: Vec::new(),
            activated_gizmos: Vec::new(),
            lore: Vec::new(),
            dialogue: Vec::new(),
            dialogue_idx: 0,
            pending_talk_npc: None,
        }
    }

    pub fn restore_completed(&mut self, done: &[String]) {
        self.completed = done.to_vec();
        if self.is_completed("q_fallen_star") {
            self.active = None;
        }
    }

    pub fn is_completed(&self, quest_id: &str) -> bool {
        self.completed.iter().any(|q| q == quest_id)
    }

    pub fn current_step(&self) -> Option<&QuestStep> {
        self.active.as_ref().and_then(ActiveQuest::current_step)
    }

    pub fn npc_marker(&self, npc_id: &str) -> Option<char> {
        let step = self.current_step()?;
        if npc_id == "rumford" && step.id == "defend_gate" {
            return Some('!');
        }
        if let Objective::TalkToNpc { npc_id: target } = &step.objective {
            if target == npc_id {
                return Some(if step.id == "turnin_leah" { '?' } else { '!' });
            }
        }
        None
    }

    pub fn wants_gizmo(&self, gizmo_id: &str) -> bool {
        matches!(
            self.current_step().map(|s| &s.objective),
            Some(Objective::InteractGizmo { gizmo_id: g }) if g == gizmo_id
        )
    }

    pub fn wants_boss_in_area(&self, area_id: &str) -> Option<&str> {
        if area_id != "cathedral" {
            return None;
        }
        match self.current_step().map(|s| &s.objective) {
            Some(Objective::DefeatBoss { boss_id }) => Some(boss_id.as_str()),
            _ => None,
        }
    }

    pub fn dialogue_id_for_npc(&self, npc_id: &str) -> &'static str {
        let step_id = self.current_step().map_or("", |s| s.id);
        match (npc_id, step_id) {
            ("rumford", "defend_gate") => "rumford_gate",
            ("rumford", _) => "rumford_open",
            ("leah", "turnin_leah") => "leah_turnin",
            ("leah", _) => "leah_intro",
            ("cain", _) => "cain_intro",
            ("blacksmith", _) => "blacksmith_intro",
            _ => "leah_intro",
        }
    }

    pub fn start_dialogue(
        &mut self,
        lines: Vec<DialogueLine>,
        npc_id: Option<String>,
    ) -> Option<&str> {
        if lines.is_empty() {
            return None;
        }
        self.dialogue = lines;
        self.dialogue_idx = 0;
        self.pending_talk_npc = npc_id;
        self.current_dialogue_line()
            .filter(|l| !l.voice_key.is_empty())
            .map(|l| l.voice_key.as_str())
    }

    pub fn current_dialogue_line(&self) -> Option<&DialogueLine> {
        self.dialogue.get(self.dialogue_idx)
    }

    /// Advance to the next line. Returns `Some(voice_key)` if another line remains, or `None` when closed.
    pub fn advance_dialogue(&mut self) -> (bool, Option<String>) {
        if self.dialogue_idx + 1 < self.dialogue.len() {
            self.dialogue_idx += 1;
            let vk = self
                .current_dialogue_line()
                .filter(|l| !l.voice_key.is_empty())
                .map(|l| l.voice_key.clone());
            (true, vk)
        } else {
            self.dialogue.clear();
            self.dialogue_idx = 0;
            (false, None)
        }
    }

    pub fn close_dialogue(&mut self) {
        self.dialogue.clear();
        self.dialogue_idx = 0;
    }

    pub fn on_talk_npc(&mut self, npc_id: &str) -> Option<QuestEvent> {
        let matched = matches!(
            self.current_step().map(|s| &s.objective),
            Some(Objective::TalkToNpc { npc_id: t }) if t == npc_id
        );
        if matched {
            self.increment_step(1)
        } else {
            None
        }
    }

    pub fn on_enter_area(&mut self, area_id: &str) -> Option<QuestEvent> {
        let matched = matches!(
            self.current_step().map(|s| &s.objective),
            Some(Objective::EnterArea { area_id: t }) if t == area_id
        );
        if matched {
            self.increment_step(1)
        } else {
            None
        }
    }

    pub fn on_interact_gizmo(&mut self, gizmo_id: &str) -> Option<QuestEvent> {
        if !self.activated_gizmos.iter().any(|g| g == gizmo_id) {
            self.activated_gizmos.push(gizmo_id.to_string());
        }
        let matched = matches!(
            self.current_step().map(|s| &s.objective),
            Some(Objective::InteractGizmo { gizmo_id: t }) if t == gizmo_id
        );
        if matched {
            self.increment_step(1)
        } else {
            None
        }
    }

    pub fn on_kill_monster(&mut self, count: u32) -> Option<QuestEvent> {
        if count == 0 {
            return None;
        }
        let matched = matches!(
            self.current_step().map(|s| &s.objective),
            Some(Objective::KillMonsters { .. })
        );
        if matched {
            self.increment_step(count)
        } else {
            None
        }
    }

    pub fn on_defeat_boss(&mut self, boss_id: &str) -> Option<QuestEvent> {
        let matched = matches!(
            self.current_step().map(|s| &s.objective),
            Some(Objective::DefeatBoss { boss_id: t }) if t == boss_id
        );
        if matched {
            self.increment_step(1)
        } else {
            None
        }
    }

    fn increment_step(&mut self, delta: u32) -> Option<QuestEvent> {
        let q = self.active.as_mut()?;
        let step = q.current_step_mut()?;
        step.progress = step.progress.saturating_add(delta);
        if step.progress < step.target {
            return None;
        }
        q.step_idx += 1;
        if let Some(next) = q.steps.get(q.step_idx) {
            let should_spawn_boss = match &next.objective {
                Objective::DefeatBoss { boss_id } => Some(boss_id.clone()),
                _ => None,
            };
            Some(QuestEvent::StepAdvanced {
                quest_title: q.title.clone(),
                next_step_id: next.id,
                next_step_title: next.title,
                should_spawn_boss,
            })
        } else {
            let done = self.active.take()?;
            if !self.completed.iter().any(|c| c == &done.id) {
                self.completed.push(done.id.clone());
            }
            Some(QuestEvent::QuestCompleted {
                quest_id: done.id,
                quest_title: done.title,
                xp: done.reward.xp,
                gold: done.reward.gold,
                item_rarity: done.reward.item_rarity,
            })
        }
    }
}

pub fn filter_dialogue_for_class<'a, F>(
    lines: impl IntoIterator<Item = (&'a str, &'a str, &'a str, &'a str)>,
    class: HeroClass,
    _unused: F,
) -> Vec<DialogueLine>
where
    F: Fn(),
{
    let cid = class.id();
    let mut out = Vec::new();
    for (speaker, filter, text, voice_key) in lines {
        if filter.is_empty() || filter.eq_ignore_ascii_case(cid) {
            out.push(DialogueLine {
                speaker: speaker.to_string(),
                text: text.to_string(),
                voice_key: voice_key.to_string(),
            });
        }
    }
    out
}

pub fn act1_fallen_star() -> ActiveQuest {
    ActiveQuest {
        id: "q_fallen_star".into(),
        title: "陨落之星".into(),
        step_idx: 0,
        reward: QuestReward {
            xp: 420,
            gold: 500,
            item_rarity: ItemRarity::Legendary,
        },
        steps: vec![
            QuestStep {
                id: "defend_gate",
                title: "击退新崔斯特姆镇门外的亡灵",
                hint_area: "新崔斯特姆镇门",
                objective: Objective::KillMonsters { count: 4 },
                progress: 0,
                target: 4,
            },
            QuestStep {
                id: "talk_leah",
                title: "进入新崔斯特姆与莉娅交谈",
                hint_area: "新崔斯特姆",
                objective: Objective::TalkToNpc {
                    npc_id: "leah".into(),
                },
                progress: 0,
                target: 1,
            },
            QuestStep {
                id: "talk_cain",
                title: "前往凯恩的房子寻找凯恩",
                hint_area: "凯恩的房子",
                objective: Objective::TalkToNpc {
                    npc_id: "cain".into(),
                },
                progress: 0,
                target: 1,
            },
            QuestStep {
                id: "activate_seal",
                title: "激活李奥瑞克密道的封印祭坛",
                hint_area: "李奥瑞克的密道",
                objective: Objective::InteractGizmo {
                    gizmo_id: "cath_seal".into(),
                },
                progress: 0,
                target: 1,
            },
            QuestStep {
                id: "kill_undead",
                title: "清除密道中的亡灵",
                hint_area: "李奥瑞克的密道",
                objective: Objective::KillMonsters { count: 6 },
                progress: 0,
                target: 6,
            },
            QuestStep {
                id: "defeat_sk",
                title: "击败骷髅王（三阶段）",
                hint_area: "李奥瑞克的密道",
                objective: Objective::DefeatBoss {
                    boss_id: "skeleton_king".into(),
                },
                progress: 0,
                target: 1,
            },
            QuestStep {
                id: "turnin_leah",
                title: "返回新崔斯特姆向莉娅复命",
                hint_area: "新崔斯特姆",
                objective: Objective::TalkToNpc {
                    npc_id: "leah".into(),
                },
                progress: 0,
                target: 1,
            },
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quest_chain_completes_end_to_end() {
        let mut log = QuestLog::new();
        assert_eq!(log.npc_marker("rumford"), Some('!'));
        assert!(log.on_kill_monster(2).is_none());
        assert!(log.on_kill_monster(2).is_some());
        assert_eq!(log.npc_marker("leah"), Some('!'));
        assert!(log.on_talk_npc("cain").is_none());
        assert!(log.on_talk_npc("leah").is_some());
        assert_eq!(log.npc_marker("cain"), Some('!'));
        assert!(log.on_talk_npc("cain").is_some());
        assert!(log.wants_gizmo("cath_seal"));
        assert!(log.on_interact_gizmo("cath_seal").is_some());
        assert!(log.on_kill_monster(3).is_none());
        let ev = log.on_kill_monster(3).unwrap();
        assert!(matches!(
            ev,
            QuestEvent::StepAdvanced {
                should_spawn_boss: Some(ref b),
                ..
            } if b == "skeleton_king"
        ));
        assert!(log.on_defeat_boss("skeleton_king").is_some());
        assert_eq!(log.npc_marker("leah"), Some('?'));
        let done = log.on_talk_npc("leah").unwrap();
        assert!(matches!(done, QuestEvent::QuestCompleted { gold: 500, .. }));
        assert!(log.is_completed("q_fallen_star"));
    }
}
