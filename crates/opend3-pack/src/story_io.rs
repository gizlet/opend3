//! Binary encoding of the runtime [`Story`] (catalog section `STRY`).

use game_kit_pack::binio::{BinReader, BinWriter};
use opend3_sim::story::{
    ConvLine, Conversation, Objective, ObjectiveKind, ObjectiveSet, Quest, SceneTarget, Step, Story,
};

const STORY_VERSION: u32 = 5;

fn write_pairs(w: &mut BinWriter, v: &[(String, String)]) {
    w.write_u32(v.len() as u32);
    for (a, b) in v {
        w.write_str(a);
        w.write_str(b);
    }
}

fn read_pairs(r: &mut BinReader) -> Option<Vec<(String, String)>> {
    let n = r.read_u32().ok()?;
    let mut out = Vec::with_capacity(n as usize);
    for _ in 0..n {
        out.push((r.read_str().ok()?, r.read_str().ok()?));
    }
    Some(out)
}

pub fn encode_story(s: &Story) -> Vec<u8> {
    let mut objectives = s
        .quests
        .iter()
        .flat_map(|q| &q.steps)
        .flat_map(|s| &s.sets)
        .flat_map(|set| &set.objectives);
    let version = if objectives
        .clone()
        .any(|o| o.kind == ObjectiveKind::DestroyProp)
    {
        STORY_VERSION
    } else if s
        .quests
        .iter()
        .any(|q| q.first_step == opend3_sim::story::ENTRY_STEP)
    {
        4
    } else if objectives.any(|o| o.kind == ObjectiveKind::EnterScene) {
        3
    } else {
        2
    };
    encode_version(s, version)
}

fn encode_version(s: &Story, version: u32) -> Vec<u8> {
    let mut w = BinWriter::with_capacity(64 * 1024);
    w.write_u32(version);
    w.write_u32(s.quests.len() as u32);
    for q in &s.quests {
        w.write_i32(q.sno);
        w.write_str(&q.id);
        w.write_u8(q.act);
        w.write_str(&q.title);
        w.write_str(&q.description);
        w.write_i32(q.first_step);
        w.write_u32(q.steps.len() as u32);
        for st in &q.steps {
            w.write_i32(st.id);
            w.write_str(&st.title);
            w.write_str(&st.area);
            w.write_u32(st.sets.len() as u32);
            for set in &st.sets {
                w.write_i32(set.next_step);
                w.write_u32(set.objectives.len() as u32);
                for o in &set.objectives {
                    w.write_i32(o.id);
                    w.write_u8(o.kind as u8);
                    w.write_u32(o.needed);
                    w.write_bool(o.optional);
                    w.write_str(&o.target);
                    w.write_i32(o.conversation);
                    w.write_str(&o.text);
                    if version >= 2 {
                        w.write_str(&o.area);
                        w.write_str(&o.approximation);
                    }
                    if version >= 3 && o.kind == ObjectiveKind::EnterScene {
                        let scene = o.scene.expect("scene entry requires a tile");
                        w.write_i32(scene.sno);
                        w.write_i32(scene.appearance);
                        for x in scene.origin {
                            w.write_f32(x);
                        }
                        for n in scene.cells {
                            w.write_u16(n);
                        }
                    }
                }
            }
        }
    }
    w.write_u32(s.conversations.len() as u32);
    for c in &s.conversations {
        w.write_i32(c.sno);
        w.write_str(&c.id);
        w.write_u32(c.npcs.len() as u32);
        for n in &c.npcs {
            w.write_str(n);
        }
        w.write_u32(c.lines.len() as u32);
        for l in &c.lines {
            w.write_i32(l.line_id);
            w.write_u8(l.speaker);
            write_pairs(&mut w, &l.texts);
            write_pairs(&mut w, &l.voices);
        }
    }
    w.into_bytes()
}

pub fn decode_story(buf: &[u8]) -> Option<Story> {
    let mut r = BinReader::new(buf);
    let version = r.read_u32().ok()?;
    if !(1..=STORY_VERSION).contains(&version) {
        return None;
    }
    let nq = r.read_u32().ok()?;
    let mut quests = Vec::with_capacity(nq as usize);
    for _ in 0..nq {
        let sno = r.read_i32().ok()?;
        let id = r.read_str().ok()?;
        let act = r.read_u8().ok()?;
        let title = r.read_str().ok()?;
        let description = r.read_str().ok()?;
        let first_step = r.read_i32().ok()?;
        let ns = r.read_u32().ok()?;
        let mut steps = Vec::with_capacity(ns as usize);
        for _ in 0..ns {
            let sid = r.read_i32().ok()?;
            let stitle = r.read_str().ok()?;
            let area = r.read_str().ok()?;
            let nset = r.read_u32().ok()?;
            let mut sets = Vec::with_capacity(nset as usize);
            for _ in 0..nset {
                let next_step = r.read_i32().ok()?;
                let no = r.read_u32().ok()?;
                let mut objectives = Vec::with_capacity(no as usize);
                for _ in 0..no {
                    let mut objective = Objective {
                        scene: None,
                        id: r.read_i32().ok()?,
                        kind: ObjectiveKind::from_u8(r.read_u8().ok()?),
                        needed: r.read_u32().ok()?,
                        optional: r.read_bool().ok()?,
                        target: r.read_str().ok()?,
                        conversation: r.read_i32().ok()?,
                        text: r.read_str().ok()?,
                        area: if version >= 2 {
                            r.read_str().ok()?
                        } else {
                            String::new()
                        },
                        approximation: if version >= 2 {
                            r.read_str().ok()?
                        } else {
                            "legacy binding".into()
                        },
                    };
                    if objective.kind == ObjectiveKind::DestroyProp
                        && (version < 5
                            || sid < 0
                            || nset != 1
                            || no != 1
                            || objective.optional
                            || objective.area.is_empty()
                            || objective.target.is_empty()
                            || !(2..=256).contains(&objective.needed))
                    {
                        return None;
                    }
                    if objective.kind == ObjectiveKind::QuestCompleted
                        && (version < 4
                            || sid != opend3_sim::story::ENTRY_STEP
                            || objective.needed != 1
                            || objective.optional
                            || objective.target.is_empty()
                            || no != 1)
                    {
                        return None;
                    }
                    if objective.kind == ObjectiveKind::EnterScene {
                        if version < 3 || objective.needed != 1 || objective.area.is_empty() {
                            return None;
                        }
                        let scene = SceneTarget {
                            sno: r.read_i32().ok()?,
                            appearance: r.read_i32().ok()?,
                            origin: [r.read_f32().ok()?, r.read_f32().ok()?],
                            cells: [r.read_u16().ok()?, r.read_u16().ok()?],
                        };
                        if !scene.valid() || objective.target != format!("scene:{}", scene.sno) {
                            return None;
                        }
                        objective.scene = Some(scene);
                    }
                    objectives.push(objective);
                }
                sets.push(ObjectiveSet {
                    next_step,
                    objectives,
                });
            }
            steps.push(Step {
                id: sid,
                title: stitle,
                area,
                sets,
            });
        }
        if version == 1 {
            // V1 discarded the completion table. Preserve only the old final
            // step convention; an unknown link midway must not grant rewards.
            let ids: Vec<_> = steps.iter().map(|s| s.id).collect();
            if let Some(last) = steps.last_mut() {
                for set in &mut last.sets {
                    if set.next_step >= 0 && !ids.contains(&set.next_step) {
                        set.next_step = -1;
                    }
                }
            }
        }
        if first_step == opend3_sim::story::ENTRY_STEP {
            // An entry must lead to an authored step and cannot be a shortcut
            // to the quest payout, even in a damaged or stale catalog.
            let entry = steps.first()?;
            if version < 4
                || entry.id != first_step
                || entry.sets.is_empty()
                || steps.iter().skip(1).any(|s| s.id < 0)
                || entry.sets.iter().any(|set| {
                    set.next_step != entry.sets[0].next_step
                        || set.next_step < 0
                        || !steps.iter().any(|s| s.id == set.next_step)
                        || set.objectives.len() != 1
                        || set.objectives.iter().any(|o| {
                            o.optional
                                || o.needed != 1
                                || o.target.is_empty()
                                || !matches!(
                                    o.kind,
                                    ObjectiveKind::Talk
                                        | ObjectiveKind::EnterArea
                                        | ObjectiveKind::QuestCompleted
                                )
                                || (o.kind == ObjectiveKind::Talk && o.conversation <= 0)
                        })
                })
            {
                return None;
            }
        } else if steps.iter().any(|s| s.id == opend3_sim::story::ENTRY_STEP) {
            return None;
        }
        quests.push(Quest {
            sno,
            id,
            act,
            title,
            description,
            first_step,
            steps,
        });
    }
    let nc = r.read_u32().ok()?;
    let mut conversations = Vec::with_capacity(nc as usize);
    for _ in 0..nc {
        let sno = r.read_i32().ok()?;
        let id = r.read_str().ok()?;
        let nn = r.read_u32().ok()?;
        let mut npcs = Vec::with_capacity(nn as usize);
        for _ in 0..nn {
            npcs.push(r.read_str().ok()?);
        }
        let nl = r.read_u32().ok()?;
        let mut lines = Vec::with_capacity(nl as usize);
        for _ in 0..nl {
            lines.push(ConvLine {
                line_id: r.read_i32().ok()?,
                speaker: r.read_u8().ok()?,
                texts: read_pairs(&mut r)?,
                voices: read_pairs(&mut r)?,
            });
        }
        conversations.push(Conversation {
            sno,
            id,
            npcs,
            lines,
        });
    }
    Some(Story {
        quests,
        conversations,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn story_roundtrips() {
        let s = Story {
            quests: vec![Quest {
                sno: 5,
                id: "q".into(),
                act: 2,
                title: "标题".into(),
                description: "d".into(),
                first_step: 3,
                steps: vec![Step {
                    id: 3,
                    title: "t".into(),
                    area: "a".into(),
                    sets: vec![ObjectiveSet {
                        next_step: -1,
                        objectives: vec![Objective {
                            id: 1,
                            kind: ObjectiveKind::KillCount,
                            scene: None,
                            needed: 5,
                            optional: false,
                            target: "a".into(),
                            area: "a".into(),
                            approximation: "group size".into(),
                            conversation: -1,
                            text: "x".into(),
                        }],
                    }],
                }],
            }],
            conversations: vec![Conversation {
                sno: 9,
                id: "c".into(),
                npcs: vec![String::new(), "leah".into()],
                lines: vec![ConvLine {
                    line_id: 1,
                    speaker: 1,
                    texts: vec![(String::new(), "你好".into())],
                    voices: vec![("leah".into(), "vo_9_1".into())],
                }],
            }],
        };
        assert_eq!(decode_story(&encode_story(&s)), Some(s.clone()));
        let legacy = decode_story(&encode_version(&s, 1)).unwrap();
        let obj = &legacy.quests[0].steps[0].sets[0].objectives[0];
        assert_eq!(obj.kind, ObjectiveKind::KillCount);
        assert!(obj.area.is_empty());
        assert!(!obj.approximation.is_empty());
        assert_eq!(encode_story(&s), encode_version(&s, 2));
        let mut gated = s.clone();
        let quest = &mut gated.quests[0];
        let mut gate = quest.steps[0].clone();
        gate.id = opend3_sim::story::ENTRY_STEP;
        gate.sets[0].next_step = quest.first_step;
        let o = &mut gate.sets[0].objectives[0];
        o.needed = 1;
        o.kind = ObjectiveKind::QuestCompleted;
        o.target = "previous".into();
        quest.first_step = gate.id;
        quest.steps.insert(0, gate);
        assert_eq!(decode_story(&encode_story(&gated)), Some(gated.clone()));
        assert!(decode_story(&encode_version(&gated, 3)).is_none());
        gated.quests[0].steps[0].sets[0].next_step = -1;
        assert!(decode_story(&encode_story(&gated)).is_none());
        let mut targets = s.clone();
        targets.quests[0].steps[0].sets[0].objectives[0].kind = ObjectiveKind::DestroyProp;
        assert_eq!(decode_story(&encode_story(&targets)), Some(targets.clone()));
        assert!(decode_story(&encode_version(&targets, 4)).is_none());
        for count in [0, 1, 257] {
            targets.quests[0].steps[0].sets[0].objectives[0].needed = count;
            assert!(decode_story(&encode_story(&targets)).is_none());
        }
        let mut scenes = s;
        let obj = &mut scenes.quests[0].steps[0].sets[0].objectives[0];
        obj.kind = ObjectiveKind::EnterScene;
        obj.target = "scene:9".into();
        obj.needed = 1;
        obj.scene = Some(SceneTarget {
            sno: 9,
            appearance: 12,
            origin: [-15., 0.],
            cells: [2, 8],
        });
        assert!(decode_story(&encode_version(&scenes, 2)).is_none());
        let bytes = encode_story(&scenes);
        assert_eq!(decode_story(&bytes), Some(scenes.clone()));
        scenes.quests[0].steps[0].sets[0].objectives[0].target = "scene:99".into();
        assert!(decode_story(&encode_story(&scenes)).is_none());
    }
}
