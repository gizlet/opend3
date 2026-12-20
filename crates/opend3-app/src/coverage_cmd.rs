//! `opend3 coverage`: report how much of each act the engine can build from data alone.

use std::time::Instant;

use opend3_formats::casc::CascArchive;
use opend3_pack::model::coverage::{act_coverage, render_json, render_text, CoverageSpec};
use opend3_pack::model::DataModel;

use crate::coverage_cmd_dump::dump_power;
use crate::Opts;

pub(crate) fn run_coverage(arc: &CascArchive, opts: &Opts) -> Result<(), String> {
    if let Some(sno) = opts.sno {
        return dump_power(arc, sno);
    }
    let t0 = Instant::now();
    let model = DataModel::build(arc);
    eprintln!(
        "Indexed {} scenes, {} acts, {} worlds in {:.1}s",
        model.scenes.scenes.len(),
        model.acts.len(),
        model.worlds.len(),
        t0.elapsed().as_secs_f32()
    );
    let spec = CoverageSpec::default();
    let acts: Vec<u8> = match opts.act {
        Some(a) => vec![a],
        None => model.acts.iter().map(|a| a.number).collect(),
    };
    let rows: Vec<_> = acts
        .iter()
        .map(|&a| act_coverage(arc, &model, a, &spec))
        .collect();
    if opts.verbose {
        if let Some(a) = opts.act {
            let g = model.area_graph(&[a]);
            let c = opend3_pack::model::content::build_content(arc, &model, &g, 6);
            println!(
                "== A{a} content: {} monster kinds, {} bosses",
                c.monsters.len(),
                c.bosses.len()
            );
            for m in &c.monsters {
                let ps: Vec<String> = m
                    .powers
                    .iter()
                    .map(|p| format!("{:?}", p.archetype))
                    .collect();
                println!(
                    "  monster {:<34} beh={} skel={} hp_scalar={:.2} powers=[{}]",
                    m.id,
                    m.behavior,
                    m.is_skeleton,
                    m.info.stats.as_ref().map_or(0.0, |s| s.hp_scalar),
                    ps.join(",")
                );
            }
            for b in &c.bosses {
                let ps: Vec<String> = b
                    .monster
                    .powers
                    .iter()
                    .map(|p| format!("{:?}", p.archetype))
                    .collect();
                println!(
                    "  boss {:<24} in {:<36} hp_scalar={:.2} powers=[{}]",
                    b.monster.id,
                    b.area_id,
                    b.monster.info.stats.as_ref().map_or(0.0, |s| s.hp_scalar),
                    ps.join(",")
                );
            }
            for ac in c
                .areas
                .iter()
                .filter(|a| !a.monsters.is_empty() || !a.bosses.is_empty())
                .take(30)
            {
                println!(
                    "  area {:<44} {:?} {:?}",
                    ac.area_id, ac.monsters, ac.bosses
                );
            }
            println!("== A{a} graph ({} areas)", g.nodes.len());
            let mut nodes: Vec<_> = g.nodes.iter().collect();
            nodes.sort_by_key(|n| (n.depth, n.plan.id.clone()));
            for n in nodes {
                println!(
                    "  d{:<2} {}{} {:<44} -> {}",
                    n.depth,
                    if n.plan.is_hub { "H" } else { " " },
                    if n.plan.is_safe { "S" } else { " " },
                    n.plan.id,
                    n.links.join(", ")
                );
            }
        }
    }
    let eco = opend3_pack::model::items::build_economy(arc);
    if opts.json {
        println!("{}", render_json(&rows));
    } else {
        print!("{}", render_text(&rows, opts.verbose));
        println!(
            "economy (all acts): {} items, {} affixes, {} recipes",
            eco.items.len(),
            eco.affixes.len(),
            eco.recipes.len()
        );
        for c in &eco.coverage {
            if c.name
                .starts_with(opend3_pack::model::items::EXCLUDED_PREFIX)
            {
                println!(
                    "  {:<20} {:>5}       (outside the story campaign)",
                    c.name, c.total
                );
            } else {
                println!(
                    "  {:<20} {:>5}/{:<5} {:5.1}%",
                    c.name,
                    c.supported,
                    c.total,
                    c.percent()
                );
            }
            if opts.verbose && !c.gaps.is_empty() {
                println!("      gaps: {}", c.gaps.join(", "));
            }
        }
    }
    Ok(())
}
