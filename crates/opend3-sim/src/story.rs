//! Story content decoded from game data (quests, objectives, conversations) and the generic
//! quest runner that advances it. Nothing here names a quest, NPC or area: every step,
//! objective target and line comes from the packed story.

use std::collections::HashSet;

use crate::items::ItemRarity;
use crate::skills::HeroClass;

/// Reserved representation of the unassigned objective sets. Source step
/// IDs are nonnegative. This gate does not add another step of rewards.
pub const ENTRY_STEP: i32 = -4;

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
    /// No usable event binding. Kept visible, never completed by the clock.
    Scripted = 5,
    /// A pickup keyed by signed GameBalance id.
    CollectItem = 6,
    /// A named event, optionally represented by an interactive world marker.
    Trigger = 7,
    /// Enter the walkable cells of a particular fixed scene within an area.
    EnterScene = 8,
    /// Entry requirement referencing the exact completed quest ID.
    QuestCompleted = 9,
    /// Damage each of the fixed scenery instances in this area.
    DestroyProp = 10,
}

impl ObjectiveKind {
    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Talk,
            1 => Self::EnterArea,
            2 => Self::Interact,
            3 => Self::KillActor,
            4 => Self::KillCount,
            6 => Self::CollectItem,
            7 => Self::Trigger,
            8 => Self::EnterScene,
            9 => Self::QuestCompleted,
            10 => Self::DestroyProp,
            _ => Self::Scripted,
        }
    }

    /// Objectives the player completes by acting (not by a script firing).
    pub fn is_concrete(self) -> bool {
        self != Self::Scripted
    }
}

/// A single fixed tile, identified by its source scene and grid footprint.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneTarget {
    pub sno: i32,
    pub appearance: i32,
    pub origin: [f32; 2],
    pub cells: [u16; 2],
}

impl SceneTarget {
    pub fn valid(self) -> bool {
        self.sno > 0
            && self.appearance > 0
            && self.origin.into_iter().all(f32::is_finite)
            && !self.cells.contains(&0)
    }

    /// Use the same half-open tile coordinates as movement. A shared edge
    /// belongs to one tile only. An overlapping grid is ambiguous.
    pub fn contains(self, nav: &crate::NavWorld, pos: [f32; 3]) -> bool {
        if !self.valid() || !pos.into_iter().all(f32::is_finite) {
            return false;
        }
        let mut tiles = nav
            .tiles
            .iter()
            .filter_map(|tile| Some((tile, tile.square_at(pos[0], pos[1])?)));
        let Some((tile, square)) = tiles.next() else {
            return false;
        };
        [tile.origin_x, tile.origin_y] == self.origin
            && [tile.squares_x, tile.squares_y] == self.cells.map(usize::from)
            && square.is_walkable()
            && square.height.is_finite()
            && tiles.next().is_none()
    }

    pub fn reachable_point(self, nav: &crate::NavWorld, from: [f32; 3]) -> Option<[f32; 3]> {
        let center = std::array::from_fn(|i| {
            self.origin[i] + f32::from(self.cells[i]) * crate::NAV_CELL_SIZE * 0.5
        });
        nav.component(from)
            .ok()?
            .nearest_where(center, |p| self.contains(nav, p))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Objective {
    pub id: i32,
    pub kind: ObjectiveKind,
    pub scene: Option<SceneTarget>,
    /// Exact, area-local monster origins. Empty keeps the ordinary encounter policy.
    pub sites: Vec<[f32; 3]>,
    pub needed: u32,
    /// Does not gate its set (count `0` in data).
    pub optional: bool,
    pub target: String,
    /// Per-objective location. Empty for legacy records without reliable placement.
    pub area: String,
    /// Nonempty when using a substitute action or inferred placement.
    pub approximation: String,
    /// Conversation SNO played by this objective (`-1` none).
    pub conversation: i32,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ObjectiveSet {
    /// Only -1 means a verified quest end. -2 is auxiliary, never an exit.
    pub next_step: i32,
    pub objectives: Vec<Objective>,
}

impl ObjectiveSet {
    fn is_live(&self) -> bool {
        self.next_step != -2 && self.objectives.iter().any(|o| !o.optional)
    }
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

    // A changed catalog may still contain the step but no playable path to it.
    fn reachable_step(&self, id: i32) -> Option<&Step> {
        let mut pending = vec![self.first_step];
        let mut seen = HashSet::new();
        while let Some(next) = pending.pop() {
            if !seen.insert(next) {
                continue;
            }
            let Some(step) = self.step(next) else {
                continue;
            };
            if step.id == id {
                return Some(step);
            }
            for set in &step.sets {
                if set.is_live()
                    && set.next_step != -1
                    && set
                        .objectives
                        .iter()
                        .all(|o| o.optional || (o.kind.is_concrete() && !o.target.is_empty()))
                {
                    pending.push(set.next_step);
                }
            }
        }
        None
    }
}

/// One spoken line. Text keys identify the hero variant (empty = shared).
/// Hero voices identify the rig. NPC voices use `@` plus the exact subtitle
/// key so an older, untagged actor name cannot collide with a class name.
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
    /// Used once at map load to keep fixed breakables out of the static
    /// scenery list. Their visibility follows the current quest checkpoint.
    pub fn is_breakable(&self, area: &str, id: &str) -> bool {
        self.quests
            .iter()
            .flat_map(|q| &q.steps)
            .flat_map(|s| &s.sets)
            .flat_map(|s| &s.objectives)
            .any(|o| o.kind == ObjectiveKind::DestroyProp && o.area == area && o.accepts_gizmo(id))
    }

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

impl ConvLine {
    /// Both sides of a conversation can have class-specific replies. A line
    /// restricted to another class must never fall back to the first string.
    fn subtitle(&self, class: HeroClass) -> Option<&(String, String)> {
        let p = hero_variant_prefix(class);
        let rig = format!("{p}{HERO_GENDER_SUFFIX}");
        for key in [rig.as_str(), p, HERO_GENDER_SUFFIX, ""] {
            if let Some(pair) = self
                .texts
                .iter()
                .find(|(k, v)| k == key && !v.trim().is_empty())
            {
                return Some(pair);
            }
        }
        None
    }

    pub fn text_for(&self, class: HeroClass) -> &str {
        self.subtitle(class).map_or("", |(_, text)| text.as_str())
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
        let Some((key, text)) = self.subtitle(class) else {
            return "";
        };
        self.voices
            .iter()
            .find_map(|(selector, clip)| {
                let matches = match selector.strip_prefix('@') {
                    Some(variant) => variant == key,
                    // Legacy catalogs kept one shared or gender-specific NPC take.
                    // Never pair it with a different class-specific subtitle.
                    None => {
                        key.is_empty()
                            || key == HERO_GENDER_SUFFIX
                            || self.texts.iter().any(|(k, v)| k.is_empty() && v == text)
                    }
                };
                matches.then_some(clip.as_str())
            })
            .unwrap_or("")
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

// Reserved in the existing per-step activation list. Coordinates give each
// instance a stable identity even when a compiler reorders its markers.
const SITE_PREFIX: &str = "@site:";

impl Objective {
    fn site_key(&self, quest: i32, step: i32, pos: [f32; 3]) -> String {
        let [x, y, z] = pos.map(f32::to_bits);
        format!(
            "{SITE_PREFIX}{quest}:{step}:{}:{}:{}:{}:{x:08x}{y:08x}{z:08x}",
            self.id,
            self.area.len(),
            self.area,
            self.target
        )
    }

    pub fn in_area(&self, area: &str) -> bool {
        self.area.is_empty() || self.area == area
    }

    /// Each multi-use objective places distinct instances; repeating the same one
    /// cannot satisfy a second slot. Unnumbered ids remain valid for old catalogs.
    pub fn gizmo_id(&self, index: u32) -> String {
        if self.needed <= 1 || self.area.is_empty() {
            self.target.clone()
        } else {
            format!("{}#{}", self.target, index + 1)
        }
    }

    fn accepts_gizmo(&self, id: &str) -> bool {
        if id.starts_with(SITE_PREFIX)
            || !matches!(
                self.kind,
                ObjectiveKind::Interact
                    | ObjectiveKind::CollectItem
                    | ObjectiveKind::Trigger
                    | ObjectiveKind::DestroyProp
            )
            || self.target.is_empty()
        {
            return false;
        }
        if self.needed <= 1 || self.area.is_empty() {
            return id == self.target;
        }
        id.strip_prefix(self.target.as_str())
            .and_then(|n| n.strip_prefix('#'))
            .filter(|n| !n.starts_with('0') && n.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|n| n.parse::<u32>().ok())
            .is_some_and(|n| n > 0 && n <= self.needed)
    }
}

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

/// An authored spawn carries its identity throughout combat, even after the
/// monster has moved away from its origin. Only the current quest issues one.
#[derive(Clone, Debug, PartialEq)]
pub struct KillSite {
    pub(crate) key: String,
    pub(crate) area: String,
    actor: String,
    pub(crate) pos: [f32; 3],
}

impl KillSite {
    pub fn actor(&self) -> &str {
        &self.actor
    }

    pub fn position(&self) -> [f32; 3] {
        self.pos
    }
}

/// Something the world should spawn for the active step.
#[derive(Clone, Debug, PartialEq)]
pub enum SpawnRequest {
    Site(KillSite),
    /// A boss or unique monster archetype id.
    Actor(String),
    /// `count` regular monsters of the area.
    Wave(u32),
}

/// Only durable progress. The world rebuilds enemies and dialogue on load.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuestCheckpoint {
    pub quest_id: String,
    pub step_id: i32,
    /// (Objective id, done) per set, in catalog order. IDs can repeat across branches.
    pub objectives: Vec<Vec<(i32, u32)>>,
    pub activated_gizmos: Vec<String>,
}

impl QuestCheckpoint {
    fn validated_progress(&self, quest: &Quest) -> Option<Vec<Vec<u32>>> {
        if self.quest_id != quest.id {
            return None;
        }
        let step = quest.reachable_step(self.step_id)?;
        if self.objectives.len() != step.sets.len() {
            return None;
        }
        let mut progress = Vec::new();
        let mut matched = vec![false; self.activated_gizmos.len()];
        for (set, saved) in step.sets.iter().zip(&self.objectives) {
            if saved.len() != set.objectives.len() {
                return None;
            }
            let live = set.is_live();
            let mut counts = Vec::new();
            let mut satisfied = live;
            for (o, &(id, done)) in set.objectives.iter().zip(saved) {
                if id != o.id
                    || done > o.needed.max(1)
                    || (done > 0 && (!live || !o.kind.is_concrete() || o.target.is_empty()))
                {
                    return None;
                }
                satisfied &= o.optional || done == o.needed.max(1);
                counts.push(done);
            }
            // A real event would already have taken a valid exit, including rewards.
            if satisfied && (set.next_step == -1 || quest.step(set.next_step).is_some()) {
                return None;
            }
            // Older packs counted anonymous kills for this same single
            // objective. Retain the step but do not credit unverified objects.
            if live
                && step.sets.len() == 1
                && set.objectives.len() == 1
                && set.objectives[0].kind == ObjectiveKind::DestroyProp
                && self.activated_gizmos.is_empty()
            {
                counts[0] = 0;
            }
            // Older saves carry an aggregate count but cannot identify which
            // sites were cleared. Restart only the corresponding objectives.
            if live
                && !self
                    .activated_gizmos
                    .iter()
                    .any(|id| id.starts_with(SITE_PREFIX))
            {
                for (o, count) in set.objectives.iter().zip(&mut counts) {
                    if !o.sites.is_empty() {
                        *count = 0;
                    }
                }
            }
            if live && !self.match_gizmos(quest.sno, set, &counts, &mut matched) {
                return None;
            }
            progress.push(counts);
        }
        matched.into_iter().all(|m| m).then_some(progress)
    }

    /// When a previously unresolved alternative set becomes concrete, catalog
    /// sorting can permute sets within the same step. Realign saved sets only
    /// when every set has a unique non-empty objective-ID sequence.
    fn align_reordered_sets(&self, quest: &Quest) -> Option<Self> {
        if self.step_id < 0 || self.quest_id != quest.id {
            return None;
        }
        let step = quest.reachable_step(self.step_id)?;
        if step.sets.len() != self.objectives.len() || step.sets.len() < 2 {
            return None;
        }
        let mut target_keys = HashSet::new();
        let mut by_key: std::collections::HashMap<Vec<i32>, &Vec<(i32, u32)>> =
            std::collections::HashMap::new();
        for saved in &self.objectives {
            if saved.is_empty() {
                return None;
            }
            let key: Vec<i32> = saved.iter().map(|&(id, _)| id).collect();
            if by_key.insert(key, saved).is_some() {
                return None;
            }
        }
        let mut reordered = Vec::with_capacity(step.sets.len());
        let mut moved = false;
        for (idx, set) in step.sets.iter().enumerate() {
            let key: Vec<i32> = set.objectives.iter().map(|o| o.id).collect();
            if key.is_empty() || !target_keys.insert(key.clone()) {
                return None;
            }
            let saved = by_key.remove(&key)?;
            if saved != &self.objectives[idx] {
                moved = true;
            }
            reordered.push(saved.clone());
        }
        moved.then(|| Self {
            objectives: reordered,
            ..self.clone()
        })
    }

    /// Old catalogs used one area-wide counter per source group. Repeated
    /// IDs now mean distinct named actor counters. Only migrate the exact
    /// collapsed ID sequence and discard unverifiable kills in that set.
    fn expand_legacy_groups(&self, quest: &Quest) -> Option<Self> {
        if quest.first_step != ENTRY_STEP || self.step_id < 0 || self.quest_id != quest.id {
            return None;
        }
        let step = quest.reachable_step(self.step_id)?;
        if step.sets.len() != self.objectives.len() {
            return None;
        }
        let mut expanded = self.clone();
        let mut changed = false;
        for (set, saved) in step.sets.iter().zip(&mut expanded.objectives) {
            if saved.len() == set.objectives.len() {
                continue;
            }
            if !set.is_live() || saved.len() > set.objectives.len() {
                return None;
            }
            let mut old = saved.iter();
            let mut rebuilt = Vec::new();
            let mut seen = HashSet::new();
            let mut split = false;
            for group in set.objectives.chunk_by(|a, b| a.id == b.id) {
                let &(id, done) = old.next()?;
                if id != group[0].id || !seen.insert(id) {
                    return None;
                }
                if group.len() > 1 {
                    let mut targets = HashSet::new();
                    if group.iter().any(|o| {
                        o.kind != ObjectiveKind::KillActor
                            || o.optional
                            || o.target.is_empty()
                            || !targets.insert(&o.target)
                    }) {
                        return None;
                    }
                    split = true;
                }
                if group[0].kind == ObjectiveKind::KillActor {
                    // The legacy default wave size was five. Without actor
                    // identity even a valid partial count cannot be credited.
                    if done > 5 {
                        return None;
                    }
                    rebuilt.extend(std::iter::repeat_n((id, 0), group.len()));
                } else {
                    rebuilt.push((id, done));
                }
            }
            if !split || old.next().is_some() {
                return None;
            }
            *saved = rebuilt;
            changed = true;
        }
        changed.then_some(expanded)
    }

    // An activation can count once per alternative. Items and triggers also have
    // non-gizmo event sources, but every Interact count needs a matching use.
    fn match_gizmos(
        &self,
        quest: i32,
        set: &ObjectiveSet,
        counts: &[u32],
        matched: &mut [bool],
    ) -> bool {
        let mut remaining = counts.to_vec();
        let mut sites = std::collections::HashMap::new();
        for (i, o) in set.objectives.iter().enumerate() {
            for &pos in &o.sites {
                sites.insert(o.site_key(quest, self.step_id, pos), i);
            }
        }
        let mut seen = HashSet::new();
        for (id, used) in self.activated_gizmos.iter().zip(matched) {
            let first = seen.insert(id);
            if id.starts_with(SITE_PREFIX) {
                if !first {
                    return false;
                }
                if let Some(&i) = sites.get(id) {
                    if remaining[i] == 0 {
                        return false;
                    }
                    remaining[i] -= 1;
                    *used = true;
                }
                continue;
            }
            if let Some((_, count)) = set
                .objectives
                .iter()
                .zip(&mut remaining)
                .filter(|(o, count)| {
                    **count > 0 && (first || o.area.is_empty()) && o.accepts_gizmo(id)
                })
                .min_by_key(|(o, _)| o.kind != ObjectiveKind::Interact)
            {
                *count -= 1;
                *used = true;
            }
        }
        set.objectives.iter().zip(remaining).all(|(o, n)| {
            n == 0
                || (o.sites.is_empty()
                    && !matches!(o.kind, ObjectiveKind::Interact | ObjectiveKind::DestroyProp))
        })
    }
}

/// Progress through the story.
#[derive(Clone, Debug, Default)]
pub struct QuestLog {
    pub story: Story,
    pub rewards: Option<crate::items::QuestRewards>,
    /// Index of the active quest (`story.quests.len()` once everything is done).
    pub quest_idx: usize,
    pub step_id: i32,
    /// Done counts per set, per objective.
    progress: Vec<Vec<u32>>,
    pub completed: Vec<String>,
    pub activated_gizmos: Vec<String>,
    current_area: String,
    spawned: Vec<String>,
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
        self.satisfy_entry(None);
    }

    /// A prerequisite or the dialogue that just closed the preceding quest
    /// may independently select the same first step. Never propagate an event
    /// into an ordinary step, a different target or a partial group.
    fn satisfy_entry(&mut self, talk: Option<(&str, i32)>) {
        if self.step_id != ENTRY_STEP {
            return;
        }
        let Some(quest) = self.active_quest() else {
            return;
        };
        let next = self.current_step().and_then(|s| {
            s.sets.iter().find_map(|set| {
                let [o] = set.objectives.as_slice() else {
                    return None;
                };
                if set.next_step < 0
                    || quest.step(set.next_step).is_none()
                    || o.optional
                    || o.needed != 1
                    || o.target.is_empty()
                {
                    return None;
                }
                let matches = match o.kind {
                    ObjectiveKind::QuestCompleted => self.is_completed(&o.target),
                    ObjectiveKind::Talk => {
                        o.conversation > 0
                            && o.in_area(&self.current_area)
                            && talk == Some((o.target.as_str(), o.conversation))
                    }
                    _ => false,
                };
                matches.then_some(set.next_step)
            })
        });
        if let Some(id) = next {
            self.enter_step(id);
        }
    }

    fn enter_step(&mut self, id: i32) {
        self.step_id = id;
        self.activated_gizmos.clear();
        self.spawned.clear();
        self.pending_talk_npc = None;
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

    pub fn checkpoint(&self) -> Option<QuestCheckpoint> {
        let quest = self.active_quest()?;
        let step = quest.step(self.step_id)?;
        let objectives = step
            .sets
            .iter()
            .zip(&self.progress)
            .map(|(set, counts)| {
                set.objectives
                    .iter()
                    .zip(counts)
                    .map(|(o, &done)| (o.id, done))
                    .collect()
            })
            .collect();
        Some(QuestCheckpoint {
            quest_id: quest.id.clone(),
            step_id: step.id,
            objectives,
            activated_gizmos: self.activated_gizmos.clone(),
        })
    }

    /// Call after `restore_completed` and before `on_enter_area`. A stale checkpoint
    /// leaves the first unfinished quest untouched and never emits a quest event.
    pub fn restore_checkpoint(&mut self, checkpoint: &QuestCheckpoint, area_id: &str) -> bool {
        // restore_completed may already have satisfied an entry prerequisite.
        if checkpoint.step_id == ENTRY_STEP && self.step_id != ENTRY_STEP {
            return false;
        }
        let Some(progress) = self.active_quest().and_then(|quest| {
            checkpoint
                .validated_progress(quest)
                .or_else(|| {
                    checkpoint
                        .align_reordered_sets(quest)?
                        .validated_progress(quest)
                })
                .or_else(|| {
                    checkpoint
                        .expand_legacy_groups(quest)?
                        .validated_progress(quest)
                })
        }) else {
            return false;
        };
        self.enter_step(checkpoint.step_id);
        self.progress = progress;
        self.activated_gizmos
            .clone_from(&checkpoint.activated_gizmos);
        // Restoring the saved map is not another visit. Spawn requests remain fresh.
        self.current_area = area_id.to_owned();
        true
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

    /// Side sets (-2) describe related interactions, not successful exits.
    /// Missing links stay visible and cannot complete the quest.
    fn live_sets(&self) -> Vec<usize> {
        let Some(step) = self.current_step() else {
            return Vec::new();
        };
        step.sets
            .iter()
            .enumerate()
            .filter(|(_, set)| set.is_live())
            .map(|(i, _)| i)
            .collect()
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
        if let Some((o, _)) = self
            .objectives()
            .into_iter()
            .find(|(o, d)| !o.optional && *d < o.needed.max(1))
        {
            if !o.kind.is_concrete() {
                s.insert_str(0, "? ");
            } else if !o.approximation.is_empty() {
                s.insert_str(0, "≈ ");
            }
        }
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
        self.progress
            .iter()
            .flatten()
            .copied()
            .fold(0, u32::saturating_add)
    }

    /// Position of the active step in its quest's step list.
    pub fn step_index(&self) -> usize {
        self.active_quest()
            .and_then(|q| q.steps.iter().position(|s| s.id == self.step_id))
            .unwrap_or(0)
    }

    /// Area the active step plays out in.
    pub fn step_area(&self) -> &str {
        self.objectives()
            .into_iter()
            .find(|(o, d)| !o.optional && *d < o.needed.max(1) && !o.area.is_empty())
            .map_or_else(
                || self.current_step().map_or("", |s| s.area.as_str()),
                |(o, _)| o.area.as_str(),
            )
    }

    fn wants(&self, kind: ObjectiveKind, target: &str) -> bool {
        self.objectives().iter().any(|(o, done)| {
            o.kind == kind
                && o.in_area(&self.current_area)
                && o.target == target
                && *done < o.needed.max(1)
        })
    }

    /// A staged bystander is tied to the active quest, step and map.
    pub fn observing_step(&self, quest: i32, step: i32, area: &str) -> bool {
        !area.is_empty()
            && self.current_area == area
            && self.step_id == step
            && self.active_quest().is_some_and(|q| q.sno == quest)
            && self.current_step().is_some_and(|s| s.area == area)
    }

    pub fn npc_marker(&self, npc_id: &str) -> Option<char> {
        self.wants(ObjectiveKind::Talk, npc_id).then_some('!')
    }

    pub fn wants_destruction(&self, area: &str, id: &str) -> bool {
        self.current_area == area
            && !area.is_empty()
            && !self.activated_gizmos.iter().any(|seen| seen == id)
            && self.current_step().is_some_and(|step| {
                step.sets
                    .iter()
                    .filter(|s| s.is_live())
                    .flat_map(|s| &s.objectives)
                    .any(|o| {
                        o.kind == ObjectiveKind::DestroyProp
                            && !o.optional
                            && o.area == area
                            && o.accepts_gizmo(id)
                    })
            })
    }

    /// A single impact can destroy several props. Stop at the first step
    /// transition so the same swing cannot complete a subsequent step.
    pub fn on_destroyed<'a>(
        &mut self,
        area: &str,
        ids: impl IntoIterator<Item = &'a str>,
    ) -> Option<QuestEvent> {
        for id in ids {
            if !self.wants_destruction(area, id) {
                continue;
            }
            self.activated_gizmos.push(id.to_owned());
            let event = self.bump(1, |o| {
                o.kind == ObjectiveKind::DestroyProp && o.area == area && o.accepts_gizmo(id)
            });
            if event.is_some() {
                return event;
            }
        }
        None
    }

    pub fn wants_gizmo(&self, gizmo_id: &str) -> bool {
        self.objectives().into_iter().any(|(o, d)| {
            o.kind != ObjectiveKind::DestroyProp
                && o.in_area(&self.current_area)
                && o.accepts_gizmo(gizmo_id)
                && d < o.needed.max(1)
                && (o.area.is_empty() || !self.activated_gizmos.iter().any(|id| id == gizmo_id))
        })
    }

    /// Conversation to play when talking to `npc_id` for the active step.
    pub fn talk_conversation(&self, npc_id: &str) -> Option<i32> {
        self.objectives()
            .into_iter()
            .find(|(o, d)| {
                o.kind == ObjectiveKind::Talk
                    && o.in_area(&self.current_area)
                    && o.target == npc_id
                    && *d < o.needed.max(1)
            })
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
            self.spawned.push(area_id.to_owned());
        }
        out
    }

    /// What [`Self::take_spawns`] would hand out, without consuming it.
    pub fn pending_spawns(&self, area_id: &str) -> Vec<SpawnRequest> {
        if area_id.is_empty() || self.spawned.iter().any(|a| a == area_id) {
            return Vec::new();
        }
        let mut out = Vec::new();
        for (o, done) in self.objectives() {
            if done >= o.needed.max(1) || o.optional || !o.in_area(area_id) || o.target.is_empty() {
                continue;
            }
            match o.kind {
                ObjectiveKind::KillActor if !o.sites.is_empty() => {
                    if self.current_area != area_id
                        || o.area != area_id
                        || o.sites.len() != o.needed as usize
                    {
                        continue;
                    }
                    let quest = self.story.quests[self.quest_idx].sno;
                    for &pos in &o.sites {
                        let key = o.site_key(quest, self.step_id, pos);
                        if !self.activated_gizmos.contains(&key) {
                            out.push(SpawnRequest::Site(KillSite {
                                key,
                                pos,
                                actor: o.target.clone(),
                                area: o.area.clone(),
                            }));
                        }
                    }
                }
                ObjectiveKind::KillActor if o.area == area_id || self.step_area() == area_id => {
                    for _ in 0..o.needed.max(1).saturating_sub(done).min(256) {
                        out.push(SpawnRequest::Actor(o.target.clone()));
                    }
                }
                ObjectiveKind::KillCount if o.target == area_id => {
                    out.push(SpawnRequest::Wave(o.needed.max(1) - done))
                }
                _ => {}
            }
        }
        out
    }

    pub fn wants_boss_in_area(&self, area_id: &str) -> Option<&str> {
        self.objectives()
            .into_iter()
            .find(|(o, d)| {
                o.kind == ObjectiveKind::KillActor
                    && o.sites.is_empty()
                    && !o.optional
                    && !o.target.is_empty()
                    && o.in_area(area_id)
                    && (!o.area.is_empty() || self.step_area() == area_id)
                    && *d < o.needed.max(1)
            })
            .map(|(o, _)| o.target.as_str())
    }

    /// Compatibility query for legacy catalogs. Time never fires this conversation.
    pub fn scripted_conversation(&self) -> Option<i32> {
        self.objectives()
            .into_iter()
            .find(|(o, _)| o.kind == ObjectiveKind::Scripted && o.conversation > 0)
            .map(|(o, _)| o.conversation)
    }

    fn bump<F: Fn(&Objective) -> bool>(&mut self, amount: u32, f: F) -> Option<QuestEvent> {
        if amount == 0 {
            return None;
        }
        let mut hit = false;
        let live = self.live_sets();
        let step = self.story.quests.get(self.quest_idx)?.step(self.step_id)?;
        for si in live {
            // An event may count towards alternative branches, but cannot pay
            // for multiple requirements in a single branch (e.g. three waves).
            let mut remaining = amount;
            for optional in [false, true] {
                for (oi, o) in step.sets[si].objectives.iter().enumerate() {
                    if remaining == 0 {
                        break;
                    }
                    if o.optional != optional || o.target.is_empty() || !f(o) {
                        continue;
                    }
                    let p = &mut self.progress[si][oi];
                    let delta = remaining.min(o.needed.max(1).saturating_sub(*p));
                    *p += delta;
                    remaining -= delta;
                    hit |= delta != 0;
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
        let next = step.sets[done_set].next_step;
        if next != -1 && quest.step(next).is_none() {
            return None;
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
            let steps = quest.steps.iter().filter(|s| s.id != ENTRY_STEP).count() as u32;
            let last_of_act = self
                .story
                .quests
                .get(self.quest_idx + 1)
                .is_none_or(|n| n.act != quest.act);
            self.enter_quest(self.quest_idx + 1);
            let rewards = self
                .rewards
                .unwrap_or_else(|| crate::items::default_drop_policy().quest_rewards);
            Some(QuestEvent::QuestCompleted {
                quest_id: quest.id,
                quest_title: quest.title,
                xp: rewards.xp_per_step.saturating_mul(steps),
                gold: rewards.gold_per_step.saturating_mul(steps),
                item_rarity: if last_of_act {
                    rewards.end_of_act
                } else {
                    rewards.quest
                },
            })
        }
    }

    pub fn on_talk_npc(&mut self, npc_id: &str) -> Option<QuestEvent> {
        let area = self.current_area.clone();
        let conv = self.talk_conversation(npc_id);
        let event = self.bump(1, |o| {
            o.kind == ObjectiveKind::Talk
                && o.in_area(&area)
                && o.target == npc_id
                && (o.conversation <= 0 || Some(o.conversation) == conv)
        });
        if matches!(event, Some(QuestEvent::QuestCompleted { .. })) {
            self.satisfy_entry(conv.map(|id| (npc_id, id)));
        }
        event
    }

    /// A forced reload can replace the simulation without moving to a new
    /// area. Rebuild outstanding enemies without replaying an arrival event.
    pub fn on_world_rebuilt(&mut self, area: &str) -> Option<QuestEvent> {
        self.spawned.clear();
        self.on_enter_area(area)
    }

    pub fn on_enter_area(&mut self, area_id: &str) -> Option<QuestEvent> {
        if area_id.is_empty() || area_id == self.current_area {
            return None;
        }
        self.current_area = area_id.to_string();
        // A new map rebuilds the active enemies. Request only the outstanding counts.
        self.spawned.clear();
        self.bump(1, |o| {
            o.kind == ObjectiveKind::EnterArea && o.target == area_id
        })
    }

    /// Check the actual navigation cell. An area transition, a named trigger
    /// and manual interaction cannot satisfy this kind of objective.
    pub fn on_scene_position(
        &mut self,
        area: &str,
        nav: &crate::NavWorld,
        pos: [f32; 3],
    ) -> Option<QuestEvent> {
        if area != self.current_area || self.current_dialogue_line().is_some() {
            return None;
        }
        let matches = |o: &Objective| {
            o.kind == ObjectiveKind::EnterScene
                && o.area == area
                && o.needed == 1
                && o.scene.is_some_and(|s| s.contains(nav, pos))
        };
        // Do not allocate the event runner's live-set list on ordinary frames.
        if !self
            .current_step()?
            .sets
            .iter()
            .filter(|s| s.is_live())
            .flat_map(|s| &s.objectives)
            .any(matches)
        {
            return None;
        }
        self.bump(1, matches)
    }

    pub fn on_interact_gizmo(&mut self, gizmo_id: &str) -> Option<QuestEvent> {
        if !self.wants_gizmo(gizmo_id) {
            return None;
        }
        self.activated_gizmos.push(gizmo_id.to_owned());
        let area = self.current_area.clone();
        self.bump(1, |o| {
            o.kind != ObjectiveKind::DestroyProp && o.in_area(&area) && o.accepts_gizmo(gizmo_id)
        })
    }

    /// Inventory pickups and interactive quest items share the same signed GBID.
    pub fn on_quest_item(&mut self, gbid: i32, count: u32) -> Option<QuestEvent> {
        if gbid == -1 {
            return None;
        }
        let target = format!("item:{gbid}");
        let area = self.current_area.clone();
        self.bump(count, |o| {
            o.kind == ObjectiveKind::CollectItem && o.in_area(&area) && o.target == target
        })
    }

    pub fn wants_trigger(&self, name: &str) -> bool {
        self.wants(ObjectiveKind::Trigger, name)
    }

    pub fn on_trigger(&mut self, name: &str) -> Option<QuestEvent> {
        let area = self.current_area.clone();
        self.bump(1, |o| {
            o.kind == ObjectiveKind::Trigger && o.in_area(&area) && o.target == name
        })
    }

    /// Only a combat death from this step and area may clear an authored site.
    /// A stale event must not add an activation or fall through to area kills.
    pub fn on_site_defeat(
        &mut self,
        area: &str,
        actor: &str,
        death: &crate::combat::SiteDeath,
    ) -> Option<QuestEvent> {
        if self.current_area != area
            || !self.spawned.iter().any(|id| id == area)
            || self.activated_gizmos.contains(&death.key)
        {
            return None;
        }
        let quest = self.active_quest()?.sno;
        let step = self.step_id;
        let matches = |o: &Objective| {
            o.kind == ObjectiveKind::KillActor
                && !o.optional
                && o.area == area
                && o.target == actor
                && o.sites
                    .iter()
                    .any(|&pos| o.site_key(quest, step, pos) == death.key)
        };
        if !self
            .objectives()
            .iter()
            .any(|(o, done)| *done < o.needed && matches(o))
        {
            return None;
        }
        self.activated_gizmos.push(death.key.clone());
        self.bump(1, matches)
    }

    /// Resolve all deaths against the step that was active during the combat tick.
    /// A named death consumed by a specific objective cannot count a second time.
    pub fn on_defeats<'a>(
        &mut self,
        area: &str,
        count: u32,
        ids: impl Iterator<Item = &'a str>,
    ) -> Option<QuestEvent> {
        if area != self.current_area || count == 0 {
            return None;
        }
        let mut other = count;
        for id in ids.take(count as usize) {
            let before = self.progress_total();
            if let Some(ev) = self.on_defeat_boss(id) {
                return Some(ev);
            }
            if self.progress_total() != before {
                other -= 1;
            }
        }
        if other > 0 {
            self.on_kill_monster(area, other)
        } else {
            None
        }
    }

    pub fn on_kill_monster(&mut self, area_id: &str, count: u32) -> Option<QuestEvent> {
        let spawned = self.current_area == area_id && self.spawned.iter().any(|a| a == area_id);
        self.bump(count, |o| {
            o.kind == ObjectiveKind::KillCount
                && o.target == area_id
                && o.in_area(area_id)
                && (o.area.is_empty() || spawned)
        })
    }

    /// Only the named death event can satisfy a boss or unique actor objective.
    pub fn on_defeat_boss(&mut self, actor_id: &str) -> Option<QuestEvent> {
        let area = self.current_area.clone();
        self.bump(1, |o| {
            o.kind == ObjectiveKind::KillActor
                && o.sites.is_empty()
                && o.in_area(&area)
                && o.target == actor_id
        })
    }

    /// Retained for the world update loop. Elapsed time is never evidence of an event.
    pub fn tick(&mut self, _area_id: &str, _dt: f32) -> Option<QuestEvent> {
        None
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
            scene: None,
            sites: Vec::new(),
            needed,
            optional: false,
            target: target.into(),
            area: String::new(),
            approximation: String::new(),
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

    #[test]
    fn scene_entry_requires_the_unique_walkable_tile_in_the_correct_area() {
        use opend3_formats::scene::{NavGridSquare, NAV_FLAG_ALLOW_WALK};
        let mut nav = crate::NavWorld::default();
        for x in [0., 5., 10.] {
            nav.push_tile(crate::NavTile {
                origin_x: x,
                origin_y: 0.,
                squares_x: 2,
                squares_y: 1,
                squares: [
                    NAV_FLAG_ALLOW_WALK,
                    if x == 5. { 0 } else { NAV_FLAG_ALLOW_WALK },
                ]
                .map(|flags| NavGridSquare { flags, height: 0. })
                .to_vec(),
            });
        }
        let scene = SceneTarget {
            sno: 55,
            appearance: 77,
            origin: [5., 0.],
            cells: [2, 1],
        };
        let mut requirement = obj(ObjectiveKind::EnterScene, "scene:55", 1);
        requirement.area = "town".into();
        requirement.scene = Some(scene);
        let mut log = one_step(vec![requirement], -1);
        assert!(log.on_enter_area("town").is_none());
        assert!(log.on_trigger("scene:55").is_none());
        assert!(log.on_interact_gizmo("scene:55").is_none());
        assert!(log.on_scene_position("other", &nav, [5., 1., 0.]).is_none());
        for x in [4.99, 7.5, 10., f32::NAN] {
            assert!(log.on_scene_position("town", &nav, [x, 1., 0.]).is_none());
        }
        assert!(scene.reachable_point(&nav, [11., 1., 0.]).is_none());
        assert!(scene.reachable_point(&nav, [1., 1., 0.]).is_some());
        nav.push_tile(nav.tiles[1].clone());
        assert!(!scene.contains(&nav, [5., 1., 0.]));
        nav.tiles.pop();
        assert!(log.on_scene_position("town", &nav, [5., 1., 0.]).is_some());
        assert!(log.all_done());
        assert!(log.on_scene_position("town", &nav, [5., 1., 0.]).is_none());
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
                                (12, vec![obj(ObjectiveKind::Talk, "npc", 1)]),
                            ],
                        ),
                        step(
                            12,
                            "cave",
                            vec![(13, vec![obj(ObjectiveKind::Trigger, "open", 1)])],
                        ),
                        step(
                            13,
                            "cave",
                            vec![(-1, vec![obj(ObjectiveKind::KillActor, "boss", 1)])],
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
    fn entry_dialogue_crosses_only_an_exact_handoff_and_never_adds_rewards() {
        fn dialogue(id: i32) -> Objective {
            let mut o = obj(ObjectiveKind::Talk, "guide", 1);
            o.area = "camp".into();
            o.conversation = id;
            o
        }
        for (id, same_area, shared) in [(17, true, true), (18, true, false), (17, false, false)] {
            let mut story = sample();
            story.quests[0].steps = vec![step(10, "camp", vec![(-1, vec![dialogue(17)])])];
            let mut intro = dialogue(id);
            if !same_area {
                intro.area = "port".into();
            }
            story.quests[1].first_step = ENTRY_STEP;
            story.quests[1]
                .steps
                .insert(0, step(ENTRY_STEP, "camp", vec![(1, vec![intro])]));
            let mut log = QuestLog::new(story.clone());
            assert!(log.on_enter_area("camp").is_none());
            assert!(matches!(
                log.on_talk_npc("guide"),
                Some(QuestEvent::QuestCompleted { .. })
            ));
            assert_eq!(log.step_id, if shared { 1 } else { ENTRY_STEP });
            assert_eq!(log.completed, ["q1"]);
            if !shared {
                let checkpoint = log.checkpoint().unwrap();
                let mut reload = QuestLog::new(story);
                reload.restore_completed(&log.completed);
                assert!(reload.restore_checkpoint(&checkpoint, "camp"));
                if !same_area {
                    assert!(reload.on_talk_npc("guide").is_none());
                    reload.on_enter_area("port");
                }
                assert!(matches!(
                    reload.on_talk_npc("guide"),
                    Some(QuestEvent::StepAdvanced { .. })
                ));
                log = reload;
            }
            assert_eq!(log.step_id, 1);
            let payout = crate::items::default_drop_policy().quest_rewards;
            assert!(
                matches!(log.on_enter_area("x"),Some(QuestEvent::QuestCompleted{xp,gold,..}) if xp==payout.xp_per_step && gold==payout.gold_per_step)
            );
            assert!(log.all_done());
        }
    }

    #[test]
    fn localized_lines_require_an_applicable_subtitle_and_matching_voice() {
        let mut line = ConvLine {
            line_id: 10,
            speaker: 0,
            texts: vec![
                ("monkf".into(), "other rig".into()),
                ("monk".into(), "class".into()),
            ],
            voices: vec![("monkm".into(), "player".into())],
        };
        let monk = HeroClass::Monk;
        let wizard = HeroClass::Wizard;
        assert_eq!(line.text_for(wizard), "");
        assert_eq!(line.voice_for(wizard), "");
        assert_eq!(line.text_for(monk), "class");
        assert_eq!(line.voice_for(monk), "player");
        line.speaker = 1;
        line.texts.push(("".into(), "shared".into()));
        line.voices = vec![
            ("@".into(), "default".into()),
            ("@monk".into(), "reply".into()),
        ];
        assert_eq!(line.text_for(monk), "class");
        assert_eq!(line.voice_for(monk), "reply");
        assert_eq!(line.voice_for(wizard), "default");
        line.voices = vec![("guard".into(), "legacy".into())];
        assert_eq!(line.voice_for(monk), "");
        assert_eq!(line.voice_for(wizard), "legacy");
        line.texts = vec![("f".into(), "other".into()), ("m".into(), "matched".into())];
        line.voices = vec![("@m".into(), "matched-clip".into())];
        assert_eq!(line.text_for(wizard), "matched");
        assert_eq!(line.voice_for(wizard), "matched-clip");
        line.texts.pop();
        let conversation = Conversation {
            sno: 1,
            id: "example".into(),
            npcs: vec![],
            lines: vec![line],
        };
        assert!(dialogue_lines(&conversation, wizard, "hero", str::to_owned).is_empty());
    }

    #[test]
    fn entry_checks_predecessor_and_keeps_legacy_regular_checkpoints() {
        let mut data = sample();
        let mut old = QuestLog::new(data.clone());
        old.restore_completed(&["q1".into()]);
        let regular = old.checkpoint().unwrap();
        let gate = obj(ObjectiveKind::QuestCompleted, "q1", 1);
        data.quests[1].first_step = ENTRY_STEP;
        data.quests[1]
            .steps
            .insert(0, step(ENTRY_STEP, "", vec![(1, vec![gate])]));
        let mut log = QuestLog::new(data.clone());
        log.restore_completed(&["q1".into()]);
        assert_eq!(log.step_id, 1);
        assert!(log.restore_checkpoint(&regular, "town"));
        data.quests.remove(0);
        let mut missing = QuestLog::new(data.clone());
        assert_eq!(missing.step_id, ENTRY_STEP);
        assert!(missing.on_enter_area("x").is_none());
        assert!(missing.on_trigger("q1").is_none());
        let stale = missing.checkpoint().unwrap();
        assert!(!log.restore_checkpoint(&stale, "town"));
        assert_eq!(log.checkpoint(), Some(regular));
        data.quests[0].steps[0].sets[0]
            .objectives
            .push(obj(ObjectiveKind::Talk, "guide", 1));
        let mut partial = QuestLog::new(data);
        partial.restore_completed(&["q1".into()]);
        assert_eq!(partial.step_id, ENTRY_STEP);
    }

    #[test]
    fn legacy_group_migration_restores_the_step_without_crediting_area_kills() {
        let mut data = sample();
        let quest = &mut data.quests[0];
        quest.first_step = ENTRY_STEP;
        quest.steps.insert(
            0,
            step(
                ENTRY_STEP,
                "town",
                vec![(10, vec![obj(ObjectiveKind::Talk, "guide", 1)])],
            ),
        );
        let mut lever = obj(ObjectiveKind::Interact, "lever", 1);
        lever.id = 8;
        let mut first = obj(ObjectiveKind::KillActor, "guard", 3);
        first.id = 6;
        first.area = "town".into();
        let other = Objective {
            target: "archer".into(),
            needed: 1,
            ..first.clone()
        };
        quest.steps[1] = step(10, "town", vec![(11, vec![first, other, lever])]);
        let mut log = QuestLog::new(data);
        let mut legacy = QuestCheckpoint {
            quest_id: "q1".into(),
            step_id: 10,
            objectives: vec![vec![(6, 2), (8, 1)]],
            activated_gizmos: vec!["lever".into()],
        };
        assert!(log.restore_checkpoint(&legacy, "town"));
        assert_eq!(log.step_id, 10);
        assert_eq!(
            log.checkpoint().unwrap().objectives,
            [vec![(6, 0), (6, 0), (8, 1)]]
        );
        assert_eq!(log.take_spawns("town").len(), 4);
        for bad in [
            vec![(6, 6), (8, 1)],
            vec![(6, 2)],
            vec![(8, 1), (6, 1)],
            vec![(7, 2), (8, 1)],
        ] {
            legacy.objectives[0] = bad;
            assert!(!log.restore_checkpoint(&legacy, "town"));
        }
        assert!(log
            .on_defeats("town", 2, ["guard", "guard"].into_iter())
            .is_none());
        let partial = log.checkpoint().unwrap();
        assert!(log.restore_checkpoint(&partial, "town"));
        assert_eq!(log.take_spawns("town").len(), 2);
        assert!(log
            .on_defeats("town", 2, ["guard", "archer"].into_iter())
            .is_some());
        assert_eq!(log.step_id, 11);
    }

    #[test]
    fn reordered_sets_migrate_only_when_objective_sequences_are_unique() {
        let mut data = sample();
        let mut trig = obj(ObjectiveKind::Trigger, "cave_trig", 1);
        trig.id = 12;
        let mut wave = obj(ObjectiveKind::KillCount, "town", 5);
        wave.id = 20;
        data.quests[0].steps[0] = step(10, "cave", vec![(11, vec![trig]), (11, vec![wave])]);
        let mut log = QuestLog::new(data.clone());
        let swapped = QuestCheckpoint {
            quest_id: "q1".into(),
            step_id: 10,
            objectives: vec![vec![(20, 2)], vec![(12, 0)]],
            activated_gizmos: vec![],
        };
        assert!(log.restore_checkpoint(&swapped, "cave"));
        assert_eq!(
            log.checkpoint().unwrap().objectives,
            [vec![(12, 0)], vec![(20, 2)]]
        );
        // Satisfied alternative set is still rejected after realignment.
        let satisfied = QuestCheckpoint {
            objectives: vec![vec![(20, 5)], vec![(12, 0)]],
            ..swapped.clone()
        };
        assert!(!log.restore_checkpoint(&satisfied, "cave"));
        // Duplicate set ID sequences are ambiguous and rejected on reorder.
        let mut extra = obj(ObjectiveKind::Trigger, "other_trig", 1);
        extra.id = 12;
        data.quests[0].steps[0].sets.push(ObjectiveSet {
            next_step: 11,
            objectives: vec![extra],
        });
        let mut dup_log = QuestLog::new(data);
        let dup_ck = QuestCheckpoint {
            objectives: vec![vec![(20, 0)], vec![(12, 0)], vec![(12, 0)]],
            ..swapped
        };
        assert!(!dup_log.restore_checkpoint(&dup_ck, "cave"));
    }

    #[test]
    fn combat_tick_does_not_credit_future_objectives() {
        let mut data = sample();
        data.quests[0].steps[1] = step(
            11,
            "town",
            vec![(-1, vec![obj(ObjectiveKind::KillActor, "target", 1)])],
        );
        let mut log = QuestLog::new(data);
        log.on_enter_area("town");
        log.take_spawns("town");
        assert!(matches!(
            log.on_defeats("town", 3, ["target"].into_iter()),
            Some(QuestEvent::StepAdvanced { .. })
        ));
        assert_eq!(log.progress_total(), 0);
        assert!(log.on_defeats("cave", 1, ["target"].into_iter()).is_none());
        assert!(matches!(
            log.on_defeats("town", 1, ["target"].into_iter()),
            Some(QuestEvent::QuestCompleted { .. })
        ));
    }

    #[test]
    fn data_quest_chain_runs() {
        let mut log = QuestLog::new(sample());
        assert_eq!(log.take_spawns("town"), vec![SpawnRequest::Wave(3)]);
        assert!(log.on_kill_monster("cave", 3).is_none());
        assert!(log.on_kill_monster("town", 2).is_none());
        assert!(log.on_kill_monster("town", 1).is_some());
        // Only the concrete alternative can actually fire.
        assert_eq!(log.npc_marker("npc"), Some('!'));
        assert!(log.tick("town", 5.0).is_none());
        assert!(log.on_talk_npc("npc").is_some());
        assert_eq!(log.step_id, 12);
        assert!(log.tick("town", 5.0).is_none());
        assert!(log.tick("cave", 1.0).is_none());
        assert!(log.tick("cave", 3600.0).is_none());
        assert!(log.on_trigger("wrong").is_none());
        assert!(log.on_trigger("open").is_some());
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

    fn one_step(os: Vec<Objective>, next: i32) -> QuestLog {
        let mut story = sample();
        story.quests.truncate(1);
        story.quests[0].steps = vec![step(10, "town", vec![(next, os)])];
        QuestLog::new(story)
    }

    #[test]
    fn site_deaths_are_scoped_and_restore_the_exact_outstanding_positions() {
        use crate::combat::SiteDeath;
        let mut group = obj(ObjectiveKind::KillActor, "guard", 7);
        group.area = "town".into();
        group.sites = (1..=7).map(|n| [n as f32 * 5., 2., 0.]).collect();
        let mut other = obj(ObjectiveKind::KillActor, "archer", 1);
        other.area = group.area.clone();
        other.sites = vec![[50., 2., 0.]];
        let mut log = one_step(vec![group, other], -1);
        assert!(log.take_spawns("town").is_empty());
        log.on_enter_area("town");
        assert!(log.take_spawns("other").is_empty());
        let requests = log.pending_spawns("town");
        assert_eq!(requests.len(), 8);
        assert!(log.wants_boss_in_area("town").is_none());
        let death = |i: usize| {
            let SpawnRequest::Site(s) = &requests[i] else {
                panic!()
            };
            SiteDeath {
                monster_id: i as u32 + 1,
                kind_idx: usize::from(i == 7),
                key: s.key.clone(),
            }
        };
        log.on_site_defeat("town", "guard", &death(0));
        assert_eq!(log.take_spawns("town"), requests);
        assert!(log.take_spawns("town").is_empty());
        log.on_defeat_boss("guard");
        log.on_defeats("town", 2, ["archer", "guard"].into_iter());
        log.on_site_defeat("other", "guard", &death(0));
        log.on_site_defeat("town", "archer", &death(0));
        log.on_interact_gizmo(&death(0).key);
        assert_eq!(log.progress_total(), 0);
        for i in [6, 1, 6] {
            log.on_site_defeat("town", "guard", &death(i));
        }
        log.on_site_defeat("town", "archer", &death(7));
        assert_eq!(log.progress_total(), 3);
        let saved = log.checkpoint().unwrap();
        let expected: Vec<_> = [0, 2, 3, 4, 5].map(|i| requests[i].clone()).to_vec();
        log.on_enter_area("away");
        assert!(log.take_spawns("town").is_empty());
        log.on_enter_area("town");
        assert_eq!(log.take_spawns("town"), expected);
        log.on_enter_area("town");
        assert!(log.take_spawns("town").is_empty());
        log.on_world_rebuilt("town");
        assert_eq!(log.take_spawns("town"), expected);
        let mut resumed = QuestLog::new(log.story.clone());
        for edit in [0, 1, 2] {
            let mut bad = saved.clone();
            match edit {
                0 => bad.activated_gizmos[0] = bad.activated_gizmos[1].clone(),
                1 => bad.activated_gizmos[0].push('x'),
                _ => bad.objectives[0][0].1 = 3,
            }
            assert!(!resumed.restore_checkpoint(&bad, "town"));
        }
        let mut legacy = saved.clone();
        legacy.activated_gizmos.clear();
        assert!(resumed.restore_checkpoint(&legacy, "town"));
        assert_eq!(resumed.progress_total(), 0);
        assert!(resumed.restore_checkpoint(&saved, "town"));
        assert_eq!(resumed.take_spawns("town"), expected);
        for i in [5, 2, 1, 3, 4] {
            assert!(resumed.on_site_defeat("town", "guard", &death(i)).is_none());
        }
        assert_eq!(resumed.progress_total(), 7);
        assert!(matches!(
            resumed.on_site_defeat("town", "guard", &death(0)),
            Some(QuestEvent::QuestCompleted { .. })
        ));
    }

    #[test]
    fn destruction_is_scoped_per_instance_and_preserved_on_resume() {
        let mut o = obj(ObjectiveKind::DestroyProp, "pile", 3);
        o.area = "town".into();
        let mut log = one_step(vec![o], -1);
        log.on_enter_area("town");
        assert!(log.story.is_breakable("town", "pile#3"));
        assert!(log.pending_spawns("town").is_empty());
        assert!(!log.wants_gizmo("pile#1"));
        assert!(log.on_interact_gizmo("pile#1").is_none());
        assert!(log.on_kill_monster("town", 3).is_none());
        assert!(log.on_destroyed("other", ["pile#1"]).is_none());
        assert!(log
            .on_destroyed("town", ["pile#0", "pile#4", "pile#01", "pile#2", "pile#2"])
            .is_none());
        assert_eq!(log.progress_total(), 1);
        let saved = log.checkpoint().unwrap();
        let mut resumed = QuestLog::new(log.story.clone());
        assert!(resumed.restore_checkpoint(&saved, "town"));
        assert!(!resumed.wants_destruction("town", "pile#2"));
        assert!(resumed.wants_destruction("town", "pile#1"));
        assert!(resumed.on_destroyed("town", ["pile#3", "pile#1"]).is_some());
        assert!(resumed.all_done());
        let mut anonymous = saved.clone();
        anonymous.activated_gizmos.clear();
        let mut legacy = QuestLog::new(log.story);
        assert!(legacy.restore_checkpoint(&anonymous, "town"));
        assert_eq!(legacy.progress_total(), 0);
        let mut bad = saved;
        bad.activated_gizmos.push("pile#2".into());
        assert!(!legacy.restore_checkpoint(&bad, "town"));
    }

    #[test]
    fn resume_rebuilds_outstanding_spawns_without_repeating_entry_or_gizmos() {
        let mut story = sample();
        let mut objectives = vec![
            obj(ObjectiveKind::EnterArea, "cave", 2),
            obj(ObjectiveKind::KillCount, "cave", 3),
            obj(ObjectiveKind::KillActor, "giant", 2),
            obj(ObjectiveKind::Interact, "lever", 2),
        ];
        for (i, o) in objectives.iter_mut().enumerate() {
            o.id = i as i32;
            o.area = "cave".into();
        }
        story.quests[0].steps[1] = step(11, "cave", vec![(12, objectives)]);
        let mut log = QuestLog::new(story.clone());
        log.on_enter_area("town");
        log.on_kill_monster("town", 3);
        log.on_enter_area("cave");
        log.take_spawns("cave");
        log.on_kill_monster("cave", 2);
        log.on_defeat_boss("giant");
        log.on_interact_gizmo("lever#2");
        let saved = log.checkpoint().unwrap();
        assert_eq!(saved.step_id, 11);

        let mut resumed = QuestLog::new(story);
        resumed.restore_completed(&log.completed);
        assert!(resumed.restore_checkpoint(&saved, "cave"));
        assert!(resumed.on_enter_area("cave").is_none());
        assert!(!resumed.wants_gizmo("lever#2"));
        resumed.on_interact_gizmo("lever#2");
        resumed.on_kill_monster("cave", 1);
        assert_eq!(resumed.checkpoint().as_ref(), Some(&saved));
        assert_eq!(
            resumed.take_spawns("cave"),
            [SpawnRequest::Wave(1), SpawnRequest::Actor("giant".into())]
        );
        assert!(resumed.take_spawns("cave").is_empty());
        resumed.on_kill_monster("cave", 1);
        resumed.on_defeat_boss("giant");
        resumed.on_interact_gizmo("lever#1");
        assert_eq!(resumed.step_id, 11);
        resumed.on_enter_area("town");
        assert!(matches!(
            resumed.on_enter_area("cave"),
            Some(QuestEvent::StepAdvanced { .. })
        ));
        assert_eq!(resumed.step_id, 12);
    }

    #[test]
    fn stale_or_impossible_checkpoint_is_rejected_atomically() {
        let mut lever = obj(ObjectiveKind::Interact, "lever", 3);
        lever.area = "town".into();
        let mut log = one_step(vec![lever, obj(ObjectiveKind::Scripted, "wait", 1)], -1);
        log.on_enter_area("town");
        log.on_interact_gizmo("lever#1");
        let saved = log.checkpoint().unwrap();
        let mut reject = |change: fn(&mut QuestCheckpoint)| {
            let mut bad = saved.clone();
            change(&mut bad);
            assert!(!log.restore_checkpoint(&bad, "elsewhere"));
            assert_eq!(log.checkpoint().as_ref(), Some(&saved));
            assert!(log.wants_gizmo("lever#2"));
        };
        reject(|c| c.quest_id = "q2".into());
        reject(|c| c.step_id = 99);
        reject(|c| c.objectives.clear());
        reject(|c| c.objectives[0].push((0, 0)));
        reject(|c| c.objectives[0][0].0 = 42);
        reject(|c| c.objectives[0][0].1 = 4);
        reject(|c| c.objectives[0][1].1 = 1);
        reject(|c| c.activated_gizmos.clear());
        reject(|c| c.activated_gizmos[0] = "lever#4".into());
        reject(|c| {
            c.objectives[0][0].1 = 2;
            c.activated_gizmos.push("lever#1".into());
        });
    }

    #[test]
    fn checkpoint_needs_a_playable_path_even_when_step_ids_still_match() {
        let mut log = QuestLog::new(sample());
        log.on_kill_monster("town", 3);
        log.on_talk_npc("npc");
        let saved = log.checkpoint().unwrap();
        assert_eq!(saved.step_id, 12);
        assert!(QuestLog::new(sample()).restore_checkpoint(&saved, "town"));
        let mut changed = sample();
        // The talk branch now loops. Only an unresolved script points at 12.
        changed.quests[0].steps[1].sets[1].next_step = 10;
        assert!(!QuestLog::new(changed).restore_checkpoint(&saved, "town"));
    }

    #[test]
    fn checkpoint_cannot_reopen_completed_quests_or_supply_a_finished_set() {
        let mut log = QuestLog::new(sample());
        let old = log.checkpoint().unwrap();
        log.restore_completed(&["q1".into()]);
        assert!(!log.restore_checkpoint(&old, "town"));
        let mut current = log.checkpoint().unwrap();
        assert!(log.restore_checkpoint(&current, "town"));
        current.objectives[0][0].1 = 1;
        assert!(!log.restore_checkpoint(&current, "town"));
        assert_eq!(log.completed, ["q1"]);
        assert!(matches!(
            log.on_enter_area("x"),
            Some(QuestEvent::QuestCompleted { .. })
        ));
        assert!(log.checkpoint().is_none());
        assert!(!log.restore_checkpoint(&old, "town"));
    }

    #[test]
    fn unresolved_and_dangling_links_cannot_grant_rewards() {
        let mut log = one_step(vec![obj(ObjectiveKind::Scripted, "town", 1)], -1);
        log.on_enter_area("town");
        assert!(log.tick("town", f32::MAX).is_none());
        assert!(log.on_trigger("town").is_none());
        assert!(log.on_interact_gizmo("town").is_none());
        assert!(log.check_step().is_none());
        assert_eq!(log.progress_total(), 0);
        for next in [-2, 100] {
            let mut log = one_step(vec![obj(ObjectiveKind::Talk, "npc", 1)], next);
            assert!(log.on_talk_npc("npc").is_none());
            assert!(log.completed.is_empty());
        }
    }

    #[test]
    fn signed_pickup_and_distinct_switches_are_scoped_to_their_area() {
        let mut items = vec![
            obj(ObjectiveKind::CollectItem, "item:-17", 1),
            obj(ObjectiveKind::Interact, "lever", 2),
        ];
        for o in &mut items {
            o.area = "town".into();
        }
        let mut log = one_step(items, -1);
        log.on_enter_area("wrong");
        log.on_quest_item(-17, 1);
        log.on_interact_gizmo("lever#1");
        log.on_enter_area("town");
        log.on_quest_item(17, 1);
        assert_eq!(log.progress_total(), 0);
        log.on_quest_item(-17, 1);
        log.on_interact_gizmo("lever#2");
        log.on_interact_gizmo("lever#2");
        log.on_interact_gizmo("lever#3");
        assert_eq!(log.progress_total(), 2);
        assert!(log.on_interact_gizmo("lever#1").is_some());
        assert!(log.all_done());
    }

    #[test]
    fn waves_and_boss_require_separate_evidence() {
        let mut mobs = vec![obj(ObjectiveKind::KillCount, "town", 2); 2];
        mobs.push(obj(ObjectiveKind::KillActor, "giant", 1));
        for o in &mut mobs {
            o.area = "town".into();
        }
        let mut log = one_step(mobs, -1);
        log.on_enter_area("elsewhere");
        log.on_defeat_boss("giant");
        log.on_enter_area("town");
        log.on_kill_monster("town", 99);
        assert_eq!(log.progress_total(), 0);
        assert_eq!(log.take_spawns("town").len(), 3);
        log.on_kill_monster("town", 2);
        assert_eq!(log.progress_total(), 2);
        log.on_kill_monster("town", u32::MAX);
        log.on_defeat_boss("minor");
        assert_eq!(log.progress_total(), 4);
        assert!(log.on_defeat_boss("giant").is_some());
    }
}
