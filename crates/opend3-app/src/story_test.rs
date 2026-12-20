//! Headless campaign driver. Select maps with the client menu, route the hero to
//! interaction targets and fight quest spawns using movement and skill inputs.

use std::collections::{BTreeMap, BTreeSet};

use crate::ui::{UiPanel, UiState};
use crate::world::{interaction_at, world_map_cursor, Interaction};
use opend3_pack::{PackRuntime, PackedBossDef, PackedGizmo, PackedMonsterArchetype, PackedTownNpc};
use opend3_sim::combat::{
    AnimState, CombatInput, CombatWorld, HeroSim, MonsterStats, HERO_CLEAVE_RANGE, HERO_WW_RANGE,
};
use opend3_sim::skills::SkillEffect;
use opend3_sim::story::{KillSite, ObjectiveKind, QuestEvent, QuestLog, SpawnRequest, Story};
#[cfg(test)]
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
    world: CombatWorld,
    ui: UiState,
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

fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// No jumps or position edits. Each segment goes through the same movement and
/// collision logic as gameplay. A blocked segment is a failure, not a teleport.
pub(crate) fn walk_to(
    world: &mut CombatWorld,
    dest: [f32; 3],
    stop: impl Fn(&CombatWorld) -> bool,
) -> Result<usize, String> {
    let mut ticks = 0;
    if stop(world) {
        return Ok(0);
    }
    let path = world.nav.walk_route(world.hero.pos, dest)?;
    for waypoint in path {
        for _ in 0..120 {
            let hero = &world.hero;
            if !hero.is_alive() {
                return Err("hero died on the way to the interaction".into());
            }
            let d = distance(hero.pos, waypoint);
            if d < 0.05 {
                break;
            }
            let speed = opend3_sim::combat::HERO_BASE_SPEED
                * (hero.move_speed_mult + hero.buff_speed_bonus).clamp(0.8, 2.05);
            let before = hero.pos;
            let dt = (d / speed).min(1. / 30.);
            world.step(CombatInput {
                move_x: (waypoint[0] - hero.pos[0]) / d,
                move_y: (waypoint[1] - hero.pos[1]) / d,
                dt,
                ..Default::default()
            });
            ticks += 1;
            if stop(world) {
                return Ok(ticks);
            }
            // A sub-frame approach can start during hit stop, attack recovery
            // or immobilization. If no movement occurred, let the rest of the
            // frame elapse with neutral input. Keep the same waypoint and bounds.
            if before == world.hero.pos && dt < 1. / 30. {
                world.step(CombatInput {
                    dt: 1. / 30. - dt,
                    ..Default::default()
                });
                ticks += 1;
                if stop(world) {
                    return Ok(ticks);
                }
            }
        }
        if distance(world.hero.pos, waypoint) >= 0.05
            || !world.nav.is_walkable(world.hero.pos[0], world.hero.pos[1])
        {
            return Err(format!(
                "blocked route to {waypoint:?} at {:?}",
                world.hero.pos
            ));
        }
    }
    Ok(ticks)
}

/// Only count the requested original enemies. Each must die and emit its own
/// event on the same tick. The runtime chooses positions, damage and healing.
fn fight_monsters(world: &mut CombatWorld, first: usize) -> Result<Vec<usize>, String> {
    let remaining: BTreeSet<_> = world.monsters[first..]
        .iter()
        .filter(|m| m.is_alive())
        .map(|m| m.id)
        .collect();
    if remaining.is_empty() || remaining.len() != world.monsters.len() - first {
        return Err("expected distinct live encounter targets".into());
    }
    fight_targets(world, remaining)
}

// The simulator has one active protection slot. Don't replace a live
// shield with the next one, or spend long defensive cooldowns on a healthy
// approach to an ordinary enemy. Only issue normal skill inputs.
fn use_support(hero: &HeroSim, slot: usize, boss: bool) -> bool {
    if !hero.is_skill_ready(slot) {
        return false;
    }
    let skill = &hero.skills[slot];
    let SkillEffect::Buff {
        duration,
        shield_frac,
        ..
    } = skill.effect
    else {
        return true;
    };
    if shield_frac <= 0. {
        return true;
    }
    let cooldown = skill
        .cast(hero.skill_runes[slot])
        .cooldown
        .unwrap_or(skill.cooldown);
    hero.shield_hp <= 0. && (boss || hero.hp < 0.75 * hero.max_hp || cooldown <= duration)
}

// Starting and stopping a channel at the same resource threshold can
// repeatedly cancel the primary before contact and restart the channel
// before its first tick. Finish the swing and then hold through the drain.
fn use_secondary(hero: &HeroSim, distance: f32) -> bool {
    if matches!(hero.state, AnimState::Attack1 | AnimState::Attack2) && !hero.attack_hit_done {
        return false;
    }
    let skill = &hero.skills[1];
    if let SkillEffect::ChannelAoe { range, .. } = skill.effect {
        distance <= range
            && hero.is_skill_ready(1)
            && (hero.state == AnimState::Whirlwind
                || hero.fury >= skill.resource_per_sec.min(hero.max_fury))
    } else {
        distance <= HERO_WW_RANGE && hero.is_skill_ready(1)
    }
}

fn fight_targets(
    world: &mut CombatWorld,
    mut remaining: BTreeSet<u32>,
) -> Result<Vec<usize>, String> {
    let mut deaths = Vec::with_capacity(remaining.len());
    let mut path = Vec::new();
    let mut chasing = None;
    for tick in 0..30 * 240 {
        let hero = &world.hero;
        if !hero.is_alive() {
            break;
        }
        let Some(i) = world.nearest_alive_monster(hero.pos, 10000.) else {
            break;
        };
        let target = &world.monsters[i];
        let d = distance(hero.pos, target.pos);
        if d > HERO_CLEAVE_RANGE
            && (chasing != Some(target.id) || tick % 45 == 0 || path.is_empty())
        {
            path = world.nav.walk_route(hero.pos, target.pos)?;
            path.reverse();
            chasing = Some(target.id);
        }
        while path.last().is_some_and(|p| distance(hero.pos, *p) < 0.85) {
            path.pop();
        }
        let goal = if d > HERO_CLEAVE_RANGE {
            path.last().copied().unwrap_or(target.pos)
        } else {
            target.pos
        };
        let moving = d > HERO_CLEAVE_RANGE * 0.7;
        world.defeated_kinds.clear();
        world.boss_defeated_ids.clear();
        world.step(CombatInput {
            move_x: if moving { goal[0] - hero.pos[0] } else { 0. },
            move_y: if moving { goal[1] - hero.pos[1] } else { 0. },
            cleave_pressed: d <= HERO_CLEAVE_RANGE && tick % 4 == 0,
            cleave_held: d <= HERO_CLEAVE_RANGE,
            whirlwind_held: use_secondary(hero, d),
            skill3_pressed: d < 20. && tick % 45 == 9 && use_support(hero, 3, target.is_boss),
            skill4_pressed: d < 20. && tick % 45 == 16 && use_support(hero, 4, target.is_boss),
            skill5_pressed: d < 20. && tick % 45 == 25 && use_support(hero, 5, target.is_boss),
            potion_pressed: hero.hp < hero.max_hp * 0.55,
            dt: 1. / 30.,
            ..Default::default()
        });
        if !world.nav.is_walkable(world.hero.pos[0], world.hero.pos[1]) {
            return Err("combat bot left the NavMesh".into());
        }
        for m in &world.monsters {
            if m.state != AnimState::Death || !remaining.remove(&m.id) {
                continue;
            }
            if let Some(id) = &m.boss_id {
                if !world.boss_defeated_ids.contains(id) {
                    return Err(format!("missing boss death for {id}"));
                }
            } else if world
                .defeated_sites
                .iter()
                .any(|d| d.monster_id == m.id && d.kind_idx == m.kind_idx)
            {
                deaths.push(m.kind_idx);
            } else {
                let i = world
                    .defeated_kinds
                    .iter()
                    .position(|&k| k == m.kind_idx)
                    .ok_or_else(|| format!("missing death event for {}", m.id))?;
                deaths.push(world.defeated_kinds.swap_remove(i));
            }
        }
        if remaining.is_empty() && world.hero.is_alive() {
            return Ok(deaths);
        }
    }
    Err(format!(
        "combat ended with {} unconfirmed deaths (hero HP {:.0})",
        remaining.len(),
        world.hero.hp
    ))
}

/// Isolated per-archetype diagnostic. A successful trial proves the packed
/// graphics and combat loop work for this actor, never its campaign trigger.
pub(crate) fn test_roster(
    pack: &PackRuntime,
    mut arena: CombatWorld,
    stats: &[MonsterStats],
) -> Result<(), String> {
    use opend3_pack::{ANIM_ATTACK1, ANIM_DEATH, ANIM_IDLE, ANIM_RUN};
    let roster = pack.world.monsters();
    if roster.is_empty() || roster.len() != stats.len() {
        return Err("empty or inconsistent combat roster".into());
    }
    let spawn = arena.hero.pos;
    let dir = crate::areas::dir();
    let loadouts = dir.loadouts(pack);
    let mut victories = 0;
    let mut graphics = 0;
    let mut with_skills = 0;
    let mut destructibles = 0;
    let mut stationary = 0;
    for (idx, actor) in roster.iter().enumerate() {
        let fixed = stats[idx].behavior == opend3_sim::combat::MonsterBehavior::Destructible;
        let required: &[usize] = if fixed {
            destructibles += 1;
            &[ANIM_IDLE, ANIM_DEATH]
        } else if stats[idx].behavior == opend3_sim::combat::MonsterBehavior::StationaryMelee {
            stationary += 1;
            &[ANIM_IDLE, ANIM_ATTACK1, ANIM_DEATH]
        } else {
            &[ANIM_IDLE, ANIM_RUN, ANIM_ATTACK1, ANIM_DEATH]
        };
        let valid = pack.world.read_appearance(actor.app_sno).is_ok()
            && required.iter().all(|&slot| {
                let id = actor.anims[slot];
                id > 0
                    && pack.world.read_clip(actor.app_sno, id).is_ok_and(|clip| {
                        clip.frame_count > 0
                            && clip.fps.is_finite()
                            && clip.fps > 0.
                            && !clip.tracks.is_empty()
                    })
            });
        if valid {
            graphics += 1;
        } else {
            eprintln!("  incomplete visual cycle for {}", actor.id);
        }
        let nav = std::mem::take(&mut arena.nav);
        arena = CombatWorld::new(nav, arena.area_id, spawn, None);
        arena.monster_loadouts.clone_from(&loadouts);
        arena.add_encounter(stats, &[idx], 1);
        match fight_monsters(&mut arena, 0) {
            Ok(ids) if ids == [idx] => victories += 1,
            result => eprintln!("  {} did not emit a matching death: {result:?}", actor.id),
        }
        with_skills += usize::from(!loadouts[idx].is_empty());
    }
    let total = roster.len();
    let report = format!("--test-roster | actors={total} matching_deaths={victories} visual_cycles={graphics} with_skills={with_skills} destructibles={destructibles} stationary={stationary}");
    if victories != total || graphics != total {
        return Err(report);
    }
    println!("PASS {report}");
    Ok(())
}

/// Keep post-encounter minions out of the original objective's death count.
/// Only attack living threats that actually prevent a normal interaction.
fn approach_target(world: &mut CombatWorld, dest: [f32; 3]) -> Result<(usize, usize), String> {
    let mut ticks = 0;
    for cleared in 0..=32 {
        ticks += walk_to(world, dest, |w| !crate::world::can_interact(w))?;
        if !world.hero.is_alive() {
            return Err("hero died before interaction".into());
        }
        if crate::world::can_interact(world) {
            return Ok((ticks, cleared));
        }
        let Some(i) = world.nearest_alive_monster(world.hero.pos, HERO_CLEAVE_RANGE + 2.) else {
            return Err("blocked without an attackable target".into());
        };
        if cleared == 32 {
            break;
        }
        let id = world.monsters[i].id;
        if world.monsters[i].is_boss {
            return Err("active boss blocks interaction".into());
        }
        let defeated = fight_targets(world, BTreeSet::from([id]))?;
        if defeated.len() != 1 {
            return Err("missing blocking monster death".into());
        }
    }
    Err("interaction route still blocked after clearing enemies".into())
}

/// A radius alone can put a target on the far side of a wall. Follow the
/// navigation route until the nearest opponent has a clear melee approach.
fn in_reach(world: &CombatWorld) -> bool {
    let from = world.hero.pos;
    let Some(i) = world.nearest_alive_monster(from, HERO_CLEAVE_RANGE) else {
        return false;
    };
    let to = world.monsters[i].pos;
    let steps = (distance(from, to) / (opend3_formats::NAV_CELL_SIZE * 0.5)).ceil() as usize;
    (1..steps).all(|j| {
        let t = j as f32 / steps as f32;
        world.nav.is_walkable(
            from[0] + (to[0] - from[0]) * t,
            from[1] + (to[1] - from[1]) * t,
        )
    })
}

/// Spawn all sites together, then walk and fight using normal controls. A
/// single swing can defeat several targets, including different archetypes.
fn fight_sites(
    world: &mut CombatWorld,
    log: &mut QuestLog,
    stats: &[MonsterStats],
    actors: &[PackedMonsterArchetype],
    sites: &[KillSite],
) -> Result<(Option<QuestEvent>, usize), String> {
    if sites.is_empty() || !world.defeated_sites.is_empty() {
        return Err("missing quest sites or unconsumed site deaths".into());
    }
    let first = world.monsters.len();
    crate::world::spawn_quest_sites(world, stats, actors, sites)?;
    let expected: BTreeSet<_> = world.monsters[first..]
        .iter()
        .map(|m| (m.id, m.kind_idx))
        .collect();
    let mut ticks = 0;
    for _ in 0..sites.len() + 32 {
        if world.defeated_sites.len() >= sites.len() {
            break;
        }
        let i = world
            .nearest_alive_monster(world.hero.pos, f32::MAX)
            .ok_or("missing live site actor")?;
        let dest = world.monsters[i].pos;
        ticks += walk_to(world, dest, |w| {
            in_reach(w) || w.defeated_sites.len() >= sites.len()
        })?;
        if !world.hero.is_alive() {
            return Err("hero died approaching quest sites".into());
        }
        if !in_reach(world) {
            continue;
        }
        let i = world
            .nearest_alive_monster(world.hero.pos, HERO_CLEAVE_RANGE)
            .ok_or("site actor out of reach")?;
        let id = world.monsters[i].id;
        fight_targets(world, BTreeSet::from([id]))?;
    }
    let deaths: BTreeSet<_> = world
        .defeated_sites
        .iter()
        .map(|d| (d.monster_id, d.kind_idx))
        .collect();
    if deaths != expected || world.defeated_sites.len() != sites.len() {
        return Err(format!(
            "expected {} site deaths, confirmed {}",
            sites.len(),
            deaths.len()
        ));
    }
    let event = crate::world::report_site_deaths(world, log, actors);
    Ok((event, ticks))
}

/// Equip only actual, level-eligible upgrades from loot or quest rewards.
/// Use the same comparison and inventory commands as the client. Do not
/// discard or sell excess gear to make the route succeed.
fn equip_upgrades(world: &mut CombatWorld, ui: &mut UiState) -> Result<usize, String> {
    if !world.hero.is_alive() || ui.is_open() {
        return Ok(0);
    }
    let mut changed = 0;
    // Work backwards: equipping in an empty slot shifts the rest of the bag.
    for index in (0..world.hero.inventory.bag.len()).rev() {
        let h = &world.hero;
        let candidate = &h.inventory.bag[index];
        if u32::from(candidate.req_level) > h.level {
            continue;
        }
        let delta = h.compare_item(candidate);
        if !delta.is_net_upgrade()
            || delta.dmg_pct < 0.
            || delta.tough_pct < 0.
            || delta.recov_pct < 0.
        {
            continue;
        }
        let uid = candidate.uid;
        let count = |w: &CombatWorld| {
            w.hero.inventory.equipped.iter().flatten().count() + w.hero.inventory.bag.len()
        };
        let before = count(world);
        ui.open(UiPanel::Inventory, world);
        ui.toggle_tab(world);
        for _ in 0..index / 2 {
            ui.move_cursor(0, 1, world);
        }
        if index % 2 == 1 {
            ui.move_cursor(1, 0, world);
        }
        if ui.cursor != index {
            return Err(format!("inventory did not select item {uid}"));
        }
        ui.confirm(world);
        ui.close();
        if !world
            .hero
            .inventory
            .equipped
            .iter()
            .flatten()
            .any(|it| it.uid == uid)
            || count(world) != before
        {
            return Err(format!(
                "equipment transaction lost or failed to equip item {uid}"
            ));
        }
        changed += 1;
    }
    Ok(changed)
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
        if !self.area.is_empty() {
            self.ui.open(UiPanel::WorldMap, &mut self.world);
            self.ui.cursor = world_map_cursor(&self.ui, &self.area);
            let desired = world_map_cursor(&self.ui, area);
            for _ in 0..self.ui.world_nodes.len() {
                if self.ui.cursor == desired {
                    break;
                }
                let dir = if self.ui.cursor < desired { 1 } else { -1 };
                self.ui.move_cursor(dir, 0, &self.world);
            }
            self.ui.confirm(&mut self.world);
            if self.ui.pending_area_teleport.take().as_deref() != Some(area) {
                self.t
                    .problems
                    .push(format!("world map did not select `{area}`"));
                return None;
            }
            *self.t.actions.entry("map_selections").or_default() += 1;
        }
        crate::areas::dir().set_seed(area, self.seed);
        let ok = match prepare_area_with_seed(self.source, area, true, self.seed) {
            Ok(meta) => match meta.nav.find_spawn(meta.spawn_hint) {
                Some(spawn) if meta.nav.is_walkable(spawn[0], spawn[1]) => {
                    self.npcs = self.npcs_base.to_vec();
                    self.gizmos = self.gizmos_base.to_vec();
                    place_unanchored(
                        &mut self.npcs,
                        &mut self.gizmos,
                        area,
                        &meta.nav,
                        spawn,
                        &meta.tiles,
                    );
                    if let Err(e) = meta
                        .nav
                        .component(spawn)
                        .map_err(String::from)
                        .and_then(|c| validate_actors(&c, area, &self.npcs, &self.gizmos))
                    {
                        self.t.problems.push(format!("{area}: {e}"));
                    }
                    let mut next = CombatWorld::new(
                        meta.nav,
                        area.into(),
                        spawn,
                        Some(self.world.hero.clone()),
                    );
                    next.set_safe(crate::areas::dir().flags(area).safe);
                    if let Err(e) =
                        crate::world::load_quest_props(&mut next, &qlog.story, &self.gizmos)
                    {
                        self.t.problems.push(e);
                    }
                    next.monster_loadouts = crate::areas::dir().loadouts(self.pack);
                    next.drop_policy = self.world.drop_policy.clone();
                    next.exp_table = std::mem::take(&mut self.world.exp_table);
                    next.item_templates = std::mem::take(&mut self.world.item_templates);
                    next.affix_defs = std::mem::take(&mut self.world.affix_defs);
                    next.gem_defs = std::mem::take(&mut self.world.gem_defs);
                    self.world = next;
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

    fn approach(&mut self, log: &QuestLog, id: &str, talk: bool) -> Result<(), String> {
        let area = &self.area;
        let location = if talk {
            self.npcs
                .iter()
                .find(|n| &n.area_id == area && n.id == id)
                .map(|n| n.pos)
        } else {
            self.gizmos
                .iter()
                .find(|g| &g.area_id == area && g.id == id)
                .map(|g| g.pos)
        }
        .ok_or_else(|| format!("missing target {id} in {area}"))?;
        let selects = |p| match interaction_at(&self.npcs, &self.gizmos, area, p, log) {
            Some(Interaction::Npc(n)) => talk && n.id == id,
            Some(Interaction::Gizmo(g)) => !talk && g.id == id,
            None => false,
        };
        let target = if selects(location) {
            location
        } else {
            self.world
                .nav
                .component(self.world.hero.pos)?
                .nearest_where([location[0], location[1]], |p| {
                    distance(p, location) < 18. && selects(p)
                })
                .ok_or_else(|| format!("{id} is shadowed by another target in {area}"))?
        };
        let (ticks, cleared) = approach_target(&mut self.world, target)?;
        if cleared > 0 {
            *self.t.actions.entry("cleared_blockers").or_default() += cleared;
        }
        if !crate::world::can_interact(&self.world) {
            return Err(format!("{id} in {area}: interaction blocked by combat"));
        }
        if !selects(self.world.hero.pos) {
            return Err(format!("wrong interaction at {id} in {area}"));
        }
        while self.world.try_pickup_nearest_item(14.) {
            let item = self
                .world
                .hero
                .inventory
                .bag
                .last()
                .ok_or("pickup missing from inventory")?;
            if !self.world.item_templates.iter().any(|t| {
                t.usable
                    && t.id == item.template_id
                    && t.item_level == item.item_level
                    && t.req_level <= self.world.hero.level as u16
            }) {
                return Err(format!(
                    "pickup {} not eligible in the loaded catalog",
                    item.template_id
                ));
            }
            *self.t.actions.entry("loot_picked").or_default() += 1;
        }
        *self.t.actions.entry("walk_ticks").or_default() += ticks;
        *self.t.actions.entry("in_range").or_default() += 1;
        Ok(())
    }

    fn fight(
        &mut self,
        qlog: &mut QuestLog,
        request: &SpawnRequest,
    ) -> Result<Option<QuestEvent>, String> {
        let world = &mut self.world;
        let changed = equip_upgrades(world, &mut self.ui)?;
        *self.t.actions.entry("equipped").or_default() += changed;
        let first = world.monsters.len();
        let pool = area_monster_pool(self.pack, &self.area);
        let archetypes = self.pack.world.monsters();
        let (allowed, count) = match request {
            SpawnRequest::Actor(id) => {
                if let Some(boss) = self.bosses.iter().find(|b| &b.id == id) {
                    if !pool.is_empty() {
                        world.set_minion_pool(&self.monster_stats, &pool);
                    }
                    spawn_configured_boss(world, Some(boss));
                    fight_monsters(world, first)?;
                    let defeated = world
                        .boss_defeated_ids
                        .iter()
                        .find(|bid| *bid == id)
                        .ok_or_else(|| format!("no matching boss death {id}"))?;
                    *self.t.actions.entry("kill_boss").or_default() += 1;
                    println!(
                        "  combat boss `{defeated}` @ {} hero_level={}",
                        self.area, world.hero.level
                    );
                    return Ok(qlog.on_defeats(&self.area, 1, std::iter::once(defeated.as_str())));
                }
                let idx = archetypes
                    .iter()
                    .position(|m| &m.id == id)
                    .ok_or("unknown packed actor")?;
                (vec![idx], 1)
            }
            SpawnRequest::Wave(n) => (pool, *n as usize),
            SpawnRequest::Site(_) => return Err("site actors require a group".into()),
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
        if world.monsters.len() != first + count
            || world.monsters[first..]
                .iter()
                .any(|m| !allowed.contains(&m.kind_idx))
        {
            return Err(format!(
                "expected {count} matching enemies, spawned {}",
                world.monsters.len().saturating_sub(first)
            ));
        }
        let deaths = fight_monsters(world, first)?;
        println!(
            "  combat {request:?} @ {} deaths={}",
            self.area,
            deaths.len()
        );
        match request {
            SpawnRequest::Site(_) => unreachable!(),
            SpawnRequest::Actor(id) => {
                let actor = deaths
                    .first()
                    .and_then(|&idx| archetypes.get(idx))
                    .filter(|m| &m.id == id)
                    .ok_or("wrong actor death")?;
                *self.t.actions.entry("kill_actor").or_default() += 1;
                Ok(qlog.on_defeats(&self.area, 1, std::iter::once(actor.id.as_str())))
            }
            SpawnRequest::Wave(_) => {
                *self.t.actions.entry("kill_wave").or_default() += 1;
                *self.t.actions.entry("wave_deaths").or_default() += deaths.len();
                Ok(qlog.on_defeats(
                    &self.area,
                    deaths.len() as u32,
                    deaths.iter().map(|&i| archetypes[i].id.as_str()),
                ))
            }
        }
    }

    fn destroy_target(&mut self, log: &mut QuestLog) -> Result<Option<QuestEvent>, String> {
        let world = &mut self.world;
        world.sync_quest_props(log);
        let target = world
            .interact_props
            .iter()
            .find(|p| !p.opened && p.quest_marker.is_some())
            .ok_or("missing active destructible")?;
        let pos = target.pos;
        let key = target.quest_marker.clone().unwrap();
        if log.wants_gizmo(&key)
            || !self
                .pack
                .world
                .read_appearance(target.app_sno)
                .is_ok_and(|a| !a.submeshes.is_empty())
        {
            return Err(format!("invalid destructible {key}"));
        }
        let ticks = walk_to(world, pos, |w| {
            !w.destroyed_markers.is_empty() || distance(w.hero.pos, pos) < 5.
        })?;
        *self.t.actions.entry("walk_ticks").or_default() += ticks;
        for _ in 0..300 {
            if !world.destroyed_markers.is_empty() {
                break;
            }
            world.step(CombatInput {
                cleave_pressed: true,
                cleave_held: true,
                dt: 1. / 30.,
                ..Default::default()
            });
        }
        let hits = std::mem::take(&mut world.destroyed_markers);
        if hits.is_empty()
            || !world.hero.is_alive()
            || !hits.iter().all(|id| log.wants_destruction(&self.area, id))
        {
            return Err(format!("missing damage event for {key}"));
        }
        *self.t.actions.entry("destroyed_props").or_default() += hits.len();
        println!(
            "  break {} @ {} hits={} ticks={ticks}",
            hits.join(","),
            self.area,
            hits.len()
        );
        Ok(log.on_destroyed(&self.area, hits.iter().map(String::as_str)))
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
        if qlog.step_id == opend3_sim::story::ENTRY_STEP {
            println!(
                "  quest entry {} {:?} objective={} conversation={} area={}",
                qlog.active_quest()?.sno,
                o.kind,
                o.id,
                o.conversation,
                o.area
            );
        }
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
        if o.kind == ObjectiveKind::Trigger {
            if let Some(gizmo) = self
                .gizmos
                .iter()
                .find(|g| g.id == gid && g.area_id == area && !g.volumes.is_empty())
            {
                let inside =
                    |w: &CombatWorld| crate::world::active_volume(&self.gizmos, w, qlog).is_some();
                let ticks = match walk_to(&mut self.world, gizmo.pos, inside) {
                    Ok(n) => n,
                    Err(e) => {
                        self.t.problems.push(e);
                        return None;
                    }
                };
                let Some(hit) = crate::world::active_volume(&self.gizmos, &self.world, qlog) else {
                    self.t
                        .problems
                        .push(format!("no volume entered at {gid} in {area}"));
                    return None;
                };
                *self.t.actions.entry("walk_ticks").or_default() += ticks;
                *self.t.actions.entry("entered_trigger").or_default() += 1;
                println!("  volume {} @ {} ticks={ticks}", hit.id, area);
                return qlog.on_trigger(&hit.id);
            }
        }
        if matches!(
            o.kind,
            ObjectiveKind::Talk
                | ObjectiveKind::Interact
                | ObjectiveKind::Trigger
                | ObjectiveKind::CollectItem
        ) {
            let talk = o.kind == ObjectiveKind::Talk;
            if let Err(e) = self.approach(qlog, if talk { target } else { &gid }, talk) {
                self.t.problems.push(e);
                return None;
            }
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
                let lines = conv_lines(story, o.conversation, self.world.hero.class, &self.npcs);
                if lines.is_empty() {
                    self.t
                        .problems
                        .push(format!("conversation {} has no lines", o.conversation));
                    return None;
                }
                // Compare the actual playback key and visible subtitle on every
                // advance, including the voice the client plays when opening.
                let mut selected = qlog
                    .start_dialogue(lines, Some(target.clone()))
                    .map(str::to_owned);
                while let Some(line) = qlog.current_dialogue_line() {
                    if line.text.trim().is_empty()
                        || selected.as_deref().unwrap_or_default() != line.voice_key
                    {
                        self.t.problems.push(format!(
                            "conversation {} subtitle/voice selection mismatch",
                            o.conversation
                        ));
                        return None;
                    }
                    self.t.lines += 1;
                    if let Some(key) = selected.as_ref() {
                        self.t.voiced += 1;
                        if let Some(audio) = &self.pack.audio {
                            let decoded = audio.read(key).map_err(|e| e.to_string()).and_then(
                                |(codec, data)| {
                                    crate::audio::decode_packed_audio_clip(codec, &data)
                                },
                            );
                            if !decoded.is_ok_and(|clip| {
                                clip.samples.len() >= 128 && crate::audio::clip_rms(&clip) > 1e-5
                            }) {
                                self.t.problems.push(format!(
                                    "conversation {} cannot play `{key}`",
                                    o.conversation
                                ));
                                return None;
                            }
                            self.t.audio_checked += 1;
                        }
                    }
                    selected = qlog.advance_dialogue().1;
                }
                let npc = qlog.pending_talk_npc.take()?;
                *self.t.actions.entry("talk").or_default() += 1;
                if qlog.step_id == opend3_sim::story::ENTRY_STEP {
                    *self.t.actions.entry("entry_talk").or_default() += 1;
                }
                qlog.on_talk_npc(&npc)
            }
            ObjectiveKind::EnterArea => None, // travel already dispatched the event once
            ObjectiveKind::EnterScene => {
                let scene = o.scene?;
                let Some(dest) = scene.reachable_point(&self.world.nav, self.world.hero.pos) else {
                    self.t
                        .problems
                        .push(format!("unreachable {target} in {area}"));
                    return None;
                };
                let ticks = match walk_to(&mut self.world, dest, |w| {
                    scene.contains(&w.nav, w.hero.pos)
                }) {
                    Ok(n) => n,
                    Err(e) => {
                        self.t.problems.push(e);
                        return None;
                    }
                };
                if !self.world.hero.is_alive()
                    || !scene.contains(&self.world.nav, self.world.hero.pos)
                {
                    self.t
                        .problems
                        .push(format!("failed to enter {target} in {area}"));
                    return None;
                }
                *self.t.actions.entry("walk_ticks").or_default() += ticks;
                *self.t.actions.entry("entered_scene").or_default() += 1;
                println!(
                    "  entered {target} @ {area} ticks={ticks} pos={:?}",
                    self.world.hero.pos
                );
                qlog.on_scene_position(&area, &self.world.nav, self.world.hero.pos)
            }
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
            ObjectiveKind::DestroyProp => match self.destroy_target(qlog) {
                Ok(event) => event,
                Err(e) => {
                    self.t.problems.push(e);
                    None
                }
            },
            ObjectiveKind::KillActor | ObjectiveKind::KillCount => {
                self.spawns.extend(qlog.take_spawns(&area));
                if !o.sites.is_empty() {
                    let sites: Vec<_> = self
                        .spawns
                        .extract_if(.., |req| matches!(req, SpawnRequest::Site(_)))
                        .map(|req| match req {
                            SpawnRequest::Site(site) => site,
                            _ => unreachable!(),
                        })
                        .collect();
                    let result =
                        equip_upgrades(&mut self.world, &mut self.ui).and_then(|changed| {
                            *self.t.actions.entry("equipped").or_default() += changed;
                            fight_sites(
                                &mut self.world,
                                qlog,
                                &self.monster_stats,
                                self.pack.world.monsters(),
                                &sites,
                            )
                        });
                    return match result {
                        Ok((event, ticks)) => {
                            *self.t.actions.entry("site_walk_ticks").or_default() += ticks;
                            *self.t.actions.entry("walk_ticks").or_default() += ticks;
                            *self.t.actions.entry("site_kills").or_default() += sites.len();
                            *self.t.actions.entry("kill_actor").or_default() += sites.len();
                            println!(
                                "  combat sites @ {area} deaths={} walk_ticks={ticks}",
                                sites.len()
                            );
                            event
                        }
                        Err(e) => {
                            self.t.problems.push(format!("quest sites in {area}: {e}"));
                            None
                        }
                    };
                }
                let i = self.spawns.iter().position(|req| match req {
                    SpawnRequest::Site(_) => false,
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
            ObjectiveKind::Scripted | ObjectiveKind::QuestCompleted => None,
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
    if w.area_id != area {
        return Err("save area differs from actual campaign map".into());
    }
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
    world: CombatWorld,
    check_rewards: bool,
    prior: Option<&opend3_sim::save::SaveData>,
) -> Result<opend3_sim::save::SaveData, String> {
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
        world,
        ui: UiState::new(),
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
    d.ui.world_nodes = pack.catalog.world_nodes();
    println!(
        "--test-story input driver (hero level {}, world map, walk routes, quest encounters, audio={})",
        d.world.hero.level,
        if pack.audio.is_some() { "present" } else { "absent" }
    );
    let total = selected.quests.len();
    let mut qlog = QuestLog::new(selected);
    qlog.rewards = Some(pack.catalog.drop_policy()?.quest_rewards);
    if let Some(save) = prior {
        qlog.restore_completed(&save.completed_quests);
        if d.world.hero.inventory != save.inventory
            || d.world.hero.level != save.level
            || d.world.hero.kills != save.kills
            || d.world.hero.xp != save.xp
            || d.world.hero.class.id() != save.hero_class
        {
            return Err("campaign transition changed hero or inventory".into());
        }
        println!(
            "  handoff prior_quests={} level={} kills={} gold={} bag={}",
            qlog.completed.len(),
            save.level,
            save.kills,
            save.inventory.gold,
            save.inventory.bag.len()
        );
    }
    let previous = qlog.completed.len();
    let mut payouts = 0;
    let mut checkpoints = 0;
    let arrival = d.travel(&mut qlog, &start);
    payouts += verify_progress(&mut d.world, &qlog, &d.area, arrival.as_ref())?;
    checkpoints += 1;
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
        if !d.t.problems.is_empty() {
            break;
        }
        payouts += verify_progress(&mut d.world, &qlog, &d.area, ev.as_ref())?;
        checkpoints += 1;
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
    let completed = qlog.completed.len().saturating_sub(previous);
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
        if check_rewards && d.t.audio_checked != d.t.voiced {
            return Err(format!(
                "--test-quest requires all selected voice clips: {}/{}",
                d.t.audio_checked, d.t.voiced
            ));
        }
        if check_rewards {
            if payouts != total {
                return Err(format!("verified {payouts}/{total} quest rewards"));
            }
            println!("PASS --test-quest | rewards={payouts} checkpoint_roundtrips={checkpoints}");
        }
        println!(
            "PASS --test-story input driver | {summary} hero_level={} kills={}",
            d.world.hero.level, d.world.hero.kills
        );
        Ok(crate::world::hero_snapshot(&d.world, &qlog, false))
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
    fn step_speaker_is_visible_and_selectable_only_for_the_active_talk() {
        use opend3_sim::story::{Objective, ObjectiveSet, Quest, Step};
        let person = PackedTownNpc {
            area_id: "town".into(),
            id: "guide".into(),
            name: String::new(),
            title: String::new(),
            role: opend3_pack::npc_role::STEP_SPEAKER,
            pos: [0.; 3],
            yaw: 0.,
            app_sno: 4,
            idle_anim_sno: 7,
        };
        let step = |id, next_step, kind, target: &str, conversation| Step {
            id,
            title: String::new(),
            area: "town".into(),
            sets: vec![ObjectiveSet {
                next_step,
                objectives: vec![Objective {
                    id,
                    kind,
                    target: target.into(),
                    area: "town".into(),
                    needed: 1,
                    optional: false,
                    scene: None,
                    sites: Vec::new(),
                    approximation: String::new(),
                    conversation,
                    text: String::new(),
                }],
            }],
        };
        let mut log = QuestLog::new(Story {
            quests: vec![Quest {
                sno: 1,
                id: "leave".into(),
                act: 1,
                title: String::new(),
                description: String::new(),
                first_step: 1,
                steps: vec![
                    step(1, 2, ObjectiveKind::Talk, "guard", 8),
                    step(2, -1, ObjectiveKind::Talk, "guide", 10),
                ],
            }],
            ..Story::default()
        });
        let observer = PackedTownNpc {
            id: opend3_pack::npc_role::observer_id("bystander", 1, 2),
            role: opend3_pack::npc_role::STEP_OBSERVER,
            ..person.clone()
        };
        let check = |log: &QuestLog, shown| {
            assert_eq!(crate::world::npc_visible(&observer, log), shown);
            assert!(!log.observing_step(2, 2, "town"));
            assert!(
                interaction_at(std::slice::from_ref(&observer), &[], "town", [0.; 3], log)
                    .is_none()
            );
            assert_eq!(crate::world::npc_visible(&person, log), shown);
            let near =
                |x| interaction_at(std::slice::from_ref(&person), &[], "town", [x, 0., 0.], log);
            assert_eq!(matches!(near(0.), Some(Interaction::Npc(_))), shown);
            assert!(near(18.).is_none());
        };
        log.on_enter_area("town");
        check(&log, false);
        assert!(log.on_talk_npc("guide").is_none());
        assert!(log.on_talk_npc("guard").is_some());
        check(&log, true);
        log.on_enter_area("camp");
        check(&log, false);
        assert!(log.on_talk_npc("guide").is_none());
        log.on_enter_area("town");
        assert_eq!(log.talk_conversation("guide"), Some(10));
        assert!(matches!(
            log.on_talk_npc("guide"),
            Some(QuestEvent::QuestCompleted { .. })
        ));
        assert!(log.on_talk_npc("guide").is_none());
        check(&log, false);
    }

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
            volumes: vec![],
        };
        let authored = [1.1, 0.6, 4.];
        let mut gizmos = [gizmo(authored), gizmo([f32::NAN; 3]), gizmo([90., 1., 4.])];
        assert!(validate_actors(&component, "a", &npcs, &[]).is_err());
        place_unanchored(&mut npcs, &mut gizmos, "a", &nav, spawn, &[]);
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
        world
    }

    fn site_encounter() -> (
        CombatWorld,
        QuestLog,
        Vec<MonsterStats>,
        Vec<PackedMonsterArchetype>,
        Vec<KillSite>,
    ) {
        use opend3_sim::story::{Objective, ObjectiveSet, Quest, Step};
        let mut world = encounter(0, 1.);
        world.hero.pos = [11.25, 11.25, 0.];
        // A wall runs almost to the far edge. The nearest origin is within
        // attack range in XY but must be approached through the distant gap.
        for row in 0..40 {
            world.nav.tiles[0].squares[row * 48 + 6] = NavGridSquare::default();
        }
        let objective = |id, actor: &str, sites: Vec<[f32; 3]>| Objective {
            id,
            kind: ObjectiveKind::KillActor,
            area: "test".into(),
            target: actor.into(),
            needed: sites.len() as u32,
            sites,
            scene: None,
            approximation: String::new(),
            optional: false,
            conversation: -1,
            text: String::new(),
        };
        let objectives = vec![
            objective(
                11,
                "guard",
                (0..7)
                    .map(|i| [21.25, 11.25 + 10. * i as f32, 0.])
                    .collect(),
            ),
            objective(12, "archer", vec![[91.25, 11.25, 0.]]),
        ];
        let mut log = QuestLog::new(Story {
            quests: vec![Quest {
                sno: 77,
                id: "sites".into(),
                act: 1,
                title: String::new(),
                description: String::new(),
                first_step: 3,
                steps: vec![Step {
                    id: 3,
                    title: String::new(),
                    area: "test".into(),
                    sets: vec![ObjectiveSet {
                        next_step: -1,
                        objectives,
                    }],
                }],
            }],
            ..Story::default()
        });
        log.on_enter_area("test");
        let sites = log
            .take_spawns("test")
            .into_iter()
            .map(|req| match req {
                SpawnRequest::Site(site) => site,
                _ => panic!(),
            })
            .collect();
        let stats = vec![
            MonsterStats {
                max_hp: 1.,
                radius: 1.,
                ..Default::default()
            };
            2
        ];
        let actors = ["guard", "archer"]
            .map(|id| PackedMonsterArchetype {
                id: id.into(),
                name: id.into(),
                app_sno: 1,
                weapon_app_sno: -1,
                anims: [-1; 8],
                max_hp: 1.,
                damage: 0.,
                move_speed: 0.,
                radius: 1.,
                aggro_range: 0.,
                attack_range: 0.,
                xp: 0,
            })
            .to_vec();
        (world, log, stats, actors, sites)
    }

    #[test]
    fn quest_sites_follow_a_real_detour_and_confirm_all_eight_instances() {
        let (mut world, mut log, stats, actors, sites) = site_encounter();
        let (event, ticks) = fight_sites(&mut world, &mut log, &stats, &actors, &sites).unwrap();
        assert!(matches!(event, Some(QuestEvent::QuestCompleted { .. })));
        assert!(
            ticks > 120,
            "expected a substantial detour, walked {ticks} ticks"
        );
        assert!(world.hero.pos[0] > 15.);
        assert_eq!(world.hero.kills, 8);
        assert!(world.defeated_sites.is_empty());
        assert!(log.take_spawns("test").is_empty());
    }

    #[test]
    fn site_spawns_are_atomic_and_ignore_an_identical_ambient_actor() {
        use crate::world::{report_site_deaths, spawn_quest_sites};
        let (mut world, mut log, stats, actors, sites) = site_encounter();
        assert!(spawn_quest_sites(&mut world, &stats, &actors[..1], &sites).is_err());
        world.area_id = "wrong".into();
        assert!(spawn_quest_sites(&mut world, &stats, &actors, &sites).is_err());
        world.area_id = "test".into();
        let key = 4 * 48 + 36;
        let cell = world.nav.tiles[0].squares[key];
        world.nav.tiles[0].squares[key] = NavGridSquare::default();
        assert!(spawn_quest_sites(&mut world, &stats, &actors, &sites).is_err());
        world.nav.tiles[0].squares[key] = cell;
        assert!(world.monsters.is_empty());
        world.add_encounter(&stats, &[0], 1);
        assert_eq!(fight_monsters(&mut world, 0).unwrap(), [0]);
        assert!(world.defeated_sites.is_empty());
        assert!(log.on_defeats("test", 1, ["guard"].into_iter()).is_none());
        assert_eq!(log.progress_total(), 0);
        let first = world.monsters.len();
        spawn_quest_sites(&mut world, &stats, &actors, &sites).unwrap();
        assert!(spawn_quest_sites(&mut world, &stats, &actors, &sites).is_err());
        assert_eq!(world.monsters.len(), first + 8);
        for (m, site) in world.monsters[first..].iter().zip(&sites) {
            assert_eq!(m.pos, site.position());
            assert_eq!(m.home_pos, site.position());
            assert_eq!(actors[m.kind_idx].id, site.actor());
            assert!(!m.is_elite);
        }
        let originals: Vec<_> = world.monsters[first..]
            .iter()
            .map(|m| (m.id, m.home_pos))
            .collect();
        world.spawn_wave_filtered(&stats, &[0], 1);
        assert!(originals
            .iter()
            .all(|(id, _)| world.monsters.iter().any(|m| m.id == *id)));
        // Stop after the first actual site death. An area attack may take
        // more than one member, even if it was aimed at an ambient actor.
        for _ in 0..2 {
            let i = world
                .nearest_alive_monster(world.hero.pos, f32::MAX)
                .unwrap();
            let target = world.monsters[i].id;
            fight_targets(&mut world, BTreeSet::from([target])).unwrap();
            if !world.defeated_sites.is_empty() {
                break;
            }
        }
        let survivors: Vec<_> = originals
            .iter()
            .filter(|(id, _)| !world.defeated_sites.iter().any(|d| d.monster_id == *id))
            .map(|(_, pos)| *pos)
            .collect();
        assert!((1..8).contains(&survivors.len()));
        assert!(report_site_deaths(&mut world, &mut log, &actors).is_none());
        let save = crate::world::hero_snapshot(&world, &log, false);
        let copy = opend3_sim::save::SaveData::from_json(&save.to_json()).unwrap();
        let mut resumed = QuestLog::new(log.story);
        assert!(resumed.restore_checkpoint(&copy.quest_checkpoint.unwrap(), "test"));
        let remaining: Vec<_> = resumed
            .take_spawns("test")
            .into_iter()
            .map(|r| match r {
                SpawnRequest::Site(s) => s.position(),
                _ => panic!(),
            })
            .collect();
        assert_eq!(resumed.progress_total() as usize + remaining.len(), 8);
        assert_eq!(remaining, survivors);
    }

    #[test]
    fn a_channel_finishes_its_tick_without_interrupting_the_builder() {
        let mut w = encounter(0, 1.);
        let h = &mut w.hero;
        h.state = AnimState::Attack1;
        h.fury = 40.;
        h.attack_hit_done = false;
        assert!(!use_secondary(h, 5.));
        h.attack_hit_done = true;
        assert!(use_secondary(h, 5.));
        h.fury = 10.;
        assert!(!use_secondary(h, 5.));
        h.state = AnimState::Whirlwind;
        assert!(use_secondary(h, 5.));
        assert!(!use_secondary(h, 100.));
    }

    #[test]
    fn preserve_long_defensive_cooldowns_and_avoid_overwriting_shields() {
        let mut w = encounter(0, 1.);
        let h = &mut w.hero;
        h.skills[4].effect = SkillEffect::Buff {
            duration: 6.,
            dmg_bonus: 0.,
            armor_bonus: 0.,
            speed_bonus: 0.,
            shield_frac: 0.25,
        };
        h.skills[4].casts[0].cost = Some(0.);
        h.skills[4].casts[0].cooldown = Some(30.);
        h.hp = h.max_hp;
        assert!(!use_support(h, 4, false));
        assert!(use_support(h, 4, true));
        h.hp *= 0.5;
        assert!(use_support(h, 4, false));
        h.shield_hp = 1.;
        assert!(!use_support(h, 4, true));
        h.shield_hp = 0.;
        h.skill_cds[4] = 2.;
        assert!(!use_support(h, 4, true));
    }

    #[test]
    fn short_final_approach_advances_time_while_movement_is_locked() {
        let mut world = encounter(0, 1.);
        let [x, y, z] = world.hero.pos;
        world.hero.pos = [x + 0.056, y, z];
        world.hero.root_timer = 0.60;
        let ticks = walk_to(&mut world, [x, y, z], |_| false).unwrap();
        assert!(ticks >= 18);
        assert_eq!(world.hero.root_timer, 0.);
        assert!(distance(world.hero.pos, [x, y, z]) < 0.05);
        world.hero.pos = [x + 0.056, y, z];
        world.hero.root_timer = 10.;
        assert!(walk_to(&mut world, [x, y, z], |_| false).is_err());
    }

    #[test]
    fn combat_breaks_only_active_markers_and_resume_keeps_the_survivor() {
        use crate::world::load_quest_props;
        use opend3_sim::story::{Objective, ObjectiveSet, Quest, Step};
        let story = Story {
            quests: vec![Quest {
                id: "q".into(),
                sno: 1,
                act: 1,
                title: String::new(),
                description: String::new(),
                first_step: 1,
                steps: vec![Step {
                    id: 1,
                    title: String::new(),
                    area: "test".into(),
                    sets: vec![ObjectiveSet {
                        next_step: -1,
                        objectives: vec![Objective {
                            id: 2,
                            kind: ObjectiveKind::DestroyProp,
                            scene: None,
                            sites: Vec::new(),
                            area: "test".into(),
                            target: "target".into(),
                            needed: 2,
                            optional: false,
                            approximation: String::new(),
                            conversation: -1,
                            text: String::new(),
                        }],
                    }],
                }],
            }],
            conversations: vec![],
        };
        let mut world = encounter(0, 1.);
        let [x, y, z] = world.hero.pos;
        let marker = |index, pos| PackedGizmo {
            id: format!("target#{index}"),
            area_id: "test".into(),
            name: String::new(),
            pos,
            app_sno: 42,
            volumes: vec![],
        };
        let props = [marker(1, [x - 41., y, z]), marker(2, [x + 5., y, z])];
        assert!(load_quest_props(&mut encounter(0, 1.), &story, &props[..1]).is_err());
        let duplicate = [props[0].clone(), props[1].clone(), props[1].clone()];
        assert!(load_quest_props(&mut encounter(0, 1.), &story, &duplicate).is_err());
        load_quest_props(&mut world, &story, &props).unwrap();
        let mut log = QuestLog::new(story.clone());
        world.sync_quest_props(&log);
        assert!(world.interact_props.iter().all(|p| p.opened));
        log.on_enter_area("test");
        world.sync_quest_props(&log);
        for _ in 0..60 {
            world.step(CombatInput {
                cleave_held: true,
                cleave_pressed: true,
                dt: 1. / 30.,
                ..Default::default()
            });
            if !world.destroyed_markers.is_empty() {
                break;
            }
        }
        assert_eq!(world.destroyed_markers, ["target#2"]);
        assert!(log
            .on_destroyed("test", world.destroyed_markers.iter().map(String::as_str))
            .is_none());
        let saved = log.checkpoint().unwrap();
        let mut resumed = QuestLog::new(story);
        assert!(resumed.restore_checkpoint(&saved, "test"));
        world.sync_quest_props(&resumed);
        assert!(!world.interact_props[0].opened && world.interact_props[1].opened);
        assert!(world.drops.is_empty() && world.recent_kills == 0);
    }

    #[test]
    fn movement_enters_only_the_active_reachable_instance_of_a_trigger() {
        use crate::world::active_volume;
        use opend3_pack::trigger::{TriggerShape, TriggerVolume};
        use opend3_sim::story::{Objective, ObjectiveSet, Quest, Step};
        let mut world = encounter(0, 1.);
        let start = world.hero.pos;
        let mut log = QuestLog::new(Story {
            quests: vec![Quest {
                id: "q".into(),
                sno: 1,
                act: 1,
                title: "q".into(),
                description: String::new(),
                first_step: 1,
                steps: vec![Step {
                    id: 1,
                    title: "step".into(),
                    area: "test".into(),
                    sets: vec![ObjectiveSet {
                        next_step: -1,
                        objectives: vec![Objective {
                            id: 1,
                            kind: ObjectiveKind::Trigger,
                            scene: None,
                            sites: Vec::new(),
                            target: "arch".into(),
                            area: "test".into(),
                            needed: 1,
                            optional: false,
                            approximation: String::new(),
                            conversation: -1,
                            text: String::new(),
                        }],
                    }],
                }],
            }],
            conversations: vec![],
        });
        log.on_enter_area("test");
        let zone = TriggerVolume {
            scene: 8,
            center: [5., 5., 0.],
            shape: TriggerShape::Circle(4.),
        };
        let gz = PackedGizmo {
            id: "arch".into(),
            area_id: "test".into(),
            name: "arch".into(),
            app_sno: -1,
            pos: [f32::NAN; 3],
            volumes: vec![zone],
        };
        let mut missing = [gz.clone()];
        place_unanchored(
            &mut [],
            &mut missing,
            "test",
            &world.nav,
            start,
            &[(7, [10., 10.])],
        );
        assert!(missing[0].volumes.is_empty());
        let mut placed = [gz];
        place_unanchored(
            &mut [],
            &mut placed,
            "test",
            &world.nav,
            start,
            &[(8, [10., 10.]), (8, [500., 1.])],
        );
        assert_eq!(placed[0].volumes.len(), 1);
        assert_eq!(placed[0].volumes[0].center, [15., 15., 0.]);
        assert!(active_volume(&placed, &world, &log).is_none());
        let ticks = walk_to(&mut world, placed[0].pos, |w| {
            active_volume(&placed, w, &log).is_some()
        })
        .unwrap();
        assert!(ticks > 0);
        assert!(interaction_at(&[], &placed, "test", world.hero.pos, &log).is_none());
        assert!(active_volume(&placed, &world, &log).is_some());
        world.hero.hp = 0.;
        assert!(active_volume(&placed, &world, &log).is_none());
        world.hero.hp = 1.;
        log.on_enter_area("other");
        assert!(active_volume(&placed, &world, &log).is_none());
        log.on_enter_area("test");
        assert!(matches!(
            log.on_trigger("arch"),
            Some(QuestEvent::QuestCompleted { .. })
        ));
        assert!(active_volume(&placed, &world, &log).is_none());
        assert!(log.on_trigger("arch").is_none());
    }

    #[test]
    fn interaction_requires_beating_blockers_and_returning_to_the_target() {
        let mut world = encounter(1, 1.);
        let start = world.hero.pos;
        let offset = if start[0] < 55. { 1. } else { -1. };
        world.monsters[0].pos = [start[0] + offset * 2., start[1], start[2]];
        let goal = [start[0] + offset * 15., start[1], start[2]];
        assert!(!crate::world::can_interact(&world));
        let (ticks, cleared) = approach_target(&mut world, goal).unwrap();
        assert_eq!((cleared, world.hero.kills), (1, 1));
        assert!(ticks > 0 && distance(world.hero.pos, goal) < 0.05);
        assert!(crate::world::can_interact(&world));
        world.hero.hp = 0.;
        assert!(approach_target(&mut world, goal).is_err());
    }

    #[test]
    fn quest_equipment_uses_the_ui_without_unlocking_or_discarding_items() {
        use opend3_sim::items::{roll_item_for_slot, EquipSlot, ItemRarity};
        let mut world = encounter(0, 1.);
        let mut ui = UiState::new();
        let mut rng = 18;
        for uid in 1..=4 {
            let mut item = roll_item_for_slot(
                &mut rng,
                uid,
                1,
                EquipSlot::Chest,
                ItemRarity::Common,
                &[],
                &[],
            );
            item.req_level = if uid == 4 { 3 } else { 1 };
            item.armor = 500. * uid as f32;
            assert!(world.hero.inventory.add_to_bag(item));
        }
        assert_eq!(equip_upgrades(&mut world, &mut ui).unwrap(), 1);
        assert_eq!(
            world
                .hero
                .inventory
                .equipped_at(EquipSlot::Chest)
                .unwrap()
                .armor,
            1500.
        );
        assert_eq!(world.hero.inventory.bag.len(), 3);
        assert!(world.hero.inventory.bag.iter().any(|it| it.req_level == 3));
        assert!(!ui.is_open());
        assert_eq!(equip_upgrades(&mut world, &mut ui).unwrap(), 0);
    }

    #[test]
    fn confirms_each_spawn_of_the_same_kind_once() {
        let mut world = encounter(3, 10.0);
        assert_eq!(fight_monsters(&mut world, 0).unwrap(), [1, 1, 1]);
        assert_eq!(world.hero.kills, 3);
    }

    #[test]
    fn stale_death_and_damage_cannot_complete_an_encounter() {
        let mut world = encounter(1, 1_000_000.0);
        world.defeated_kinds.push(1);
        assert!(fight_monsters(&mut world, 0).is_err());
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
