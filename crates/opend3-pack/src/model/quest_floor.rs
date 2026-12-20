//! Some named floors interrupt a numbered dungeon. Identify a sequence of
//! script flags that names the next action, then require independent marker,
//! actor and room evidence. Nothing here assumes a quest, act or tile ID.
mod layout;
use super::{
    actors, content,
    graph::numbered_stem,
    quest_grid::range_id,
    quests::{self, objective_type as ot, QuestPlan, StepPlan},
    ActInfo, AreaLayoutKind, AreaPlan, DataModel, PlanTile, SceneEntry,
};
use opend3_formats::{
    actor::{actor_type, Actor, EXPECTED_ACTOR_VERSION},
    casc::CascArchive,
    markerset::{Marker, MarkerSet},
    quest::QuestRange,
    SnoGroup,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug)]
pub(crate) struct QuestFloor {
    pub plan: AreaPlan,
    pub sequence: (String, u32),
    pub adjacent: [i32; 2],
    pub stairs: [[f32; 3]; 2],
    pub quest: i32,
    pub observer: (i32, i32, [f32; 3]),
    pub events: BTreeMap<i32, Event>,
}

#[derive(Clone, Debug)]
pub(crate) enum Event {
    Arrive { scene: i32 },
    Battle { actor: i32, sites: Vec<[f32; 3]> },
    Open { actor: i32, point: [f32; 3] },
}

impl QuestFloor {
    pub fn enemies(&self) -> impl Iterator<Item = i32> + '_ {
        self.events.values().filter_map(|e| match e {
            Event::Battle { actor, .. } => Some(*actor),
            _ => None,
        })
    }
}

fn one<T>(mut iter: impl Iterator<Item = T>) -> Option<T> {
    let item = iter.next()?;
    iter.next().is_none().then_some(item)
}

/// The flag on a transition can identify the following step, not the
/// current one. Close the loop against the first name to verify the offset.
fn next_action(step: &StepPlan) -> Option<(String, i32)> {
    let [set] = step.sets.as_slice() else {
        return None;
    };
    let [o] = set.objectives.as_slice() else {
        return None;
    };
    let action = o.trigger.strip_prefix("Quest_")?.replace('_', "");
    (o.kind == ot::CONDITION
        && o.count == 1
        && [o.group1, o.sno1, o.group2, o.sno2, o.gbid, o.condition_item] == [-1; 6]
        && !action.is_empty()
        && action.bytes().all(|b| b.is_ascii_alphanumeric()))
    .then_some((action, set.next_step))
}

struct Interval<'a> {
    quest: &'a QuestPlan,
    start: &'a StepPlan,
    rescue: &'a StepPlan,
    open: &'a StepPlan,
    fight: &'a StepPlan,
    end: &'a StepPlan,
    subject: &'a str,
    opponent: &'a str,
}
impl<'a> Interval<'a> {
    fn read(quest: &'a QuestPlan, start: &'a StepPlan) -> Option<Self> {
        let next = |s| {
            let (key, id) = next_action(s)?;
            let step = quest.step(id)?;
            (step.name == key).then_some(step)
        };
        let rescue = next(start)?;
        let subject = rescue.name.strip_prefix("Free")?;
        let open = next(rescue)?;
        let fight = next(open)?;
        let opponent = fight.name.strip_prefix("Kill")?;
        let (resume, id) = next_action(fight)?;
        let end = quest.step(id)?;
        let hints = [start, rescue, open, fight, end];
        if subject.is_empty()
            || opponent.is_empty()
            || open.name.strip_prefix("Help") != Some(subject)
            || resume != start.name
            || start.area_hint.is_none()
            || hints.iter().any(|s| s.area_hint != start.area_hint)
            || hints
                .map(|s| s.id)
                .into_iter()
                .collect::<BTreeSet<_>>()
                .len()
                != hints.len()
        {
            return None;
        }
        Some(Self {
            quest,
            start,
            rescue,
            open,
            fight,
            end,
            subject,
            opponent,
        })
    }
}

fn read_actor(arc: &CascArchive, model: &DataModel, sno: i32) -> Option<Actor> {
    let a = Actor::parse(&arc.read_sno(sno).ok()?).ok()?;
    (a.version == EXPECTED_ACTOR_VERSION
        && a.sno_id == sno
        && model.group_of(sno) == Some(SnoGroup::Actor as i32)
        && model.group_of(a.appearance_sno) == Some(SnoGroup::Appearance as i32))
    .then_some(a)
}

pub(super) fn interval(arc: &CascArchive, model: &DataModel, id: i32) -> Option<[i32; 4]> {
    if model.group_of(id) != Some(SnoGroup::QuestRange as i32) {
        return None;
    }
    let qr = QuestRange::parse(&arc.read_sno(id).ok()?).ok()?;
    let &[r] = qr.intervals.as_slice() else {
        return None;
    };
    (qr.sno_id == id).then_some(r)
}

struct Room<'a> {
    tile: &'a SceneEntry,
    actors: Vec<Marker>,
}

fn groups<'a>(
    arc: &CascArchive,
    model: &'a DataModel,
    family: &str,
    clause: &Interval<'_>,
) -> Option<Vec<Room<'a>>> {
    let q = clause.quest.sno;
    let mut ranges = BTreeMap::new();
    let mut rooms = Vec::new();
    let mut selected = BTreeSet::new();
    for tile in model
        .scenes
        .family(family)
        .into_iter()
        .filter(|s| !s.variant && s.buildable())
    {
        for &id in &tile.marker_sets {
            let ms = MarkerSet::parse(&arc.read_sno(id).ok()?).ok()?;
            if ms.sno_id != id {
                return None;
            }
            let actors: Vec<_> = ms
                .markers
                .into_iter()
                .filter(|m| m.marker_type == 0 && m.sno_group == SnoGroup::Actor as i32)
                .collect();
            let mut found = false;
            for marker in &actors {
                let Some(r) = range_id(marker) else { continue };
                let value = ranges.entry(r).or_insert_with(|| interval(arc, model, r));
                if *value == Some([q, -1, q, clause.end.id]) {
                    selected.insert(r);
                    found = true;
                }
            }
            if found {
                rooms.push(Room { tile, actors });
            }
        }
    }
    if selected.len() != 1 || rooms.len() != 3 {
        return None;
    }
    Some(rooms)
}

fn checked_combatant(
    arc: &CascArchive,
    model: &DataModel,
    m: &Marker,
) -> Option<actors::MonsterInfo> {
    let direct = actors::fixed_spawn(arc, model, m)?;
    if direct.from_spawner || direct.count != Some(1) || direct.actor_sno != m.sno_id {
        return None;
    }
    let info = one(actors::monster_infos(arc, model, &BTreeSet::from([m.sno_id])).into_iter())?;
    let stats = info.stats.as_ref()?;
    (stats.actor_sno == m.sno_id
        && stats.sno_id == info.monster_sno
        && content::combat_ready(&info)
        && !info.powers().is_empty())
    .then_some(info)
}

/// Only the single typed group surrounding the captive and containing a
/// spoken cue is counted. Do not include unrelated enemies or spawners.
fn guards<'a>(
    arc: &CascArchive,
    model: &DataModel,
    room: &'a Room<'_>,
    subject: &str,
    range: i32,
) -> Option<Vec<&'a Marker>> {
    let mut groups = BTreeMap::<i32, Vec<&Marker>>::new();
    for marker in &room.actors {
        for hash in super::story::group_tags(marker) {
            groups.entry(hash).or_default().push(marker);
        }
    }
    let members = one(groups.into_values().filter(|g| {
        g.iter().any(|m| {
            m.tags.iter().any(|&(ty, key, id)| {
                ty == 2
                    && key == 0x80f00
                    && model.group_of(id as i32) == Some(SnoGroup::Conversation as i32)
            })
        })
    }))?;
    let lead = *members.first()?;
    let cue = one(members
        .iter()
        .flat_map(|m| &m.tags)
        .filter(|t| t.1 == 0x80f00))?;
    let dialogue = quests::decode_conversation(arc, cue.2 as i32)?;
    if dialogue.lines.is_empty() || !dialogue.npcs.contains(&lead.sno_id) {
        return None;
    }
    if !(2..=256).contains(&members.len())
        || !model.name(lead.sno_id)?.split('_').any(|w| w == subject)
        || !content::is_enemy(arc, &checked_combatant(arc, model, lead)?)
    {
        return None;
    }
    for m in &members {
        let spawn = actors::fixed_spawn(arc, model, m)?;
        if range_id(m) != Some(range)
            || spawn.from_spawner
            || spawn.actor_sno != lead.sno_id
            || spawn.count != Some(1)
        {
            return None;
        }
    }
    Some(members)
}

fn resolve(
    arc: &CascArchive,
    model: &DataModel,
    act: &ActInfo,
    c: Interval<'_>,
) -> Option<QuestFloor> {
    let area = c.start.area_hint?;
    let (world, _) = one(act.areas.iter().copied().filter(|&(_, la)| la == area))?;
    let (base, suffix) = model.name(world)?.rsplit_once('_')?;
    if suffix != c.subject || !model.expected_starts(world, area).is_empty() {
        return None;
    }
    let sequence = numbered_stem(base)?;
    let neighbor = |number| {
        one(act.areas.iter().copied().filter(|&(id, _)| {
            model
                .name(id)
                .and_then(numbered_stem)
                .is_some_and(|(stem, n)| stem == sequence.0 && n == number)
        }))
    };
    let (back, back_la) = neighbor(sequence.1.checked_sub(1)?)?;
    let (front, front_la) = neighbor(sequence.1.checked_add(1)?)?;
    let before = one(c
        .quest
        .chain()
        .into_iter()
        .filter(|s| s.sets.iter().any(|b| b.next_step == c.start.id)))?;
    let [branch] = before.sets.as_slice() else {
        return None;
    };
    let [enter] = branch.objectives.as_slice() else {
        return None;
    };
    if (enter.kind, enter.group1, enter.sno1, enter.count)
        != (ot::ENTER_WORLD, SnoGroup::Worlds as i32, back, 1)
    {
        return None;
    }
    let left = model.plan_area(back, back_la)?;
    let right = model.plan_area(front, front_la)?;
    if left.theme.family != right.theme.family
        || !matches!(left.kind, AreaLayoutKind::Stitched { .. })
        || left.kind != right.kind
    {
        return None;
    }
    let family = &left.theme.family;
    let weather = model
        .name(model.worlds.get(&world)?.weather_sno)?
        .trim_end_matches(|c: char| c.is_ascii_digit());
    if !weather.eq_ignore_ascii_case(family) {
        return None;
    }
    let rooms = groups(arc, model, family, &c)?;
    let find = |name: &str| {
        one(rooms
            .iter()
            .flat_map(|r| r.actors.iter().map(move |m| (r, m)))
            .filter(|(_, m)| model.name(m.sno_id) == Some(name)))
    };
    let (cell, captive) = find(&format!("{}NPC_Imprisoned", c.subject))?;
    let end_name = format!("_{}", c.opponent);
    let (exit, enemy) = one(rooms
        .iter()
        .flat_map(|r| r.actors.iter().map(move |m| (r, m)))
        .filter(|(_, m)| m.name.ends_with(&end_name)))?;
    let prefix = enemy.name.strip_suffix(&end_name)?;
    if !prefix.starts_with(c.subject)
        || model.name(checked_combatant(arc, model, enemy)?.appearance_sno)? != c.opponent
        || model.name(read_actor(arc, model, captive.sno_id)?.appearance_sno)? != c.subject
    {
        return None;
    }
    let (store, chest) = find(&format!("{prefix}_Stash"))?;
    let (replace, opened) = find(&format!("{prefix}_Stash_Opened"))?;
    let closed = read_actor(arc, model, chest.sno_id)?;
    let open = read_actor(arc, model, opened.sno_id)?;
    let [q, step, until, finish] = interval(arc, model, range_id(opened)?)?;
    let main = range_id(captive)?;
    if [cell, store, exit]
        .map(|r| r.tile.sno)
        .into_iter()
        .collect::<BTreeSet<_>>()
        .len()
        != 3
        || store.tile.sno != replace.tile.sno
        || chest.pos != opened.pos
        || !closed.is_gizmo()
        || open.actor_type != actor_type::SERVER_PROP
        || open.appearance_sno != closed.appearance_sno
        || (q, step) != (c.quest.sno, c.fight.id)
        || finish != -3
        || !act
            .quests
            .iter()
            .skip_while(|&&id| id != q)
            .skip(1)
            .any(|&id| id == until)
        || [enemy, chest].iter().any(|m| range_id(m) != Some(main))
        || interval(arc, model, main)? != [q, -1, q, c.end.id]
    {
        return None;
    }
    let members = guards(arc, model, cell, c.subject, main)?;
    let layout = layout::assemble(arc, model, [cell.tile, store.tile, exit.tile])?;
    let captive_pos = layout.ground(cell.tile.sno, captive.pos)?;
    let mut sites = vec![];
    for m in &members {
        let point = layout.ground(cell.tile.sno, m.pos)?;
        if sites.contains(&point)
            || (captive_pos[0] - point[0]).hypot(captive_pos[1] - point[1])
                > cell.tile.world_size().0 / 4.
        {
            return None;
        }
        sites.push(point);
    }
    let events = BTreeMap::from([
        (
            c.start.id,
            Event::Arrive {
                scene: cell.tile.sno,
            },
        ),
        (
            c.rescue.id,
            Event::Battle {
                actor: members[0].sno_id,
                sites,
            },
        ),
        (
            c.open.id,
            Event::Open {
                actor: chest.sno_id,
                point: layout.ground(store.tile.sno, chest.pos)?,
            },
        ),
        (
            c.fight.id,
            Event::Battle {
                actor: enemy.sno_id,
                sites: vec![layout.ground(exit.tile.sno, enemy.pos)?],
            },
        ),
    ]);
    let mut plan = model.plan_area(world, area)?;
    if plan.is_safe || plan.is_hub {
        return None;
    }
    plan.theme = model
        .rank_themes(world, area)
        .into_iter()
        .find(|t| t.family == *family)?;
    plan.kind = AreaLayoutKind::Grid;
    plan.tiles = layout.tiles;
    Some(QuestFloor {
        plan,
        events,
        sequence,
        adjacent: [back, front],
        stairs: layout.stairs,
        quest: c.quest.sno,
        observer: (c.rescue.id, captive.sno_id, captive_pos),
    })
}

pub(super) fn discover(arc: &CascArchive, model: &DataModel) -> BTreeMap<(i32, i32), QuestFloor> {
    let mut found = BTreeMap::new();
    for act in &model.acts {
        for q in act.quests.iter().filter_map(|&id| quests::decode(arc, id)) {
            for step in q.chain() {
                if let Some(floor) =
                    Interval::read(&q, step).and_then(|c| resolve(arc, model, act, c))
                {
                    found
                        .entry((floor.plan.world_sno, floor.plan.level_area_sno))
                        .and_modify(|item| *item = None)
                        .or_insert(Some(floor));
                }
            }
        }
    }
    found
        .into_iter()
        .filter_map(|(key, value)| Some((key, value?)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::quests::{ObjectivePlan, ObjectiveSetPlan};
    use super::*;
    fn example() -> QuestPlan {
        let step = |id, name: &str, action: &str, to| StepPlan {
            id,
            name: name.into(),
            title: String::new(),
            area_hint: Some(3),
            sets: vec![ObjectiveSetPlan {
                next_step: to,
                objectives: vec![ObjectivePlan {
                    id,
                    kind: ot::CONDITION,
                    count: 1,
                    group1: -1,
                    group2: -1,
                    sno1: -1,
                    sno2: -1,
                    gbid: -1,
                    condition_item: -1,
                    trigger: format!("Quest_{action}"),
                    text: String::new(),
                }],
            }],
        };
        QuestPlan {
            sno: 1,
            name: String::new(),
            title: String::new(),
            description: String::new(),
            first_step: 20,
            entries: vec![],
            completions: vec![],
            steps: vec![
                step(20, "Explore", "FreeSage", 14),
                step(14, "FreeSage", "HelpSage", 3),
                step(3, "HelpSage", "Kill_Captor", 8),
                step(8, "KillCaptor", "Explore", 5),
                step(5, "Pause", "Next", -1),
            ],
        }
    }
    #[test]
    fn offset_flags_must_confirm_the_whole_sequence() {
        let q = example();
        let c = Interval::read(&q, &q.steps[0]).unwrap();
        assert_eq!(
            (c.subject, c.opponent, c.open.id, c.fight.id),
            ("Sage", "Captor", 3, 8)
        );
        assert!(Interval::read(&q, &q.steps[1]).is_none());
        for i in 0..6 {
            let mut changed = q.clone();
            match i {
                0 => changed.steps[1].area_hint = Some(7),
                1 => changed.steps[2].sets[0].objectives[0].trigger = "Quest_Kill_Other".into(),
                2 => changed.steps[3].sets[0].objectives[0].trigger = "Quest_Other".into(),
                3 => changed.steps[2].sets[0].objectives[0].sno1 = 42,
                4 => changed.steps[1].sets.push(q.steps[2].sets[0].clone()),
                _ => changed.steps[3].sets[0].next_step = 14,
            }
            assert!(Interval::read(&changed, &changed.steps[0]).is_none());
        }
    }
}
