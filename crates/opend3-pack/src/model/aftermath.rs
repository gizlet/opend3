//! A fixed boss arena and its adjacent post-battle room. An exit marker
//! scoped to the exact quest step joins the arena to a reciprocal stairwell.
//! Resolve both maps together, never on their environmental names alone.
use super::{
    actors, content,
    quest_floor::interval,
    quest_grid::range_id,
    quests::{self, objective_type as ot, ObjectivePlan, QuestPlan, StepPlan},
    story::group_tags,
    ActInfo, AreaLayoutKind, AreaPlan, DataModel, PlanTile, SceneEntry, ThemeMatch,
};
use opend3_formats::{
    casc::CascArchive,
    conversation::BossEncounter,
    gamebalance::gbid_hash,
    markerset::{Marker, MarkerSet},
    scene::Scene,
    world_data::{exit_delta, opposite_exit},
    SnoGroup, NAV_CELL_SIZE,
};
use opend3_sim::{NavTile, NavWorld};
use std::collections::BTreeSet;

#[derive(Debug)]
pub(super) struct Aftermath {
    pub plans: [AreaPlan; 2],
    pub quest: i32,
    pub arrive: i32,
    pub trigger: String,
    pub fight: i32,
    pub condition: String,
    pub scene: i32,
    pub actor: i32,
    pub sites: Vec<[f32; 3]>,
}
fn one<T>(mut items: impl Iterator<Item = T>) -> Option<T> {
    let x = items.next()?;
    items.next().is_none().then_some(x)
}
fn sole(step: &StepPlan) -> Option<(&ObjectivePlan, i32)> {
    let [s] = step.sets.as_slice() else {
        return None;
    };
    let [o] = s.objectives.as_slice() else {
        return None;
    };
    (o.count == 1).then_some((o, s.next_step))
}
struct Branch<'a> {
    approach: &'a StepPlan,
    trigger: &'a str,
    condition: &'a str,
    fight: i32,
    exit: i32,
    group: i32,
}
/// Two paths converge: a named room trigger leads to a group objective,
/// or the group has already been cleared. Never synthesize the latter flag.
fn branch<'a>(
    plan: &'a QuestPlan,
    boss: &BossEncounter,
    enter: i32,
    defeat: i32,
) -> Option<Branch<'a>> {
    let (a, next) = sole(plan.step(enter)?)?;
    let (b, id) = sole(plan.step(defeat)?)?;
    if next != defeat
        || (a.kind, a.group1, a.sno1) != (ot::ENTER_WORLD, SnoGroup::Worlds as i32, boss.world_sno)
        || (b.kind, b.group1, b.sno1) != (ot::KILL_ACTOR, SnoGroup::Actor as i32, boss.actor_sno)
    {
        return None;
    }
    let approach = plan.step(id)?;
    let [first, second] = approach.sets.as_slice() else {
        return None;
    };
    let ([t], [skip]) = (first.objectives.as_slice(), second.objectives.as_slice()) else {
        return None;
    };
    let (t, skip, fight, exit) = if t.kind == ot::TRIGGER {
        (t, skip, first.next_step, second.next_step)
    } else {
        (skip, t, second.next_step, first.next_step)
    };
    if t.kind != ot::TRIGGER
        || [t.group1, t.sno1, t.sno2, t.gbid, t.condition_item] != [-1; 5]
        || t.group2 != SnoGroup::Actor as i32
        || skip.kind != ot::CONDITION
        || t.count != 1
        || skip.count != 1
        || t.trigger.is_empty()
        || skip.trigger.is_empty()
        || [enter, defeat, id, fight, exit]
            .into_iter()
            .collect::<BTreeSet<_>>()
            .len()
            != 5
        || !plan.chain().iter().any(|s| s.id == enter)
    {
        return None;
    }
    let [left, right] = plan.step(fight)?.sets.as_slice() else {
        return None;
    };
    let (normal, aux) = if left.next_step == -2 {
        (right, left)
    } else {
        (left, right)
    };
    let ([goal], [group]) = (normal.objectives.as_slice(), aux.objectives.as_slice()) else {
        return None;
    };
    let empty = |o: &ObjectivePlan| {
        [o.group1, o.sno1, o.group2, o.sno2, o.gbid, o.condition_item] == [-1; 6]
    };
    if normal.next_step != exit
        || aux.next_step != -2
        || goal.kind != ot::CONDITION
        || goal.trigger != skip.trigger
        || goal.count != 1
        || group.kind != ot::KILL_GROUP
        || group.trigger.is_empty()
        || group.count != 1
        || !empty(goal)
        || !empty(skip)
        || !empty(group)
    {
        return None;
    }
    let (talk, end) = sole(plan.step(exit)?)?;
    if talk.kind != ot::CONDITION
        || !empty(talk)
        || talk.trigger.is_empty()
        || !plan.completions.contains(&end)
    {
        return None;
    }
    Some(Branch {
        approach,
        trigger: &t.trigger,
        condition: &goal.trigger,
        fight,
        exit,
        group: gbid_hash(&group.trigger),
    })
}

fn sets(arc: &CascArchive, s: &SceneEntry) -> Option<Vec<MarkerSet>> {
    s.marker_sets
        .iter()
        .map(|&id| {
            let set = MarkerSet::parse(&arc.read_sno(id).ok()?).ok()?;
            (set.sno_id == id).then_some(set)
        })
        .collect()
}
fn candidate(s: &SceneEntry) -> bool {
    !s.variant && s.grid.is_none() && s.buildable() && s.squares.0 == s.squares.1
}
fn tile(s: &SceneEntry, origin: [f32; 2]) -> PlanTile {
    PlanTile {
        scene_sno: s.sno,
        origin,
        exits: s.nav_exits,
        role: s.role,
    }
}

fn reciprocal(a: &SceneEntry, b: &SceneEntry) -> bool {
    let ([to_b], [to_a]) = (a.portals.as_slice(), b.portals.as_slice()) else {
        return false;
    };
    let accepts =
        |s: &SceneEntry, id| id >= 0 && s.starts.iter().filter(|st| st.id == id).count() == 1;
    a.sno != b.sno
        && accepts(a, to_a.dest_start_id)
        && accepts(b, to_b.dest_start_id)
        && to_b.quest_range == -1
        && to_a.quest_range == -1
        && [to_a, to_b].iter().all(|t| {
            t.dest_world > 0 && t.dest_level_area > 0 && t.pos.into_iter().all(f32::is_finite)
        })
}

fn arena_markers(
    records: &[MarkerSet],
    combat_range: i32,
    is_exit_step: impl Fn(&Marker) -> bool,
) -> Option<&Marker> {
    let is_combat = |t: &&Marker| {
        t.marker_type == 0
            && t.sno_group == SnoGroup::Actor as i32
            && t.sno_id > 0
            && range_id(t) == Some(combat_range)
            && t.pos.into_iter().all(f32::is_finite)
    };
    let is_exit = |t: &&Marker| {
        t.marker_type == 28
            && t.sno_id == -1
            && t.sno_group == -1
            && is_exit_step(t)
            && t.pos.into_iter().all(f32::is_finite)
    };
    let set = one(records.iter().filter(|r| {
        one(r.markers.iter().filter(is_combat)).is_some()
            && one(r.markers.iter().filter(is_exit)).is_some()
    }))?;
    let combat = one(set.markers.iter().filter(is_combat))?;
    let exit = one(set.markers.iter().filter(is_exit))?;
    (combat.pos != exit.pos).then_some(exit)
}

/// An explicit combat range and a separate one-step marker adjacent to
/// the actual outgoing portal. Neither marker name is used as an ID.
fn arena_evidence(
    arc: &CascArchive,
    m: &DataModel,
    scene: &SceneEntry,
    quest: i32,
    step: i32,
    combat_range: i32,
) -> Option<()> {
    let [portal] = scene.portals.as_slice() else {
        return None;
    };
    let records = sets(arc, scene)?;
    let exit = arena_markers(&records, combat_range, |t| {
        range_id(t).and_then(|id| interval(arc, m, id)) == Some([quest, step, quest, step])
    })?;
    let [x, y, z] = exit.pos;
    let [px, py, pz] = portal.pos;
    ((x - px).hypot(y - py) <= NAV_CELL_SIZE
        && (z - pz).abs() <= NAV_CELL_SIZE
        && m.name(range_id(exit)?)? == exit.name)
        .then_some(())
}

fn pair_layout(
    arc: &CascArchive,
    entrance: &SceneEntry,
    room: &SceneEntry,
) -> Option<(Vec<PlanTile>, NavWorld, [f32; 3])> {
    if entrance.squares != room.squares
        || entrance.nav_exits.count_ones() != 1
        || room.nav_exits != opposite_exit(entrance.nav_exits)
    {
        return None;
    }
    let (dx, dy) = exit_delta(entrance.nav_exits);
    let size = entrance.world_size().0;
    let tiles = vec![
        tile(
            entrance,
            [(-dx).max(0) as f32 * size, (-dy).max(0) as f32 * size],
        ),
        tile(room, [dx.max(0) as f32 * size, dy.max(0) as f32 * size]),
    ];
    let mut nav = NavWorld::default();
    for t in &tiles {
        let sc = Scene::parse(&arc.read_sno(t.scene_sno).ok()?).ok()?;
        if sc.sno_id != t.scene_sno {
            return None;
        }
        nav.push_tile(NavTile::from_scene(&sc, t.origin[0], t.origin[1]));
    }
    let [start] = entrance.starts.as_slice() else {
        return None;
    };
    let spawn = nav.find_spawn(Some([
        start.pos[0] + tiles[0].origin[0],
        start.pos[1] + tiles[0].origin[1],
    ]))?;
    let zone = nav.component(spawn).ok()?;
    for (s, t) in [entrance, room].into_iter().zip(&tiles) {
        let [portal] = s.portals.as_slice() else {
            return None;
        };
        let p = [portal.pos[0] + t.origin[0], portal.pos[1] + t.origin[1]];
        let nearest = zone.nearest(p)?;
        if (nearest[0] - p[0]).hypot(nearest[1] - p[1]) > NAV_CELL_SIZE * 2. {
            return None;
        }
    }
    Some((tiles, nav, spawn))
}

fn trigger<'a>(
    arc: &CascArchive,
    m: &'a DataModel,
    route: &Branch,
    act: &ActInfo,
) -> Option<(&'a SceneEntry, MarkerSet)> {
    let mut found = None;
    for s in m
        .scenes
        .scenes
        .iter()
        .filter(|s| candidate(s) && s.nav_exits.count_ones() == 1 && s.portals.len() == 1)
    {
        let p = &s.portals[0];
        if !m
            .level_areas
            .get(&p.dest_level_area)
            .is_some_and(|la| la.is_hub())
            || !act.areas.contains(&(p.dest_world, p.dest_level_area))
        {
            continue;
        }
        for set in sets(arc, s)? {
            let matches = set
                .markers
                .iter()
                .filter(|t| t.name == route.trigger)
                .collect::<Vec<_>>();
            if matches.is_empty() {
                continue;
            }
            // Existing explicit volumes have higher fidelity. A dimensionless
            // trigger can identify the room but never a radius.
            if matches.iter().any(|t| {
                t.marker_type != 0
                    || t.sno_group != SnoGroup::Actor as i32
                    || m.name(t.sno_id) != Some("SphereTrigger")
                    || t.tag(0x81000).is_some()
                    || !t.pos.into_iter().all(f32::is_finite)
            }) || found.is_some()
            {
                return None;
            }
            found = Some((s, set));
        }
    }
    found
}

fn encounter(
    arc: &CascArchive,
    m: &DataModel,
    act: &ActInfo,
    q: &QuestPlan,
    boss: &BossEncounter,
    route: Branch,
) -> Option<Aftermath> {
    let (room, set) = trigger(arc, m, &route, act)?;
    let group: Vec<&Marker> = set
        .markers
        .iter()
        .filter(|a| group_tags(a).any(|id| id == route.group))
        .collect();
    let leader = *group.first()?;
    let range = range_id(leader)?;
    if !(2..=256).contains(&group.len())
        || interval(arc, m, range)? != [q.sno, route.approach.id, q.sno, route.fight]
    {
        return None;
    }
    let info = one(actors::monster_infos(arc, m, &BTreeSet::from([leader.sno_id])).into_iter())?;
    if !content::is_enemy(arc, &info) || info.stats.as_ref()?.actor_sno != leader.sno_id {
        return None;
    }
    // The following quest's normal opening must identify the same actor that
    // appears in this room across the quest boundary.
    let next = one(act.quests.windows(2).filter(|w| w[0] == q.sno))?[1];
    let upcoming = quests::decode(arc, next)?;
    let dialogue = one(upcoming
        .entries
        .iter()
        .filter(|b| b.next_step == upcoming.first_step)
        .flat_map(|b| &b.objectives)
        .filter(|o| o.kind == ot::CONVERSATION && o.group1 == SnoGroup::Conversation as i32))?;
    let [speaker, -1, -1, -1, -1] = quests::decode_conversation(arc, dialogue.sno1)?.npcs else {
        return None;
    };
    let npc = one(set.markers.iter().filter(|x| {
        x.sno_id == speaker && x.marker_type == 0 && x.sno_group == SnoGroup::Actor as i32
    }))?;
    if interval(arc, m, range_id(npc)?)? != [q.sno, route.approach.id, next, -3]
        || !set.markers.iter().any(|x| {
            range_id(x).and_then(|r| interval(arc, m, r)) == Some([q.sno, route.exit, q.sno, -3])
        })
    {
        return None;
    }
    let stairs = one(m.scenes.scenes.iter().filter(|s| {
        candidate(s)
            && s.portals.len() == 1
            && s.nav_exits == opposite_exit(room.nav_exits)
            && s.portals[0].dest_world == boss.world_sno
    }))?;
    let arena = one(m.scenes.scenes.iter().filter(|s| {
        candidate(s)
            && s.nav_exits == 0
            && reciprocal(s, stairs)
            && arena_evidence(arc, m, s, q.sno, route.approach.id, boss.quest_range_sno).is_some()
    }))?;
    let mut maps = Vec::new();
    let pairs = m.act_areas(act);
    for p in [&stairs.portals[0], &arena.portals[0]] {
        let (w, l) = (p.dest_world, p.dest_level_area);
        if !pairs.contains(&(w, l))
            || m.worlds.get(&w)?.is_generated
            || m.expected_starts(w, l) != [p.dest_start_id]
        {
            return None;
        }
        let plan = m.plan_area(w, l)?;
        if plan.is_safe || plan.is_hub || !matches!(plan.kind, AreaLayoutKind::Stitched { .. }) {
            return None;
        }
        maps.push(plan);
    }
    let [mut first, mut second]: [AreaPlan; 2] = maps.try_into().ok()?;
    if (first.world_sno, first.level_area_sno) == (second.world_sno, second.level_area_sno) {
        return None;
    }
    let (tiles, nav, spawn) = pair_layout(arc, stairs, room)?;
    let zone = nav.component(spawn).ok()?;
    let grounded = |marker: &Marker| {
        let [x, y, z] = marker.pos;
        let point = [x + tiles[1].origin[0], y + tiles[1].origin[1], z];
        let p = zone.nearest([point[0], point[1]])?;
        (zone.contains(point)
            && (p[0] - point[0]).hypot(p[1] - point[1]) <= NAV_CELL_SIZE
            && (p[2] - z).abs() <= NAV_CELL_SIZE)
            .then_some(p)
    };
    grounded(npc)?;
    let mut sites = vec![];
    for marker in &group {
        let source = actors::fixed_spawn(arc, m, marker)?;
        if range_id(marker) != Some(range)
            || source.from_spawner
            || source.count != Some(1)
            || source.actor_sno != leader.sno_id
        {
            return None;
        }
        let p = grounded(marker)?;
        if sites.contains(&p) {
            return None;
        }
        sites.push(p);
    }
    first.tiles = vec![tile(arena, [0.; 2])];
    first.kind = AreaLayoutKind::Single;
    first.theme = ThemeMatch {
        family: arena.family.clone(),
        score: 0.,
    };
    second.tiles = tiles;
    second.kind = AreaLayoutKind::Grid;
    second.theme = ThemeMatch {
        family: room.family.clone(),
        score: 0.,
    };
    Some(Aftermath {
        plans: [first, second],
        quest: q.sno,
        arrive: route.approach.id,
        trigger: route.trigger.to_owned(),
        fight: route.fight,
        condition: route.condition.to_owned(),
        scene: room.sno,
        actor: leader.sno_id,
        sites,
    })
}

pub(super) fn discover(arc: &CascArchive, m: &DataModel) -> Vec<Aftermath> {
    let mut pairs = vec![];
    for boss in content::boss_encounters(arc, m) {
        let Some([start, enter, end, defeat]) = interval(arc, m, boss.quest_range_sno) else {
            continue;
        };
        if start != end {
            continue;
        }
        let Some(act) = one(m.acts.iter().filter(|act| act.quests.contains(&start))) else {
            continue;
        };
        let Some(q) = quests::decode(arc, start) else {
            continue;
        };

        let br = branch(&q, &boss, enter, defeat);
        if let Some(b) = br {
            let result = encounter(arc, m, act, &q, &boss, b);
            if let Some(result) = result {
                pairs.push(result);
            }
        }
    }
    let mut quests = BTreeSet::new();
    let mut ambiguous = BTreeSet::new();
    for p in &pairs {
        if !quests.insert(p.quest) {
            ambiguous.insert(p.quest);
        }
    }
    pairs.retain(|p| !ambiguous.contains(&p.quest));
    let mut seen = BTreeSet::new();
    let mut conflicts = BTreeSet::new();
    for plan in pairs.iter().flat_map(|p| &p.plans) {
        let key = (plan.world_sno, plan.level_area_sno);
        if !seen.insert(key) {
            conflicts.insert(key);
        }
    }
    pairs.retain(|p| {
        p.plans
            .iter()
            .all(|a| !conflicts.contains(&(a.world_sno, a.level_area_sno)))
    });
    pairs
}

impl DataModel {
    pub(crate) fn aftermath_map(&self, world: i32, area: i32) -> Option<&AreaPlan> {
        self.aftermaths
            .iter()
            .flat_map(|r| &r.plans)
            .find(|p| p.world_sno == world && p.level_area_sno == area)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{quests::ObjectiveSetPlan, PortalMarker, StartMarker};
    fn scene(id: i32, arrival: i32, destination: i32) -> SceneEntry {
        SceneEntry {
            sno: id,
            name: String::new(),
            family: String::new(),
            variant: false,
            squares: (3, 3),
            appearance_sno: 18,
            walkable: 9,
            name_exits: 0,
            nav_exits: 0,
            role: opend3_formats::world_data::SceneRole::Normal,
            grid: None,
            marker_sets: vec![],
            placements: vec![],
            starts: vec![StartMarker {
                actor_sno: 1,
                pos: [1.; 3],
                id: arrival,
            }],
            portals: vec![PortalMarker {
                actor_sno: 2,
                pos: [1.; 3],
                dest_world: id + 10,
                dest_level_area: id + 20,
                dest_start_id: destination,
                quest_range: -1,
            }],
        }
    }
    #[test]
    fn reciprocal_stairs_must_match_both_unique_starts() {
        let a = scene(1, 42, 7);
        let b = scene(2, 7, 42);
        assert!(reciprocal(&a, &b));
        for i in 0..5 {
            let mut changed = b.clone();
            match i {
                0 => changed.starts.push(b.starts[0].clone()),
                1 => changed.starts.clear(),
                2 => changed.portals[0].dest_start_id = 41,
                3 => changed.portals[0].quest_range = 23,
                _ => changed.portals[0].pos[1] = f32::NAN,
            }
            assert!(!reciprocal(&a, &changed));
        }
        let mut same_world = b.clone();
        same_world.portals[0].dest_world = a.portals[0].dest_world;
        assert!(reciprocal(&a, &same_world));
        let mut bad_sentinel = b.clone();
        bad_sentinel.portals[0].quest_range = -2;
        assert!(!reciprocal(&a, &bad_sentinel));
    }
    #[test]
    fn only_exact_world_battle_and_group_convergence_select_a_room() {
        let boss = BossEncounter {
            version: 26,
            sno_id: 1,
            flags: 0,
            player_count: 1,
            world_sno: 9,
            quest_sno: 0,
            quest_range_sno: 12,
            phase_worlds: [-1; 2],
            level_area_sno: 15,
            actor_sno: 70,
        };
        let set = |next_step, kind, group1, sno1, trigger: &str| ObjectiveSetPlan {
            next_step,
            objectives: vec![ObjectivePlan {
                id: 1,
                kind,
                count: 1,
                group1,
                sno1,
                group2: if kind == ot::TRIGGER { 1 } else { -1 },
                sno2: -1,
                gbid: -1,
                condition_item: -1,
                trigger: trigger.into(),
                text: String::new(),
            }],
        };
        let step = |id, sets| StepPlan {
            id,
            name: String::new(),
            title: String::new(),
            area_hint: None,
            sets,
        };
        let q = QuestPlan {
            sno: 7,
            name: String::new(),
            title: String::new(),
            description: String::new(),
            first_step: 3,
            entries: vec![],
            completions: vec![12],
            steps: vec![
                step(3, vec![set(8, ot::ENTER_WORLD, 48, 9, "")]),
                step(8, vec![set(7, ot::KILL_ACTOR, 1, 70, "")]),
                step(
                    7,
                    vec![
                        set(25, ot::TRIGGER, -1, -1, "room"),
                        set(4, ot::CONDITION, -1, -1, "done"),
                    ],
                ),
                step(
                    25,
                    vec![
                        set(4, ot::CONDITION, -1, -1, "done"),
                        set(-2, ot::KILL_GROUP, -1, -1, "guard"),
                    ],
                ),
                step(4, vec![set(12, ot::CONDITION, -1, -1, "thanks")]),
            ],
        };
        let valid = branch(&q, &boss, 3, 8).unwrap();
        assert_eq!(
            (valid.fight, valid.exit, valid.group),
            (25, 4, gbid_hash("guard"))
        );
        let mut rev = q.clone();
        rev.steps[2].sets.reverse();
        rev.steps[3].sets.reverse();
        assert!(branch(&rev, &boss, 3, 8).is_some());
        for i in 0..14 {
            let mut other = q.clone();
            match i {
                0 => other.steps[0].sets[0].objectives[0].sno1 = 3,
                1 => other.steps[1].sets[0].objectives[0].sno1 = 2,
                2 => other.steps[2].sets[1].next_step = 8,
                3 => other.steps[3].sets[1].next_step = 4,
                4 => other.steps[3].sets[0].objectives[0].trigger = "other".into(),
                5 => other.steps[2].sets[1].objectives[0].count = 0,
                6 => other.steps[3].sets[1].objectives[0].group1 = 1,
                7 => other.steps[3].sets[1].objectives[0].sno1 = 0,
                8 => other.steps[3].sets[1].objectives[0].group2 = 1,
                9 => other.steps[3].sets[1].objectives[0].sno2 = 0,
                10 => other.steps[3].sets[1].objectives[0].gbid = 0,
                11 => other.steps[3].sets[1].objectives[0].condition_item = 0,
                12 => other.completions.clear(),
                _ => other.steps[3].sets[1].objectives[0].trigger.clear(),
            };
            assert!(branch(&other, &boss, 3, 8).is_none());
        }
    }

    #[test]
    fn arena_evidence_requires_distinct_combat_and_exit_markers() {
        let marker = |marker_type, sno_group, sno_id, pos, range: u32| Marker {
            name: "exit".into(),
            marker_type,
            quat_xyzw: [0.; 4],
            pos,
            sno_group,
            sno_id,
            scale: 1.,
            tags: vec![(2, opend3_formats::markerset::TAG_QUEST_RANGE, range)],
        };
        let combat = marker(0, SnoGroup::Actor as i32, 5991, [10., 20., 0.], 100);
        let exit = marker(28, -1, -1, [40., 40., 0.], 200);
        let is_exit = |m: &Marker| range_id(m) == Some(200);
        let set = |markers| {
            vec![MarkerSet {
                version: 115,
                sno_id: 1,
                markers,
            }]
        };
        assert!(arena_markers(&set(vec![combat.clone(), exit.clone()]), 100, is_exit).is_some());
        // Exit alone cannot satisfy both combat and exit evidence.
        assert!(arena_markers(&set(vec![exit.clone()]), 100, is_exit).is_none());
        // Duplicate combat or duplicate exit markers are ambiguous.
        assert!(arena_markers(
            &set(vec![combat.clone(), combat.clone(), exit.clone()]),
            100,
            is_exit
        )
        .is_none());
        assert!(arena_markers(
            &set(vec![combat.clone(), exit.clone(), exit.clone()]),
            100,
            is_exit
        )
        .is_none());
        // Coinciding positions or non-finite coordinates are rejected.
        let mut same = combat.clone();
        same.pos = exit.pos;
        assert!(arena_markers(&set(vec![same, exit.clone()]), 100, is_exit).is_none());
        let mut bad_nan = combat;
        bad_nan.pos[0] = f32::NAN;
        assert!(arena_markers(&set(vec![bad_nan, exit]), 100, is_exit).is_none());
    }
}
