//! Resolve quest references to packed world targets. Missing script behavior can
//! use a labeled substitute action. An unbound objective remains unsatisfied.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

use opend3_formats::casc::CascArchive;
use opend3_formats::gamebalance::{GameBalance, GameBalanceTable};
use opend3_formats::SnoGroup;
use opend3_sim::story::{
    ConvLine, Conversation, Objective, ObjectiveKind, ObjectiveSet, Quest, Step, Story, ENTRY_STEP,
};

use super::content::WorldContent;
use super::graph::AreaGraph;
use super::quests::{
    self, objective_type as ot, ConversationPlan, ObjectivePlan, ObjectiveSetPlan, QuestPlan,
    StepPlan,
};
use super::{AreaLayoutKind, DataModel};
use crate::trigger::TriggerVolume;

mod dialogue;
mod discovery;
mod floor;
mod handoff;

/// Monsters per "kill the group" objective.
pub const WAVE_SIZE: u32 = 5;

/// An NPC or gizmo the story places.
#[derive(Clone, Debug, PartialEq)]
pub struct StoryActor {
    pub id: String,
    pub actor_sno: i32,
    pub area_id: String,
    /// Marker position; `None` = place near the area's arrival point.
    pub pos: Option<[f32; 3]>,
    /// Display name hint (objective text) for gizmos.
    pub label: String,
    /// Town service (`catalog::npc_role`), `0` for story-only NPCs.
    pub role: u8,
}

/// A voice clip to pack: `(audio key, sound bank sno, entry index)`.
pub type VoiceRef = (String, i32, u32);

#[derive(Clone, Debug, Default)]
pub struct StoryStats {
    pub quests: usize,
    pub steps: usize,
    pub objectives: usize,
    /// Objectives bound to a concrete target in the packed world.
    pub concrete: usize,
    /// Playable objectives with a substitute requirement or placement.
    pub approximate: usize,
    /// Objectives missing any usable event binding.
    pub scripted: usize,
    pub conversations: usize,
    pub lines: usize,
    pub voiced_lines: usize,
}

#[derive(Clone, Debug, Default)]
pub struct StoryBuild {
    pub story: Story,
    pub npcs: Vec<StoryActor>,
    pub gizmos: Vec<StoryActor>,
    pub voices: Vec<VoiceRef>,
    /// (area, exact trigger key) to one or more fixed or tile-relative bounds.
    pub volumes: BTreeMap<(String, String), Vec<TriggerVolume>>,
    pub stats: StoryStats,
}

/// Lower-case actor name: the stable id of NPCs, gizmos and monsters.
pub fn actor_id(model: &DataModel, actor_sno: i32) -> String {
    model.name(actor_sno).unwrap_or("").to_ascii_lowercase()
}

/// Where an actor stands: area id and, for fixed layouts, its position.
type Placement = (String, Option<[f32; 3]>);
type TriggerPlacement = (String, Option<[f32; 3]>, i32, Option<TriggerVolume>);

struct ItemMarker {
    area: String,
    pos: [f32; 3],
    actor: i32,
}

struct Places {
    /// Fixed hub actors with one complete, unambiguous quest interval.
    hub_actors: HashMap<String, Vec<handoff::HubActor>>,
    /// actor sno → (area id, position when the area has a fixed layout).
    by_actor: HashMap<i32, Vec<Placement>>,
    /// Fixed actor placements starting at an explicit (quest, step, actor).
    by_step: HashMap<(i32, i32, i32), Vec<Placement>>,
    /// Fixed markers whose quest range ends at this exact step.
    ending: HashMap<(i32, i32), Vec<(i32, String)>>,
    /// Fixed named markers with a quest-range endpoint, for item pickups.
    item_markers: HashMap<(i32, i32, String), Option<ItemMarker>>,
    /// scene sno → area id.
    by_scene: HashMap<i32, Vec<String>>,
    /// area id → neighbour ids.
    links: HashMap<String, Vec<String>>,
    triggers: HashMap<String, Vec<TriggerPlacement>>,
    enemies: std::collections::HashSet<i32>,
}

// Type 5 stores a group hash. A marker can belong to two groups, but
// repeating a hash in both slots must not count the same spawn twice.
pub(super) fn group_tags(marker: &opend3_formats::markerset::Marker) -> impl Iterator<Item = i32> {
    let tag = |key| {
        marker
            .tags
            .iter()
            .find(|&&(ty, id, _)| ty == 5 && id == key)
            .map(|t| t.2 as i32)
    };
    let first = tag(0x8020e);
    first
        .into_iter()
        .chain(tag(0x8020f).filter(move |v| Some(*v) != first))
}

/// Keep the whole group unresolved if even one source cannot be quantified.
/// The spawn runner can dispatch at most 256 actors per counter.
#[derive(Clone, Debug, Default)]
pub(super) struct FixedGroup {
    pub(super) members: Vec<i32>,
    pub(super) uses_spawner: bool,
    /// World-space origins for one typed, non-spawner marker per member.
    /// An empty vector means that the group must use ordinary area spawning.
    pub(super) sites: Vec<[f32; 3]>,
    unresolved: bool,
    unresolved_sites: bool,
}

pub(super) fn site_xy_bits(pos: [f32; 3]) -> [u32; 2] {
    [pos[0], pos[1]].map(|v| if v == 0. { 0 } else { v.to_bits() })
}

impl FixedGroup {
    fn add_at(&mut self, source: Option<super::actors::FixedSpawn>, pos: Option<[f32; 3]>) {
        let Some((actor, count, spawner)) =
            source.and_then(|s| Some((s.actor_sno, s.count?, s.from_spawner)))
        else {
            self.unresolved = true;
            self.unresolved_sites = true;
            return;
        };
        if actor <= 0 || count == 0 || count as usize > 256 - self.members.len() {
            self.unresolved = true;
            self.unresolved_sites = true;
            return;
        }
        self.uses_spawner |= spawner;
        let exact =
            !spawner && count == 1 && pos.is_some_and(|p| p.into_iter().all(f32::is_finite));
        if exact {
            self.sites.push(pos.expect("exact fixed marker position"));
        } else {
            self.sites.clear();
            self.unresolved_sites = true;
        }
        self.members
            .extend(std::iter::repeat_n(actor, count as usize));
    }

    pub(super) fn complete(&self) -> bool {
        !self.unresolved && !self.members.is_empty()
    }

    fn sites_complete(&self) -> bool {
        if self.unresolved_sites || self.sites.len() != self.members.len() {
            return false;
        }
        let mut seen = BTreeSet::new();
        self.sites.iter().all(|&p| seen.insert(site_xy_bits(p)))
    }
}

pub(super) type FixedGroups = HashMap<i32, BTreeMap<String, FixedGroup>>;

/// Share the exact same membership between the reserve and quest compiler.
/// A candidate dungeon pool is never a live wave. If a marker set is
/// unreadable, do not bind a subset of a potentially larger group.
pub(super) fn fixed_groups(arc: &CascArchive, model: &DataModel, graph: &AreaGraph) -> FixedGroups {
    use opend3_formats::markerset::MarkerSet;
    let mut groups = FixedGroups::new();
    for act in model
        .acts
        .iter()
        .filter(|a| graph.nodes.iter().any(|n| n.act == a.number))
    {
        let mut hashes = BTreeSet::new();
        for plan in act.quests.iter().filter_map(|q| quests::decode(arc, *q)) {
            for o in plan
                .chain()
                .iter()
                .flat_map(|s| &s.sets)
                .filter(|set| set.next_step != -2)
                .flat_map(|s| &s.objectives)
            {
                if o.kind == ot::KILL_GROUP && !o.trigger.is_empty() && o.count == 1 {
                    hashes.insert(opend3_formats::gamebalance::gbid_hash(&o.trigger));
                }
            }
        }
        if hashes.is_empty() {
            continue;
        }
        for node in graph.nodes.iter().filter(|n| {
            n.act == act.number && !matches!(n.plan.kind, AreaLayoutKind::Stitched { .. })
        }) {
            let mut area = BTreeMap::<i32, FixedGroup>::new();
            let nav_spawn = crate::world_build::fixed_nav(arc, model, node);
            let component = nav_spawn
                .as_ref()
                .and_then(|(nav, spawn)| nav.component(*spawn).ok());
            let complete = node.plan.tiles.iter().all(|t| {
                let Some(sc) = model.scenes.get(t.scene_sno) else {
                    return false;
                };
                sc.marker_sets.iter().filter(|&&id| id > 0).all(|&id| {
                    let Ok(ms) = arc.read_sno(id).and_then(|b| MarkerSet::parse(&b)) else {
                        return false;
                    };
                    if ms.sno_id != id {
                        return false;
                    }
                    for marker in &ms.markers {
                        let pos = nav_spawn.as_ref().zip(component.as_ref()).and_then(
                            |((nav, _), comp)| {
                                let x = marker.pos[0] + t.origin[0];
                                let y = marker.pos[1] + t.origin[1];
                                let height = nav.height_at(x, y)?;
                                let p = [x, y, height];
                                (height.is_finite() && comp.contains(p)).then_some(p)
                            },
                        );
                        for hash in group_tags(marker).filter(|h| hashes.contains(h)) {
                            area.entry(hash)
                                .or_default()
                                .add_at(super::actors::fixed_spawn(arc, model, marker), pos);
                        }
                    }
                    true
                })
            });
            if complete {
                for (hash, group) in area {
                    groups
                        .entry(hash)
                        .or_default()
                        .insert(node.plan.id.clone(), group);
                }
            }
        }
    }
    groups
}

impl Places {
    fn build(
        arc: &CascArchive,
        model: &DataModel,
        graph: &AreaGraph,
        groups: &FixedGroups,
    ) -> Self {
        use opend3_formats::markerset::MarkerSet;
        let mut triggers: HashMap<String, Vec<TriggerPlacement>> = HashMap::new();
        let names: std::collections::HashSet<_> = model
            .acts
            .iter()
            .filter(|a| graph.nodes.iter().any(|n| n.act == a.number))
            .flat_map(|a| &a.quests)
            .filter_map(|q| quests::decode(arc, *q))
            .flat_map(|q| q.steps)
            .flat_map(|s| s.sets)
            .flat_map(|s| s.objectives)
            .filter(|o| !o.trigger.is_empty())
            .map(|o| o.trigger.to_ascii_lowercase())
            .collect();
        let mut by_actor: HashMap<i32, Vec<Placement>> = HashMap::new();
        let mut by_scene: HashMap<i32, Vec<String>> = HashMap::new();
        let mut by_step: HashMap<_, Vec<Placement>> = HashMap::new();
        let mut ending: HashMap<_, Vec<_>> = HashMap::new();
        let mut item_markers = HashMap::new();
        let mut hub_actors: HashMap<_, Vec<_>> = HashMap::new();
        let mut ranges = HashMap::new();
        let mut links = HashMap::new();
        for n in &graph.nodes {
            links.insert(n.plan.id.clone(), n.links.clone());
            let stitched = matches!(n.plan.kind, AreaLayoutKind::Stitched { .. });
            let tiles: Vec<(i32, [f32; 2])> = if stitched {
                model
                    .scenes
                    .theme(&n.plan.theme.family)
                    .iter()
                    .map(|s| (s.sno, [0.0, 0.0]))
                    .collect()
            } else {
                n.plan
                    .tiles
                    .iter()
                    .map(|t| (t.scene_sno, t.origin))
                    .collect()
            };
            for (scene, origin) in tiles {
                by_scene.entry(scene).or_default().push(n.plan.id.clone());
                let Some(s) = model.scenes.get(scene) else {
                    continue;
                };
                for set_id in &s.marker_sets {
                    let Ok(ms) = arc.read_sno(*set_id).and_then(|b| MarkerSet::parse(&b)) else {
                        continue;
                    };
                    for marker in &ms.markers {
                        // A procedural tile pool cannot establish either a fixed
                        // location or the number of live members of a group.
                        if marker.marker_type != 0
                            || marker.sno_group != SnoGroup::Actor as i32
                            || marker.sno_id <= 0
                            || (stitched && !names.contains(&marker.name.to_ascii_lowercase()))
                            || model.group_of(marker.sno_id) != Some(SnoGroup::Actor as i32)
                        {
                            continue;
                        }
                        let [x, y, z] = marker.pos;
                        let pos = [x + origin[0], y + origin[1], z];
                        let name = marker.name.to_ascii_lowercase();
                        if names.contains(&name) {
                            triggers.entry(name).or_default().push((
                                n.plan.id.clone(),
                                (!stitched).then_some(pos),
                                marker.sno_id,
                                model.name(marker.sno_id).and_then(|name| {
                                    TriggerVolume::from_marker(
                                        name,
                                        marker,
                                        pos,
                                        if stitched { scene } else { -1 },
                                    )
                                }),
                            ));
                        }
                        if stitched {
                            continue;
                        }
                        if let Some(id) = marker
                            .tags
                            .iter()
                            .find(|&&(ty, key, _)| {
                                ty == 2 && key == opend3_formats::markerset::TAG_QUEST_RANGE
                            })
                            .map(|t| t.2 as i32)
                            .filter(|&id| model.group_of(id) == Some(SnoGroup::QuestRange as i32))
                        {
                            let rows = ranges.entry(id).or_insert_with(|| {
                                arc.read_sno(id)
                                    .ok()
                                    .and_then(|raw| {
                                        opend3_formats::quest::QuestRange::parse(&raw).ok()
                                    })
                                    .filter(|r| r.sno_id == id)
                                    .map(|r| r.intervals)
                                    .unwrap_or_default()
                            });
                            if n.plan.is_hub && ms.sno_id == *set_id {
                                if let Some(entry) = handoff::HubActor::from_marker(
                                    marker,
                                    (scene, ms.sno_id),
                                    pos,
                                    rows,
                                ) {
                                    hub_actors.entry(n.plan.id.clone()).or_default().push(entry);
                                }
                            }
                            for &[q, step, end_q, end_step] in rows.iter() {
                                if q > 0 && q == end_q && end_step >= 0 {
                                    if !marker.name.is_empty()
                                        && pos.into_iter().all(f32::is_finite)
                                    {
                                        item_markers
                                            .entry((q, end_step, marker.name.to_ascii_lowercase()))
                                            .and_modify(|m| *m = None)
                                            .or_insert_with(|| {
                                                Some(ItemMarker {
                                                    area: n.plan.id.clone(),
                                                    pos,
                                                    actor: marker.sno_id,
                                                })
                                            });
                                    }
                                    ending
                                        .entry((q, end_step))
                                        .or_default()
                                        .push((marker.sno_id, n.plan.id.clone()));
                                }
                                if q > 0 && step >= 0 {
                                    by_step
                                        .entry((q, step, marker.sno_id))
                                        .or_default()
                                        .push((n.plan.id.clone(), Some(pos)));
                                }
                            }
                        }
                    }
                }
                for p in s.placements.iter().filter(|p| !p.is_encounter) {
                    let pos =
                        (!stitched).then(|| [p.pos[0] + origin[0], p.pos[1] + origin[1], p.pos[2]]);
                    let v = by_actor.entry(p.sno).or_default();
                    if !v
                        .iter()
                        .any(|(a, q)| *a == n.plan.id && (q.is_none() || *q == pos))
                    {
                        v.push((n.plan.id.clone(), pos));
                    }
                }
            }
        }
        let ids = groups
            .values()
            .flat_map(|areas| {
                areas
                    .values()
                    .filter(|g| g.complete())
                    .flat_map(|g| g.members.iter().copied())
            })
            .collect();
        let enemies = super::actors::monster_infos(arc, model, &ids)
            .iter()
            .filter(|m| super::content::is_enemy(arc, m))
            .map(|m| m.actor_sno)
            .collect();
        Self {
            hub_actors,
            enemies,
            triggers,
            item_markers,
            by_actor,
            by_step,
            ending,
            by_scene,
            links,
        }
    }

    /// Graph distance between two areas (`u32::MAX` when unconnected).
    fn distance(&self, from: &str, to: &str) -> u32 {
        if from == to {
            return 0;
        }
        let mut seen: HashMap<&str, u32> = HashMap::new();
        let mut q = VecDeque::new();
        seen.insert(from, 0);
        q.push_back(from);
        while let Some(a) = q.pop_front() {
            let d = seen[a];
            for l in self.links.get(a).into_iter().flatten() {
                if seen.contains_key(l.as_str()) {
                    continue;
                }
                if l == to {
                    return d + 1;
                }
                seen.insert(l, d + 1);
                q.push_back(l);
            }
        }
        u32::MAX
    }
}

// Auxiliary sets describe sources, never exits. Pair only complete, typed
// lists within one set. Dropping a bad row would shift every later pairing.
fn auxiliary(step: &StepPlan, kind: i32) -> &[ObjectivePlan] {
    let mut sets = step
        .sets
        .iter()
        .filter(|s| s.next_step == -2 && s.objectives.iter().any(|o| o.kind == kind));
    let Some(set) = sets.next() else { return &[] };
    if sets.next().is_some() {
        return &[];
    }
    &set.objectives
}

fn interaction_sources<'a>(
    step: &'a StepPlan,
    set: &ObjectiveSetPlan,
    index: usize,
) -> &'a [ObjectivePlan] {
    let obj = &set.objectives[index];
    if !matches!(
        obj.kind,
        ot::ITEM | ot::DESTROY_ACTOR | ot::CONDITION | ot::TRIGGER
    ) {
        return &[];
    }
    let sources = auxiliary(step, ot::INTERACT_ACTOR);
    if sources.is_empty()
        || !sources.iter().all(|s| {
            s.kind == ot::INTERACT_ACTOR
                && s.group1 == SnoGroup::Actor as i32
                && s.sno1 > 0
                && s.count == 1
        })
    {
        return &[];
    }
    // Items and named switches take precedence over a trailing script flag.
    // Never lend a container to a different branch or a portal/kill condition.
    let explicit = step
        .sets
        .iter()
        .filter(|s| s.next_step != -2)
        .flat_map(|s| &s.objectives)
        .any(|o| matches!(o.kind, ot::ITEM | ot::DESTROY_ACTOR));
    if explicit && !matches!(obj.kind, ot::ITEM | ot::DESTROY_ACTOR) {
        return &[];
    }
    if !explicit
        && (set.objectives.len() != 1
            || step.sets.iter().filter(|s| s.next_step != -2).count() != 1)
    {
        return &[];
    }
    let same = |o: &&ObjectivePlan| o.kind == obj.kind;
    let count = set.objectives.iter().filter(same).count();
    if count == 1 && sources.len() == obj.count.max(1) as usize {
        return sources;
    }
    if count == sources.len() && set.objectives.iter().filter(same).all(|o| o.count == 1) {
        let i = set.objectives[..index].iter().filter(same).count();
        return &sources[i..=i];
    }
    &[]
}

fn condition_item(o: &ObjectivePlan, step: &StepPlan, items: &HashMap<i32, i32>) -> Option<i32> {
    let id = o.condition_item;
    (o.kind == ot::CONDITION
        && o.count == 1
        && o.sno1 == -1
        && o.sno2 == -1
        && id != -1
        && (o.gbid == -1 || o.gbid == id)
        && items.contains_key(&id)
        && step
            .sets
            .iter()
            .filter(|s| s.next_step != -2)
            .flat_map(|s| &s.objectives)
            .count()
            == 1)
        .then_some(id)
}

fn death_condition(o: &ObjectivePlan) -> bool {
    let name = o.trigger.to_ascii_lowercase();
    o.kind == ot::CONDITION
        && (name.ends_with("dead") || name.ends_with("killed"))
        && !name
            .split('_')
            .any(|part| condition_subject(part).is_some())
}

// A death flag is an inference even with an exact named actor. Only accept
// a single complete terminal token from an authored quest-range endpoint.
fn death_subject(key: &str) -> Option<&str> {
    key.strip_suffix("isdead")
        .or_else(|| key.strip_suffix("killed"))
        .or_else(|| key.strip_suffix("dead"))
        .filter(|name| !name.is_empty() && !name.contains('_') && !name.starts_with("all"))
}

fn condition_subject(key: &str) -> Option<&str> {
    key.strip_prefix("talkto")
        .or_else(|| key.strip_prefix("talk"))
        .or_else(|| key.strip_prefix("follow"))
        .or_else(|| key.strip_prefix("spokewith"))
        .or_else(|| key.strip_suffix("talkedto"))
        .or_else(|| key.strip_suffix("found"))
        .or_else(|| key.strip_prefix("found"))
        .filter(|v| !v.is_empty())
}

/// A mixed, fixed group needs a separate counter per actor. The checkpoint
/// stores these in catalog order, so retain the original source objective ID.
/// Do not bind a partial group or collapse a spawner into one enemy.
fn group_counters_with_sites<'a>(
    objective: &Objective,
    members: &[i32],
    sites: Option<&[[f32; 3]]>,
    resolve: impl Fn(i32) -> Option<&'a str>,
) -> Option<Vec<Objective>> {
    if members.is_empty()
        || members.len() != objective.needed as usize
        || sites.is_some_and(|positions| positions.len() != members.len())
    {
        return None;
    }
    let mut counts: BTreeMap<&'a str, (u32, Vec<[f32; 3]>)> = BTreeMap::new();
    for (i, &actor) in members.iter().enumerate() {
        let entry = counts.entry(resolve(actor)?).or_insert((0, Vec::new()));
        entry.0 += 1;
        if let Some(positions) = sites {
            entry.1.push(positions[i]);
        }
    }
    Some(
        counts
            .into_iter()
            .map(|(id, (needed, sites))| Objective {
                kind: ObjectiveKind::KillActor,
                target: id.to_owned(),
                needed,
                sites,
                approximation: String::new(),
                ..objective.clone()
            })
            .collect(),
    )
}

fn order_alternatives(sets: &mut [ObjectiveSet]) {
    let substitute = |o: &Objective| {
        !o.optional && o.kind == ObjectiveKind::Trigger && !o.approximation.is_empty()
    };
    let action = |o: &Objective| {
        !o.optional && !matches!(o.kind, ObjectiveKind::Scripted | ObjectiveKind::Trigger)
    };
    let exits: Vec<_> = sets
        .iter()
        .filter(|s| {
            s.objectives.iter().any(action)
                && s.objectives
                    .iter()
                    .all(|o| o.optional || o.kind != ObjectiveKind::Scripted)
        })
        .map(|s| (s.next_step, !s.objectives.iter().any(substitute)))
        .collect();
    for set in sets.iter_mut() {
        if !exits.iter().any(|(next, _)| *next == set.next_step) {
            continue;
        }
        if set.objectives.iter().any(action) && !exits.contains(&(set.next_step, true)) {
            // An inferred confirmation follows the actual group/switch.
            set.objectives.sort_by_key(substitute);
        } else {
            for o in set.objectives.iter_mut().filter(|o| substitute(o)) {
                o.kind = ObjectiveKind::Scripted;
                o.approximation = format!("unresolved alternative for {}", o.target);
            }
        }
    }
    sets.sort_by_key(|s| {
        s.objectives
            .iter()
            .any(|o| !o.optional && o.kind == ObjectiveKind::Scripted)
    });
}

struct Builder<'a> {
    arc: &'a CascArchive,
    model: &'a DataModel,
    graph: &'a AreaGraph,
    content: &'a WorldContent,
    places: Places,
    conv_cache: BTreeMap<i32, Option<ConversationPlan>>,
    items: HashMap<i32, i32>,
    /// Endpoints of the encounter's authored quest range, never a name substring.
    fights: HashMap<(i32, i32), (String, String)>,
    out: StoryBuild,
}

impl Builder<'_> {
    fn conversation(&mut self, sno: i32) -> Option<ConversationPlan> {
        let arc = self.arc;
        self.conv_cache
            .entry(sno)
            .or_insert_with(|| quests::decode_conversation(arc, sno))
            .clone()
    }

    fn placement(&self, actor: i32, context: &str, step: (i32, i32)) -> Option<Placement> {
        let act = self.graph.get(context)?.act;
        let nearest = |spots: &Vec<Placement>| {
            spots
                .iter()
                .filter(|(area, _)| self.graph.get(area).is_some_and(|n| n.act == act))
                .filter_map(|p| {
                    let d = self.places.distance(context, &p.0);
                    (d != u32::MAX).then_some(((d, p.1.is_none()), p))
                })
                .min_by_key(|(rank, _)| *rank)
                .map(|(_, p)| p.clone())
        };
        self.places
            .by_step
            .get(&(step.0, step.1, actor))
            .and_then(nearest)
            .or_else(|| self.places.by_actor.get(&actor).and_then(nearest))
    }

    // A verb plus an actor name is only a placement hint. Require the actor
    // in this scene or at the authored quest boundary, never a remote namesake.
    fn condition_actor(
        &self,
        key: &str,
        context: &str,
        q: i32,
        step: i32,
        next: i32,
    ) -> Option<(i32, i32)> {
        let name = condition_subject(key)?;
        let actor = self.arc.find_sno(SnoGroup::Actor as i32, name);
        for at in [step, next] {
            for id in [
                actor,
                self.arc
                    .find_sno(SnoGroup::Actor as i32, &format!("{name}npc")),
            ]
            .into_iter()
            .flatten()
            {
                if self
                    .places
                    .by_step
                    .get(&(q, at, id))
                    .is_some_and(|p| p.iter().any(|(a, _)| a == context))
                {
                    return Some((id, at));
                }
            }
        }
        let id = actor?;
        self.places
            .by_actor
            .get(&id)?
            .iter()
            .any(|(a, pos)| a == context && pos.is_some())
            .then_some((id, step))
    }

    fn place(
        &mut self,
        obj: &mut Objective,
        actor: i32,
        context: &str,
        label: &str,
        step: (i32, i32),
    ) {
        // A shared tile pool alone cannot select a remote dungeon for an item.
        let (area, pos) = self
            .placement(actor, context, step)
            .filter(|(area, pos)| {
                obj.kind != ObjectiveKind::CollectItem
                    || area == context
                    || pos.is_some()
                    || self
                        .places
                        .by_actor
                        .get(&actor)
                        .is_none_or(|spots| spots.len() == 1)
            })
            .unwrap_or_else(|| (context.to_owned(), None));
        obj.area = area.clone();
        let npc = obj.kind == ObjectiveKind::Talk;
        let list = if npc {
            &mut self.out.npcs
        } else {
            &mut self.out.gizmos
        };
        let count = if npc { 1 } else { obj.needed };
        let mut spots = vec![pos];
        for (a, p) in self.places.by_actor.get(&actor).into_iter().flatten() {
            if a == &area && p.is_some() && !spots.contains(p) {
                spots.push(*p);
            }
        }
        for i in 0..count.min(256) {
            let id = if npc {
                obj.target.clone()
            } else {
                obj.gizmo_id(i)
            };
            let pos = spots.get(i as usize).copied().flatten();
            if pos.is_none() && obj.approximation.is_empty() {
                obj.approximation = "unanchored placement".into();
            }
            if !area.is_empty() && !list.iter().any(|a| a.id == id && a.area_id == area) {
                list.push(StoryActor {
                    id,
                    actor_sno: actor,
                    area_id: area.clone(),
                    pos,
                    label: label.to_owned(),
                    role: 0,
                });
            }
        }
    }

    fn place_sources(
        &mut self,
        obj: &mut Objective,
        sources: &[ObjectivePlan],
        actor: i32,
        context: &str,
        label: &str,
        step: (i32, i32),
    ) {
        if sources.len() <= 1 {
            self.place(obj, actor, context, label, step);
            return;
        }
        // A counted objective has one area. An incompatible second container
        // must stay unanchored there, or its activation could never be accepted.
        for (i, source) in sources.iter().take(256).enumerate() {
            let (area, pos) = self
                .placement(source.sno1, context, step)
                .unwrap_or_else(|| (context.to_owned(), None));
            if i == 0 {
                obj.area = area.clone();
            }
            let id = obj.gizmo_id(i as u32);
            if !obj.area.is_empty()
                && !self
                    .out
                    .gizmos
                    .iter()
                    .any(|g| g.area_id == obj.area && g.id == id)
            {
                self.out.gizmos.push(StoryActor {
                    id,
                    actor_sno: source.sno1,
                    area_id: obj.area.clone(),
                    pos: pos.filter(|_| area == obj.area),
                    label: label.to_owned(),
                    role: 0,
                });
            }
        }
    }

    fn scene_destination(
        &self,
        o: &ObjectivePlan,
        act: u8,
    ) -> Option<(String, opend3_sim::story::SceneTarget)> {
        if o.kind != ot::ENTER_SCENE
            || o.group1 != SnoGroup::Scene as i32
            || o.count != 1
            || self.model.group_of(o.sno1) != Some(SnoGroup::Scene as i32)
        {
            return None;
        }
        let mut nodes = self
            .places
            .by_scene
            .get(&o.sno1)?
            .iter()
            .filter_map(|id| self.graph.get(id))
            .filter(|n| n.act == act);
        let node = nodes.next()?;
        if nodes.next().is_some() {
            return None;
        }
        let scene = crate::world_build::fixed_scene_target(self.arc, self.model, node, o.sno1)?;
        Some((node.plan.id.clone(), scene))
    }

    fn destination(
        &self,
        o: &quests::ObjectivePlan,
        act: u8,
        context: &str,
    ) -> Option<(String, bool)> {
        let id = o.sno1;
        let candidates: Vec<_> = self
            .graph
            .nodes
            .iter()
            .filter(|n| {
                n.act == act
                    && match o.kind {
                        ot::ENTER_LEVEL_AREA => {
                            n.quest_grid.is_none()
                                && (n.plan.level_area_sno == id || n.aliases.contains(&id))
                        }
                        ot::ENTER_WORLD => n.quest_grid.is_none() && n.plan.world_sno == id,
                        ot::ENTER_SCENE => self
                            .places
                            .by_scene
                            .get(&id)
                            .is_some_and(|v| v.contains(&n.plan.id)),
                        _ => false,
                    }
            })
            .collect();
        let n = candidates
            .iter()
            .min_by_key(|n| self.places.distance(context, &n.plan.id))?;
        Some((
            n.plan.id.clone(),
            candidates.len() > 1
                || o.kind == ot::ENTER_SCENE
                || n.aliases.contains(&id)
                || self
                    .model
                    .inferred_pairs
                    .contains(&(n.plan.world_sno, n.plan.level_area_sno)),
        ))
    }

    /// A -2 set supplies hints such as the two containers for a pair of items.
    /// It cannot bypass the actual objectives by completing a different branch.
    #[allow(clippy::too_many_arguments)]
    fn objective(
        &mut self,
        q: i32,
        sp: &quests::StepPlan,
        o: &quests::ObjectivePlan,
        optional: bool,
        context: &str,
        act: u8,
        sources: &[ObjectivePlan],
        next: i32,
    ) -> Objective {
        let mut obj = Objective {
            scene: None,
            sites: Vec::new(),
            id: o.id,
            kind: ObjectiveKind::Scripted,
            needed: o.count.max(1) as u32,
            optional,
            target: String::new(),
            area: context.to_owned(),
            approximation: String::new(),
            conversation: -1,
            text: o.text.clone(),
        };
        let group = match o.kind {
            ot::CONVERSATION => Some(SnoGroup::Conversation),
            ot::KILL_ACTOR | ot::INTERACT_ACTOR => Some(SnoGroup::Actor),
            ot::DESTROY_ACTOR if o.sno1 > 0 => Some(SnoGroup::Actor),
            ot::ENTER_LEVEL_AREA => Some(SnoGroup::LevelArea),
            ot::ENTER_WORLD => Some(SnoGroup::Worlds),
            ot::ENTER_SCENE => Some(SnoGroup::Scene),
            _ => None,
        };
        if let Some(g) = group {
            if o.group1 != g as i32 || self.model.group_of(o.sno1) != Some(o.group1) {
                obj.target = format!("invalid reference {}:{}", o.group1, o.sno1);
                return obj;
            }
        }
        let trigger = o.trigger.to_ascii_lowercase();
        let sources = if sources
            .iter()
            .all(|s| self.model.group_of(s.sno1) == Some(SnoGroup::Actor as i32))
        {
            sources
        } else {
            &[]
        };
        let hint = sources.first().map(|s| s.sno1);
        let label = if o.text.is_empty() {
            &sp.title
        } else {
            &o.text
        };
        // Consult the exact conversation before interpreting any label as a
        // death or other event. Dialogue needs text and a typed speaker slot.
        let conversation = match o.kind {
            ot::CONVERSATION => Some(o.sno1),
            ot::CONDITION if !trigger.is_empty() => {
                self.arc.find_sno(SnoGroup::Conversation as i32, &trigger)
            }
            _ => None,
        };
        if let Some(id) = conversation {
            obj.conversation = id;
            if let Some(c) = self.conversation(id).filter(|c| {
                c.lines
                    .iter()
                    .any(|l| l.texts.iter().any(|(_, v)| !v.is_empty()))
            }) {
                if let Some(npc) = c
                    .npcs
                    .into_iter()
                    .find(|&id| id > 0 && self.model.group_of(id) == Some(SnoGroup::Actor as i32))
                {
                    obj.target = actor_id(self.model, npc);
                    if !obj.target.is_empty() {
                        obj.kind = ObjectiveKind::Talk;
                        self.place(&mut obj, npc, context, label, (q, sp.id));
                    }
                }
            }
            return obj;
        }
        if let Some(gbid) = condition_item(o, sp, &self.items) {
            let item = self.items[&gbid];
            let named = self
                .model
                .name(item)
                .and_then(|name| {
                    self.places
                        .item_markers
                        .get(&(q, sp.id, name.to_ascii_lowercase()))
                })
                .and_then(Option::as_ref);
            if let Some(marker) =
                named.filter(|m| m.area == context && sources.is_empty() && sp.sets.len() == 1)
            {
                obj.kind = ObjectiveKind::CollectItem;
                obj.target = format!("item:{gbid}");
                obj.approximation = "quest item at matching range endpoint".into();
                self.out.gizmos.push(StoryActor {
                    id: obj.target.clone(),
                    area_id: context.to_owned(),
                    actor_sno: marker.actor,
                    pos: Some(marker.pos),
                    label: label.clone(),
                    role: 0,
                });
                return obj;
            } else if let [container] = sources {
                obj.kind = ObjectiveKind::CollectItem;
                obj.target = format!("item:{gbid}");
                obj.approximation = "quest condition item at auxiliary container".into();
                self.place(&mut obj, container.sno1, context, label, (q, sp.id));
                return obj;
            }
        }
        let death = death_condition(o);
        if death && !optional && obj.needed > 1 {
            if let Some((actor, positions)) = self
                .graph
                .get(context)
                .and_then(|node| node.quest_grid.as_ref())
                .and_then(|grid| grid.breakables(q, sp.id, o.id))
                .filter(|(id, points)| {
                    points.len() == obj.needed as usize
                        && !self
                            .content
                            .monsters
                            .iter()
                            .any(|m| m.info.actor_sno == *id)
                })
            {
                obj.kind = ObjectiveKind::DestroyProp;
                obj.target = format!("prop:{q}:{}:{actor}", sp.id);
                obj.approximation = format!("fixed damageable markers for {}", o.trigger);
                for (i, &pos) in positions.iter().enumerate() {
                    self.out.gizmos.push(StoryActor {
                        id: obj.gizmo_id(i as u32),
                        area_id: context.to_owned(),
                        actor_sno: actor,
                        pos: Some(pos),
                        label: label.clone(),
                        role: 0,
                    });
                }
                return obj;
            }
        }
        // A single matching auxiliary kill supplies an actor, not permission
        // to replace the main count with the helper's (sometimes very large) count.
        if death
            && sp
                .sets
                .iter()
                .filter(|s| s.next_step != -2)
                .flat_map(|s| &s.objectives)
                .count()
                == 1
        {
            let mut kills = auxiliary(sp, ot::KILL_ACTOR)
                .iter()
                .filter(|s| s.kind == ot::KILL_ACTOR);
            if let Some(kill) = kills.next().filter(|k| {
                kills.next().is_none()
                    && k.count == o.count
                    && k.count > 0
                    && k.group1 == SnoGroup::Actor as i32
                    && self.model.group_of(k.sno1) == Some(k.group1)
            }) {
                if let Some(m) = self
                    .content
                    .monsters
                    .iter()
                    .find(|m| m.info.actor_sno == kill.sno1)
                {
                    obj.kind = ObjectiveKind::KillActor;
                    obj.target = m.id.clone();
                    if let Some((area, _)) = self.placement(kill.sno1, context, (q, sp.id)) {
                        obj.area = area;
                    }
                    obj.approximation = format!("auxiliary kill for {}", o.trigger);
                    return obj;
                }
            }
        }
        let fight = self.fights.get(&(q, sp.id));
        let boss = self
            .content
            .bosses
            .iter()
            .find(|b| o.kind == ot::KILL_ACTOR && b.monster.info.actor_sno == o.sno1)
            .map(|b| (b.monster.id.clone(), b.area_id.clone()));
        if let Some((id, area)) = boss.or_else(|| {
            fight
                .filter(|_| {
                    death
                        || (o.kind == ot::KILL_ACTOR
                            && !self
                                .content
                                .monsters
                                .iter()
                                .any(|m| m.info.actor_sno == o.sno1))
                })
                .cloned()
        }) {
            obj.kind = ObjectiveKind::KillActor;
            obj.target = id;
            obj.area = area;
            if o.kind != ot::KILL_ACTOR || actor_id(self.model, o.sno1) != obj.target {
                obj.approximation = "encounter quest range".into();
            }
            return obj;
        }
        if death && o.count == 1 {
            if let Some(subject) = death_subject(&trigger) {
                let mut targets = self
                    .places
                    .ending
                    .get(&(q, sp.id))
                    .into_iter()
                    .flatten()
                    .filter_map(|(id, area)| {
                        let m = self
                            .content
                            .monsters
                            .iter()
                            .find(|m| m.info.actor_sno == *id)?;
                        (m.id.rsplit('_').next() == Some(subject)
                            && self.graph.get(area).is_some_and(|n| n.act == act)
                            && self.places.distance(context, area) != u32::MAX
                            && super::content::is_enemy(self.arc, &m.info))
                        .then_some((m, area))
                    });
                if let Some((m, area)) = targets.next().filter(|_| targets.next().is_none()) {
                    obj.kind = ObjectiveKind::KillActor;
                    obj.target = m.id.clone();
                    obj.area = area.clone();
                    obj.approximation =
                        format!("unique actor at end of quest range for {}", o.trigger);
                    return obj;
                }
            }
        }
        // The marker name or group hash belongs to the data. Do not infer a
        // location from the text shown to a specific locale or hero class.
        if o.kind == ot::TRIGGER && !trigger.is_empty() {
            let markers = self.places.triggers.get(&trigger).into_iter().flatten();
            let best = markers
                .clone()
                .filter(|(a, pos, _, _)| {
                    (pos.is_some() || a == context)
                        && self.graph.get(a).is_some_and(|n| {
                            n.act == act
                                && n.quest_grid
                                    .as_ref()
                                    .is_none_or(|grid| grid.matches(q, sp.id, &o.trigger))
                        })
                        && self.places.distance(context, a) != u32::MAX
                })
                // A current theme pool is weaker evidence than any reachable
                // fixed marker bearing this exact name.
                .min_by_key(|(a, pos, _, _)| (pos.is_none(), self.places.distance(context, a)));
            if let Some((area, pos, actor, _)) = best.filter(|_| obj.needed == 1) {
                obj.kind = ObjectiveKind::Trigger;
                obj.target = o.trigger.clone();
                obj.area = area.clone();
                if pos.is_none() {
                    obj.approximation = format!("unanchored scene trigger for {}", o.trigger);
                } else if self.graph.get(area).is_some_and(|n| n.quest_grid.is_some()) {
                    obj.approximation = format!("inferred grid connection for {}", o.trigger);
                }
                if !self
                    .out
                    .gizmos
                    .iter()
                    .any(|g| g.area_id == *area && g.id == obj.target)
                {
                    let volumes: Vec<_> = markers
                        .filter(|(a, _, _, _)| a == area)
                        .filter_map(|m| m.3)
                        .collect();
                    if !volumes.is_empty() {
                        self.out
                            .volumes
                            .insert((area.clone(), obj.target.clone()), volumes);
                    }
                    self.out.gizmos.push(StoryActor {
                        id: obj.target.clone(),
                        area_id: area.clone(),
                        actor_sno: *actor,
                        pos: *pos,
                        label: label.clone(),
                        role: 0,
                    });
                }
                return obj;
            }
        }
        if o.kind == ot::CONDITION && obj.needed == 1 && !context.is_empty() {
            if let Some((actor, at)) = self.condition_actor(&trigger, context, q, sp.id, next) {
                obj.kind = ObjectiveKind::Trigger;
                obj.target = o.trigger.clone();
                obj.approximation = format!("actor interaction for {}", o.trigger);
                self.place(&mut obj, actor, context, &o.trigger, (q, at));
                return obj;
            }
        }
        if o.kind == ot::KILL_GROUP && !trigger.is_empty() && obj.needed == 1 {
            let hash = opend3_formats::gamebalance::gbid_hash(&trigger);
            let mut found = self
                .content
                .fixed_groups
                .get(&hash)
                .into_iter()
                .flatten()
                .filter(|(a, _)| {
                    self.graph.get(a).is_some_and(|n| n.act == act)
                        && self.places.distance(context, a) != u32::MAX
                });
            // Shared scenes can be present in several worlds. Require the
            // current area or a single reachable placement in this act.
            let current = found.clone().find(|(a, _)| a.as_str() == context);
            if let Some((area, members)) = current.or_else(|| {
                let only = found.next()?;
                found.next().is_none().then_some(only)
            }) {
                // Preserve the area count as a fallback if any member is missing
                // from the packed roster. The set compiler expands exact groups.
                obj.kind = ObjectiveKind::KillCount;
                obj.area = area.clone();
                obj.target = area.clone();
                if members.complete()
                    && members
                        .members
                        .iter()
                        .all(|id| self.places.enemies.contains(id))
                {
                    obj.needed = members.members.len() as u32;
                    obj.approximation = format!("area kills for marked group {}", o.trigger);
                } else {
                    obj.needed = WAVE_SIZE;
                    obj.approximation = format!("local wave at marked group {}", o.trigger);
                }
                return obj;
            }
        }
        match o.kind {
            ot::KILL_ACTOR if o.sno1 > 0 => {
                if let Some((a, _)) = self.placement(o.sno1, context, (q, sp.id)) {
                    obj.area = a;
                } else {
                    obj.approximation = "inferred arena".into();
                }
                if let Some(m) = self
                    .content
                    .monsters
                    .iter()
                    .find(|m| m.info.actor_sno == o.sno1)
                {
                    obj.kind = ObjectiveKind::KillActor;
                    obj.target = m.id.clone();
                } else if !context.is_empty()
                    && self.model.group_of(o.sno1) == Some(SnoGroup::Actor as i32)
                {
                    obj.kind = ObjectiveKind::KillCount;
                    obj.target = obj.area.clone();
                    obj.approximation = format!("local wave for unpacked actor {}", o.sno1);
                }
            }
            ot::INTERACT_ACTOR | ot::DESTROY_ACTOR if o.sno1 > 0 => {
                obj.target = actor_id(self.model, o.sno1);
                if !obj.target.is_empty() {
                    obj.kind = ObjectiveKind::Interact;
                    self.place(&mut obj, o.sno1, context, label, (q, sp.id));
                }
            }
            ot::ENTER_LEVEL_AREA | ot::ENTER_SCENE | ot::ENTER_WORLD if o.sno1 > 0 => {
                if let Some((area, scene)) = self.scene_destination(o, act) {
                    obj.kind = ObjectiveKind::EnterScene;
                    obj.target = format!("scene:{}", scene.sno);
                    obj.scene = Some(scene);
                    obj.area = area;
                } else if let Some((a, approx)) = self.destination(o, act, context) {
                    obj.kind = ObjectiveKind::EnterArea;
                    obj.target = a.clone();
                    obj.area = a;
                    if approx {
                        obj.approximation = "mapped area".into();
                    }
                } else if !context.is_empty() && self.model.name(o.sno1).is_some() {
                    // An unavailable map cannot be entered by standing in the previous map.
                    obj.kind = ObjectiveKind::Trigger;
                    obj.target = format!("passage:{}:{}", o.group1, o.sno1);
                    obj.approximation = "passage marker for missing map".into();
                    self.place(&mut obj, -1, context, label, (q, sp.id));
                }
            }
            ot::ITEM if o.gbid != -1 => {
                obj.kind = ObjectiveKind::CollectItem;
                obj.target = format!("item:{}", o.gbid);
                obj.approximation = if hint.is_some() {
                    "quest item pickup at auxiliary container"
                } else {
                    "quest item pickup"
                }
                .into();
                let actor = hint
                    .or_else(|| self.items.get(&o.gbid).copied())
                    .unwrap_or(-1);
                self.place_sources(&mut obj, sources, actor, context, label, (q, sp.id));
            }
            ot::KILL_GROUP if !context.is_empty() => {
                obj.kind = ObjectiveKind::KillCount;
                obj.needed = obj.needed.saturating_mul(WAVE_SIZE);
                obj.target = context.to_owned();
                obj.approximation = format!("local wave for group {}", o.trigger);
            }
            ot::CONDITION if !context.is_empty() && death => {
                obj.kind = ObjectiveKind::KillCount;
                obj.target = context.to_owned();
                obj.approximation = format!("local wave for {}", o.trigger);
                if obj.needed == 1 {
                    obj.needed = WAVE_SIZE;
                }
            }
            ot::TIMED_EVENT => {
                // A timer SNO is not evidence that the underlying event succeeded.
                obj.target = format!("event:{}:{}", o.group1, o.sno1);
            }
            ot::CONDITION | ot::TRIGGER | ot::DESTROY_ACTOR | ot::GROUP_EVENT
                if !trigger.is_empty() && !context.is_empty() =>
            {
                obj.kind = ObjectiveKind::Trigger;
                obj.target = o.trigger.clone();
                obj.approximation = format!("interactive marker for {}", o.trigger);
                self.place_sources(
                    &mut obj,
                    sources,
                    hint.unwrap_or(-1),
                    context,
                    label,
                    (q, sp.id),
                );
            }
            _ => {
                obj.target = format!("{}:{}:{}", o.kind, o.sno1, o.trigger);
            }
        }
        obj
    }

    /// The unassigned block encodes alternative start conditions. Only paths
    /// to the canonical first step belong to a fresh campaign. Never let an
    /// optional resume shortcut jump past gameplay, or invent an interaction
    /// for a missing server flag. Each supported entry is a singleton set.
    fn entry(&mut self, plan: &QuestPlan, act: u8, context: &str) -> Option<Step> {
        if plan.first_step < 0
            || plan.step(plan.first_step).is_none()
            || plan.step(ENTRY_STEP).is_some()
        {
            return None;
        }
        let mut entry = Step {
            id: ENTRY_STEP,
            title: plan.title.clone(),
            area: String::new(),
            sets: Vec::new(),
        };
        let sp = StepPlan {
            area_hint: None,
            id: ENTRY_STEP,
            name: String::new(),
            title: plan.title.clone(),
            sets: Vec::new(),
        };
        for set in plan
            .entries
            .iter()
            .filter(|s| s.next_step == plan.first_step)
        {
            let [o] = set.objectives.as_slice() else {
                continue;
            };
            let obj = match o.kind {
                ot::CONVERSATION | ot::ENTER_WORLD if (0..=1).contains(&o.count) => {
                    let mut objective =
                        self.objective(plan.sno, &sp, o, false, context, act, &[], plan.first_step);
                    if !matches!(
                        objective.kind,
                        ObjectiveKind::Talk | ObjectiveKind::EnterArea
                    ) || objective.target.is_empty()
                    {
                        continue;
                    }
                    if o.count == 0 {
                        // A sole zero-count conversation can open this path. Its
                        // use as a required action on the offline route is inferred.
                        if !objective.approximation.is_empty() {
                            objective.approximation.push_str(", ");
                        }
                        objective.approximation.push_str("zero-count entry");
                    }
                    objective
                }
                ot::QUEST_COMPLETED if o.count == 1 && o.group1 == SnoGroup::Quest as i32 => {
                    let Some(previous) = self
                        .out
                        .story
                        .quests
                        .last()
                        .filter(|p| p.act == act && p.sno == o.sno1 && p.sno != plan.sno)
                    else {
                        continue;
                    };
                    Objective {
                        id: o.id,
                        kind: ObjectiveKind::QuestCompleted,
                        scene: None,
                        sites: Vec::new(),
                        needed: 1,
                        optional: false,
                        target: previous.id.clone(),
                        area: String::new(),
                        approximation: String::new(),
                        conversation: -1,
                        text: o.text.clone(),
                    }
                }
                _ => continue,
            };
            if entry.area.is_empty() && !obj.area.is_empty() {
                entry.area.clone_from(&obj.area);
            }
            entry.sets.push(ObjectiveSet {
                next_step: plan.first_step,
                objectives: vec![obj],
            });
        }
        if entry.sets.is_empty() {
            return None;
        }
        self.record_objectives(&entry.sets);
        Some(entry)
    }

    fn record_objectives(&mut self, sets: &[ObjectiveSet]) {
        for obj in sets.iter().flat_map(|s| &s.objectives) {
            self.out.stats.objectives += 1;
            if obj.kind.is_concrete() {
                self.out.stats.concrete += 1;
                self.out.stats.approximate += usize::from(!obj.approximation.is_empty());
            } else {
                self.out.stats.scripted += 1;
            }
        }
    }

    fn quest(&mut self, plan: &QuestPlan, act: u8, context: &mut String) -> Quest {
        // Some ranges include a post-fight conversation. Bind the immediately
        // preceding death event only when the endpoint itself is not combat.
        for end in plan.chain() {
            let Some(boss) = self.fights.get(&(plan.sno, end.id)).cloned() else {
                continue;
            };
            let is_death =
                |o: &quests::ObjectivePlan| o.kind == ot::KILL_ACTOR || death_condition(o);
            if end.sets.iter().flat_map(|s| &s.objectives).any(is_death) {
                continue;
            }
            let mut candidates = plan.steps.iter().filter(|step| {
                step.sets
                    .iter()
                    .any(|s| s.next_step == end.id && s.objectives.iter().any(is_death))
            });
            if let Some(step) = candidates.next() {
                if candidates.next().is_none() {
                    self.fights.entry((plan.sno, step.id)).or_insert(boss);
                }
            }
        }
        let mut steps = Vec::new();
        let entry_context = context.clone();
        let mut incoming = HashMap::new();
        for sp in plan.chain() {
            // Carry forward the predecessor's location, never an unrelated BFS sibling's.
            let here = incoming.remove(&sp.id).unwrap_or_else(|| context.clone());
            let mut sets = Vec::new();
            let mut occupied_sites: BTreeSet<(String, [u32; 2])> = BTreeSet::new();
            for set in sp.sets.iter().filter(|set| set.next_step != -2) {
                let counted = set.objectives.iter().any(|o| o.count > 0);
                let mut objectives = Vec::new();
                for (i, o) in set.objectives.iter().enumerate() {
                    let mut obj = self.objective(
                        plan.sno,
                        sp,
                        o,
                        counted && o.count == 0,
                        &here,
                        act,
                        interaction_sources(sp, set, i),
                        set.next_step,
                    );
                    self.after_battle(plan.sno, sp.id, &mut obj);
                    if let Some(cave_objs) = self.cave_battle(plan.sno, sp.id, &obj) {
                        if cave_objs.iter().all(|c| {
                            c.sites.iter().all(|&p| {
                                !occupied_sites.contains(&(c.area.clone(), site_xy_bits(p)))
                            })
                        }) {
                            for c in cave_objs {
                                for &p in &c.sites {
                                    occupied_sites.insert((c.area.clone(), site_xy_bits(p)));
                                }
                                objectives.push(c);
                            }
                            continue;
                        }
                    }
                    if o.kind == ot::CONDITION
                        && obj.kind == ObjectiveKind::Trigger
                        && obj.conversation < 0
                        && !obj.approximation.is_empty()
                    {
                        if let Some(event) = self.floor_event(plan.sno, sp, &obj) {
                            obj = event;
                        } else if let Some((npc, conv)) = self.revised_talk(plan, sp, &here) {
                            obj.kind = ObjectiveKind::Talk;
                            obj.target.clone_from(&npc.id);
                            obj.conversation = conv;
                            obj.approximation = format!("marked speaker for {}", o.trigger);
                            self.out.npcs.push(npc);
                        } else if let Some(area) = self.discovery_room(plan, sp, &here, act) {
                            obj.kind = ObjectiveKind::EnterArea;
                            obj.target = area.clone();
                            obj.area = area;
                            obj.approximation =
                                format!("arrival at marked encounter for {}", o.trigger);
                        } else if let Some(event) = self.hub_handoff(plan, sp, &steps, &here, act) {
                            match event {
                                handoff::Event::Return(area) => {
                                    obj.kind = ObjectiveKind::EnterArea;
                                    obj.target = area.clone();
                                    obj.area = area;
                                    obj.approximation =
                                        format!("return to marked hub for {}", o.trigger);
                                }
                                handoff::Event::Talk(npc, conv) => {
                                    obj.kind = ObjectiveKind::Talk;
                                    obj.area.clone_from(&npc.area_id);
                                    obj.target.clone_from(&npc.id);
                                    obj.conversation = conv;
                                    obj.approximation =
                                        format!("hub transition dialogue for {}", o.trigger);
                                    self.out.npcs.push(npc);
                                }
                            }
                        }
                    }
                    if o.kind == ot::KILL_GROUP
                        && o.count.max(1) == 1
                        && obj.kind == ObjectiveKind::KillCount
                    {
                        let hash =
                            opend3_formats::gamebalance::gbid_hash(&o.trigger.to_ascii_lowercase());
                        if let Some(counters) = self
                            .content
                            .fixed_groups
                            .get(&hash)
                            .and_then(|areas| areas.get(&obj.area))
                            .filter(|g| g.complete())
                            .and_then(|group| {
                                let sites = (sp.id >= 0
                                    && !obj.optional
                                    && !obj.area.trim().is_empty()
                                    && group.sites_complete()
                                    && group.sites.iter().all(|&p| {
                                        !occupied_sites
                                            .contains(&(obj.area.clone(), site_xy_bits(p)))
                                    }))
                                .then_some(group.sites.as_slice());
                                let mut counters = group_counters_with_sites(
                                    &obj,
                                    &group.members,
                                    sites,
                                    |actor| {
                                        self.places.enemies.contains(&actor).then_some(())?;
                                        self.content
                                            .monsters
                                            .iter()
                                            .find(|m| m.info.actor_sno == actor)
                                            .map(|m| m.id.as_str())
                                    },
                                )?;
                                if let Some(positions) = sites {
                                    for &p in positions {
                                        occupied_sites.insert((obj.area.clone(), site_xy_bits(p)));
                                    }
                                }
                                if group.uses_spawner {
                                    for c in &mut counters {
                                        c.approximation =
                                            format!("configured spawner count for {}", o.trigger);
                                    }
                                }
                                Some(counters)
                            })
                        {
                            objectives.extend(counters);
                            continue;
                        }
                    }
                    for &p in &obj.sites {
                        occupied_sites.insert((obj.area.clone(), site_xy_bits(p)));
                    }
                    objectives.push(obj);
                }
                // A zero-count auxiliary conversation can be played alongside
                // the real action. It never grants the item or advances a step.
                if sp.sets.iter().filter(|s| s.next_step != -2).count() == 1 {
                    for talk in auxiliary(sp, ot::CONVERSATION)
                        .iter()
                        .filter(|o| o.kind == ot::CONVERSATION && o.count == 0)
                    {
                        objectives.push(self.objective(
                            plan.sno,
                            sp,
                            talk,
                            true,
                            &here,
                            act,
                            &[],
                            set.next_step,
                        ));
                    }
                }
                let next_step = if plan.completions.contains(&set.next_step) {
                    -1
                } else if set.next_step == -1 {
                    -3
                } else {
                    set.next_step
                };
                sets.push(ObjectiveSet {
                    next_step,
                    objectives,
                });
            }
            // Keep a server alternative visible without allowing a substitute
            // confirmation to bypass a real objective to the same destination.
            order_alternatives(&mut sets);
            self.record_objectives(&sets);
            let area = sets
                .iter()
                .flat_map(|s| &s.objectives)
                .find(|o| !o.optional && !o.area.is_empty())
                .map_or(here, |o| o.area.clone());
            for set in &sets {
                if set
                    .objectives
                    .iter()
                    .any(|o| !o.optional && o.kind == ObjectiveKind::Scripted)
                {
                    continue;
                }
                let dest = set
                    .objectives
                    .iter()
                    .rev()
                    .find(|o| !o.optional && !o.area.is_empty())
                    .map_or(&area, |o| &o.area);
                if set.next_step == -1 {
                    *context = dest.clone();
                } else {
                    incoming
                        .entry(set.next_step)
                        .or_insert_with(|| dest.clone());
                }
            }
            steps.push(Step {
                id: sp.id,
                title: sp.title.clone(),
                area,
                sets,
            });
        }
        // Resolve entry placements after ordinary steps so they do not
        // displace the regular actor anchors or change branch context.
        let mut first_step = plan.first_step;
        if let Some(entry) = self.entry(plan, act, &entry_context) {
            first_step = ENTRY_STEP;
            steps.insert(0, entry);
        }
        self.out.stats.steps += steps.len();
        Quest {
            sno: plan.sno,
            id: plan.name.to_ascii_lowercase(),
            act,
            title: plan.title.clone(),
            description: plan.description.clone(),
            first_step,
            steps,
        }
    }

    fn conversations(&mut self) {
        let used: Vec<i32> = {
            let mut v: Vec<i32> = Vec::new();
            for q in &self.out.story.quests {
                for s in &q.steps {
                    for set in &s.sets {
                        for o in &set.objectives {
                            if o.conversation > 0 && !v.contains(&o.conversation) {
                                v.push(o.conversation);
                            }
                        }
                    }
                }
            }
            v
        };
        for sno in used {
            let Some(c) = self.conversation(sno) else {
                continue;
            };
            let npcs: Vec<String> = std::iter::once(String::new())
                .chain(c.npcs.iter().map(|&a| {
                    if a > 0 {
                        actor_id(self.model, a)
                    } else {
                        String::new()
                    }
                }))
                .collect();
            let mut lines = Vec::new();
            for l in &c.lines {
                let mut voices = Vec::new();
                for (variant, idx) in &l.voices {
                    // The decoder validates both speaker and subtitle variants.
                    // Keep all applicable replies until the player's class is known.
                    if c.voice_bank > 0 {
                        let key = format!("vo_{}_{}", c.sno, idx);
                        self.out.voices.push((key.clone(), c.voice_bank, *idx));
                        voices.push((variant.clone(), key));
                    }
                }
                self.out.stats.lines += 1;
                if !voices.is_empty() {
                    self.out.stats.voiced_lines += 1;
                }
                lines.push(ConvLine {
                    line_id: l.line_id,
                    speaker: l.speaker,
                    texts: l.texts.clone(),
                    voices,
                });
            }
            self.out.stats.conversations += 1;
            self.out.story.conversations.push(Conversation {
                sno: c.sno,
                id: c.name.to_ascii_lowercase(),
                npcs,
                lines,
            });
        }
    }
}

/// Build the story of `acts` against the packed world (`graph`, `content`).
pub fn build_story(
    arc: &CascArchive,
    model: &DataModel,
    graph: &AreaGraph,
    content: &WorldContent,
    acts: &[u8],
) -> StoryBuild {
    let mut items = HashMap::new();
    if let Some(rows) = arc
        .find_sno(SnoGroup::GameBalance as i32, "Items_Quests")
        .and_then(|id| arc.read_sno_base(id).ok())
        .and_then(|raw| GameBalance::parse(&raw).ok())
    {
        if let GameBalanceTable::Items(rows) = rows.table {
            for r in rows {
                items
                    .entry(r.hash)
                    .and_modify(|id| *id = -1)
                    .or_insert(r.actor_sno);
            }
            items.retain(|_, id| *id > 0 && model.group_of(*id) == Some(SnoGroup::Actor as i32));
        }
    }
    let mut fights = HashMap::new();
    for boss in &content.bosses {
        if let Ok(raw) = arc.read_sno(boss.quest_range_sno) {
            for [q, _, end, step] in quests::encounter_ranges(&raw) {
                if q > 0 && q == end && step >= 0 {
                    fights
                        .entry((q, step))
                        .or_insert_with(|| (boss.monster.id.clone(), boss.area_id.clone()));
                }
            }
        }
    }
    let mut b = Builder {
        items,
        fights,
        arc,
        model,
        graph,
        content,
        places: Places::build(arc, model, graph, &content.fixed_groups),
        conv_cache: BTreeMap::new(),
        out: StoryBuild::default(),
    };
    let mut acts_sorted = acts.to_vec();
    acts_sorted.sort_unstable();
    for act in acts_sorted {
        let Some(info) = model.acts.iter().find(|a| a.number == act) else {
            continue;
        };
        let mut context = graph
            .hub(act)
            .map(|n| n.plan.id.clone())
            .unwrap_or_default();
        for &q in &info.quests {
            let Some(plan) = quests::decode(arc, q) else {
                continue;
            };
            let quest = b.quest(&plan, act, &mut context);
            if !quest.steps.is_empty() {
                let prev = b.out.story.quests.last();
                if let Some((step, id, target, conversation)) =
                    prev.and_then(|p| b.shared_exit(p, &quest, &plan))
                {
                    if let Some(o) = b
                        .out
                        .story
                        .quests
                        .last_mut()
                        .and_then(|q| q.steps.iter_mut().find(|s| s.id == step))
                        .and_then(|s| {
                            s.sets
                                .iter_mut()
                                .flat_map(|b| &mut b.objectives)
                                .find(|o| o.id == id)
                        })
                    {
                        o.kind = ObjectiveKind::Talk;
                        o.approximation = format!("shared entry conversation for {}", o.target);
                        o.target = target;
                        o.conversation = conversation;
                    }
                }
                b.out.stats.quests += 1;
                b.out.story.quests.push(quest);
            }
        }
    }
    // A discarded server alternative must not leave a clickable dummy marker.
    let used: std::collections::HashSet<_> = b
        .out
        .story
        .quests
        .iter()
        .flat_map(|q| &q.steps)
        .flat_map(|s| &s.sets)
        .flat_map(|s| &s.objectives)
        .filter(|o| {
            matches!(
                o.kind,
                ObjectiveKind::Trigger
                    | ObjectiveKind::CollectItem
                    | ObjectiveKind::Interact
                    | ObjectiveKind::DestroyProp
            )
        })
        .flat_map(|o| (0..o.needed.min(256)).map(move |i| (o.area.as_str(), o.gizmo_id(i))))
        .collect();
    b.out
        .gizmos
        .retain(|g| used.contains(&(g.area_id.as_str(), g.id.clone())));
    b.conversations();
    b.out
}

#[cfg(test)]
mod tests {
    use super::*;
    use opend3_formats::markerset::Marker;

    fn source(kind: i32, id: i32, count: i32) -> ObjectivePlan {
        ObjectivePlan {
            id,
            kind,
            count,
            group1: SnoGroup::Actor as i32,
            sno1: id,
            group2: -1,
            sno2: -1,
            gbid: -1,
            condition_item: -1,
            trigger: String::new(),
            text: String::new(),
        }
    }

    #[test]
    fn condition_items_require_a_single_unambiguous_signed_table_reference() {
        let mut o = source(ot::CONDITION, 1, 1);
        o.sno1 = -1;
        o.condition_item = -654;
        let items = HashMap::from([(-654, 91)]);
        let mut step = StepPlan {
            id: 5,
            name: String::new(),
            area_hint: None,
            title: String::new(),
            sets: vec![ObjectiveSetPlan {
                next_step: 6,
                objectives: vec![o.clone()],
            }],
        };
        assert_eq!(condition_item(&o, &step, &items), Some(-654));
        assert_eq!(condition_item(&o, &step, &HashMap::new()), None);
        o.gbid = 654;
        assert_eq!(condition_item(&o, &step, &items), None);
        o.gbid = -654;
        step.sets[0].objectives.push(o.clone());
        assert_eq!(condition_item(&o, &step, &items), None);
    }

    #[test]
    fn only_typed_complete_auxiliary_sets_supply_containers() {
        let mut step = StepPlan {
            area_hint: None,
            id: 1,
            name: String::new(),
            title: String::new(),
            sets: vec![
                ObjectiveSetPlan {
                    next_step: 2,
                    objectives: vec![
                        source(ot::CONDITION, 1, 1),
                        source(ot::ITEM, 2, 1),
                        source(ot::ITEM, 3, 1),
                    ],
                },
                ObjectiveSetPlan {
                    next_step: -2,
                    objectives: vec![
                        source(ot::INTERACT_ACTOR, 8, 1),
                        source(ot::INTERACT_ACTOR, 9, 1),
                    ],
                },
            ],
        };
        assert!(interaction_sources(&step, &step.sets[0], 0).is_empty());
        assert_eq!(interaction_sources(&step, &step.sets[0], 1)[0].sno1, 8);
        assert_eq!(interaction_sources(&step, &step.sets[0], 2)[0].sno1, 9);
        step.sets[0].objectives = vec![source(ot::CONDITION, 4, 2)];
        assert_eq!(interaction_sources(&step, &step.sets[0], 0).len(), 2);
        step.sets[1].objectives[0].group1 = SnoGroup::Conversation as i32;
        assert!(interaction_sources(&step, &step.sets[0], 0).is_empty());
    }

    #[test]
    fn conditions_do_not_turn_into_extra_waves_or_skip_the_group() {
        let mut flag = source(ot::CONDITION, 1, 1);
        for name in [
            "TalkEnchantress",
            "FollowLeah",
            "TalkAfterGuardsDead",
            "GateOpened",
        ] {
            flag.trigger = name.into();
            assert!(!death_condition(&flag));
        }
        flag.trigger = "GuardKilled".into();
        assert!(death_condition(&flag));
        let trigger = Objective {
            scene: None,
            sites: Vec::new(),
            id: 2,
            kind: ObjectiveKind::Trigger,
            needed: 1,
            optional: false,
            target: "FollowGuide".into(),
            area: "hall".into(),
            approximation: "actor interaction".into(),
            conversation: -1,
            text: String::new(),
        };
        let group = Objective {
            id: 3,
            kind: ObjectiveKind::KillCount,
            needed: 5,
            target: "hall".into(),
            ..trigger.clone()
        };
        let mut sets = vec![
            ObjectiveSet {
                next_step: 5,
                objectives: vec![trigger.clone()],
            },
            ObjectiveSet {
                next_step: 5,
                objectives: vec![trigger.clone(), group],
            },
            ObjectiveSet {
                next_step: 6,
                objectives: vec![trigger],
            },
        ];
        order_alternatives(&mut sets);
        assert_eq!(sets[0].objectives[0].kind, ObjectiveKind::KillCount);
        assert_eq!(sets[0].objectives[1].kind, ObjectiveKind::Trigger);
        assert_eq!(sets[1].objectives[0].kind, ObjectiveKind::Trigger);
        assert_eq!(sets[2].objectives[0].kind, ObjectiveKind::Scripted);
        assert_eq!(sets.iter().map(|s| s.objectives.len()).sum::<usize>(), 4);

        // Exercise just the two competing routes in the real quest runner.
        sets.retain(|set| set.next_step == 5);
        let mut log = opend3_sim::story::QuestLog::new(Story {
            quests: vec![Quest {
                sno: 1,
                id: "rescue".into(),
                act: 1,
                title: String::new(),
                description: String::new(),
                first_step: 1,
                steps: vec![
                    Step {
                        id: 1,
                        area: "hall".into(),
                        title: String::new(),
                        sets,
                    },
                    Step {
                        id: 5,
                        area: "hall".into(),
                        title: String::new(),
                        sets: vec![],
                    },
                ],
            }],
            ..Story::default()
        });
        log.on_enter_area("hall");
        assert_eq!(
            log.take_spawns("hall"),
            [opend3_sim::story::SpawnRequest::Wave(5)]
        );
        let mut early = log.clone();
        assert!(early.on_interact_gizmo("FollowGuide").is_none());
        assert_eq!(early.step_id, 1);
        assert!(log.on_kill_monster("hall", 10).is_none());
        assert_eq!(log.step_id, 1);
        assert!(log.on_interact_gizmo("FollowGuide").is_some());
        assert_eq!(log.step_id, 5);
    }

    #[test]
    fn death_keys_distinguish_a_single_actor_from_group_or_script_events() {
        assert_eq!(death_subject("guardisdead"), Some("guard"));
        assert_eq!(death_subject("guardkilled"), Some("guard"));
        assert_eq!(death_subject("guarddead"), Some("guard"));
        for name in [
            "dead",
            "guardfound",
            "allguardsdead",
            "arch_guardkilled",
            "gate_open",
        ] {
            assert!(death_subject(name).is_none());
        }
    }

    #[test]
    fn mixed_group_requires_all_mapped_actors_and_preserves_counts() {
        let objective = Objective {
            scene: None,
            sites: Vec::new(),
            id: 17,
            kind: ObjectiveKind::KillCount,
            needed: 3,
            optional: false,
            target: "area".into(),
            area: "area".into(),
            approximation: "area kills".into(),
            conversation: -1,
            text: "clear the room".into(),
        };
        let resolve = |actor| match actor {
            1 => Some("a"),
            2 => Some("b"),
            _ => None,
        };
        let exact = group_counters_with_sites(&objective, &[2, 1, 2], None, resolve).unwrap();
        assert_eq!(exact.len(), 2);
        assert_eq!((exact[0].target.as_str(), exact[0].needed), ("a", 1));
        assert_eq!((exact[1].target.as_str(), exact[1].needed), ("b", 2));
        assert!(exact.iter().all(|o| o.kind == ObjectiveKind::KillActor
            && o.id == 17
            && o.area == "area"
            && o.approximation.is_empty()));
        assert!(group_counters_with_sites(&objective, &[2, 3, 2], None, resolve).is_none());
        assert!(group_counters_with_sites(&objective, &[1, 2], None, resolve).is_none());

        let sites = [[20., 0., 0.], [10., 0., 0.], [30., 0., 0.]];
        let exact =
            group_counters_with_sites(&objective, &[2, 1, 2], Some(&sites), resolve).unwrap();
        assert_eq!(exact[0].sites, vec![[10., 0., 0.]]);
        assert_eq!(exact[1].sites, vec![[20., 0., 0.], [30., 0., 0.]]);
        assert!(
            group_counters_with_sites(&objective, &[2, 1, 2], Some(&sites[..2]), resolve).is_none()
        );
    }

    #[test]
    fn group_needs_known_counts_on_every_marker_and_fits_dispatch_limit() {
        let spawn = |id, n, from_spawner| {
            Some(super::super::actors::FixedSpawn {
                actor_sno: id,
                count: n,
                from_spawner,
            })
        };
        let mut mixed = FixedGroup::default();
        assert!(!mixed.complete());
        mixed.add_at(spawn(1, Some(1), false), None);
        mixed.add_at(spawn(2, Some(3), true), None);
        assert_eq!(mixed.members, [1, 2, 2, 2]);
        assert!(mixed.complete() && mixed.uses_spawner);
        mixed.add_at(spawn(1, Some(252), true), None);
        assert!(mixed.complete());
        mixed.add_at(spawn(1, Some(1), false), None);
        assert!(!mixed.complete());
        assert_eq!(mixed.members.len(), 256);
        for bad in [
            None,
            spawn(1, None, true),
            spawn(-1, Some(1), false),
            spawn(2, Some(0), true),
            spawn(1, Some(u32::MAX), true),
        ] {
            let mut group = FixedGroup::default();
            group.add_at(bad, None);
            group.add_at(spawn(1, Some(1), false), None);
            assert!(!group.complete());
            assert!(!group.sites_complete());
        }
        let mut distinct = FixedGroup::default();
        distinct.add_at(spawn(1, Some(1), false), Some([1., 2., 3.]));
        distinct.add_at(spawn(2, Some(1), false), Some([4., 5., 6.]));
        assert!(distinct.sites_complete());

        let mut same_xy = FixedGroup::default();
        same_xy.add_at(spawn(1, Some(1), false), Some([0., 2., 3.]));
        same_xy.add_at(spawn(2, Some(1), false), Some([-0., 2., 9.]));
        assert!(same_xy.complete());
        assert!(!same_xy.sites_complete());

        let mut with_spawner = FixedGroup::default();
        with_spawner.add_at(spawn(1, Some(1), false), Some([1., 2., 3.]));
        with_spawner.add_at(spawn(2, Some(1), true), Some([4., 5., 6.]));
        assert!(with_spawner.complete());
        assert!(!with_spawner.sites_complete());
    }

    #[test]
    fn group_membership_is_typed_and_counted_once_per_marker() {
        let mut marker = Marker {
            name: String::new(),
            marker_type: 0,
            quat_xyzw: [0.; 4],
            pos: [0.; 3],
            sno_group: SnoGroup::Actor as i32,
            sno_id: 1,
            scale: 1.,
            tags: vec![(5, 0x8020e, 0x80000001), (5, 0x8020f, 0x80000001)],
        };
        assert_eq!(group_tags(&marker).collect::<Vec<_>>(), [i32::MIN + 1]);
        marker.tags[1].2 = 42;
        assert_eq!(group_tags(&marker).collect::<Vec<_>>(), [i32::MIN + 1, 42]);
        marker.tags[0].0 = 2;
        assert_eq!(group_tags(&marker).collect::<Vec<_>>(), [42]);
    }
}
