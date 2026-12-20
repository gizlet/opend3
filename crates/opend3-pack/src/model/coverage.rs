//! `opend3 coverage` measures record decoding, plan resolution and compiled content
//! separately. None of these checks exercises a packed, running campaign.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use opend3_formats::casc::{CascArchive, TocEntry};
use opend3_formats::conversation::Conversation;
use opend3_formats::gamebalance::{
    gb_type, GameBalance, GameBalanceTable, EXPECTED_GAMEBALANCE_VERSION,
};
use opend3_formats::monster::Monster;
use opend3_formats::power::Power;
use opend3_formats::quest::Quest;
use opend3_formats::world_data::WorldRecord;
use opend3_formats::{read_i32, read_sno_header, FormatError, SerData, SnoGroup};
use opend3_sim::story::Story;

use super::{graph::AreaGraph, AreaLayoutKind, DataModel, SceneEntry};

mod areas;

const SAMPLE_LIMIT: usize = 12;

/// Identification and outcome only. A GBID can be absent or duplicated, so an
/// item is identified by its source SNO and physical slot, never by GBID alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Record {
    sno: i32,
    slot: Option<usize>,
    gbid: Option<i32>,
    reason: Option<&'static str>,
}

#[derive(Clone, Debug, Default)]
pub struct Category {
    pub name: &'static str,
    pub total: usize,
    pub supported: usize,
    /// Client counters retain samples. The other counters retain every gap,
    /// since the economy is also built outside the coverage command.
    pub gaps: Vec<String>,
    records: Option<Vec<Record>>,
}

impl Category {
    pub fn new(name: &'static str) -> Self {
        Self {
            name,
            ..Default::default()
        }
    }

    fn client(name: &'static str, detailed: bool) -> Self {
        Self {
            records: detailed.then(Vec::new),
            ..Self::new(name)
        }
    }

    pub fn add(&mut self, ok: bool, label: impl FnOnce() -> String) {
        self.total += 1;
        self.supported += usize::from(ok);
        if !ok {
            self.gaps.push(label());
        }
    }

    fn add_sno(&mut self, sno: i32, reason: Option<&'static str>, label: impl FnOnce() -> String) {
        self.total += 1;
        self.supported += usize::from(reason.is_none());
        if let Some(records) = &mut self.records {
            records.push(Record {
                sno,
                slot: None,
                gbid: None,
                reason,
            });
        } else if reason.is_some() {
            self.sample_gap(label);
        }
    }

    fn sample_gap(&mut self, label: impl FnOnce() -> String) {
        if self.gaps.len() < SAMPLE_LIMIT {
            self.gaps.push(label());
        }
    }

    pub fn examples(&self) -> &[String] {
        &self.gaps[..self.gaps.len().min(SAMPLE_LIMIT)]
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

const CLIENT_NOTE: &str = concat!(
    "Decodes use all TOC entries. Floor candidates use decoded scenes with an appearance reference, ",
    "width >= 16 and >= 64 walkable squares. Decorative scenes may be ineligible. ",
    "Capability checks use the full groups for linked playable actors, monster power components, ",
    "reachable quest chains and conversations with text. Item rows count all declared slots, ",
    "including unnamed, duplicate and excluded rows. Each emitted equipment or gem ID counts once. ",
    "If GameBalance sources fail, row totals cover only known declarations. ",
    "These client checks do not verify gameplay or server data."
);
const GRAPH_NOTE: &str = "Selected graph after area merging. References count each node and planned tile (including stitching pools) resolved in the model. These checks do not verify playability.";

/// Evidence about potential economy sources, separate from supported row counts.
/// A payload's presence alone cannot establish that it contains drop weights.
#[derive(Default, Debug)]
pub struct LootSources {
    toc_entries: usize,
    treasure_classes: usize,
    inventory_tables: usize,
    empty_inventory_tables: usize,
    other_balance_tables: usize,
    required_rows: usize,
    required_nonempty: usize,
    salvage_rows: usize,
    salvage_refs: usize,
    salvage_toc_matches: usize,
    salvage_item_matches: usize,
    salvage_ids: std::collections::BTreeMap<i32, usize>,
    item_ids: BTreeSet<i32>,
}

impl LootSources {
    fn level_data(&mut self, name: &str, table: &GameBalanceTable) {
        match table {
            GameBalanceTable::Items(items) => self.item_ids.extend(items.iter().map(|i| i.hash)),
            GameBalanceTable::ItemLevels(rows)
                if name.eq_ignore_ascii_case("ItemRequiredLevels") =>
            {
                self.required_rows += rows.len();
                self.required_nonempty += rows
                    .iter()
                    .flat_map(|r| r.references)
                    .filter(|&id| id != -1)
                    .count();
            }
            GameBalanceTable::ItemLevels(rows)
                if name.eq_ignore_ascii_case("ItemSalvageLevels") =>
            {
                self.salvage_rows += rows.len();
                for id in rows
                    .iter()
                    .flat_map(|r| r.references)
                    .filter(|&id| id != -1)
                {
                    self.salvage_refs += 1;
                    *self.salvage_ids.entry(id).or_default() += 1;
                }
            }
            _ => {}
        }
    }

    fn finish_levels(&mut self, in_toc: impl Fn(i32) -> bool) {
        self.salvage_toc_matches = self
            .salvage_ids
            .iter()
            .filter(|(id, _)| in_toc(**id))
            .map(|(_, n)| *n)
            .sum();
        self.salvage_item_matches = self
            .salvage_ids
            .iter()
            .filter(|(id, _)| self.item_ids.contains(id))
            .map(|(_, n)| *n)
            .sum();
        self.item_ids.clear();
    }

    fn observe(&mut self, table: &GameBalance, bytes: &[u8]) {
        self.other_balance_tables +=
            usize::from(matches!(table.table, GameBalanceTable::Other { .. }));
        if table.gb_type != gb_type::INVENTORY {
            return;
        }
        self.inventory_tables += 1;
        // v2469 has a 16-byte SNO header and 568 fixed bytes. Only report an
        // empty table if no payload follows and all 34 SerData sizes are zero.
        if table.version == EXPECTED_GAMEBALANCE_VERSION
            && bytes.len() == 0x248
            && (0x28..0x248)
                .step_by(16)
                .all(|pos| SerData::read(bytes, pos).is_ok_and(|s| s.size == 0))
        {
            self.empty_inventory_tables += 1;
        }
    }
}

pub struct MapCoverage {
    pub client: Vec<Category>,
    pub loot_sources: LootSources,
    pub areas: usize,
    pub campaign: [Category; 4],
    detailed: bool,
}

/// SceneIndex keeps every successful Scene parse. Worlds outside the act and
/// portal index need a separate decode, which must not populate the packer's model.
pub fn map_coverage(
    arc: &CascArchive,
    model: &DataModel,
    graph: &AreaGraph,
    detailed: bool,
) -> MapCoverage {
    let client = client_categories(
        detailed,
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
        detailed,
        client: client.into(),
        loot_sources: LootSources {
            toc_entries: arc.summary().toc_entries,
            treasure_classes: arc.all_in_group(SnoGroup::TreasureClass as i32).len(),
            ..Default::default()
        },
        areas: graph.nodes.len(),
        campaign,
    }
}

fn client_categories(
    detailed: bool,
    mut worlds: Vec<&TocEntry>,
    mut scenes: Vec<&TocEntry>,
    cached_world: impl Fn(i32) -> bool,
    read_world: impl Fn(i32) -> opend3_formats::Result<Vec<u8>>,
    scene_floor: impl Fn(i32) -> Option<bool>,
) -> [Category; 3] {
    let mut world = Category::client("worlds_decoded", detailed);
    let mut scene = Category::client("scenes_decoded", detailed);
    let mut floor = Category::client("floor_candidates", detailed);
    if detailed {
        // The archive's name sort can leave equal names in hash map order.
        worlds.sort_unstable_by_key(|e| e.sno_id);
        scenes.sort_unstable_by_key(|e| e.sno_id);
    }
    for e in worlds {
        let reason = if cached_world(e.sno_id) {
            None
        } else {
            match read_world(e.sno_id) {
                Err(_) => Some("read_failed"),
                Ok(bytes) => WorldRecord::parse(&bytes).err().map(|_| "parse_failed"),
            }
        };
        world.add_sno(e.sno_id, reason, || format!("{} {}", e.sno_id, e.name));
    }
    for e in scenes {
        let candidate = scene_floor(e.sno_id);
        let label = || format!("{} {}", e.sno_id, e.name);
        scene.add_sno(
            e.sno_id,
            candidate.is_none().then_some("decode_failed"),
            label,
        );
        if let Some(eligible) = candidate {
            floor.add_sno(e.sno_id, (!eligible).then_some("ineligible"), label);
        }
    }
    [world, scene, floor]
}

/// Drop each payload after parsing. Keep one small result per TOC entry,
/// including failures, so capability uses the same denominator.
fn decode_records<'a, T>(
    detailed: bool,
    name: &'static str,
    mut entries: Vec<&'a TocEntry>,
    read: impl Fn(i32) -> opend3_formats::Result<Vec<u8>>,
    parse: impl Fn(&TocEntry, &[u8]) -> opend3_formats::Result<T>,
) -> (Category, Vec<(&'a TocEntry, Option<T>)>) {
    entries.sort_unstable_by_key(|e| e.sno_id);
    let mut decoded = Category::client(name, detailed);
    let mut records = Vec::with_capacity(entries.len());
    for e in entries {
        let result = read(e.sno_id)
            .map_err(|err| ("read", "read_failed", err))
            .and_then(|buf| parse(e, &buf).map_err(|err| ("parse", "parse_failed", err)));
        let value = match result {
            Ok(value) => {
                decoded.add_sno(e.sno_id, None, String::new);
                Some(value)
            }
            Err((stage, reason, err)) => {
                decoded.add_sno(e.sno_id, Some(reason), || {
                    format!("{} {} ({stage}: {err})", e.sno_id, e.name)
                });
                None
            }
        };
        records.push((e, value));
    }
    (decoded, records)
}

fn capability<T>(
    detailed: bool,
    name: &'static str,
    records: Vec<(&TocEntry, Option<T>)>,
    (reason, gap): (&'static str, &'static str),
    check: impl Fn(&TocEntry, T) -> bool,
) -> Category {
    let mut c = Category::client(name, detailed);
    for (e, parsed) in records {
        let result = parsed.map(|value| check(e, value));
        let failure = match result {
            None => Some("decode_failed"),
            Some(false) => Some(reason),
            Some(true) => None,
        };
        c.add_sno(e.sno_id, failure, || {
            let reason = if result.is_none() {
                "decode failed"
            } else {
                gap
            };
            format!("{} {} ({reason})", e.sno_id, e.name)
        });
    }
    c
}

fn decode_power(e: &TocEntry, buf: &[u8]) -> opend3_formats::Result<bool> {
    let p = Power::parse(buf)?;
    let component = super::powers::classify_power(&e.name, &p);
    Ok(power_supported(Ok(component)))
}

fn has_chain(arc: &CascArchive, id: i32) -> bool {
    super::quests::decode(arc, id).is_some_and(|p| !p.chain().is_empty())
}

fn has_text(arc: &CascArchive, id: i32) -> bool {
    super::quests::decode_conversation(arc, id)
        .is_some_and(|p| p.lines.iter().any(|l| !l.texts.is_empty()))
}

/// Full client scope even with --act. Keep placement, story and economy
/// denominators independent of these record-level capability checks.
pub fn add_client_records(
    map: &mut MapCoverage,
    arc: &CascArchive,
    model: &DataModel,
    eco: &super::items::Economy,
) {
    use super::actors;
    let detailed = map.detailed;
    let read = |id| arc.read_sno(id);
    let (monsters, links) = decode_records(
        detailed,
        "monsters_decoded",
        arc.all_in_group(SnoGroup::Monster as i32),
        read,
        |_, buf| Monster::parse(buf).map(|m| m.actor_sno),
    );
    // Resolve animation sets in one batch. A shared actor pointing back to a
    // different monster must not confer its stats on this record.
    let actors = links
        .iter()
        .filter_map(|(_, id)| *id)
        .filter(|&id| model.group_of(id) == Some(SnoGroup::Actor as i32))
        .collect();
    let playable: BTreeSet<_> = actors::monster_infos(arc, model, &actors)
        .into_iter()
        .filter(|m| m.playable() && m.stats.as_ref().is_some_and(|s| s.sno_id == m.monster_sno))
        .map(|m| (m.actor_sno, m.monster_sno))
        .collect();
    let linked = capability(
        detailed,
        "monsters_playable",
        links,
        ("no_matching_playable_actor", "no matching playable actor"),
        |e, actor| playable.contains(&(actor, e.sno_id)),
    );
    let (powers, specs) = decode_records(
        detailed,
        "powers_decoded",
        arc.all_in_group(SnoGroup::Power as i32),
        read,
        decode_power,
    );
    let components = capability(
        detailed,
        "power_components",
        specs,
        (
            "no_supported_monster_component",
            "no supported monster component",
        ),
        |_, supported| supported,
    );
    let (quests, plans) = decode_records(
        detailed,
        "quests_decoded",
        arc.all_in_group(SnoGroup::Quest as i32),
        read,
        |e, buf| {
            let quest = Quest::parse(buf)?;
            Ok(super::quests::decode_quest_data(arc, e.sno_id, buf, quest)
                .is_some_and(|p| !p.chain().is_empty()))
        },
    );
    let chains = capability(
        detailed,
        "quest_chains",
        plans,
        ("no_reachable_step", "no reachable step"),
        |_, reachable| reachable,
    );
    let (ranges, _) = decode_records(
        detailed,
        "quest_ranges_decoded",
        arc.all_in_group(SnoGroup::QuestRange as i32),
        read,
        |_, buf| opend3_formats::quest::QuestRange::parse(buf).map(|_| ()),
    );
    let (conversations, dialogue) = decode_records(
        detailed,
        "conversations_decoded",
        arc.all_in_group(SnoGroup::Conversation as i32),
        read,
        |e, buf| {
            Conversation::parse(buf)?;
            Ok(super::quests::decode_conversation_data(arc, e.sno_id, buf)
                .is_some_and(|p| p.lines.iter().any(|line| !line.texts.is_empty())))
        },
    );
    let localized = capability(
        detailed,
        "conversations_text",
        dialogue,
        ("no_localized_line", "no localized line"),
        |_, localized| localized,
    );
    map.client
        .extend([monsters, powers, quests, conversations, ranges]);
    let emitted = eco
        .items
        .iter()
        .filter(|i| i.usable)
        .map(|i| i.id.as_str())
        .chain(eco.gems.iter().map(|g| g.id.as_str()))
        .collect();
    let [sources, rows, used] = item_categories(
        detailed,
        arc.all_in_group(SnoGroup::GameBalance as i32),
        |id| arc.read_sno_base(id),
        emitted,
        &mut map.loot_sources,
    );
    map.loot_sources
        .finish_levels(|id| arc.toc_entry(id).is_some());
    map.client
        .extend([sources, rows, linked, components, chains, localized, used]);
}

// GameBalance::parse omits unnamed slots and incomplete tails. Use the v2469
// Items SerData declaration for the denominator, the parser for every row.
const ITEM_STRIDE: usize = 1408;

fn item_categories(
    detailed: bool,
    mut entries: Vec<&TocEntry>,
    read: impl Fn(i32) -> opend3_formats::Result<Vec<u8>>,
    mut emitted: BTreeSet<&str>,
    inventory: &mut LootSources,
) -> [Category; 3] {
    let mut sources = Category::client("gamebalance_sources", detailed);
    let mut rows = Category::client("item_rows_decoded", detailed);
    let mut used = Category::client("item_rows_emitted", detailed);
    let mut seen = BTreeSet::new();
    entries.sort_unstable_by_key(|e| e.sno_id);
    for e in entries {
        let label = |reason: &str| format!("{} {} ({reason})", e.sno_id, e.name);
        let mut declared = 0;
        let mut failure = "read_failed";
        let result = read(e.sno_id).and_then(|buf| {
            failure = "parse_failed";
            let (version, _) = read_sno_header(&buf)?;
            let mut data = &[][..];
            if read_i32(&buf, 0x1c)? == gb_type::ITEMS {
                if version != EXPECTED_GAMEBALANCE_VERSION {
                    failure = "unsupported_version";
                    return Err(FormatError::Unsupported(format!("Items version {version}")));
                }
                let slot = SerData::read(&buf, 0x38)?;
                declared = (slot.size as usize).div_ceil(ITEM_STRIDE);
                data = slot.slice(&buf)?;
            }
            let table = GameBalance::parse(&buf)?;
            inventory.observe(&table, &buf);
            inventory.level_data(&e.name, &table.table);
            let GameBalanceTable::Items(items) = table.table else {
                return Ok(0);
            };
            let excluded_table = detailed && super::items::is_junk(&e.name);
            let mut parsed = items.iter();
            for (slot, chunk) in data.chunks(ITEM_STRIDE).enumerate() {
                // The parser skips exactly the empty fixed strings and partial
                // tails. Keep their physical positions in both record lists.
                let mut record = Record {
                    sno: e.sno_id,
                    slot: Some(slot),
                    gbid: None,
                    reason: None,
                };
                let mut emission = None;
                if chunk.len() != ITEM_STRIDE {
                    record.reason = Some("partial_slot");
                } else if chunk[0] == 0 {
                    record.reason = Some("unnamed_slot");
                } else {
                    let item = parsed
                        .next()
                        .expect("one parsed item per complete named slot");
                    record.gbid = Some(item.hash);
                    // A test table can contain a copy of an emitted production
                    // row. Attribute the one success to the production slot.
                    let duplicate = detailed && !excluded_table && !seen.insert(item.hash);
                    if !excluded_table && emitted.remove(item.name.as_str()) {
                        used.supported += 1;
                    } else if !detailed {
                        used.sample_gap(|| {
                            label(&format!("{} not emitted or duplicate", item.name))
                        });
                    } else {
                        emission = Some(if excluded_table {
                            "excluded_table"
                        } else if super::items::is_junk(&item.name) {
                            "excluded_item"
                        } else if duplicate {
                            "duplicate_gbid"
                        } else {
                            "not_emitted"
                        });
                    }
                }
                if let (Some(decoded), Some(emitted)) = (&mut rows.records, &mut used.records) {
                    decoded.push(record);
                    record.reason = record.reason.or(emission);
                    emitted.push(record);
                }
            }
            debug_assert!(parsed.next().is_none());
            Ok(items.len())
        });
        let decoded = match result {
            Ok(n) => {
                sources.add_sno(e.sno_id, None, String::new);
                n
            }
            Err(err) => {
                sources.add_sno(e.sno_id, Some(failure), || label(&err.to_string()));
                // A bad table can still have a known declaration. Never infer
                // a row count for an unreadable or unsupported declaration.
                for category in [&mut rows, &mut used] {
                    if let Some(records) = &mut category.records {
                        records.extend((0..declared).map(|slot| Record {
                            sno: e.sno_id,
                            slot: Some(slot),
                            gbid: None,
                            reason: Some("source_failed"),
                        }));
                    }
                }
                0
            }
        };
        rows.total += declared;
        rows.supported += decoded;
        used.total += declared;
        if !detailed && decoded < declared {
            let missing = declared - decoded;
            let gap = || label(&format!("{missing} undecoded slots of {declared}"));
            for category in [&mut rows, &mut used] {
                category.sample_gap(gap);
            }
        }
    }
    [sources, rows, used]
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

/// Include all original unassigned objective rows, including alternate
/// start destinations. Count each row once and report missed paths separately
/// from the regular objective graph. An emitted alternative need not run on
/// the default campaign route.
pub fn entry_categories(arc: &CascArchive, source_quests: &[i32], story: &Story) -> [Category; 3] {
    use super::quests::{decode, objective_type as ot};
    use opend3_sim::story::{ObjectiveKind, ENTRY_STEP};
    let mut starts = Category::new("quest_starts");
    let mut entries = Category::new("entry_conditions");
    let mut conversations = Category::new("entry_dialogues");
    for &sno in source_quests {
        let q = story.quests.iter().find(|q| q.sno == sno);
        let gate = q
            .filter(|q| q.first_step == ENTRY_STEP)
            .and_then(|q| q.step(ENTRY_STEP));
        let id = q.map_or_else(|| sno.to_string(), |q| q.id.clone());
        starts.add(gate.is_some(), || id.clone());
        let Some(plan) = decode(arc, sno) else {
            continue;
        };
        for set in &plan.entries {
            for source in &set.objectives {
                let obj = gate
                    .into_iter()
                    .flat_map(|s| &s.sets)
                    .filter(|s| s.next_step == set.next_step)
                    .flat_map(|s| &s.objectives)
                    .find(|o| o.id == source.id && o.kind.is_concrete() && !o.target.is_empty());
                let label = || {
                    format!(
                        "{} / {} -> {} (type {})",
                        id, source.id, set.next_step, source.kind
                    )
                };
                entries.add(obj.is_some(), label);
                if source.kind == ot::CONVERSATION {
                    conversations.add(
                        obj.is_some_and(|o| {
                            o.kind == ObjectiveKind::Talk
                                && o.conversation == source.sno1
                                && story
                                    .conversation(o.conversation)
                                    .is_some_and(|c| !c.lines.is_empty())
                        }),
                        label,
                    );
                }
            }
        }
    }
    [starts, entries, conversations]
}

#[derive(Clone, Debug, Default)]
pub struct ActCoverage {
    trace: Vec<areas::Candidate>,
    pub act: u8,
    pub categories: Vec<Category>,
    /// `(area id, theme, layout, tiles)` for every resolved area.
    pub areas: Vec<(String, String, String, usize)>,
    /// Unique placed combat candidates (actor SNO, combat readiness), before profile limits.
    pub combat_candidates: Vec<(i32, bool)>,
}

impl ActCoverage {
    pub fn rk3326_selected(&self, content: &super::content::WorldContent) -> Category {
        self.roster(content, false)
    }

    pub fn rk3326_catalog(&self, content: &super::content::WorldContent) -> Category {
        self.roster(content, true)
    }

    fn roster(&self, content: &super::content::WorldContent, conditional: bool) -> Category {
        let selected: BTreeSet<_> = content
            .monsters
            .iter()
            .filter(|m| conditional || !content.conditional.contains(&m.info.actor_sno))
            .chain(content.bosses.iter().map(|b| &b.monster))
            .map(|m| m.info.actor_sno)
            .collect();
        let mut c = Category::new(if conditional {
            "rk3326_catalog"
        } else {
            "rk3326_selected"
        });
        for &(id, ready) in &self.combat_candidates {
            c.add(ready && selected.contains(&id), || {
                let reason = if !ready {
                    "not combat ready"
                } else if content.conditional.contains(&id) {
                    "explicit encounters only"
                } else {
                    "not selected"
                };
                format!("actor {id} ({reason})")
            });
        }
        c
    }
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
fn monster_categories(
    arc: &CascArchive,
    model: &DataModel,
    act: u8,
    candidates: &mut Vec<(i32, bool)>,
) -> [Category; 4] {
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
            let ready = content::combat_ready(&m);
            candidates.push((m.actor_sno, ready));
            combat.add(ready, || m.name.clone());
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
        let ok = has_chain(arc, q);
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
        let ok = has_text(arc, conv);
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
    out.categories.extend(monster_categories(
        arc,
        model,
        act_number,
        &mut out.combat_candidates,
    ));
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
    s.push_str("Objective events = direct + inferred bindings, measured against all compiled objectives including entry gates. Entry conditions count all source alternatives, including noncanonical resume paths. Inferred includes substitute actions or placements.\n");
    if names.contains(&"rk3326_selected") {
        s.push_str("rk3326_selected includes the normal pools, named quest targets and bosses. rk3326_catalog also includes conditional actors reachable by explicit encounter ID. Both use all placed combat candidates. Neither verifies activation or inspects a saved pack.\n");
    }
    if verbose {
        if names.contains(&"combat_monsters") {
            s.push_str("\nMonster counts are unique per act. Raw counts use all placements and the original first-slot plus name links.\n");
            s.push_str("Combat candidates use creature type, family, role and actor/appearance labels to omit civilians, allies, critters and environmental props.\n");
            s.push_str("Combat readiness requires stats, appearance and idle/move/attack/death clips. Stationary melee instead requires a verified stationary role and distinct idle, strike and death clips. Basic attacks can use the actor's clips without a named skill.\n");
            s.push_str("Combat powers include all eight slots and name links, excluding AI and presentation actions. Unresolved powers and unsupported death triggers are gaps.\n");
        }
        for r in rows {
            let _ = writeln!(s, "\n== A{} areas", r.act);
            for (id, fam, kind, n) in &r.areas {
                let _ = writeln!(s, "  {id:<48} {fam:<36} {kind:<14} {n}");
            }
            for c in &r.categories {
                if !c.gaps.is_empty() {
                    let _ = writeln!(s, "  gaps[{}]: {}", c.name, c.examples().join(", "));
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
                let _ = writeln!(
                    s,
                    "      examples outside count: {}",
                    c.examples().join(", ")
                );
            }
        }
    }
    let src = &map.loot_sources;
    let _ = writeln!(s, "Loot sources across {} TOC entries: {} TreasureClass entries, {} Inventory tables ({} empty), {} GameBalance tables without a typed decoder. Drop and vendor weights use the offline policy.", src.toc_entries, src.treasure_classes, src.inventory_tables, src.empty_inventory_tables, src.other_balance_tables);
    let _ = writeln!(s,"ItemRequiredLevels contains {} rows with {} populated cells. ItemSalvageLevels contains {} rows with {} references, {} TOC and {} item ID matches. Material links alone do not establish quantities granted. Salvage yields use the offline policy.",src.required_rows,src.required_nonempty,src.salvage_rows,src.salvage_refs,src.salvage_toc_matches,src.salvage_item_matches);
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

/// The full gap list and the records come from the same outcomes. Neither
/// includes client labels, parser error text, localized strings or payloads.
fn client_records_json(s: &mut String, records: &[Record]) {
    for (i, (r, reason)) in records
        .iter()
        .filter_map(|r| Some((r, r.reason?)))
        .enumerate()
    {
        if i > 0 {
            s.push(',');
        }
        let _ = write!(s, "\"{}", r.sno);
        if let Some(slot) = r.slot {
            let _ = write!(s, " slot {slot}");
        }
        let _ = write!(s, " ({reason})\"");
    }
    s.push_str(r#"],"records":["#);
    for (i, r) in records.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        let _ = write!(s, r#"{{"sno":{}"#, r.sno);
        if let Some(slot) = r.slot {
            let _ = write!(s, r#","slot":{slot}"#);
        }
        if let Some(gbid) = r.gbid {
            let _ = write!(s, r#","gbid":{gbid}"#);
        }
        let _ = write!(s, r#","supported":{}"#, r.reason.is_none());
        if let Some(reason) = r.reason {
            s.push_str(r#","reason":"#);
            json_string(s, reason);
        }
        s.push('}');
    }
}

fn category_fields(s: &mut String, categories: &[Category], detailed: bool) {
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
        if let Some(records) = &c.records {
            debug_assert_eq!(records.len(), c.total);
            debug_assert_eq!(
                records.iter().filter(|r| r.reason.is_none()).count(),
                c.supported
            );
            client_records_json(s, records);
        } else {
            let gaps = if detailed { &c.gaps } else { c.examples() };
            for (j, gap) in gaps.iter().enumerate() {
                if j > 0 {
                    s.push(',');
                }
                json_string(s, gap);
            }
        }
        s.push_str("]}");
    }
}

fn acts_json(rows: &[ActCoverage], detailed: bool) -> String {
    let mut s = String::from(r#"{"acts":["#);
    for (i, r) in rows.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        let _ = write!(s, "{{\"act\":{},\"categories\":{{", r.act);
        category_fields(&mut s, &r.categories, detailed);
        s.push('}');
        if detailed {
            r.write_areas(&mut s);
        }
        s.push('}');
    }
    s.push(']');
    s
}

pub fn render_json(rows: &[ActCoverage]) -> String {
    acts_json(rows, false) + "}"
}

pub fn render_report_json(rows: &[ActCoverage], map: &MapCoverage, economy: &[Category]) -> String {
    let mut s = acts_json(rows, map.detailed);
    s.push_str(r#","client":{"note":"#);
    json_string(&mut s, CLIENT_NOTE);
    s.push(',');
    category_fields(&mut s, &map.client, map.detailed);
    let _ = write!(s, r#"}},"campaign":{{"areas":{},"note":"#, map.areas);
    json_string(&mut s, GRAPH_NOTE);
    s.push(',');
    category_fields(&mut s, &map.campaign, map.detailed);
    let src = &map.loot_sources;
    let _ = write!(
        s,
        r#"}},"loot_sources":{{"toc_entries":{},"treasure_class_entries":{},"inventory_tables":{},"empty_inventory_tables":{},"untyped_balance_tables":{},"vendor_weights":"offline_policy","salvage_yields":"offline_policy","required_level_rows":{},"required_nonempty_cells":{},"salvage_level_rows":{},"salvage_references":{},"salvage_toc_matches":{},"salvage_item_matches":{}}},"economy":{{"#,
        src.toc_entries,
        src.treasure_classes,
        src.inventory_tables,
        src.empty_inventory_tables,
        src.other_balance_tables,
        src.required_rows,
        src.required_nonempty,
        src.salvage_rows,
        src.salvage_refs,
        src.salvage_toc_matches,
        src.salvage_item_matches
    );
    category_fields(&mut s, economy, map.detailed);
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
        let [worlds, scenes, floors] = client_categories(
            false,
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

    fn entry(group: SnoGroup, sno_id: i32) -> TocEntry {
        TocEntry {
            group: group as i32,
            sno_id,
            name: format!("entry{sno_id}"),
        }
    }

    fn record(id: i32, version: u32, size: usize) -> Vec<u8> {
        let mut bytes = vec![0u8; size];
        bytes[..4].copy_from_slice(&opend3_formats::SNO_MAGIC.to_le_bytes());
        bytes[4..8].copy_from_slice(&version.to_le_bytes());
        bytes[0x10..0x14].copy_from_slice(&id.to_le_bytes());
        bytes
    }

    #[test]
    fn raw_records_keep_read_and_parse_failures_and_unclassified_powers() {
        let mut entries: Vec<_> = (1..=16)
            .rev()
            .map(|id| entry(SnoGroup::Power, id))
            .collect();
        entries[0].name = "Synthetic_Projectile".into();
        let (decoded, records) = decode_records(
            false,
            "powers_decoded",
            entries.iter().collect(),
            |id| match id {
                1 => Err(FormatError::NotFound("absent".into())),
                15 | 16 => Ok(record(
                    id,
                    opend3_formats::power::EXPECTED_POWER_VERSION,
                    0x120,
                )),
                _ => Ok(record(
                    id,
                    opend3_formats::power::EXPECTED_POWER_VERSION,
                    0x20,
                )),
            },
            decode_power,
        );
        let components = capability(
            false,
            "power_components",
            records,
            ("no_component", "no component"),
            |_, ok| ok,
        );
        assert_eq!(counts(&decoded), (2, 16));
        assert_eq!(counts(&components), (1, 16));
        assert_eq!(decoded.gaps.len(), 12);
        assert!(decoded.gaps[0].starts_with("1 entry1 (read: not found: absent"));
        assert!(decoded.gaps[1].starts_with("2 entry2 (parse: invalid format: Power SNO too short"));
        assert!(decoded.gaps[11].starts_with("12 entry12 "));
        let map = MapCoverage {
            detailed: false,
            client: vec![decoded, components],
            areas: 0,
            campaign: graph_categories(&AreaGraph::default(), |_| false, |_| false),
            loot_sources: LootSources::default(),
        };
        let json = render_report_json(&[], &map, &[]);
        assert!(json.contains(r#""powers_decoded":{"supported":2,"total":16"#));
        assert!(json.contains(r#""power_components":{"supported":1,"total":16"#));
        assert!(render_map_text(&map, true).contains("read: not found: absent"));
        assert!(!render_map_text(&map, false).contains("read: not found: absent"));
    }

    #[test]
    fn verbose_json_orders_all_outcomes_and_removes_the_gap_limit_only_on_request() {
        let report = |detailed, reverse| {
            let mut entries: Vec<_> = (1..=16).map(|id| entry(SnoGroup::Power, id)).collect();
            if reverse {
                entries.reverse();
            }
            let reads = std::cell::Cell::new(0);
            let (decoded, records) = decode_records(
                detailed,
                "powers_decoded",
                entries.iter().collect(),
                |id| {
                    reads.set(reads.get() + 1);
                    if id == 1 {
                        Err(FormatError::NotFound("private path".into()))
                    } else {
                        Ok(vec![])
                    }
                },
                |e, _| {
                    if e.sno_id < 15 {
                        Err(FormatError::Invalid("private contents".into()))
                    } else {
                        Ok(e.sno_id == 16)
                    }
                },
            );
            let components = capability(
                detailed,
                "power_components",
                records,
                ("no_component", "no component"),
                |_, supported| supported,
            );
            assert_eq!(reads.get(), 16);
            assert_eq!(counts(&decoded), (2, 16));
            assert_eq!(counts(&components), (1, 16));
            let mut client = client_categories(
                detailed,
                entries.iter().collect(),
                entries.iter().collect(),
                |_| true,
                |_| unreachable!(),
                |id| match id {
                    1 => None,
                    2 => Some(false),
                    _ => Some(true),
                },
            )
            .to_vec();
            client.extend([
                decoded,
                components,
                Category::client("quest_ranges_decoded", detailed),
            ]);
            let gaps = |name| {
                let mut c = Category::new(name);
                for id in 1..=16 {
                    c.add(false, || format!("{name} #{id}"));
                }
                c
            };
            let mut campaign = graph_categories(&AreaGraph::default(), |_| false, |_| false);
            campaign[0] = gaps("world_refs");
            let map = MapCoverage {
                detailed,
                client,
                areas: 0,
                campaign,
                loot_sources: LootSources::default(),
            };
            let rows = [ActCoverage {
                act: 2,
                categories: vec![gaps("combat_powers")],
                ..Default::default()
            }];
            assert!(!render_text(&rows, true).contains("combat_powers #13"));
            render_report_json(&rows, &map, &[gaps("excluded_items")])
        };
        let concise = report(false, true);
        let verbose = report(true, true);
        assert_eq!(verbose, report(true, false));
        assert!(!concise.contains(r#""records""#));
        for name in ["excluded_items", "combat_powers", "world_refs"] {
            assert!(concise.contains(&format!("{name} #12")));
            assert!(!concise.contains(&format!("{name} #13")));
            assert!(verbose.contains(&format!("{name} #16")));
        }
        assert!(!verbose.contains("private"));
        assert!(!verbose.contains("entry16"));
        assert!(verbose.contains(r#""records":[{"sno":1,"supported":false,"reason":"read_failed"},{"sno":2,"supported":false,"reason":"parse_failed"}"#));
        assert!(verbose.contains(r#""15 (no_component)""#));
        assert!(verbose.contains(
            r#"{"sno":15,"supported":false,"reason":"no_component"},{"sno":16,"supported":true}"#
        ));
        assert!(verbose.contains(r#""floor_candidates":{"supported":14,"total":15,"gaps":["2 (ineligible)"],"records":[{"sno":2,"#));
        assert!(verbose.contains(
            r#""quest_ranges_decoded":{"supported":0,"total":0,"gaps":[],"records":[]}"#
        ));
        println!("{verbose}");
    }

    #[test]
    fn salvage_reference_counts_follow_the_named_table_and_preserve_multiplicity() {
        use opend3_formats::gamebalance::ItemLevelRow;
        let mut src = LootSources::default();
        let rows = GameBalanceTable::ItemLevels(vec![ItemLevelRow {
            level: 1,
            references: [-1, 101, 101, -88],
        }]);
        src.level_data("ItemRequiredLevels", &rows);
        src.level_data("ItemSalvageLevels", &rows);
        src.level_data("Unknown", &rows);
        src.item_ids.insert(-88);
        src.finish_levels(|id| id == 101);
        assert_eq!((src.required_rows, src.required_nonempty), (1, 3));
        assert_eq!(
            (
                src.salvage_rows,
                src.salvage_refs,
                src.salvage_toc_matches,
                src.salvage_item_matches
            ),
            (1, 3, 2, 1)
        );
    }

    #[test]
    fn empty_inventory_requires_a_known_header_and_no_declared_payload() {
        let mut sources = LootSources::default();
        for (version, size, declared) in [
            (EXPECTED_GAMEBALANCE_VERSION, 0x248, 0u32),
            (EXPECTED_GAMEBALANCE_VERSION, 0x248, 4),
            (EXPECTED_GAMEBALANCE_VERSION, 0x24c, 0),
            (EXPECTED_GAMEBALANCE_VERSION, 0x240, 0),
            (0, 0x248, 0),
        ] {
            let mut buf = record(1, version, size);
            buf[0x1c..0x20].copy_from_slice(&gb_type::INVENTORY.to_le_bytes());
            buf[0x9c..0xa0].copy_from_slice(&declared.to_le_bytes());
            sources.observe(&GameBalance::parse(&buf).unwrap(), &buf);
        }
        assert_eq!(
            (sources.inventory_tables, sources.empty_inventory_tables),
            (5, 1)
        );
        assert_eq!(sources.other_balance_tables, 5);
    }

    #[test]
    fn item_counts_include_duplicates_blank_slots_partial_rows_and_failed_sources() {
        let entries: Vec<_> = (1..=4)
            .rev()
            .map(|id| entry(SnoGroup::GameBalance, id))
            .collect();
        let [sources, rows, used] = item_categories(
            false,
            entries.iter().collect(),
            |id| {
                if id == 2 {
                    return Err(FormatError::NotFound("missing table".into()));
                }
                if id == 4 {
                    return Ok(record(id, EXPECTED_GAMEBALANCE_VERSION, 0x40));
                }
                let mut bytes =
                    record(id, EXPECTED_GAMEBALANCE_VERSION, 0x40 + 4 * ITEM_STRIDE + 1);
                bytes[0x1c..0x20].copy_from_slice(&gb_type::ITEMS.to_le_bytes());
                bytes[0x38..0x3c].copy_from_slice(&0x30u32.to_le_bytes());
                let size = if id == 1 {
                    4 * ITEM_STRIDE + 1
                } else {
                    6 * ITEM_STRIDE
                };
                bytes[0x3c..0x40].copy_from_slice(&(size as u32).to_le_bytes());
                for (i, name) in ["gear", "gear", "excluded", ""].iter().enumerate() {
                    let start = 0x40 + i * ITEM_STRIDE;
                    bytes[start..start + name.len()].copy_from_slice(name.as_bytes());
                }
                Ok(bytes)
            },
            BTreeSet::from(["gear"]),
            &mut LootSources::default(),
        );
        assert_eq!(counts(&sources), (2, 4));
        assert_eq!(counts(&rows), (3, 11));
        assert_eq!(counts(&used), (1, 11));
        assert!(sources.gaps[0].contains("missing table"));
        assert!(sources.gaps[1].contains("out of bounds"));
        assert!(rows.gaps[0].contains("2 undecoded slots of 5"));
        assert!(rows.gaps[1].contains("6 undecoded slots of 6"));
    }

    #[test]
    fn verbose_items_keep_source_slot_identity_including_gaps_and_exclusions() {
        let mut entries: Vec<_> = (1..=4)
            .rev()
            .map(|id| entry(SnoGroup::GameBalance, id))
            .collect();
        entries[3].name = "test_table".into();
        let scan = |detailed| {
            item_categories(
                detailed,
                entries.iter().collect(),
                |id| {
                    let names: &[&str] = match id {
                        1 => &["gear"],
                        2 => &["", "gear", "gear", "debug_sample", "missing"],
                        3 => &[],
                        _ => return Err(FormatError::NotFound("missing".into())),
                    };
                    let size = names.len() * ITEM_STRIDE + usize::from(id == 2);
                    let mut bytes = record(id, EXPECTED_GAMEBALANCE_VERSION, 0x40 + size);
                    bytes[0x1c..0x20].copy_from_slice(&gb_type::ITEMS.to_le_bytes());
                    bytes[0x38..0x3c].copy_from_slice(&0x30u32.to_le_bytes());
                    let declared = if id == 3 { 2 * ITEM_STRIDE } else { size };
                    bytes[0x3c..0x40].copy_from_slice(&(declared as u32).to_le_bytes());
                    for (slot, name) in names.iter().enumerate() {
                        let start = 0x40 + slot * ITEM_STRIDE;
                        bytes[start..start + name.len()].copy_from_slice(name.as_bytes());
                    }
                    Ok(bytes)
                },
                BTreeSet::from(["gear"]),
                &mut LootSources::default(),
            )
        };
        let brief = scan(false);
        let detailed = scan(true);
        for (a, b) in brief.iter().zip(&detailed) {
            assert_eq!(counts(a), counts(b));
            assert!(a.records.is_none());
            let records = b.records.as_ref().unwrap();
            assert_eq!(records.len(), a.total);
            assert_eq!(
                records.iter().filter(|r| r.reason.is_none()).count(),
                a.supported
            );
        }
        let [sources, rows, used] = &detailed;
        assert_eq!(counts(sources), (2, 4));
        assert_eq!(counts(rows), (5, 9));
        assert_eq!(counts(used), (1, 9));
        let records = used.records.as_ref().unwrap();
        assert_eq!(
            records.iter().map(|r| r.reason).collect::<Vec<_>>(),
            [
                Some("excluded_table"),
                Some("unnamed_slot"),
                None,
                Some("duplicate_gbid"),
                Some("excluded_item"),
                Some("not_emitted"),
                Some("partial_slot"),
                Some("source_failed"),
                Some("source_failed"),
            ]
        );
        for (decoded, emitted) in rows.records.as_ref().unwrap().iter().zip(records) {
            assert_eq!(
                (decoded.sno, decoded.slot, decoded.gbid),
                (emitted.sno, emitted.slot, emitted.gbid)
            );
        }
        assert_eq!(records[2].gbid, records[3].gbid);
        assert_eq!(
            records[2].gbid,
            Some(opend3_formats::gamebalance::gbid_hash("gear"))
        );
        let mut json = String::new();
        category_fields(&mut json, &detailed, true);
        assert!(json.contains(r#"{"sno":2,"slot":1,"gbid":"#));
        assert!(json.contains(r#"{"sno":3,"slot":1,"supported":false,"reason":"source_failed"}"#));
        assert!(!json.contains("debug_sample"));
        println!("{{{json}}}");
    }

    #[test]
    fn selected_counts_only_ready_placed_candidates_including_bosses_once() {
        use crate::model::actors::MonsterInfo;
        use crate::model::content::{BossData, MonsterData, WorldContent};
        let monster = |actor_sno| MonsterData {
            info: MonsterInfo {
                actor_sno,
                monster_sno: 100,
                name: String::new(),
                appearance_sno: 0,
                anim_set_sno: 0,
                anims: [0; crate::anim::ANIM_SLOT_COUNT],
                stats: None,
                primary_power: 0,
                linked_powers: vec![],
            },
            id: actor_sno.to_string(),
            behavior: 0,
            is_skeleton: false,
            powers: vec![],
        };
        let boss = BossData {
            encounter_sno: 1,
            monster: monster(2),
            area_id: String::new(),
            quest_range_sno: -1,
        };
        let content = WorldContent {
            monsters: vec![monster(1), monster(3), monster(4), monster(5)],
            conditional: BTreeSet::from([4]),
            bosses: vec![boss.clone(), boss],
            ..WorldContent::default()
        };
        let row = ActCoverage {
            combat_candidates: vec![(1, true), (2, true), (3, false), (4, true)],
            ..Default::default()
        };
        let selected = row.rk3326_selected(&content);
        assert_eq!(counts(&selected), (2, 4));
        assert_eq!(counts(&row.rk3326_catalog(&content)), (3, 4));
        assert_eq!(
            selected.gaps,
            [
                "actor 3 (not combat ready)",
                "actor 4 (explicit encounters only)"
            ]
        );
    }

    #[test]
    fn repeated_and_missing_references_survive_graph_counting() {
        use crate::model::{graph::AreaNode, AreaPlan, PlanTile, ThemeMatch};
        use opend3_formats::world_data::SceneRole;
        let node = |world_sno, scene_sno| AreaNode {
            quest_grid: None,
            quest_floor: None,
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
            scene: None,
            sites: Vec::new(),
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
            detailed: false,
            areas: 0,
            client: client_categories(
                false,
                vec![],
                vec![],
                |_| false,
                |_| unreachable!(),
                |_| None,
            )
            .into(),
            campaign: graph_categories(&AreaGraph::default(), |_| false, |_| false),
            loot_sources: LootSources::default(),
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
