//! `opend3 coverage --sno <power>`: dump a power's tag maps with referenced SNO names.

use opend3_formats::casc::CascArchive;
use opend3_formats::power::{Power, TagValue};

pub(crate) fn dump_power(arc: &CascArchive, sno: i32) -> Result<(), String> {
    let raw = arc.read_sno(sno).map_err(|e| e.to_string())?;
    if arc.toc_entry(sno).map(|e| e.group) == Some(opend3_formats::SnoGroup::StringList as i32) {
        let sl = opend3_formats::stringlist::StringList::parse(&raw).map_err(|e| e.to_string())?;
        let mut m: Vec<_> = sl.to_map().into_iter().collect();
        m.sort();
        println!("StringList {} `{}`", sno, arc.sno_name(sno).unwrap_or("?"));
        for (k, v) in m {
            println!("  {k} = {v}");
        }
        return Ok(());
    }
    let group = arc.toc_entry(sno).map(|e| e.group);
    if group == Some(opend3_formats::SnoGroup::SoundBank as i32) {
        let base = arc.read_sno_base(sno).unwrap_or_else(|_| raw.clone());
        let sb = opend3_formats::soundbank::SoundBank::parse(&base).map_err(|e| e.to_string())?;
        println!("SoundBank {} `{}`", sno, arc.sno_name(sno).unwrap_or("?"));
        for e in &sb.entries {
            println!(
                "  #{} {} codec={} bytes={} sub={}",
                e.index,
                e.name,
                e.codec,
                e.encoded_bytes,
                arc.has_sub(sno, e.index)
            );
        }
        return Ok(());
    }
    if group == Some(opend3_formats::SnoGroup::Sound as i32) {
        let s = opend3_formats::soundbank::Sound::parse(&raw).map_err(|e| e.to_string())?;
        println!("Sound {} `{}`", sno, arc.sno_name(sno).unwrap_or("?"));
        for p in &s.permutations {
            println!("  bank {} sample {}", p.soundbank_sno, p.sample_name);
        }
        return Ok(());
    }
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
