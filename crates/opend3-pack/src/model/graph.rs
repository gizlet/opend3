//! The act's area graph, from data:
//! - portal markers: a scene of area `A` holding a portal to level area `B` links `A`–`B`;
//! - numbered world chains: `a1trDun_Level01` → `a1trDun_Level02`;
//! - `LevelArea` parents: a sub-area links to the area enclosing it.
//!
//! Depth is the BFS distance from the act hub; each node lists its neighbours shallowest
//! first, so `links[0]` is the way back and later links lead deeper.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

use super::{AreaLayoutKind, AreaPlan, DataModel};

#[derive(Clone, Debug)]
pub struct AreaNode {
    pub plan: AreaPlan,
    pub act: u8,
    pub depth: u32,
    /// Neighbour area ids, shallowest first.
    pub links: Vec<String>,
    /// Level areas laid out on the same tiles, merged into this node.
    pub aliases: Vec<i32>,
    /// A separate named encounter grid within an existing level area.
    pub(crate) quest_grid: Option<super::quest_grid::QuestGrid>,
    pub(crate) quest_floor: Option<super::quest_floor::QuestFloor>,
}

#[derive(Clone, Debug, Default)]
pub struct AreaGraph {
    pub nodes: Vec<AreaNode>,
}

impl AreaGraph {
    pub fn get(&self, id: &str) -> Option<&AreaNode> {
        self.nodes.iter().find(|n| n.plan.id == id)
    }

    pub fn by_level_area(&self, la: i32) -> Option<&AreaNode> {
        self.nodes
            .iter()
            .find(|n| n.plan.level_area_sno == la || n.aliases.contains(&la))
    }

    /// The act hub (first hub area), or the first area.
    pub fn hub(&self, act: u8) -> Option<&AreaNode> {
        let mut it = self.nodes.iter().filter(|n| n.act == act);
        let all: Vec<&AreaNode> = it.by_ref().collect();
        all.iter()
            .find(|n| n.plan.is_hub)
            .or_else(|| all.first())
            .copied()
    }
}

/// Development, QA and alternate-mode areas reachable only through test portals.
pub(super) fn is_non_story_area(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    low.split(['_', ' '])
        .any(|t| matches!(t, "qa" | "dev" | "test" | "pvp" | "p43" | "tmp" | "temp"))
        || low.contains("adventure_mode")
}

/// `a1trDun_Level01` → `(a1trdun_level, 1)`.
pub(super) fn numbered_stem(name: &str) -> Option<(String, u32)> {
    let low = name.to_ascii_lowercase();
    let digits: String = low
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_digit())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    if digits.is_empty() || digits.len() > 3 {
        return None;
    }
    let stem = low[..low.len() - digits.len()]
        .trim_end_matches('_')
        .to_string();
    Some((stem, digits.parse().ok()?))
}

impl DataModel {
    /// Build the graph of every resolvable area of the given acts.
    pub fn area_graph(&self, acts: &[u8]) -> AreaGraph {
        let mut plans: Vec<(AreaPlan, u8)> = Vec::new();
        let mut aliases: Vec<Vec<i32>> = Vec::new();
        let mut seen = BTreeSet::new();
        for act in self.acts.iter().filter(|a| acts.contains(&a.number)) {
            for (w, la) in self.act_areas(act) {
                if seen.contains(&la) {
                    continue;
                }
                let Some(plan) = self.plan_area(w, la) else {
                    continue;
                };
                if !plan.is_buildable()
                    || self.verify_plan(&plan) == Some(false)
                    || self.name(la).is_some_and(is_non_story_area)
                {
                    continue;
                }
                seen.insert(la);
                // A fixed layout can be reused by distinct worlds. Only merge regions
                // within a world, preserving the level area IDs for incoming portals.
                let key = |p: &AreaPlan| {
                    let mut t: Vec<i32> = p.tiles.iter().map(|t| t.scene_sno).collect();
                    t.sort_unstable();
                    (p.world_sno, p.theme.family.clone(), t)
                };
                let k = key(&plan);
                // Stitched levels share a tile pool but are distinct levels: never merge them.
                let fixed = !matches!(plan.kind, AreaLayoutKind::Stitched { .. });
                if let Some(i) = plans.iter().position(|(p, _)| {
                    p.id == plan.id || (fixed && p.kind == plan.kind && key(p) == k)
                }) {
                    aliases[i].push(la);
                    continue;
                }
                plans.push((plan, act.number));
                aliases.push(Vec::new());
            }
        }
        let mut index: HashMap<i32, usize> = plans
            .iter()
            .enumerate()
            .map(|(i, (p, _))| (p.level_area_sno, i))
            .collect();
        for (i, al) in aliases.iter().enumerate() {
            for &la in al {
                index.entry(la).or_insert(i);
            }
        }
        let mut edges: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
        let link = |a: usize, b: usize, e: &mut BTreeMap<usize, BTreeSet<usize>>| {
            if a != b {
                e.entry(a).or_default().insert(b);
                e.entry(b).or_default().insert(a);
            }
        };

        // Only fixed layouts own their markers. A level area (including an alias)
        // may also be used in another world, so require both destination IDs.
        for (i, (plan, _)) in plans.iter().enumerate() {
            if matches!(plan.kind, AreaLayoutKind::Stitched { .. }) {
                continue;
            }
            for tile in &plan.tiles {
                let Some(s) = self.scenes.get(tile.scene_sno) else {
                    continue;
                };
                for p in &s.portals {
                    if let Some(&j) = index.get(&p.dest_level_area) {
                        if plans[j].0.world_sno == p.dest_world {
                            link(i, j, &mut edges);
                        }
                    }
                }
            }
        }
        // Numbered world chains.
        let mut chains: BTreeMap<String, Vec<(u32, usize)>> = BTreeMap::new();
        for (i, (plan, _)) in plans.iter().enumerate() {
            if let Some((stem, n)) = self
                .quest_floors
                .get(&(plan.world_sno, plan.level_area_sno))
                .map(|f| f.sequence.clone())
                .or_else(|| self.name(plan.world_sno).and_then(numbered_stem))
            {
                chains.entry(stem).or_default().push((n, i));
            }
        }
        for v in chains.values_mut() {
            v.sort();
            for w in v.windows(2) {
                if w[1].0 != w[0].0 {
                    link(w[0].1, w[1].1, &mut edges);
                }
            }
        }
        // Areas sharing a world are next to each other (open-world zones).
        let mut by_world: BTreeMap<i32, Vec<usize>> = BTreeMap::new();
        for (i, (plan, _)) in plans.iter().enumerate() {
            by_world.entry(plan.world_sno).or_default().push(i);
        }
        // Each region of a shared grid can have its own parent.
        for (&la, &i) in &index {
            if let Some(rec) = self.level_areas.get(&la) {
                for parent in [rec.parent_sno, rec.parent2_sno] {
                    if let Some(&j) = index.get(&parent) {
                        link(i, j, &mut edges);
                    }
                }
            }
        }

        // Depth from each act's hub; unreachable areas hang off their world's first area,
        // then off the hub.
        let mut depth = vec![u32::MAX; plans.len()];
        let mut queue = VecDeque::new();
        for act in acts {
            let hub = plans
                .iter()
                .position(|(p, a)| a == act && p.is_hub)
                .or_else(|| plans.iter().position(|(_, a)| a == act));
            if let Some(h) = hub {
                depth[h] = 0;
                queue.push_back(h);
            }
        }
        loop {
            while let Some(i) = queue.pop_front() {
                for &j in edges.get(&i).into_iter().flatten() {
                    if depth[j] == u32::MAX {
                        depth[j] = depth[i] + 1;
                        queue.push_back(j);
                    }
                }
            }
            let Some(orphan) = (0..plans.len()).find(|&i| depth[i] == u32::MAX) else {
                break;
            };
            let w = plans[orphan].0.world_sno;
            let act = plans[orphan].1;
            let anchor = by_world[&w]
                .iter()
                .copied()
                .filter(|&k| depth[k] != u32::MAX)
                .min_by_key(|&k| depth[k])
                .or_else(|| (0..plans.len()).find(|&k| plans[k].1 == act && depth[k] != u32::MAX));
            match anchor {
                Some(a) => {
                    link(a, orphan, &mut edges);
                    depth[orphan] = depth[a] + 1;
                }
                // Nothing of this act is reachable yet: the orphan starts a new root.
                None => depth[orphan] = 0,
            }
            queue.push_back(orphan);
        }

        let nodes = plans
            .iter()
            .enumerate()
            .map(|(i, (plan, act))| {
                let mut nb: Vec<usize> = edges.get(&i).into_iter().flatten().copied().collect();
                nb.sort_by_key(|&j| (depth[j], j));
                AreaNode {
                    plan: plan.clone(),
                    act: *act,
                    depth: depth[i],
                    links: nb.iter().map(|&j| plans[j].0.id.clone()).collect(),
                    aliases: aliases[i].clone(),
                    quest_grid: None,
                    quest_floor: self
                        .quest_floors
                        .get(&(plan.world_sno, plan.level_area_sno))
                        .cloned(),
                }
            })
            .collect();
        AreaGraph { nodes }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbered_stems() {
        assert_eq!(
            numbered_stem("a1trDun_Level01"),
            Some(("a1trdun_level".into(), 1))
        );
        assert_eq!(
            numbered_stem("x1_Catacombs_Level02"),
            Some(("x1_catacombs_level".into(), 2))
        );
        assert_eq!(numbered_stem("trOUT_Town"), None);
    }
}
