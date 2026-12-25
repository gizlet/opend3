//! Diablo-style modal overlays (Inventory & Stats, Blacksmith, Merchant) and
//! world-projected ground drop labels, Town NPC badges, and toast notifications.

use std::collections::HashMap;

use opend3_pack::{npc_role, PackedGizmo, PackedPortal, PackedTownNpc, PackedWorldNode};
use opend3_render::hud::HudRenderer;
use opend3_render::math::{project_to_screen, Mat4};
use opend3_sim::combat::{CombatWorld, SoundEvent, WorldPropKind};
use opend3_sim::items::{
    CraftRecipe, DropKind, EquipSlot, ItemCompareDelta, ItemInstance, ItemRarity,
    BACKPACK_CAPACITY, EQUIP_SLOT_COUNT,
};
use opend3_sim::quest::{LoreEntry, QuestLog};
use opend3_sim::skills::{HeroClass, PassiveSpec, ACTIVE_SKILL_SLOTS};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiPanel {
    None,
    Inventory,
    Blacksmith,
    Merchant,
    Skills,
    Quests,
    Dialogue,
    Title,
    WorldMap,
}

fn salvage_summary(g: opend3_sim::items::CraftingMaterials) -> String {
    [
        (g.reusable_parts, "零件"),
        (g.arcane_dust, "奥尘"),
        (g.veiled_crystal, "水晶"),
        (g.forgotten_soul, "遗忘之魂"),
        (g.deaths_breath, "死亡之息"),
    ]
    .into_iter()
    .filter(|(amount, _)| *amount > 0)
    .map(|(amount, name)| format!("+{amount}{name}"))
    .collect::<Vec<_>>()
    .join(" ")
}

impl UiPanel {
    pub fn parse(s: &str) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "inv" | "inventory" | "bag" => Self::Inventory,
            "bs" | "blacksmith" | "smith" => Self::Blacksmith,
            "merch" | "merchant" | "shop" | "vendor" => Self::Merchant,
            "skills" | "skill" | "passive" | "passives" | "class" | "classes" | "hero" => {
                Self::Skills
            }
            "quests" | "quest" | "log" | "lore" => Self::Quests,
            "dialogue" | "dialog" | "conv" => Self::Dialogue,
            "title" | "menu" | "select" | "start" => Self::Title,
            "map" | "worldmap" | "waypoint" | "wp" => Self::WorldMap,
            _ => Self::None,
        }
    }
}

pub struct UiState {
    pub panel: UiPanel,
    /// `0` = primary tab (Bag / Salvage / Buy / Skills / Quests), `1` = secondary tab.
    pub tab: u8,
    pub cursor: usize,
    /// Target active skill slot (`0..4`) inside `UiPanel::Skills` tab 0.
    pub skill_slot: usize,
    /// Selected radial wheel equipment slot (`0..EQUIP_SLOT_COUNT`) inside `UiPanel::Inventory`.
    pub wheel_slot: usize,
    pub recipes: Vec<CraftRecipe>,
    /// Artisan the `Blacksmith` panel serves: `0` blacksmith, `1` jeweler.
    pub artisan: u8,
    pub vendor_stock: Vec<ItemInstance>,
    pub vendor_level: u32,
    pub has_save: bool,
    pub confirm_new_game: bool,
    pub pending_class_switch: Option<HeroClass>,
    pub pending_area_teleport: Option<String>,
    pub pending_new_game_intro: Option<HeroClass>,
    pub world_nodes: Vec<PackedWorldNode>,
    pub journal_lengths: [usize; 2],
    rng: u64,
}

impl UiState {
    pub fn new() -> Self {
        Self {
            panel: UiPanel::None,
            tab: 0,
            cursor: 0,
            skill_slot: 0,
            wheel_slot: 0,
            recipes: Vec::new(),
            artisan: 0,
            vendor_stock: Vec::new(),
            vendor_level: 0,
            has_save: false,
            confirm_new_game: false,
            pending_class_switch: None,
            pending_area_teleport: None,
            pending_new_game_intro: None,
            world_nodes: Vec::new(),
            journal_lengths: [0; 2],
            rng: 0x517C_C1B7_2722_0A95,
        }
    }

    pub fn is_open(&self) -> bool {
        self.panel != UiPanel::None
    }

    pub fn open(&mut self, panel: UiPanel, world: &mut CombatWorld) {
        self.panel = panel;
        self.tab = 0;
        self.cursor = 0;
        self.confirm_new_game = false;
        if panel == UiPanel::Merchant && self.vendor_level != world.hero.level {
            self.vendor_stock = world.drop_policy.roll_vendor_stock(
                &mut self.rng,
                world.hero.level,
                &world.item_templates,
                &world.affix_defs,
            );
            self.vendor_level = world.hero.level;
        }
        if panel == UiPanel::Blacksmith {
            self.refresh_artisan_rows(world);
        }
        if panel != UiPanel::None {
            world.sound_events.push(SoundEvent::UiOpen);
        }
    }

    pub fn close(&mut self) {
        self.panel = UiPanel::None;
        self.confirm_new_game = false;
    }

    pub fn move_cursor(&mut self, dx: i32, dy: i32, world: &CombatWorld) {
        if self.panel == UiPanel::Inventory {
            if self.tab == 0 {
                let delta = dx + dy;
                if delta != 0 {
                    self.wheel_slot = ((self.wheel_slot as i32) + delta)
                        .rem_euclid(WHEEL_SLOTS.len() as i32)
                        as usize;
                    self.cursor = 0;
                }
                return;
            } else if self.tab == 1 && dx < 0 {
                self.tab = 0;
                self.cursor = 0;
                return;
            }
        }
        if self.panel == UiPanel::Skills && self.tab == 0 && dx != 0 {
            self.skill_slot =
                ((self.skill_slot as i32) + dx).rem_euclid(ACTIVE_SKILL_SLOTS as i32) as usize;
            if dy == 0 {
                return;
            }
        }
        let len = self.active_list_len(world);
        if len == 0 {
            self.cursor = 0;
            return;
        }
        let cols: i32 = match (self.panel, self.tab) {
            (UiPanel::Blacksmith, 0) | (UiPanel::Merchant, 1) => 4,
            (UiPanel::Inventory, 2) => 2,
            (UiPanel::WorldMap, _) => 2,
            _ => 1,
        };
        let next = if self.panel == UiPanel::Title {
            (self.cursor as i32 + dx + dy * cols).rem_euclid(len as i32)
        } else {
            (self.cursor as i32 + dx + dy * cols).clamp(0, (len as i32) - 1)
        };
        self.cursor = next as usize;
        self.confirm_new_game = false;
        if self.panel == UiPanel::Title {
            self.pending_class_switch = Some(HeroClass::from_index(self.cursor));
        }
    }

    pub fn toggle_tab(&mut self, world: &mut CombatWorld) {
        self.tab = if self.panel == UiPanel::Skills {
            (self.tab + 1) % 3
        } else if self.panel == UiPanel::Inventory {
            if self.tab == 2 {
                0
            } else {
                2
            }
        } else {
            1 - self.tab
        };
        self.cursor = if self.panel == UiPanel::Skills && self.tab == 2 {
            world.hero.class as usize
        } else {
            0
        };
        if self.panel == UiPanel::Blacksmith {
            self.refresh_artisan_rows(world);
        }
        world.sound_events.push(SoundEvent::UiClick);
    }

    /// Rows of the artisan panel: blacksmith recipes, or the jeweler's socket (tab 0) and
    /// gem combine (tab 1) actions, all from data.
    pub fn refresh_artisan_rows(&mut self, world: &CombatWorld) {
        if self.artisan == 0 {
            self.recipes = available_recipes(&world.craft_recipes, world.hero.level, 0);
        } else {
            self.recipes = jeweler_rows(world, self.tab);
        }
        self.cursor = self.cursor.min(self.recipes.len().saturating_sub(1));
    }

    pub fn confirm(&mut self, world: &mut CombatWorld) {
        if self.panel == UiPanel::Blacksmith && self.artisan == 1 {
            self.confirm_jeweler(world);
            return;
        }
        match (self.panel, self.tab) {
            (UiPanel::Inventory, 0) => {
                let slot = WHEEL_SLOTS[self.wheel_slot % WHEEL_SLOTS.len()];
                let matches = bag_indices_for_slot(world, slot);
                if !matches.is_empty() {
                    self.tab = 1;
                    self.cursor = 0;
                    world.sound_events.push(SoundEvent::UiClick);
                    return;
                } else if world.hero.inventory.unequip_slot(slot) {
                    world.hero.recompute_stats(&world.exp_table);
                    world.sound_events.push(SoundEvent::ItemEquip);
                    world.push_toast(
                        format!("已卸下：{}", slot.label_zh()),
                        [0.85, 0.85, 0.85, 1.0],
                    );
                }
            }
            (UiPanel::Inventory, 1) => {
                let slot = WHEEL_SLOTS[self.wheel_slot % WHEEL_SLOTS.len()];
                let matches = bag_indices_for_slot(world, slot);
                if let Some(&bag_idx) = matches.get(self.cursor) {
                    if let Some(name) = world
                        .hero
                        .inventory
                        .equip_from_bag_at_level(bag_idx, world.hero.level)
                    {
                        world.hero.recompute_stats(&world.exp_table);
                        world.sound_events.push(SoundEvent::ItemEquip);
                        world.push_toast(format!("已装备：{name}"), [0.95, 0.85, 0.45, 1.0]);
                    }
                    let rem = bag_indices_for_slot(world, slot);
                    if rem.is_empty() {
                        self.tab = 0;
                        self.cursor = 0;
                    } else {
                        self.cursor = self.cursor.min(rem.len() - 1);
                    }
                }
            }
            (UiPanel::Inventory, 2) => {
                if let Some(name) = world
                    .hero
                    .inventory
                    .equip_from_bag_at_level(self.cursor, world.hero.level)
                {
                    world.hero.recompute_stats(&world.exp_table);
                    world.sound_events.push(SoundEvent::ItemEquip);
                    world.push_toast(format!("已装备：{name}"), [0.95, 0.85, 0.45, 1.0]);
                }
            }
            (UiPanel::Blacksmith, 0) => {
                if let Some((name, g)) = world
                    .hero
                    .inventory
                    .salvage_with_policy(self.cursor, &world.drop_policy)
                {
                    world.sound_events.push(SoundEvent::ItemEquip);
                    world.push_toast(
                        format!("分解 {name} {}", salvage_summary(g)),
                        [0.45, 0.88, 1.0, 1.0],
                    );
                }
            }
            (UiPanel::Blacksmith, 1) => {
                if let Some(recipe) = self.recipes.get(self.cursor).cloned() {
                    match world.hero.inventory.craft(
                        &recipe,
                        world.hero.level,
                        &world.item_templates,
                        &world.affix_defs,
                        &mut self.rng,
                    ) {
                        Ok(item) => {
                            let col = item.rarity.color_rgba();
                            let name = item.display_name();
                            world.sound_events.push(SoundEvent::ItemDrop(item.rarity));
                            world.push_toast(format!("锻造成功：{name}"), col);
                        }
                        Err(msg) => world.push_toast(msg, [1.0, 0.35, 0.3, 1.0]),
                    }
                }
            }
            (UiPanel::Merchant, 0) => {
                if let Some(item) = self.vendor_stock.get(self.cursor).cloned() {
                    match world.hero.inventory.buy_item(&item) {
                        Ok(name) => {
                            let col = item.rarity.color_rgba();
                            world.sound_events.push(SoundEvent::GoldPickup);
                            world.push_toast(format!("购买：{name}"), col);
                        }
                        Err(msg) => world.push_toast(msg, [1.0, 0.35, 0.3, 1.0]),
                    }
                }
            }
            (UiPanel::Merchant, 1) => {
                if let Some((name, val)) = world.hero.inventory.sell_from_bag(self.cursor) {
                    world.sound_events.push(SoundEvent::GoldPickup);
                    world.push_toast(format!("出售 {name} (+{val} 金币)"), [1.0, 0.86, 0.3, 1.0]);
                }
            }
            (UiPanel::Skills, 0) => {
                if let Some(name) = world
                    .hero
                    .equip_skill_from_pool(self.skill_slot, self.cursor)
                {
                    world.sound_events.push(SoundEvent::ItemEquip);
                    world.push_toast(
                        format!("槽位 {} 已装备：{name}", self.skill_slot + 1),
                        [0.95, 0.85, 0.45, 1.0],
                    );
                }
            }
            (UiPanel::Skills, 1) => {
                if let Some(p) = world.hero.passive_pool.get(self.cursor).cloned() {
                    if let Some(on) = world.hero.toggle_passive(p.power_sno) {
                        world.hero.recompute_stats(&world.exp_table.clone());
                        world.sound_events.push(SoundEvent::ItemEquip);
                        world.push_toast(
                            format!("{}被动：{}", if on { "启用" } else { "卸下" }, p.name),
                            [0.48, 0.92, 0.66, 1.0],
                        );
                    }
                }
            }
            (UiPanel::Skills, 2) => {
                let cls = HeroClass::from_index(self.cursor);
                if cls != world.hero.class {
                    self.pending_class_switch = Some(cls);
                    world.sound_events.push(SoundEvent::LevelUp);
                }
            }
            (UiPanel::Title, _) => {
                let chosen = HeroClass::from_index(self.cursor);
                self.pending_class_switch = Some(chosen);
                if !self.has_save {
                    self.pending_new_game_intro = Some(chosen);
                }
                self.panel = UiPanel::None;
                world.sound_events.push(SoundEvent::QuestUpdate);
            }
            (UiPanel::WorldMap, _) => {
                if let Some(node) = self.world_nodes.get(self.cursor) {
                    self.pending_area_teleport = Some(node.id.clone());
                    self.panel = UiPanel::None;
                    world.sound_events.push(SoundEvent::QuestUpdate);
                }
            }
            _ => {}
        }
        let len = self.active_list_len(world);
        if len == 0 {
            self.cursor = 0;
        } else {
            self.cursor = self.cursor.min(len - 1);
        }
    }

    pub fn salvage_bulk(&mut self, world: &mut CombatWorld) {
        if !matches!(self.panel, UiPanel::Inventory | UiPanel::Blacksmith) {
            return;
        }
        let (n, g) = world
            .hero
            .inventory
            .salvage_bulk_with_policy(&world.drop_policy);
        if n > 0 {
            world.sound_events.push(SoundEvent::ItemEquip);
            world.push_toast(
                format!("批量分解 {n} 件 {}", salvage_summary(g)),
                [0.45, 0.88, 1.0, 1.0],
            );
            self.cursor = self
                .cursor
                .min(world.hero.inventory.bag.len().saturating_sub(1));
        } else {
            world.push_toast("没有可分解的白/蓝装", [0.8, 0.8, 0.8, 1.0]);
        }
    }

    fn active_list_len(&self, world: &CombatWorld) -> usize {
        if self.panel == UiPanel::Blacksmith && self.artisan == 1 {
            return self.recipes.len();
        }
        match (self.panel, self.tab) {
            (UiPanel::None, _) => 0,
            (UiPanel::Inventory, 0) => WHEEL_SLOTS.len(),
            (UiPanel::Inventory, 1) => {
                bag_indices_for_slot(world, WHEEL_SLOTS[self.wheel_slot % WHEEL_SLOTS.len()]).len()
            }
            (UiPanel::Inventory, 2) | (UiPanel::Blacksmith, 0) | (UiPanel::Merchant, 1) => {
                world.hero.inventory.bag.len()
            }
            (UiPanel::Blacksmith, 1) => self.recipes.len(),
            (UiPanel::Merchant, 0) => self.vendor_stock.len(),
            (UiPanel::Skills, 0) => world.hero.skill_pool.len(),
            (UiPanel::Skills, 1) => world.hero.passive_pool.len(),
            (UiPanel::Skills, 2) => HeroClass::ALL.len(),
            (UiPanel::Quests, 0 | 1) => self.journal_lengths[self.tab as usize],
            (UiPanel::Title, _) => HeroClass::ALL.len(),
            (UiPanel::WorldMap, _) => self.world_nodes.len(),
            _ => 0,
        }
    }
}

fn draw_switch_prompt_badge(
    hud: &mut HudRenderer,
    cx: f32,
    cy: f32,
    r: f32,
    key: &str,
    scale: f32,
) {
    let sc = scale * 0.56;
    let kw = hud.measure_text(key, sc);
    let kh = hud.text_height(sc);
    if key.len() == 1 {
        let (fill, rim) = match key {
            "A" => ([38, 28, 18, 248], [234, 192, 98, 255]),
            "B" => ([48, 20, 20, 248], [220, 102, 92, 250]),
            "X" => ([20, 32, 46, 248], [122, 182, 242, 250]),
            "Y" => ([24, 38, 26, 248], [138, 212, 126, 250]),
            _ => ([28, 24, 26, 248], [198, 174, 128, 245]),
        };
        hud.circle_disc(cx, cy, r + 1.3, 16, [6, 5, 8, 240]);
        hud.circle_disc(cx, cy, r, 16, fill);
        hud.circle_ring(cx, cy, r - 1.1, r + 0.7, 16, rim);
        hud.text(
            cx - kw * 0.5 + 0.6,
            cy - kh * 0.5 + 0.4,
            sc,
            key,
            [6, 4, 6, 230],
        );
        hud.text(
            cx - kw * 0.5,
            cy - kh * 0.5 - 0.4,
            sc,
            key,
            [255, 246, 224, 255],
        );
    } else {
        let ph = (r * 2.0).max(kh + 3.0);
        let hr = ph * 0.5;
        let core_w = (kw + 3.0).max(8.0 * scale);
        let x0 = cx - core_w * 0.5;
        let y0 = cy - hr;
        hud.circle_disc(x0, cy, hr + 1.0, 12, [6, 5, 8, 236]);
        hud.circle_disc(x0 + core_w, cy, hr + 1.0, 12, [6, 5, 8, 236]);
        hud.rect(x0, y0 - 1.0, core_w, ph + 2.0, [6, 5, 8, 236]);
        hud.circle_disc(x0, cy, hr - 0.2, 12, [34, 30, 34, 246]);
        hud.circle_disc(x0 + core_w, cy, hr - 0.2, 12, [34, 30, 34, 246]);
        hud.rect_grad_v(
            x0,
            y0 + 0.2,
            core_w,
            ph - 0.4,
            [52, 46, 48, 248],
            [22, 18, 22, 248],
        );
        hud.rect(x0, y0, core_w, 1.0, [182, 156, 108, 228]);
        hud.rect(x0, y0 + ph - 1.0, core_w, 1.0, [112, 92, 62, 210]);
        hud.text(
            cx - kw * 0.5 + 0.6,
            cy - kh * 0.5 + 0.4,
            sc,
            key,
            [6, 4, 6, 230],
        );
        hud.text(
            cx - kw * 0.5,
            cy - kh * 0.5 - 0.4,
            sc,
            key,
            [246, 238, 222, 255],
        );
    }
}

/// Centered Nintendo Switch controller prompt bar with sculpted circular/pill button badges.
fn draw_footer_legend(hud: &mut HudRenderer, cx: f32, cy: f32, items: &[(&str, &str)], scale: f32) {
    let sc = scale * 0.62;
    let th = hud.text_height(sc);
    let r = (6.6 * scale).max(5.5);
    let gap = 11.0 * scale;
    let mut total_w = 0.0f32;
    let mut widths = Vec::with_capacity(items.len());
    for &(key, label) in items {
        let bw = if key.len() == 1 {
            r * 2.0
        } else {
            (hud.measure_text(key, scale * 0.56) + 3.0).max(8.0 * scale) + r * 2.0
        };
        let lw = hud.measure_text(label, sc);
        let item_w = bw + 4.5 * scale + lw;
        widths.push((bw, item_w));
        total_w += item_w;
    }
    if items.len() > 1 {
        total_w += gap * (items.len() - 1) as f32;
    }
    let mut x = cx - total_w * 0.5;
    for (idx, &(key, label)) in items.iter().enumerate() {
        let (bw, item_w) = widths[idx];
        draw_switch_prompt_badge(hud, x + bw * 0.5, cy, r, key, scale);
        hud.text(
            x + bw + 4.5 * scale + 0.8,
            cy - th * 0.5 + 0.6,
            sc,
            label,
            [6, 4, 6, 235],
        );
        hud.text(
            x + bw + 4.5 * scale,
            cy - th * 0.5 - 0.2,
            sc,
            label,
            [222, 210, 182, 245],
        );
        x += item_w + gap;
    }
}

/// Sculpted Diablo III gothic divider using CASC `TooltipStripeThin` / `Objective_DividerLine`.
fn draw_gothic_divider(
    hud: &mut HudRenderer,
    ui_sprites: &HashMap<String, [f32; 4]>,
    x: f32,
    y: f32,
    w: f32,
    scale: f32,
) {
    if draw_menu_sprite(
        hud,
        ui_sprites,
        "menu:obj_divider",
        x,
        y,
        w,
        (7.0 * scale).max(5.0),
        [238, 212, 158, 215],
    ) {
        return;
    }
    if draw_menu_sprite(
        hud,
        ui_sprites,
        "menu:tt_stripe",
        x,
        y,
        w,
        (8.0 * scale).max(6.0),
        [226, 198, 146, 195],
    ) {
        return;
    }
    hud.rect_grad_h(
        x,
        y + 2.0,
        w * 0.5,
        1.2,
        [142, 108, 56, 20],
        [198, 158, 86, 210],
    );
    hud.rect_grad_h(
        x + w * 0.5,
        y + 2.0,
        w * 0.5,
        1.2,
        [198, 158, 86, 210],
        [142, 108, 56, 20],
    );
}

/// Sculpted gothic list row using Blizzard `LoreButton_*` / `BattleNetHeroSelect_Base*` + soft bevel.
#[allow(clippy::too_many_arguments)]
fn draw_gothic_row(
    hud: &mut HudRenderer,
    ui_sprites: &HashMap<String, [f32; 4]>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    selected: bool,
    accent: [u8; 4],
) {
    let key = if selected {
        "menu:quest_row_sel"
    } else {
        "menu:quest_row"
    };
    let tint = if selected {
        [255, 240, 210, 255]
    } else {
        [196, 186, 174, 235]
    };
    if !draw_menu_sprite(hud, ui_sprites, key, x, y, w, h, tint) {
        let (top, bot) = if selected {
            ([64, 42, 24, 242], [36, 22, 14, 246])
        } else {
            ([26, 21, 19, 224], [15, 12, 13, 232])
        };
        hud.rect_grad_v(x, y, w, h, top, bot);
        hud.rect_outline(
            x,
            y,
            w,
            h,
            if selected { 1.4 } else { 0.9 },
            if selected {
                [238, 196, 104, 245]
            } else {
                [82, 66, 44, 185]
            },
        );
    } else if selected {
        hud.rect_grad_h(
            x + 2.0,
            y + 2.0,
            w - 4.0,
            h - 4.0,
            [accent[0], accent[1], accent[2], 46],
            [accent[0], accent[1], accent[2], 10],
        );
    }
    if selected {
        hud.rect(x + 2.0, y + 3.0, 2.8, (h - 6.0).max(2.0), accent);
    }
}

/// Sculpted Diablo III right-hand detail card with obsidian vertical gradient + filigree caps.
#[allow(clippy::too_many_arguments)]
fn draw_detail_card(
    hud: &mut HudRenderer,
    ui_sprites: &HashMap<String, [f32; 4]>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    header_glow: Option<[u8; 4]>,
    scale: f32,
) {
    hud.rect_grad_v(x, y, w, h, [22, 17, 16, 238], [11, 9, 11, 244]);
    if let Some(hc) = header_glow {
        hud.rect_grad_v(
            x + 2.0,
            y + 2.0,
            w - 4.0,
            (46.0 * scale).min(h * 0.4),
            [hc[0], hc[1], hc[2], 62],
            [hc[0], hc[1], hc[2], 0],
        );
    }
    hud.rect_outline(x, y, w, h, 1.4, [116, 90, 52, 224]);
    hud.rect_outline(x + 2.0, y + 2.0, w - 4.0, h - 4.0, 0.8, [52, 38, 24, 180]);
    let cap_h = (16.0 * scale).min(h * 0.12);
    draw_menu_sprite(
        hud,
        ui_sprites,
        "menu:tt_top",
        x - 2.0,
        y - 5.0 * scale,
        w + 4.0,
        cap_h,
        [242, 226, 192, 235],
    );
    draw_menu_sprite(
        hud,
        ui_sprites,
        "menu:tt_bot",
        x - 2.0,
        y + h - cap_h + 5.0 * scale,
        w + 4.0,
        cap_h,
        [232, 214, 180, 215],
    );
}

/// Carved CASC inventory slot with official rarity aura & glowing selection frame.
#[allow(clippy::too_many_arguments)]
fn draw_rarity_slot(
    hud: &mut HudRenderer,
    ui_sprites: &HashMap<String, [f32; 4]>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    rarity: Option<ItemRarity>,
    selected: bool,
) {
    if !draw_menu_sprite(
        hud,
        ui_sprites,
        "menu:inv_slot",
        x,
        y,
        w,
        h,
        [230, 224, 216, 245],
    ) {
        hud.rect_grad_v(x, y, w, h, [24, 20, 18, 228], [13, 11, 12, 236]);
        hud.rect_outline(x, y, w, h, 1.0, [74, 58, 38, 195]);
    }
    if let Some(r) = rarity {
        let qkey = match r {
            ItemRarity::Magic => Some("menu:qual_magic"),
            ItemRarity::Rare => Some("menu:qual_rare"),
            ItemRarity::Legendary => Some("menu:qual_leg"),
            ItemRarity::Set => Some("menu:qual_set"),
            ItemRarity::Common => None,
        };
        if let Some(k) = qkey {
            draw_menu_sprite(
                hud,
                ui_sprites,
                k,
                x + 1.0,
                y + 1.0,
                w - 2.0,
                h - 2.0,
                [255, 255, 255, 235],
            );
        }
    }
    if selected
        && !draw_menu_sprite(
            hud,
            ui_sprites,
            "menu:inv_select",
            x - 1.5,
            y - 1.5,
            w + 3.0,
            h + 3.0,
            [255, 238, 176, 255],
        )
    {
        hud.rect_outline(x, y, w, h, 1.8, [255, 232, 138, 255]);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_gothic_nameplate(
    hud: &mut HudRenderer,
    cx: f32,
    by: f32,
    text: &str,
    sc: f32,
    fg: [u8; 4],
    border: [u8; 4],
    near_prompt: bool,
    scale: f32,
    sw: f32,
) -> (f32, f32, f32, f32) {
    let tw = hud.measure_text(text, sc);
    let th = hud.text_height(sc);
    let badge_r = (6.8 * scale).round().max(5.5);
    let left_pad = if near_prompt {
        badge_r * 2.0 + 9.0
    } else {
        8.0
    };
    let bw = tw + left_pad + 8.0;
    let bh = th + 7.0;
    let bx = (cx - bw * 0.5).clamp(6.0, (sw - bw - 6.0).max(6.0));
    let top_a = if near_prompt { 226 } else { 184 };
    let bot_a = if near_prompt { 240 } else { 206 };
    // Subtle drop shadow + smoked obsidian vertical gradient (no harsh neon wireframe box)
    hud.rect(bx + 1.5, by + 2.0, bw, bh, [3, 2, 4, 115]);
    hud.rect_grad_v(bx, by, bw, bh, [22, 17, 16, top_a], [9, 7, 9, bot_a]);
    let rim_col = if near_prompt {
        [
            ((border[0] as u16 + 216) / 2) as u8,
            ((border[1] as u16 + 178) / 2) as u8,
            ((border[2] as u16 + 96) / 2) as u8,
            220,
        ]
    } else {
        [136, 112, 72, 148]
    };
    // Tapered horizontal bronze top/bottom trim instead of bright neon 4-sided box
    hud.rect_grad_h(
        bx,
        by,
        bw * 0.5,
        1.2,
        [rim_col[0], rim_col[1], rim_col[2], 40],
        rim_col,
    );
    hud.rect_grad_h(
        bx + bw * 0.5,
        by,
        bw * 0.5,
        1.2,
        rim_col,
        [rim_col[0], rim_col[1], rim_col[2], 40],
    );
    hud.rect_grad_h(
        bx,
        by + bh - 1.2,
        bw * 0.5,
        1.2,
        [rim_col[0], rim_col[1], rim_col[2], 30],
        [
            rim_col[0],
            rim_col[1],
            rim_col[2],
            rim_col[3].saturating_sub(45),
        ],
    );
    hud.rect_grad_h(
        bx + bw * 0.5,
        by + bh - 1.2,
        bw * 0.5,
        1.2,
        [
            rim_col[0],
            rim_col[1],
            rim_col[2],
            rim_col[3].saturating_sub(45),
        ],
        [rim_col[0], rim_col[1], rim_col[2], 30],
    );
    if near_prompt {
        draw_switch_prompt_badge(hud, bx + badge_r + 4.0, by + bh * 0.5, badge_r, "A", scale);
    }
    hud.text(bx + left_pad + 1.0, by + 4.0, sc, text, [4, 3, 5, 235]);
    hud.text(bx + left_pad, by + 3.0, sc, text, fg);
    (bx, by, bw, bh)
}

#[allow(clippy::too_many_arguments)]
pub fn draw_world_overlays(
    hud: &mut HudRenderer,
    ui_sprites: &HashMap<String, [f32; 4]>,
    world: &CombatWorld,
    qlog: &QuestLog,
    town_npcs: &[PackedTownNpc],
    gizmos: &[PackedGizmo],
    portals: &[PackedPortal],
    vp: &Mat4,
    sw: f32,
    sh: f32,
    scale: f32,
    now_sec: f64,
    hide_labels: bool,
) {
    let hpos = world.hero.pos;
    let bob = (now_sec as f32 * 3.4).sin() * 2.4 * scale;
    if !hide_labels {
        // Only draw the action hint on the target that an A press would select.
        use crate::world::{can_interact, find_nearby_portal, interaction_at, Interaction};
        let enabled = can_interact(world);
        let nearest = enabled
            .then(|| world.nearest_item_drop(hpos, 14.))
            .flatten();
        let can_reach = enabled && (nearest.is_none() || world.hero.inventory.is_bag_full());
        let focus = can_reach
            .then(|| interaction_at(town_npcs, gizmos, &world.area_id, hpos, qlog))
            .flatten();
        let near_prop = (can_reach && focus.is_none())
            .then(|| world.nearest_interact_prop(hpos, 15.5))
            .flatten();
        let portal = (can_reach && focus.is_none() && near_prop.is_none())
            .then(|| find_nearby_portal(portals, hpos, 17.5))
            .flatten();
        // Town NPC overhead nameplates: skip off-screen / HUD-colliding NPCs instead of clamping onto the orb!
        for npc in town_npcs {
            if npc.area_id != world.area_id || !crate::world::npc_visible(npc, qlog) {
                continue;
            }
            if let Some([sx, sy]) = project_to_screen(
                vp,
                [npc.pos[0], npc.pos[1], npc.pos[2] + 10.2],
                sw as u32,
                sh as u32,
            ) {
                let near = matches!(focus, Some(Interaction::Npc(n)) if std::ptr::eq(n,npc));
                let sc = scale * 0.68;
                let th = hud.text_height(sc);
                let by_raw = sy - th - 6.0;
                let in_hud_corner = sx < 280.0 * scale && by_raw > sh - 134.0 * scale;
                let in_mm_corner = sx > sw - 132.0 * scale && by_raw < 118.0 * scale;
                if !near
                    && (sx < 24.0 * scale
                        || sx > sw - 24.0 * scale
                        || by_raw < 44.0 * scale
                        || by_raw > sh - 112.0 * scale
                        || in_hud_corner
                        || in_mm_corner)
                {
                    continue;
                }
                let label = if npc.title.is_empty() {
                    npc.name.clone()
                } else {
                    format!("{} · {}", npc.name, npc.title)
                };
                let by = by_raw.clamp(44.0 * scale, sh - 116.0 * scale);
                let (fg, border) = match npc.role {
                    npc_role::BLACKSMITH => ([255, 218, 134, 252], [198, 152, 74, 210]),
                    npc_role::MERCHANT => ([168, 236, 188, 252], [116, 178, 132, 200]),
                    _ => ([248, 230, 158, 252], [196, 164, 82, 210]),
                };
                let (bx, by, bw, _bh) =
                    draw_gothic_nameplate(hud, sx, by, &label, sc, fg, border, near, scale, sw);
                if let Some(mark) = qlog.npc_marker(&npc.id) {
                    let qcx = bx + bw * 0.5;
                    if mark == '!' {
                        if let Some(&uv) = ui_sprites.get("menu:quest_alert") {
                            let sz = (22.0 * scale).round();
                            hud.menu_sprite(
                                qcx - sz * 0.5,
                                by - sz - 2.0 + bob,
                                sz,
                                sz,
                                uv,
                                [255, 255, 255, 255],
                            );
                        } else {
                            let msc = scale * 1.4;
                            let mw = hud.measure_text("!", msc);
                            let mh = hud.text_height(msc);
                            hud.text(
                                qcx - mw * 0.5 + 1.0,
                                by - mh - 1.0 + bob,
                                msc,
                                "!",
                                [12, 8, 4, 240],
                            );
                            hud.text(
                                qcx - mw * 0.5,
                                by - mh - 2.0 + bob,
                                msc,
                                "!",
                                [255, 224, 62, 255],
                            );
                        }
                    } else {
                        let ms = mark.to_string();
                        let msc = scale * 1.35;
                        let mw = hud.measure_text(&ms, msc);
                        let mh = hud.text_height(msc);
                        hud.text(
                            qcx - mw * 0.5 + 1.0,
                            by - mh - 1.0 + bob,
                            msc,
                            &ms,
                            [12, 8, 4, 240],
                        );
                        hud.text(
                            qcx - mw * 0.5,
                            by - mh - 2.0 + bob,
                            msc,
                            &ms,
                            [255, 224, 62, 255],
                        );
                    }
                }
            }
        }

        // Interactive quest gizmos
        for gz in gizmos {
            if gz.area_id != world.area_id {
                continue;
            }
            if !qlog.wants_gizmo(&gz.id) && !qlog.wants_destruction(&gz.area_id, &gz.id) {
                continue;
            }
            if let Some([sx, sy]) = project_to_screen(
                vp,
                [gz.pos[0], gz.pos[1], gz.pos[2] + 9.5],
                sw as u32,
                sh as u32,
            ) {
                let near = matches!(focus, Some(Interaction::Gizmo(g)) if std::ptr::eq(g,gz));
                let sc = scale * 0.68;
                let th = hud.text_height(sc);
                let by = (sy - th - 6.0).clamp(44.0 * scale, sh - 102.0 * scale);
                let (fg, border) = ([255, 226, 98, 255], [224, 184, 72, 225]);
                let (bx, by, bw, _bh) =
                    draw_gothic_nameplate(hud, sx, by, &gz.name, sc, fg, border, near, scale, sw);
                if let Some(&uv) = ui_sprites.get("menu:quest_alert") {
                    let sz = (19.0 * scale).round();
                    hud.menu_sprite(
                        bx + bw * 0.5 - sz * 0.5,
                        by - sz - 1.0 + bob,
                        sz,
                        sz,
                        uv,
                        [255, 255, 255, 255],
                    );
                }
            }
        }

        // Interactive area portals / doors / stairs
        for pt in portals {
            let d2 = (pt.pos[0] - hpos[0]).powi(2) + (pt.pos[1] - hpos[1]).powi(2);
            if d2 > 95.0 * 95.0 {
                continue;
            }
            if let Some([sx, sy]) = project_to_screen(
                vp,
                [pt.pos[0], pt.pos[1], pt.pos[2] + 9.0],
                sw as u32,
                sh as u32,
            ) {
                let near = portal.is_some_and(|p| std::ptr::eq(p, pt));
                let sc = scale * 0.66;
                let tw = hud.measure_text(&pt.label, sc);
                let th = hud.text_height(sc);
                let bw = tw + if near { 26.0 } else { 14.0 };
                let bh = th + 6.0;
                let top_safe = 56.0 * scale;
                let bot_safe = sh - 104.0 * scale;
                let bx_est = sx - bw * 0.5;
                let by_raw = sy - th - 5.0;
                if !near
                    && (by_raw < top_safe
                        || by_raw + bh > bot_safe
                        || (bx_est + bw > sw - 172.0 * scale && by_raw < 212.0 * scale))
                {
                    continue;
                }
                let by = by_raw.clamp(top_safe, (bot_safe - bh).max(top_safe));
                let (fg, border) = if near {
                    ([246, 236, 206, 255], [222, 184, 102, 232])
                } else {
                    ([182, 214, 234, 235], [134, 156, 172, 165])
                };
                draw_gothic_nameplate(hud, sx, by, &pt.label, sc, fg, border, near, scale, sw);
            }
        }

        // Interactive chests & shrines
        for (pi, p) in world.interact_props.iter().enumerate() {
            if p.opened || matches!(p.kind, WorldPropKind::Destructible { .. }) {
                continue;
            }
            let d2 = (p.pos[0] - hpos[0]).powi(2) + (p.pos[1] - hpos[1]).powi(2);
            if d2 > 68.0 * 68.0 {
                continue;
            }
            if let Some([sx, sy]) = project_to_screen(
                vp,
                [p.pos[0], p.pos[1], p.pos[2] + 7.5],
                sw as u32,
                sh as u32,
            ) {
                let is_near = near_prop == Some(pi);
                let sc = scale * 0.64;
                let tw = hud.measure_text(&p.label, sc);
                let th = hud.text_height(sc);
                let bw = tw + if is_near { 26.0 } else { 14.0 };
                let bh = th + 6.0;
                let top_safe = 56.0 * scale;
                let bot_safe = sh - 104.0 * scale;
                let by_raw = sy - th - 5.0;
                let bx_est = (sx - bw * 0.5).clamp(8.0, (sw - bw - 8.0).max(8.0));
                if !is_near
                    && (by_raw < top_safe
                        || by_raw + bh > bot_safe
                        || (bx_est + bw > sw - 178.0 * scale && by_raw < 238.0 * scale))
                {
                    continue;
                }
                let by = by_raw.clamp(top_safe, (bot_safe - bh).max(top_safe));
                let col = match p.kind {
                    WorldPropKind::Chest { rare: true } => [255, 218, 72, 255],
                    WorldPropKind::Chest { rare: false } => [228, 198, 118, 235],
                    WorldPropKind::Shrine(sk) => rgba_u8(sk.color_rgba()),
                    WorldPropKind::Destructible { .. } => [200, 180, 150, 220],
                };
                draw_gothic_nameplate(hud, sx, by, &p.label, sc, col, col, is_near, scale, sw);
            }
        }

        // Ground item labels (highlight closest pickupable drop with circular (A) medallion)
        let mut shown = 0usize;
        for (i, drop) in world.drops.iter().enumerate() {
            let DropKind::Item(ref item) = drop.kind else {
                continue;
            };
            if shown >= 8 && nearest != Some(i) {
                continue;
            }
            let d2 = (drop.pos[0] - hpos[0]).powi(2) + (drop.pos[1] - hpos[1]).powi(2);
            if d2 > 68.0 * 68.0 {
                continue;
            }
            if let Some([sx, sy]) = project_to_screen(
                vp,
                [drop.pos[0], drop.pos[1], drop.pos[2] + 3.2],
                sw as u32,
                sh as u32,
            ) {
                let sc = scale * 0.65;
                let is_near = nearest == Some(i) && !world.hero.inventory.is_bag_full();
                let label = item.display_name();
                let th = hud.text_height(sc);
                let by = (sy - th - 5.0).clamp(42.0 * scale, sh - 96.0 * scale);
                let c = rgba_u8(item.rarity.color_rgba());
                draw_gothic_nameplate(hud, sx, by, &label, sc, c, c, is_near, scale, sw);
                shown += 1;
            }
        }
    }

    // Non-blocking bottom-right NPC portrait voice bar using official Blizzard `Dialog_Base`
    if !hide_labels {
        if let Some(ref vb) = world.voice_banner {
            let fade_in = (vb.age / 0.25).clamp(0.0, 1.0);
            let fade_out = ((vb.max_age - vb.age) / 0.45).clamp(0.0, 1.0);
            let fade = fade_in.min(fade_out);
            if fade > 0.02 {
                let bw = (276.0 * scale).min(sw * 0.48);
                let bh = (60.0 * scale).round();
                let bx = (sw - bw - 10.0 * scale).max(sw * 0.50);
                let by = sh - bh - 10.0 * scale;
                let bg_a = (fade * 228.0) as u8;
                let rim_a = (fade * 238.0) as u8;
                let txt_a = (fade * 252.0) as u8;

                // Clean Switch obsidian-crimson subtitle card (no PC close-[X] artifact)
                hud.rect_grad_v(bx, by, bw, bh, [26, 17, 16, bg_a], [10, 7, 9, bg_a]);
                hud.rect_grad_h(
                    bx,
                    by,
                    bw * 0.55,
                    bh,
                    [74, 24, 18, (fade * 62.0) as u8],
                    [20, 10, 10, 0],
                );
                hud.rect_outline(bx, by, bw, bh, 1.3, [152, 118, 66, rim_a]);
                hud.rect_outline(
                    bx + 2.5,
                    by + 2.5,
                    bw - 5.0,
                    bh - 5.0,
                    0.8,
                    [68, 46, 26, (fade * 170.0) as u8],
                );
                draw_menu_sprite(
                    hud,
                    ui_sprites,
                    "menu:tt_top",
                    bx + 6.0 * scale,
                    by - 4.0 * scale,
                    bw - 12.0 * scale,
                    11.0 * scale,
                    [246, 224, 176, (fade * 215.0) as u8],
                );

                // Circular Blizzard NPC Portrait inside hollow Switch bronze frame
                let pr = (20.0 * scale).round();
                let pcx = bx + 12.0 * scale + pr;
                let pcy = by + bh * 0.5;
                hud.circle_disc(pcx, pcy, pr + 2.0, 24, [12, 9, 10, rim_a]);
                let p_tint = [255, 255, 255, txt_a];
                if let Some(&uv) = ui_sprites.get(vb.portrait_key.as_str()) {
                    hud.menu_sprite(pcx - pr, pcy - pr, pr * 2.0, pr * 2.0, uv, p_tint);
                } else if let Some(&uv) = ui_sprites.get("menu:npc_leah") {
                    hud.menu_sprite(pcx - pr, pcy - pr, pr * 2.0, pr * 2.0, uv, p_tint);
                } else {
                    draw_class_portrait(
                        hud,
                        ui_sprites,
                        world.hero.class,
                        pcx,
                        pcy,
                        pr,
                        [212, 174, 96, rim_a],
                    );
                }
                if !draw_menu_sprite(
                    hud,
                    ui_sprites,
                    "menu:sk_circle_eq",
                    pcx - pr - 3.5 * scale,
                    pcy - pr - 3.5 * scale,
                    (pr + 3.5 * scale) * 2.0,
                    (pr + 3.5 * scale) * 2.0,
                    [236, 202, 132, rim_a],
                ) {
                    hud.circle_ring(pcx, pcy, pr - 1.0, pr + 1.8, 24, [212, 174, 96, rim_a]);
                }

                // Speaker name + subtle glowing voice indicator dots
                let tx = pcx + pr + 10.0 * scale;
                let tw_avail = (bx + bw - tx - 12.0 * scale).max(60.0);
                let sp_sc = scale * 0.72;
                let sp_name = if vb.speaker.is_empty() {
                    "旁白"
                } else {
                    vb.speaker.as_str()
                };
                hud.text(tx + 1.0, by + 9.0 * scale, sp_sc, sp_name, [6, 4, 5, rim_a]);
                hud.text(tx, by + 8.0 * scale, sp_sc, sp_name, [248, 214, 124, txt_a]);

                let dot_x = tx + hud.measure_text(sp_name, sp_sc) + 7.0 * scale;
                let dot_y = by + 14.5 * scale;
                for bi in 0..3 {
                    let ph = (now_sec as f32 * 6.5 + bi as f32 * 1.3).sin() * 0.5 + 0.5;
                    let dr = (1.5 + ph * 1.1) * scale;
                    hud.circle_disc(
                        dot_x + bi as f32 * 5.2 * scale,
                        dot_y,
                        dr,
                        10,
                        [242, 198, 92, (fade * (140.0 + ph * 115.0)) as u8],
                    );
                }

                // Wrapped 2-line Chinese dialogue subtitle
                draw_wrapped_text(
                    hud,
                    tx,
                    by + 23.0 * scale,
                    tw_avail,
                    scale * 0.62,
                    &vb.text,
                    [240, 234, 220, txt_a],
                );
            }
        }
    }

    // Compact toast stack on left above bottom-left Switch orb, buff row & not-ready notice
    let mut ty = if qlog.dialogue.is_empty() {
        sh - 138.0 * scale
    } else {
        sh - 224.0 * scale
    };
    let sc = scale * 0.70;
    for toast in world.toasts.iter().rev() {
        let fade = (1.0 - (toast.age / toast.max_age - 0.7).max(0.0) / 0.3).clamp(0.0, 1.0);
        let tw = hud.measure_text(&toast.text, sc);
        let th = hud.text_height(sc);
        let x = 14.0 * scale;
        let a = (fade * 175.0) as u8;
        let mut c = rgba_u8(toast.color);
        c[3] = (fade * 255.0) as u8;
        hud.rect_grad_h(
            x - 2.0,
            ty - th - 4.0,
            tw + 18.0,
            th + 6.0,
            [10, 8, 9, a],
            [10, 8, 9, 0],
        );
        hud.text(x + 5.0, ty - th - 1.0, sc, &toast.text, c);
        ty -= th + 8.0;
    }

    // Authentic Switch Borderless Quest Tracker cleanly below the top-right circular minimap
    // (zero opaque dark rectangle, zero duplicate title, zero cheesy purple bar!)
    if !hide_labels {
        if let Some(q) = qlog.active_quest() {
            if let Some(step) = qlog.current_step() {
                let qx_w = (162.0 * scale).min(sw * 0.28);
                let qx = sw - qx_w - 10.0 * scale;
                let qy = 104.0 * scale;
                let qsc = scale * 0.66;
                let body = qlog.step_label();
                let show_body = !body.trim().is_empty() && body.trim() != q.title.trim();
                let hint = format!("位置 · {}", area_title(&step.area));

                // Soft feathered radial-right dark scrim only for text contrast (completely borderless)
                hud.rect_grad_h(
                    qx - 22.0 * scale,
                    qy - 5.0 * scale,
                    qx_w + 28.0 * scale,
                    if show_body {
                        68.0 * scale
                    } else {
                        46.0 * scale
                    },
                    [6, 5, 8, 0],
                    [6, 5, 8, 168],
                );

                // Official golden quest alert diamond + gold quest title
                let mut title_x = qx;
                if draw_menu_sprite(
                    hud,
                    ui_sprites,
                    "menu:quest_alert",
                    qx - 1.0 * scale,
                    qy - 2.0 * scale,
                    15.0 * scale,
                    15.0 * scale,
                    [255, 240, 196, 255],
                ) {
                    title_x += 16.0 * scale;
                }
                hud.text(
                    title_x + 1.0,
                    qy + 1.0,
                    qsc * 1.08,
                    &q.title,
                    [6, 4, 6, 240],
                );
                hud.text(title_x, qy, qsc * 1.08, &q.title, [248, 214, 118, 255]);

                // Official golden hairline divider
                draw_gothic_divider(hud, ui_sprites, qx, qy + 14.5 * scale, qx_w, scale);

                let mut cy = qy + 22.0 * scale;
                if show_body {
                    let mut bx = qx + 2.0 * scale;
                    if draw_menu_sprite(
                        hud,
                        ui_sprites,
                        "menu:bullet",
                        bx,
                        cy + 2.5 * scale,
                        8.0 * scale,
                        8.0 * scale,
                        [246, 206, 110, 245],
                    ) {
                        bx += 11.0 * scale;
                    }
                    let used = draw_wrapped_text(
                        hud,
                        bx,
                        cy,
                        (qx + qx_w - bx).max(60.0),
                        qsc * 0.92,
                        &body,
                        [244, 240, 228, 252],
                    );
                    cy += used.max(14.0 * scale) + 3.0 * scale;
                }
                hud.text(
                    qx + 3.0 * scale + 1.0,
                    cy + 1.0,
                    qsc * 0.78,
                    &hint,
                    [6, 4, 6, 235],
                );
                hud.text(
                    qx + 3.0 * scale,
                    cy,
                    qsc * 0.78,
                    &hint,
                    [186, 208, 222, 232],
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn draw_modal_panel(
    hud: &mut HudRenderer,
    ui_sprites: &HashMap<String, [f32; 4]>,
    ui: &UiState,
    world: &CombatWorld,
    qlog: &QuestLog,
    sw: f32,
    sh: f32,
    scale: f32,
) {
    if ui.panel == UiPanel::None {
        return;
    }
    if ui.panel == UiPanel::Title {
        draw_title_overlay(hud, ui_sprites, ui, world, sw, sh, scale);
        return;
    }
    if ui.panel == UiPanel::WorldMap {
        draw_world_map(hud, ui_sprites, ui, world, qlog, sw, sh, scale);
        return;
    }
    if ui.panel == UiPanel::Inventory {
        draw_switch_radial_inventory(hud, ui_sprites, ui, world, sw, sh, scale);
        return;
    }
    if ui.panel == UiPanel::Dialogue {
        if let Some(line) = qlog.current_dialogue_line() {
            let bw = (sw * 0.78).min(680.0);
            let bh = (118.0 * scale).min(sh * 0.30);
            let bx = (sw - bw) * 0.5;
            let by = sh - bh - 92.0 * scale;
            draw_gothic_panel(hud, ui_sprites, bx, by, bw, bh, "", scale);
            let badge_w = (hud.measure_text(&line.speaker, scale * 0.92) + 28.0).max(120.0 * scale);
            let badge_h = 26.0 * scale;
            draw_gothic_button(
                hud,
                ui_sprites,
                bx + 14.0,
                by - badge_h * 0.55,
                badge_w,
                badge_h,
                &line.speaker,
                scale * 0.88,
                true,
                true,
            );
            draw_wrapped_text(
                hud,
                bx + 18.0,
                by + 20.0 * scale,
                bw - 36.0,
                scale * 0.90,
                &line.text,
                [246, 240, 226, 255],
            );
            let voice_tag = if !line.voice_key.is_empty() {
                "♪ "
            } else {
                ""
            };
            let foot = format!(
                "{voice_tag}({}/{})  Enter/A:下一句  Esc/B:跳过",
                qlog.dialogue_idx + 1,
                qlog.dialogue.len().max(1)
            );
            let fw = hud.measure_text(&foot, scale * 0.68);
            hud.text(
                bx + bw - fw - 14.0,
                by + bh - 18.0 * scale,
                scale * 0.68,
                &foot,
                [196, 188, 166, 235],
            );
        }
        return;
    }
    hud.rect(0.0, 0.0, sw, sh, [4, 3, 4, 184]);
    let pw = (sw * 0.92).min(760.0);
    let ph = (sh * 0.88).min(510.0);
    let px = (sw - pw) * 0.5;
    let py = (sh - ph) * 0.5;
    let title = match ui.panel {
        UiPanel::Inventory => "角色与背包",
        UiPanel::Blacksmith if ui.artisan == 1 => "珠宝匠",
        UiPanel::Blacksmith => "铁匠铺",
        UiPanel::Merchant => "商人",
        UiPanel::Skills => "技能与职业",
        UiPanel::Quests => "任务日志与典籍",
        UiPanel::Dialogue | UiPanel::Title | UiPanel::WorldMap | UiPanel::None => "",
    };
    draw_gothic_panel(hud, ui_sprites, px, py, pw, ph, title, scale);

    let sc = scale * 0.72;
    let body_y = py + 31.0 * scale;
    let body_h = ph - 60.0 * scale;

    // Tabs on left + compact gold/materials badge on right (matching Switch top strip)
    let (t0, t1) = match ui.panel {
        UiPanel::Inventory => ("背包", "已装备"),
        UiPanel::Blacksmith if ui.artisan == 1 => ("镶嵌", "合成"),
        UiPanel::Blacksmith => ("分解", "锻造"),
        UiPanel::Merchant => ("购买", "出售"),
        UiPanel::Skills => ("技能", "被动"),
        UiPanel::Quests => ("主线任务", "典籍"),
        UiPanel::Dialogue | UiPanel::Title | UiPanel::WorldMap | UiPanel::None => ("", ""),
    };
    let tab_y = body_y;
    let tab_h = 22.0 * scale;
    let tab_w = if ui.panel == UiPanel::Skills {
        76.0 * scale
    } else {
        88.0 * scale
    };
    draw_tab(
        hud,
        ui_sprites,
        px + 14.0 * scale,
        tab_y,
        tab_w,
        tab_h,
        t0,
        ui.tab == 0,
        sc,
    );
    draw_tab(
        hud,
        ui_sprites,
        px + 20.0 * scale + tab_w,
        tab_y,
        tab_w,
        tab_h,
        t1,
        ui.tab == 1,
        sc,
    );
    if ui.panel == UiPanel::Skills {
        draw_tab(
            hud,
            ui_sprites,
            px + 26.0 * scale + tab_w * 2.0,
            tab_y,
            tab_w,
            tab_h,
            "职业(7)",
            ui.tab == 2,
            sc,
        );
    }

    // Right-aligned gold & crafting material strip with coin icon
    let m = world.hero.inventory.materials;
    let res_line = format!(
        "{} 金币 · {} 零件 · {} 奥尘 · {} 水晶 · {}/{}",
        world.hero.inventory.gold,
        m.reusable_parts,
        m.arcane_dust,
        m.veiled_crystal,
        world.hero.inventory.bag.len(),
        BACKPACK_CAPACITY
    );
    let rsc = scale * 0.62;
    let rw_txt = hud.measure_text(&res_line, rsc);
    let res_x = px + pw - rw_txt - 16.0 * scale;
    if let Some(&guv) = ui_sprites.get("icon:gold") {
        let gsz = 13.0 * scale;
        hud.sprite(
            res_x - gsz - 4.0 * scale,
            tab_y + (tab_h - gsz) * 0.5,
            gsz,
            gsz,
            guv,
            [255, 232, 146, 255],
        );
    }
    hud.text(
        res_x + 0.8,
        tab_y + 5.5 * scale,
        rsc,
        &res_line,
        [6, 4, 5, 235],
    );
    hud.text(
        res_x,
        tab_y + 4.5 * scale,
        rsc,
        &res_line,
        [244, 212, 114, 250],
    );

    let content_y = tab_y + tab_h + 9.0 * scale;
    let content_h = (body_h - tab_h - 14.0 * scale).max(60.0);
    let left_x = px + 14.0 * scale;
    let left_w = pw * 0.55 - 18.0 * scale;
    let right_x = left_x + left_w + 12.0 * scale;
    let right_w = pw - left_w - 40.0 * scale;

    // Left column: grid or list
    let selected_item: Option<&ItemInstance> = match (ui.panel, ui.tab) {
        (UiPanel::Blacksmith, _) if ui.artisan == 1 => {
            draw_recipe_list(
                hud,
                ui_sprites,
                left_x,
                content_y,
                left_w,
                &ui.recipes,
                ui.cursor,
                sc,
            );
            None
        }
        (UiPanel::Inventory, 0) | (UiPanel::Blacksmith, 0) | (UiPanel::Merchant, 1) => {
            draw_bag_grid(
                hud,
                ui_sprites,
                left_x,
                content_y,
                left_w,
                content_h,
                &world.hero.inventory.bag,
                ui.cursor,
                sc,
            );
            world.hero.inventory.bag.get(ui.cursor)
        }
        (UiPanel::Inventory, 1) => {
            draw_equipped_list(
                hud, ui_sprites, left_x, content_y, left_w, world, ui.cursor, sc,
            );
            EquipSlot::from_u8(ui.cursor as u8).and_then(|s| world.hero.inventory.equipped_at(s))
        }
        (UiPanel::Blacksmith, 1) => {
            draw_recipe_list(
                hud,
                ui_sprites,
                left_x,
                content_y,
                left_w,
                &ui.recipes,
                ui.cursor,
                sc,
            );
            None
        }
        (UiPanel::Merchant, 0) => {
            draw_vendor_list(
                hud,
                ui_sprites,
                left_x,
                content_y,
                left_w,
                &ui.vendor_stock,
                ui.cursor,
                sc,
            );
            ui.vendor_stock.get(ui.cursor)
        }
        (UiPanel::Skills, 0) => {
            draw_skill_list(
                hud,
                ui_sprites,
                left_x,
                content_y,
                left_w,
                content_h,
                world,
                ui.cursor,
                ui.skill_slot,
                sc,
            );
            None
        }
        (UiPanel::Skills, 1) => {
            draw_passive_list(
                hud,
                ui_sprites,
                left_x,
                content_y,
                left_w,
                content_h,
                &world.hero.passive_pool,
                &world.hero.equipped_passives,
                ui.cursor,
                sc,
            );
            None
        }
        (UiPanel::Skills, 2) => {
            draw_class_list(
                hud,
                ui_sprites,
                left_x,
                content_y,
                left_w,
                world.hero.class,
                ui.cursor,
                sc,
            );
            None
        }
        (UiPanel::Quests, 0) => {
            draw_quest_steps_list(
                hud, ui_sprites, left_x, content_y, left_w, qlog, ui.cursor, sc,
            );
            None
        }
        (UiPanel::Quests, 1) => {
            draw_lore_list(
                hud, ui_sprites, left_x, content_y, left_w, &qlog.lore, ui.cursor, sc,
            );
            None
        }
        _ => None,
    };

    // Right column: sculpted Diablo III obsidian detail card with filigree caps & rarity wash
    let card_glow = selected_item
        .map(|it| rgba_u8(it.rarity.color_rgba()))
        .or_else(|| {
            (ui.panel == UiPanel::Skills && ui.tab == 0)
                .then(|| {
                    world
                        .hero
                        .skill_pool
                        .get(ui.cursor)
                        .map(|sk| rgba_u8(sk.color))
                })
                .flatten()
        })
        .or_else(|| (ui.panel == UiPanel::Quests).then_some([218, 168, 68, 255]));
    draw_detail_card(
        hud, ui_sprites, right_x, content_y, right_w, content_h, card_glow, scale,
    );
    let mut iy = content_y + 12.0 * scale;
    if ui.panel != UiPanel::Quests {
        let st = world.hero.stats;
        let stat_lines = [
            format!(
                "Lv.{} {} · DPS {:.0} · 生命 {:.0}",
                world.hero.level,
                world.hero.class.name_zh(),
                st.dps,
                st.max_hp
            ),
            format!(
                "护甲 {:.0} · 力{:.0} 敏{:.0} 智{:.0} 体{:.0} · 暴击{:.0}%",
                st.armor,
                st.strength,
                st.dexterity,
                st.intelligence,
                st.vitality,
                st.crit_chance * 100.0
            ),
        ];
        for line in &stat_lines {
            hud.text(
                right_x + 10.0 * scale,
                iy,
                sc * 0.78,
                line,
                [214, 206, 188, 245],
            );
            iy += 14.0 * scale;
        }
        draw_gothic_divider(
            hud,
            ui_sprites,
            right_x + 8.0 * scale,
            iy + 1.0,
            right_w - 16.0 * scale,
            scale,
        );
        iy += 10.0 * scale;
    }

    if let Some(it) = selected_item {
        let col = rgba_u8(it.rarity.color_rgba());
        hud.rect_grad_h(
            right_x + 6.0 * scale,
            iy - 3.0 * scale,
            right_w - 12.0 * scale,
            21.0 * scale,
            [col[0], col[1], col[2], 52],
            [col[0], col[1], col[2], 4],
        );
        hud.rect(
            right_x + 6.0 * scale,
            iy - 3.0 * scale,
            2.5 * scale,
            21.0 * scale,
            col,
        );
        hud.text(
            right_x + 13.0 * scale,
            iy,
            sc * 0.94,
            &it.display_name(),
            col,
        );
        iy += 21.0 * scale;
        let kind = world
            .item_templates
            .iter()
            .find(|t| t.id == it.template_id && t.slot == it.slot)
            .and_then(|t| t.ranged_kind());
        let label = kind.map_or_else(|| it.slot.label_zh(), |k| k.label_zh());
        hud.text(
            right_x + 8.0 * scale,
            iy,
            sc * 0.82,
            &format!("{} · iLv.{}", label, it.item_level),
            [180, 172, 158, 255],
        );
        iy += 14.0 * scale;
        if it.dmg_max > 0.0 {
            hud.text(
                right_x + 8.0 * scale,
                iy,
                sc * 0.86,
                &format!(
                    "伤害 {:.0}-{:.0}  ({:.2}/s)",
                    it.dmg_min, it.dmg_max, it.aps
                ),
                [248, 240, 224, 255],
            );
            iy += 14.0 * scale;
        }
        if it.armor > 0.0 {
            hud.text(
                right_x + 8.0 * scale,
                iy,
                sc * 0.86,
                &format!("护甲 {:.0}", it.armor),
                [248, 240, 224, 255],
            );
            iy += 14.0 * scale;
        }
        for line in item_affix_lines(it, world) {
            hud.text(
                right_x + 8.0 * scale,
                iy,
                sc * 0.82,
                &line,
                [122, 168, 255, 255],
            );
            iy += 13.5 * scale;
        }
        let price_line = if ui.panel == UiPanel::Merchant && ui.tab == 0 {
            format!("售价: {} 金币", it.buy_value())
        } else {
            format!("回收: {} 金币", it.sell_value)
        };
        hud.text(
            right_x + 8.0 * scale,
            iy + 3.0,
            sc * 0.82,
            &price_line,
            [242, 206, 98, 255],
        );
    } else if ui.panel == UiPanel::Blacksmith && ui.artisan == 1 {
        let gems: Vec<String> = world
            .hero
            .inventory
            .gems
            .iter()
            .map(|(g, n)| {
                let name = world
                    .gem_defs
                    .iter()
                    .find(|d| &d.id == g)
                    .map_or(g.as_str(), |d| d.name.as_str());
                format!("{name} ×{n}")
            })
            .collect();
        draw_wrapped_text(
            hud,
            right_x + 8.0 * scale,
            iy,
            right_w - 16.0 * scale,
            sc * 0.82,
            &format!(
                "{}\n宝石  {}",
                ui.recipes
                    .get(ui.cursor)
                    .map_or_else(String::new, |r| format!(
                        "{}\n{}",
                        r.name,
                        recipe_cost(r, world)
                    )),
                if gems.is_empty() {
                    "无".to_string()
                } else {
                    gems.join("、")
                }
            ),
            [226, 208, 168, 255],
        );
    } else if ui.panel == UiPanel::Blacksmith && ui.tab == 1 {
        if let Some(r) = ui.recipes.get(ui.cursor) {
            hud.text(
                right_x + 8.0 * scale,
                iy,
                sc * 0.92,
                &r.name,
                rgba_u8(r.rarity.color_rgba()),
            );
            iy += 18.0 * scale;
            draw_wrapped_text(
                hud,
                right_x + 8.0 * scale,
                iy,
                right_w - 16.0 * scale,
                sc * 0.82,
                &recipe_cost(r, world),
                [226, 208, 168, 255],
            );
        }
    } else if ui.panel == UiPanel::Skills && ui.tab == 0 {
        let sk_opt = world
            .hero
            .skill_pool
            .get(ui.cursor)
            .or_else(|| world.hero.skills.get(ui.skill_slot));
        if let Some(sk) = sk_opt {
            let active_rune = world.hero.skill_runes[ui.skill_slot.min(ACTIVE_SKILL_SLOTS - 1)];
            let (rcol, _, _, _, rel) = sk.rune_style(active_rune);
            let icon_r = 16.0 * scale;
            let has_ic = draw_round_skill_icon(
                hud,
                ui_sprites,
                sk.power_sno,
                right_x + 10.0 * scale + icon_r,
                iy + icon_r,
                icon_r,
                rgba_u8(rcol),
            );
            let tx = if has_ic {
                right_x + 16.0 * scale + icon_r * 2.0
            } else {
                right_x + 8.0 * scale
            };
            hud.text(
                tx,
                iy + 2.0 * scale,
                sc * 0.94,
                &truncate_chars(&sk.name, 11),
                rgba_u8(rcol),
            );
            hud.text(
                tx,
                iy + 17.0 * scale,
                sc * 0.72,
                &format!("{} · Lv.{}", sk.effect.kind_label_zh(), sk.unlock_level),
                [180, 174, 158, 255],
            );
            iy += if has_ic { 36.0 * scale } else { 30.0 * scale };
            let live_mult =
                world
                    .hero
                    .skill_damage_mult(sk, active_rune, sk.effect.base_dmg_mult());
            let delta = sk.cast_delta(active_rune);
            let cast = sk.cast(active_rune);
            let cost_str = if world.hero.uses_discipline(sk) {
                if cast.cost.is_some() {
                    format!("戒律{:.0}", -delta)
                } else {
                    format!("戒律≈{:.0}", -delta)
                }
            } else if let Some(gain) = world.hero.primary_gain(sk, active_rune) {
                let when = if gain.on_hit { "首击" } else { "施放" };
                format!("{when}+{}", gain.amount)
            } else if sk.resource_per_sec > 0.0 {
                format!("耗{:.0}/s", sk.resource_per_sec)
            } else if delta < 0.0 {
                format!("耗{:.0}", -delta)
            } else if cast.first_hit.is_some() {
                format!("命中+{delta:.0}")
            } else if delta > 0.0 {
                format!("+{delta:.0}")
            } else {
                "无消耗".to_string()
            };
            hud.text(
                right_x + 10.0 * scale,
                iy,
                sc * 0.76,
                &format!(
                    "倍率 {:.0}% · {} · 冷却 {:.1}s",
                    live_mult * 100.0,
                    cost_str,
                    cast.cooldown.unwrap_or(sk.cooldown)
                ),
                [246, 212, 112, 255],
            );
            iy += 14.0 * scale;
            let desc_h = draw_wrapped_text(
                hud,
                right_x + 10.0 * scale,
                iy,
                right_w - 20.0 * scale,
                sc * 0.72,
                &sk.desc,
                [228, 222, 208, 255],
            );
            iy += desc_h + 6.0 * scale;
            draw_gothic_divider(
                hud,
                ui_sprites,
                right_x + 8.0 * scale,
                iy,
                right_w - 16.0 * scale,
                scale,
            );
            iy += 9.0 * scale;
            hud.text(
                right_x + 10.0 * scale,
                iy,
                sc * 0.74,
                &format!("槽 {} 符文 · {rel}", ui.skill_slot + 1),
                [248, 216, 128, 255],
            );
            iy += 14.0 * scale;
            for (ri, rname) in sk.rune_names.iter().enumerate() {
                let is_act = active_rune as usize == ri + 1;
                let (rc, _, _, _, rtag) = sk.rune_style((ri + 1) as u8);
                let col = if is_act {
                    [255, 244, 178, 255]
                } else {
                    rgba_u8(rc)
                };
                let rtag_short: String = rtag.chars().take(2).collect();
                let rsz = 13.0 * scale;
                let rkey = if is_act {
                    format!("menu:rune_eq_{}", ri + 1)
                } else {
                    format!("menu:rune_{}", ri + 1)
                };
                let rx = right_x + 10.0 * scale;
                if is_act {
                    hud.rect_grad_h(
                        rx - 2.0,
                        iy - 1.0,
                        right_w - 18.0 * scale,
                        rsz + 2.0,
                        [112, 74, 28, 110],
                        [48, 30, 14, 24],
                    );
                }
                let tx = if draw_menu_sprite(
                    hud,
                    ui_sprites,
                    &rkey,
                    rx,
                    iy - 1.0,
                    rsz,
                    rsz,
                    [255, 255, 255, 255],
                ) {
                    rx + rsz + 5.0 * scale
                } else {
                    rx + 2.0
                };
                hud.text(
                    tx,
                    iy,
                    sc * 0.70,
                    &format!("{} ({})", truncate_chars(rname, 10), rtag_short),
                    col,
                );
                iy += 15.0 * scale;
            }
        }
    } else if ui.panel == UiPanel::Skills && ui.tab == 1 {
        hud.text(
            right_x + 8.0 * scale,
            iy,
            sc * 0.80,
            &format!("已启用被动: {}/4", world.hero.equipped_passives.len()),
            [142, 224, 168, 255],
        );
        iy += 16.0 * scale;
        if let Some(p) = world.hero.passive_pool.get(ui.cursor) {
            hud.text(
                right_x + 8.0 * scale,
                iy,
                sc * 0.94,
                &p.name,
                [248, 222, 138, 255],
            );
            iy += 16.0 * scale;
            hud.text(
                right_x + 8.0 * scale,
                iy,
                sc * 0.76,
                &format!(
                    "Lv.{} · Power #{}{}",
                    p.unlock_level,
                    p.power_sno,
                    if p.rule
                        .and_then(|r| r.grant)
                        .is_some_and(|g| world.hero.inventory.grants_passive(world.hero.level, g))
                    {
                        " · 装备已赋予"
                    } else {
                        ""
                    }
                ),
                [180, 174, 158, 255],
            );
            iy += 15.0 * scale;
            draw_wrapped_text(
                hud,
                right_x + 8.0 * scale,
                iy,
                right_w - 16.0 * scale,
                sc * 0.80,
                &p.desc_zh(),
                [226, 222, 208, 255],
            );
            iy += 36.0 * scale;
        }
        let (pname, pdesc) = world.hero.class.passive_zh();
        hud.text(
            right_x + 8.0 * scale,
            iy,
            sc * 0.78,
            &format!("职业固有 · {pname}"),
            [156, 206, 236, 255],
        );
        draw_wrapped_text(
            hud,
            right_x + 8.0 * scale,
            iy + 14.0 * scale,
            right_w - 16.0 * scale,
            sc * 0.72,
            pdesc,
            [196, 194, 184, 255],
        );
    } else if ui.panel == UiPanel::Skills && ui.tab == 2 {
        let cls = HeroClass::from_index(ui.cursor);
        let (pname, pdesc) = cls.passive_zh();
        let pr = 18.0 * scale;
        let has_p = draw_class_portrait(
            hud,
            ui_sprites,
            cls,
            right_x + 10.0 * scale + pr,
            iy + pr,
            pr,
            rgba_u8(cls.accent_rgba()),
        );
        let tx = if has_p {
            right_x + 16.0 * scale + pr * 2.0
        } else {
            right_x + 8.0 * scale
        };
        hud.text(
            tx,
            iy + 4.0 * scale,
            sc * 0.98,
            cls.name_zh(),
            rgba_u8(cls.accent_rgba()),
        );
        hud.text(
            tx,
            iy + 20.0 * scale,
            sc * 0.76,
            &format!("{} · {}", cls.primary_attr_zh(), cls.resource_name_zh()),
            [226, 214, 186, 255],
        );
        iy += if has_p { 42.0 * scale } else { 35.0 * scale };
        hud.text(
            right_x + 8.0 * scale,
            iy,
            sc * 0.82,
            &format!("被动: {pname}"),
            [142, 220, 168, 255],
        );
        iy += 14.0 * scale;
        draw_wrapped_text(
            hud,
            right_x + 8.0 * scale,
            iy,
            right_w - 16.0 * scale,
            sc * 0.78,
            pdesc,
            [205, 200, 188, 255],
        );
        iy += 38.0 * scale;
        let status = if cls == world.hero.class {
            "当前职业"
        } else {
            "按 Enter / A 切换该职业"
        };
        hud.text(
            right_x + 8.0 * scale,
            iy,
            sc * 0.84,
            status,
            [248, 220, 118, 255],
        );
    } else if ui.panel == UiPanel::Quests && ui.tab == 0 {
        if let Some(q) = qlog.active_quest() {
            // Subtle warm gold header wash for active quest
            hud.rect_grad_h(
                right_x + 6.0 * scale,
                iy - 3.0 * scale,
                right_w - 12.0 * scale,
                28.0 * scale,
                [172, 118, 36, 62],
                [48, 28, 12, 6],
            );
            let mut qtx = right_x + 10.0 * scale;
            if draw_menu_sprite(
                hud,
                ui_sprites,
                "menu:quest_chalice",
                qtx,
                iy - 1.0 * scale,
                24.0 * scale,
                24.0 * scale,
                [255, 238, 196, 255],
            ) {
                qtx += 28.0 * scale;
            }
            hud.text(
                qtx,
                iy + 1.0 * scale,
                sc * 1.02,
                &q.title,
                [255, 226, 118, 255],
            );
            let prog_txt = format!(
                "主线进度 · 第 {} / {} 步",
                (qlog.step_index() + 1).min(q.steps.len().max(1)),
                q.steps.len().max(1)
            );
            hud.text(
                qtx,
                iy + 15.0 * scale,
                sc * 0.66,
                &prog_txt,
                [198, 184, 148, 235],
            );
            iy += 32.0 * scale;
            draw_gothic_divider(
                hud,
                ui_sprites,
                right_x + 8.0 * scale,
                iy,
                right_w - 16.0 * scale,
                scale,
            );
            iy += 10.0 * scale;
            let dh = draw_wrapped_text(
                hud,
                right_x + 10.0 * scale,
                iy,
                right_w - 20.0 * scale,
                sc * 0.80,
                &q.description,
                [238, 198, 134, 250],
            );
            iy += dh + 10.0 * scale;
            draw_gothic_divider(
                hud,
                ui_sprites,
                right_x + 8.0 * scale,
                iy,
                right_w - 16.0 * scale,
                scale,
            );
            iy += 10.0 * scale;
            if let Some(step) = q.steps.get(ui.cursor).or_else(|| qlog.current_step()) {
                let label = if step.id == qlog.step_id {
                    qlog.step_label()
                } else {
                    step.title.clone()
                };
                hud.text(
                    right_x + 10.0 * scale,
                    iy,
                    sc * 0.72,
                    "选中阶段目标",
                    [236, 198, 108, 245],
                );
                iy += 15.0 * scale;
                let sh_used = draw_wrapped_text(
                    hud,
                    right_x + 10.0 * scale,
                    iy,
                    right_w - 20.0 * scale,
                    sc * 0.82,
                    &label,
                    [246, 240, 228, 255],
                );
                iy += sh_used + 6.0 * scale;
                hud.text(
                    right_x + 10.0 * scale,
                    iy,
                    sc * 0.74,
                    &format!("所在区域：{}", area_title(&step.area)),
                    [162, 208, 236, 245],
                );
                iy += 20.0 * scale;
            }
            // Official Quest Reward Header & Icons strip at bottom of Quest detail card
            if let Some(rew) = qlog.rewards {
                if rew.gold_per_step > 0 || rew.xp_per_step > 0 {
                    let rw_y = (iy + 4.0 * scale).max(content_y + content_h - 62.0 * scale);
                    draw_menu_sprite(
                        hud,
                        ui_sprites,
                        "menu:reward_hdr",
                        right_x + 8.0 * scale,
                        rw_y,
                        right_w - 16.0 * scale,
                        18.0 * scale,
                        [242, 224, 188, 225],
                    );
                    hud.text(
                        right_x + 16.0 * scale,
                        rw_y + 3.0 * scale,
                        sc * 0.72,
                        "阶段奖励",
                        [248, 222, 146, 250],
                    );
                    let mut rx_cur = right_x + 14.0 * scale;
                    let rv_y = rw_y + 24.0 * scale;
                    if rew.gold_per_step > 0 {
                        if draw_menu_sprite(
                            hud,
                            ui_sprites,
                            "menu:reward_gold",
                            rx_cur,
                            rv_y - 2.0 * scale,
                            15.0 * scale,
                            15.0 * scale,
                            [255, 242, 186, 255],
                        ) {
                            rx_cur += 19.0 * scale;
                        }
                        let gt = format!("{} 金币", rew.gold_per_step);
                        hud.text(rx_cur, rv_y, sc * 0.76, &gt, [252, 218, 108, 255]);
                        rx_cur += hud.measure_text(&gt, sc * 0.76) + 16.0 * scale;
                    }
                    if rew.xp_per_step > 0 {
                        if draw_menu_sprite(
                            hud,
                            ui_sprites,
                            "menu:reward_xp",
                            rx_cur,
                            rv_y - 2.0 * scale,
                            15.0 * scale,
                            15.0 * scale,
                            [188, 232, 255, 255],
                        ) {
                            rx_cur += 19.0 * scale;
                        }
                        hud.text(
                            rx_cur,
                            rv_y,
                            sc * 0.76,
                            &format!("{} 经验", rew.xp_per_step),
                            [148, 218, 255, 255],
                        );
                    }
                }
            }
        } else {
            hud.text(
                right_x + 10.0 * scale,
                iy,
                sc * 0.90,
                "主线任务已全部完成！",
                [132, 236, 158, 255],
            );
        }
    } else if ui.panel == UiPanel::Quests && ui.tab == 1 {
        if let Some(entry) = qlog.lore.get(ui.cursor) {
            hud.text(
                right_x + 10.0 * scale,
                iy,
                sc * 0.92,
                &entry.title,
                [248, 216, 118, 255],
            );
            iy += 18.0 * scale;
            let excerpt = truncate_chars(&entry.body, 140);
            draw_wrapped_text(
                hud,
                right_x + 10.0 * scale,
                iy,
                right_w - 20.0 * scale,
                sc * 0.74,
                &excerpt,
                [224, 218, 204, 255],
            );
        }
    } else {
        hud.text(
            right_x + 10.0 * scale,
            iy,
            sc * 0.84,
            "未选中物品",
            [150, 144, 134, 255],
        );
    }

    // Bottom Switch sculpted button legend bar
    let footer_y = py + ph - 16.0 * scale;
    let footer: &[(&str, &str)] = match ui.panel {
        UiPanel::Inventory => &[
            ("A", "装卸"),
            ("L1", "子栏"),
            ("R1", "切面板"),
            ("Y", "拆白蓝"),
            ("B", "关闭"),
        ],
        UiPanel::Blacksmith => &[
            ("A", "分解/锻造"),
            ("L1", "子栏"),
            ("Y", "拆白蓝"),
            ("B", "关闭"),
        ],
        UiPanel::Merchant => &[("A", "买卖"), ("L1", "子栏"), ("B", "关闭")],
        UiPanel::Skills => &[
            ("A", "装配"),
            ("Y", "切符文"),
            ("L1", "子栏"),
            ("R1", "切面板"),
            ("B", "关闭"),
        ],
        UiPanel::Quests => &[
            ("L1", "任务/典籍"),
            ("R1", "切面板"),
            ("Start", "存档"),
            ("B", "关闭"),
        ],
        UiPanel::Dialogue | UiPanel::Title | UiPanel::WorldMap | UiPanel::None => &[],
    };
    if !footer.is_empty() {
        draw_footer_legend(hud, px + pw * 0.5, footer_y, footer, scale);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_tab(
    hud: &mut HudRenderer,
    ui_sprites: &HashMap<String, [f32; 4]>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    label: &str,
    active: bool,
    sc: f32,
) {
    let sp_key = if active {
        "menu:btn_red_norm"
    } else {
        "menu:btn_dark"
    };
    let drew = draw_menu_sprite(
        hud,
        ui_sprites,
        sp_key,
        x,
        y,
        w,
        h,
        if active {
            [255, 245, 232, 255]
        } else {
            [185, 180, 175, 225]
        },
    );
    if !drew {
        let bg = if active {
            [82, 24, 20, 240]
        } else {
            [24, 20, 18, 210]
        };
        let rim = if active {
            [230, 184, 88, 255]
        } else {
            [92, 74, 46, 200]
        };
        hud.rect(x, y, w, h, bg);
        hud.rect_outline(x, y, w, h, if active { 1.5 } else { 1.0 }, rim);
    } else if active {
        hud.rect(x + 4.0, y + h - 2.0, w - 8.0, 2.0, [242, 194, 86, 235]);
    }
    let tc = if active {
        [255, 238, 190, 255]
    } else {
        [182, 174, 158, 245]
    };
    let tw = hud.measure_text(label, sc * 0.88);
    let th = hud.text_height(sc * 0.88);
    hud.text(
        x + (w - tw) * 0.5 + 1.0,
        y + (h - th) * 0.5 + 1.0,
        sc * 0.88,
        label,
        [8, 4, 4, 220],
    );
    hud.text(x + (w - tw) * 0.5, y + (h - th) * 0.5, sc * 0.88, label, tc);
}

#[allow(clippy::too_many_arguments)]
fn draw_bag_grid(
    hud: &mut HudRenderer,
    ui_sprites: &HashMap<String, [f32; 4]>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    bag: &[ItemInstance],
    cursor: usize,
    sc: f32,
) {
    const COLS: usize = 4;
    const ROWS: usize = 6;
    let gap = 4.0;
    let cw = (w - gap * (COLS as f32 - 1.0)) / COLS as f32;
    let ch = (h - gap * (ROWS as f32 - 1.0)) / ROWS as f32;
    for i in 0..BACKPACK_CAPACITY {
        let r = i / COLS;
        let c = i % COLS;
        let cx = x + c as f32 * (cw + gap);
        let cy = y + r as f32 * (ch + gap);
        let sel = i == cursor && i < bag.len();
        if let Some(it) = bag.get(i) {
            let col = rgba_u8(it.rarity.color_rgba());
            draw_rarity_slot(hud, ui_sprites, cx, cy, cw, ch, Some(it.rarity), sel);
            let ic_sz = (ch - 8.0).clamp(16.0, 26.0);
            let has_ic = draw_slot_icon(
                hud,
                ui_sprites,
                it.slot,
                cx + 4.0,
                cy + (ch - ic_sz) * 0.5,
                ic_sz,
                col,
            );
            let tx = if has_ic { cx + ic_sz + 6.0 } else { cx + 5.0 };
            let max_chars = if cw < 86.0 { 3 } else { 4 };
            let short = truncate_chars(&it.name, max_chars);
            hud.text(tx + 0.8, cy + 5.0, sc * 0.68, &short, [6, 4, 5, 235]);
            hud.text(tx, cy + 4.2, sc * 0.68, &short, col);
            hud.text(
                tx,
                cy + ch - 13.5 * (sc / 0.72),
                sc * 0.56,
                it.slot.label_zh(),
                [194, 186, 170, 240],
            );
        } else {
            draw_rarity_slot(hud, ui_sprites, cx, cy, cw, ch, None, false);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_equipped_list(
    hud: &mut HudRenderer,
    ui_sprites: &HashMap<String, [f32; 4]>,
    x: f32,
    y: f32,
    w: f32,
    world: &CombatWorld,
    cursor: usize,
    sc: f32,
) {
    let unit = sc / 0.72;
    let rh = 24.0 * unit;
    for (i, slot) in EquipSlot::ALL.iter().enumerate() {
        let ry = y + i as f32 * (rh + 2.5);
        let sel = i == cursor;
        let eq = world.hero.inventory.equipped_at(*slot);
        let accent = eq
            .map(|it| rgba_u8(it.rarity.color_rgba()))
            .unwrap_or([196, 162, 92, 235]);
        draw_gothic_row(hud, ui_sprites, x, ry, w, rh, sel, accent);
        let ic_sz = (rh - 5.0).max(15.0);
        let ic_tint = eq
            .map(|it| rgba_u8(it.rarity.color_rgba()))
            .unwrap_or([132, 124, 112, 210]);
        let has_ic = draw_slot_icon(hud, ui_sprites, *slot, x + 6.0, ry + 2.5, ic_sz, ic_tint);
        let lx = if has_ic { x + ic_sz + 10.0 } else { x + 8.0 };
        hud.text(
            lx,
            ry + 5.0,
            sc * 0.76,
            slot.label_zh(),
            [196, 182, 154, 255],
        );
        if let Some(it) = eq {
            let col = rgba_u8(it.rarity.color_rgba());
            let name = truncate_chars(&it.display_name(), 11);
            hud.text(lx + 46.0 * unit, ry + 5.0, sc * 0.76, &name, col);
        } else {
            hud.text(
                lx + 46.0 * unit,
                ry + 5.0,
                sc * 0.74,
                "— 空 —",
                [118, 112, 102, 255],
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_recipe_list(
    hud: &mut HudRenderer,
    ui_sprites: &HashMap<String, [f32; 4]>,
    x: f32,
    y: f32,
    w: f32,
    recipes: &[CraftRecipe],
    cursor: usize,
    sc: f32,
) {
    let rh = 30.0 * (sc / 0.72);
    let first = cursor
        .saturating_sub(3)
        .min(recipes.len().saturating_sub(8));
    for (i, r) in recipes.iter().enumerate().skip(first).take(8) {
        let ry = y + (i - first) as f32 * (rh + 4.0);
        let sel = i == cursor;
        let col = rgba_u8(r.rarity.color_rgba());
        draw_gothic_row(hud, ui_sprites, x, ry, w, rh, sel, col);
        let ic_sz = (rh - 6.0).max(18.0);
        let has_ic = draw_slot_icon(hud, ui_sprites, r.slot, x + 7.0, ry + 3.0, ic_sz, col);
        hud.text(
            if has_ic { x + ic_sz + 12.0 } else { x + 10.0 },
            ry + 7.5,
            sc * 0.82,
            &r.name,
            col,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_vendor_list(
    hud: &mut HudRenderer,
    ui_sprites: &HashMap<String, [f32; 4]>,
    x: f32,
    y: f32,
    w: f32,
    stock: &[ItemInstance],
    cursor: usize,
    sc: f32,
) {
    let rh = 28.0 * (sc / 0.72);
    for (i, it) in stock.iter().enumerate() {
        let ry = y + i as f32 * (rh + 3.5);
        let sel = i == cursor;
        let col = rgba_u8(it.rarity.color_rgba());
        draw_gothic_row(hud, ui_sprites, x, ry, w, rh, sel, col);
        let ic_sz = (rh - 6.0).max(17.0);
        let has_ic = draw_slot_icon(hud, ui_sprites, it.slot, x + 7.0, ry + 3.0, ic_sz, col);
        hud.text(
            if has_ic { x + ic_sz + 11.0 } else { x + 10.0 },
            ry + 6.5,
            sc * 0.78,
            &truncate_chars(&it.display_name(), 11),
            col,
        );
        let price = format!("{}G", it.buy_value());
        let pw = hud.measure_text(&price, sc * 0.78);
        hud.text(
            x + w - pw - 10.0,
            ry + 6.5,
            sc * 0.78,
            &price,
            [246, 212, 108, 255],
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_menu_sprite(
    hud: &mut HudRenderer,
    ui_sprites: &HashMap<String, [f32; 4]>,
    key: &str,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    color: [u8; 4],
) -> bool {
    if !hud.has_menu_atlas() {
        return false;
    }
    let Some(&uv) = ui_sprites.get(key) else {
        return false;
    };
    hud.menu_sprite(x, y, w, h, uv, color)
}

/// Official Diablo III gothic modal window framed with Blizzard `2DUIWindowCorners`, carved
/// iron-stone bevels, inner crimson filigree line, and Console gold divider flourish.
#[allow(clippy::too_many_arguments)]
fn draw_gothic_panel(
    hud: &mut HudRenderer,
    ui_sprites: &HashMap<String, [f32; 4]>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    title: &str,
    scale: f32,
) {
    // Soft outer drop shadow + rich obsidian-crimson vertical gradient body (not flat pitch-black)
    hud.rect(x - 5.0, y - 4.0, w + 10.0, h + 11.0, [3, 2, 3, 165]);
    hud.rect_grad_v(x, y, w, h, [22, 15, 16, 244], [10, 8, 10, 248]);
    // Subtle dark footer trough at bottom
    hud.rect_grad_v(
        x + 6.0,
        y + h - 28.0 * scale,
        w - 12.0,
        22.0 * scale,
        [14, 10, 11, 210],
        [8, 6, 8, 235],
    );
    // Forged dark-stone outer rim & inner crimson filigree pinstripe (signature D3 look)
    hud.rect_outline(x, y, w, h, 3.0, [84, 68, 50, 248]);
    hud.rect_outline(x + 3.0, y + 3.0, w - 6.0, h - 6.0, 1.3, [142, 34, 22, 235]);
    hud.rect_outline(x + 5.0, y + 5.0, w - 10.0, h - 10.0, 1.0, [56, 42, 28, 200]);

    // Stamp Blizzard 2DUIWindowCorners cleanly on all 4 corners
    let csz = (24.0 * scale).min(w * 0.25).min(h * 0.25);
    let tint = [240, 226, 204, 255];
    draw_menu_sprite(
        hud,
        ui_sprites,
        "menu:corner_tl",
        x - 1.0,
        y - 1.0,
        csz,
        csz,
        tint,
    );
    draw_menu_sprite(
        hud,
        ui_sprites,
        "menu:corner_tr",
        x + w - csz + 1.0,
        y - 1.0,
        csz,
        csz,
        tint,
    );
    draw_menu_sprite(
        hud,
        ui_sprites,
        "menu:corner_bl",
        x - 1.0,
        y + h - csz + 1.0,
        csz,
        csz,
        tint,
    );
    draw_menu_sprite(
        hud,
        ui_sprites,
        "menu:corner_br",
        x + w - csz + 1.0,
        y + h - csz + 1.0,
        csz,
        csz,
        tint,
    );

    if !title.is_empty() {
        let hdr_h = 26.0 * scale;
        hud.rect_grad_v(
            x + 5.0,
            y + 5.0,
            w - 10.0,
            hdr_h,
            [52, 18, 15, 240],
            [24, 10, 10, 232],
        );
        let gw = (w * 0.56).min(240.0 * scale);
        draw_menu_sprite(
            hud,
            ui_sprites,
            "menu:header_glow",
            x + (w - gw) * 0.5,
            y + 2.0,
            gw,
            hdr_h + 6.0 * scale,
            [255, 210, 160, 115],
        );
        let div_w = (w * 0.72).min(290.0 * scale);
        if !draw_menu_sprite(
            hud,
            ui_sprites,
            "menu:divider",
            x + (w - div_w) * 0.5,
            y + hdr_h - 1.0,
            div_w,
            12.0 * scale,
            [245, 226, 185, 242],
        ) {
            hud.rect(x + 6.0, y + hdr_h + 4.0, w - 12.0, 1.2, [168, 124, 58, 230]);
        }
        let tw = hud.measure_text(title, scale * 0.96);
        hud.text(
            x + (w - tw) * 0.5 + 1.2,
            y + 7.0 * scale + 1.2,
            scale * 0.96,
            title,
            [8, 3, 3, 245],
        );
        hud.text(
            x + (w - tw) * 0.5,
            y + 7.0 * scale,
            scale * 0.96,
            title,
            [250, 218, 138, 255],
        );
    }
    let fl_w = (w * 0.42).min(200.0 * scale);
    draw_menu_sprite(
        hud,
        ui_sprites,
        "menu:flourish",
        x + (w - fl_w) * 0.5,
        y + h - 8.0 * scale,
        fl_w,
        14.0 * scale,
        [232, 206, 152, 200],
    );
}

/// Official Blizzard embossed gothic button (`2DUIButtons` `D3_Btn_Basic_*`).
#[allow(clippy::too_many_arguments)]
fn draw_gothic_button(
    hud: &mut HudRenderer,
    ui_sprites: &HashMap<String, [f32; 4]>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    label: &str,
    sc: f32,
    active: bool,
    primary: bool,
) {
    let sp_key = if primary && active {
        "menu:btn_red_over"
    } else if primary {
        "menu:btn_red_norm"
    } else {
        "menu:btn_dark"
    };
    let drew = draw_menu_sprite(hud, ui_sprites, sp_key, x, y, w, h, [255, 252, 245, 255]);
    if !drew {
        let (bg, rim) = if primary {
            ([92, 22, 18, 242], [242, 194, 92, 255])
        } else {
            ([30, 28, 32, 238], [148, 138, 124, 225])
        };
        hud.rect(x, y, w, h, bg);
        hud.rect_outline(x, y, w, h, 1.6, rim);
    }
    let tw = hud.measure_text(label, sc);
    let th = hud.text_height(sc);
    let tx = x + (w - tw) * 0.5;
    let ty = y + (h - th) * 0.5 - 1.0;
    hud.text(tx + 1.2, ty + 1.2, sc, label, [10, 4, 4, 245]);
    hud.text(
        tx,
        ty,
        sc,
        label,
        if primary {
            [255, 242, 210, 255]
        } else {
            [232, 224, 206, 250]
        },
    );
}

/// Authentic Switch / Diablo III Eternal Collection Title & Character Select overlay:
/// - Top-left official zhCN Diablo III metallic logo
/// - Sleek left vertical hero list using Blizzard `BattleNetHeroSelect_BaseSlot`/`BaseGlow` + portraits
/// - Unobstructed close-up front-facing 3D hero flanked by gothic `◀ / ▶` chevrons
/// - Right gothic hero card crowned by the class's sculpted 3D Blizzard crest + energy glow
/// - Bottom embossed crimson Diablo III primary CTA button + Switch console legend bar
fn draw_title_overlay(
    hud: &mut HudRenderer,
    ui_sprites: &HashMap<String, [f32; 4]>,
    ui: &UiState,
    world: &CombatWorld,
    sw: f32,
    sh: f32,
    scale: f32,
) {
    // Soft atmospheric top/bottom cinema shade + subtle side readability gradients (no hard boxes)
    hud.rect(0.0, 0.0, sw, 26.0 * scale, [6, 5, 7, 135]);
    hud.rect(0.0, 26.0 * scale, sw, 22.0 * scale, [6, 5, 7, 62]);
    hud.rect(0.0, sh - 76.0 * scale, sw, 24.0 * scale, [6, 5, 7, 72]);
    hud.rect(0.0, sh - 52.0 * scale, sw, 52.0 * scale, [6, 5, 7, 185]);

    // 1. Official Simplified Chinese Diablo III Reaper of Souls Logo (top-left) with soft dark halo
    let logo_w = (196.0 * scale).min(sw * 0.30);
    let logo_h = logo_w * 0.54;
    let lx = 14.0 * scale;
    let logo_y = 6.0 * scale;
    // Soft multi-layer smoky backdrop behind the metallic logo so it pops against any 3D background
    hud.rect(
        lx - 10.0,
        logo_y - 4.0,
        logo_w + 20.0,
        logo_h + 8.0,
        [5, 4, 7, 138],
    );
    hud.rect(
        lx + 4.0,
        logo_y + 6.0,
        logo_w - 8.0,
        logo_h - 12.0,
        [6, 5, 9, 118],
    );
    let drew_logo = draw_menu_sprite(
        hud,
        ui_sprites,
        "menu:logo",
        lx,
        logo_y,
        logo_w,
        logo_h,
        [255, 255, 255, 255],
    );
    if !drew_logo {
        hud.text(
            lx + 6.0,
            logo_y + 12.0 * scale,
            scale * 1.45,
            "暗黑破坏神 III",
            [248, 206, 112, 255],
        );
    }

    // 2. Left sleek vertical Hero Class List (official BattleNetHeroSelect slots + circular portraits)
    let list_w = (182.0 * scale).min(sw * 0.285);
    let list_y = logo_y + logo_h + 6.0 * scale;
    let row_h =
        ((sh - list_y - 76.0 * scale) / 7.0 - 3.5 * scale).clamp(28.0 * scale, 40.0 * scale);
    let row_gap = 3.5 * scale;
    let sc = scale * 0.72;
    // Soft atmospheric backing behind left hero list so text stays crisp over bright cobblestones
    hud.rect(
        lx - 6.0,
        list_y - 4.0,
        list_w + 12.0,
        7.0 * (row_h + row_gap) + 6.0,
        [8, 6, 8, 125],
    );
    for (i, &cls) in HeroClass::ALL.iter().enumerate() {
        let ry = list_y + i as f32 * (row_h + row_gap);
        let sel = i == ui.cursor;
        let ac = rgba_u8(cls.accent_rgba());
        let slot_key = if sel {
            "menu:slot_glow"
        } else {
            "menu:slot_base"
        };
        let drew_slot = draw_menu_sprite(
            hud,
            ui_sprites,
            slot_key,
            lx,
            ry,
            list_w,
            row_h,
            if sel {
                [255, 245, 235, 255]
            } else {
                [215, 210, 205, 232]
            },
        );
        if !drew_slot {
            hud.rect(
                lx,
                ry,
                list_w,
                row_h,
                if sel {
                    [74, 22, 18, 235]
                } else {
                    [16, 13, 14, 210]
                },
            );
            hud.rect_outline(
                lx,
                ry,
                list_w,
                row_h,
                if sel { 1.6 } else { 0.9 },
                if sel {
                    [248, 204, 108, 255]
                } else {
                    [82, 68, 52, 180]
                },
            );
        }
        let pr = (row_h * 0.40).clamp(10.0, 16.0 * scale);
        let px_c = lx + 8.0 * scale + pr;
        let py_c = ry + row_h * 0.5;
        let has_p = draw_class_portrait(
            hud,
            ui_sprites,
            cls,
            px_c,
            py_c,
            pr,
            if sel { [255, 224, 136, 255] } else { ac },
        );
        let tx = if has_p {
            px_c + pr + 7.0 * scale
        } else {
            lx + 10.0 * scale
        };
        let name_col = if sel {
            [255, 244, 212, 255]
        } else {
            [218, 208, 190, 245]
        };
        hud.text(
            tx + 1.0,
            ry + row_h * 0.16 + 1.0,
            sc * 0.90,
            cls.name_zh(),
            [8, 4, 4, 235],
        );
        hud.text(tx, ry + row_h * 0.16, sc * 0.90, cls.name_zh(), name_col);
        let sub_tag = format!("{} · {}", cls.primary_attr_zh(), cls.resource_name_zh());
        hud.text(
            tx,
            ry + row_h * 0.56,
            sc * 0.68,
            &sub_tag,
            if sel { ac } else { [158, 150, 138, 220] },
        );
    }

    // 3. Center hero showcase flanking arrows (`◀` / `▶`) — leaves center 3D hero completely clear
    let ar_w = 15.0 * scale;
    let ar_h = 28.0 * scale;
    let ar_y = sh * 0.45 - ar_h * 0.5;
    let left_edge = lx + list_w + 10.0 * scale;
    let rw = (198.0 * scale).min(sw * 0.305);
    let rx = sw - rw - 14.0 * scale;
    let right_edge = rx - 10.0 * scale;
    if right_edge - left_edge > 80.0 * scale {
        draw_menu_sprite(
            hud,
            ui_sprites,
            "menu:arrow_l",
            left_edge,
            ar_y,
            ar_w,
            ar_h,
            [240, 218, 185, 185],
        );
        draw_menu_sprite(
            hud,
            ui_sprites,
            "menu:arrow_r",
            right_edge - ar_w,
            ar_y,
            ar_w,
            ar_h,
            [240, 218, 185, 185],
        );
    }

    // 4. Right Gothic Hero Card crowned by Blizzard's sculpted 3D Class Crest + colored energy glow
    let cls = HeroClass::from_index(ui.cursor);
    let ac = rgba_u8(cls.accent_rgba());
    let crest_key = format!("menu:crest_{}", cls.id().to_ascii_lowercase());
    let crest_h = 92.0 * scale;
    let crest_y = 10.0 * scale;
    let card_y = crest_y + crest_h * 0.66;
    let card_h = (sh - card_y - 78.0 * scale).max(200.0 * scale);

    // Dark gothic slate body (Blizzard Console frame + subtle stone trim)
    hud.rect(rx, card_y, rw, card_h, [11, 8, 10, 222]);
    let drew_vf = draw_menu_sprite(
        hud,
        ui_sprites,
        "menu:video_frame",
        rx - 2.0,
        card_y - 2.0,
        rw + 4.0,
        card_h + 4.0,
        [235, 225, 212, 235],
    );
    if !drew_vf {
        hud.rect_outline(rx, card_y, rw, card_h, 1.8, [132, 102, 58, 225]);
        hud.rect_outline(
            rx + 3.0,
            card_y + 3.0,
            rw - 6.0,
            card_h - 6.0,
            1.0,
            [116, 26, 20, 210],
        );
    }
    // Sculpted 3D Class Crest floats dramatically across the top edge of the card
    let drew_crest = draw_menu_sprite(
        hud,
        ui_sprites,
        &crest_key,
        rx - 4.0,
        crest_y,
        rw + 8.0,
        crest_h,
        [255, 255, 255, 255],
    );

    let mut iy = if drew_crest {
        crest_y + crest_h + 2.0 * scale
    } else {
        card_y + 12.0 * scale
    };
    let cls_title = cls.name_zh();
    let ctw = hud.measure_text(cls_title, scale * 1.12);
    hud.text(
        rx + (rw - ctw) * 0.5 + 1.2,
        iy + 1.2,
        scale * 1.12,
        cls_title,
        [8, 4, 4, 240],
    );
    hud.text(
        rx + (rw - ctw) * 0.5,
        iy,
        scale * 1.12,
        cls_title,
        [252, 222, 146, 255],
    );
    iy += 20.0 * scale;

    let meta_line = format!(
        "主属性 {}  ·  资源 {}",
        cls.primary_attr_zh(),
        cls.resource_name_zh()
    );
    let mw = hud.measure_text(&meta_line, sc * 0.78);
    hud.text(rx + (rw - mw) * 0.5, iy, sc * 0.78, &meta_line, ac);
    iy += 15.0 * scale;

    let div_w = rw - 20.0 * scale;
    if !draw_menu_sprite(
        hud,
        ui_sprites,
        "menu:divider",
        rx + 10.0 * scale,
        iy,
        div_w,
        12.0 * scale,
        [240, 222, 182, 230],
    ) {
        hud.rect(
            rx + 12.0 * scale,
            iy + 4.0,
            div_w - 4.0,
            1.0,
            [140, 108, 56, 200],
        );
    }
    iy += 14.0 * scale;

    let (pname, pdesc) = cls.passive_zh();
    hud.text(
        rx + 12.0 * scale,
        iy,
        sc * 0.80,
        &format!("职业被动 · {pname}"),
        [152, 230, 174, 255],
    );
    iy += 15.0 * scale;
    draw_wrapped_text(
        hud,
        rx + 12.0 * scale,
        iy,
        rw - 24.0 * scale,
        sc * 0.72,
        pdesc,
        [214, 206, 192, 245],
    );
    iy += 34.0 * scale;

    // Compact horizontal Switch 6-button round skill strip
    hud.text(
        rx + 12.0 * scale,
        iy,
        sc * 0.78,
        "初始六键技能配置",
        [240, 208, 126, 248],
    );
    iy += 15.0 * scale;
    let binds = ["A", "X", "B", "R1", "L2", "R2"];
    let n_sk = world.hero.skills.len().min(6);
    if n_sk > 0 {
        let strip_w = rw - 20.0 * scale;
        let pitch = strip_w / 6.0;
        let ir = (pitch * 0.42).clamp(8.5 * scale, 12.0 * scale);
        for (si, sk) in world.hero.skills.iter().take(6).enumerate() {
            let sx = rx + 10.0 * scale + (si as f32 + 0.5) * pitch;
            let sy = iy + ir + 1.0;
            draw_round_skill_icon(hud, ui_sprites, sk.power_sno, sx, sy, ir, rgba_u8(sk.color));
            let bw = hud.measure_text(binds[si], sc * 0.56);
            hud.text(
                sx - bw * 0.5,
                sy + ir + 2.0 * scale,
                sc * 0.56,
                binds[si],
                [214, 204, 182, 235],
            );
        }
        iy += ir * 2.0 + 16.0 * scale;
        // 2-column compact skill name legend (3 rows)
        let col_w = (rw - 24.0 * scale) * 0.5;
        for (si, sk) in world.hero.skills.iter().take(6).enumerate() {
            let c = si % 2;
            let r = si / 2;
            let tx = rx + 12.0 * scale + c as f32 * col_w;
            let ty = iy + r as f32 * 14.0 * scale;
            if ty + 12.0 * scale < card_y + card_h - 32.0 * scale {
                hud.text(
                    tx,
                    ty,
                    sc * 0.68,
                    &format!("{} {}", binds[si], truncate_chars(&sk.name, 5)),
                    rgba_u8(sk.color),
                );
            }
        }
    }

    // Save badge strip inside bottom of right card (when save exists)
    if ui.has_save {
        let sy = card_y + card_h - 34.0 * scale;
        let bsz = 18.0 * scale;
        let drew_b = draw_menu_sprite(
            hud,
            ui_sprites,
            "menu:diablo_badge",
            rx + 10.0 * scale,
            sy - 2.0,
            bsz,
            bsz,
            [255, 255, 255, 255],
        );
        hud.text(
            rx + if drew_b { 32.0 * scale } else { 12.0 * scale },
            sy + 1.0 * scale,
            sc * 0.72,
            &format!(
                "Lv.{} · {}G · {}杀",
                world.hero.level, world.hero.inventory.gold, world.hero.kills
            ),
            [248, 218, 128, 250],
        );
    }

    // Ornate gold bottom flourish along bottom edge of right card
    draw_menu_sprite(
        hud,
        ui_sprites,
        "menu:flourish",
        rx + 6.0 * scale,
        card_y + card_h - 14.0 * scale,
        rw - 12.0 * scale,
        14.0 * scale,
        [242, 224, 184, 235],
    );

    // 5. Bottom Center: Authentic Embossed Crimson Diablo III CTA Button(s)
    let bsc = scale * if sw <= 660.0 { 0.88 } else { 0.94 };
    let ch = 36.0 * scale;
    let cy = sh - 62.0 * scale;
    if ui.has_save {
        let cont = format!("继续冒险 · {}", cls.name_zh());
        let new_lbl = if ui.confirm_new_game {
            "再按 X 确认清档"
        } else {
            "新游戏 (X)"
        };
        let cw1 = (hud.measure_text(&cont, bsc) + 46.0 * scale).max(190.0 * scale);
        let cw2 = (hud.measure_text(new_lbl, bsc) + 34.0 * scale).max(120.0 * scale);
        let gap = 14.0 * scale;
        let x1 = (sw - (cw1 + gap + cw2)) * 0.5;
        let x2 = x1 + cw1 + gap;
        draw_gothic_button(hud, ui_sprites, x1, cy, cw1, ch, &cont, bsc, true, true);
        draw_gothic_button(
            hud,
            ui_sprites,
            x2,
            cy,
            cw2,
            ch,
            new_lbl,
            bsc * 0.92,
            ui.confirm_new_game,
            ui.confirm_new_game,
        );
    } else {
        let cta = format!("以 {} 开始冒险", cls.name_zh());
        let cw = (hud.measure_text(&cta, bsc) + 56.0 * scale).max(226.0 * scale);
        let cx = (sw - cw) * 0.5;
        draw_gothic_button(hud, ui_sprites, cx, cy, cw, ch, &cta, bsc, true, true);
    }

    // 6. Bottom Switch / Console Button Prompt Strip
    let items: &[(&str, &str)] = if ui.has_save {
        &[
            ("A", "继续冒险"),
            ("↑↓", "切换职业"),
            ("X", "重新开始"),
            ("B", "退出"),
        ]
    } else {
        &[("A", "开始冒险"), ("↑↓", "选择英雄职业"), ("B", "退出")]
    };
    draw_footer_legend(hud, sw * 0.5, sh - 15.0 * scale, items, scale * 0.95);
}

#[allow(clippy::too_many_arguments)]
fn draw_world_map(
    hud: &mut HudRenderer,
    ui_sprites: &HashMap<String, [f32; 4]>,
    ui: &UiState,
    world: &CombatWorld,
    qlog: &QuestLog,
    sw: f32,
    sh: f32,
    scale: f32,
) {
    hud.rect(0.0, 0.0, sw, sh, [4, 3, 5, 188]);
    let pw = (sw * 0.92).min(760.0);
    let ph = (sh * 0.88).min(510.0);
    let px = (sw - pw) * 0.5;
    let py = (sh - ph) * 0.5;
    draw_gothic_panel(
        hud,
        ui_sprites,
        px,
        py,
        pw,
        ph,
        "庇护之地 · 世界地图与小站传送",
        scale,
    );

    let mx = px + 14.0 * scale;
    let my = py + 34.0 * scale;
    let mw = pw - 28.0 * scale;
    let mh = ph - 66.0 * scale;
    let left_panel_w = mw * 0.62 - 6.0 * scale;
    let right_x = mx + left_panel_w + 12.0 * scale;
    let right_w = mw - left_panel_w - 12.0 * scale;

    // Left parchment-stone waypoint board
    hud.rect_grad_v(
        mx,
        my,
        left_panel_w,
        mh,
        [26, 20, 17, 232],
        [14, 11, 12, 238],
    );
    hud.rect_outline(mx, my, left_panel_w, mh, 1.2, [104, 82, 48, 215]);

    let sc = scale * 0.74;
    let hdr_txt = ui
        .world_nodes
        .get(ui.cursor)
        .map(|n| {
            format!(
                "第 {} 幕 · 小站 {} / {}",
                n.act,
                ui.cursor + 1,
                ui.world_nodes.len()
            )
        })
        .unwrap_or_default();
    hud.text(
        mx + 12.0 * scale + 0.8,
        my + 8.0 * scale + 0.8,
        sc * 1.02,
        &hdr_txt,
        [6, 4, 5, 240],
    );
    hud.text(
        mx + 12.0 * scale,
        my + 8.0 * scale,
        sc * 1.02,
        &hdr_txt,
        [248, 214, 122, 255],
    );
    draw_gothic_divider(
        hud,
        ui_sprites,
        mx + 10.0 * scale,
        my + 25.0 * scale,
        left_panel_w - 20.0 * scale,
        scale,
    );

    let q_hint = qlog.step_area();
    let cols = 2usize;
    let left_pad = 10.0 * scale;
    let gap_x = 8.0 * scale;
    let gap_y = 7.0 * scale;
    let grid_w = left_panel_w - left_pad * 2.0;
    let top_y = my + 34.0 * scale;

    if !ui.world_nodes.is_empty() {
        let total_rows = ui.world_nodes.len().div_ceil(cols);
        let rows = total_rows.min(
            ((mh - 42.0 * scale + gap_y) / (38.0 * scale + gap_y))
                .floor()
                .max(1.0) as usize,
        );
        let first = (ui.cursor / cols)
            .saturating_sub(rows / 2)
            .min(total_rows - rows)
            * cols;
        let bw = (grid_w - gap_x * (cols as f32 - 1.0)) / cols as f32;
        let bh = ((mh - 44.0 * scale - gap_y * (rows as f32 - 1.0)) / rows as f32)
            .clamp(38.0 * scale, 54.0 * scale);
        for (i, node) in ui
            .world_nodes
            .iter()
            .enumerate()
            .skip(first)
            .take(cols * rows)
        {
            let r = (i - first) / cols;
            let c = i % cols;
            let bx = mx + left_pad + c as f32 * (bw + gap_x);
            let by = top_y + r as f32 * (bh + gap_y);
            let sel = i == ui.cursor;
            let is_cur = world.area_id == node.id;
            let has_q = node.id == q_hint;
            let accent = if has_q {
                [248, 206, 86, 255]
            } else if is_cur {
                [116, 206, 246, 255]
            } else if node.is_hub || node.is_town {
                [238, 194, 104, 255]
            } else {
                [178, 146, 88, 230]
            };
            draw_gothic_row(hud, ui_sprites, bx, by, bw, bh, sel, accent);

            // Official Diablo III waypoint marker icon on left of tile
            let mk_sz = 20.0 * scale;
            let mk_key = if has_q {
                "menu:wp_mk_quest"
            } else if node.is_hub || node.is_town {
                "menu:wp_mk_town"
            } else {
                "menu:wp_mk_pent"
            };
            let tx = if draw_menu_sprite(
                hud,
                ui_sprites,
                mk_key,
                bx + 8.0 * scale,
                by + (bh - mk_sz) * 0.5,
                mk_sz,
                mk_sz,
                [255, 246, 224, 255],
            ) {
                bx + 11.0 * scale + mk_sz
            } else {
                bx + 10.0 * scale
            };
            let title_col = if sel {
                [255, 242, 186, 255]
            } else if is_cur {
                [152, 224, 255, 255]
            } else {
                [238, 228, 202, 250]
            };
            let t_txt = truncate_chars(&node.title, 8);
            hud.text(
                tx + 0.8,
                by + 8.0 * scale + 0.8,
                sc * 0.82,
                &t_txt,
                [6, 4, 5, 240],
            );
            hud.text(tx, by + 8.0 * scale, sc * 0.82, &t_txt, title_col);
            let sub = if is_cur {
                "当前位置"
            } else if has_q {
                "主线目标"
            } else if node.is_drlg {
                "随机地牢"
            } else if node.is_hub || node.is_town {
                "安全营地"
            } else {
                "野外区域"
            };
            hud.text(
                tx,
                by + 23.0 * scale,
                sc * 0.62,
                sub,
                if has_q {
                    [246, 206, 98, 240]
                } else if is_cur {
                    [136, 208, 242, 240]
                } else {
                    [178, 170, 154, 225]
                },
            );
        }
    }

    // Right sculpted destination & active objective card
    draw_detail_card(
        hud,
        ui_sprites,
        right_x,
        my,
        right_w,
        mh,
        Some([214, 168, 72, 255]),
        scale,
    );
    let mut ry = my + 12.0 * scale;
    let rx = right_x + 11.0 * scale;
    let rw = right_w - 22.0 * scale;
    if let Some(q) = qlog.active_quest() {
        hud.text(rx, ry, sc * 0.78, "当前主线目标", [188, 174, 146, 235]);
        ry += 16.0 * scale;
        hud.text(rx, ry, sc * 0.94, &q.title, [252, 220, 114, 255]);
        ry += 18.0 * scale;
        let step_lbl = qlog.step_label();
        let target_area = area_title(q_hint);
        let obj_text = if step_lbl.trim().is_empty() || step_lbl.trim() == q.title.trim() {
            format!("前往：{target_area}")
        } else {
            format!("{step_lbl}\n位置：{target_area}")
        };
        let used = draw_wrapped_text(hud, rx, ry, rw, sc * 0.78, &obj_text, [234, 228, 214, 250]);
        ry += used + 10.0 * scale;
    }
    draw_gothic_divider(
        hud,
        ui_sprites,
        right_x + 8.0 * scale,
        ry,
        right_w - 16.0 * scale,
        scale,
    );
    ry += 12.0 * scale;
    if let Some(n) = ui.world_nodes.get(ui.cursor) {
        hud.text(rx, ry, sc * 0.76, "选中传送点", [176, 186, 198, 230]);
        ry += 16.0 * scale;
        hud.text(
            rx,
            ry,
            sc * 0.96,
            &truncate_chars(&n.title, 12),
            [170, 218, 236, 255],
        );
        ry += 19.0 * scale;
        let kind_str = if n.is_hub {
            "城镇中心 · 安全营地"
        } else if n.is_drlg {
            "随机生成地下城（按 Y 可刷新种子）"
        } else if n.is_town {
            "安全区域"
        } else {
            "野外探索区域"
        };
        draw_wrapped_text(hud, rx, ry, rw, sc * 0.76, kind_str, [206, 200, 188, 240]);
    }

    draw_footer_legend(
        hud,
        px + pw * 0.5,
        py + ph - 16.0 * scale,
        &[
            ("A", "传送"),
            ("Y", "刷新种子"),
            ("R1", "切面板"),
            ("Start", "存档"),
            ("B", "关闭"),
        ],
        scale,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_quest_steps_list(
    hud: &mut HudRenderer,
    ui_sprites: &HashMap<String, [f32; 4]>,
    x: f32,
    y: f32,
    w: f32,
    qlog: &QuestLog,
    cursor: usize,
    sc: f32,
) {
    let unit = sc / 0.72;
    let rh = 30.0 * unit;
    if let Some(q) = qlog.active_quest() {
        let cur_idx = qlog.step_index();
        let first = cursor
            .saturating_sub(3)
            .min(q.steps.len().saturating_sub(8));
        for (i, step) in q.steps.iter().enumerate().skip(first).take(8) {
            let ry = y + (i - first) as f32 * (rh + 4.0);
            let sel = i == cursor;
            let done = i < cur_idx;
            let cur = i == cur_idx;
            let col = if done {
                [142, 224, 158, 255]
            } else if cur {
                [255, 224, 104, 255]
            } else {
                [172, 166, 154, 245]
            };
            draw_gothic_row(hud, ui_sprites, x, ry, w, rh, sel, col);
            let isz = 15.0 * unit;
            let ikey = if done {
                "menu:check_done"
            } else if cur {
                "menu:quest_alert"
            } else {
                "menu:check_empty"
            };
            let tx = if draw_menu_sprite(
                hud,
                ui_sprites,
                ikey,
                x + 8.0 * unit,
                ry + (rh - isz) * 0.5,
                isz,
                isz,
                [255, 246, 224, 255],
            ) {
                x + 12.0 * unit + isz
            } else {
                x + 10.0 * unit
            };
            let label = if cur {
                qlog.step_label()
            } else {
                step.title.clone()
            };
            let txt = truncate_chars(&label, 15);
            hud.text(tx + 0.8, ry + 8.0 * unit, sc * 0.78, &txt, [6, 4, 5, 235]);
            hud.text(tx, ry + 7.2 * unit, sc * 0.78, &txt, col);
        }
    } else {
        hud.text(
            x + 8.0,
            y + 8.0,
            sc * 0.86,
            "✓ 当前幕主线任务已全部完成",
            [132, 236, 158, 255],
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_lore_list(
    hud: &mut HudRenderer,
    ui_sprites: &HashMap<String, [f32; 4]>,
    x: f32,
    y: f32,
    w: f32,
    lore: &[LoreEntry],
    cursor: usize,
    sc: f32,
) {
    let unit = sc / 0.72;
    let rh = 34.0 * unit;
    let first = cursor.saturating_sub(2).min(lore.len().saturating_sub(7));
    for (i, l) in lore.iter().enumerate().skip(first).take(7) {
        let ry = y + (i - first) as f32 * (rh + 4.5);
        let sel = i == cursor;
        draw_gothic_row(hud, ui_sprites, x, ry, w, rh, sel, [238, 198, 108, 255]);
        let txt = truncate_chars(&l.title, 15);
        hud.text(
            x + 11.0 * unit,
            ry + 9.0 * unit,
            sc * 0.82,
            &txt,
            [246, 222, 148, 255],
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_skill_list(
    hud: &mut HudRenderer,
    ui_sprites: &HashMap<String, [f32; 4]>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    world: &CombatWorld,
    cursor: usize,
    active_slot: usize,
    sc: f32,
) {
    let binds = ["A", "X", "B", "R1", "L2", "R2"];
    let unit = sc / 0.72;
    let slot_h = 56.0 * unit;
    let gap = 4.0 * unit;
    let slot_w = (w - gap * (ACTIVE_SKILL_SLOTS as f32 - 1.0)) / ACTIVE_SKILL_SLOTS as f32;
    for i in 0..ACTIVE_SKILL_SLOTS {
        let sx = x + i as f32 * (slot_w + gap);
        let sk = &world.hero.skills[i];
        let sel = i == active_slot;
        let col = rgba_u8(world.hero.skill_color(i));
        let (top, bot) = if sel {
            ([64, 42, 20, 240], [28, 18, 12, 245])
        } else {
            ([26, 20, 18, 225], [14, 11, 13, 232])
        };
        hud.rect_grad_v(sx, y, slot_w, slot_h, top, bot);
        hud.rect_outline(
            sx,
            y,
            slot_w,
            slot_h,
            if sel { 1.6 } else { 0.9 },
            if sel {
                [248, 212, 112, 255]
            } else {
                [86, 68, 44, 195]
            },
        );
        let ir = (slot_w * 0.30).min(12.5 * unit);
        let icx = sx + slot_w * 0.5;
        let icy = y + ir + 4.5 * unit;
        draw_round_skill_icon(
            hud,
            ui_sprites,
            sk.power_sno,
            icx,
            icy,
            ir,
            if sel { [255, 232, 138, 255] } else { col },
        );
        // Sculpted controller button badge cleanly below the icon (fixes "A · A" & overlap!)
        draw_switch_prompt_badge(
            hud,
            icx,
            icy + ir + 5.0 * unit,
            5.4 * unit,
            binds[i],
            unit * 0.88,
        );
        let sn = truncate_chars(&sk.short_name, 3);
        let snw = hud.measure_text(&sn, sc * 0.52);
        hud.text(
            sx + (slot_w - snw) * 0.5,
            y + slot_h - 11.0 * unit,
            sc * 0.52,
            &sn,
            if sel {
                [255, 242, 196, 255]
            } else {
                [214, 204, 184, 240]
            },
        );
    }

    let list_y = y + slot_h + 7.0 * unit;
    let footer_h = 13.0 * unit;
    let list_h = (h - slot_h - 7.0 * unit - footer_h).max(40.0);
    let rh = 23.0 * unit;
    let row_step = rh + 3.0 * unit;
    let visible = (list_h / row_step).floor().max(1.0) as usize;
    let total = world.hero.skill_pool.len();
    let start = if cursor >= visible {
        (cursor + 1 - visible).min(total.saturating_sub(visible))
    } else {
        0
    };
    for (vi, idx) in (start..(start + visible).min(total)).enumerate() {
        let sk = &world.hero.skill_pool[idx];
        let ry = list_y + vi as f32 * row_step;
        let sel = idx == cursor;
        let eq_slot = world
            .hero
            .skills
            .iter()
            .position(|s| s.power_sno == sk.power_sno);
        let col = rgba_u8(sk.color);
        draw_gothic_row(hud, ui_sprites, x, ry, w, rh, sel, col);
        let ir = (rh * 0.39).max(7.5);
        let drew = draw_round_skill_icon(
            hud,
            ui_sprites,
            sk.power_sno,
            x + 7.0 + ir,
            ry + rh * 0.5,
            ir,
            col,
        );
        let nx = if drew { x + 12.0 + ir * 2.0 } else { x + 8.0 };
        hud.text(
            nx,
            ry + 5.5 * unit,
            sc * 0.62,
            &format!("L{:>2}", sk.unlock_level),
            [172, 166, 150, 235],
        );
        hud.text(
            nx + 24.0 * unit,
            ry + 4.8 * unit,
            sc * 0.74,
            &truncate_chars(&sk.name, 8),
            col,
        );
        if let Some(si) = eq_slot {
            let b = binds[si];
            let r = 5.6 * unit;
            let cx_b = if b.len() == 1 {
                x + w - 12.0 * unit
            } else {
                x + w - 16.5 * unit
            };
            draw_switch_prompt_badge(hud, cx_b, ry + rh * 0.5, r, b, unit * 0.86);
        } else {
            let tag: String = sk.effect.kind_label_zh().chars().take(2).collect();
            let tw = hud.measure_text(&tag, sc * 0.62);
            hud.text(
                x + w - tw - 8.0,
                ry + 5.5 * unit,
                sc * 0.62,
                &tag,
                [158, 152, 140, 220],
            );
        }
    }
    if total > visible {
        let info = format!("{}/{}", cursor + 1, total);
        let iw = hud.measure_text(&info, sc * 0.60);
        hud.text(
            x + w - iw - 2.0,
            list_y + list_h + 1.0 * unit,
            sc * 0.60,
            &info,
            [176, 168, 148, 220],
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_passive_list(
    hud: &mut HudRenderer,
    ui_sprites: &HashMap<String, [f32; 4]>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    pool: &[PassiveSpec],
    equipped: &[i32],
    cursor: usize,
    sc: f32,
) {
    let unit = sc / 0.72;
    let rh = 24.0 * unit;
    let row_step = rh + 3.0 * unit;
    let visible = (h / row_step).floor().max(1.0) as usize;
    let total = pool.len();
    let start = if cursor >= visible {
        (cursor + 1 - visible).min(total.saturating_sub(visible))
    } else {
        0
    };
    for (vi, idx) in (start..(start + visible).min(total)).enumerate() {
        let p = &pool[idx];
        let ry = y + vi as f32 * row_step;
        let sel = idx == cursor;
        let on = equipped.contains(&p.power_sno);
        draw_gothic_row(
            hud,
            ui_sprites,
            x,
            ry,
            w,
            rh,
            sel,
            if on {
                [132, 228, 162, 255]
            } else {
                [214, 178, 102, 235]
            },
        );
        let ir = (rh * 0.39).max(7.5);
        let drew = draw_round_skill_icon(
            hud,
            ui_sprites,
            p.power_sno,
            x + 7.0 + ir,
            ry + rh * 0.5,
            ir,
            if on {
                [142, 234, 168, 255]
            } else {
                [134, 122, 102, 220]
            },
        );
        let nx = if drew { x + 12.0 + ir * 2.0 } else { x + 8.0 };
        hud.text(
            nx,
            ry + 5.5 * unit,
            sc * 0.64,
            &format!("L{:>2}", p.unlock_level),
            [168, 162, 148, 235],
        );
        hud.text(
            nx + 24.0 * unit,
            ry + 5.0 * unit,
            sc * 0.74,
            &truncate_chars(&p.name, 9),
            if on {
                [158, 236, 182, 255]
            } else {
                [226, 220, 204, 255]
            },
        );
        if on {
            let tag = "已启用";
            let tw = hud.measure_text(tag, sc * 0.62);
            hud.text(
                x + w - tw - 8.0,
                ry + 5.5 * unit,
                sc * 0.62,
                tag,
                [142, 234, 168, 255],
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_class_list(
    hud: &mut HudRenderer,
    ui_sprites: &HashMap<String, [f32; 4]>,
    x: f32,
    y: f32,
    w: f32,
    active: HeroClass,
    cursor: usize,
    sc: f32,
) {
    let unit = sc / 0.72;
    let rh = 29.0 * unit;
    for (i, &cls) in HeroClass::ALL.iter().enumerate() {
        let ry = y + i as f32 * (rh + 4.0);
        let sel = i == cursor;
        let is_cur = cls == active;
        let col = rgba_u8(cls.accent_rgba());
        draw_gothic_row(hud, ui_sprites, x, ry, w, rh, sel, col);
        let pr = (rh * 0.41).max(9.5);
        let has_p = draw_class_portrait(hud, ui_sprites, cls, x + 7.0 + pr, ry + rh * 0.5, pr, col);
        let lx = if has_p { x + 12.0 + pr * 2.0 } else { x + 10.0 };
        let label = if is_cur {
            format!("● {} ({})", cls.name_zh(), cls.resource_name_zh())
        } else {
            format!("{} ({})", cls.name_zh(), cls.resource_name_zh())
        };
        hud.text(lx, ry + 6.5, sc * 0.78, &label, col);
        let tag = cls.primary_attr_zh();
        let tw = hud.measure_text(tag, sc * 0.68);
        hud.text(
            x + w - tw - 8.0,
            ry + 7.5,
            sc * 0.68,
            tag,
            [186, 180, 166, 255],
        );
    }
}

fn draw_round_skill_icon(
    hud: &mut HudRenderer,
    ui_sprites: &HashMap<String, [f32; 4]>,
    power_sno: i32,
    cx: f32,
    cy: f32,
    radius: f32,
    rim_col: [u8; 4],
) -> bool {
    let key = format!("skill:{power_sno}");
    let Some(&uv) = ui_sprites.get(&key) else {
        return false;
    };
    if !hud.has_ui_atlas() {
        return false;
    }
    hud.circle_disc(cx, cy, radius + 1.0, 16, [10, 8, 10, 225]);
    hud.sprite(
        cx - radius,
        cy - radius,
        radius * 2.0,
        radius * 2.0,
        uv,
        [255, 255, 255, 255],
    );
    if !draw_menu_sprite(
        hud,
        ui_sprites,
        "menu:sk_circle_eq",
        cx - radius * 1.18,
        cy - radius * 1.18,
        radius * 2.36,
        radius * 2.36,
        rim_col,
    ) {
        hud.circle_ring(cx, cy, radius - 0.8, radius + 1.0, 16, rim_col);
    }
    true
}

fn draw_class_portrait(
    hud: &mut HudRenderer,
    ui_sprites: &HashMap<String, [f32; 4]>,
    cls: HeroClass,
    cx: f32,
    cy: f32,
    radius: f32,
    rim_col: [u8; 4],
) -> bool {
    let key = format!("portrait:{}", cls.id().to_ascii_lowercase());
    let Some(&uv) = ui_sprites.get(&key) else {
        return false;
    };
    if !hud.has_ui_atlas() {
        return false;
    }
    hud.circle_disc(cx, cy, radius + 1.2, 20, [12, 10, 10, 235]);
    hud.sprite(
        cx - radius,
        cy - radius,
        radius * 2.0,
        radius * 2.0,
        uv,
        [255, 255, 255, 255],
    );
    hud.circle_ring(cx, cy, radius - 1.0, radius + 1.2, 20, rim_col);
    true
}

fn draw_slot_icon(
    hud: &mut HudRenderer,
    ui_sprites: &HashMap<String, [f32; 4]>,
    slot: EquipSlot,
    x: f32,
    y: f32,
    size: f32,
    tint: [u8; 4],
) -> bool {
    let sprite_idx = match slot {
        EquipSlot::Weapon => 0,
        EquipSlot::Offhand => 1,
        EquipSlot::Helm => 2,
        EquipSlot::Chest => 3,
        EquipSlot::Shoulders => 4,
        EquipSlot::Gloves | EquipSlot::Bracers => 5,
        EquipSlot::Boots | EquipSlot::Belt | EquipSlot::Legs => 6,
        EquipSlot::Amulet => 7,
        EquipSlot::Ring1 => 8,
        EquipSlot::Ring2 => 9,
    };
    let key = format!("slot:{sprite_idx}");
    let Some(&uv) = ui_sprites.get(&key) else {
        return false;
    };
    if !hud.has_ui_atlas() {
        return false;
    }
    // Blend 65% white + 35% rarity tint so metallic icons keep detail while glowing with rarity
    let col = [
        ((255.0 * 0.65 + tint[0] as f32 * 0.35) as u8),
        ((255.0 * 0.65 + tint[1] as f32 * 0.35) as u8),
        ((255.0 * 0.65 + tint[2] as f32 * 0.35) as u8),
        255,
    ];
    hud.sprite(x, y, size, size, uv, col)
}

const WHEEL_SLOTS: [EquipSlot; EQUIP_SLOT_COUNT] = [
    EquipSlot::Weapon,
    EquipSlot::Helm,
    EquipSlot::Shoulders,
    EquipSlot::Amulet,
    EquipSlot::Chest,
    EquipSlot::Bracers,
    EquipSlot::Gloves,
    EquipSlot::Belt,
    EquipSlot::Ring1,
    EquipSlot::Ring2,
    EquipSlot::Legs,
    EquipSlot::Boots,
    EquipSlot::Offhand,
];

fn bag_indices_for_slot(world: &CombatWorld, slot: EquipSlot) -> Vec<usize> {
    world
        .hero
        .inventory
        .bag
        .iter()
        .enumerate()
        .filter(|(_, it)| {
            it.slot == slot
                || (matches!(slot, EquipSlot::Ring1 | EquipSlot::Ring2)
                    && matches!(it.slot, EquipSlot::Ring1 | EquipSlot::Ring2))
        })
        .map(|(i, _)| i)
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn draw_compare_arrow_tile(
    hud: &mut HudRenderer,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    label: &str,
    pct: f32,
    scale: f32,
) {
    let (arrow, val_col, bg_top, bg_bot, rim_col) = if pct > 0.5 {
        (
            format!("▲ +{:.0}%", pct),
            [116, 246, 138, 255],
            [20, 44, 24, 232],
            [11, 22, 13, 240],
            [86, 168, 98, 195],
        )
    } else if pct < -0.5 {
        (
            format!("▼ {:.0}%", pct),
            [255, 112, 102, 255],
            [46, 18, 18, 232],
            [22, 10, 11, 240],
            [178, 78, 72, 195],
        )
    } else {
        (
            "━ 0%".to_string(),
            [184, 178, 166, 235],
            [26, 22, 24, 225],
            [14, 12, 14, 235],
            [92, 82, 68, 175],
        )
    };
    hud.rect_grad_v(x, y, w, h, bg_top, bg_bot);
    hud.rect_outline(x, y, w, h, 1.0, rim_col);
    let lsc = scale * 0.62;
    let lw = hud.measure_text(label, lsc);
    hud.text(
        x + (w - lw) * 0.5,
        y + 3.0 * scale,
        lsc,
        label,
        [218, 204, 174, 242],
    );
    let vsc = scale * 0.82;
    let vw = hud.measure_text(&arrow, vsc);
    hud.text(
        x + (w - vw) * 0.5 + 1.0,
        y + 15.5 * scale + 1.0,
        vsc,
        &arrow,
        [8, 6, 8, 235],
    );
    hud.text(x + (w - vw) * 0.5, y + 15.5 * scale, vsc, &arrow, val_col);
}

#[allow(clippy::too_many_arguments)]
fn draw_switch_radial_inventory(
    hud: &mut HudRenderer,
    ui_sprites: &HashMap<String, [f32; 4]>,
    ui: &UiState,
    world: &CombatWorld,
    sw: f32,
    sh: f32,
    scale: f32,
) {
    hud.rect(0.0, 0.0, sw, sh, [4, 3, 5, 188]);
    let pw = (sw * 0.94).min(780.0);
    let ph = (sh * 0.90).min(520.0);
    let px = (sw - pw) * 0.5;
    let py = (sh - ph) * 0.5;
    draw_gothic_panel(hud, ui_sprites, px, py, pw, ph, "装备轮盘", scale);

    // Top-right Switch mode tabs + gold indicator with coin sprite
    let tab_y = py + 31.0 * scale;
    let tab_h = 22.0 * scale;
    let tab_w = 88.0 * scale;
    draw_tab(
        hud,
        ui_sprites,
        px + 14.0 * scale,
        tab_y,
        tab_w,
        tab_h,
        "装备轮盘",
        ui.tab != 2,
        scale,
    );
    draw_tab(
        hud,
        ui_sprites,
        px + 14.0 * scale + tab_w + 6.0 * scale,
        tab_y,
        tab_w + 14.0 * scale,
        tab_h,
        &format!(
            "全部背包 ({}/{})",
            world.hero.inventory.bag.len(),
            BACKPACK_CAPACITY
        ),
        ui.tab == 2,
        scale,
    );
    let gold_str = format!(
        "{} 金币  ·  {} 零件  ·  {} 奥尘",
        world.hero.inventory.gold,
        world.hero.inventory.materials.reusable_parts,
        world.hero.inventory.materials.arcane_dust
    );
    let gsc = scale * 0.64;
    let gw = hud.measure_text(&gold_str, gsc);
    let gx = px + pw - gw - 16.0 * scale;
    if let Some(&guv) = ui_sprites.get("icon:gold") {
        let gsz = 13.0 * scale;
        hud.sprite(
            gx - gsz - 4.0 * scale,
            tab_y + (tab_h - gsz) * 0.5,
            gsz,
            gsz,
            guv,
            [255, 232, 146, 255],
        );
    }
    hud.text(
        gx + 0.8,
        tab_y + 5.2 * scale,
        gsc,
        &gold_str,
        [6, 4, 5, 235],
    );
    hud.text(gx, tab_y + 4.4 * scale, gsc, &gold_str, [248, 214, 96, 248]);

    let body_y = tab_y + tab_h + 8.0 * scale;
    let body_h = ph - (body_y - py) - 30.0 * scale;
    let left_w = (pw * 0.49).round();
    let right_x = px + left_w + 10.0 * scale;
    let right_w = pw - left_w - 24.0 * scale;

    let sel_slot = WHEEL_SLOTS[ui.wheel_slot % WHEEL_SLOTS.len()];
    let slot_matches = bag_indices_for_slot(world, sel_slot);

    // ── LEFT: Nintendo Switch 13-Slot Sculpted Radial Equipment Wheel ──
    let wheel_cx = px + 10.0 * scale + left_w * 0.5;
    let wheel_r = ((left_w * 0.35).min(body_h * 0.33)).clamp(56.0 * scale, 108.0 * scale);
    let wheel_cy = body_y + wheel_r + 22.0 * scale;

    // Ambient warm radial glow behind wheel + forged-iron carved ring track
    let outer_r = wheel_r + 23.0 * scale;
    let class_rim = rgba_u8(world.hero.class.accent_rgba());
    draw_menu_sprite(
        hud,
        ui_sprites,
        "menu:glow_round",
        wheel_cx - outer_r * 1.12,
        wheel_cy - outer_r * 1.12,
        outer_r * 2.24,
        outer_r * 2.24,
        [class_rim[0], class_rim[1], class_rim[2], 38],
    );
    hud.circle_disc(wheel_cx, wheel_cy, outer_r, 40, [14, 11, 13, 218]);
    hud.circle_ring(
        wheel_cx,
        wheel_cy,
        wheel_r - 19.0 * scale,
        wheel_r + 19.0 * scale,
        40,
        [24, 18, 16, 175],
    );
    hud.circle_ring(
        wheel_cx,
        wheel_cy,
        wheel_r + 19.5 * scale,
        wheel_r + 22.5 * scale,
        40,
        [152, 118, 62, 215],
    );
    hud.circle_ring(
        wheel_cx,
        wheel_cy,
        wheel_r + 22.5 * scale,
        wheel_r + 24.0 * scale,
        40,
        [46, 32, 20, 215],
    );
    hud.circle_ring(
        wheel_cx,
        wheel_cy,
        wheel_r - 20.5 * scale,
        wheel_r - 18.0 * scale,
        36,
        [108, 84, 48, 185],
    );

    // Center hero portrait inside official circular Switch bezel + level ribbon
    let center_r = (wheel_r * 0.38).clamp(22.0 * scale, 36.0 * scale);
    draw_menu_sprite(
        hud,
        ui_sprites,
        "menu:glow_round",
        wheel_cx - center_r * 1.65,
        wheel_cy - center_r * 1.65,
        center_r * 3.3,
        center_r * 3.3,
        [class_rim[0], class_rim[1], class_rim[2], 78],
    );
    if !draw_class_portrait(
        hud,
        ui_sprites,
        world.hero.class,
        wheel_cx,
        wheel_cy,
        center_r,
        class_rim,
    ) {
        hud.circle_disc(wheel_cx, wheel_cy, center_r, 24, [24, 18, 16, 240]);
    }
    draw_menu_sprite(
        hud,
        ui_sprites,
        "menu:sk_circle_eq",
        wheel_cx - center_r * 1.20,
        wheel_cy - center_r * 1.20,
        center_r * 2.40,
        center_r * 2.40,
        [232, 198, 128, 245],
    );
    let lv_lbl = format!("Lv.{} {}", world.hero.level, world.hero.class.name_zh());
    let lsc = scale * 0.60;
    let lvw = hud.measure_text(&lv_lbl, lsc);
    let lvh = hud.text_height(lsc);
    let lvx = wheel_cx - lvw * 0.5 - 7.0;
    let lvy = wheel_cy + center_r - 4.0 * scale;
    hud.rect_grad_v(
        lvx,
        lvy,
        lvw + 14.0,
        lvh + 4.0,
        [34, 22, 18, 242],
        [14, 10, 12, 248],
    );
    hud.rect_outline(lvx, lvy, lvw + 14.0, lvh + 4.0, 1.0, [186, 148, 78, 225]);
    hud.text(
        wheel_cx - lvw * 0.5,
        lvy + 1.5,
        lsc,
        &lv_lbl,
        [250, 226, 148, 255],
    );

    // 13 circular equipment nodes around the clock face using official Switch loot rings
    let node_r = (16.0 * scale).clamp(13.0, 21.0);
    for (wi, &slot) in WHEEL_SLOTS.iter().enumerate() {
        let ang = -std::f32::consts::FRAC_PI_2
            + (wi as f32 / WHEEL_SLOTS.len() as f32) * std::f32::consts::TAU;
        let nx = wheel_cx + ang.cos() * wheel_r;
        let ny = wheel_cy + ang.sin() * wheel_r;
        let selected = ui.tab != 2 && wi == (ui.wheel_slot % WHEEL_SLOTS.len());
        let eq = world.hero.inventory.equipped_at(slot);
        let matches = bag_indices_for_slot(world, slot);
        let has_upgrade = matches.iter().any(|&bi| {
            world
                .hero
                .inventory
                .bag
                .get(bi)
                .is_some_and(|it| world.hero.compare_item(it).is_net_upgrade())
        });
        let rim = if let Some(it) = eq {
            rgba_u8(it.rarity.color_rgba())
        } else {
            [112, 98, 82, 215]
        };

        if selected {
            let gr = node_r * 1.95;
            draw_menu_sprite(
                hud,
                ui_sprites,
                "menu:glow_round",
                nx - gr,
                ny - gr,
                gr * 2.0,
                gr * 2.0,
                if ui.tab == 0 {
                    [255, 212, 102, 165]
                } else {
                    [218, 178, 92, 115]
                },
            );
        }
        hud.circle_disc(nx, ny, node_r + 0.8, 20, [16, 12, 14, 242]);
        let icon_sz = node_r * 1.50;
        if !draw_slot_icon(
            hud,
            ui_sprites,
            slot,
            nx - icon_sz * 0.5,
            ny - icon_sz * 0.5,
            icon_sz,
            rim,
        ) {
            let short = slot.label_zh();
            let sw0 = hud.measure_text(short, scale * 0.50);
            hud.text(nx - sw0 * 0.5, ny - 5.0 * scale, scale * 0.50, short, rim);
        }
        let ring_key = if selected {
            "menu:sk_sel"
        } else if eq.is_some() {
            "menu:sk_circle_eq"
        } else {
            "menu:sk_circle"
        };
        let rr = node_r * if selected { 1.32 } else { 1.18 };
        if !draw_menu_sprite(
            hud,
            ui_sprites,
            ring_key,
            nx - rr,
            ny - rr,
            rr * 2.0,
            rr * 2.0,
            if selected { [255, 232, 138, 255] } else { rim },
        ) {
            hud.circle_ring(
                nx,
                ny,
                node_r - 1.2,
                node_r + if selected { 2.4 } else { 1.2 },
                20,
                if selected { [255, 224, 112, 255] } else { rim },
            );
        }
        // Bright green upgrade pip ▲ when bag has a stronger item for this slot
        if has_upgrade {
            let ux = nx + node_r * 0.66;
            let uy = ny - node_r * 0.72;
            hud.circle_disc(ux, uy, 5.6 * scale, 12, [14, 62, 22, 245]);
            hud.circle_ring(ux, uy, 4.8 * scale, 6.0 * scale, 12, [108, 232, 134, 240]);
            hud.text(
                ux - 3.6 * scale,
                uy - 5.5 * scale,
                scale * 0.52,
                "▲",
                [112, 255, 142, 255],
            );
        } else if !matches.is_empty() {
            let ux = nx + node_r * 0.78;
            let uy = ny - node_r * 0.78;
            hud.circle_disc(ux, uy, 5.4 * scale, 12, [28, 22, 16, 242]);
            hud.circle_ring(ux, uy, 4.6 * scale, 5.8 * scale, 12, [196, 162, 92, 235]);
            let cnt = format!("{}", matches.len());
            let cw = hud.measure_text(&cnt, scale * 0.48);
            hud.text(
                ux - cw * 0.5,
                uy - 4.8 * scale,
                scale * 0.48,
                &cnt,
                [246, 224, 158, 255],
            );
        }
    }

    // 3 sculpted Switch Total Stat Plaques directly below the radial wheel (Damage / Toughness / Recovery)
    let pill_y = (wheel_cy + wheel_r + 28.0 * scale).min(body_y + body_h - 32.0 * scale);
    let pill_gap = 6.0 * scale;
    let pill_w = ((left_w - 24.0 * scale - pill_gap * 2.0) / 3.0).max(52.0);
    let pill_h = 31.0 * scale;
    let pill_x0 = px + 14.0 * scale;
    let stats_pills = [
        (
            "伤害",
            format!("{:.0}", world.hero.stats.dps),
            [255, 204, 114, 255],
        ),
        (
            "坚韧",
            format!("{:.0}", world.hero.stats.toughness()),
            [138, 214, 255, 255],
        ),
        (
            "恢复",
            format!("{:.0}", world.hero.stats.recovery()),
            [122, 242, 154, 255],
        ),
    ];
    for (pi, (lbl, val, col)) in stats_pills.iter().enumerate() {
        let bx = pill_x0 + pi as f32 * (pill_w + pill_gap);
        hud.rect_grad_v(
            bx,
            pill_y,
            pill_w,
            pill_h,
            [28, 21, 18, 238],
            [13, 10, 12, 244],
        );
        hud.rect_outline(bx, pill_y, pill_w, pill_h, 1.1, [126, 98, 56, 210]);
        hud.rect(
            bx + 2.0,
            pill_y + 1.5,
            pill_w - 4.0,
            1.2,
            [218, 180, 104, 70],
        );
        let lw = hud.measure_text(lbl, scale * 0.58);
        hud.text(
            bx + (pill_w - lw) * 0.5,
            pill_y + 2.5 * scale,
            scale * 0.58,
            lbl,
            [202, 190, 162, 240],
        );
        let vw = hud.measure_text(val, scale * 0.78);
        hud.text(
            bx + (pill_w - vw) * 0.5 + 0.8,
            pill_y + 14.5 * scale,
            scale * 0.78,
            val,
            [6, 4, 5, 235],
        );
        hud.text(
            bx + (pill_w - vw) * 0.5,
            pill_y + 13.8 * scale,
            scale * 0.78,
            val,
            *col,
        );
    }

    // ── RIGHT: Sculpted Diablo III Slot Inspector + Bag Picker + Stat Comparison Card ──
    let preview_glow = world
        .hero
        .inventory
        .equipped_at(sel_slot)
        .map(|it| rgba_u8(it.rarity.color_rgba()))
        .or(Some([192, 148, 72, 255]));
    draw_detail_card(
        hud,
        ui_sprites,
        right_x,
        body_y,
        right_w,
        body_h,
        preview_glow,
        scale,
    );

    let rx = right_x + 11.0 * scale;
    let rw = right_w - 22.0 * scale;
    let cmp_h = 72.0 * scale;
    let cmp_y = body_y + body_h - cmp_h - 10.0 * scale;

    let preview_item: Option<&ItemInstance> = if ui.tab == 2 {
        let hdr = "全部背包（选中按 A 直接穿戴）";
        hud.text(
            rx,
            body_y + 9.0 * scale,
            scale * 0.72,
            hdr,
            [246, 218, 136, 255],
        );
        let list_y = body_y + 28.0 * scale;
        let list_h = (cmp_y - list_y - 6.0 * scale).max(60.0);
        let row_h = 30.0 * scale;
        let cols = 2usize;
        let max_rows = (list_h / (row_h + 4.0 * scale)).floor().max(1.0) as usize;
        let cap = max_rows * cols;
        let cur_row = ui.cursor / cols;
        let start_row = cur_row.saturating_sub(max_rows.saturating_sub(1));
        let start_i = start_row * cols;
        let cell_w = (rw - 6.0 * scale) * 0.5;
        if world.hero.inventory.bag.is_empty() {
            hud.text(
                rx + 6.0,
                list_y + 16.0,
                scale * 0.74,
                "背包空空如也",
                [156, 148, 138, 220],
            );
        } else {
            for (vi, (bi, it)) in world
                .hero
                .inventory
                .bag
                .iter()
                .enumerate()
                .skip(start_i)
                .take(cap)
                .enumerate()
            {
                let c = vi % cols;
                let r = vi / cols;
                let cx = rx + c as f32 * (cell_w + 6.0 * scale);
                let cy = list_y + r as f32 * (row_h + 4.0 * scale);
                let sel = bi == ui.cursor;
                let rc = rgba_u8(it.rarity.color_rgba());
                draw_gothic_row(hud, ui_sprites, cx, cy, cell_w, row_h, sel, rc);
                let isz = row_h - 6.0 * scale;
                draw_slot_icon(
                    hud,
                    ui_sprites,
                    it.slot,
                    cx + 6.0 * scale,
                    cy + 3.0 * scale,
                    isz,
                    rc,
                );
                let delta = world.hero.compare_item(it);
                let badge = if delta.is_net_upgrade() {
                    "▲"
                } else if delta.dmg_pct < -0.5 {
                    "▼"
                } else {
                    ""
                };
                let tx = cx + isz + 10.0 * scale;
                hud.text(
                    tx,
                    cy + 4.0 * scale,
                    scale * 0.60,
                    &truncate_chars(&it.display_name(), 8),
                    rc,
                );
                hud.text(
                    tx,
                    cy + 16.0 * scale,
                    scale * 0.52,
                    it.slot.label_zh(),
                    [188, 180, 164, 225],
                );
                if !badge.is_empty() {
                    let bcol = if badge == "▲" {
                        [108, 248, 134, 255]
                    } else {
                        [255, 104, 96, 255]
                    };
                    hud.text(
                        cx + cell_w - 13.0 * scale,
                        cy + 7.0 * scale,
                        scale * 0.66,
                        badge,
                        bcol,
                    );
                }
            }
        }
        world.hero.inventory.bag.get(ui.cursor)
    } else {
        // Radial Wheel Slot Inspector: Sculpted Equipped Card + Matching Bag Items
        let slot_hdr = format!("{}槽位", sel_slot.label_zh());
        hud.text(
            rx,
            body_y + 9.0 * scale,
            scale * 0.78,
            &slot_hdr,
            [248, 218, 132, 255],
        );
        let eq_y = body_y + 27.0 * scale;
        let eq_h = 44.0 * scale;
        if let Some(eq) = world.hero.inventory.equipped_at(sel_slot) {
            let rc = rgba_u8(eq.rarity.color_rgba());
            draw_gothic_row(hud, ui_sprites, rx, eq_y, rw, eq_h, true, rc);
            let isz = eq_h - 10.0 * scale;
            draw_rarity_slot(
                hud,
                ui_sprites,
                rx + 7.0 * scale,
                eq_y + 5.0 * scale,
                isz,
                isz,
                Some(eq.rarity),
                false,
            );
            draw_slot_icon(
                hud,
                ui_sprites,
                sel_slot,
                rx + 9.0 * scale,
                eq_y + 7.0 * scale,
                isz - 4.0 * scale,
                rc,
            );
            let tx = rx + isz + 14.0 * scale;
            hud.text(
                tx + 0.8,
                eq_y + 7.0 * scale,
                scale * 0.72,
                &eq.display_name(),
                [6, 4, 5, 235],
            );
            hud.text(tx, eq_y + 6.2 * scale, scale * 0.72, &eq.display_name(), rc);
            let stat_line = if eq.dmg_max > 0.0 {
                format!(
                    "已装备 · 攻击 {:.0}-{:.0} · 攻速 {:.1}",
                    eq.dmg_min, eq.dmg_max, eq.aps
                )
            } else {
                format!("已装备 · 护甲 {:.0}", eq.armor)
            };
            hud.text(
                tx,
                eq_y + 23.0 * scale,
                scale * 0.58,
                &stat_line,
                [218, 210, 192, 240],
            );
        } else {
            draw_gothic_row(
                hud,
                ui_sprites,
                rx,
                eq_y,
                rw,
                eq_h,
                false,
                [118, 102, 82, 200],
            );
            let isz = eq_h - 10.0 * scale;
            draw_rarity_slot(
                hud,
                ui_sprites,
                rx + 7.0 * scale,
                eq_y + 5.0 * scale,
                isz,
                isz,
                None,
                false,
            );
            draw_slot_icon(
                hud,
                ui_sprites,
                sel_slot,
                rx + 9.0 * scale,
                eq_y + 7.0 * scale,
                isz - 4.0 * scale,
                [108, 98, 86, 200],
            );
            hud.text(
                rx + isz + 14.0 * scale,
                eq_y + 14.0 * scale,
                scale * 0.68,
                "当前未装备",
                [158, 150, 138, 225],
            );
        }

        let sub_y = eq_y + eq_h + 8.0 * scale;
        let sub_lbl = if slot_matches.is_empty() {
            "背包中无该槽位可替换装备".to_string()
        } else if ui.tab == 1 {
            "选择替换装备（按 A 穿戴，← 返回轮盘）".to_string()
        } else {
            format!("背包可替换装备 ({}) — 按 A 进入选择", slot_matches.len())
        };
        hud.text(
            rx,
            sub_y,
            scale * 0.62,
            &sub_lbl,
            if ui.tab == 1 {
                [255, 226, 118, 255]
            } else {
                [198, 190, 174, 235]
            },
        );

        let list_y = sub_y + 17.0 * scale;
        let list_h = (cmp_y - list_y - 6.0 * scale).max(36.0);
        let row_h = 30.0 * scale;
        let max_vis = (list_h / (row_h + 4.0 * scale)).floor().max(1.0) as usize;
        let start = if ui.tab == 1 {
            ui.cursor.saturating_sub(max_vis.saturating_sub(1))
        } else {
            0
        };
        for (vi, &bag_idx) in slot_matches.iter().skip(start).take(max_vis).enumerate() {
            let idx = start + vi;
            let Some(it) = world.hero.inventory.bag.get(bag_idx) else {
                continue;
            };
            let ry = list_y + vi as f32 * (row_h + 4.0 * scale);
            let sel = (ui.tab == 1 && idx == ui.cursor) || (ui.tab == 0 && idx == 0);
            let rc = rgba_u8(it.rarity.color_rgba());
            draw_gothic_row(hud, ui_sprites, rx, ry, rw, row_h, sel, rc);
            let isz = row_h - 6.0 * scale;
            draw_rarity_slot(
                hud,
                ui_sprites,
                rx + 6.0 * scale,
                ry + 3.0 * scale,
                isz,
                isz,
                Some(it.rarity),
                sel && ui.tab == 1,
            );
            draw_slot_icon(
                hud,
                ui_sprites,
                it.slot,
                rx + 7.5 * scale,
                ry + 4.5 * scale,
                isz - 3.0 * scale,
                rc,
            );
            let tx = rx + isz + 12.0 * scale;
            hud.text(
                tx,
                ry + 4.5 * scale,
                scale * 0.66,
                &truncate_chars(&it.display_name(), 11),
                rc,
            );
            let primary = if it.dmg_max > 0.0 {
                format!("攻击 {:.0}-{:.0}", it.dmg_min, it.dmg_max)
            } else {
                format!("护甲 {:.0}", it.armor)
            };
            hud.text(
                tx,
                ry + 16.5 * scale,
                scale * 0.54,
                &primary,
                [198, 192, 176, 228],
            );

            let delta = world.hero.compare_item(it);
            let (tag, col) = if delta.is_net_upgrade() {
                (
                    format!("▲ +{:.0}%", delta.dmg_pct.max(delta.tough_pct).max(1.0)),
                    [108, 246, 134, 255],
                )
            } else if delta.dmg_pct < -0.5 || delta.tough_pct < -0.5 {
                (
                    format!("▼ {:.0}%", delta.dmg_pct.min(delta.tough_pct)),
                    [255, 108, 98, 255],
                )
            } else {
                ("━ 持平".to_string(), [172, 168, 160, 225])
            };
            let tw = hud.measure_text(&tag, scale * 0.64);
            hud.text(
                rx + rw - tw - 8.0 * scale,
                ry + 8.0 * scale,
                scale * 0.64,
                &tag,
                col,
            );
        }

        let pick_idx = if ui.tab == 1 { ui.cursor } else { 0 };
        slot_matches
            .get(pick_idx)
            .and_then(|&bi| world.hero.inventory.bag.get(bi))
    };

    // Bottom Switch 3-Metric Comparison Card (`▲伤害` / `▼坚韧` / `▲恢复`)
    draw_gothic_divider(hud, ui_sprites, rx, cmp_y - 6.0 * scale, rw, scale);
    hud.rect_grad_v(rx, cmp_y, rw, cmp_h, [18, 14, 16, 232], [10, 8, 11, 242]);
    hud.rect_outline(rx, cmp_y, rw, cmp_h, 1.0, [118, 92, 52, 200]);
    if let Some(cand) = preview_item {
        let d: ItemCompareDelta = world.hero.compare_item(cand);
        let rc = rgba_u8(cand.rarity.color_rgba());
        let title_str = format!("换装对比 · {}", truncate_chars(&cand.display_name(), 14));
        hud.text(
            rx + 8.0 * scale,
            cmp_y + 4.5 * scale,
            scale * 0.64,
            &title_str,
            rc,
        );
        let tile_y = cmp_y + 20.0 * scale;
        let tile_h = 33.0 * scale;
        let gap = 6.0 * scale;
        let tw = ((rw - 16.0 * scale - gap * 2.0) / 3.0).max(52.0);
        draw_compare_arrow_tile(
            hud,
            rx + 8.0 * scale,
            tile_y,
            tw,
            tile_h,
            "伤害",
            d.dmg_pct,
            scale,
        );
        draw_compare_arrow_tile(
            hud,
            rx + 8.0 * scale + tw + gap,
            tile_y,
            tw,
            tile_h,
            "坚韧",
            d.tough_pct,
            scale,
        );
        draw_compare_arrow_tile(
            hud,
            rx + 8.0 * scale + (tw + gap) * 2.0,
            tile_y,
            tw,
            tile_h,
            "恢复",
            d.recov_pct,
            scale,
        );
        if !cand.affixes.is_empty() {
            let af_str: String = item_affix_lines(cand, world)
                .take(2)
                .collect::<Vec<_>>()
                .join("  ·  ");
            hud.text(
                rx + 8.0 * scale,
                tile_y + tile_h + 3.0 * scale,
                scale * 0.54,
                &truncate_chars(&af_str, 26),
                [152, 202, 255, 242],
            );
        }
    } else {
        hud.text(
            rx + 10.0 * scale,
            cmp_y + 26.0 * scale,
            scale * 0.66,
            "旋转轮盘查看槽位 · 击杀怪物掉落装备后可直观对比属性",
            [172, 166, 152, 228],
        );
    }

    draw_footer_legend(
        hud,
        px + pw * 0.5,
        py + ph - 16.0 * scale,
        &[
            ("A", "进入/装备"),
            ("L1", "轮盘/全背包"),
            ("Y", "拆白蓝"),
            ("R1", "切面板"),
            ("B", "关闭"),
        ],
        scale,
    );
}

pub(crate) fn draw_wrapped_text(
    hud: &mut HudRenderer,
    x: f32,
    y0: f32,
    max_w: f32,
    sc: f32,
    text: &str,
    col: [u8; 4],
) -> f32 {
    let lh = hud.text_height(sc) + 3.0;
    let mut y = y0;
    let mut line = String::new();
    let shadow = [5, 4, 6, col[3].min(220)];
    for ch in text.chars() {
        if ch == '\n' {
            hud.text(x + 0.8, y + 0.8, sc, &line, shadow);
            hud.text(x, y, sc, &line, col);
            line.clear();
            y += lh;
            continue;
        }
        line.push(ch);
        if hud.measure_text(&line, sc) > max_w && line.chars().count() > 1 {
            line.pop();
            hud.text(x + 0.8, y + 0.8, sc, &line, shadow);
            hud.text(x, y, sc, &line, col);
            line.clear();
            line.push(ch);
            y += lh;
        }
    }
    if !line.is_empty() {
        hud.text(x + 0.8, y + 0.8, sc, &line, shadow);
        hud.text(x, y, sc, &line, col);
        y += lh;
    }
    (y - y0).max(0.0)
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn rgba_u8(c: [f32; 4]) -> [u8; 4] {
    [
        (c[0].clamp(0.0, 1.0) * 255.0) as u8,
        (c[1].clamp(0.0, 1.0) * 255.0) as u8,
        (c[2].clamp(0.0, 1.0) * 255.0) as u8,
        (c[3].clamp(0.0, 1.0) * 255.0) as u8,
    ]
}

/// Display title of an area id (falls back to the id).
fn area_title(id: &str) -> String {
    crate::areas::dir()
        .node(id)
        .map(|n| n.title.clone())
        .unwrap_or_else(|| id.to_string())
}

/// Preserve distinct recipes of the same slot and rarity. Locked rows are not actions.
pub(crate) fn available_recipes(
    all: &[CraftRecipe],
    hero_level: u32,
    artisan: u8,
) -> Vec<CraftRecipe> {
    let mut unlocked: Vec<_> = all
        .iter()
        .filter(|r| r.artisan == artisan && u32::from(r.level) <= hero_level)
        .cloned()
        .collect();
    unlocked.sort_by_key(|r| (std::cmp::Reverse(r.level), r.slot as u8, r.rarity as u8));
    unlocked
}

fn item_affix_lines<'a>(
    item: &'a ItemInstance,
    world: &'a CombatWorld,
) -> impl Iterator<Item = String> + 'a {
    let hero = &world.hero;
    let catalog = &hero.set_catalog;
    let membership = catalog.members.get(&item.template_id).map(|&(id, _)| {
        let count = catalog.count(&hero.inventory, hero.level, id);
        let Some(tiers) = catalog.tiers.get(&id) else {
            return format!("套装已穿 {count} 件 · 奖励未解析");
        };
        let active = tiers
            .iter()
            .filter(|t| usize::from(t.pieces) <= count)
            .count();
        if let Some(next) = tiers.get(active) {
            format!("套装已穿 {count} 件 · {} 件激活", next.pieces)
        } else {
            format!("套装已穿 {count} 件 · 已激活 {active} 档")
        }
    });
    let block = item.shield_block();
    let lines = membership
        .into_iter()
        .chain(block.into_iter().flat_map(|b| {
            [
                format!("{:.1}% 格挡几率", b.chance_pct),
                format!("{:.0}–{:.0} 格挡值", b.min, b.min + b.delta),
            ]
        }));
    lines.chain(
        item.affixes
            .iter()
            .filter(|a| !a.kind.is_shield())
            .map(|a| affix_text(a, world)),
    )
}

fn affix_text(af: &opend3_sim::items::ItemAffix, world: &CombatWorld) -> String {
    if af.kind == opend3_sim::items::AffixKind::PassiveGrant {
        return world
            .hero
            .passive_pool
            .iter()
            .find(|p| p.rule.and_then(|r| r.grant) == Some(af.power_sno))
            .map_or_else(
                || format!("其他职业被动 #{}", af.power_sno),
                |p| format!("装备被动 · {}", p.name),
            );
    }
    let effect = af.kind.format_zh(af.value);
    if !af.kind.targets_power() {
        return effect;
    }
    let label = world
        .hero
        .skill_pool
        .iter()
        .find(|s| s.power_sno == af.power_sno)
        .map_or_else(|| format!("技能 #{}", af.power_sno), |s| s.name.clone());
    format!("{label} {effect}")
}

fn recipe_cost(r: &CraftRecipe, world: &CombatWorld) -> String {
    [
        (r.gold_cost, "金币"),
        (r.parts_cost, "零件"),
        (r.dust_cost, "奥尘"),
        (r.crystal_cost, "水晶"),
        (r.soul_cost, "遗忘之魂"),
        (r.breath_cost, "死亡之息"),
    ]
    .into_iter()
    .filter(|(n, _)| *n > 0)
    .map(|(n, label)| format!("{label}×{n}"))
    .chain(r.equipment_cost.iter().map(|(id, n)| {
        let name = world
            .item_templates
            .iter()
            .find(|t| &t.id == id)
            .map_or(id.as_str(), |t| t.name.as_str());
        format!("消耗装备 {name}×{n}")
    }))
    .collect::<Vec<_>>()
    .join(" / ")
}

/// Jeweler panel rows: tab 0 lists equipped items with open sockets (`socket:<slot>`),
/// tab 1 the data gem combines the hero holds gems for (`combine:<index>`).
pub(crate) fn jeweler_rows(world: &CombatWorld, tab: u8) -> Vec<CraftRecipe> {
    let inv = &world.hero.inventory;
    let row = |id: String, name: String, slot: EquipSlot, rarity, gold| CraftRecipe {
        id,
        name,
        slot,
        rarity,
        gold_cost: gold,
        parts_cost: 0,
        dust_cost: 0,
        crystal_cost: 0,
        soul_cost: 0,
        breath_cost: 0,
        gem_cost: Vec::new(),
        equipment_cost: Vec::new(),
        artisan: 1,
        level: 1,
        result: String::new(),
        fixed_affixes: Vec::new(),
        random_affixes: 0,
    };
    let gem_name = |id: &str| {
        world
            .gem_defs
            .iter()
            .find(|g| g.id == id)
            .map_or(id.to_string(), |g| g.name.clone())
    };
    if tab == 0 {
        EquipSlot::ALL
            .iter()
            .filter_map(|&s| {
                let it = inv.equipped_at(s)?;
                let open = opend3_sim::items::open_sockets(it);
                (open > 0).then(|| {
                    row(
                        format!("socket:{}", s as u8),
                        format!("{} · {}（{} 个空镶孔）", s.label_zh(), it.name, open),
                        s,
                        it.rarity,
                        0,
                    )
                })
            })
            .collect()
    } else {
        let mut rows: Vec<CraftRecipe> = world
            .gem_recipes
            .iter()
            .enumerate()
            .filter(|(_, r)| inv.gem_count(&r.from) > 0 && u32::from(r.level) <= world.hero.level)
            .map(|(i, r)| {
                let mut display = row(
                    format!("combine:{i}"),
                    format!("{}×{} → {}", gem_name(&r.from), r.count, gem_name(&r.to)),
                    EquipSlot::Amulet,
                    opend3_sim::items::ItemRarity::Magic,
                    r.gold,
                );
                display.breath_cost = r.breath_cost;
                display.level = r.level;
                display
            })
            .collect();
        // Jewelry the jeweler crafts from data (rings / amulets with gem costs).
        rows.extend(
            available_recipes(&world.craft_recipes, world.hero.level, 1)
                .into_iter()
                .map(|mut r| {
                    let gems: Vec<String> = r
                        .gem_cost
                        .iter()
                        .map(|(g, n)| format!("{}×{n}", gem_name(g)))
                        .collect();
                    if !gems.is_empty() {
                        r.name = format!("{}（{}）", r.name, gems.join("、"));
                    }
                    r.id = format!("craft:{}", r.id);
                    r
                }),
        );
        rows
    }
}

impl UiState {
    fn confirm_jeweler(&mut self, world: &mut CombatWorld) {
        let Some(r) = self.recipes.get(self.cursor).cloned() else {
            return;
        };
        let res = if let Some(s) = r.id.strip_prefix("socket:") {
            let slot = s.parse().ok().and_then(EquipSlot::from_u8);
            match slot {
                Some(slot) => world
                    .hero
                    .inventory
                    .socket_best_gem(slot, &world.gem_defs, &world.item_templates)
                    .map(|g| format!("镶嵌成功：{g}")),
                None => Err("无效部位"),
            }
        } else if let Some(id) = r.id.strip_prefix("craft:") {
            match world.craft_recipes.iter().find(|c| c.id == id).cloned() {
                Some(rc) => world
                    .hero
                    .inventory
                    .craft(
                        &rc,
                        world.hero.level,
                        &world.item_templates,
                        &world.affix_defs,
                        &mut self.rng,
                    )
                    .map(|it| format!("制作成功：{}", it.display_name())),
                None => Err("无效配方"),
            }
        } else if let Some(i) = r.id.strip_prefix("combine:") {
            match i
                .parse::<usize>()
                .ok()
                .and_then(|i| world.gem_recipes.get(i).cloned())
            {
                Some(rc) => world
                    .hero
                    .inventory
                    .combine_gems_at_level(&rc, world.hero.level, rc.level)
                    .map(|_| format!("合成成功：{}", r.name)),
                None => Err("无效配方"),
            }
        } else {
            Err("无效操作")
        };
        match res {
            Ok(msg) => {
                world.hero.recompute_stats(&world.exp_table);
                world.sound_events.push(SoundEvent::ItemEquip);
                world.push_toast(msg, [0.55, 0.9, 1.0, 1.0]);
            }
            Err(e) => world.push_toast(e, [1.0, 0.35, 0.3, 1.0]),
        }
        self.refresh_artisan_rows(world);
    }
}
