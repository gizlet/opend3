//! Exercise the packaged rules, independently of the CASC coverage scan. A
//! decoder passing is insufficient if the simulation cannot consume its rows.
use opend3_sim::items::{
    try_roll_item_for_slot, AffixDef, AffixKind, CraftRecipe, CraftingMaterials, DerivedStats,
    DropPolicy, EquipSlot, GemDef, GemRecipe, Inventory, ItemInstance, ItemRarity, ItemTemplate,
};
use std::collections::HashMap;

fn verify_intrinsic(item: &ItemInstance, template: &ItemTemplate) -> Result<(), String> {
    let count = template.intrinsic.len();
    let ok = item.affixes.len() >= count
        && template.intrinsic.iter().zip(&item.affixes).all(|(m, a)| {
            m.kind == a.kind
                && (m.min..=m.max).contains(&a.value)
                && a.power_sno == if m.kind.targets_power() { m.param } else { -1 }
        });
    if !ok {
        return Err(format!(
            "{}: missing or out-of-range intrinsic attribute",
            template.id
        ));
    }
    Ok(())
}

fn verify_roll(
    item: &ItemInstance,
    level: u32,
    table: &HashMap<&str, &ItemTemplate>,
    affixes: &[AffixDef],
) -> Result<(), String> {
    let t = table
        .get(item.template_id.as_str())
        .ok_or_else(|| format!("unknown template {}", item.template_id))?;
    if !t.usable
        || item.item_level != t.item_level
        || u32::from(item.req_level) > level
        || item.dmg_min != t.dmg_min
        || item.dmg_max != t.dmg_max.max(t.dmg_min)
        || !(t.armor..=t.armor + t.armor_delta).contains(&item.armor)
    {
        return Err(format!(
            "{}: base stats or level do not match the catalog",
            t.id
        ));
    }
    verify_intrinsic(item, t)?;
    for af in &item.affixes[t.intrinsic.len()..] {
        let valid = affixes.iter().any(|d| {
            (d.ilvl_min..=d.ilvl_max).contains(&item.item_level)
                && (!d.legendary_only || item.rarity >= ItemRarity::Set)
                && (d.item_types.is_empty()
                    || d.item_types.iter().any(|ty| t.type_hashes.contains(ty)))
                && if d.modifiers.is_empty() {
                    d.kind == af.kind && (d.min..=d.max).contains(&af.value)
                } else {
                    d.modifiers.iter().any(|m| {
                        m.kind == af.kind
                            && (!m.kind.targets_power() || m.param == af.power_sno)
                            && (m.min..=m.max).contains(&af.value)
                    })
                }
        });
        if !valid {
            return Err(format!("{}: {:?} outside eligible affix ranges", t.id, af));
        }
    }
    Ok(())
}

pub fn verify(
    policy: &DropPolicy,
    items: &[ItemTemplate],
    affixes: &[AffixDef],
    recipes: &[CraftRecipe],
    gems: &[GemDef],
    combines: &[GemRecipe],
) -> Result<(), String> {
    if items.is_empty()
        || affixes.is_empty()
        || recipes.is_empty()
        || gems.is_empty()
        || combines.is_empty()
    {
        return Err("incomplete economy tables".into());
    }
    let mut rng = 7743317;
    let table: HashMap<_, _> = items.iter().map(|t| (t.id.as_str(), t)).collect();
    if table.len() != items.len() {
        return Err("duplicate item ids".into());
    }
    let mut intrinsic_rows = 0;
    let mut shield_rows = 0;
    let mut intrinsic_rng = 1619;
    for t in items.iter().filter(|t| !t.intrinsic.is_empty()) {
        let level = u32::from(t.item_level.max(t.req_level));
        let instance = try_roll_item_for_slot(
            &mut intrinsic_rng,
            1,
            level,
            t.slot,
            t.rarity_hint,
            std::slice::from_ref(t),
            affixes,
        )
        .ok_or_else(|| format!("{}: intrinsic template did not roll", t.id))?;
        verify_roll(&instance, level, &table, affixes)?;
        if t.intrinsic.iter().any(|m| m.kind.is_shield()) {
            let block = instance
                .shield_block()
                .ok_or_else(|| format!("{}: incomplete shield", t.id))?;
            let expected = instance
                .affixes
                .iter()
                .filter(|m| {
                    matches!(
                        m.kind,
                        AffixKind::BlockChancePct | AffixKind::ShieldBlockChancePct
                    )
                })
                .map(|m| m.value)
                .sum::<f32>();
            let mut inv = Inventory::new();
            if !inv.add_to_bag(instance) || inv.equip_from_bag_at_level(0, level).is_none() {
                return Err(format!("{}: failed to equip shield", t.id));
            }
            let stats = DerivedStats::compute(level, &inv, -1);
            if stats.shield_block != Some(block) || stats.block_chance != expected {
                return Err(format!("{}: shield roll changed on equip", t.id));
            }
            shield_rows += 1;
        }
        intrinsic_rows += 1;
    }
    let mut salvage_tiers = 0;
    for rarity in [
        ItemRarity::Common,
        ItemRarity::Magic,
        ItemRarity::Rare,
        ItemRarity::Set,
        ItemRarity::Legendary,
    ] {
        let Some(t) = items
            .iter()
            .find(|t| t.usable && (t.rarity_hint == rarity || t.rarity_hint < ItemRarity::Set))
        else {
            return Err("no salvage input".into());
        };
        let level = u32::from(t.item_level.max(t.req_level));
        let Some(input) = try_roll_item_for_slot(
            &mut intrinsic_rng,
            1,
            level,
            t.slot,
            rarity,
            std::slice::from_ref(t),
            affixes,
        ) else {
            return Err("salvage input unavailable".into());
        };
        let mut inv = Inventory::new();
        inv.materials = CraftingMaterials::default();
        if !inv.add_to_bag(input) {
            return Err("salvage input rejected".into());
        }
        let (_, received) = inv.salvage_with_policy(0, policy).ok_or("salvage failed")?;
        if !inv.bag.is_empty()
            || received != policy.salvage_yield(rarity)
            || inv.materials != received
        {
            return Err("salvage payout mismatch".into());
        }
        salvage_tiers += 1;
    }
    let mut rolled = 0;
    let mut offered = 0;
    for level in 1..=70 {
        for elite in [false, true] {
            for _ in 0..4 {
                if let Some(item) = policy.roll_drop(&mut rng, rolled, level, elite, items, affixes)
                {
                    verify_roll(&item, level, &table, affixes)?;
                    rolled += 1;
                }
            }
        }
        for item in policy.roll_vendor_stock(&mut rng, level, items, affixes) {
            verify_roll(&item, level, &table, affixes)?;
            offered += 1;
        }
    }
    if rolled == 0 || offered == 0 {
        return Err("no eligible rolls or vendor stock".into());
    }
    let mut bad = Vec::new();
    let mut upgrades = 0;
    'recipes: for r in recipes {
        let mut inv = Inventory::new();
        inv.gold = r.gold_cost;
        inv.materials = CraftingMaterials {
            reusable_parts: r.parts_cost,
            arcane_dust: r.dust_cost,
            veiled_crystal: r.crystal_cost,
            forgotten_soul: r.soul_cost,
            deaths_breath: r.breath_cost,
        };
        for (id, n) in &r.gem_cost {
            inv.add_gems(id, *n);
        }
        let lvl = table
            .get(r.result.as_str())
            .map_or(r.level, |t| r.level.max(t.req_level));
        for (id, count) in &r.equipment_cost {
            let Some(&t) = table.get(id.as_str()) else {
                bad.push(format!("{}: unknown input {id}", r.id));
                continue 'recipes;
            };
            let seed_level = u32::from(t.req_level.max(t.item_level));
            for _ in 0..*count {
                let Some(input) = try_roll_item_for_slot(
                    &mut rng,
                    inv.alloc_uid(),
                    seed_level,
                    t.slot,
                    t.rarity_hint,
                    std::slice::from_ref(t),
                    affixes,
                ) else {
                    bad.push(format!("{}: cannot roll input {id}", r.id));
                    continue 'recipes;
                };
                if input.template_id != *id || !inv.add_to_bag(input) {
                    bad.push(format!("{}: cannot supply input {id}", r.id));
                    continue 'recipes;
                }
            }
        }
        let output_uid = inv.next_uid;
        match inv.craft(r, lvl.into(), items, affixes, &mut rng) {
            Ok(it)
                if it.template_id == r.result
                    && it.uid == output_uid
                    && inv.bag.as_slice() == std::slice::from_ref(&it)
                    && inv.materials == CraftingMaterials::default()
                    && inv.gold == 0
                    && inv.gems.is_empty() =>
            {
                let template = table
                    .get(it.template_id.as_str())
                    .ok_or("missing crafted template")?;
                verify_intrinsic(&it, template)?;
                upgrades += usize::from(!r.equipment_cost.is_empty());
            }
            Ok(_) => bad.push(format!("{}: output or payment mismatch", r.id)),
            Err(e) => bad.push(format!("{}: {e}", r.id)),
        }
    }
    for r in combines {
        let mut inv = Inventory::new();
        inv.gold = r.gold;
        inv.materials.deaths_breath = r.breath_cost;
        inv.add_gems(&r.from, r.count);
        inv.combine_gems_at_level(r, r.level.into(), r.level)
            .map_err(|e| format!("{}: {e}", r.id))?;
        if inv.gem_count(&r.to) != 1
            || inv.gem_count(&r.from) != 0
            || inv.gold != 0
            || inv.materials.deaths_breath != 0
        {
            return Err(format!("bad combine {}", r.id));
        }
    }
    let mut effects = 0;
    for g in gems {
        for slot in [EquipSlot::Weapon, EquipSlot::Helm, EquipSlot::Chest] {
            let t = items
                .iter()
                .find(|t| t.slot == slot && t.usable)
                .ok_or("missing socket template")?;
            let values = g
                .effects_for(slot, &t.type_hashes)
                .ok_or_else(|| format!("{} has no effect for {slot:?}", g.id))?;
            if values.is_empty() {
                return Err(format!("empty socket effect {}", g.id));
            }
            effects += 1;
        }
    }
    if !bad.is_empty() {
        return Err(format!(
            "{} of {} recipes failed: {}",
            bad.len(),
            recipes.len(),
            bad.iter().take(12).cloned().collect::<Vec<_>>().join(", ")
        ));
    }
    println!("PASS --test-economy | catalog_items={} affixes={} rolls={rolled} offers={offered} crafted={} upgrades={upgrades} combines={} socket_checks={effects} intrinsic_rows={intrinsic_rows} salvage_tiers={salvage_tiers} shields={shield_rows}",items.len(),affixes.len(),recipes.len(),combines.len());
    Ok(())
}
