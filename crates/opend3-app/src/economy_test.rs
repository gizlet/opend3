//! Exercise the packaged rules, independently of the CASC coverage scan. A
//! decoder passing is insufficient if the simulation cannot consume its rows.
use opend3_sim::items::{
    try_roll_item_for_slot, AffixDef, AffixKind, CraftRecipe, CraftingMaterials, DerivedStats,
    DropPolicy, EquipSlot, GemDef, GemRecipe, Inventory, ItemAffix, ItemInstance, ItemRarity,
    ItemTemplate, SetCatalog,
};
use opend3_sim::save::SaveData;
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

/// Consume each authored choice in order, including all the modifiers of a
/// multi-attribute row. Empty source slots cannot claim a random replacement.
fn verify_slots(
    item: &ItemInstance,
    t: &ItemTemplate,
    affixes: &[AffixDef],
) -> Result<(usize, usize), String> {
    let mut used = Vec::new();
    let mut cursor = t.intrinsic.len();
    for slot in &t.affix_slots {
        let mut choices = affixes
            .iter()
            .filter(|a| {
                slot.accepts(
                    a,
                    &t.affix_slots,
                    item.rarity,
                    t.item_level,
                    &t.type_hashes,
                    &t.intrinsic,
                ) && (matches!(a.group, 0 | -1) || !used.contains(&a.group))
            })
            .peekable();
        if choices.peek().is_none() {
            continue;
        }
        let found = choices
            .find(|a| {
                !a.modifiers.is_empty()
                    && item
                        .affixes
                        .get(cursor..cursor + a.modifiers.len())
                        .is_some_and(|values| {
                            values.iter().zip(&a.modifiers).all(|(v, m)| {
                                v.kind == m.kind
                                    && (m.min..=m.max).contains(&v.value)
                                    && v.power_sno
                                        == if m.kind.targets_power() { m.param } else { -1 }
                            })
                        })
            })
            .ok_or_else(|| format!("{} slot {} missing eligible grouped roll", t.id, slot.index))?;
        cursor += found.modifiers.len();
        used.push(found.group);
    }
    Ok((cursor, used.len()))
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
        || !t.supports_rarity(item.rarity)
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
    let (start, _) = verify_slots(item, t, affixes)?;
    for af in &item.affixes[start..] {
        let valid = affixes.iter().any(|d| {
            !t.affix_slots.iter().any(|s| s.matches(d))
                && (d.ilvl_min..=d.ilvl_max).contains(&item.item_level)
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

/// Assemble only actual templates, advancing through each reachable piece
/// threshold. A save carries the individual items, never cached set bonuses.
fn verify_sets(sets: &SetCatalog, items: &HashMap<&str, &ItemTemplate>) -> Result<usize, String> {
    let mut rng = 1729;
    let mut checked = 0;
    for (&id, tiers) in &sets.tiers {
        let mut slots = [false; opend3_sim::items::EQUIP_SLOT_COUNT];
        let mut gear = Vec::new();
        for (template, &(group, slot)) in &sets.members {
            if group != id {
                continue;
            }
            let Some(&t) = items.get(template.as_str()) else {
                return Err(format!("missing set member {template}"));
            };
            if !t.usable || t.slot != slot || t.rarity_hint != ItemRarity::Set {
                return Err(format!("invalid set member {template}"));
            }
            let actual = if matches!(slot, EquipSlot::Ring1 | EquipSlot::Ring2) {
                if slots[EquipSlot::Ring1 as usize] {
                    EquipSlot::Ring2
                } else {
                    EquipSlot::Ring1
                }
            } else {
                slot
            };
            if !std::mem::replace(&mut slots[actual as usize], true) {
                gear.push(t);
            }
        }
        let level = gear
            .iter()
            .map(|t| u32::from(t.item_level.max(t.req_level)))
            .max()
            .ok_or("no equippable set members")?;
        let mut inv = Inventory::new();
        let mut expected = Vec::new();
        for (i, t) in gear.into_iter().enumerate() {
            let it = try_roll_item_for_slot(
                &mut rng,
                inv.alloc_uid(),
                level,
                t.slot,
                ItemRarity::Set,
                std::slice::from_ref(t),
                &[],
            )
            .ok_or_else(|| format!("{}: could not roll set member", t.id))?;
            let uid = it.uid;
            if !inv.add_to_bag(it)
                || sets.active_affixes(&inv, level) != expected
                || inv.equip_from_bag_at_level(0, level).is_none()
                || sets.count(&inv, level, id) != i + 1
            {
                return Err(format!("set {id}: invalid activation at piece {}", i + 1));
            }
            let Some(tier) = tiers.iter().find(|t| usize::from(t.pieces) == i + 1) else {
                if sets.active_affixes(&inv, level) != expected {
                    return Err(format!("set {id}: premature bonus"));
                }
                continue;
            };
            let old_len = expected.len();
            expected.extend(tier.modifiers.iter().map(|m| ItemAffix {
                kind: m.kind,
                value: m.min,
                power_sno: if m.kind.targets_power() { m.param } else { -1 },
            }));
            let mut save = SaveData::from_json(r#"{"area_id":"test"}"#)?;
            save.level = level;
            save.inventory = inv.clone();
            let mut restored = SaveData::from_json(&save.to_json())?.inventory;
            if restored != inv || sets.active_affixes(&restored, level) != expected {
                return Err(format!("set {id}: save changed pieces or effects"));
            }
            let slot = EquipSlot::ALL
                .into_iter()
                .find(|&s| restored.equipped_at(s).is_some_and(|x| x.uid == uid))
                .ok_or("set piece missing after equip")?;
            if !restored.unequip_slot(slot)
                || sets.active_affixes(&restored, level) != expected[..old_len]
            {
                return Err(format!("set {id}: bonus remained after removing a piece"));
            }
            checked += 1;
        }
    }
    if checked != sets.tiers.values().map(Vec::len).sum::<usize>() {
        return Err("unreachable set tier".into());
    }
    Ok(checked)
}

pub fn verify(
    policy: &DropPolicy,
    items: &[ItemTemplate],
    affixes: &[AffixDef],
    recipes: &[CraftRecipe],
    gems: &[GemDef],
    combines: &[GemRecipe],
    sets: &SetCatalog,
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
    let tiers = verify_sets(sets, &table)?;
    let members = sets.members.len();
    let mut intrinsic_rows = 0;
    let mut shield_rows = 0;
    let mut ranged_rows = 0;
    let mut group_rng = 7331;
    let mut grouped_items = 0;
    let mut group_slots = 0;
    let mut group_rolls = 0;
    for t in items.iter().filter(|t| !t.affix_slots.is_empty()) {
        let level = u32::from(t.item_level.max(t.req_level));
        let it = try_roll_item_for_slot(
            &mut group_rng,
            1,
            level,
            t.slot,
            t.rarity_hint,
            std::slice::from_ref(t),
            affixes,
        )
        .ok_or_else(|| format!("{}: group template did not roll", t.id))?;
        verify_intrinsic(&it, t)?;
        group_slots += t.affix_slots.len();
        group_rolls += verify_slots(&it, t, affixes)?.1;
        grouped_items += 1;
    }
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
        if t.ranged_kind().is_some() {
            // Use only the intrinsic prefix, with a second instance of the
            // same base gear as the control. The class flag is never rolled.
            let mut rolled = instance.clone();
            rolled.affixes.truncate(t.intrinsic.len());
            let mut inv = Inventory::new();
            if !inv.add_to_bag(rolled) || inv.equip_from_bag_at_level(0, level).is_none() {
                return Err(format!("{}: failed to equip ranged item", t.id));
            }
            let stats = DerivedStats::compute(level, &inv, -1);
            let gear = inv.equipped[t.slot as usize]
                .as_mut()
                .ok_or("ranged item in wrong slot")?;
            let sockets = opend3_sim::items::open_sockets(gear);
            gear.affixes.clear();
            if DerivedStats::compute(level, &inv, -1) == stats && sockets == 0 {
                return Err(format!(
                    "{}: ranged modifiers did not affect equipment",
                    t.id
                ));
            }
            ranged_rows += 1;
        }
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
        let Some(t) = items.iter().find(|t| t.usable && t.supports_rarity(rarity)) else {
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
    let mut special_rolls = 0;
    let mut special_unavailable = 0;
    let mut special_rng = 35165;
    let mut rolled = 0;
    let mut offered = 0;
    for level in 1..=70 {
        for slot in EquipSlot::ALL {
            for rarity in [ItemRarity::Set, ItemRarity::Legendary] {
                let expected = items.iter().any(|t| {
                    let ring = |s| matches!(s, EquipSlot::Ring1 | EquipSlot::Ring2);
                    t.usable
                        && t.rarity_hint == rarity
                        && u32::from(t.req_level) <= level
                        && u32::from(t.item_level) <= level + 3
                        && (slot == t.slot || ring(slot) && ring(t.slot))
                });
                let reward =
                    try_roll_item_for_slot(&mut special_rng, 1, level, slot, rarity, items, &[]);
                if expected != reward.is_some() {
                    return Err(format!(
                        "level {level} {slot:?}: {rarity:?} availability mismatch"
                    ));
                }
                if let Some(item) = reward {
                    if item.rarity != rarity
                        || table
                            .get(item.template_id.as_str())
                            .is_none_or(|t| t.rarity_hint != rarity)
                        || (rarity == ItemRarity::Set
                            && !sets.members.is_empty()
                            && !sets.members.contains_key(&item.template_id))
                    {
                        return Err(format!("{}: unexpected unique template", item.template_id));
                    }
                    special_rolls += 1;
                } else {
                    special_unavailable += 1;
                }
            }
        }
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
    println!("PASS --test-economy | catalog_items={} affixes={} rolls={rolled} offers={offered} crafted={} upgrades={upgrades} combines={} socket_checks={effects} intrinsic_rows={intrinsic_rows} salvage_tiers={salvage_tiers} shields={shield_rows} set_members={members} set_tiers={tiers} ranged_intrinsics={ranged_rows} special_rolls={special_rolls} unavailable={special_unavailable} grouped_items={grouped_items} group_slots={group_slots} group_rolls={group_rolls}",items.len(),affixes.len(),recipes.len(),combines.len());
    Ok(())
}
