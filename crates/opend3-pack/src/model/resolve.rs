//! Level area → tileset resolution and area plans.

use std::collections::{HashMap, HashSet};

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
pub fn identity_tokens(s: &str) -> HashSet<String> {
    let mut out = HashSet::new();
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
fn similarity(sig: &HashSet<String>, fam: &HashSet<String>, idf: &HashMap<String, f32>) -> f32 {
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

impl DataModel {
    /// Rank tileset families for a `(World, LevelArea)` by how well their names match the
    /// area's signals. Copies (`p76_`, `ls_`, ...) only count when no original exists.
    pub fn rank_themes(&self, world: i32, la: i32) -> Vec<ThemeMatch> {
        let signals: Vec<(HashSet<String>, f32)> = self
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

    /// Resolve a level area to a buildable plan, or `None` when no tileset matches.
    pub fn plan_area(&self, world: i32, la: i32) -> Option<AreaPlan> {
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
        for theme in ranked.into_iter().take(6) {
            if let Some((kind, tiles)) = self.layout_theme_for(&theme.family, &expected) {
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
            .filter(|s| s.grid.is_some() && s.buildable())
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
                    origin: [(so - min_s) as f32 * h, (e - min_e) as f32 * w],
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
                        s.name_exits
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
