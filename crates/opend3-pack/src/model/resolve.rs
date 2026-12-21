//! Level area → tileset resolution and area plans.

use std::collections::{BTreeSet, HashMap, HashSet};

use opend3_formats::world_data::SceneRole;

use super::scenes::SceneEntry;
use super::DataModel;

/// Words that carry no tileset identity.
/// Rarity weighting (IDF over families) handles common words; these are only noise.
const GENERIC: &[&str] = &[
    "the",
    "act",
    "krisg",
    "reverb",
    "space",
    "verby",
    "subtle",
    "reflective",
    "lvl",
    "lite",
    "weather",
    "wamb",
    "amb",
    "rev",
    "x1",
    "a1",
    "a2",
    "a3",
    "a4",
    "a5",
    "skybox",
    "default",
    "level",
    "random",
];

/// How the area is assembled.
#[derive(Clone, Debug, PartialEq)]
pub enum AreaLayoutKind {
    /// Static grid tiles at their `E##_S##` coordinates.
    Grid,
    /// Tiles stitched at load time by matching walkable borders (dungeons, random outdoors).
    Stitched { tile_size: f32 },
    /// One scene.
    Single,
}

#[derive(Clone, Debug)]
pub struct PlanTile {
    pub scene_sno: i32,
    pub origin: [f32; 2],
    pub exits: u8,
    pub role: SceneRole,
}

#[derive(Clone, Debug)]
pub struct ThemeMatch {
    pub family: String,
    pub score: f32,
}

#[derive(Clone, Debug)]
pub struct AreaPlan {
    pub world_sno: i32,
    pub level_area_sno: i32,
    /// Stable id: lower-case `LevelArea` name.
    pub id: String,
    pub title: String,
    pub theme: ThemeMatch,
    pub kind: AreaLayoutKind,
    /// Grid / single tiles at fixed origins, or the stitching pool (origins zero).
    pub tiles: Vec<PlanTile>,
    /// No combat (towns, inns, houses).
    pub is_safe: bool,
    /// Act hub (vendors, waypoint home).
    pub is_hub: bool,
}

impl AreaPlan {
    pub fn is_buildable(&self) -> bool {
        !self.tiles.is_empty()
    }
}

/// Lower-case identity tokens of a name, splitting `_`, separators and camelCase, keeping
/// the fused lower-case words too (`StingingWinds` → `stingingwinds`, `stinging`, `winds`),
/// and stripping trailing digits (`Cath01` → `cath`).
pub fn identity_tokens(s: &str) -> BTreeSet<String> {
    // Stable summation order matters when several families have the same score.
    let mut out = BTreeSet::new();
    let mut push = |t: &str| {
        let t = t
            .trim_end_matches(|c: char| c.is_ascii_digit())
            .to_ascii_lowercase();
        if t.len() > 2 && !t.bytes().all(|b| b.is_ascii_digit()) && !GENERIC.contains(&t.as_str()) {
            out.insert(t);
        }
    };
    for piece in s.split(|c: char| !c.is_ascii_alphanumeric()) {
        if piece.is_empty() {
            continue;
        }
        push(piece);
        let mut start = 0;
        let bytes = piece.as_bytes();
        for i in 1..bytes.len() {
            if bytes[i].is_ascii_uppercase() && bytes[i - 1].is_ascii_lowercase() {
                push(&piece[start..i]);
                start = i;
            }
        }
        if start > 0 {
            push(&piece[start..]);
        }
    }
    out
}

/// When a level and world agree up to their act separator, keep a matching
/// scene family ahead of unrelated families that share only an actor name.
fn shared_family_prefix(world: &str, area: &str) -> Option<String> {
    let (prefix, rest) = area.split_once('_')?;
    if super::act_number(prefix) == 0 || !format!("{prefix}{rest}").eq_ignore_ascii_case(world) {
        return None;
    }
    Some(world.to_ascii_lowercase())
}

fn tokens_match(a: &str, b: &str) -> bool {
    a == b || (a.len() >= 4 && b.len() >= 4 && (a.starts_with(b) || b.starts_with(a)))
}

/// Match strength of two tokens: exact `1.0`, prefix `0.7` (`cath` ~ `cathedral`).
fn token_strength(a: &str, b: &str) -> f32 {
    if a == b {
        1.0
    } else if tokens_match(a, b) {
        0.7
    } else {
        0.0
    }
}

/// IDF-weighted cosine similarity between a signal and a family token set.
fn similarity(sig: &BTreeSet<String>, fam: &BTreeSet<String>, idf: &HashMap<String, f32>) -> f32 {
    let w = |t: &String| idf.get(t).copied().unwrap_or(3.0);
    let mut hit = 0.0;
    for f in fam {
        let best = sig
            .iter()
            .map(|s| token_strength(s, f))
            .fold(0.0f32, f32::max);
        hit += best * w(f) * w(f);
    }
    if hit <= 0.0 {
        return 0.0;
    }
    let nf: f32 = fam.iter().map(|t| w(t) * w(t)).sum::<f32>().sqrt();
    let ns: f32 = sig.iter().map(|t| w(t) * w(t)).sum::<f32>().sqrt();
    hit / (nf * ns).max(1e-6)
}

// A fixed room can share its tileset with a procedural dungeon. Require every
// distinct arrival in one original room and a return to an incoming marker.
fn fixed_arrival_room<'a>(
    scenes: &'a [SceneEntry],
    family: &str,
    world: i32,
    la: i32,
    expected: &[i32],
) -> Option<&'a SceneEntry> {
    if expected.len() < 2 {
        return None;
    }
    let mut rooms = scenes.iter().filter(|s| {
        !s.variant
            && s.grid.is_none()
            && s.buildable()
            && (s.family == family
                || s.family
                    .strip_prefix(family)
                    .is_some_and(|tail| tail.starts_with('_')))
            && expected
                .iter()
                .all(|id| s.starts.iter().any(|st| st.id == *id))
    });
    let room = rooms.next()?;
    if rooms.next().is_some() {
        return None;
    }
    let paired = scenes.iter().any(|source| {
        !source.variant
            && source.sno != room.sno
            && (source.buildable()
                || (source.grid.is_some() && source.appearance_sno > 0 && source.nav_exits != 0))
            && source.portals.iter().any(|p| {
                p.dest_world == world
                    && p.dest_level_area == la
                    && expected.contains(&p.dest_start_id)
            })
            && room.portals.iter().any(|back| {
                back.dest_world > 0
                    && back.dest_world != world
                    && back.dest_level_area > 0
                    && back.dest_start_id >= 0
                    && source.starts.iter().any(|st| st.id == back.dest_start_id)
            })
    });
    paired.then_some(room)
}

impl DataModel {
    /// Rank tileset families for a `(World, LevelArea)` by how well their names match the
    /// area's signals. Copies (`p76_`, `ls_`, ...) only count when no original exists.
    pub fn rank_themes(&self, world: i32, la: i32) -> Vec<ThemeMatch> {
        let signals: Vec<(BTreeSet<String>, f32)> = self
            .area_signals(world, la)
            .into_iter()
            .map(|(s, w)| (identity_tokens(&s), w))
            .filter(|(t, _)| !t.is_empty())
            .collect();
        let idf = &self.idf;
        let mut out = Vec::new();
        for (fam, idxs) in self.scenes.families() {
            let ft = identity_tokens(fam);
            if ft.is_empty() {
                continue;
            }
            let members: Vec<&SceneEntry> = idxs.iter().map(|&i| &self.scenes.scenes[i]).collect();
            let originals = members
                .iter()
                .filter(|s| !s.variant && s.buildable())
                .count();
            let copies = members
                .iter()
                .filter(|s| s.variant && s.buildable())
                .count();
            if originals + copies == 0 {
                continue;
            }
            let mut score = 0.0;
            for (sig, w) in &signals {
                score += w * similarity(sig, &ft, idf);
            }
            if score <= 0.0 {
                continue;
            }
            if originals == 0 {
                score *= 0.5;
            }
            // Prefer the family with more usable tiles among near-ties.
            score += 0.02 * ((originals + copies) as f32).ln_1p();
            out.push(ThemeMatch {
                family: fam.clone(),
                score,
            });
        }
        out.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.family.cmp(&b.family))
        });
        out
    }

    /// Inverse family frequency of every identity token.
    pub fn token_idf(&self) -> HashMap<String, f32> {
        let mut df: HashMap<String, usize> = HashMap::new();
        let mut n = 0usize;
        for (fam, _) in self.scenes.families() {
            n += 1;
            for t in identity_tokens(fam) {
                *df.entry(t).or_default() += 1;
            }
        }
        df.into_iter()
            .map(|(t, d)| (t, (1.0 + n as f32 / d as f32).ln()))
            .collect()
    }

    // Start IDs are local to a world and are frequently reused. For a missing
    // arrival, require both directions of the link and the exact source world.
    fn reciprocal_arrival(&self, world: i32, la: i32) -> Option<&SceneEntry> {
        let mut found = None;
        for source in self
            .scenes
            .scenes
            .iter()
            .filter(|s| !s.variant && s.buildable())
        {
            for incoming in source.portals.iter().filter(|p| {
                p.dest_world == world && p.dest_level_area == la && p.dest_start_id >= 0
            }) {
                for target in self.scenes.scenes.iter().filter(|s| {
                    !s.variant
                        && s.buildable()
                        && s.grid.is_none()
                        && s.starts.iter().any(|st| st.id == incoming.dest_start_id)
                        && s.portals.iter().any(|back| {
                            back.dest_start_id >= 0
                                && self
                                    .name(back.dest_world)
                                    .is_some_and(|w| w.eq_ignore_ascii_case(&source.name))
                                && source.starts.iter().any(|st| st.id == back.dest_start_id)
                        })
                }) {
                    if found.is_some_and(|s: &SceneEntry| s.sno != target.sno) {
                        return None;
                    }
                    found = Some(target);
                }
            }
        }
        found
    }

    fn parent_grid(&self, world: i32, la: i32) -> Option<String> {
        let rec = self.level_areas.get(&la)?;
        for parent in [rec.parent_sno, rec.parent2_sno] {
            let Some(name) = self.name(parent) else {
                continue;
            };
            let same_world = self
                .acts
                .iter()
                .any(|act| act.areas.contains(&(world, parent)))
                || self
                    .scenes
                    .portals()
                    .any(|p| p.dest_world == world && p.dest_level_area == parent);
            if !same_world {
                continue;
            }
            // The act prefix is absent from scene families.
            let Some((_, family)) = name.split_once('_') else {
                continue;
            };
            let family = family.to_ascii_lowercase();
            if self
                .scenes
                .family(&family)
                .iter()
                .filter(|s| s.grid.is_some() && s.buildable())
                .count()
                >= 2
            {
                return Some(family);
            }
        }
        None
    }

    /// Resolve a level area to a buildable plan, or `None` when no tileset matches.
    pub fn plan_area(&self, world: i32, la: i32) -> Option<AreaPlan> {
        if let Some(plan) = self.aftermath_map(world, la) {
            return Some(plan.clone());
        }
        if let Some(plan) = self.quest_cave_map(world, la) {
            return Some(plan.clone());
        }
        if let Some(f) = self.quest_floors.get(&(world, la)) {
            return Some(f.plan.clone());
        }
        let mut ranked = self.rank_themes(world, la);
        ranked.truncate(40);
        let expected = self.expected_starts(world, la);
        if !expected.is_empty() {
            // Portals into the area name start locations that must exist in its scenes:
            // reward families (with their sub-families) that contain them.
            for t in ranked.iter_mut() {
                let mut found: Vec<i32> = Vec::new();
                for s in self.scenes.theme(&t.family) {
                    for st in &s.starts {
                        if expected.contains(&st.id) && !found.contains(&st.id) {
                            found.push(st.id);
                        }
                    }
                }
                let frac = found.len() as f32 / expected.len() as f32;
                t.score *= if found.is_empty() {
                    0.35
                } else {
                    1.0 + 2.0 * frac
                };
            }
            ranked.sort_by(|a, b| {
                b.score
                    .partial_cmp(&a.score)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then(a.family.cmp(&b.family))
            });
        }
        // A parent may be reached only by portal. Resolve its exact family directly,
        // since an unrelated ambient name can crowd it out of the shortlist.
        if expected.is_empty()
            && ranked.first().is_some_and(|t| {
                identity_tokens(self.name(la).unwrap_or_default())
                    .is_disjoint(&identity_tokens(&t.family))
            })
        {
            if let Some(family) = self.parent_grid(world, la) {
                ranked.insert(0, ThemeMatch { family, score: 0.0 });
            }
        }
        if expected.is_empty() {
            if let Some(stem) = self
                .name(world)
                .zip(self.name(la))
                .and_then(|(w, l)| shared_family_prefix(w, l))
            {
                let mut prefix = stem.as_str();
                while prefix.contains('_') {
                    if self
                        .scenes
                        .family(prefix)
                        .iter()
                        .any(|s| s.buildable() && !s.variant)
                    {
                        ranked.retain(|t| t.family != prefix);
                        ranked.insert(
                            0,
                            ThemeMatch {
                                family: prefix.into(),
                                score: 0.0,
                            },
                        );
                        break;
                    }
                    prefix = prefix.rsplit_once('_').unwrap().0;
                }
            }
        }
        for mut theme in ranked.into_iter().take(6) {
            if let Some((mut kind, mut tiles)) = self.layout_theme_for(&theme.family, &expected) {
                let arrival = if matches!(kind, AreaLayoutKind::Stitched { .. })
                    && self.worlds.get(&world).is_some_and(|w| !w.is_generated)
                {
                    fixed_arrival_room(&self.scenes.scenes, &theme.family, world, la, &expected)
                } else if !expected.is_empty()
                    && !matches!(kind, AreaLayoutKind::Stitched { .. })
                    && !tiles.iter().any(|tile| {
                        self.scenes
                            .get(tile.scene_sno)
                            .is_some_and(|s| s.starts.iter().any(|st| expected.contains(&st.id)))
                    })
                {
                    self.reciprocal_arrival(world, la)
                } else {
                    None
                };
                if let Some(scene) = arrival {
                    theme = ThemeMatch {
                        family: scene.family.clone(),
                        score: 0.0,
                    };
                    kind = AreaLayoutKind::Single;
                    tiles = vec![PlanTile {
                        scene_sno: scene.sno,
                        origin: [0.0, 0.0],
                        exits: scene.nav_exits,
                        role: scene.role,
                    }];
                }
                let id = self
                    .name(la)
                    .unwrap_or("area")
                    .to_ascii_lowercase()
                    .replace(['\'', ' '], "");
                let rec = self.level_areas.get(&la);
                return Some(AreaPlan {
                    world_sno: world,
                    level_area_sno: la,
                    id,
                    title: self.area_title(la),
                    theme,
                    kind,
                    tiles,
                    is_safe: rec.is_some_and(|r| r.is_safe()),
                    is_hub: rec.is_some_and(|r| r.is_hub()),
                });
            }
        }
        None
    }

    /// Lay out a theme: grid tiles when the family is a static grid, otherwise a stitching
    /// pool of same-size tiles with walkable exits, otherwise its best single scene.
    pub fn layout_theme(&self, family: &str) -> Option<(AreaLayoutKind, Vec<PlanTile>)> {
        self.layout_theme_for(family, &[])
    }

    /// [`Self::layout_theme`], preferring scenes holding one of `starts` wherever the theme
    /// offers a choice (grid coordinates claimed twice, or a single-scene area).
    pub fn layout_theme_for(
        &self,
        family: &str,
        starts: &[i32],
    ) -> Option<(AreaLayoutKind, Vec<PlanTile>)> {
        let has_start = |s: &SceneEntry| s.starts.iter().any(|st| starts.contains(&st.id));
        let mut own = prefer_originals(self.scenes.family(family));
        own.sort_by_key(|s| (!has_start(s), s.sno));
        let grid: Vec<&SceneEntry> = own
            .iter()
            .copied()
            // A narrow bridge can carry the only arrival marker. Keep such a tile
            // alongside its grid when its walkable region reaches a real border.
            .filter(|s| {
                s.grid.is_some()
                    && (s.buildable() || (has_start(s) && s.appearance_sno > 0 && s.nav_exits != 0))
            })
            .collect();
        if grid.len() >= 2 {
            let min_e = grid.iter().map(|s| s.grid.unwrap().0).min().unwrap();
            let min_s = grid.iter().map(|s| s.grid.unwrap().1).min().unwrap();
            let mut seen = HashSet::new();
            let mut tiles = Vec::new();
            for s in grid {
                let (e, so) = s.grid.unwrap();
                if !seen.insert((e, so)) {
                    continue;
                }
                let (w, h) = s.world_size();
                tiles.push(PlanTile {
                    scene_sno: s.sno,
                    origin: [(so - min_s) as f32 * w, (e - min_e) as f32 * h],
                    exits: s.nav_exits,
                    role: s.role,
                });
            }
            tiles.sort_by_key(|t| t.scene_sno);
            return Some((AreaLayoutKind::Grid, tiles));
        }

        let theme = prefer_originals(self.scenes.theme(family));
        let mut by_size: HashMap<usize, Vec<&SceneEntry>> = HashMap::new();
        for s in &theme {
            if s.buildable() && s.nav_exits != 0 && s.squares.0 == s.squares.1 {
                by_size.entry(s.squares.0).or_default().push(s);
            }
        }
        let best = by_size
            .into_iter()
            .max_by_key(|(size, v)| (v.len(), *size))
            .map(|(_, v)| v)
            .unwrap_or_default();
        let connectors = best
            .iter()
            .filter(|s| s.nav_exits.count_ones() >= 2)
            .count();
        if best.len() >= 3 && connectors >= 1 {
            let tile_size = best[0].world_size().0;
            let tiles = best
                .iter()
                .map(|s| PlanTile {
                    scene_sno: s.sno,
                    origin: [0.0, 0.0],
                    exits: if s.name_exits & s.nav_exits != 0 {
                        s.name_exits & s.nav_exits
                    } else {
                        s.nav_exits
                    },
                    role: s.role,
                })
                .collect();
            return Some((AreaLayoutKind::Stitched { tile_size }, tiles));
        }

        let single = theme
            .iter()
            .filter(|s| s.buildable())
            .max_by_key(|s| (has_start(s), s.walkable, -(s.sno as i64)))?;
        Some((
            AreaLayoutKind::Single,
            vec![PlanTile {
                scene_sno: single.sno,
                origin: [0.0, 0.0],
                exits: single.nav_exits,
                role: single.role,
            }],
        ))
    }
}

fn prefer_originals(v: Vec<&SceneEntry>) -> Vec<&SceneEntry> {
    if v.iter().any(|s| !s.variant && s.buildable()) {
        v.into_iter().filter(|s| !s.variant).collect()
    } else {
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_room_requires_unique_complete_arrivals_and_a_return() {
        use super::super::{PortalMarker, StartMarker};
        let scene = |sno, family: &str, ids: &[i32], world, area, start| SceneEntry {
            sno,
            name: family.into(),
            family: family.into(),
            variant: false,
            squares: (16, 16),
            appearance_sno: 1,
            walkable: 256,
            name_exits: 0,
            nav_exits: 0,
            role: SceneRole::Normal,
            grid: None,
            marker_sets: vec![],
            placements: vec![],
            starts: ids
                .iter()
                .map(|&id| StartMarker {
                    actor_sno: 1,
                    id,
                    pos: [1.; 3],
                })
                .collect(),
            portals: vec![PortalMarker {
                actor_sno: 2,
                pos: [1.; 3],
                dest_world: world,
                dest_level_area: area,
                dest_start_id: start,
                quest_range: -1,
            }],
        };
        let mut scenes = vec![
            scene(1, "bridge", &[8], 10, 20, 7),
            scene(2, "cave_exit", &[7], 10, 20, 5),
            scene(3, "cave_room", &[5, 7], 11, 21, 8),
        ];
        let pick = |scenes: &[SceneEntry], ids: &[i32]| {
            fixed_arrival_room(scenes, "cave", 10, 20, ids).map(|s| s.sno)
        };
        assert_eq!(pick(&scenes, &[5, 7]), Some(3));
        assert_eq!(pick(&scenes, &[7]), None);
        assert_eq!(pick(&scenes, &[5, 7, 9]), None);
        scenes[0].portals[0].dest_world = 12;
        assert_eq!(pick(&scenes, &[5, 7]), None);
        scenes[0].portals[0].dest_world = 10;
        scenes.push(scene(4, "cave_other", &[5, 7], 11, 21, 8));
        assert_eq!(pick(&scenes, &[5, 7]), None);
        scenes[3].variant = true;
        assert_eq!(pick(&scenes, &[5, 7]), Some(3));
        scenes[2].grid = Some((1, 1));
        assert_eq!(pick(&scenes, &[5, 7]), None);
    }

    #[test]
    fn family_prefix_needs_the_full_world_identity() {
        assert_eq!(
            shared_family_prefix("a2Dun_Gate_01", "A2_Dun_Gate_01").as_deref(),
            Some("a2dun_gate_01")
        );
        assert!(shared_family_prefix("a2Dun_Gate_01", "A2_Dun_Gate_02").is_none());
        assert!(shared_family_prefix("a2Dun_Gate_01", "A1_Dun_Gate_01").is_none());
    }

    #[test]
    fn identity_tokens_split_camel_and_strip_digits() {
        let t = identity_tokens("A2_caOUT_StingingWinds_Canyon");
        assert!(t.contains("stingingwinds"));
        assert!(t.contains("stinging"));
        assert!(t.contains("canyon"));
        assert!(!t.contains("a2"));
        let w = identity_tokens("trDun_Cath01");
        assert!(w.contains("cath"));
        assert!(tokens_match("cath", "cathedral"));
        assert!(!tokens_match("cat", "cathedral"));
    }
}
