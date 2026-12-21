//! Conditions in an inferred encounter floor retain their original IDs and
//! successor edges. The quest runner only sees scene, battle and use events.
use super::{actor_id, Builder, Objective, ObjectiveKind, StepPlan, StoryActor};
use crate::model::quest_floor::Event;
use crate::npc_role;

impl Builder<'_> {
    /// Arrival and clearance share the same room. A server skip condition is
    /// retained but cannot complete through a click, a timer or an ambient kill.
    pub(super) fn after_battle(&self, quest: i32, step: i32, obj: &mut Objective) {
        if obj.kind != ObjectiveKind::Trigger
            || obj.conversation > 0
            || obj.optional
            || obj.needed != 1
        {
            return;
        }
        let Some(pair) = self
            .model
            .aftermaths
            .iter()
            .find(|pair| pair.quest == quest)
        else {
            return;
        };
        let Some(node) = self.graph.get(&pair.plans[1].id) else {
            return;
        };
        if step == pair.arrive && obj.target == pair.trigger {
            let Some(scene) =
                crate::world_build::fixed_scene_target(self.arc, self.model, node, pair.scene)
            else {
                return;
            };
            obj.kind = ObjectiveKind::EnterScene;
            obj.scene = Some(scene);
            obj.target = format!("scene:{}", pair.scene);
            obj.approximation = format!("room arrival for {}", pair.trigger);
        } else if step == pair.arrive && obj.target == pair.condition {
            obj.kind = ObjectiveKind::Scripted;
            obj.approximation = format!("unresolved early clearance for {}", pair.condition);
        } else if step == pair.fight && obj.target == pair.condition {
            obj.kind = ObjectiveKind::Scripted;
            obj.approximation = format!("unavailable group for {}", pair.condition);
            if let Some(monster) = self.content.monsters.iter().find(|m| {
                m.info.actor_sno == pair.actor && self.content.conditional.contains(&pair.actor)
            }) {
                obj.kind = ObjectiveKind::KillActor;
                obj.target.clone_from(&monster.id);
                obj.needed = pair.sites.len() as u32;
                obj.sites.clone_from(&pair.sites);
                obj.approximation = format!("marked group for {}", pair.condition);
            }
        } else {
            return;
        }
        obj.area.clone_from(&node.plan.id);
    }

    pub(super) fn cave_battle(
        &self,
        quest: i32,
        step: i32,
        obj: &Objective,
    ) -> Option<Vec<Objective>> {
        if obj.kind != ObjectiveKind::Trigger
            || obj.conversation > 0
            || obj.optional
            || obj.needed != 1
        {
            return None;
        }
        let cave = self
            .model
            .quest_caves
            .iter()
            .find(|c| c.quest == quest && c.fight == step && c.condition == obj.target)?;
        let node = self.graph.get(&cave.plan.id)?;
        let mut out = Vec::with_capacity(cave.groups.len());
        for (actor, sites) in &cave.groups {
            let monster =
                self.content.monsters.iter().find(|m| {
                    m.info.actor_sno == *actor && self.content.conditional.contains(actor)
                })?;
            if sites.is_empty() {
                return None;
            }
            out.push(Objective {
                kind: ObjectiveKind::KillActor,
                target: monster.id.clone(),
                area: node.plan.id.clone(),
                needed: sites.len() as u32,
                sites: sites.clone(),
                approximation: format!("marked cave group for {}", cave.condition),
                ..obj.clone()
            });
        }
        (!out.is_empty()).then_some(out)
    }

    pub(super) fn floor_event(
        &mut self,
        quest: i32,
        step: &StepPlan,
        raw: &Objective,
    ) -> Option<Objective> {
        let node = self.graph.by_level_area(step.area_hint?)?;
        let floor = node.quest_floor.as_ref()?;
        if floor.quest != quest
            || raw.optional
            || raw.needed != 1
            || raw.area.is_empty()
            || self
                .places
                .triggers
                .contains_key(&raw.target.to_ascii_lowercase())
        {
            return None;
        }
        let mut obj = raw.clone();
        obj.area.clone_from(&node.plan.id);
        let action = match floor.events.get(&step.id)? {
            Event::Arrive { scene } => {
                obj.kind = ObjectiveKind::EnterScene;
                obj.scene = Some(crate::world_build::fixed_scene_target(
                    self.arc, self.model, node, *scene,
                )?);
                obj.target = format!("scene:{scene}");
                "encounter scene"
            }
            Event::Battle { actor, sites } => {
                let m = self
                    .content
                    .monsters
                    .iter()
                    .find(|m| m.info.actor_sno == *actor)?;
                if !self.content.conditional.contains(actor) || sites.is_empty() {
                    return None;
                }
                obj.kind = ObjectiveKind::KillActor;
                obj.target.clone_from(&m.id);
                obj.needed = sites.len() as u32;
                obj.sites.clone_from(sites);
                let (when, who, pos) = floor.observer;
                if step.id == when {
                    self.out.npcs.push(StoryActor {
                        id: npc_role::observer_id(&actor_id(self.model, who), quest, when),
                        actor_sno: who,
                        area_id: obj.area.clone(),
                        pos: Some(pos),
                        label: String::new(),
                        role: npc_role::STEP_OBSERVER,
                    });
                }
                "marked encounter"
            }
            Event::Open { actor, point } => {
                obj.kind = ObjectiveKind::Interact;
                obj.target = actor_id(self.model, *actor);
                if obj.target.is_empty()
                    || self
                        .out
                        .gizmos
                        .iter()
                        .any(|g| g.area_id == obj.area && g.id == obj.target)
                {
                    return None;
                }
                self.out.gizmos.push(StoryActor {
                    id: obj.target.clone(),
                    actor_sno: *actor,
                    area_id: obj.area.clone(),
                    pos: Some(*point),
                    label: step.title.clone(),
                    role: 0,
                });
                "container with opened replacement"
            }
        };
        obj.approximation = format!("{action} for {}", raw.target);
        Some(obj)
    }
}
