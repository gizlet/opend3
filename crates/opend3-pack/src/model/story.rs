//! Resolve quest references to packed world targets. Missing script behavior can
//! use a labeled substitute action. An unbound objective remains unsatisfied.

use std::collections::{BTreeMap, HashMap, VecDeque};

use opend3_formats::casc::CascArchive;
use opend3_formats::gamebalance::{GameBalance, GameBalanceTable};
use opend3_formats::SnoGroup;
use opend3_sim::story::{
    ConvLine, Conversation, Objective, ObjectiveKind, ObjectiveSet, Quest, Step, Story,
};

use super::content::WorldContent;
use super::graph::AreaGraph;
use super::quests::{self, objective_type as ot, ConversationPlan, QuestPlan};
use super::{AreaLayoutKind, DataModel};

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
    pub stats: StoryStats,
}

/// Lower-case actor name: the stable id of NPCs, gizmos and monsters.
pub fn actor_id(model: &DataModel, actor_sno: i32) -> String {
    model.name(actor_sno).unwrap_or("").to_ascii_lowercase()
}

/// Where an actor stands: area id and, for fixed layouts, its position.
type Placement = (String, Option<[f32; 3]>);
type TriggerPlacement = (String, [f32; 3], i32);

struct Places {
    /// actor sno → (area id, position when the area has a fixed layout).
    by_actor: HashMap<i32, Vec<Placement>>,
    /// Fixed actor placements starting at an explicit (quest, step, actor).
    by_step: HashMap<(i32, i32, i32), Vec<Placement>>,
    /// scene sno → area id.
    by_scene: HashMap<i32, Vec<String>>,
    /// area id → neighbour ids.
    links: HashMap<String, Vec<String>>,
    triggers: HashMap<String, Vec<TriggerPlacement>>,
    groups: HashMap<i32, BTreeMap<String, Vec<i32>>>,
    enemies: std::collections::HashSet<i32>,
}

// Type 5 stores a group hash. A marker can belong to two groups, but
// repeating a hash in both slots must not count the same spawn twice.
fn group_tags(marker: &opend3_formats::markerset::Marker) -> impl Iterator<Item = i32> {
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

impl Places {
    fn build(arc: &CascArchive, model: &DataModel, graph: &AreaGraph) -> Self {
        use opend3_formats::markerset::MarkerSet;
        let mut triggers: HashMap<String, Vec<TriggerPlacement>> = HashMap::new();
        let mut groups: HashMap<i32, BTreeMap<String, Vec<i32>>> = HashMap::new();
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
        let hashes: std::collections::HashSet<_> = names
            .iter()
            .map(|key| opend3_formats::gamebalance::gbid_hash(key))
            .collect();
        let mut by_actor: HashMap<i32, Vec<Placement>> = HashMap::new();
        let mut by_scene: HashMap<i32, Vec<String>> = HashMap::new();
        let mut by_step: HashMap<_, Vec<Placement>> = HashMap::new();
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
                for &id in &s.marker_sets {
                    let Ok(ms) = arc.read_sno(id).and_then(|b| MarkerSet::parse(&b)) else {
                        continue;
                    };
                    for marker in &ms.markers {
                        // A procedural tile pool cannot establish either a fixed
                        // location or the number of live members of a group.
                        if marker.marker_type != 0
                            || marker.sno_group != SnoGroup::Actor as i32
                            || marker.sno_id <= 0
                            || stitched
                        {
                            continue;
                        }
                        let [x, y, z] = marker.pos;
                        let pos = [x + origin[0], y + origin[1], z];
                        let name = marker.name.to_ascii_lowercase();
                        if names.contains(&name) {
                            triggers.entry(name).or_default().push((
                                n.plan.id.clone(),
                                pos,
                                marker.sno_id,
                            ));
                        }
                        if let Some(id) = marker
                            .tag_sno(opend3_formats::markerset::TAG_QUEST_RANGE)
                            .filter(|&id| model.group_of(id) == Some(SnoGroup::QuestRange as i32))
                        {
                            let rows = ranges.entry(id).or_insert_with(|| {
                                arc.read_sno(id)
                                    .map(|raw| quests::encounter_ranges(&raw))
                                    .unwrap_or_default()
                            });
                            for &[q, step, _, _] in rows.iter() {
                                if q > 0 && step >= 0 {
                                    by_step
                                        .entry((q, step, marker.sno_id))
                                        .or_default()
                                        .push((n.plan.id.clone(), Some(pos)));
                                }
                            }
                        }
                        for hash in group_tags(marker).filter(|h| hashes.contains(h)) {
                            groups
                                .entry(hash)
                                .or_default()
                                .entry(n.plan.id.clone())
                                .or_default()
                                .push(marker.sno_id);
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
            .flat_map(|areas| areas.values().flatten().copied())
            .collect();
        let enemies = super::actors::monster_infos(arc, model, &ids)
            .iter()
            .filter(|m| super::content::is_enemy(arc, m))
            .map(|m| m.actor_sno)
            .collect();
        Self {
            enemies,
            triggers,
            groups,
            by_actor,
            by_step,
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

    fn place(
        &mut self,
        obj: &mut Objective,
        actor: i32,
        context: &str,
        label: &str,
        step: (i32, i32),
    ) {
        let (area, pos) = self
            .placement(actor, context, step)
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
                            n.plan.level_area_sno == id || n.aliases.contains(&id)
                        }
                        ot::ENTER_WORLD => n.plan.world_sno == id,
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
        hint: Option<i32>,
    ) -> Objective {
        let mut obj = Objective {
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
        let step = sp.name.to_ascii_lowercase();
        let label = if o.text.is_empty() {
            &sp.title
        } else {
            &o.text
        };
        let death = trigger.ends_with("dead") || trigger.ends_with("killed");
        let fight = self.fights.get(&(q, sp.id));
        let boss = self
            .content
            .bosses
            .iter()
            .find(|b| o.kind == ot::KILL_ACTOR && b.monster.info.actor_sno == o.sno1)
            .map(|b| (b.monster.id.clone(), b.area_id.clone()));
        if let Some((id, area)) = boss.or_else(|| {
            fight
                .filter(|_| o.kind == ot::KILL_ACTOR || (o.kind == ot::CONDITION && death))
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
        // The marker name or group hash belongs to the data. Do not infer a
        // location from the text shown to a specific locale or hero class.
        if o.kind == ot::TRIGGER && !trigger.is_empty() {
            let best = self
                .places
                .triggers
                .get(&trigger)
                .into_iter()
                .flatten()
                .filter(|(a, _, _)| {
                    self.graph.get(a).is_some_and(|n| n.act == act)
                        && self.places.distance(context, a) != u32::MAX
                })
                .min_by_key(|(a, _, _)| self.places.distance(context, a));
            if let Some((area, pos, actor)) = best.filter(|_| obj.needed == 1) {
                obj.kind = ObjectiveKind::Trigger;
                obj.target = o.trigger.clone();
                obj.area = area.clone();
                if !self
                    .out
                    .gizmos
                    .iter()
                    .any(|g| g.area_id == *area && g.id == obj.target)
                {
                    self.out.gizmos.push(StoryActor {
                        id: obj.target.clone(),
                        area_id: area.clone(),
                        actor_sno: *actor,
                        pos: Some(*pos),
                        label: label.clone(),
                        role: 0,
                    });
                }
                return obj;
            }
        }
        if o.kind == ot::CONDITION && !trigger.is_empty() {
            if let Some(id) = self.arc.find_sno(SnoGroup::Conversation as i32, &o.trigger) {
                if let Some(npc) = self
                    .conversation(id)
                    .filter(|c| !c.lines.is_empty())
                    .and_then(|c| c.npcs.into_iter().find(|&v| v > 0))
                    .filter(|&id| self.model.group_of(id) == Some(SnoGroup::Actor as i32))
                {
                    obj.kind = ObjectiveKind::Talk;
                    obj.target = actor_id(self.model, npc);
                    obj.conversation = id;
                    self.place(&mut obj, npc, context, label, (q, sp.id));
                    return obj;
                }
            }
        }
        if o.kind == ot::KILL_GROUP && !trigger.is_empty() && obj.needed == 1 {
            let hash = opend3_formats::gamebalance::gbid_hash(&trigger);
            let mut found = self
                .places
                .groups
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
                let first = members[0];
                if self.places.enemies.contains(&first)
                    && members.iter().all(|&s| s == first)
                    && self
                        .content
                        .monsters
                        .iter()
                        .any(|m| m.info.actor_sno == first)
                {
                    obj.kind = ObjectiveKind::KillActor;
                    obj.target = actor_id(self.model, first);
                    obj.area = area.clone();
                    obj.needed = members.len() as u32;
                    return obj;
                }
                // A group of actual enemies establishes a count even if the
                // packed roster lacks a member or cannot express mixed kills.
                // Spawners and NPCs establish no such count.
                obj.kind = ObjectiveKind::KillCount;
                obj.area = area.clone();
                obj.target = area.clone();
                if members.iter().all(|id| self.places.enemies.contains(id)) {
                    obj.needed = members.len() as u32;
                    obj.approximation = format!("area kills for marked group {}", o.trigger);
                } else {
                    obj.needed = WAVE_SIZE;
                    obj.approximation = format!("local wave at marked group {}", o.trigger);
                }
                return obj;
            }
        }
        match o.kind {
            ot::CONVERSATION if o.sno1 > 0 => {
                obj.conversation = o.sno1;
                if let Some(npc) = self
                    .conversation(o.sno1)
                    .filter(|c| !c.lines.is_empty())
                    .and_then(|c| c.npcs.into_iter().find(|&a| a > 0))
                    .filter(|&id| self.model.group_of(id) == Some(SnoGroup::Actor as i32))
                {
                    obj.target = actor_id(self.model, npc);
                    if !obj.target.is_empty() {
                        obj.kind = ObjectiveKind::Talk;
                        self.place(&mut obj, npc, context, label, (q, sp.id));
                    }
                }
            }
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
                if let Some((a, approx)) = self.destination(o, act, context) {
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
                obj.approximation = "quest item pickup".into();
                let actor = hint
                    .or_else(|| self.items.get(&o.gbid).copied())
                    .unwrap_or(-1);
                self.place(&mut obj, actor, context, label, (q, sp.id));
            }
            ot::KILL_GROUP if !context.is_empty() => {
                obj.kind = ObjectiveKind::KillCount;
                obj.needed = obj.needed.saturating_mul(WAVE_SIZE);
                obj.target = context.to_owned();
                obj.approximation = format!("local wave for group {}", o.trigger);
            }
            ot::CONDITION
                if !context.is_empty()
                    && !trigger.is_empty()
                    && (death
                        || step.starts_with("kill")
                        || step.starts_with("defeat")
                        || step.starts_with("fight")) =>
            {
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
                self.place(&mut obj, hint.unwrap_or(-1), context, label, (q, sp.id));
            }
            _ => {
                obj.target = format!("{}:{}:{}", o.kind, o.sno1, o.trigger);
            }
        }
        obj
    }

    fn quest(&mut self, plan: &QuestPlan, act: u8, context: &mut String) -> Quest {
        // Some ranges include a post-fight conversation. Bind the immediately
        // preceding death event only when the endpoint itself is not combat.
        for end in plan.chain() {
            let Some(boss) = self.fights.get(&(plan.sno, end.id)).cloned() else {
                continue;
            };
            let is_death = |o: &quests::ObjectivePlan| {
                let key = o.trigger.to_ascii_lowercase();
                o.kind == ot::KILL_ACTOR
                    || (o.kind == ot::CONDITION
                        && (key.ends_with("dead") || key.ends_with("killed")))
            };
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
        let mut incoming = HashMap::new();
        for sp in plan.chain() {
            // Carry forward the predecessor's location, never an unrelated BFS sibling's.
            let here = incoming.remove(&sp.id).unwrap_or_else(|| context.clone());
            let hints: Vec<_> = sp
                .sets
                .iter()
                .filter(|s| s.next_step == -2)
                .flat_map(|s| &s.objectives)
                .filter(|o| o.kind == ot::INTERACT_ACTOR && o.sno1 > 0)
                .map(|o| o.sno1)
                .collect();
            let mut sets = Vec::new();
            for set in sp.sets.iter().filter(|set| set.next_step != -2) {
                let counted = set.objectives.iter().any(|o| o.count > 0);
                let mut objectives = Vec::new();
                for (i, o) in set.objectives.iter().enumerate() {
                    let obj = self.objective(
                        plan.sno,
                        sp,
                        o,
                        counted && o.count == 0,
                        &here,
                        act,
                        hints.get(i).copied(),
                    );
                    objectives.push(obj);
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
            // Suppress a substitute trigger only when a playable alternative
            // reaches the same step. Keep unsupported and authored branches visible.
            let concrete: Vec<_> = sets
                .iter()
                .filter(|s| {
                    s.objectives.iter().any(|o| !o.optional)
                        && s.objectives.iter().all(|o| {
                            o.optional
                                || !matches!(
                                    o.kind,
                                    ObjectiveKind::Scripted | ObjectiveKind::Trigger
                                )
                        })
                })
                .map(|s| s.next_step)
                .collect();
            sets.retain(|s| {
                !concrete.contains(&s.next_step)
                    || s.objectives
                        .iter()
                        .any(|o| o.kind == ObjectiveKind::Scripted)
                    || !s.objectives.iter().any(|o| {
                        !o.optional
                            && o.kind == ObjectiveKind::Trigger
                            && !o.approximation.is_empty()
                    })
            });
            for obj in sets.iter().flat_map(|s| &s.objectives) {
                self.out.stats.objectives += 1;
                if obj.kind.is_concrete() {
                    self.out.stats.concrete += 1;
                    self.out.stats.approximate += usize::from(!obj.approximation.is_empty());
                } else {
                    self.out.stats.scripted += 1;
                }
            }
            let area = sets
                .iter()
                .flat_map(|s| &s.objectives)
                .find(|o| !o.optional && !o.area.is_empty())
                .map_or(here, |o| o.area.clone());
            for set in &sets {
                let dest = set
                    .objectives
                    .iter()
                    .find(|o| !o.optional)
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
        self.out.stats.steps += steps.len();
        Quest {
            sno: plan.sno,
            id: plan.name.to_ascii_lowercase(),
            act,
            title: plan.title.clone(),
            description: plan.description.clone(),
            first_step: plan.first_step,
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
                    // Player lines: male heroes only; NPC lines: the first take.
                    let keep = if l.speaker == 0 {
                        variant.ends_with(opend3_sim::story::HERO_GENDER_SUFFIX)
                    } else {
                        voices.is_empty()
                    };
                    if keep && c.voice_bank > 0 {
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
            items.extend(
                rows.into_iter()
                    .filter(|r| r.actor_sno > 0)
                    .map(|r| (r.hash, r.actor_sno)),
            );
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
        places: Places::build(arc, model, graph),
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
                ObjectiveKind::Trigger | ObjectiveKind::CollectItem | ObjectiveKind::Interact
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
