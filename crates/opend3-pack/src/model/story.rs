//! Turn decoded quests and conversations into the runtime story: every objective target is
//! resolved to an area, NPC, gizmo, boss or monster of the packed world, and the NPCs and
//! gizmos the story needs are placed where the scene markers put them.

use std::collections::{BTreeMap, HashMap, VecDeque};

use opend3_formats::casc::CascArchive;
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
    /// Objectives left to the scripted fallback (server scripts, items).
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

struct Places {
    /// actor sno → (area id, position when the area has a fixed layout).
    by_actor: HashMap<i32, Vec<Placement>>,
    /// scene sno → area id.
    by_scene: HashMap<i32, String>,
    /// area id → neighbour ids.
    links: HashMap<String, Vec<String>>,
}

impl Places {
    fn build(model: &DataModel, graph: &AreaGraph) -> Self {
        let mut by_actor: HashMap<i32, Vec<Placement>> = HashMap::new();
        let mut by_scene = HashMap::new();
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
                by_scene.entry(scene).or_insert_with(|| n.plan.id.clone());
                let Some(s) = model.scenes.get(scene) else {
                    continue;
                };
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
        Self {
            by_actor,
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

    /// Where `actor` stands, nearest to `context` first.
    fn nearest(&self, actor: i32, context: &str) -> Option<Placement> {
        self.by_actor
            .get(&actor)?
            .iter()
            .min_by_key(|(a, pos)| (self.distance(context, a), pos.is_none()))
            .cloned()
    }
}

struct Builder<'a> {
    arc: &'a CascArchive,
    model: &'a DataModel,
    graph: &'a AreaGraph,
    content: &'a WorldContent,
    places: Places,
    conv_cache: BTreeMap<i32, Option<ConversationPlan>>,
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

    /// Place story actor `actor` for a step whose context is `context`; returns its area.
    /// Gizmos get every marker of the chosen area (up to `copies`), NPCs one.
    fn place(
        &mut self,
        gizmo: bool,
        actor: i32,
        context: &str,
        label: &str,
        copies: usize,
    ) -> String {
        let id = actor_id(self.model, actor);
        let (area, pos) = self
            .places
            .nearest(actor, context)
            .filter(|(a, _)| context.is_empty() || self.places.distance(context, a) <= 2)
            .unwrap_or_else(|| (context.to_string(), None));
        if area.is_empty() {
            return area;
        }
        let mut spots: Vec<Option<[f32; 3]>> = vec![pos];
        if gizmo {
            for (a, p) in self.places.by_actor.get(&actor).into_iter().flatten() {
                if *a == area && p.is_some() && !spots.contains(p) && spots.len() < copies {
                    spots.push(*p);
                }
            }
        }
        let list = if gizmo {
            &mut self.out.gizmos
        } else {
            &mut self.out.npcs
        };
        let have = list
            .iter()
            .filter(|n| n.id == id && n.area_id == area)
            .count();
        for p in spots.into_iter().skip(have) {
            list.push(StoryActor {
                id: id.clone(),
                actor_sno: actor,
                area_id: area.clone(),
                pos: p,
                label: label.to_string(),
                role: 0,
            });
        }
        area
    }

    fn area_of_world(&self, world: i32) -> Option<String> {
        self.graph
            .nodes
            .iter()
            .filter(|n| n.plan.world_sno == world)
            .min_by_key(|n| n.depth)
            .map(|n| n.plan.id.clone())
    }

    fn boss_of(&self, actor: i32) -> Option<(String, String)> {
        self.content
            .bosses
            .iter()
            .find(|b| b.monster.info.actor_sno == actor)
            .map(|b| (b.monster.id.clone(), b.area_id.clone()))
    }

    fn monster_of(&self, actor: i32) -> Option<String> {
        self.content
            .monsters
            .iter()
            .find(|m| m.info.actor_sno == actor)
            .map(|m| m.id.clone())
    }

    /// Resolve one data objective; returns it with the area it points at (if any).
    fn objective(
        &mut self,
        o: &quests::ObjectivePlan,
        lone: bool,
        context: &str,
    ) -> (Objective, Option<String>) {
        let mut kind = ObjectiveKind::Scripted;
        let mut target = String::new();
        let mut conversation = -1;
        let mut area = None;
        let mut needed = o.count.max(0) as u32;
        match o.kind {
            ot::CONVERSATION => {
                conversation = o.sno1;
                let npc = self
                    .conversation(o.sno1)
                    .map(|c| c.npcs[0])
                    .filter(|&a| a > 0);
                if let Some(npc) = npc {
                    let a = self.place(false, npc, context, "", 1);
                    kind = ObjectiveKind::Talk;
                    target = actor_id(self.model, npc);
                    area = (!a.is_empty()).then_some(a);
                }
            }
            ot::KILL_ACTOR => {
                if let Some((boss, a)) = self.boss_of(o.sno1) {
                    kind = ObjectiveKind::KillActor;
                    target = boss;
                    area = Some(a);
                } else if let Some(m) = self.monster_of(o.sno1) {
                    kind = ObjectiveKind::KillActor;
                    target = m;
                    area = self
                        .places
                        .nearest(o.sno1, context)
                        .map(|(a, _)| a)
                        .filter(|a| self.places.distance(context, a) <= 2);
                } else {
                    kind = ObjectiveKind::KillCount;
                    needed = 1;
                }
            }
            ot::INTERACT_ACTOR | ot::DESTROY_ACTOR if o.sno1 > 0 => {
                let a = self.place(true, o.sno1, context, &o.text, o.count.clamp(1, 8) as usize);
                kind = ObjectiveKind::Interact;
                target = actor_id(self.model, o.sno1);
                area = (!a.is_empty()).then_some(a);
            }
            ot::ENTER_LEVEL_AREA => {
                if let Some(n) = self.graph.by_level_area(o.sno1) {
                    kind = ObjectiveKind::EnterArea;
                    target = n.plan.id.clone();
                    area = Some(target.clone());
                }
            }
            ot::ENTER_SCENE => {
                if let Some(a) = self.places.by_scene.get(&o.sno1).cloned() {
                    kind = ObjectiveKind::EnterArea;
                    target = a.clone();
                    area = Some(a);
                }
            }
            ot::ENTER_WORLD => {
                if let Some(a) = self.area_of_world(o.sno1) {
                    kind = ObjectiveKind::EnterArea;
                    target = a.clone();
                    area = Some(a);
                }
            }
            ot::KILL_GROUP => {
                kind = ObjectiveKind::KillCount;
                needed = needed.max(1) * WAVE_SIZE;
            }
            ot::ITEM => {}
            _ => {}
        }
        if kind == ObjectiveKind::KillCount && target.is_empty() {
            target = context.to_string();
        }
        if kind == ObjectiveKind::Scripted {
            target = context.to_string();
        }
        // A zero count is optional, unless the objective is all the set asks for.
        let optional = needed == 0 && !lone;
        let obj = Objective {
            id: o.id,
            kind,
            needed: needed.max(1),
            optional,
            target,
            conversation,
            text: o.text.clone(),
        };
        (obj, area)
    }

    fn quest(&mut self, plan: &QuestPlan, act: u8, context: &mut String) -> Quest {
        let mut steps = Vec::new();
        for sp in plan.chain() {
            let start_context = context.clone();
            let mut step_area: Option<String> = None;
            let mut sets = Vec::new();
            for set in &sp.sets {
                // Zero-count objectives are optional, unless nothing in the set is counted.
                let lone = set.objectives.iter().all(|o| o.count <= 0);
                let mut objectives = Vec::new();
                for o in &set.objectives {
                    let (obj, area) = self.objective(o, lone, &start_context);
                    self.out.stats.objectives += 1;
                    if obj.kind.is_concrete() {
                        self.out.stats.concrete += 1;
                    } else {
                        self.out.stats.scripted += 1;
                    }
                    if step_area.is_none() && !obj.optional {
                        step_area = area;
                    }
                    objectives.push(obj);
                }
                sets.push(ObjectiveSet {
                    next_step: set.next_step,
                    objectives,
                });
            }
            let area = step_area.unwrap_or_else(|| start_context.clone());
            // Scripted / count objectives follow the step's area.
            for set in &mut sets {
                for o in &mut set.objectives {
                    if matches!(o.kind, ObjectiveKind::Scripted | ObjectiveKind::KillCount)
                        && o.target == start_context
                    {
                        o.target = area.clone();
                    }
                }
            }
            let area = self.bind_scripted_boss(sp, &mut sets, area, &steps, act);
            *context = area.clone();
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

    /// A scripted step that names a boss of its act (`KillKing` ↔ `SkeletonKing`) is that
    /// boss's fight: bind it as a kill objective in the boss's area (nearest match first).
    fn bind_scripted_boss(
        &mut self,
        sp: &quests::StepPlan,
        sets: &mut [ObjectiveSet],
        area: String,
        done: &[Step],
        act: u8,
    ) -> String {
        let all_scripted = sets
            .iter()
            .flat_map(|s| s.objectives.iter())
            .all(|o| o.kind == ObjectiveKind::Scripted);
        if !all_scripted || sets.is_empty() || sets[0].objectives.is_empty() {
            return area;
        }
        let step_tokens = super::resolve::identity_tokens(&sp.name);
        let already = |id: &str| {
            done.iter()
                .flat_map(|s| s.sets.iter().flat_map(|x| x.objectives.iter()))
                .any(|o| o.kind == ObjectiveKind::KillActor && o.target == id)
        };
        let best = self
            .content
            .bosses
            .iter()
            .filter(|b| {
                let boss_tokens = super::resolve::identity_tokens(&b.monster.info.name);
                let named = boss_tokens
                    .iter()
                    .any(|t| t.len() >= 4 && step_tokens.contains(t));
                let same_act = self.graph.get(&b.area_id).is_some_and(|n| n.act == act);
                named && same_act && !already(&b.monster.id)
            })
            .min_by_key(|b| self.places.distance(&area, &b.area_id));
        if let Some(b) = best {
            {
                let o = &mut sets[0].objectives[0];
                o.kind = ObjectiveKind::KillActor;
                o.target = b.monster.id.clone();
                o.needed = 1;
                o.optional = false;
                self.out.stats.scripted -= 1;
                self.out.stats.concrete += 1;
                return b.area_id.clone();
            }
        }
        area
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
    let mut b = Builder {
        arc,
        model,
        graph,
        content,
        places: Places::build(model, graph),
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
    b.conversations();
    b.out
}
