//! A generated dungeon cave whose authored quest trigger and enemy group live
//! in a single multi-exit encounter scene. Resolve only that owning area to a
//! closed fixed grid, leaving sibling caves on the shared random tile pool.
use super::{
    actors, content,
    quest_floor::interval,
    quest_grid::range_id,
    quests::{self, objective_type as ot, ObjectivePlan, QuestPlan, StepPlan},
    story::{group_tags, site_xy_bits},
    ActInfo, AreaLayoutKind, AreaPlan, DataModel, PlanTile, SceneEntry,
};
use crate::trigger::TriggerVolume;
use opend3_formats::{
    casc::CascArchive,
    gamebalance::gbid_hash,
    markerset::{Marker, MarkerSet},
    scene::Scene,
    world_data::{exit_delta, opposite_exit, SceneRole, EXIT_E, EXIT_N, EXIT_S, EXIT_W},
    SnoGroup, NAV_CELL_SIZE,
};
use opend3_sim::{NavTile, NavWorld};
use std::collections::{BTreeMap, BTreeSet};

const SIDES: [u8; 4] = [EXIT_N, EXIT_E, EXIT_S, EXIT_W];

#[derive(Debug)]
pub(crate) struct QuestCave {
    pub plan: AreaPlan,
    pub parent_la: i32,
    pub spawn: [f32; 2],
    pub return_point: [f32; 3],
    pub quest: i32,
    pub fight: i32,
    pub condition: String,
    pub groups: Vec<(i32, Vec<[f32; 3]>)>,
}

impl QuestCave {
    pub fn enemies(&self) -> impl Iterator<Item = i32> + '_ {
        self.groups.iter().map(|&(actor, _)| actor)
    }
}

fn one<T>(mut items: impl Iterator<Item = T>) -> Option<T> {
    let x = items.next()?;
    items.next().is_none().then_some(x)
}

fn empty_refs(o: &ObjectivePlan) -> bool {
    [o.group1, o.sno1, o.group2, o.sno2, o.gbid, o.condition_item] == [-1; 6]
}

struct Chain<'a> {
    hint: i32,
    arrive: &'a StepPlan,
    trigger: &'a str,
    fight: i32,
    exit: i32,
    condition: &'a str,
    group_hash: i32,
}

fn chains(plan: &QuestPlan) -> Vec<Chain<'_>> {
    let mut out = Vec::new();
    for arrive in plan.chain() {
        let Some(hint) = arrive.area_hint else {
            continue;
        };
        for set in &arrive.sets {
            let [t] = set.objectives.as_slice() else {
                continue;
            };
            if t.kind != ot::TRIGGER
                || t.count != 1
                || t.trigger.is_empty()
                || t.group2 != SnoGroup::Actor as i32
                || [t.group1, t.sno1, t.sno2, t.gbid, t.condition_item] != [-1; 5]
            {
                continue;
            }
            let fight = set.next_step;
            let Some(fight_step) = plan.step(fight) else {
                continue;
            };
            let [left, right] = fight_step.sets.as_slice() else {
                continue;
            };
            let (normal, aux) = if left.next_step == -2 {
                (right, left)
            } else if right.next_step == -2 {
                (left, right)
            } else {
                continue;
            };
            let ([goal], [group]) = (normal.objectives.as_slice(), aux.objectives.as_slice())
            else {
                continue;
            };
            let exit = normal.next_step;
            if goal.kind != ot::CONDITION
                || goal.count != 1
                || goal.trigger.is_empty()
                || !empty_refs(goal)
                || group.kind != ot::KILL_GROUP
                || group.count != 1
                || group.trigger.is_empty()
                || !empty_refs(group)
                || arrive.id == fight
                || arrive.id == exit
                || fight == exit
                || exit < 0
            {
                continue;
            }
            out.push(Chain {
                hint,
                arrive,
                trigger: &t.trigger,
                fight,
                exit,
                condition: &goal.trigger,
                group_hash: gbid_hash(&group.trigger.to_ascii_lowercase()),
            });
        }
    }
    out
}

fn candidate_room(s: &SceneEntry) -> bool {
    !s.variant
        && s.grid.is_none()
        && s.starts.is_empty()
        && s.portals.is_empty()
        && s.nav_exits.count_ones() >= 2
        && s.nav_exits == s.name_exits
        && s.world_size().0 > 0.
        && (s.world_size().0 - s.world_size().1).abs() < 1e-3
}

fn find_room<'a>(
    arc: &CascArchive,
    m: &'a DataModel,
    quest: i32,
    chain: &Chain<'_>,
) -> Option<(&'a SceneEntry, MarkerSet)> {
    let mut found = None;
    for s in m.scenes.scenes.iter().filter(|s| candidate_room(s)) {
        let Ok(raw) = arc.read_sno(s.sno) else {
            continue;
        };
        let Ok(scene) = Scene::parse(&raw) else {
            continue;
        };
        for &ms in &scene.marker_set_snos {
            let Ok(ms_raw) = arc.read_sno(ms) else {
                continue;
            };
            let Ok(set) = MarkerSet::parse(&ms_raw) else {
                continue;
            };
            let has_trigger = set.markers.iter().any(|mk| {
                mk.marker_type == 0
                    && mk.sno_group == SnoGroup::Actor as i32
                    && mk.name.eq_ignore_ascii_case(chain.trigger)
                    && m.name(mk.sno_id).is_some_and(|actor| {
                        TriggerVolume::from_marker(actor, mk, mk.pos, s.sno).is_some()
                    })
            });
            if !has_trigger {
                continue;
            }
            let group_markers: Vec<&Marker> = set
                .markers
                .iter()
                .filter(|mk| {
                    mk.marker_type == 0
                        && mk.sno_group == SnoGroup::Actor as i32
                        && group_tags(mk).any(|id| id == chain.group_hash)
                })
                .collect();
            if !(2..=256).contains(&group_markers.len()) {
                continue;
            }
            let ranges_ok = group_markers.iter().all(|mk| {
                range_id(mk)
                    .and_then(|r| interval(arc, m, r))
                    .is_some_and(|iv| {
                        iv == [quest, chain.arrive.id, quest, chain.fight]
                            || iv == [quest, chain.arrive.id, quest, chain.exit]
                    })
            });
            // Independent post-fight marker scoped to the exact exit step.
            let has_exit_marker = set.markers.iter().any(|mk| {
                mk.marker_type == 28
                    && range_id(mk).and_then(|r| interval(arc, m, r))
                        == Some([quest, chain.exit, quest, chain.exit])
            });
            if !ranges_ok || !has_exit_marker {
                continue;
            }
            if found.is_some() {
                return None;
            }
            found = Some((s, set));
        }
    }
    found
}

fn tile_connects(
    arc: &CascArchive,
    room_scene: &Scene,
    room_pos: [f32; 3],
    side: u8,
    size: f32,
    neighbor: &SceneEntry,
) -> bool {
    let Ok(raw) = arc.read_sno(neighbor.sno) else {
        return false;
    };
    let Ok(sc) = Scene::parse(&raw) else {
        return false;
    };
    let (dx, dy) = exit_delta(side);
    let ox = dx as f32 * size;
    let oy = dy as f32 * size;
    let mut nav = NavWorld::default();
    nav.push_tile(NavTile::from_scene(room_scene, 0., 0.));
    let ntile = NavTile::from_scene(&sc, ox, oy);
    let sample = if let Some(st) = neighbor.starts.first() {
        Some([ox + st.pos[0], oy + st.pos[1], st.pos[2]])
    } else {
        (0..ntile.squares_y).find_map(|sy| {
            (0..ntile.squares_x).find_map(|sx| {
                let sq = ntile.squares[sy * ntile.squares_x + sx];
                sq.is_walkable().then_some([
                    ox + (sx as f32 + 0.5) * NAV_CELL_SIZE,
                    oy + (sy as f32 + 0.5) * NAV_CELL_SIZE,
                    sq.height,
                ])
            })
        })
    };
    nav.push_tile(ntile);
    sample.is_some_and(|p| nav.component(room_pos).is_ok_and(|c| c.contains(p)))
}

fn build_cave(
    arc: &CascArchive,
    m: &DataModel,
    act: &ActInfo,
    quest: i32,
    chain: &Chain<'_>,
) -> Option<QuestCave> {
    let (room, set) = find_room(arc, m, quest, chain)?;
    let room_scene = Scene::parse(&arc.read_sno(room.sno).ok()?).ok()?;
    let trigger_mk = one(set.markers.iter().filter(|mk| {
        mk.marker_type == 0
            && mk.sno_group == SnoGroup::Actor as i32
            && mk.name.eq_ignore_ascii_case(chain.trigger)
            && m.name(mk.sno_id).is_some_and(|actor| {
                TriggerVolume::from_marker(actor, mk, mk.pos, room.sno).is_some()
            })
    }))?;
    if !trigger_mk.pos.into_iter().all(f32::is_finite) {
        return None;
    }

    // Resolve the unique Stitched child area under `chain.hint` whose theme
    // contains `room` and has explicit incoming portal start IDs.
    let pairs = m.act_areas(act);
    let ((w, la), base, expected) = one(pairs.into_iter().filter_map(|(w, la)| {
        if m.level_areas.get(&la)?.parent_sno != chain.hint {
            return None;
        }
        let starts = m.expected_starts(w, la);
        if starts.is_empty() {
            return None;
        }
        let plan = m.plan_area(w, la)?;
        if plan.is_safe || plan.is_hub || !matches!(plan.kind, AreaLayoutKind::Stitched { .. }) {
            return None;
        }
        if !m
            .scenes
            .theme(&plan.theme.family)
            .iter()
            .any(|s| s.sno == room.sno)
        {
            return None;
        }
        Some(((w, la), plan, starts))
    }))?;

    let size = room.world_size().0;
    // Pick a deterministic 1-exit Entrance tile from `room.family` holding all expected starts.
    let mut entrances: Vec<&SceneEntry> = m
        .scenes
        .theme(&room.family)
        .into_iter()
        .filter(|s| {
            !s.variant
                && s.role == SceneRole::Entrance
                && s.nav_exits.count_ones() == 1
                && s.world_size() == room.world_size()
                && s.portals.is_empty()
                && expected
                    .iter()
                    .all(|id| s.starts.iter().any(|st| st.id == *id))
                && (room.nav_exits & opposite_exit(s.nav_exits)) != 0
                && tile_connects(
                    arc,
                    &room_scene,
                    trigger_mk.pos,
                    opposite_exit(s.nav_exits),
                    size,
                    s,
                )
        })
        .collect();
    entrances.sort_by_key(|s| (s.name.len(), s.sno));
    let entrance = *entrances.first()?;
    let ent_side = opposite_exit(entrance.nav_exits);

    let mut placed: Vec<((i32, i32), &SceneEntry)> =
        vec![((0, 0), room), (exit_delta(ent_side), entrance)];
    let theme_pool = m.scenes.theme(&base.theme.family);
    for side in SIDES {
        if room.nav_exits & side == 0 || side == ent_side {
            continue;
        }
        let need_exit = opposite_exit(side);
        let cap = theme_pool
            .iter()
            .copied()
            .filter(|s| {
                !s.variant
                    && matches!(s.role, SceneRole::DeadEnd | SceneRole::Normal)
                    && s.nav_exits == need_exit
                    && s.world_size() == room.world_size()
                    && s.starts.is_empty()
                    && s.portals.is_empty()
                    && !placed.iter().any(|(_, p)| p.sno == s.sno)
                    && tile_connects(arc, &room_scene, trigger_mk.pos, side, size, s)
            })
            .min_by_key(|s| (s.role != SceneRole::DeadEnd, s.name.len(), s.sno))?;
        placed.push((exit_delta(side), cap));
    }

    let min_x = placed.iter().map(|((x, _), _)| *x).min()?;
    let min_y = placed.iter().map(|((_, y), _)| *y).min()?;
    let mut tiles = Vec::with_capacity(placed.len());
    let mut nav = NavWorld::default();
    for ((gx, gy), s) in &placed {
        let origin = [(gx - min_x) as f32 * size, (gy - min_y) as f32 * size];
        let sc = Scene::parse(&arc.read_sno(s.sno).ok()?).ok()?;
        nav.push_tile(NavTile::from_scene(&sc, origin[0], origin[1]));
        tiles.push(PlanTile {
            scene_sno: s.sno,
            role: s.role,
            exits: s.nav_exits,
            origin,
        });
    }

    let room_origin = tiles[0].origin;
    let ent_origin = tiles[1].origin;
    let start_mk = entrance.starts.iter().find(|st| st.id == expected[0])?;
    let spawn_xy = [
        start_mk.pos[0] + ent_origin[0],
        start_mk.pos[1] + ent_origin[1],
    ];
    let spawn_z = nav.height_at(spawn_xy[0], spawn_xy[1])?;
    if !spawn_z.is_finite() {
        return None;
    }
    let return_point = [spawn_xy[0], spawn_xy[1], spawn_z];
    let zone = nav.component(return_point).ok()?;

    // Verify trigger volume is reachable from entrance start.
    let trig_world = [
        trigger_mk.pos[0] + room_origin[0],
        trigger_mk.pos[1] + room_origin[1],
        nav.height_at(
            trigger_mk.pos[0] + room_origin[0],
            trigger_mk.pos[1] + room_origin[1],
        )?,
    ];
    let trig_actor = m.name(trigger_mk.sno_id)?;
    let _trig_vol = TriggerVolume::from_marker(trig_actor, trigger_mk, trig_world, room.sno)?;
    if !trig_world[2].is_finite() || !zone.contains(trig_world) {
        return None;
    }

    // Collect and validate all group enemy markers.
    let mut actor_ids = BTreeSet::new();
    let mut raw_enemies = Vec::new();
    for mk in &set.markers {
        if mk.marker_type == 0
            && mk.sno_group == SnoGroup::Actor as i32
            && group_tags(mk).any(|id| id == chain.group_hash)
        {
            actor_ids.insert(mk.sno_id);
            raw_enemies.push(mk);
        }
    }
    let infos = actors::monster_infos(arc, m, &actor_ids);
    if infos.len() != actor_ids.len() {
        return None;
    }
    for info in &infos {
        if !content::is_enemy(arc, info) || info.stats.is_none() {
            return None;
        }
    }

    let mut seen_xy = BTreeSet::new();
    let mut by_actor: BTreeMap<i32, Vec<[f32; 3]>> = BTreeMap::new();
    for mk in raw_enemies {
        if !mk.pos.into_iter().all(f32::is_finite) {
            return None;
        }
        let wx = mk.pos[0] + room_origin[0];
        let wy = mk.pos[1] + room_origin[1];
        let wz = nav.height_at(wx, wy)?;
        let pos = [wx, wy, wz];
        if !wz.is_finite() || !zone.contains(pos) || !seen_xy.insert(site_xy_bits(pos)) {
            return None;
        }
        by_actor.entry(mk.sno_id).or_default().push(pos);
    }
    let groups: Vec<(i32, Vec<[f32; 3]>)> = by_actor.into_iter().collect();
    if groups.is_empty() || groups.iter().map(|(_, s)| s.len()).sum::<usize>() < 2 {
        return None;
    }

    let plan = AreaPlan {
        world_sno: w,
        level_area_sno: la,
        kind: AreaLayoutKind::Grid,
        tiles,
        ..base
    };
    Some(QuestCave {
        plan,
        parent_la: chain.hint,
        spawn: spawn_xy,
        return_point,
        quest,
        fight: chain.fight,
        condition: chain.condition.to_owned(),
        groups,
    })
}

pub(super) fn discover(arc: &CascArchive, m: &DataModel) -> Vec<QuestCave> {
    let mut claimed = BTreeSet::new();
    let mut out = Vec::new();
    for act in &m.acts {
        for &quest in &act.quests {
            let Some(plan) = quests::decode(arc, quest) else {
                continue;
            };
            for chain in chains(&plan) {
                if let Some(cave) = build_cave(arc, m, act, quest, &chain) {
                    let key = (cave.plan.world_sno, cave.plan.level_area_sno);
                    if claimed.insert(key) {
                        out.push(cave);
                    }
                }
            }
        }
    }
    out
}

impl DataModel {
    pub(crate) fn quest_cave(&self, world: i32, area: i32) -> Option<&QuestCave> {
        self.quest_caves
            .iter()
            .find(|c| (c.plan.world_sno, c.plan.level_area_sno) == (world, area))
    }

    pub(crate) fn quest_cave_map(&self, world: i32, area: i32) -> Option<&AreaPlan> {
        self.quest_cave(world, area).map(|c| &c.plan)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::quests::ObjectiveSetPlan;

    fn obj(id: i32, kind: i32, group2: i32, trigger: &str) -> ObjectivePlan {
        ObjectivePlan {
            id,
            kind,
            count: 1,
            group1: -1,
            sno1: -1,
            group2,
            sno2: -1,
            gbid: -1,
            condition_item: -1,
            trigger: trigger.into(),
            text: String::new(),
        }
    }

    #[test]
    fn chains_requires_trigger_to_condition_with_aux_kill_group() {
        let mut plan = QuestPlan {
            sno: 100,
            name: "test".into(),
            title: String::new(),
            description: String::new(),
            first_step: 1,
            entries: vec![],
            completions: vec![],
            steps: vec![
                StepPlan {
                    id: 1,
                    name: "arrive".into(),
                    title: String::new(),
                    area_hint: Some(50),
                    sets: vec![ObjectiveSetPlan {
                        next_step: 2,
                        objectives: vec![obj(10, ot::TRIGGER, SnoGroup::Actor as i32, "RoomTrig")],
                    }],
                },
                StepPlan {
                    id: 2,
                    name: "fight".into(),
                    title: String::new(),
                    area_hint: Some(50),
                    sets: vec![
                        ObjectiveSetPlan {
                            next_step: 3,
                            objectives: vec![obj(11, ot::CONDITION, -1, "RoomDone")],
                        },
                        ObjectiveSetPlan {
                            next_step: -2,
                            objectives: vec![obj(12, ot::KILL_GROUP, -1, "RoomGroup")],
                        },
                    ],
                },
                StepPlan {
                    id: 3,
                    name: "after".into(),
                    title: String::new(),
                    area_hint: Some(50),
                    sets: vec![],
                },
            ],
        };
        let found = chains(&plan);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].trigger, "RoomTrig");
        assert_eq!(found[0].condition, "RoomDone");
        assert_eq!(found[0].group_hash, gbid_hash("roomgroup"));

        // Missing aux KILL_GROUP set must not match.
        plan.steps[1].sets.pop();
        assert!(chains(&plan).is_empty());
    }
}
