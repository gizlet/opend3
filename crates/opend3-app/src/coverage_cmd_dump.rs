//! `opend3 coverage --sno <power>`: dump a power's tag maps with referenced SNO names.

use opend3_formats::casc::CascArchive;
use opend3_formats::power::{Power, TagValue};

pub(crate) fn dump_power(arc: &CascArchive, sno: i32) -> Result<(), String> {
    let raw = arc.read_sno(sno).map_err(|e| e.to_string())?;
    let p = Power::parse(&raw).map_err(|e| e.to_string())?;
    println!("Power {} `{}`", sno, arc.sno_name(sno).unwrap_or("?"));
    let show = |label: &str, tags: &[opend3_formats::power::TagEntry]| {
        for t in tags {
            let v = match &t.value {
                TagValue::Sno(s) => format!(
                    "sno {s} {}",
                    arc.toc_entry(*s)
                        .map(|e| format!("{}:{}", e.group, e.name))
                        .unwrap_or_default()
                ),
                TagValue::Formula { text, .. } => format!("formula `{text}`"),
                other => format!("{other:?}"),
            };
            println!("  {label} 0x{:06x} {v}", t.id);
        }
    };
    show("gen", &p.general_tags);
    for (i, r) in p.rune_tags.iter().enumerate() {
        show(&format!("r{i}"), r);
    }
    Ok(())
}
