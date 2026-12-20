//! `opend3 coverage` measures record decoding, plan resolution and compiled content
//! separately. None of these checks exercises a packed, running campaign.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use opend3_formats::casc::{CascArchive, TocEntry};
use opend3_formats::world_data::WorldRecord;
use opend3_formats::SnoGroup;
use opend3_sim::story::Story;

use super::{graph::AreaGraph, AreaLayoutKind, DataModel, SceneEntry};

#[derive(Clone, Debug, Default)]
pub struct Category {
    pub name: &'static str,
    pub total: usize,
    pub supported: usize,
    /// Examples of unsupported records, for the report.
    pub gaps: Vec<String>,
}

impl Category {
    pub fn new(name: &'static str) -> Self {
        Self {
            name,
            ..Default::default()
        }
    }

    pub fn add(&mut self, ok: bool, label: impl FnOnce() -> String) {
        self.total += 1;
        if ok {
            self.supported += 1;
        } else if self.gaps.len() < 12 {
            self.gaps.push(label());
        }
    }

    pub fn percent(&self) -> f32 {
        if self.total == 0 {
            0.0
        } else {
            100.0 * self.supported as f32 / self.total as f32
        }
    }

    fn ratio(&self) -> String {
        if self.total == 0 {
            "0/0   n/a".into()
        } else {
            format!("{}/{} {:>5.1}%", self.supported, self.total, self.percent())
        }
    }
}

const CLIENT_NOTE: &str = "Decodes use all TOC entries. Floor candidates use decoded scenes with an appearance reference, width >= 16 and >= 64 walkable squares. Decorative scenes may be ineligible.";
const GRAPH_NOTE: &str = "Selected graph after area merging. References count each node and planned tile (including stitching pools) resolved in the model. These checks do not verify playability.";

pub struct MapCoverage {
    pub client: [Category; 3],
    pub areas: usize,
    pub campaign: [Category; 4],
}

/// SceneIndex keeps every successful Scene parse. Worlds outside the act and
/// portal index need a separate decode, which must not populate the packer's model.
pub fn map_coverage(arc: &CascArchive, model: &DataModel, graph: &AreaGraph) -> MapCoverage {
    let client = client_categories(
        arc.all_in_group(SnoGroup::Worlds as i32),
        arc.all_in_group(SnoGroup::Scene as i32),
        |id| model.worlds.contains_key(&id),
        |id| arc.read_sno(id),
        |id| model.scenes.get(id).map(SceneEntry::buildable),
    );
    let campaign = graph_categories(
        graph,
        |id| model.group_of(id) == Some(SnoGroup::Worlds as i32) && model.worlds.contains_key(&id),
        |id| model.scenes.get(id).is_some(),
    );
    MapCoverage {
        client,
        areas: graph.nodes.len(),
        campaign,
    }
}

fn client_categories(
    worlds: Vec<&TocEntry>,
    scenes: Vec<&TocEntry>,
    cached_world: impl Fn(i32) -> bool,
    read_world: impl Fn(i32) -> opend3_formats::Result<Vec<u8>>,
    scene_floor: impl Fn(i32) -> Option<bool>,
) -> [Category; 3] {
    let mut world = Category::new("worlds_decoded");
    let mut scene = Category::new("scenes_decoded");
    let mut floor = Category::new("floor_candidates");
    for e in worlds {
        let decoded = cached_world(e.sno_id)
            || read_world(e.sno_id)
                .and_then(|bytes| WorldRecord::parse(&bytes))
                .is_ok();
        world.add(decoded, || format!("{} {}", e.sno_id, e.name));
    }
    for e in scenes {
        let candidate = scene_floor(e.sno_id);
        let label = || format!("{} {}", e.sno_id, e.name);
        scene.add(candidate.is_some(), label);
        if let Some(eligible) = candidate {
            floor.add(eligible, label);
        }
    }
    [world, scene, floor]
}

fn graph_categories(
    graph: &AreaGraph,
    world_loaded: impl Fn(i32) -> bool,
    scene_loaded: impl Fn(i32) -> bool,
) -> [Category; 4] {
    let mut worlds = Category::new("world_refs");
    let mut scenes = Category::new("tile_scene_refs");
    let mut unique_worlds = Category::new("unique_worlds");
    let mut unique_scenes = Category::new("unique_tile_scenes");
    let mut seen_worlds = BTreeSet::new();
    let mut seen_scenes = BTreeSet::new();
    for node in &graph.nodes {
        let plan = &node.plan;
        let id = plan.world_sno;
        let label = || format!("{} / world {id}", plan.id);
        let ok = world_loaded(id);
        worlds.add(ok, label);
        if seen_worlds.insert(id) {
            unique_worlds.add(ok, label);
        }
        for tile in &plan.tiles {
            let id = tile.scene_sno;
            let label = || format!("{} / scene {id}", plan.id);
            let ok = scene_loaded(id);
            scenes.add(ok, label);
            if seen_scenes.insert(id) {
                unique_scenes.add(ok, label);
            }
        }
    }
    [worlds, scenes, unique_worlds, unique_scenes]
}

/// Only bound objectives can be direct or inferred. A concrete kind without a
/// target cannot advance the quest. Direct bindings are not gaps in inference.
pub fn objective_categories(story: &Story) -> [Category; 3] {
    let mut events = Category::new("objective_events");
    let mut direct = Category::new("direct_bindings");
    let mut inferred = Category::new("inferred_bindings");
    for quest in &story.quests {
        for step in &quest.steps {
            for obj in step.sets.iter().flat_map(|set| &set.objectives) {
                let bound = obj.kind.is_concrete() && !obj.target.is_empty();
                let reason = if !obj.kind.is_concrete() {
                    "scripted"
                } else if obj.target.is_empty() {
                    "missing target"
                } else {
                    &obj.approximation
                };
                let label = || format!("{}#{} / {} {}", quest.id, step.id, obj.id, reason);
                events.add(bound, label);
                direct.add(bound && obj.approximation.is_empty(), label);
                inferred.total += 1;
                inferred.supported += usize::from(bound && !obj.approximation.is_empty());
            }
        }
    }
    [events, direct, inferred]
}

#[derive(Clone, Debug, Default)]
pub struct ActCoverage {
    pub act: u8,
    pub categories: Vec<Category>,
    /// `(area id, theme, layout, tiles)` for every resolved area.
    pub areas: Vec<(String, String, String, usize)>,
}

/// A category check: adds one entry per record of the act to the category.
pub type CategoryCheck = fn(&CascArchive, &DataModel, u8, &mut Category);

/// Additional checks after the area and actor passes.
pub struct CoverageSpec {
    pub checks: Vec<(&'static str, CategoryCheck)>,
}

impl Default for CoverageSpec {
    fn default() -> Self {
        Self {
            checks: vec![
                ("quests", check_quests),
                ("conversations", check_conversations),
            ],
        }
    }
}

/// Collect all four views in a single placement pass. Raw powers retain the
/// original primary + name links. Combat uses every slot on each candidate,
/// including failed actors, and deduplicates by power SNO within each act.
fn monster_categories(arc: &CascArchive, model: &DataModel, act: u8) -> [Category; 4] {
    use super::{actors, content, powers};
    use std::collections::HashMap;
    let mut raw = Category::new("monsters");
    let mut combat = Category::new("combat_monsters");
    let mut raw_ids = BTreeSet::new();
    let mut combat_ids = BTreeSet::new();
    for m in actors::act_monsters(arc, model, act) {
        raw.add(m.playable(), || m.name.clone());
        let candidate = content::combat_candidate(arc, &m);
        if candidate {
            combat.add(content::combat_ready(&m), || m.name.clone());
        }
        for p in m.powers() {
            if actors::original_power(&m, model, p) {
                raw_ids.insert(p);
            }
            // Exclude navigation and explicitly staged audiovisual actions by
            // role only. Unknown or unreadable combat powers still count.
            if candidate && !model.name(p).is_some_and(powers::presentation_or_ai) {
                combat_ids.insert(p);
            }
        }
    }
    let mut results = HashMap::new();
    let mut check = |name, ids: BTreeSet<i32>| {
        let mut c = Category::new(name);
        for id in ids {
            let supported = *results
                .entry(id)
                .or_insert_with(|| power_supported(powers::resolve(arc, id)));
            c.add(supported, || {
                model.name(id).map_or_else(|| id.to_string(), str::to_owned)
            });
        }
        c
    };
    [
        raw,
        check("monster_powers", raw_ids),
        combat,
        check("combat_powers", combat_ids),
    ]
}

// Death triggers require an explicit supported damage expression.
fn power_supported(result: Result<Option<super::powers::PowerSpec>, String>) -> bool {
    matches!(result, Ok(Some(spec)) if spec.archetype != super::powers::PowerArchetype::OnDeath || spec.params.damage > 0.)
}

fn check_quests(arc: &CascArchive, model: &DataModel, act: u8, c: &mut Category) {
    let Some(a) = model.acts.iter().find(|a| a.number == act) else {
        return;
    };
    for &q in &a.quests {
        let ok = super::quests::decode(arc, q).is_some_and(|p| !p.chain().is_empty());
        c.add(ok, || {
            model.name(q).map_or_else(|| q.to_string(), str::to_owned)
        });
    }
}

fn check_conversations(arc: &CascArchive, model: &DataModel, act: u8, c: &mut Category) {
    let Some(a) = model.acts.iter().find(|a| a.number == act) else {
        return;
    };
    for conv in super::quests::act_conversations(arc, model, &a.quests) {
        let ok = super::quests::decode_conversation(arc, conv)
            .is_some_and(|p| p.lines.iter().any(|l| !l.texts.is_empty()));
        c.add(ok, || {
            model
                .name(conv)
                .map_or_else(|| conv.to_string(), str::to_owned)
        });
    }
}

pub fn act_coverage(
    arc: &CascArchive,
    model: &DataModel,
    act_number: u8,
    spec: &CoverageSpec,
) -> ActCoverage {
    let mut out = ActCoverage {
        act: act_number,
        ..Default::default()
    };
    let Some(act) = model.acts.iter().find(|a| a.number == act_number) else {
        return out;
    };
    let mut areas = Category::new("areas");
    let mut verified = Category::new("areas_portal_ok");
    for (w, la) in model.act_areas(act) {
        let plan = model.plan_area(w, la);
        let name = model
            .name(la)
            .map_or_else(|| format!("world {w} / area {la}"), str::to_owned);
        let check = plan.as_ref().and_then(|p| model.verify_plan(p));
        let ok = plan.as_ref().is_some_and(|p| p.is_buildable()) && check != Some(false);
        areas.add(ok, || name.clone());
        if let Some(v) = check {
            verified.add(v, || name.clone());
        }
        if let Some(p) = plan {
            let kind = match p.kind {
                AreaLayoutKind::Grid => "grid".to_string(),
                AreaLayoutKind::Stitched { tile_size } => format!("stitched/{tile_size:.0}"),
                AreaLayoutKind::Single => "single".to_string(),
            };
            let mark = match check {
                Some(true) => "+",
                Some(false) => "x",
                None => "?",
            };
            out.areas.push((
                format!("{mark} {}", p.id),
                p.theme.family,
                kind,
                p.tiles.len(),
            ));
        }
    }
    out.categories.push(areas);
    out.categories.push(verified);
    out.categories
        .extend(monster_categories(arc, model, act_number));
    for (name, check) in &spec.checks {
        let mut c = Category::new(name);
        check(arc, model, act_number, &mut c);
        out.categories.push(c);
    }
    out
}

pub fn render_text(rows: &[ActCoverage], verbose: bool) -> String {
    let mut s = String::new();
    let mut names: Vec<&'static str> = Vec::new();
    for r in rows {
        for c in &r.categories {
            if !names.contains(&c.name) {
                names.push(c.name);
            }
        }
    }
    let _ = write!(s, "{:<6}", "act");
    for n in &names {
        let _ = write!(s, "{:>22}", n);
    }
    let _ = writeln!(s);
    let mut totals = vec![Category::default(); names.len()];
    for r in rows {
        let _ = write!(s, "{:<6}", format!("A{}", r.act));
        for (i, n) in names.iter().enumerate() {
            if let Some(c) = r.categories.iter().find(|c| c.name == *n) {
                totals[i].supported += c.supported;
                totals[i].total += c.total;
                let _ = write!(s, "{:>22}", c.ratio());
            } else {
                let _ = write!(s, "{:>22}", "-");
            }
        }
        let _ = writeln!(s);
    }
    let _ = write!(s, "{:<6}", "all");
    for total in totals {
        let _ = write!(s, "{:>22}", total.ratio());
    }
    let _ = writeln!(s);
    s.push_str("Raw monsters and monster_powers use placement data. Combat columns use combat candidates. Counts sum per act.\n");
    s.push_str("Objective events = direct + inferred bindings, each measured against all compiled objectives. Inferred includes substitute actions or placements.\n");
    if verbose {
        if names.contains(&"combat_monsters") {
            s.push_str("\nMonster counts are unique per act. Raw counts use all placements and the original first-slot plus name links.\n");
            s.push_str("Combat candidates use creature type, family, role and actor/appearance labels to omit civilians, allies, critters and environmental props.\n");
            s.push_str("Combat readiness requires stats, appearance and idle/move/attack/death clips. Basic attacks can use the actor's clips without a named skill.\n");
            s.push_str("Combat powers include all eight slots and name links, excluding AI and presentation actions. Unresolved powers and unsupported death triggers are gaps.\n");
        }
        for r in rows {
            let _ = writeln!(s, "\n== A{} areas", r.act);
            for (id, fam, kind, n) in &r.areas {
                let _ = writeln!(s, "  {id:<48} {fam:<36} {kind:<14} {n}");
            }
            for c in &r.categories {
                if !c.gaps.is_empty() {
                    let _ = writeln!(s, "  gaps[{}]: {}", c.name, c.gaps.join(", "));
                }
            }
        }
    }
    s
}

pub fn render_map_text(map: &MapCoverage, verbose: bool) -> String {
    let mut s = String::new();
    for (title, categories, note) in [
        (
            "Client records (all acts)".to_owned(),
            map.client.as_slice(),
            CLIENT_NOTE,
        ),
        (
            format!("Campaign graph ({} areas)", map.areas),
            map.campaign.as_slice(),
            GRAPH_NOTE,
        ),
    ] {
        let _ = writeln!(s, "{title}\n  {note}");
        for c in categories {
            let _ = writeln!(s, "  {:<20} {}", c.name, c.ratio());
            if verbose && !c.gaps.is_empty() {
                let _ = writeln!(s, "      examples outside count: {}", c.gaps.join(", "));
            }
        }
    }
    s
}

fn json_string(s: &mut String, value: &str) {
    s.push('"');
    for ch in value.chars() {
        match ch {
            '"' => s.push_str("\\\""),
            '\\' => s.push_str("\\\\"),
            '\n' => s.push_str("\\n"),
            '\r' => s.push_str("\\r"),
            '\t' => s.push_str("\\t"),
            '\0'..='\x1f' => {
                let _ = write!(s, "\\u{:04x}", ch as u32);
            }
            _ => s.push(ch),
        }
    }
    s.push('"');
}

fn category_fields(s: &mut String, categories: &[Category]) {
    for (i, c) in categories.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        json_string(s, c.name);
        let _ = write!(
            s,
            r#":{{"supported":{},"total":{},"gaps":["#,
            c.supported, c.total
        );
        for (j, gap) in c.gaps.iter().enumerate() {
            if j > 0 {
                s.push(',');
            }
            json_string(s, gap);
        }
        s.push_str("]}");
    }
}

fn acts_json(rows: &[ActCoverage]) -> String {
    let mut s = String::from(r#"{"acts":["#);
    for (i, r) in rows.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        let _ = write!(s, "{{\"act\":{},\"categories\":{{", r.act);
        category_fields(&mut s, &r.categories);
        s.push_str("}}");
    }
    s.push(']');
    s
}

pub fn render_json(rows: &[ActCoverage]) -> String {
    acts_json(rows) + "}"
}

pub fn render_report_json(rows: &[ActCoverage], map: &MapCoverage, economy: &[Category]) -> String {
    let mut s = acts_json(rows);
    s.push_str(r#","client":{"note":"#);
    json_string(&mut s, CLIENT_NOTE);
    s.push(',');
    category_fields(&mut s, &map.client);
    let _ = write!(s, r#"}},"campaign":{{"areas":{},"note":"#, map.areas);
    json_string(&mut s, GRAPH_NOTE);
    s.push(',');
    category_fields(&mut s, &map.campaign);
    s.push_str(r#"},"economy":{"#);
    category_fields(&mut s, economy);
    s.push_str(r#"},"loot_weights":"offline_policy"}"#);
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::powers::{PowerArchetype, PowerSpec};

    fn counts(c: &Category) -> (usize, usize) {
        (c.supported, c.total)
    }

    #[test]
    fn missing_toc_records_and_decorative_scenes_stay_separate() {
        let entry = |group: SnoGroup, sno_id| TocEntry {
            group: group as i32,
            sno_id,
            name: format!("entry{sno_id}"),
        };
        let [worlds, scenes, floors] = client_categories(
            vec![
                &entry(SnoGroup::Worlds, 1),
                &entry(SnoGroup::Worlds, 2),
                &entry(SnoGroup::Worlds, 6),
                &entry(SnoGroup::Worlds, 7),
            ],
            vec![
                &entry(SnoGroup::Scene, 3),
                &entry(SnoGroup::Scene, 4),
                &entry(SnoGroup::Scene, 5),
            ],
            |id| id == 1,
            |id| match id {
                1 => panic!("cached world read again"),
                2 => Err(opend3_formats::FormatError::Invalid("missing".into())),
                6 => {
                    let mut bytes = vec![0u8; 0x80];
                    bytes[..4].copy_from_slice(&opend3_formats::SNO_MAGIC.to_le_bytes());
                    bytes[4..8].copy_from_slice(&250u32.to_le_bytes());
                    bytes[0x10..0x14].copy_from_slice(&id.to_le_bytes());
                    Ok(bytes)
                }
                _ => Ok(vec![]),
            },
            |id| match id {
                3 => Some(true),
                4 => Some(false),
                _ => None,
            },
        );
        assert_eq!(counts(&worlds), (2, 4));
        assert_eq!(counts(&scenes), (2, 3));
        assert_eq!(counts(&floors), (1, 2));
        assert_eq!(worlds.gaps, ["2 entry2", "7 entry7"]);
        assert_eq!(scenes.gaps, ["5 entry5"]);
        assert_eq!(floors.gaps, ["4 entry4"]);
    }

    #[test]
    fn repeated_and_missing_references_survive_graph_counting() {
        use crate::model::{graph::AreaNode, AreaPlan, PlanTile, ThemeMatch};
        use opend3_formats::world_data::SceneRole;
        let node = |world_sno, scene_sno| AreaNode {
            act: 1,
            depth: 0,
            links: vec![],
            aliases: vec![],
            plan: AreaPlan {
                world_sno,
                level_area_sno: scene_sno,
                id: format!("area{scene_sno}"),
                title: String::new(),
                theme: ThemeMatch {
                    family: String::new(),
                    score: 1.,
                },
                kind: AreaLayoutKind::Single,
                is_safe: false,
                is_hub: false,
                tiles: vec![PlanTile {
                    scene_sno,
                    origin: [0.; 2],
                    exits: 0,
                    role: SceneRole::Normal,
                }],
            },
        };
        let graph = AreaGraph {
            nodes: vec![node(1, 3), node(1, 4), node(2, 3)],
        };
        let [worlds, scenes, distinct_worlds, distinct_scenes] =
            graph_categories(&graph, |id| id == 1, |id| id == 4);
        assert_eq!(counts(&worlds), (2, 3));
        assert_eq!(counts(&scenes), (1, 3));
        assert_eq!(counts(&distinct_worlds), (1, 2));
        assert_eq!(counts(&distinct_scenes), (1, 2));
        assert_eq!(worlds.gaps, ["area3 / world 2"]);
        assert_eq!(distinct_scenes.gaps, ["area3 / scene 3"]);
    }

    #[test]
    fn only_targeted_concrete_events_are_direct_or_inferred() {
        use opend3_sim::story::{Objective, ObjectiveKind, ObjectiveSet, Quest, Step};
        let obj = |id, kind, target: &str, approximation: &str| Objective {
            id,
            kind,
            target: target.into(),
            approximation: approximation.into(),
            needed: 1,
            optional: false,
            area: String::new(),
            conversation: -1,
            text: String::new(),
        };
        let objectives = vec![
            obj(1, ObjectiveKind::Talk, "speaker", ""),
            obj(2, ObjectiveKind::EnterArea, "area", "mapped"),
            obj(3, ObjectiveKind::Scripted, "script", "inferred"),
            obj(4, ObjectiveKind::Talk, "", ""),
        ];
        let story = Story {
            quests: vec![Quest {
                sno: 1,
                act: 1,
                id: "q".into(),
                title: String::new(),
                description: String::new(),
                first_step: 0,
                steps: vec![Step {
                    id: 0,
                    title: String::new(),
                    area: String::new(),
                    sets: vec![ObjectiveSet {
                        next_step: -1,
                        objectives,
                    }],
                }],
            }],
            ..Story::default()
        };
        let [events, direct, inferred] = objective_categories(&story);
        assert_eq!(counts(&events), (2, 4));
        assert_eq!(counts(&direct), (1, 4));
        assert_eq!(counts(&inferred), (1, 4));
        assert_eq!(events.gaps, ["q#0 / 3 scripted", "q#0 / 4 missing target"]);
        assert_eq!(direct.gaps[0], "q#0 / 2 mapped");
        assert!(inferred.gaps.is_empty());
    }

    #[test]
    fn synthetic_report_preserves_tags_escapes_gaps_and_handles_empty_counts() {
        let mut gap = Category::new("excluded_items");
        gap.add(false, || "a\"\\\n\t\r\0\u{1f}雪".into());
        let rows = [ActCoverage {
            act: 2,
            categories: vec![Category::new("monsters"), Category::new("combat_monsters")],
            ..Default::default()
        }];
        let map = MapCoverage {
            areas: 0,
            client: client_categories(vec![], vec![], |_| false, |_| unreachable!(), |_| None),
            campaign: graph_categories(&AreaGraph::default(), |_| false, |_| false),
        };
        let report = render_report_json(&rows, &map, &[gap]);
        println!("{report}");
        assert!(report.starts_with(r#"{"acts":[{"act":2,"categories":{"monsters":{"supported":0,"total":0,"gaps":[]},"combat_monsters":{"supported":0,"total":0,"gaps":[]}}}],"client":{"note":"#));
        assert!(report.contains(r#""campaign":{"areas":0,"note":"#));
        assert!(report.ends_with(r#""economy":{"excluded_items":{"supported":0,"total":1,"gaps":["a\"\\\n\t\r\u0000\u001f雪"]}},"loot_weights":"offline_policy"}"#));
        assert_eq!(render_json(&[]), r#"{"acts":[]}"#);
        let text = render_text(&rows, false) + &render_map_text(&map, false);
        assert_eq!(text.matches("n/a").count(), 11);
        assert!(!text.contains("100.0%"));
        assert!(text.contains("Decorative"));
    }

    #[test]
    fn successful_read_alone_does_not_cover_a_power() {
        let mut spec = PowerSpec {
            sno: 42,
            params: Default::default(),
            archetype: PowerArchetype::Projectile,
            range: 24.0,
            distance: 0.0,
            cooldown: 2.0,
            anim_tag: -1,
        };
        assert!(!power_supported(Err("missing".into())));
        assert!(!power_supported(Ok(None)));
        assert!(power_supported(Ok(Some(spec.clone()))));
        spec.archetype = PowerArchetype::OnDeath;
        assert!(!power_supported(Ok(Some(spec.clone()))));
        spec.params.damage = 1.;
        assert!(power_supported(Ok(Some(spec))));
    }
}
