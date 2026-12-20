//! `--test-story`: drive packed quests through their data steps headlessly, the way a
//! player would: travel to each step's area (loading it), talk to the NPC the step names,
//! use its gizmo, kill what it asks for, and let scripted beats fire. Every target must
//! exist in the pack; nothing here names a quest, NPC or area.

use std::collections::BTreeMap;

use opend3_pack::{PackedBossDef, PackedGizmo, PackedTownNpc};
use opend3_sim::skills::HeroClass;
use opend3_sim::story::{ObjectiveKind, QuestEvent, QuestLog, SpawnRequest, Story, SCRIPTED_DELAY};

use crate::world::{
    area_monster_pool, conv_lines, place_unanchored, prepare_area_with_seed, WorldSource,
};

#[derive(Default)]
struct Tally {
    actions: BTreeMap<&'static str, usize>,
    problems: Vec<String>,
    lines: usize,
    voiced: usize,
    forced: usize,
}

struct Driver<'a> {
    source: &'a WorldSource,
    pack_monsters: Vec<String>,
    bosses: &'a [PackedBossDef],
    npcs_base: &'a [PackedTownNpc],
    gizmos_base: &'a [PackedGizmo],
    npcs: Vec<PackedTownNpc>,
    gizmos: Vec<PackedGizmo>,
    seed: Option<u64>,
    area: String,
    loaded: BTreeMap<String, bool>,
    t: Tally,
}

impl Driver<'_> {
    /// Load `area` (as the game does on a portal hop) and fire the enter-area event.
    fn travel(&mut self, qlog: &mut QuestLog, area: &str) -> Option<QuestEvent> {
        if area.is_empty() || area == self.area {
            return None;
        }
        let ok = match prepare_area_with_seed(self.source, area, true, self.seed) {
            Ok(meta) => match meta.nav.find_spawn(meta.spawn_hint) {
                Some(spawn) => {
                    self.npcs = self.npcs_base.to_vec();
                    self.gizmos = self.gizmos_base.to_vec();
                    place_unanchored(&mut self.npcs, &mut self.gizmos, area, &meta.nav, spawn);
                    for n in self.npcs.iter().filter(|n| n.area_id == area) {
                        if !meta.nav.is_walkable(n.pos[0], n.pos[1]) {
                            self.t
                                .problems
                                .push(format!("npc `{}` off the NavMesh in `{area}`", n.id));
                        }
                    }
                    true
                }
                None => false,
            },
            Err(_) => false,
        };
        if !ok {
            self.t.problems.push(format!("area `{area}` does not load"));
        }
        self.loaded.insert(area.to_string(), ok);
        self.area = area.to_string();
        *self.t.actions.entry("travel").or_default() += 1;
        qlog.on_enter_area(area)
    }

    fn npc_area(&self, id: &str) -> Option<String> {
        let here = self
            .npcs_base
            .iter()
            .any(|n| n.id == id && n.area_id == self.area);
        if here {
            return Some(self.area.clone());
        }
        self.npcs_base
            .iter()
            .find(|n| n.id == id)
            .map(|n| n.area_id.clone())
    }

    fn gizmo_area(&self, id: &str) -> Option<String> {
        let here = self
            .gizmos_base
            .iter()
            .any(|g| g.id == id && g.area_id == self.area);
        if here {
            return Some(self.area.clone());
        }
        self.gizmos_base
            .iter()
            .find(|g| g.id == id)
            .map(|g| g.area_id.clone())
    }

    /// Act on the first open objective of the active step; returns the event it caused.
    fn act(&mut self, qlog: &mut QuestLog, story: &Story) -> Option<QuestEvent> {
        let step_area = qlog.step_area().to_string();
        let (kind, target, conv) = qlog
            .objectives()
            .into_iter()
            .find(|(o, d)| !o.optional && *d < o.needed.max(1) && o.kind.is_concrete())
            .or_else(|| {
                qlog.objectives()
                    .into_iter()
                    .find(|(o, d)| !o.optional && *d < o.needed.max(1))
            })
            .map(|(o, _)| (o.kind, o.target.clone(), o.conversation))?;
        let quest = qlog
            .active_quest()
            .map(|q| q.id.clone())
            .unwrap_or_default();
        let step = qlog.step_id;
        let note = |t: &mut Tally, what: String| t.problems.push(format!("{quest}#{step}: {what}"));
        match kind {
            ObjectiveKind::Talk => {
                let Some(area) = self.npc_area(&target) else {
                    note(&mut self.t, format!("npc `{target}` not placed"));
                    return None;
                };
                if let Some(ev) = self.travel(qlog, &area) {
                    return Some(ev);
                }
                let lines = conv_lines(story, conv, HeroClass::Barbarian, &self.npcs);
                if lines.is_empty() {
                    note(&mut self.t, format!("conversation {conv} has no lines"));
                }
                self.t.lines += lines.len();
                self.t.voiced += lines.iter().filter(|l| !l.voice_key.is_empty()).count();
                *self.t.actions.entry("talk").or_default() += 1;
                qlog.on_talk_npc(&target)
            }
            ObjectiveKind::EnterArea => {
                *self.t.actions.entry("enter").or_default() += 1;
                let ev = self.travel(qlog, &target);
                if ev.is_none() && self.area == target {
                    // Already there: re-entering counts.
                    return qlog.on_enter_area(&target);
                }
                ev
            }
            ObjectiveKind::Interact => {
                let Some(area) = self.gizmo_area(&target) else {
                    note(&mut self.t, format!("gizmo `{target}` not placed"));
                    return None;
                };
                if let Some(ev) = self.travel(qlog, &area) {
                    return Some(ev);
                }
                *self.t.actions.entry("interact").or_default() += 1;
                qlog.on_interact_gizmo(&target)
            }
            ObjectiveKind::KillActor => {
                if let Some(ev) = self.travel(qlog, &step_area) {
                    return Some(ev);
                }
                let spawns = qlog.take_spawns(&self.area);
                let known = self.bosses.iter().any(|b| b.id == target)
                    || self.pack_monsters.contains(&target);
                if !known {
                    note(&mut self.t, format!("kill target `{target}` not packed"));
                }
                if !spawns.contains(&SpawnRequest::Actor(target.clone())) {
                    note(&mut self.t, format!("no spawn request for `{target}`"));
                }
                *self.t.actions.entry("kill_actor").or_default() += 1;
                qlog.on_defeat_boss(&target)
            }
            ObjectiveKind::KillCount => {
                let area = if target.is_empty() { step_area } else { target };
                if let Some(ev) = self.travel(qlog, &area) {
                    return Some(ev);
                }
                let mut n = 0;
                for s in qlog.take_spawns(&self.area) {
                    if let SpawnRequest::Wave(c) = s {
                        n += c;
                    }
                }
                if n == 0 {
                    n = qlog
                        .objectives()
                        .iter()
                        .find(|(o, _)| o.kind == ObjectiveKind::KillCount)
                        .map_or(1, |(o, d)| o.needed.saturating_sub(*d).max(1));
                }
                if let WorldSource::Pack(pack) = self.source {
                    if area_monster_pool(pack, &self.area).is_empty() {
                        note(
                            &mut self.t,
                            format!("no monsters for a wave in `{}`", self.area),
                        );
                    }
                }
                *self.t.actions.entry("kill_wave").or_default() += 1;
                qlog.on_kill_monster(&self.area.clone(), n)
            }
            ObjectiveKind::Scripted => {
                if let Some(ev) = self.travel(qlog, &step_area) {
                    return Some(ev);
                }
                *self.t.actions.entry("scripted").or_default() += 1;
                qlog.tick(&self.area.clone(), SCRIPTED_DELAY + 0.1)
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_story_test(
    source: &WorldSource,
    story: &Story,
    bosses: &[PackedBossDef],
    npcs: &[PackedTownNpc],
    gizmos: &[PackedGizmo],
    act: Option<u8>,
    seed: Option<u64>,
    start_area: &str,
) -> Result<(), String> {
    let mut selected = story.clone();
    if let Some(a) = act {
        selected.quests.retain(|q| q.act == a);
    }
    if selected.quests.is_empty() {
        return Err(format!("pack has no quests for act {act:?}"));
    }
    let start = act
        .and_then(|a| {
            crate::areas::dir()
                .nodes
                .iter()
                .find(|n| n.act == a && n.is_hub)
                .map(|n| n.id.clone())
        })
        .unwrap_or_else(|| start_area.to_string());
    let pack_monsters = match source {
        WorldSource::Pack(p) => p.world.monsters().iter().map(|m| m.id.clone()).collect(),
        WorldSource::Casc(_) => Vec::new(),
    };
    let mut d = Driver {
        source,
        pack_monsters,
        bosses,
        npcs_base: npcs,
        gizmos_base: gizmos,
        npcs: npcs.to_vec(),
        gizmos: gizmos.to_vec(),
        seed,
        area: String::new(),
        loaded: BTreeMap::new(),
        t: Tally::default(),
    };
    let mut qlog = QuestLog::new(selected.clone());
    let _ = d.travel(&mut qlog, &start);
    let mut completed = 0usize;
    let mut steps = 0usize;
    let total = selected.quests.len();
    let mut guard = 0;
    let mut stall = 0u32;
    while !qlog.all_done() && guard < 20_000 {
        guard += 1;
        let before = (qlog.quest_idx, qlog.step_id, qlog.progress_total());
        let quest_title = qlog
            .active_quest()
            .map(|q| q.title.clone())
            .unwrap_or_default();
        let mut ev = d.act(&mut qlog, story);
        // A step that cannot progress from its objectives is forced (and reported).
        if ev.is_none() && (qlog.quest_idx, qlog.step_id, qlog.progress_total()) == before {
            stall += 1;
            if stall >= 4 {
                stall = 0;
                d.t.forced += 1;
                let q = qlog
                    .active_quest()
                    .map(|q| q.id.clone())
                    .unwrap_or_default();
                let objs: Vec<String> = qlog
                    .objectives()
                    .iter()
                    .map(|(o, done)| {
                        format!(
                            "{:?}:{}:{}/{}{}",
                            o.kind,
                            o.target,
                            done,
                            o.needed,
                            if o.optional { "?" } else { "" }
                        )
                    })
                    .collect();
                d.t.problems.push(format!(
                    "{q}#{}: stalled in `{}` [{}], forced",
                    qlog.step_id,
                    d.area,
                    objs.join(", ")
                ));
                ev = qlog.force_complete_step();
            }
        } else {
            stall = 0;
        }
        match ev {
            Some(QuestEvent::StepAdvanced { step_title, .. }) => {
                steps += 1;
                println!("  [{quest_title}] → {step_title} @ {}", qlog.step_area());
            }
            Some(QuestEvent::QuestCompleted { quest_title, .. }) => {
                steps += 1;
                completed += 1;
                println!("  ✓ {quest_title}");
            }
            None => {}
        }
    }
    let actions: Vec<String> =
        d.t.actions
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
    let areas_ok = d.loaded.values().filter(|&&v| v).count();
    for p in &d.t.problems {
        println!("  ! {p}");
    }
    let summary = format!(
        "quests={completed}/{total} steps={steps} areas={areas_ok}/{} {} lines={} voiced={} forced={} problems={}",
        d.loaded.len(),
        actions.join(" "),
        d.t.lines,
        d.t.voiced,
        d.t.forced,
        d.t.problems.len()
    );
    if completed == total && d.t.forced == 0 && d.t.problems.is_empty() {
        println!("PASS --test-story | {summary}");
        Ok(())
    } else {
        Err(format!("--test-story incomplete | {summary}"))
    }
}
