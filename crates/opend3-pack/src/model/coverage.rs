//! `opend3 coverage`: how much of the game's data the engine can turn into gameplay without
//! per-area code. Every number comes from the same [`DataModel`] paths the packer uses.

use std::fmt::Write as _;

use opend3_formats::casc::CascArchive;

use super::{AreaLayoutKind, DataModel};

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
            100.0
        } else {
            100.0 * self.supported as f32 / self.total as f32
        }
    }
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

/// Extra category checks registered by later milestones (monsters, powers, quests, ...).
pub struct CoverageSpec {
    pub checks: Vec<(&'static str, CategoryCheck)>,
}

impl Default for CoverageSpec {
    fn default() -> Self {
        Self {
            checks: vec![
                ("monsters", check_monsters),
                ("monster_powers", check_monster_powers),
                ("quests", check_quests),
                ("conversations", check_conversations),
            ],
        }
    }
}

fn check_monsters(arc: &CascArchive, model: &DataModel, act: u8, c: &mut Category) {
    for m in super::actors::act_monsters(arc, model, act) {
        c.add(m.playable(), || m.name.clone());
    }
}

fn check_quests(arc: &CascArchive, model: &DataModel, act: u8, c: &mut Category) {
    let Some(a) = model.acts.iter().find(|a| a.number == act) else {
        return;
    };
    for &q in &a.quests {
        let ok = super::quests::decode(arc, q).is_some_and(|p| !p.chain().is_empty());
        c.add(ok, || model.name(q).unwrap_or("?").to_string());
    }
}

fn check_conversations(arc: &CascArchive, model: &DataModel, act: u8, c: &mut Category) {
    let Some(a) = model.acts.iter().find(|a| a.number == act) else {
        return;
    };
    for conv in super::quests::act_conversations(arc, model, &a.quests) {
        let ok = super::quests::decode_conversation(arc, conv)
            .is_some_and(|p| p.lines.iter().any(|l| !l.texts.is_empty()));
        c.add(ok, || model.name(conv).unwrap_or("?").to_string());
    }
}

fn check_monster_powers(arc: &CascArchive, model: &DataModel, act: u8, c: &mut Category) {
    let mut seen = std::collections::HashSet::new();
    for m in super::actors::act_monsters(arc, model, act) {
        for p in m.powers() {
            if seen.insert(p) {
                let ok = super::powers::resolve(arc, p).is_ok();
                c.add(ok, || model.name(p).unwrap_or("?").to_string());
            }
        }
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
        let name = model.name(la).unwrap_or("?").to_string();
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
    let mut totals = vec![(0usize, 0usize); names.len()];
    for r in rows {
        let _ = write!(s, "{:<6}", format!("A{}", r.act));
        for (i, n) in names.iter().enumerate() {
            if let Some(c) = r.categories.iter().find(|c| c.name == *n) {
                totals[i].0 += c.supported;
                totals[i].1 += c.total;
                let _ = write!(
                    s,
                    "{:>22}",
                    format!("{}/{} {:>5.1}%", c.supported, c.total, c.percent())
                );
            } else {
                let _ = write!(s, "{:>22}", "-");
            }
        }
        let _ = writeln!(s);
    }
    let _ = write!(s, "{:<6}", "all");
    for (sup, tot) in &totals {
        let pct = if *tot == 0 {
            100.0
        } else {
            100.0 * *sup as f32 / *tot as f32
        };
        let _ = write!(s, "{:>22}", format!("{sup}/{tot} {pct:>5.1}%"));
    }
    let _ = writeln!(s);
    if verbose {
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

pub fn render_json(rows: &[ActCoverage]) -> String {
    let mut s = String::from("{\"acts\":[");
    for (i, r) in rows.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        let _ = write!(s, "{{\"act\":{},\"categories\":{{", r.act);
        for (j, c) in r.categories.iter().enumerate() {
            if j > 0 {
                s.push(',');
            }
            let _ = write!(
                s,
                "\"{}\":{{\"supported\":{},\"total\":{}}}",
                c.name, c.supported, c.total
            );
        }
        s.push_str("}}");
    }
    s.push_str("]}");
    s
}
