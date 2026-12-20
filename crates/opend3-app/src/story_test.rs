//! Headless quest event simulation. Travel and interactions use loaded targets.
//! Combat uses isolated fights on the loaded map, without testing player routing.

use std::collections::{BTreeMap, BTreeSet};

use opend3_pack::{PackRuntime, PackedBossDef, PackedGizmo, PackedTownNpc};
use opend3_sim::combat::{
    AnimState, CombatInput, CombatWorld, MonsterStats, HERO_CLEAVE_RANGE, HERO_WW_RANGE,
};
use opend3_sim::skills::HeroClass;
use opend3_sim::story::{ObjectiveKind, QuestEvent, QuestLog, SpawnRequest, Story};
use opend3_sim::NavWorld;

use crate::world::{
    area_monster_pool, conv_lines, monster_table, place_unanchored, prepare_area_with_seed,
    spawn_configured_boss, WorldSource,
};

/// Require a path to the target's own cell, stronger than the 18-unit XY
/// interaction range. This checks geometry, independent of quest events.
pub(crate) fn validate_actors(
    component: &opend3_sim::NavComponent<'_>,
    area: &str,
    npcs: &[PackedTownNpc],
    gizmos: &[PackedGizmo],
) -> Result<usize, String> {
    let mut count = 0;
    for (kind, id, pos) in npcs
        .iter()
        .filter(|n| n.area_id == area)
        .map(|n| ("npc", &n.id, n.pos))
        .chain(
            gizmos
                .iter()
                .filter(|g| g.area_id == area)
                .map(|g| ("gizmo", &g.id, g.pos)),
        )
    {
        if !component.contains(pos) {
            return Err(format!("{area}: unreachable {kind} `{id}` at {pos:?}"));
        }
        count += 1;
    }
    Ok(count)
}

#[derive(Default)]
struct Tally {
    actions: BTreeMap<&'static str, usize>,
    problems: Vec<String>,
    lines: usize,
    voiced: usize,
    audio_checked: usize,
    approximate: usize,
}

struct Driver<'a> {
    source: &'a WorldSource,
    pack: &'a PackRuntime,
    monster_stats: Vec<MonsterStats>,
    map: Option<(NavWorld, [f32; 3])>,
    bosses: &'a [PackedBossDef],
    npcs_base: &'a [PackedTownNpc],
    gizmos_base: &'a [PackedGizmo],
    npcs: Vec<PackedTownNpc>,
    gizmos: Vec<PackedGizmo>,
    seed: Option<u64>,
    area: String,
    spawns: Vec<SpawnRequest>,
    loaded: BTreeMap<String, bool>,
    t: Tally,
}

/// Stage only newly spawned enemies near the arrival point. The bot has no pathfinder.
/// Once the first tick runs, movement and damage belong entirely to CombatWorld.
fn stage_encounter(world: &mut CombatWorld) -> Result<(), String> {
    let [hx, hy, _] = world.hero.pos;
    let count = world.monsters.len();
    for (i, m) in world.monsters.iter_mut().enumerate() {
        if !m.is_alive() {
            return Err(format!("spawned enemy {} is not alive", m.id));
        }
        let angle = std::f32::consts::TAU * i as f32 / count as f32;
        let pos = (0..32)
            .find_map(|j| {
                let a = angle + std::f32::consts::TAU * j as f32 / 16.0;
                let r = if j < 16 { 10.0 } else { 6.0 };
                let (x, y) = (hx + r * a.cos(), hy + r * a.sin());
                let sq = world.nav.sample(x, y)?;
                sq.is_walkable().then_some([x, y, sq.height])
            })
            .ok_or("no walkable enemy position near arrival")?;
        m.pos = pos;
        m.home_pos = pos;
        m.yaw = (hy - pos[1]).atan2(hx - pos[0]);
    }
    Ok(())
}

/// Unlike run_combat_smoke, damage or one kill cannot finish a wave. Match each
/// original instance to a same-tick death event, excluding subsequent summons.
fn fight_monsters(world: &mut CombatWorld) -> Result<Vec<usize>, String> {
    let mut remaining: BTreeSet<_> = world.monsters.iter().map(|m| m.id).collect();
    if remaining.is_empty() || remaining.len() != world.monsters.len() {
        return Err("expected distinct live encounter targets".into());
    }
    let mut deaths = Vec::with_capacity(remaining.len());
    for tick in 0..30 * 60 {
        let hero = &world.hero;
        let Some(i) = world.nearest_alive_monster(hero.pos, 300.0) else {
            break;
        };
        let target = world.monsters[i].pos;
        let dx = target[0] - hero.pos[0];
        let dy = target[1] - hero.pos[1];
        let d = dx.hypot(dy);
        world.defeated_kinds.clear();
        world.step(CombatInput {
            move_x: dx,
            move_y: dy,
            cleave_pressed: d <= HERO_CLEAVE_RANGE && tick % 4 == 0,
            cleave_held: d <= HERO_CLEAVE_RANGE,
            whirlwind_held: d <= HERO_WW_RANGE && hero.fury >= 30.0,
            dash_pressed: d > 16.0 && hero.dash_cd <= 0.0,
            skill4_pressed: tick == 10,
            skill5_pressed: tick == 20,
            potion_pressed: hero.hp < hero.max_hp * 0.6,
            dt: 1.0 / 30.0,
            ..Default::default()
        });
        if !world.nav.is_walkable(world.hero.pos[0], world.hero.pos[1]) {
            return Err("combat bot left the NavMesh".into());
        }
        for m in &world.monsters {
            if m.state == AnimState::Death && remaining.remove(&m.id) {
                let i = world
                    .defeated_kinds
                    .iter()
                    .position(|&kind| kind == m.kind_idx)
                    .ok_or_else(|| {
                        format!("missing death event for enemy {} kind {}", m.id, m.kind_idx)
                    })?;
                deaths.push(world.defeated_kinds.swap_remove(i));
            }
        }
        if remaining.is_empty() {
            return Ok(deaths);
        }
        if !world.hero.is_alive() {
            break;
        }
    }
    Err(format!(
        "combat ended with {} unconfirmed deaths (hero HP {:.0})",
        remaining.len(),
        world.hero.hp
    ))
}

impl Driver<'_> {
    /// Only enter a world-map destination after loading it and finding a valid arrival.
    fn travel(&mut self, qlog: &mut QuestLog, area: &str) -> Option<QuestEvent> {
        if area.is_empty() || area == self.area {
            return None;
        }
        if crate::areas::dir().node(area).is_none() {
            self.t
                .problems
                .push(format!("unknown map destination `{area}`"));
            return None;
        }
        let ok = match prepare_area_with_seed(self.source, area, true, self.seed) {
            Ok(meta) => match meta.nav.find_spawn(meta.spawn_hint) {
                Some(spawn) if meta.nav.is_walkable(spawn[0], spawn[1]) => {
                    self.npcs = self.npcs_base.to_vec();
                    self.gizmos = self.gizmos_base.to_vec();
                    place_unanchored(&mut self.npcs, &mut self.gizmos, area, &meta.nav, spawn);
                    if let Err(e) = meta
                        .nav
                        .component(spawn)
                        .map_err(String::from)
                        .and_then(|c| validate_actors(&c, area, &self.npcs, &self.gizmos))
                    {
                        self.t.problems.push(format!("{area}: {e}"));
                    }
                    self.map = Some((meta.nav, spawn));
                    self.t.problems.is_empty()
                }
                _ => false,
            },
            Err(e) => {
                self.t.problems.push(e);
                false
            }
        };
        if !ok {
            self.t.problems.push(format!("area `{area}` does not load"));
        }
        self.loaded.insert(area.to_string(), ok);
        if !ok {
            return None;
        }
        self.spawns.clear();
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

    fn fight(
        &mut self,
        qlog: &mut QuestLog,
        request: &SpawnRequest,
    ) -> Result<Option<QuestEvent>, String> {
        // Reuse the loaded navigation, but isolate each request from prior combat events.
        let (nav, spawn) = self.map.take().ok_or("no loaded map")?;
        let mut world = CombatWorld::new(nav, self.area.clone(), spawn, None);
        let event = self.run_encounter(&mut world, qlog, request);
        self.map = Some((world.nav, spawn));
        event
    }

    fn run_encounter(
        &mut self,
        world: &mut CombatWorld,
        qlog: &mut QuestLog,
        request: &SpawnRequest,
    ) -> Result<Option<QuestEvent>, String> {
        let dir = crate::areas::dir();
        world.monster_loadouts = dir.loadouts(self.pack);
        world.set_safe(dir.flags(&self.area).safe);
        world.exp_table = self.pack.catalog.exp_table();
        // Use the same test hero as --test-boss.
        world.hero.level = 12;
        world.hero.recompute_stats(&world.exp_table);
        let pool = area_monster_pool(self.pack, &self.area);
        let archetypes = self.pack.world.monsters();
        let (allowed, count) = match request {
            SpawnRequest::Actor(id) => {
                if let Some(boss) = self.bosses.iter().find(|b| &b.id == id) {
                    if !pool.is_empty() {
                        world.set_minion_pool(&self.monster_stats, &pool);
                    }
                    spawn_configured_boss(world, Some(boss));
                    stage_encounter(world)?;
                    let (_, killed, ticks) = world.run_boss_smoke(30 * 240)?;
                    let defeated = world
                        .boss_defeated_ids
                        .iter()
                        .find(|bid| *bid == id && killed)
                        .ok_or_else(|| format!("no matching boss death after {ticks} ticks"))?;
                    *self.t.actions.entry("kill_boss").or_default() += 1;
                    println!("  combat boss `{defeated}` @ {} ticks={ticks}", self.area);
                    return Ok(qlog.on_defeat_boss(defeated));
                }
                let idx = archetypes
                    .iter()
                    .position(|m| &m.id == id)
                    .ok_or("unknown packed actor")?;
                (vec![idx], 1)
            }
            SpawnRequest::Wave(n) => (pool, *n as usize),
        };
        // Bound the allocation in add_encounter even for a malformed wave count.
        let cells: usize = world.nav.tiles.iter().map(|t| t.squares.len()).sum();
        if allowed.is_empty() || count == 0 || count > cells {
            return Err(format!(
                "invalid encounter of {count} from {} kinds",
                allowed.len()
            ));
        }
        world.add_encounter(&self.monster_stats, &allowed, count);
        if world.monsters.len() != count
            || world
                .monsters
                .iter()
                .any(|m| !allowed.contains(&m.kind_idx))
        {
            return Err(format!(
                "expected {count} matching enemies, spawned {}",
                world.monsters.len()
            ));
        }
        stage_encounter(world)?;
        let deaths = fight_monsters(world)?;
        println!(
            "  combat {request:?} @ {} deaths={}",
            self.area,
            deaths.len()
        );
        match request {
            SpawnRequest::Actor(id) => {
                let actor = deaths
                    .first()
                    .and_then(|&idx| archetypes.get(idx))
                    .filter(|m| &m.id == id)
                    .ok_or("wrong actor death")?;
                *self.t.actions.entry("kill_actor").or_default() += 1;
                Ok(qlog.on_defeat_boss(&actor.id))
            }
            SpawnRequest::Wave(_) => {
                *self.t.actions.entry("kill_wave").or_default() += 1;
                *self.t.actions.entry("wave_deaths").or_default() += deaths.len();
                Ok(qlog.on_kill_monster(&world.area_id, deaths.len() as u32))
            }
        }
    }

    /// Act on the first open objective of the active step; returns the event it caused.
    fn act(&mut self, qlog: &mut QuestLog, story: &Story) -> Option<QuestEvent> {
        let (o, done) = qlog
            .objectives()
            .into_iter()
            .filter(|(o, d)| !o.optional && *d < o.needed.max(1))
            .min_by_key(|(o, _)| (!o.kind.is_concrete(), !o.approximation.is_empty()))
            .map(|(o, d)| (o.clone(), d))?;
        let target = &o.target;
        if !o.approximation.is_empty() {
            self.t.approximate += 1;
            println!("  ≈ {:?} {} ({})", o.kind, target, o.approximation);
        }
        let gid = o.gizmo_id(done);
        let area = if !o.area.is_empty() {
            o.area.clone()
        } else {
            match o.kind {
                ObjectiveKind::Talk => self.npc_area(target)?,
                ObjectiveKind::Interact | ObjectiveKind::CollectItem | ObjectiveKind::Trigger => {
                    self.gizmo_area(&gid)?
                }
                ObjectiveKind::EnterArea | ObjectiveKind::KillCount => target.clone(),
                _ => qlog.step_area().to_owned(),
            }
        };
        if area.is_empty() {
            return None;
        }
        if o.kind == ObjectiveKind::EnterArea && area == self.area {
            // Re-entry requires a successful trip out and back.
            let other = crate::areas::dir()
                .node(&area)?
                .links
                .iter()
                .find(|a| *a != &area)?
                .clone();
            if let Some(ev) = self.travel(qlog, &other) {
                return Some(ev);
            }
            if self.area != other {
                return None;
            }
        }
        if let Some(ev) = self.travel(qlog, &area) {
            return Some(ev);
        }
        if self.area != area || !self.t.problems.is_empty() {
            return None;
        }
        match o.kind {
            ObjectiveKind::Talk => {
                if !self
                    .npcs
                    .iter()
                    .any(|n| n.area_id == area && n.id == *target)
                    || qlog.talk_conversation(target) != Some(o.conversation)
                {
                    return None;
                }
                let lines = conv_lines(story, o.conversation, HeroClass::Barbarian, &self.npcs);
                if lines.is_empty() {
                    self.t
                        .problems
                        .push(format!("conversation {} has no lines", o.conversation));
                    return None;
                }
                self.t.lines += lines.len();
                for line in lines.iter().filter(|l| !l.voice_key.is_empty()) {
                    self.t.voiced += 1;
                    if let Some(audio) = &self.pack.audio {
                        if !audio
                            .read(&line.voice_key)
                            .is_ok_and(|(_, data)| !data.is_empty())
                        {
                            self.t.problems.push(format!(
                                "conversation {} missing or empty audio `{}`",
                                o.conversation, line.voice_key
                            ));
                            return None;
                        }
                        self.t.audio_checked += 1;
                    }
                }
                qlog.start_dialogue(lines, Some(target.clone()));
                while qlog.advance_dialogue().0 {}
                let npc = qlog.pending_talk_npc.take()?;
                *self.t.actions.entry("talk").or_default() += 1;
                qlog.on_talk_npc(&npc)
            }
            ObjectiveKind::EnterArea => None, // travel already dispatched the event once
            ObjectiveKind::Interact | ObjectiveKind::CollectItem | ObjectiveKind::Trigger => {
                if !self.gizmos.iter().any(|g| g.area_id == area && g.id == gid)
                    || !qlog.wants_gizmo(&gid)
                {
                    return None;
                }
                let action = match o.kind {
                    ObjectiveKind::CollectItem => "pickup",
                    ObjectiveKind::Trigger => "trigger",
                    _ => "interact",
                };
                *self.t.actions.entry(action).or_default() += 1;
                qlog.on_interact_gizmo(&gid)
            }
            ObjectiveKind::KillActor | ObjectiveKind::KillCount => {
                self.spawns.extend(qlog.take_spawns(&area));
                let i = self.spawns.iter().position(|req| match req {
                    SpawnRequest::Actor(id) => o.kind == ObjectiveKind::KillActor && id == target,
                    SpawnRequest::Wave(n) => {
                        o.kind == ObjectiveKind::KillCount
                            && target == &area
                            && *n == o.needed.max(1) - done
                    }
                })?;
                let request = self.spawns.remove(i);
                match self.fight(qlog, &request) {
                    Ok(event) => event,
                    Err(e) => {
                        self.t
                            .problems
                            .push(format!("{request:?} in `{area}`: {e}"));
                        None
                    }
                }
            }
            ObjectiveKind::Scripted => None,
        }
    }
}

/// Apply the real completion payout in one persistent inventory. A fresh log
/// must restore the same active step, partial counts and completed quests.
fn verify_progress(
    w: &mut CombatWorld,
    log: &QuestLog,
    area: &str,
    event: Option<&QuestEvent>,
) -> Result<usize, String> {
    w.area_id = area.to_owned();
    let mut paid = 0;
    if let Some(QuestEvent::QuestCompleted {
        quest_id,
        xp,
        gold,
        item_rarity,
        ..
    }) = event
    {
        let before = w.hero.inventory.gold;
        let prev_xp = w.hero.xp;
        let prev_level = w.hero.level;
        let item = w
            .grant_quest_reward(*xp, *gold, *item_rarity)
            .ok_or_else(|| format!("{quest_id}: no eligible quest reward"))?;
        let xp_gained = (prev_level..w.hero.level)
            .map(|l| u64::from(opend3_sim::combat::xp_for_level(l, &w.exp_table)))
            .sum::<u64>()
            + u64::from(w.hero.xp);
        if w.hero.inventory.gold != before.saturating_add(*gold)
            || xp_gained != u64::from(prev_xp) + u64::from(*xp)
            || item.rarity != *item_rarity
            || !w.item_templates.iter().any(|t| {
                t.id == item.template_id && t.usable && u32::from(t.req_level) <= w.hero.level
            })
            || !(w.hero.inventory.bag.contains(&item)
                || w.drops.iter().any(
                    |d| matches!(&d.kind, opend3_sim::items::DropKind::Item(it) if it == &item),
                ))
        {
            return Err(format!("{quest_id}: reward or payment mismatch"));
        }
        paid = 1;
    }
    let snapshot = crate::world::hero_snapshot(w, log, false);
    let save = opend3_sim::save::SaveData::from_json(&snapshot.to_json())?;
    if save != snapshot {
        return Err(format!(
            "save roundtrip changed hero or inventory in {area}"
        ));
    }
    let mut restored = QuestLog::new(log.story.clone());
    restored.restore_completed(&save.completed_quests);
    if let Some(cp) = &save.quest_checkpoint {
        if !restored.restore_checkpoint(cp, &save.area_id)
            || restored.on_enter_area(&save.area_id).is_some()
        {
            return Err(format!("bad checkpoint at step {} in {area}", log.step_id));
        }
    }
    if restored.checkpoint() != log.checkpoint()
        || restored.completed != log.completed
        || restored.all_done() != log.all_done()
    {
        return Err(format!("quest progress changed after reload in {area}"));
    }
    Ok(paid)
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
    mut rewards: Option<&mut CombatWorld>,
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
    let WorldSource::Pack(pack) = source else {
        return Err("--test-story requires a packed dataset".into());
    };
    let mut d = Driver {
        source,
        pack,
        monster_stats: monster_table(pack),
        map: None,
        bosses,
        npcs_base: npcs,
        gizmos_base: gizmos,
        npcs: npcs.to_vec(),
        gizmos: gizmos.to_vec(),
        seed,
        area: String::new(),
        spawns: Vec::new(),
        loaded: BTreeMap::new(),
        t: Tally::default(),
    };
    println!(
        "--test-story event simulation (simulated travel and interactions, isolated level 12 combat on loaded maps, audio={})",
        if pack.audio.is_some() { "present" } else { "absent" }
    );
    let total = selected.quests.len();
    let mut qlog = QuestLog::new(selected);
    qlog.rewards = Some(pack.catalog.drop_policy()?.quest_rewards);
    let mut payouts = 0;
    let mut checkpoints = 0;
    let arrival = d.travel(&mut qlog, &start);
    if let Some(w) = &mut rewards {
        payouts += verify_progress(w, &qlog, &d.area, arrival.as_ref())?;
        checkpoints += 1;
    }
    let mut steps = usize::from(arrival.is_some());
    let mut guard = 0;

    while !qlog.all_done() && guard < 20_000 && d.t.problems.is_empty() {
        guard += 1;
        let before = (qlog.quest_idx, qlog.step_id, qlog.progress_total());
        let quest_title = qlog
            .active_quest()
            .map(|q| q.title.clone())
            .unwrap_or_default();
        let ev = d.act(&mut qlog, story);
        if let Some(w) = &mut rewards {
            payouts += verify_progress(w, &qlog, &d.area, ev.as_ref())?;
            checkpoints += 1;
        }
        if ev.is_some() {
            d.spawns.clear();
        }
        if ev.is_none() && (qlog.quest_idx, qlog.step_id, qlog.progress_total()) == before {
            let q = qlog.active_quest().map_or("?", |q| q.id.as_str());
            let objs = qlog
                .objectives()
                .into_iter()
                .map(|(o, n)| {
                    format!(
                        "{:?} '{}' @ '{}' {n}/{} {}",
                        o.kind, o.target, o.area, o.needed, o.approximation
                    )
                })
                .collect::<Vec<_>>();
            d.t.problems.push(format!(
                "{q}#{} stalled in '{}' [{}]",
                qlog.step_id,
                d.area,
                objs.join(", ")
            ));
            break;
        }
        match ev {
            Some(QuestEvent::StepAdvanced { step_title, .. }) => {
                steps += 1;
                println!("  [{quest_title}] → {step_title} @ {}", qlog.step_area());
            }
            Some(QuestEvent::QuestCompleted { quest_title, .. }) => {
                steps += 1;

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
    let completed = qlog.completed.len();
    let summary = format!(
        "quests={completed}/{total} steps={steps} areas={areas_ok}/{} {} lines={} voiced={} audio_checked={} approximate_inputs={} problems={}",
        d.loaded.len(),
        actions.join(" "),
        d.t.lines,
        d.t.voiced,
        d.t.audio_checked,
        d.t.approximate,
        d.t.problems.len()
    );
    if completed == total && qlog.all_done() && d.t.problems.is_empty() {
        if rewards.is_some() {
            if payouts != total {
                return Err(format!("verified {payouts}/{total} quest rewards"));
            }
            println!("PASS --test-quest | rewards={payouts} checkpoint_roundtrips={checkpoints}");
        }
        println!("PASS --test-story event simulation | {summary}");
        Ok(())
    } else {
        Err(format!("--test-story incomplete | {summary}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opend3_formats::scene::{NavGridSquare, NAV_FLAG_ALLOW_WALK};
    use opend3_sim::NavTile;

    #[test]
    fn nav_reachability_repairs_islands_and_preserves_authored_points() {
        let floor = NavGridSquare {
            height: 4.,
            flags: NAV_FLAG_ALLOW_WALK,
        };
        let nav = NavWorld {
            tiles: vec![NavTile {
                origin_x: 0.,
                origin_y: 0.,
                squares_x: 4,
                squares_y: 1,
                squares: vec![floor, floor, NavGridSquare::default(), floor],
            }],
        };
        let spawn = nav.find_spawn(Some([0., 0.])).unwrap();
        let component = nav.component(spawn).unwrap();
        let mut npcs = [PackedTownNpc {
            area_id: "a".into(),
            id: "n".into(),
            name: String::new(),
            title: String::new(),
            role: 0,
            pos: [9., 1., 4.],
            yaw: 0.,
            app_sno: 0,
            idle_anim_sno: 0,
        }];
        let gizmo = |pos| PackedGizmo {
            area_id: "a".into(),
            id: "g".into(),
            name: String::new(),
            pos,
            app_sno: 0,
        };
        let authored = [1.1, 0.6, 4.];
        let mut gizmos = [gizmo(authored), gizmo([f32::NAN; 3]), gizmo([90., 1., 4.])];
        assert!(validate_actors(&component, "a", &npcs, &[]).is_err());
        place_unanchored(&mut npcs, &mut gizmos, "a", &nav, spawn);
        assert_eq!(validate_actors(&component, "a", &npcs, &gizmos).unwrap(), 4);
        assert_eq!(gizmos[0].pos, authored);
        assert_eq!(npcs[0].pos, [3.75, 1.25, 4.]);
    }

    #[test]
    fn nav_reachability_portals_need_distinct_usable_destinations() {
        let floor = NavGridSquare {
            height: 6.,
            flags: NAV_FLAG_ALLOW_WALK,
        };
        let mut nav = NavWorld {
            tiles: vec![NavTile {
                origin_x: 0.,
                origin_y: 0.,
                squares_x: 4,
                squares_y: 1,
                squares: vec![floor, floor, NavGridSquare::default(), floor],
            }],
        };
        let portal = |to: &str, pos| opend3_pack::PackedPortal {
            from_area: "a".into(),
            to_area: to.into(),
            label: String::new(),
            kind: 0,
            pos,
        };
        let authored = [3.75, 1.25, 6.];
        let mut portals = [portal("b", authored), portal("c", [9., 1., 6.])];
        crate::world::place_portals(&nav, Some([0., 0.]), &mut portals).unwrap();
        assert_eq!(portals[0].pos, authored);
        assert_eq!(portals[1].pos, [1.25, 1.25, 6.]);
        portals[1].pos = authored;
        crate::world::place_portals(&nav, Some([0., 0.]), &mut portals).unwrap();
        assert_eq!(portals[0].pos, [1.25, 1.25, 6.]);
        assert_eq!(portals[1].pos, authored);
        nav.tiles[0].squares[0] = NavGridSquare::default();
        assert!(crate::world::place_portals(&nav, Some([3., 0.]), &mut portals).is_err());
    }

    fn encounter(count: usize, max_hp: f32) -> CombatWorld {
        let mut nav = NavWorld::default();
        nav.push_tile(NavTile {
            origin_x: 0.0,
            origin_y: 0.0,
            squares_x: 48,
            squares_y: 48,
            squares: vec![
                NavGridSquare {
                    height: 0.0,
                    flags: NAV_FLAG_ALLOW_WALK
                };
                48 * 48
            ],
        });
        let spawn = nav.find_spawn(None).unwrap();
        let mut world = CombatWorld::new(nav, "test".into(), spawn, None);
        let table = [MonsterStats {
            max_hp,
            radius: 1.0,
            ..Default::default()
        }; 2];
        world.monster_loadouts = vec![vec![], vec![]];
        world.add_encounter(&table, &[1], count);
        stage_encounter(&mut world).unwrap();
        world
    }

    #[test]
    fn confirms_each_spawn_of_the_same_kind_once() {
        let mut world = encounter(3, 10.0);
        assert_eq!(fight_monsters(&mut world).unwrap(), [1, 1, 1]);
        assert_eq!(world.hero.kills, 3);
    }

    #[test]
    fn stale_death_and_damage_cannot_complete_an_encounter() {
        let mut world = encounter(1, 1_000_000.0);
        world.defeated_kinds.push(1);
        assert!(fight_monsters(&mut world).is_err());
        let target = &world.monsters[0];
        assert!(target.is_alive() && target.hp < target.max_hp);
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires a local pack in OPEND3_NAV_PACK"]
fn packed_nav_reachability() -> Result<(), String> {
    let path = std::env::var("OPEND3_NAV_PACK").unwrap();
    let pack = PackRuntime::try_open(path)?.ok_or("missing local pack")?;
    crate::world::run_world(
        WorldSource::Pack(Box::new(pack)),
        &crate::Opts {
            test_world_graph: true,
            no_props: true,
            ..Default::default()
        },
    )
}
