//! Preserve the candidate denominator and report where each pair ended up
//! in that act's split graph. Separate grids reuse their parent level area.
use super::{ActCoverage, AreaGraph, CascArchive, DataModel};
use opend3_formats::act::Act;
use std::fmt::Write as _;

#[derive(Debug, Clone)]
pub(super) struct Candidate {
    world: i32,
    area: i32,
    source: &'static str,
    result: &'static str,
    owner: Option<i32>,
    portals: usize,
    stairs: usize,
    encounters: usize,
}

impl ActCoverage {
    pub fn trace_areas(&mut self, arc: &CascArchive, model: &DataModel, graph: &AreaGraph) {
        self.trace.clear();
        let Some(act) = model.acts.iter().find(|a| a.number == self.act) else {
            return;
        };
        let waypoints = arc
            .read_sno(act.sno)
            .and_then(|b| Act::parse(&b))
            .ok()
            .filter(|a| a.sno_id == act.sno)
            .map(|a| a.areas());
        for (world, area) in model.act_areas(act) {
            let pair = (world, area);
            let source = if !act.areas.contains(&pair) {
                "portal"
            } else if let Some(w) = &waypoints {
                if w.contains(&pair) {
                    "waypoint"
                } else if model.inferred_pairs.contains(&pair) {
                    "quest_context"
                } else {
                    "quest"
                }
            } else {
                "unknown"
            };
            let mut nodes = graph.nodes.iter().filter(|n| {
                n.act == self.act
                    && n.plan.world_sno == world
                    && (n.plan.level_area_sno == area || n.aliases.contains(&area))
            });
            let encounters = nodes.clone().filter(|n| n.quest_grid.is_some()).count();
            let node = nodes.find(|n| n.quest_grid.is_none());
            let result = if let Some(n) = node {
                if n.plan.level_area_sno != area {
                    "alias"
                } else if let Some(room) = model.aftermath_map(world, area) {
                    if room.tiles.len() == 1 {
                        "fixed_arena"
                    } else {
                        "post_battle"
                    }
                } else if n.quest_floor.is_some() {
                    "inferred_floor"
                } else {
                    "node"
                }
            } else if model
                .name(area)
                .is_some_and(super::super::graph::is_non_story_area)
            {
                "excluded"
            } else {
                "unresolved"
            };
            let portals = model
                .scenes
                .portals()
                .filter(|p| (p.dest_world, p.dest_level_area) == pair)
                .count();
            self.trace.push(Candidate {
                world,
                area,
                source,
                result,
                owner: node.map(|n| n.plan.level_area_sno),
                portals,
                stairs: node
                    .and_then(|n| n.quest_floor.as_ref())
                    .map_or(0, |f| f.stairs.len()),
                encounters,
            });
        }
    }
    pub(super) fn write_areas(&self, s: &mut String) {
        if self.trace.is_empty() {
            return;
        }
        s.push_str(r#","area_sources":["#);
        for (i, a) in self.trace.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            let owner = a.owner.map_or_else(|| "null".into(), |n| n.to_string());
            let _ = write!(
                s,
                r#"{{"world":{},"level_area":{},"source":"{}","result":"{}","owner":{},"portal_markers":{},"inferred_stairs":{},"extra_grids":{}}}"#,
                a.world, a.area, a.source, a.result, owner, a.portals, a.stairs, a.encounters
            );
        }
        s.push(']');
    }
}
