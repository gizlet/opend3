//! `opend3 coverage`: report how much of each act the engine can build from data alone.

use std::time::Instant;

use opend3_formats::casc::CascArchive;
use opend3_pack::model::coverage::{
    act_coverage, add_client_records, entry_categories, map_coverage, objective_categories,
    render_map_text, render_report_json, render_text, CoverageSpec,
};
use opend3_pack::model::DataModel;
use opend3_pack::{PackOptions, PackProfile};

use crate::coverage_cmd_dump::dump_power;
use crate::Opts;

pub(crate) fn run_coverage(arc: &CascArchive, opts: &Opts) -> Result<(), String> {
    if let Some(sno) = opts.sno {
        return dump_power(arc, sno);
    }
    let t0 = Instant::now();
    let model = DataModel::build(arc);
    eprintln!(
        "Indexed {} scenes, {} acts, {} act/portal worlds in {:.1}s",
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
    if acts
        .iter()
        .any(|n| !model.acts.iter().any(|a| a.number == *n))
    {
        return Err("unknown campaign act".into());
    }
    let selected = model.campaign_graph(arc, &acts);
    let mut map = map_coverage(arc, &model, &selected, opts.json && opts.verbose);
    let cap = PackOptions::for_profile(PackProfile::Rk3326).monsters_per_area;
    let mut rows = Vec::new();
    for &a in &acts {
        let mut row = act_coverage(arc, &model, a, &spec);
        // Compile against the same per-act graph and content as pack --split-acts.
        let per_act;
        let g = if acts.len() == 1 {
            &selected
        } else {
            per_act = model.campaign_graph(arc, &[a]);
            &per_act
        };
        if opts.json && opts.verbose {
            row.trace_areas(arc, &model, g);
        }
        let c = opend3_pack::model::content::build_content(arc, &model, g, cap);
        let st = opend3_pack::model::story::build_story(arc, &model, g, &c, &[a]);
        row.categories.extend(objective_categories(&st.story));
        let source = model
            .acts
            .iter()
            .find(|act| act.number == a)
            .ok_or("unknown campaign act")?;
        row.categories
            .extend(entry_categories(arc, &source.quests, &st.story));
        row.categories.push(row.rk3326_selected(&c));
        row.categories.push(row.rk3326_catalog(&c));
        rows.push(row);
        if opts.verbose && !opts.json && opts.act.is_some() {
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
    add_client_records(&mut map, arc, &model, &eco);
    if opts.json {
        println!("{}", render_report_json(&rows, &map, &eco.coverage));
    } else {
        print!("{}", render_map_text(&map, opts.verbose));
        print!("{}", render_text(&rows, opts.verbose));
        println!(
            "economy (all acts): {} items, {} affixes, {} recipes (equipment + gems), offline drop weights",
            eco.items.len(),
            eco.affixes.len(),
            eco.recipes.len() + eco.gem_recipes.len()
        );
        for c in &eco.coverage {
            if c.name
                .starts_with(opend3_pack::model::items::EXCLUDED_PREFIX)
            {
                println!(
                    "  {:<20} {:>5}       (separate from supported rows)",
                    c.name, c.total
                );
            } else if c.total == 0 {
                println!("  {:<20}     0/0     n/a", c.name);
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
                println!("      gaps: {}", c.examples().join(", "));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[test]
#[ignore = "requires an unencrypted local installation in OPEND3_DATA"]
fn coverage_local_report() {
    let path = std::env::var_os("OPEND3_DATA").expect("set OPEND3_DATA");
    let archive = CascArchive::open(path, None).unwrap();
    run_coverage(
        &archive,
        &Opts {
            json: true,
            ..Opts::default()
        },
    )
    .unwrap();
}
