//! Fixed encounter maps inside a generated level. Their internal grid seams
//! are not interchangeable with corridors in the parent's random tile pool.
use super::graph::{AreaGraph, AreaNode};
use super::quests::{self, objective_type as ot, QuestPlan, StepPlan};
use super::{AreaLayoutKind, AreaPlan, DataModel, PlanTile, SceneEntry, ThemeMatch};
use crate::trigger::TriggerVolume;
use opend3_formats::casc::CascArchive;
use opend3_formats::markerset::{Marker, MarkerSet, TAG_DEST_WORLD, TAG_QUEST_RANGE};
use opend3_formats::scene::Scene;
use opend3_formats::SnoGroup;
use opend3_sim::{NavTile, NavWorld};
use std::collections::BTreeMap;

#[derive(Clone, Debug)]
pub(crate) struct QuestGrid {
    quest: i32,
    step: i32,
    trigger: String,
    breakables: Option<Breakables>,
    pub parent: String,
    pub start: [f32; 2],
    pub return_point: [f32; 3],
}

#[derive(Clone, Debug)]
struct Breakables {
    step: i32,
    objective: i32,
    actor: i32,
    positions: Vec<[f32; 3]>,
}

impl QuestGrid {
    pub(super) fn breakables(
        &self,
        quest: i32,
        step: i32,
        objective: i32,
    ) -> Option<(i32, &[[f32; 3]])> {
        let b = self.breakables.as_ref()?;
        (self.quest == quest && b.step == step && b.objective == objective)
            .then_some((b.actor, &b.positions))
    }

    pub fn matches(&self, quest: i32, step: i32, trigger: &str) -> bool {
        self.quest == quest && self.step == step && self.trigger == trigger
    }
}

pub(super) fn range_id(marker: &Marker) -> Option<i32> {
    let mut tags = marker.tags.iter().filter(|t| t.1 == TAG_QUEST_RANGE);
    let &(ty, _, id) = tags.next()?;
    (ty == 2 && (id as i32) > 0 && tags.next().is_none()).then_some(id as i32)
}

/// The helper's count can be a large script parameter. Only the primary
/// condition supplies a count and all named placements must agree with it.
fn fixed_breakables(
    arc: &CascArchive,
    model: &DataModel,
    q: &QuestPlan,
    step: &StepPlan,
    entry: &SceneEntry,
    trigger: &str,
    origin: [f32; 2],
) -> Option<Breakables> {
    use opend3_formats::{actor::Actor, appearance::Appearance, monster::Monster};
    let [a, b] = step.sets.as_slice() else {
        return None;
    };
    let (main, aux) = if a.next_step == -2 { (b, a) } else { (a, b) };
    let ([o], [hint]) = (main.objectives.as_slice(), aux.objectives.as_slice()) else {
        return None;
    };
    if aux.next_step != -2
        || main.next_step < 0
        || o.kind != ot::CONDITION
        || !(2..=256).contains(&o.count)
        || hint.kind != ot::KILL_ACTOR
        || hint.group1 != SnoGroup::Actor as i32
        || hint.count <= 0
        || model.group_of(hint.sno1) != Some(hint.group1)
    {
        return None;
    }
    let markers = actors(arc, entry)?;
    let start = markers
        .iter()
        .find(|m| m.name.eq_ignore_ascii_case(trigger))?;
    let range = range_id(start)?;
    if !quests::encounter_ranges(&arc.read_sno(range).ok()?)
        .into_iter()
        .any(|r| within_range(q, step.id, r))
    {
        return None;
    }
    let actor = Actor::parse(&arc.read_sno(hint.sno1).ok()?).ok()?;
    if actor.sno_id != hint.sno1 || !actor.is_monster() || actor.appearance_sno <= 0 {
        return None;
    }
    // This scenery variant shares a template and mesh with the canonical
    // actor. Do not import the other actor's powers or animation set.
    let template = Monster::parse(&arc.read_sno(actor.monster_sno).ok()?).ok()?;
    let owner = Actor::parse(&arc.read_sno(template.actor_sno).ok()?).ok()?;
    if template.sno_id != actor.monster_sno
        || owner.sno_id != template.actor_sno
        || owner.sno_id == actor.sno_id
        || owner.monster_sno != actor.monster_sno
        || owner.appearance_sno != actor.appearance_sno
        || owner.anim_set_sno != actor.anim_set_sno
    {
        return None;
    }
    let app = Appearance::parse(&arc.read_sno(actor.appearance_sno).ok()?).ok()?;
    if app.sno_id != actor.appearance_sno
        || !app
            .subobjects
            .iter()
            .any(|s| s.vertices.len() >= 3 && s.indices.len() >= 3)
    {
        return None;
    }
    let scene = Scene::parse(&arc.read_sno(entry.sno).ok()?).ok()?;
    let nav = NavWorld {
        tiles: vec![NavTile::from_scene(&scene, 0., 0.)],
    };
    let spawn = nav.find_spawn(Some([start.pos[0], start.pos[1]]))?;
    let region = nav.component(spawn).ok()?;
    let mut positions = vec![];
    for m in markers.iter().filter(|m| m.sno_id == hint.sno1) {
        if range_id(m) != Some(range) || !region.contains(m.pos) {
            return None;
        }
        let [x, y, z] = region.nearest([m.pos[0], m.pos[1]])?;
        let point = [x + origin[0], y + origin[1], z];
        if positions.contains(&point) {
            return None;
        }
        positions.push(point);
    }
    (positions.len() == o.count as usize).then_some(Breakables {
        step: step.id,
        objective: o.id,
        actor: hint.sno1,
        positions,
    })
}

/// Corroborate a trigger with the next named fight. A single intermediate
/// condition may describe an encounter wave before the named kill.
fn following_actor(plan: &QuestPlan, mut next: i32) -> Option<i32> {
    for _ in 0..2 {
        let step = plan.step(next)?;
        let mut branches = step.sets.iter().filter(|s| s.next_step != -2);
        let branch = branches.next()?;
        if branches.next().is_some() {
            return None;
        }
        let [goal] = branch.objectives.as_slice() else {
            return None;
        };
        match goal.kind {
            ot::KILL_ACTOR
                if goal.group1 == SnoGroup::Actor as i32 && goal.sno1 > 0 && goal.count == 1 =>
            {
                return Some(goal.sno1)
            }
            ot::CONDITION => next = branch.next_step,
            _ => return None,
        }
    }
    None
}

fn actors(arc: &CascArchive, entry: &SceneEntry) -> Option<Vec<Marker>> {
    let mut out = vec![];
    for &id in &entry.marker_sets {
        let set = MarkerSet::parse(&arc.read_sno(id).ok()?).ok()?;
        if set.sno_id != id {
            return None;
        }
        out.extend(set.markers.into_iter().filter(|m| {
            m.marker_type == 0 && m.sno_group == SnoGroup::Actor as i32 && m.sno_id > 0
        }));
    }
    Some(out)
}

// Mode 2 appears on entrance portals, mode 3 on exits. A start on the same
// scene and a usable route to the marker are required as independent evidence.
fn entrance(m: &Marker, name: &str) -> bool {
    const MODE: i32 = 0x80a01;
    let mut tags = m.tags.iter().filter(|t| t.1 == MODE);
    name.to_ascii_lowercase().starts_with("g_portal_")
        && tags.next() == Some(&(0, MODE, 2))
        && tags.next().is_none()
        && m.tag_sno(TAG_DEST_WORLD).is_none()
        && m.pos.into_iter().all(f32::is_finite)
}

fn grid_tiles(family: &[&SceneEntry]) -> Option<Vec<PlanTile>> {
    let mut cells = BTreeMap::new();
    let mut size = None;
    for s in family.iter().copied().filter(|s| !s.variant) {
        // A thin strip can be the only passage between its neighbours.
        if s.walkable == 0 {
            continue;
        }
        let (east, south) = s.grid?;
        if s.appearance_sno <= 0
            || s.nav_exits == 0
            || s.squares.0 == 0
            || s.squares.1 == 0
            || size.replace(s.squares).is_some_and(|old| old != s.squares)
            || cells.insert((south, east), s).is_some()
        {
            return None;
        }
    }
    if cells.len() < 2 {
        return None;
    }
    let min_x = cells.keys().map(|c| c.0).min()?;
    let min_y = cells.keys().map(|c| c.1).min()?;
    cells
        .into_iter()
        .map(|((x, y), s)| {
            let (w, h) = s.world_size();
            Some(PlanTile {
                scene_sno: s.sno,
                origin: [
                    x.checked_sub(min_x)? as f32 * w,
                    y.checked_sub(min_y)? as f32 * h,
                ],
                exits: s.nav_exits,
                role: s.role,
            })
        })
        .collect()
}

fn assemble(
    arc: &CascArchive,
    model: &DataModel,
    target: &SceneEntry,
    zone: TriggerVolume,
) -> Option<(Vec<PlanTile>, [f32; 2], [f32; 3])> {
    let tiles = grid_tiles(&model.scenes.family(&target.family))?;
    let mut nav = NavWorld::default();
    let mut arrival = None;
    for t in &tiles {
        let e = model.scenes.get(t.scene_sno)?;
        let [x, y] = t.origin;
        let s = Scene::parse(&arc.read_sno(e.sno).ok()?).ok()?;
        if s.sno_id != e.sno || s.appearance_sno != e.appearance_sno {
            return None;
        }
        nav.push_tile(NavTile::from_scene(&s, x, y));
        for m in actors(arc, e)? {
            if !entrance(&m, model.name(m.sno_id).unwrap_or_default()) {
                continue;
            }
            let [start] = e.starts.as_slice() else {
                return None;
            };
            if start.id < 0 || !start.pos.into_iter().all(f32::is_finite) || arrival.is_some() {
                return None;
            }
            arrival = Some((
                [x + start.pos[0], y + start.pos[1]],
                [x + m.pos[0], y + m.pos[1]],
            ));
        }
    }
    let (start, back) = arrival?;
    let origin = tiles.iter().find(|t| t.scene_sno == target.sno)?.origin;
    let zone = zone.translated(origin);
    let spawn = nav.find_spawn(Some(start))?;
    let region = nav.component(spawn).ok()?;
    let return_point = region.nearest(back)?;
    let reachable = region.nearest_where([zone.center[0], zone.center[1]], |p| zone.contains(p))?;
    if zone.contains(spawn) || nav.walk_route(spawn, reachable).is_err() {
        return None;
    }
    // The coordinates may assemble a visually complete, disconnected map.
    for tile in &nav.tiles {
        region.nearest_where([tile.origin_x, tile.origin_y], |p| {
            tile.square_at(p[0], p[1]).is_some()
        })?;
    }
    Some((tiles, start, return_point))
}

/// Require the step to lie inside the marker’s quest range. Numeric step IDs
/// are not chronological. A fork cannot establish interval order.
fn within_range(q: &QuestPlan, step: i32, [first_q, first, last_q, last]: [i32; 4]) -> bool {
    if first_q != q.sno || last_q != q.sno {
        return false;
    }
    let mut at = if first == -1 { q.first_step } else { first };
    let mut included = false;
    for _ in 0..q.steps.len() {
        let Some(s) = q.step(at) else {
            return false;
        };
        included |= at == step;
        if at == last {
            return included;
        }
        let mut paths = s.sets.iter().filter(|s| s.next_step != -2);
        let Some(path) = paths.next() else {
            return false;
        };
        // Different actions may lead to the same step. Only different
        // destinations make the route through this interval ambiguous.
        if paths.any(|other| other.next_step != path.next_step) {
            return false;
        }
        at = path.next_step;
    }
    false
}

impl DataModel {
    fn grid_marker(
        &self,
        arc: &CascArchive,
        q: &QuestPlan,
        step: i32,
        trigger: &str,
        actor: i32,
    ) -> Option<(&SceneEntry, TriggerVolume)> {
        if self.group_of(actor) != Some(SnoGroup::Actor as i32) {
            return None;
        }
        let mut found = None;
        for entry in self.scenes.scenes.iter().filter(|s| {
            s.grid.is_some()
                && !s.variant
                && s.placements
                    .iter()
                    .any(|p| !p.is_encounter && p.sno == actor)
        }) {
            for m in actors(arc, entry)?
                .iter()
                .filter(|m| m.name.eq_ignore_ascii_case(trigger))
            {
                if self.group_of(m.sno_id) != Some(SnoGroup::Actor as i32) {
                    return None;
                }
                let zone = TriggerVolume::from_marker(self.name(m.sno_id)?, m, m.pos, entry.sno)?;
                let mut ranges = m.tags.iter().filter(|t| t.1 == TAG_QUEST_RANGE);
                if let Some(&(ty, _, raw)) = ranges.next() {
                    let id = raw as i32;
                    if ty != 2
                        || ranges.next().is_some()
                        || self.group_of(id) != Some(SnoGroup::QuestRange as i32)
                    {
                        return None;
                    }
                    if !quests::encounter_ranges(&arc.read_sno(id).ok()?)
                        .iter()
                        .any(|&r| within_range(q, step, r))
                    {
                        continue;
                    }
                }
                if found.replace((entry, zone)).is_some() {
                    return None;
                }
            }
        }
        found
    }

    fn quest_grid(
        &self,
        arc: &CascArchive,
        graph: &AreaGraph,
        q: &QuestPlan,
        sp: &StepPlan,
        act: u8,
    ) -> Option<AreaNode> {
        let parent = graph.by_level_area(sp.area_hint?)?;
        if parent.act != act || !matches!(parent.plan.kind, AreaLayoutKind::Stitched { .. }) {
            return None;
        }
        let mut branches = sp.sets.iter().filter(|s| s.next_step != -2);
        let set = branches.next()?;
        let [obj] = set.objectives.as_slice() else {
            return None;
        };
        if branches.next().is_some()
            || obj.kind != ot::TRIGGER
            || obj.count != 1
            || obj.trigger.is_empty()
        {
            return None;
        }
        let actor = following_actor(q, set.next_step)?;
        let (entry, zone) = self.grid_marker(arc, q, sp.id, &obj.trigger, actor)?;
        if graph.get(&entry.family).is_some()
            || graph.nodes.iter().any(|n| {
                !matches!(n.plan.kind, AreaLayoutKind::Stitched { .. })
                    && n.plan.tiles.iter().any(|t| t.scene_sno == entry.sno)
            })
        {
            return None;
        }
        let (tiles, start, return_point) = assemble(arc, self, entry, zone)?;
        let title = if obj.text.is_empty() {
            sp.title.clone()
        } else {
            obj.text.clone()
        };
        let breakables = q.step(set.next_step).and_then(|next| {
            let origin = tiles.iter().find(|t| t.scene_sno == entry.sno)?.origin;
            fixed_breakables(arc, self, q, next, entry, &obj.trigger, origin)
        });
        let grid = QuestGrid {
            breakables,
            quest: q.sno,
            step: sp.id,
            trigger: obj.trigger.clone(),
            parent: parent.plan.id.clone(),
            start,
            return_point,
        };
        let plan = AreaPlan {
            world_sno: parent.plan.world_sno,
            level_area_sno: parent.plan.level_area_sno,
            id: entry.family.clone(),
            title,
            theme: ThemeMatch {
                family: entry.family.clone(),
                score: 1.,
            },
            kind: AreaLayoutKind::Grid,
            tiles,
            is_safe: false,
            is_hub: false,
        };
        Some(AreaNode {
            plan,
            act,
            depth: parent.depth.saturating_add(1),
            links: vec![parent.plan.id.clone()],
            aliases: vec![],
            quest_grid: Some(grid),
            quest_floor: None,
        })
    }

    /// Append only unambiguous, separately traversable encounter grids. Parent
    /// links and generated layouts retain their existing order and identity.
    pub fn campaign_graph(&self, arc: &CascArchive, acts: &[u8]) -> AreaGraph {
        let mut graph = self.area_graph(acts);
        let mut candidates = BTreeMap::new();
        for act in self.acts.iter().filter(|a| acts.contains(&a.number)) {
            for q in act.quests.iter().filter_map(|&id| quests::decode(arc, id)) {
                for sp in q.chain() {
                    if let Some(node) = self.quest_grid(arc, &graph, &q, sp, act.number) {
                        candidates
                            .entry(node.plan.id.clone())
                            .and_modify(|n| *n = None)
                            .or_insert(Some(node));
                    }
                }
            }
        }
        for child in candidates.into_values().flatten() {
            if let Some(parent) = graph.nodes.iter_mut().find(|n| n.plan.id == child.links[0]) {
                parent.links.push(child.plan.id.clone());
                graph.nodes.push(child);
            }
        }
        graph
    }
}

#[cfg(test)]
mod tests {
    use super::quests::{ObjectivePlan, ObjectiveSetPlan};
    use super::*;
    use opend3_formats::world_data::SceneRole;

    fn tile(id: i32, grid: (i32, i32)) -> SceneEntry {
        SceneEntry {
            sno: id,
            name: format!("room{id}"),
            family: "district".into(),
            variant: false,
            squares: (5, 5),
            appearance_sno: 10 + id,
            walkable: 5,
            name_exits: 0,
            nav_exits: 3,
            role: SceneRole::Normal,
            grid: Some(grid),
            marker_sets: vec![],
            portals: vec![],
            starts: vec![],
            placements: vec![],
        }
    }

    #[test]
    fn grid_preserves_thin_corridors_and_excludes_variant_coordinates() {
        let a = tile(1, (-1, 0));
        let b = tile(2, (0, 0));
        let c = tile(3, (0, -1));
        let mut variant = tile(4, (0, 0));
        variant.variant = true;
        let t = grid_tiles(&[&a, &b, &c, &variant]).unwrap();
        assert_eq!(
            t.iter()
                .map(|p| (p.scene_sno, p.origin))
                .collect::<Vec<_>>(),
            [(3, [0., 12.5]), (1, [12.5, 0.]), (2, [12.5, 12.5])]
        );
        assert!(grid_tiles(&[&a, &b, &b]).is_none());
        let mut other = b.clone();
        other.squares = (4, 4);
        assert!(grid_tiles(&[&a, &other]).is_none());
        other = b.clone();
        other.appearance_sno = -1;
        assert!(grid_tiles(&[&a, &other]).is_none());
        assert!(grid_tiles(&[&a, &variant]).is_none());
    }

    #[test]
    fn return_portal_is_unambiguous_and_does_not_override_a_destination() {
        let mut m = Marker {
            name: "gate".into(),
            marker_type: 0,
            quat_xyzw: [0., 0., 0., 1.],
            pos: [1., 2., 3.],
            sno_group: 1,
            sno_id: 2,
            scale: 1.,
            tags: vec![(0, 0x80a01, 2)],
        };
        assert!(entrance(&m, "g_Portal_Gate"));
        assert!(!entrance(&m, "environment"));
        m.tags.push((2, TAG_DEST_WORLD, 921));
        assert!(!entrance(&m, "g_Portal_Gate"));
        m.tags[1] = (0, 0x80a01, 2);
        assert!(!entrance(&m, "g_Portal_Gate"));
        m.tags = vec![(0, 0x80a01, 3)];
        assert!(!entrance(&m, "g_Portal_Gate"));
    }

    #[test]
    fn corroborating_fight_must_be_a_unique_typed_target_on_the_actual_branch() {
        let step = |id, kind, sno1, next_step| StepPlan {
            id,
            area_hint: None,
            name: String::new(),
            title: String::new(),
            sets: vec![ObjectiveSetPlan {
                next_step,
                objectives: vec![ObjectivePlan {
                    id: 3,
                    kind,
                    count: 1,
                    group1: 1,
                    sno1,
                    group2: -1,
                    sno2: -1,
                    gbid: -1,
                    condition_item: -1,
                    trigger: String::new(),
                    text: String::new(),
                }],
            }],
        };
        let mut q = QuestPlan {
            sno: 5,
            name: String::new(),
            title: String::new(),
            description: String::new(),
            first_step: 1,
            entries: vec![],
            steps: vec![
                step(1, ot::CONDITION, -1, 2),
                step(2, ot::KILL_ACTOR, 81, 3),
            ],
            completions: vec![],
        };
        assert_eq!(following_actor(&q, 1), Some(81));
        assert_eq!(following_actor(&q, 2), Some(81));
        assert!(within_range(&q, 2, [5, -1, 5, 2]));
        assert!(!within_range(&q, 1, [5, 2, 5, 2]));
        assert!(!within_range(&q, 1, [5, -1, 6, 2]));
        assert!(!within_range(&q, 1, [5, -1, 5, 404]));
        let mut other = q.steps[1].sets[0].clone();
        other.next_step = -2;
        q.steps[0].sets.push(other);
        assert_eq!(following_actor(&q, 1), Some(81));
        q.steps[0].sets[1].next_step = 2;
        assert!(within_range(&q, 2, [5, -1, 5, 2]));
        assert_eq!(following_actor(&q, 1), None);
        q.steps[0].sets[1].next_step = 3;
        assert!(!within_range(&q, 2, [5, -1, 5, 2]));
        assert_eq!(following_actor(&q, 1), None);
        q.steps[1].sets[0].objectives[0].group1 = 22;
        assert_eq!(following_actor(&q, 2), None);
    }
}
