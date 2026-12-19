//! `opend3 coverage`: report how much of each act the engine can build from data alone.

use std::time::Instant;

use opend3_formats::casc::CascArchive;
use opend3_pack::model::coverage::{act_coverage, render_json, render_text, CoverageSpec};
use opend3_pack::model::DataModel;

use crate::Opts;

pub(crate) fn run_coverage(arc: &CascArchive, opts: &Opts) -> Result<(), String> {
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
    if opts.json {
        println!("{}", render_json(&rows));
    } else {
        print!("{}", render_text(&rows, opts.verbose));
    }
    Ok(())
}
