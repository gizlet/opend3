//! Playable world loop: stitched areas, 30 Hz staggered CPU skinning (hero, town NPCs, monsters),
//! weapon attachments, M2a combat/AI (`opend3-sim`), live area switching, and Diablo-style HUD.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use game_kit_gfx::{GfxDevice, RenderTargetId, TextureId};
use game_kit_host::input::{Button, InputHost};
use game_kit_host::sdl::{SdlEvent, WindowConfig};
use opend3_formats::appearance::Appearance;
use opend3_formats::world_data::SceneRole;
use opend3_formats::NAV_CELL_SIZE;
use opend3_pack::preset::resolve_hero_appearance_sno;
use opend3_pack::{
    npc_role, portal_kind, PackRuntime, PackedAnimClip, PackedAreaLight, PackedAreaWeather,
    PackedBossDef, PackedDrlgPoolTile, PackedGizmo, PackedHeroAnims, PackedItemTemplate,
    PackedMonsterArchetype, PackedPortal, PackedTownNpc, PackedWorldNode, ANIM_IDLE,
    ANIM_SLOT_COUNT,
};
use opend3_render::hud::MINIMAP_SIZE;
use opend3_render::math::{
    from_quat_pos_scale, mul_mat4, project_to_screen, rotation_z, shadow_projection_matrix,
    translation, Frustum, Mat4,
};
use opend3_render::particles::{
    fx_tile, ParticleQuad, ParticleSystem, MAX_PARTICLES_DESKTOP, MAX_PARTICLES_HANDHELD,
};
use opend3_render::skin::{SkinInstance, SkinTemplate};
use opend3_render::{CullSphere, DrawCall, FrameStats, FxBeam, FxOrb, GpuAppearance, Renderer};
use opend3_sim::combat::{
    AnimState, CombatInput, CombatWorld, HeroSim, MonsterBehavior, MonsterStats, PopupKind,
    ShrineKind, SoundEvent, WorldPropKind, HERO_CLEAVE_RANGE, HERO_POTION_COOLDOWN,
};
use opend3_sim::drlg::{verify_nav_connected, ConnectedDungeon, DrlgTileDef};
use opend3_sim::items::{DropKind, EquipSlot, Inventory, ItemRarity, ItemTemplate};
use opend3_sim::quest::{LoreEntry, QuestEvent, QuestLog};
use opend3_sim::save::{SaveData, SAVE_FORMAT_VERSION};
use opend3_sim::skills::{
    synthesize_skill_spec, HeroClass, PassiveSpec, SkillEffect, SkillSpec, ACTIVE_SKILL_SLOTS,
};
use opend3_sim::story::{KillSite, SpawnRequest, Story};
use opend3_sim::{NavTile, NavWorld};

use crate::audio::{verify_audio_pack, GameAudio};
use crate::ui::{draw_modal_panel, draw_world_overlays, UiPanel, UiState};
use crate::video::{play_cutscene_interactive, render_cutscene_frame_to_target, verify_video_pack};

use crate::{
    make_frame, Opts, SCANCODE_A, SCANCODE_D, SCANCODE_DOWN, SCANCODE_E, SCANCODE_EQUALS,
    SCANCODE_ESCAPE, SCANCODE_H, SCANCODE_LEFT, SCANCODE_MINUS, SCANCODE_Q, SCANCODE_RIGHT,
    SCANCODE_S, SCANCODE_UP, SCANCODE_W,
};

const SCANCODE_C: usize = 6;
const SCANCODE_F: usize = 9;
const SCANCODE_G: usize = 10;
const SCANCODE_I: usize = 12;
const SCANCODE_J: usize = 13;
const SCANCODE_K: usize = 14;
const SCANCODE_L: usize = 15;
const SCANCODE_M: usize = 16;
const SCANCODE_N: usize = 17;
const SCANCODE_O: usize = 18;
const SCANCODE_P: usize = 19;
const SCANCODE_R: usize = 21;
const SCANCODE_U: usize = 24;
const SCANCODE_Y: usize = 28;
const SCANCODE_1: usize = 30;
const SCANCODE_2: usize = 31;
const SCANCODE_3: usize = 32;
const SCANCODE_4: usize = 33;
const SCANCODE_5: usize = 34;
const SCANCODE_6: usize = 35;
const SCANCODE_RETURN: usize = 40;
const SCANCODE_TAB: usize = 43;
const SCANCODE_SPACE: usize = 44;
const SCANCODE_F5: usize = 62;
const SCANCODE_LSHIFT: usize = 225;

const WAVE_MONSTER_COUNT: usize = 12;

pub enum WorldSource {
    Casc(Box<opend3_formats::casc::CascArchive>),
    Pack(Box<PackRuntime>),
}

struct PropInstance {
    /// Index in the current area's stable NPC list for step-only speakers.
    step_speaker: Option<usize>,
    app_sno: i32,
    model: Mat4,
    pos: [f32; 3],
    has_shadow: bool,
    idle_anim_sno: i32,
    phase_offset: f32,
}

pub(crate) struct AreaMeta {
    area_id: String,
    area_title: String,
    pub(crate) spawn_hint: Option<[f32; 2]>,
    default_yaw: f32,
    default_pitch: f32,
    default_dist: f32,
    clear_rgba: [f32; 4],
    tile_apps_meta: Vec<(i32, f32, f32)>,
    props: Vec<PropInstance>,
    portals: Vec<PackedPortal>,
    pub(crate) nav: NavWorld,
    pub(crate) tiles: Vec<(i32, [f32; 2])>,
}

fn canonical_area(name: &str) -> String {
    name.to_ascii_lowercase()
}

fn class_intro_clip_id(cls: HeroClass) -> &'static str {
    match cls {
        HeroClass::Barbarian => "intro_barbarian",
        HeroClass::DemonHunter => "intro_demonhunter",
        HeroClass::Wizard => "intro_wizard",
        HeroClass::WitchDoctor => "intro_witchdoctor",
        HeroClass::Monk => "intro_monk",
        HeroClass::Crusader => "intro_crusader",
        HeroClass::Necromancer => "intro_necromancer",
    }
}

fn role_from_u8(v: u8) -> SceneRole {
    match v {
        0 => SceneRole::Entrance,
        1 => SceneRole::Exit,
        2 => SceneRole::DeadEnd,
        3 => SceneRole::Hall,
        5 => SceneRole::Filler,
        _ => SceneRole::Normal,
    }
}

pub(crate) fn prepare_area_with_seed(
    source: &WorldSource,
    area_name: &str,
    no_props: bool,
    seed_override: Option<u64>,
) -> Result<AreaMeta, String> {
    match source {
        WorldSource::Casc(_) => Err(format!(
            "area `{area_name}`: `opend3 world` runs from a packed dataset; run `opend3 pack` first"
        )),
        WorldSource::Pack(pack) => {
            let nodes = pack.catalog.world_nodes();
            if let Some(node) = nodes.iter().find(|n| n.id == area_name && n.is_drlg) {
                return prepare_drlg_area(pack, node, &nodes, no_props, seed_override);
            }
            let area = pack.world.read_area(area_name).map_err(|e| e.to_string())?;
            let mut nav = NavWorld::default();
            let mut tile_apps_meta = Vec::with_capacity(area.tiles.len());
            for t in area.tiles {
                nav.push_tile(NavTile {
                    origin_x: t.origin_x,
                    origin_y: t.origin_y,
                    squares_x: t.squares_x as usize,
                    squares_y: t.squares_y as usize,
                    squares: t.squares,
                });
                tile_apps_meta.push((t.app_sno, t.origin_x, t.origin_y));
            }
            let props: Vec<PropInstance> = if no_props {
                Vec::new()
            } else {
                area.props
                    .iter()
                    .enumerate()
                    .map(|(i, p)| PropInstance {
                        step_speaker: None,
                        app_sno: p.app_sno,
                        model: from_quat_pos_scale(p.quat_xyzw, p.pos, p.scale),
                        pos: p.pos,
                        has_shadow: p.has_shadow,
                        idle_anim_sno: p.idle_anim_sno,
                        phase_offset: (i as f32) * 0.43,
                    })
                    .collect()
            };
            let mut portals: Vec<_> = pack
                .catalog
                .portals()
                .into_iter()
                .filter(|p| p.from_area == area.id)
                .collect();
            place_portals(&nav, area.spawn_hint, &mut portals)
                .map_err(|e| format!("{}: {e}", area.id))?;
            Ok(AreaMeta {
                area_id: area.id.clone(),
                area_title: area.title.clone(),
                spawn_hint: area.spawn_hint,
                default_yaw: area.default_yaw,
                default_pitch: area.default_pitch,
                default_dist: area.default_dist,
                clear_rgba: area.clear_rgba,
                tile_apps_meta,
                props,
                portals,
                nav,
                tiles: Vec::new(),
            })
        }
    }
}

/// Consume one tile at a time. Transfer its navigation squares without a copy.
fn dungeon_navigation(
    pack: &PackRuntime,
    dungeon: &ConnectedDungeon,
    mut visit: impl FnMut(&opend3_pack::PackedTile, &[opend3_pack::PackedProp], f32, f32),
) -> Result<NavWorld, String> {
    let mut nav = NavWorld::default();
    for pl in &dungeon.layout.placements {
        let area = pack
            .world
            .read_area(&pl.area_key)
            .map_err(|e| e.to_string())?;
        let tile = area
            .tiles
            .into_iter()
            .next()
            .ok_or_else(|| format!("missing tile {}", pl.area_key))?;
        visit(&tile, &area.props, pl.origin_x, pl.origin_y);
        nav.push_tile(NavTile {
            origin_x: pl.origin_x,
            origin_y: pl.origin_y,
            squares_x: usize::from(tile.squares_x),
            squares_y: usize::from(tile.squares_y),
            squares: tile.squares,
        });
    }
    Ok(nav)
}

fn build_drlg_defs(tiles: &[PackedDrlgPoolTile], pool_id: &str) -> Vec<DrlgTileDef> {
    tiles
        .iter()
        .filter(|t| t.pool_id == pool_id)
        .map(|t| DrlgTileDef {
            scene_sno: t.scene_sno,
            area_key: t.area_key.clone(),
            exit_mask: t.exit_mask,
            role: role_from_u8(t.role),
        })
        .collect()
}

fn area_dungeon(
    pack: &PackRuntime,
    node: &PackedWorldNode,
    seed: u64,
) -> Result<ConnectedDungeon, String> {
    let defs = build_drlg_defs(&pack.catalog.drlg_pools(), &node.pool_id);
    let exits = opend3_pack::world_build::quest_exits(&pack.world, node, &pack.catalog.gizmos());
    opend3_pack::world_build::generate_area_dungeon(
        &pack.world,
        &defs,
        &exits,
        seed,
        usize::from(node.rooms).max(2),
    )
    .map_err(|e| format!("{} / {}: {e}", node.id, node.pool_id))
}

fn prepare_drlg_area(
    pack: &PackRuntime,
    node: &PackedWorldNode,
    all_nodes: &[PackedWorldNode],
    no_props: bool,
    seed_override: Option<u64>,
) -> Result<AreaMeta, String> {
    let seed = seed_override.unwrap_or(node.seed);
    let dungeon = area_dungeon(pack, node, seed)?;
    let layout = &dungeon.layout;
    let mut tile_apps_meta = Vec::with_capacity(layout.placements.len());
    let mut props = Vec::new();
    let nav = dungeon_navigation(pack, &dungeon, |tile, tile_props, ox, oy| {
        tile_apps_meta.push((tile.app_sno, ox, oy));
        if !no_props {
            for (i, p) in tile_props.iter().enumerate() {
                let wp = [p.pos[0] + ox, p.pos[1] + oy, p.pos[2]];
                props.push(PropInstance {
                    step_speaker: None,
                    app_sno: p.app_sno,
                    model: from_quat_pos_scale(p.quat_xyzw, wp, p.scale),
                    pos: wp,
                    has_shadow: p.has_shadow,
                    idle_anim_sno: p.idle_anim_sno,
                    phase_offset: (i as f32) * 0.37,
                });
            }
        }
    })?;
    let ent_pos = dungeon.centers[layout.entrance_idx];
    let exit_pos = dungeon.centers[layout.exit_idx];
    let ent_hint = [ent_pos[0], ent_pos[1]];
    let title_of = |id: &str| {
        all_nodes
            .iter()
            .find(|n| n.id == id)
            .map(|n| n.title.clone())
            .unwrap_or_else(|| id.to_string())
    };
    let mut portals = Vec::new();
    let directory = crate::areas::dir();
    let home = directory.hub(node.act).unwrap_or_default();
    let branches: Vec<_> = pack
        .catalog
        .portals()
        .into_iter()
        .filter(|p| p.from_area == node.id)
        .collect();
    let mut links = node
        .links
        .iter()
        .filter(|id| !branches.iter().any(|p| &p.to_area == *id));
    let back_id = links.next().map(String::as_str).unwrap_or(home);
    portals.push(PackedPortal {
        from_area: node.id.clone(),
        to_area: back_id.to_string(),
        pos: ent_pos,
        label: format!("返回 {}", title_of(back_id)),
        kind: portal_kind::STAIRS_UP,
    });
    if let Some(next_id) = links.next() {
        portals.push(PackedPortal {
            from_area: node.id.clone(),
            to_area: next_id.clone(),
            pos: exit_pos,
            label: format!("前往 {}", title_of(next_id)),
            kind: portal_kind::STAIRS_DOWN,
        });
    } else {
        portals.push(PackedPortal {
            from_area: node.id.clone(),
            to_area: home.to_string(),
            pos: exit_pos,
            label: format!("传送 {}", title_of(home)),
            kind: portal_kind::PORTAL,
        });
    }

    // The quest grid is a separate streamed map. Keep the existing links
    // intact and use a distinct reachable room for each additional portal.
    for mut portal in branches {
        if portals.iter().any(|p| p.to_area == portal.to_area) {
            continue;
        }
        portal.pos = dungeon
            .centers
            .iter()
            .copied()
            .filter(|c| !portals.iter().any(|p| p.pos == *c))
            .max_by(|a, b| {
                let distance =
                    |c: &[f32; 3]| (c[0] - ent_pos[0]).powi(2) + (c[1] - ent_pos[1]).powi(2);
                distance(a).total_cmp(&distance(b))
            })
            .unwrap_or(exit_pos);
        portals.push(portal);
    }
    place_portals(&nav, Some(ent_hint), &mut portals).map_err(|e| format!("{}: {e}", node.id))?;
    Ok(AreaMeta {
        area_id: node.id.clone(),
        area_title: format!("{} #{:x}", node.title, seed & 0xFFFF),
        spawn_hint: Some(ent_hint),
        default_yaw: 45.0,
        default_pitch: 48.0,
        default_dist: 42.0,
        clear_rgba: [0.03, 0.035, 0.055, 1.0],
        tile_apps_meta,
        props,
        portals,
        nav,
        tiles: layout
            .placements
            .iter()
            .map(|p| (p.scene_sno, [p.origin_x, p.origin_y]))
            .collect(),
    })
}

fn upload_static_app(
    source: &WorldSource,
    renderer: &mut Renderer,
    gpu: &mut GfxDevice,
    app_sno: i32,
    max_tex: u32,
) -> Result<GpuAppearance, String> {
    match source {
        WorldSource::Casc(arc) => {
            let raw = arc.read_sno(app_sno).map_err(|e| e.to_string())?;
            let app = Appearance::parse(&raw).map_err(|e| e.to_string())?;
            renderer.upload_appearance(gpu, arc, &app, 0, max_tex, false)
        }
        WorldSource::Pack(pack) => {
            let pa = pack
                .world
                .read_appearance(app_sno)
                .map_err(|e| e.to_string())?;
            renderer.upload_packed_appearance(gpu, &pack.textures, &pa)
        }
    }
}

fn load_skin_template(
    pack: &PackRuntime,
    renderer: &mut Renderer,
    gpu: &mut GfxDevice,
    templates: &mut HashMap<i32, SkinTemplate>,
    app_sno: i32,
) -> bool {
    if templates.contains_key(&app_sno) {
        return true;
    }
    let Ok(pa) = pack.world.read_appearance(app_sno) else {
        return false;
    };
    if pa.bones.is_empty() {
        return false;
    }
    if let Ok(tmpl) = SkinTemplate::from_packed(renderer, gpu, &pack.textures, &pa) {
        templates.insert(app_sno, tmpl);
        true
    } else {
        false
    }
}

fn load_clip(
    pack: &PackRuntime,
    clips: &mut HashMap<(i32, i32), PackedAnimClip>,
    app_sno: i32,
    anim_sno: i32,
) {
    if anim_sno <= 0 || clips.contains_key(&(app_sno, anim_sno)) {
        return;
    }
    if let Ok(c) = pack.world.read_clip(app_sno, anim_sno) {
        clips.insert((app_sno, anim_sno), c);
    }
}

struct LoadedAreaGpu {
    tile_apps: Vec<(GpuAppearance, Mat4)>,
    prop_apps: HashMap<i32, GpuAppearance>,
    props: Vec<PropInstance>,
    /// `(prop_index, SkinInstance)` for animated town NPCs.
    npc_skins: HashMap<usize, SkinInstance>,
    monster_skins: HashMap<u32, SkinInstance>,
    summon_skins: HashMap<u32, SkinInstance>,
    area_title: String,
    clear_rgba: [f32; 4],
    default_yaw: f32,
    default_pitch: f32,
    default_dist: f32,
    spawn: [f32; 3],
    waypoint_pos: Option<[f32; 3]>,
    portals: Vec<PackedPortal>,
    explored: HashSet<(i32, i32)>,
    last_reveal_cell: Option<(i32, i32)>,
    mm_base_rgba: Vec<u8>,
    mm_base_key: ([i32; 2], i32, usize),
    last_stats: FrameStats,
    hero_anim_event: bool,
}

impl LoadedAreaGpu {
    fn empty() -> Self {
        Self {
            tile_apps: Vec::new(),
            prop_apps: HashMap::new(),
            props: Vec::new(),
            npc_skins: HashMap::new(),
            monster_skins: HashMap::new(),
            summon_skins: HashMap::new(),
            area_title: String::new(),
            clear_rgba: [0.0, 0.0, 0.0, 1.0],
            default_yaw: 45.0,
            default_pitch: 46.0,
            default_dist: 44.0,
            spawn: [0.0; 3],
            waypoint_pos: None,
            portals: Vec::new(),
            explored: HashSet::new(),
            last_reveal_cell: None,
            mm_base_rgba: Vec::new(),
            mm_base_key: ([i32::MIN, i32::MIN], i32::MIN, usize::MAX),
            last_stats: FrameStats::default(),
            hero_anim_event: false,
        }
    }

    fn destroy(self, renderer: &Renderer, gpu: &mut GfxDevice) {
        for (ga, _) in self.tile_apps {
            renderer.destroy_appearance(gpu, ga);
        }
        for ga in self.prop_apps.into_values() {
            renderer.destroy_appearance(gpu, ga);
        }
        for inst in self.npc_skins.into_values() {
            inst.destroy(gpu);
        }
        for inst in self.monster_skins.into_values() {
            inst.destroy(gpu);
        }
        for inst in self.summon_skins.into_values() {
            inst.destroy(gpu);
        }
    }
}

/// Spawn the same background wave for interactive play and graph validation.
fn populate_area(
    world: &mut CombatWorld,
    monster_stats: &[MonsterStats],
    allowed_monsters: &[usize],
) {
    if !allowed_monsters.is_empty() {
        world.set_minion_pool(monster_stats, allowed_monsters);
    }
    let flags = crate::areas::dir().flags(&world.area_id);
    world.set_safe(flags.safe);
    world.area_outdoor = flags.outdoor;
    if !world.is_town && !monster_stats.is_empty() && !allowed_monsters.is_empty() {
        world.spawn_wave_filtered(monster_stats, allowed_monsters, WAVE_MONSTER_COUNT);
        if flags.outdoor || flags.dungeon {
            if let Some(gidx) = allowed_monsters.iter().copied().find(|&i| {
                monster_stats
                    .get(i)
                    .is_some_and(|m| m.behavior == MonsterBehavior::Goblin)
            }) {
                if let Some(id) = world.spawn_treasure_goblin(gidx, None) {
                    if let Some(goblin) = world.monsters.iter_mut().find(|m| m.id == id) {
                        goblin.monster_type = monster_stats[gidx].monster_type;
                    }
                }
            }
        }
    }
}

/// Fixed quest scenery belongs to the current map and survives only until
/// its per-instance damage event is recorded in the quest checkpoint.
pub(crate) fn load_quest_props(
    world: &mut CombatWorld,
    story: &Story,
    gizmos: &[PackedGizmo],
) -> Result<(), String> {
    for o in story
        .quests
        .iter()
        .flat_map(|q| &q.steps)
        .flat_map(|s| &s.sets)
        .flat_map(|s| &s.objectives)
        .filter(|o| o.kind == opend3_sim::story::ObjectiveKind::DestroyProp)
    {
        if o.area != world.area_id {
            continue;
        }
        let mut sites = HashSet::new();
        for i in 0..o.needed {
            let id = o.gizmo_id(i);
            let mut matching = gizmos.iter().filter(|g| g.area_id == o.area && g.id == id);
            let g = matching
                .next()
                .ok_or_else(|| format!("missing quest object {id} in {}", o.area))?;
            if matching.next().is_some()
                || !sites.insert([g.pos[0].to_bits(), g.pos[1].to_bits()])
                || !world.add_quest_prop(&id, g.pos, g.app_sno)
            {
                return Err(format!(
                    "invalid or duplicate quest object {id} in {}",
                    o.area
                ));
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn load_area_from_meta(
    source: &WorldSource,
    renderer: &mut Renderer,
    gpu: &mut GfxDevice,
    opts: &Opts,
    mut meta: AreaMeta,
    existing_hero: Option<HeroSim>,
    skin_templates: &mut HashMap<i32, SkinTemplate>,
    clips: &mut HashMap<(i32, i32), PackedAnimClip>,
    monster_stats: &[MonsterStats],
    allowed_monsters: &[usize],
    npcs: &mut [PackedTownNpc],
    gizmos: &mut [PackedGizmo],
    story: &Story,
    prop_templates: &[(u8, u8, String, i32)],
) -> Result<(CombatWorld, LoadedAreaGpu), String> {
    let spawn = meta
        .nav
        .find_spawn(meta.spawn_hint)
        .ok_or_else(|| "no walkable spawn square".to_string())?;
    let mut world = CombatWorld::new(meta.nav, meta.area_id.clone(), spawn, existing_hero);
    // Resolve actors once for both interaction hit tests and graphics. A fixed
    // marker may project to a different island in the packed navigation.
    place_unanchored(npcs, gizmos, &world.area_id, &world.nav, spawn, &meta.tiles);
    {
        for (ni, npc) in npcs.iter().enumerate() {
            if npc.area_id == world.area_id && npc.app_sno > 0 && !npc.placed_at_runtime() {
                meta.props.push(PropInstance {
                    step_speaker: matches!(
                        npc.role,
                        npc_role::STEP_SPEAKER | npc_role::STEP_OBSERVER
                    )
                    .then_some(ni),
                    app_sno: npc.app_sno,
                    model: from_quat_pos_scale(rotation_z(npc.yaw), npc.pos, 1.0),
                    pos: npc.pos,
                    has_shadow: true,
                    idle_anim_sno: npc.idle_anim_sno,
                    phase_offset: (ni as f32) * 0.9,
                });
            }
        }
        for gz in gizmos.iter() {
            if gz.area_id == world.area_id
                && gz.app_sno > 0
                && !gz.placed_at_runtime()
                && !story.is_breakable(&gz.area_id, &gz.id)
            {
                meta.props.push(PropInstance {
                    step_speaker: None,
                    app_sno: gz.app_sno,
                    model: from_quat_pos_scale(rotation_z(0.0), gz.pos, 1.0),
                    pos: gz.pos,
                    has_shadow: true,
                    idle_anim_sno: -1,
                    phase_offset: 0.0,
                });
            }
        }
    }
    let directory = crate::areas::dir();
    if let WorldSource::Pack(pack) = source {
        world.monster_loadouts = directory.loadouts(pack);
        world.drop_policy = pack.catalog.drop_policy()?;
    }
    populate_area(&mut world, monster_stats, allowed_monsters);
    let flags = directory.flags(&world.area_id);
    if !world.is_town && !prop_templates.is_empty() {
        let pseed = area_prop_seed(&world.area_id, opts.drlg_seed);
        world.spawn_interact_props(prop_templates, pseed, flags.outdoor, flags.dungeon);
    }
    load_quest_props(&mut world, story, gizmos)?;

    let view_max_tex = opts.max_tex.unwrap_or(1024);
    let mut tile_apps = Vec::with_capacity(meta.tile_apps_meta.len());
    for &(app_sno, ox, oy) in &meta.tile_apps_meta {
        let ga = upload_static_app(source, renderer, gpu, app_sno, view_max_tex)?;
        tile_apps.push((ga, translation([ox, oy, 0.0])));
    }

    let mut prop_apps: HashMap<i32, GpuAppearance> = HashMap::new();
    let mut npc_skins: HashMap<usize, SkinInstance> = HashMap::new();
    for (pi, p) in meta.props.iter().enumerate() {
        if let WorldSource::Pack(pack) = source {
            if p.idle_anim_sno > 0
                && load_skin_template(pack, renderer, gpu, skin_templates, p.app_sno)
            {
                load_clip(pack, clips, p.app_sno, p.idle_anim_sno);
                if clips.contains_key(&(p.app_sno, p.idle_anim_sno)) {
                    if let Ok(inst) = SkinInstance::new(gpu, &skin_templates[&p.app_sno], pi as u32)
                    {
                        npc_skins.insert(pi, inst);
                        continue;
                    }
                }
            }
        }
        if prop_apps.contains_key(&p.app_sno) {
            continue;
        }
        if let Ok(ga) = upload_static_app(source, renderer, gpu, p.app_sno, view_max_tex) {
            prop_apps.insert(p.app_sno, ga);
        }
    }
    for ip in &world.interact_props {
        if ip.app_sno > 0 && !prop_apps.contains_key(&ip.app_sno) {
            match upload_static_app(source, renderer, gpu, ip.app_sno, view_max_tex) {
                Ok(ga) => {
                    prop_apps.insert(ip.app_sno, ga);
                }
                Err(e) if ip.quest_marker.is_some() => {
                    return Err(format!("missing quest scenery {}: {e}", ip.app_sno))
                }
                Err(_) => {}
            }
        }
    }

    let waypoint_pos = flags.hub.then_some(spawn);

    let mut area_gpu = LoadedAreaGpu {
        tile_apps,
        prop_apps,
        props: meta.props,
        npc_skins,
        monster_skins: HashMap::new(),
        summon_skins: HashMap::new(),
        area_title: meta.area_title,
        clear_rgba: meta.clear_rgba,
        default_yaw: meta.default_yaw,
        default_pitch: meta.default_pitch,
        default_dist: meta.default_dist,
        spawn,
        waypoint_pos,
        portals: meta.portals,
        explored: HashSet::new(),
        last_reveal_cell: None,
        mm_base_rgba: Vec::new(),
        mm_base_key: ([i32::MIN, i32::MIN], i32::MIN, usize::MAX),
        last_stats: FrameStats::default(),
        hero_anim_event: false,
    };

    if let WorldSource::Pack(_) = source {
        let archetypes = match source {
            WorldSource::Pack(pack) => pack.world.monsters(),
            _ => &[],
        };
        sync_monster_skins(
            gpu,
            &world,
            archetypes,
            None,
            skin_templates,
            &mut area_gpu.monster_skins,
        );
    }

    Ok((world, area_gpu))
}

fn sync_monster_skins(
    gpu: &mut GfxDevice,
    world: &CombatWorld,
    archetypes: &[PackedMonsterArchetype],
    boss_def: Option<&PackedBossDef>,
    skin_templates: &HashMap<i32, SkinTemplate>,
    monster_skins: &mut HashMap<u32, SkinInstance>,
) {
    let alive_ids: HashSet<u32> = world.monsters.iter().map(|m| m.id).collect();
    let dead_ids: Vec<u32> = monster_skins
        .keys()
        .copied()
        .filter(|id| !alive_ids.contains(id))
        .collect();
    for id in dead_ids {
        if let Some(inst) = monster_skins.remove(&id) {
            inst.destroy(gpu);
        }
    }
    for m in &world.monsters {
        if monster_skins.contains_key(&m.id) {
            continue;
        }
        let app_sno = if m.is_boss {
            boss_def.map_or(-1, |b| b.app_sno)
        } else {
            archetypes.get(m.kind_idx).map_or(-1, |a| a.app_sno)
        };
        if let Some(tmpl) = skin_templates.get(&app_sno) {
            if let Ok(inst) = SkinInstance::new(gpu, tmpl, m.id) {
                monster_skins.insert(m.id, inst);
            }
        }
    }
}

fn pick_clip<'a>(
    clips: &'a HashMap<(i32, i32), PackedAnimClip>,
    app_sno: i32,
    anims: &[i32; ANIM_SLOT_COUNT],
    state: AnimState,
) -> Option<&'a PackedAnimClip> {
    let primary = anims[state.as_index()];
    if primary > 0 {
        if let Some(c) = clips.get(&(app_sno, primary)) {
            return Some(c);
        }
    }
    let idle = anims[ANIM_IDLE];
    if idle > 0 {
        clips.get(&(app_sno, idle))
    } else {
        None
    }
}

#[derive(Default)]
pub(crate) struct Transition {
    pub next: Option<u8>,
    pub hero: Option<SaveData>,
}

fn is_encounter_floor_site(o: &opend3_sim::story::Objective) -> bool {
    o.kind == opend3_sim::story::ObjectiveKind::KillActor
        && !o.sites.is_empty()
        && (o.approximation.starts_with("marked group for ")
            || o.approximation.starts_with("marked encounter for "))
}

pub fn run_world(source: WorldSource, opts: &Opts) -> Result<(), String> {
    run_session(source, opts, &mut Transition::default())
}

pub(crate) fn run_session(
    source: WorldSource,
    opts: &Opts,
    transition: &mut Transition,
) -> Result<(), String> {
    let WorldSource::Pack(pack) = &source else {
        return Err("world requires a packed dataset, run `opend3 pack` first".into());
    };
    crate::areas::install(crate::areas::AreaDirectory::from_pack(pack));
    let directory = crate::areas::dir();
    let save_path = opts.save_path();
    let loaded_save = match transition.hero.take() {
        Some(sv) => Some(sv),
        None => save_path
            .as_ref()
            .filter(|p| p.is_file())
            .map(SaveData::read_file)
            .transpose()?,
    };
    let start_area = if !opts.area.is_empty() {
        let n = directory
            .node(&opts.area)
            .ok_or_else(|| format!("unknown area `{}`", opts.area))?;
        if opts.act.is_some_and(|act| n.act != act) {
            return Err("--area is outside the requested act".into());
        }
        n.id.clone()
    } else if let Some(saved) = loaded_save
        .as_ref()
        .and_then(|sv| directory.node(&sv.area_id))
        .filter(|n| opts.act.is_none_or(|a| n.act == a))
    {
        saved.id.clone()
    } else {
        match opts.act {
            Some(a) => directory
                .hub(a)
                .ok_or_else(|| format!("act {a} not found in pack"))?,
            None => directory.start_area().ok_or("pack has no playable areas")?,
        }
        .to_string()
    };
    directory.set_seed(&start_area, opts.drlg_seed);
    let initial_meta = prepare_area_with_seed(
        &source,
        &canonical_area(&start_area),
        opts.no_props,
        opts.drlg_seed,
    )?;
    let monster_stats = monster_table(pack);
    let (cast_inputs, discipline) = pack.catalog.cast_data()?;
    let elements = pack.catalog.skill_elements()?;
    let hits = pack.catalog.weapon_hits()?;
    let generators = pack.catalog.primary_gains()?;
    let passive_rules = pack.catalog.passive_rules()?;
    let passive_targets = pack.catalog.passive_targets()?;
    let passive_extras = pack.catalog.passive_extras()?;
    let healing_curve = pack.catalog.healing_curve()?;
    if healing_curve.is_none() && passive_rules.values().any(|r| r.kind.needs_healing_curve()) {
        return Err("HCUR missing for healing-curve passive".into());
    }
    let mut resource_limits = [0.; 7];
    if !cast_inputs.is_empty() {
        for h in pack.catalog.heroes() {
            if let Some(class) = HeroClass::from_str_loose(&h.id) {
                resource_limits[class as usize] = h.primary_resource_max;
            }
        }
    }

    let (
        mut item_templates,
        exp_table,
        town_npcs,
        hero_anims_map,
        power_names,
        mut story,
        lore_entries,
        all_bosses,
        gizmos,
        area_lights,
        area_weather,
        hero_skill_pools,
        prop_templates,
    ) = match &source {
        WorldSource::Pack(pack) => {
            let pnames: HashMap<i32, String> = pack
                .catalog
                .powers()
                .into_iter()
                .map(|p| (p.sno_id, p.display_name))
                .collect();
            let mut pools = build_hero_skill_pools(pack, &pnames, &cast_inputs, &elements, &hits);
            let mut known = HashSet::new();
            let mut installed = HashSet::new();
            let mut installed_targets = HashSet::new();
            let mut installed_extras = HashSet::new();
            for (&class, (skills, passives)) in &mut pools {
                let mut members = 0;
                let mut starters = 0;
                let mut class_active_snos = HashSet::new();
                for skill in skills {
                    class_active_snos.insert(skill.power_sno);
                    if let Some(row) = generators.get(&skill.power_sno) {
                        if !row.compatible(class, skill)
                            || !known.insert(skill.power_sno)
                            || discipline
                                .as_ref()
                                .is_some_and(|d| d.powers.contains(&skill.power_sno))
                        {
                            return Err(
                                "PGEN references an incompatible or duplicated generator".into()
                            );
                        }
                        members += 1;
                        starters += usize::from(skill.unlock_level == 1);
                        skill.primary_gains = row.gains.map(Some);
                    }
                }
                if (members > 0 && starters != 1)
                    || (members < 2
                        && passive_rules.values().any(|r| {
                            r.class == class
                                && matches!(
                                    r.kind,
                                    opend3_sim::passives::Kind::PrimaryHatred
                                        | opend3_sim::passives::Kind::PrimaryWrath
                                )
                        }))
                {
                    return Err("PGEN lacks a primary group for the equipped kit".into());
                }
                for p in passives {
                    if let Some(&rule) = passive_rules.get(&p.power_sno) {
                        if class != rule.class || !installed.insert(p.power_sno) {
                            return Err("PSKL inconsistent passive owner".into());
                        }
                        p.rule = Some(rule);
                        let tgts = passive_targets.get(&p.power_sno);
                        if rule.kind.needs_targets() {
                            let Some(list) = tgts else {
                                return Err("PSKT missing targets for targeted passive".into());
                            };
                            let groups_ok = (0..rule.kind.required_groups())
                                .all(|g| list.iter().any(|&(rg, _)| rg == g));
                            if list.is_empty()
                                || !groups_ok
                                || !list.iter().all(|&(_, id)| class_active_snos.contains(&id))
                            {
                                return Err("PSKT invalid target skills for passive".into());
                            }
                            installed_targets.insert(p.power_sno);
                            p.targets = list.clone();
                        } else if tgts.is_some() {
                            return Err("PSKT unexpected targets for untargeted passive".into());
                        }
                        let ext = passive_extras.get(&p.power_sno).copied();
                        if rule.kind.needs_extra() {
                            let Some(e) = ext else {
                                return Err("PSKE missing extra params for passive".into());
                            };
                            if !rule.valid_extra(e) {
                                return Err("PSKE invalid extra params for passive".into());
                            }
                            installed_extras.insert(p.power_sno);
                            p.extra = e;
                        } else if ext.is_some() {
                            return Err("PSKE unexpected extra params for passive".into());
                        }
                    }
                }
            }
            if known.len() != generators.len() {
                return Err("PGEN references an unavailable active skill".into());
            }
            if installed.len() != passive_rules.len() {
                return Err("PSKL references an unknown passive skill".into());
            }
            if installed_targets.len() != passive_targets.len() {
                return Err("PSKT references an unknown passive skill".into());
            }
            if installed_extras.len() != passive_extras.len() {
                return Err("PSKE references an unknown passive skill".into());
            }
            let mut installed_hits = HashSet::new();
            for skill in pools.values().flat_map(|(active, _)| active) {
                if skill.hits.iter().any(Option::is_some) && !installed_hits.insert(skill.power_sno)
                {
                    return Err("WHIT references an ambiguous active skill".into());
                }
            }
            if installed_hits.len() != hits.len() {
                return Err("WHIT references an unknown or incompatible active skill".into());
            }
            if pools
                .values()
                .flat_map(|(active, _)| active)
                .filter(|s| s.elements.is_some())
                .count()
                != elements.len()
            {
                return Err("ELMS contains a missing or ambiguous active skill".into());
            }
            if let Some(d) = &discipline {
                let valid = pools
                    .get(&HeroClass::DemonHunter)
                    .is_some_and(|(skills, _)| {
                        d.powers.iter().all(|id| {
                            skills.iter().any(|s| {
                                s.power_sno == *id
                                    && s.category == 11
                                    && !matches!(s.effect, SkillEffect::ChannelAoe { .. })
                            })
                        })
                    });
                if !valid {
                    return Err("CAST references a missing or incompatible secondary skill".into());
                }
            }
            if !cast_inputs.is_empty() {
                let installed = pools
                    .values()
                    .flat_map(|(active, _)| active)
                    .filter(|s| s.casts[0] != Default::default())
                    .count();
                if installed != cast_inputs.len() {
                    return Err("CAST contains a missing or ambiguous active skill".into());
                }
            }
            let tpls: Vec<(u8, u8, String, i32)> = pack
                .catalog
                .interact_props()
                .into_iter()
                .filter(|p| p.area_id == "@tpl")
                .map(|p| (p.kind, p.subtype, p.label, p.app_sno))
                .collect();
            (
                convert_item_templates(&pack.catalog.items()),
                pack.catalog.exp_table(),
                pack.catalog.town_npcs(),
                pack.catalog
                    .hero_anims()
                    .into_iter()
                    .map(|h| (h.hero_id.clone(), h))
                    .collect::<HashMap<String, PackedHeroAnims>>(),
                pnames,
                pack.catalog.story(),
                pack.catalog
                    .lore()
                    .into_iter()
                    .map(|l| LoreEntry {
                        id: l.id,
                        sno_id: l.sno_id,
                        title: l.title,
                        body: l.body,
                    })
                    .collect::<Vec<LoreEntry>>(),
                pack.catalog.bosses(),
                pack.catalog.gizmos(),
                pack.catalog.area_lights(),
                pack.catalog.area_weather(),
                pools,
                tpls,
            )
        }
        WorldSource::Casc(_) => (
            Vec::new(),
            Vec::new(),
            Vec::new(),
            HashMap::new(),
            HashMap::new(),
            Story::default(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            HashMap::new(),
            Vec::new(),
        ),
    };
    let (mut affix_defs, craft_recipes, gem_defs, gem_recipes) = match &source {
        WorldSource::Pack(pack) => (
            convert_affixes(&pack.catalog.affixes()),
            convert_recipes(&pack.catalog.recipes()),
            convert_gems(&pack.catalog.gems()),
            pack.catalog
                .gem_recipes()
                .into_iter()
                .map(|r| opend3_sim::items::GemRecipe {
                    id: r.id,
                    from: r.from,
                    count: r.count,
                    gold: r.gold,
                    to: r.to,
                    breath_cost: r.breath,
                    level: r.level,
                })
                .collect::<Vec<_>>(),
        ),
        WorldSource::Casc(_) => (Vec::new(), Vec::new(), Vec::new(), Vec::new()),
    };
    if let Some(act) = opts.act {
        story.quests.retain(|q| q.act == act);
    }
    let town_npcs_base = town_npcs.clone();
    let gizmos_base = gizmos.clone();
    let mut town_npcs = town_npcs;
    let mut gizmos = gizmos;
    pack.catalog
        .install_affix_groups(&mut item_templates, &mut affix_defs)?;
    let grants: HashSet<_> = passive_rules.values().filter_map(|r| r.grant).collect();
    let mut grant_rows = 0;
    for a in &affix_defs {
        if a.kind != opend3_sim::items::AffixKind::PassiveGrant {
            continue;
        }
        if a.modifiers.len() != 1
            || !grants.contains(&a.modifiers[0].param)
            || a.item_types.is_empty()
            || matches!(a.group, 0 | -1)
        {
            return Err("unlinked equipment passive grant".into());
        }
        grant_rows += 1;
    }
    let drop_policy = pack.catalog.drop_policy()?;
    let set_catalog = std::sync::Arc::new(pack.catalog.equipment_sets(&item_templates)?);
    let mut boss_def = crate::areas::dir()
        .boss(&all_bosses, &canonical_area(&start_area))
        .cloned();

    if opts.test_audio {
        let WorldSource::Pack(pack) = &source else {
            return Err("--test-audio requires a packed `.opend3/` dataset".into());
        };
        let Some(aud) = pack.audio.as_ref() else {
            return Err("pack does not contain `audio.od3aud`".into());
        };
        let n = verify_audio_pack(aud)?;
        println!("PASS --test-audio | verified {n} SFX/BGM clips");
        return Ok(());
    }

    if opts.test_drlg {
        let WorldSource::Pack(pack) = &source else {
            return Err("--test-drlg requires a packed `.opend3/` dataset".into());
        };
        let raw_pool = pack.catalog.drlg_pools();
        let mut total_runs = 0usize;
        let mut pool_ids: Vec<String> = raw_pool.iter().map(|t| t.pool_id.clone()).collect();
        pool_ids.sort();
        pool_ids.dedup();
        for pool_id in pool_ids.iter().map(String::as_str) {
            let defs = build_drlg_defs(&raw_pool, pool_id);
            if defs.is_empty() {
                return Err(format!("DRLG pool `{pool_id}` is empty"));
            }
            let mut sigs = HashSet::new();
            for seed in 1u64..=10 {
                let dungeon = opend3_pack::world_build::generate_packed_dungeon(
                    &pack.world,
                    &defs,
                    seed * 7919 + 13,
                    4,
                )
                .map_err(|e| format!("{pool_id} seed {seed}: {e}"))?;
                let nav = dungeon_navigation(pack, &dungeon, |_, _, _, _| {})?;
                let start = dungeon.centers[dungeon.layout.entrance_idx];
                for goal in &dungeon.centers {
                    if !verify_nav_connected(&nav, [start[0], start[1]], [goal[0], goal[1]]) {
                        return Err(format!("{pool_id} seed {seed}: unreachable room"));
                    }
                }
                sigs.insert(dungeon.layout.signature());
                total_runs += 1;
            }
            println!(
                "  drlg `{pool_id}`: pool={} seeds=10 unique_layouts={} nav_connected=10/10",
                defs.len(),
                sigs.len()
            );
        }
        if total_runs == 0 {
            return Err("no DRLG pools in pack".into());
        }
        let mut quest_runs = 0;
        for node in pack.catalog.world_nodes().iter().filter(|n| n.is_drlg) {
            let exits = opend3_pack::world_build::quest_exits(&pack.world, node, &gizmos_base);
            if exits.is_empty() {
                continue;
            }
            let mut signatures = HashSet::new();
            for seed in std::iter::once(node.seed).chain((1..=10).map(|n| n * 7919 + 13)) {
                let d = area_dungeon(pack, node, seed)?;
                let layout = &d.layout;
                let exit = &layout.placements[layout.exit_idx];
                if layout.exit_idx == layout.entrance_idx
                    || !exits.iter().any(|t| t.area_key == exit.area_key)
                {
                    return Err(format!("{} seed {seed}: missing quest exit", node.id));
                }
                let nav = dungeon_navigation(pack, &d, |_, _, _, _| {})?;
                let spawn = d.centers[layout.entrance_idx];
                let region = nav.component(spawn)?;
                let reachable = gizmos_base
                    .iter()
                    .filter(|g| g.area_id == node.id)
                    .flat_map(|g| &g.volumes)
                    .filter(|v| v.scene == exit.scene_sno)
                    .any(|v| {
                        let z = v.translated([exit.origin_x, exit.origin_y]);
                        region
                            .nearest_where([z.center[0], z.center[1]], |p| z.contains(p))
                            .is_some()
                    });
                if !reachable || d.centers.iter().any(|p| !region.contains(*p)) {
                    return Err(format!(
                        "{} seed {seed}: unreachable quest exit or room",
                        node.id
                    ));
                }
                signatures.insert(layout.signature());
                quest_runs += 1;
            }
            println!(
                "  quest exit `{}`: alternatives={} seeds=11 unique_layouts={} reachable=11/11",
                node.id,
                exits.len(),
                signatures.len()
            );
        }
        println!("PASS --test-drlg | total_runs={total_runs} quest_runs={quest_runs}");
        return Ok(());
    }

    if opts.test_world_graph {
        let WorldSource::Pack(pack) = &source else {
            return Err("--test-world-graph requires a packed `.opend3/` dataset".into());
        };
        let mut nodes = pack.catalog.world_nodes();
        nodes.retain(|n| opts.act.is_none_or(|a| n.act == a));
        if nodes.is_empty() {
            return Err("pack has 0 world graph nodes".into());
        }
        let mut total_portals = 0usize;
        // A generated neighbor may have more than two links. Verify that
        // a fixed encounter floor can actually be entered and left from both
        // sides with the client movement and portal selection logic.
        let mut stairs = HashSet::new();
        for area in story
            .quests
            .iter()
            .flat_map(|q| &q.steps)
            .flat_map(|s| &s.sets)
            .flat_map(|s| &s.objectives)
            .filter(|o| is_encounter_floor_site(o))
            .map(|o| &o.area)
        {
            let floor = nodes
                .iter()
                .find(|n| n.id == *area)
                .ok_or("missing fixed encounter floor")?;
            for link in &floor.links {
                stairs.insert((area.clone(), link.clone()));
                // A post-battle town portal is one way. Still require an
                // actual walk to that exit and both directions of the stairs.
                if !nodes.iter().any(|n| n.id == *link && n.is_hub) {
                    stairs.insert((link.clone(), area.clone()));
                }
            }
        }
        let mut walked_stairs = 0;
        let mut total_actors = 0usize;
        let mut available_zones = 0usize;
        let mut active_zones = 0usize;
        let mut scenes = 0usize;
        let scene_targets: Vec<_> = story
            .quests
            .iter()
            .flat_map(|q| &q.steps)
            .flat_map(|s| &s.sets)
            .flat_map(|s| &s.objectives)
            .filter_map(|o| Some((o.area.as_str(), o.scene?)))
            .collect();
        let site_targets: Vec<_> = story
            .quests
            .iter()
            .filter(|q| opts.act.is_none_or(|a| q.act == a))
            .flat_map(|q| &q.steps)
            .flat_map(|s| &s.sets)
            .flat_map(|s| &s.objectives)
            .filter(|o| !o.sites.is_empty())
            .collect();
        let mut verified_site_objectives = 0usize;
        let mut verified_sites = 0usize;
        let mut waves = 0usize;
        let mut spawns = 0usize;
        let mut borrowed = 0usize;
        let mut kinds = HashSet::new();
        for n in &nodes {
            let meta = prepare_area_with_seed(&source, &n.id, true, opts.drlg_seed)?;
            let (sp, _, _, _) = meta
                .nav
                .run_walk_smoke(meta.spawn_hint)
                .map_err(|e| format!("{}: {e}", n.id))?;
            for &(_, scene) in scene_targets.iter().filter(|(area, _)| *area == n.id) {
                let found = meta
                    .tile_apps_meta
                    .iter()
                    .filter(|&&(app, x, y)| app == scene.appearance && [x, y] == scene.origin)
                    .count();
                if n.is_drlg || found != 1 || scene.reachable_point(&meta.nav, sp).is_none() {
                    return Err(format!(
                        "{}: missing or unreachable quest scene {}",
                        n.id, scene.sno
                    ));
                }
                scenes += 1;
            }
            let mut npcs = town_npcs_base.clone();
            let mut gizmos = gizmos_base.clone();
            let zone_count = |rows: &[PackedGizmo]| {
                rows.iter()
                    .filter(|g| g.area_id == n.id && !g.volumes.is_empty())
                    .count()
            };
            available_zones += zone_count(&gizmos);
            place_unanchored(&mut npcs, &mut gizmos, &n.id, &meta.nav, sp, &meta.tiles);
            active_zones += zone_count(&gizmos);
            let component = meta
                .nav
                .component(sp)
                .map_err(|e| format!("{}: {e}", n.id))?;
            total_actors += crate::story_test::validate_actors(&component, &n.id, &npcs, &gizmos)?;
            for obj in site_targets.iter().filter(|o| o.area == n.id) {
                if n.is_drlg
                    || obj.kind != opend3_sim::story::ObjectiveKind::KillActor
                    || obj.sites.len() != obj.needed as usize
                {
                    return Err(format!("{}: invalid quest sites for {}", n.id, obj.target));
                }
                for &pos in &obj.sites {
                    if !pos.into_iter().all(f32::is_finite)
                        || !component.contains(pos)
                        || !meta
                            .nav
                            .height_at(pos[0], pos[1])
                            .is_some_and(|h| (h - pos[2]).abs() <= 0.001)
                    {
                        return Err(format!(
                            "{}: unreachable or ungrounded quest site {} at {:?}",
                            n.id, obj.target, pos
                        ));
                    }
                    verified_sites += 1;
                }
                verified_site_objectives += 1;
            }
            for portal in &meta.portals {
                if !component.contains(portal.pos)
                    || find_nearby_portal(&meta.portals, portal.pos, 17.5)
                        .is_none_or(|p| p.to_area != portal.to_area)
                {
                    return Err(format!(
                        "{}: unreachable portal to {} at {:?}",
                        n.id, portal.to_area, portal.pos
                    ));
                }
                if directory.node(&portal.to_area).is_none() {
                    return Err(format!("{} points to missing {}", n.id, portal.to_area));
                }
                if stairs.remove(&(n.id.clone(), portal.to_area.clone())) {
                    let mut walker = CombatWorld::new(meta.nav.clone(), n.id.clone(), sp, None);
                    let reaches = |w: &CombatWorld| {
                        find_nearby_portal(&meta.portals, w.hero.pos, 17.5)
                            .is_some_and(|p| p.to_area == portal.to_area)
                    };
                    let ticks = crate::story_test::walk_to(&mut walker, portal.pos, reaches)?;
                    if !reaches(&walker) {
                        return Err(format!("missed stairs from {} to {}", n.id, portal.to_area));
                    }
                    println!(
                        "  encounter stairs {} -> {} walk_ticks={ticks}",
                        n.id, portal.to_area
                    );
                    walked_stairs += 1;
                }
            }
            total_portals += meta.portals.len();
            directory.set_seed(&n.id, opts.drlg_seed);
            let pool = area_monster_pool(pack, &n.id);
            if pool.iter().any(|&i| i >= monster_stats.len())
                || pool.iter().collect::<HashSet<_>>().len() > crate::areas::RESIDENT
            {
                return Err(format!("{}: invalid resident pool", n.id));
            }
            println!(
                "  node `{}` ({}) | drlg={} tiles={} walkable={} portals={} spawn=({:.1},{:.1})",
                n.id,
                meta.area_title,
                n.is_drlg,
                meta.nav.tiles.len(),
                meta.nav.walkable_count(),
                meta.portals.len(),
                sp[0],
                sp[1]
            );
            drop(component);
            let mut world = CombatWorld::new(meta.nav, n.id.clone(), sp, None);
            world.monster_loadouts = directory.loadouts(pack);
            populate_area(&mut world, &monster_stats, &pool);
            if n.is_town && !world.monsters.is_empty() {
                return Err(format!("{}: ambient wave in a safe area", n.id));
            }
            if !n.is_town && !pool.is_empty() {
                if world.monsters.is_empty() {
                    return Err(format!("{}: no reachable monster spawns", n.id));
                }
                let component = world.nav.component(sp)?;
                for m in &world.monsters {
                    if !pool.contains(&m.kind_idx) || !component.contains(m.pos) || !m.is_alive() {
                        return Err(format!(
                            "{}: invalid spawn {} at {:?}",
                            n.id, m.kind_idx, m.pos
                        ));
                    }
                    kinds.insert(m.kind_idx);
                }
                borrowed += usize::from(directory.allowed_monsters(&n.id, &n.id).is_empty());
                waves += 1;
                spawns += world.monsters.len();
            }
        }
        if !stairs.is_empty() {
            return Err(format!("missing encounter stairs: {stairs:?}"));
        }
        if scenes != scene_targets.len() {
            return Err("missing area for quest scene".into());
        }
        if verified_site_objectives != site_targets.len() {
            return Err("missing area for quest sites".into());
        }
        println!(
            "PASS --test-world-graph | walked={} portals={total_portals} actors={total_actors} triggers={active_zones}/{available_zones} ambient_waves={waves} borrowed={borrowed} spawned={spawns} kinds={} quest_scenes={scenes} quest_sites={verified_sites} encounter_stairs={walked_stairs}",
            nodes.len(), kinds.len()
        );
        return Ok(());
    }

    if opts.test_video {
        let WorldSource::Pack(pack) = &source else {
            return Err("--test-video requires a packed `.opend3/` dataset".into());
        };
        let Some(vp) = pack.video.as_ref() else {
            return Err("no `video.od3vid` present (re-pack with `--with-videos`)".into());
        };
        let n = verify_video_pack(vp)?;
        println!("PASS --test-video | verified {n} cutscene(s)");
        return Ok(());
    }

    if opts.test_skills_all {
        if monster_stats.is_empty() {
            return Err("--test-skills-all requires a packed `.opend3/` dataset".into());
        }
        let spawn = initial_meta
            .nav
            .find_spawn(initial_meta.spawn_hint)
            .ok_or_else(|| "no walkable spawn square".to_string())?;
        let mut world = CombatWorld::new(initial_meta.nav, initial_meta.area_id, spawn, None);
        world.exp_table = exp_table;
        world.hero.set_resource_limits(resource_limits);
        world.hero.set_discipline(discipline.clone());
        world.hero.set_healing_curve(healing_curve);
        let pools_vec: Vec<(HeroClass, Vec<SkillSpec>, Vec<PassiveSpec>)> = HeroClass::ALL
            .iter()
            .map(|&cls| {
                let (a, p) = hero_skill_pools
                    .get(&cls)
                    .cloned()
                    .unwrap_or_else(|| (cls.build_skills(&power_names).to_vec(), Vec::new()));
                (cls, a, p)
            })
            .collect();
        let (skills_tested, passives_seen, rune_swaps, max_dmg) =
            world.run_all_skills_smoke(&pools_vec, &monster_stats)?;
        let formulas_present: usize = pools_vec
            .iter()
            .flat_map(|(_, a, _)| a.iter())
            .filter(|s| !s.dmg_formula.is_empty())
            .count();
        println!(
            "PASS --test-skills-all | classes=7 active_skills={skills_tested} passives={passives_seen} rune_swaps={rune_swaps} formulas={formulas_present} max_dmg={max_dmg:.0} cast_inputs={} costs={} first_hits={} cooldowns={} secondary_skills={} element_rows={} direct_hit_variants={} passive_rules={} grant_rows={grant_rows} primary_generators={} primary_inherited={}",
            cast_inputs.len(),
            cast_inputs.values().filter(|v| v[0].cost.is_some()).count(),
            cast_inputs.values().filter(|v| v[0].first_hit.is_some()).count(),
            cast_inputs.values().filter(|v| v[0].cooldown.is_some()).count(),
            discipline.as_ref().map_or(0, |d| d.powers.len()),
            elements.len(),
            hits.values().flatten().flatten().count(),
            passive_rules.len(),
            generators.len(),generators.values().map(|g|g.inherited.count_ones()).sum::<u32>(),
        );
        return Ok(());
    }

    if opts.test_props {
        if monster_stats.is_empty() {
            return Err("--test-props requires a packed `.opend3/` dataset".into());
        }
        let spawn = initial_meta
            .nav
            .find_spawn(initial_meta.spawn_hint)
            .ok_or_else(|| "no walkable spawn square".to_string())?;
        let mut world = CombatWorld::new(initial_meta.nav, initial_meta.area_id, spawn, None);
        world.drop_policy = drop_policy.clone();
        world.monster_loadouts = directory.loadouts(pack);
        world.item_templates = item_templates;
        world.hero.set_catalog = set_catalog.clone();
        world.affix_defs = affix_defs.clone();
        world.craft_recipes = craft_recipes.clone();
        world.gem_defs = gem_defs.clone();
        world.gem_recipes = gem_recipes.clone();
        let (broken, chests, shrines, peak_eproj) =
            world.run_props_and_behaviors_smoke(&monster_stats)?;
        println!(
            "PASS --test-props | archetypes={} bosses={} prop_tpls={} broken={broken} chests={chests} shrines={shrines} peak_enemy_proj={peak_eproj}",
            monster_stats.len(),
            all_bosses.len(),
            prop_templates.len()
        );
        return Ok(());
    }

    if opts.test_story || opts.test_quest {
        let spawn = initial_meta
            .nav
            .find_spawn(initial_meta.spawn_hint)
            .ok_or("no walkable campaign start")?;
        let mut campaign = CombatWorld::new(initial_meta.nav, initial_meta.area_id, spawn, None);
        campaign.item_templates = item_templates;
        campaign.hero.set_catalog = set_catalog.clone();
        campaign.hero.set_resource_limits(resource_limits);
        campaign.hero.set_discipline(discipline.clone());
        campaign.hero.set_healing_curve(healing_curve);
        campaign.affix_defs = affix_defs;
        campaign.gem_defs = gem_defs;
        campaign.drop_policy = drop_policy;
        campaign.exp_table = exp_table;
        restore_hero(
            &mut campaign,
            opts,
            loaded_save.as_ref(),
            &power_names,
            &hero_skill_pools,
        );
        campaign.hero.recompute_stats(&campaign.exp_table);
        campaign.hero.hp = campaign.hero.max_hp;
        let verified = crate::story_test::run_story_test(
            &source,
            &story,
            &all_bosses,
            &town_npcs,
            &gizmos,
            opts.act,
            opts.drlg_seed,
            &canonical_area(&start_area),
            campaign,
            opts.test_quest,
            loaded_save.as_ref(),
        )?;
        if opts.test_quest && transition.next.is_some() {
            transition.hero = Some(verified);
        }
        return Ok(());
    }

    if opts.test_skills {
        if monster_stats.is_empty() {
            return Err(
                "--test-skills requires a packed `.opend3/` dataset with monster archetypes".into(),
            );
        }
        let spawn = initial_meta
            .nav
            .find_spawn(initial_meta.spawn_hint)
            .ok_or_else(|| "no walkable spawn square".to_string())?;
        let mut world = CombatWorld::new(initial_meta.nav, initial_meta.area_id, spawn, None);
        world.exp_table = exp_table;
        let rows = world.run_skills_smoke(&monster_stats, &power_names)?;
        for r in &rows {
            println!(
                "  class {:12} ({}) | kills={} max_dmg={:.0} proj={} haz={} sum={}",
                r.class.id(),
                r.class.name_zh(),
                r.kills,
                r.max_dmg,
                r.peak_proj,
                r.peak_haz,
                r.peak_sum
            );
        }
        println!(
            "PASS --test-skills | verified {}/7 hero classes, heroes_packed={}, powers={}",
            rows.len(),
            hero_anims_map.len(),
            power_names.len()
        );
        return Ok(());
    }

    if opts.test_economy {
        return crate::economy_test::verify(
            &drop_policy,
            &item_templates,
            &affix_defs,
            &craft_recipes,
            &gem_defs,
            &gem_recipes,
            &set_catalog,
        );
    }
    if opts.test_loot {
        if monster_stats.is_empty() {
            return Err(
                "--test-loot requires a packed `.opend3/` dataset with monster archetypes".into(),
            );
        }
        let spawn = initial_meta
            .nav
            .find_spawn(initial_meta.spawn_hint)
            .ok_or_else(|| "no walkable spawn square".to_string())?;
        let mut world = CombatWorld::new(initial_meta.nav, initial_meta.area_id, spawn, None);
        world.drop_policy = drop_policy.clone();
        world.monster_loadouts = directory.loadouts(pack);
        world.item_templates = item_templates;
        world.hero.set_catalog = set_catalog.clone();
        world.affix_defs = affix_defs.clone();
        world.craft_recipes = craft_recipes.clone();
        world.gem_defs = gem_defs.clone();
        world.gem_recipes = gem_recipes.clone();
        world.exp_table = exp_table;
        if let WorldSource::Pack(pack) = &source {
            world.hero.default_weapon_app_sno = pack.world.hero_weapon_app_sno();
        }
        world.hero.recompute_stats(&world.exp_table);
        let r = world.run_loot_smoke(&monster_stats)?;
        println!(
            "PASS --test-loot area=`{}` | kills={} drops={} picked={} equipped={} salvaged={} crafted=`{}` via `{}` jeweler=`{}` data: items={} affixes={} recipes={} gems={} dps={:.1}->{:.1} save={}B sfx_events={}",
            start_area,
            r.kills,
            r.drops_seen,
            r.picked,
            r.equipped_count,
            r.salvaged,
            r.crafted_name,
            r.crafted_recipe,
            r.jeweler,
            world.item_templates.len(),
            affix_defs.len(),
            craft_recipes.len(),
            gem_defs.len(),
            r.dps_before,
            r.dps_after,
            r.save_bytes,
            r.sound_events
        );
        return Ok(());
    }

    if opts.test_walk {
        let (spawn, end, dist_moved, blocks) =
            initial_meta.nav.run_walk_smoke(initial_meta.spawn_hint)?;
        println!(
            "PASS --test-walk area=`{}` ({}) | tiles={} walkable={} | spawn=({:.1},{:.1},{:.1}) end=({:.1},{:.1},{:.1}) moved={:.1} wall_blocks={}",
            start_area,
            initial_meta.area_title,
            initial_meta.nav.tiles.len(),
            initial_meta.nav.walkable_count(),
            spawn[0],
            spawn[1],
            spawn[2],
            end[0],
            end[1],
            end[2],
            dist_moved,
            blocks
        );
        return Ok(());
    }

    if opts.test_boss {
        let dir = crate::areas::dir();
        let mut fights = 0usize;
        let mut wins = 0usize;
        let mut fallback = 0usize;
        for node in dir
            .nodes
            .iter()
            .filter(|n| opts.act.is_none_or(|a| a == n.act))
        {
            let Some(bd) = dir.boss(&all_bosses, &node.id) else {
                continue;
            };
            let meta = prepare_area_with_seed(&source, &node.id, true, opts.drlg_seed)?;
            let spawn = meta
                .nav
                .find_spawn(meta.spawn_hint)
                .ok_or_else(|| format!("{}: no walkable spawn", node.id))?;
            let mut world = CombatWorld::new(meta.nav, node.id.clone(), spawn, None);
            dir.set_seed(&node.id, opts.drlg_seed);
            let allowed = area_monster_pool(pack, &node.id);
            if !allowed.is_empty() {
                world.set_minion_pool(&monster_stats, &allowed);
            }
            world.hero.level = 12;
            world.hero.recompute_stats(&exp_table);
            spawn_configured_boss(&mut world, Some(bd));
            let skills = dir.skills(&bd.id);
            let (kinds, killed, ticks) = world.run_boss_smoke(30 * 240)?;
            let used: Vec<&str> = (0..6)
                .filter(|k| kinds & (1 << k) != 0)
                .map(|k| ["burst", "summon", "movement", "hazard", "volley", "buff"][k])
                .collect();
            println!(
                "  boss `{}` ({}) in `{}` | data_skills={} used=[{}] killed={} t={:.0}s",
                bd.id,
                bd.name,
                node.id,
                skills.len(),
                used.join(","),
                killed,
                ticks as f32 / 30.0
            );
            fights += 1;
            fallback += usize::from(skills.is_empty());
            if killed && (skills.is_empty() || kinds != 0) {
                wins += 1;
            }
        }
        if fights == 0 {
            return Err("--test-boss: pack stages no bosses".into());
        }
        if wins < fights {
            return Err(format!(
                "--test-boss: {wins}/{fights} bosses fought and used their skills"
            ));
        }
        println!(
            "PASS --test-boss | {wins}/{fights} defeated, data_loadouts={} fallback={fallback}",
            fights - fallback
        );
        return Ok(());
    }

    if opts.test_roster {
        let spawn = initial_meta
            .nav
            .find_spawn(initial_meta.spawn_hint)
            .ok_or("no walkable encounter start")?;
        let world = CombatWorld::new(initial_meta.nav, initial_meta.area_id, spawn, None);
        return crate::story_test::test_roster(pack, world, &monster_stats);
    }

    if opts.test_combat {
        if monster_stats.is_empty() {
            return Err(
                "--test-combat requires a packed `.opend3/` dataset with monster archetypes".into(),
            );
        }
        let spawn = initial_meta
            .nav
            .find_spawn(initial_meta.spawn_hint)
            .ok_or_else(|| "no walkable spawn square".to_string())?;
        let mut world = CombatWorld::new(initial_meta.nav, initial_meta.area_id, spawn, None);
        world.monster_loadouts = directory.loadouts(pack);
        let allowed = area_monster_pool(pack, &start_area);
        if allowed.is_empty() {
            return Err(format!("{start_area}: no data encounter for combat test"));
        }
        world.spawn_wave_filtered(&monster_stats, &allowed, 10);
        let (spawned, kills, dmg) = world.run_combat_smoke(&monster_stats)?;
        println!(
            "PASS --test-combat area=`{}` ({}) | spawned={} kills={} max_dmg={:.0} hero_lv={} xp={} hp={:.0}/{:.0}",
            start_area,
            initial_meta.area_title,
            spawned,
            kills,
            dmg,
            world.hero.level,
            world.hero.xp,
            world.hero.hp,
            world.hero.max_hp
        );
        return Ok(());
    }

    let rw = if opts.render_width > 0 {
        opts.render_width
    } else {
        opts.width
    };
    let rh = if opts.render_height > 0 {
        opts.render_height
    } else {
        opts.height
    };
    let hidden = opts.screenshot.is_some();

    let title = format!("opend3 — {}", initial_meta.area_title);
    let mut cfg = WindowConfig::new(&title, opts.width as i32, opts.height as i32);
    cfg.hidden = hidden;
    let (mut win, mut gpu) = GfxDevice::create_window_and_device(&cfg, opts.backend)?;
    let mut renderer = Renderer::new(&mut gpu)?;

    let mut win_w = opts.width;
    let mut win_h = opts.height;
    let initial_muted = loaded_save.as_ref().is_some_and(|s| s.muted);

    // Open audio and play intro cutscene BEFORE uploading 3D world GPU assets so peak handheld
    // RAM during the 2m43s CG stays low (~70 MiB instead of overlapping 3D VRAM + PCM).
    let mut audio = if opts.screenshot.is_some() || opts.no_audio {
        GameAudio::disabled()
    } else {
        GameAudio::open(&win, initial_muted)
    };
    if opts.screenshot.is_none() && (opts.play_intro || (opts.start_title && !opts.no_intro)) {
        if let WorldSource::Pack(pack) = &source {
            if let Some(vp) = pack.video.as_ref() {
                let quit = play_cutscene_interactive(
                    vp,
                    "intro",
                    &mut win,
                    &mut gpu,
                    &mut renderer,
                    &mut audio,
                    &mut win_w,
                    &mut win_h,
                )?;
                if quit {
                    renderer.destroy(&mut gpu);
                    drop(gpu);
                    drop(win);
                    return Ok(());
                }
            }
        }
    }

    let mut ui_sprites: HashMap<String, [f32; 4]> = HashMap::new();
    let mut has_ui_atlas = false;
    let mut has_menu_atlas = false;
    let mut has_fx_atlas = false;
    if let WorldSource::Pack(pack) = &source {
        for sp in pack.catalog.ui_sprites() {
            ui_sprites.insert(sp.key, [sp.u0, sp.v0, sp.u1, sp.v1]);
        }
        has_ui_atlas = renderer.load_ui_atlas(&mut gpu, &pack.textures);
        has_menu_atlas = renderer.load_menu_atlas(&mut gpu, &pack.textures);
        has_fx_atlas = renderer.load_fx_atlas(&mut gpu, &pack.textures);
    }

    let view_max_tex = opts.max_tex.unwrap_or(1024);
    let mut skin_templates: HashMap<i32, SkinTemplate> = HashMap::new();
    let mut clips: HashMap<(i32, i32), PackedAnimClip> = HashMap::new();
    let mut weapon_apps: HashMap<i32, GpuAppearance> = HashMap::new();

    let (mut hero_app_sno, mut hero_weapon_sno, mut hero_anims) = match &source {
        WorldSource::Pack(pack) => (
            pack.world.hero_app_sno(),
            pack.world.hero_weapon_app_sno(),
            pack.world.hero_anims(),
        ),
        WorldSource::Casc(arc) => (resolve_hero_appearance_sno(arc), -1, [-1; ANIM_SLOT_COUNT]),
    };

    let mut hero_skin: Option<SkinInstance> = None;
    let mut hero_static: Option<GpuAppearance> = None;
    if let WorldSource::Pack(pack) = &source {
        if load_skin_template(
            pack,
            &mut renderer,
            &mut gpu,
            &mut skin_templates,
            hero_app_sno,
        ) {
            for a in hero_anims {
                load_clip(pack, &mut clips, hero_app_sno, a);
            }
            if let Ok(inst) = SkinInstance::new(&mut gpu, &skin_templates[&hero_app_sno], 0) {
                hero_skin = Some(inst);
            }
        }
        if hero_weapon_sno > 0 {
            if let Ok(ga) = upload_static_app(
                &source,
                &mut renderer,
                &mut gpu,
                hero_weapon_sno,
                view_max_tex,
            ) {
                weapon_apps.insert(hero_weapon_sno, ga);
            }
        }
        let start_canon = canonical_area(&start_area);
        let start_is_town = crate::areas::dir().flags(&start_canon).safe;
        if !start_is_town || opts.spawn_boss {
            let allowed = area_monster_pool(pack, &start_canon);
            let subset = filter_archetypes(pack.world.monsters(), &allowed);
            ensure_combat_skins_loaded(
                pack,
                &source,
                &mut renderer,
                &mut gpu,
                &subset,
                boss_def.as_ref(),
                opts.spawn_boss,
                &mut skin_templates,
                &mut clips,
                &mut weapon_apps,
                view_max_tex,
            );
        }
    }
    if hero_skin.is_none() {
        hero_static = Some(upload_static_app(
            &source,
            &mut renderer,
            &mut gpu,
            hero_app_sno,
            view_max_tex,
        )?);
    }

    let start_allowed = area_monster_pool(pack, &canonical_area(&start_area));
    let (mut world, mut area_gpu) = load_area_from_meta(
        &source,
        &mut renderer,
        &mut gpu,
        opts,
        initial_meta,
        None,
        &mut skin_templates,
        &mut clips,
        &monster_stats,
        &start_allowed,
        &mut town_npcs,
        &mut gizmos,
        &story,
        &prop_templates,
    )?;
    world.item_templates = item_templates.clone();
    world.hero.set_catalog = set_catalog.clone();
    world.affix_defs = affix_defs.clone();
    world.craft_recipes = craft_recipes.clone();
    world.gem_defs = gem_defs.clone();
    world.gem_recipes = gem_recipes.clone();
    world.exp_table = exp_table.clone();
    world.hero.default_weapon_app_sno = hero_weapon_sno;
    world.hero.set_resource_limits(resource_limits);
    world.hero.set_discipline(discipline);
    world.hero.set_healing_curve(healing_curve);
    let desired_class = restore_hero(
        &mut world,
        opts,
        loaded_save.as_ref(),
        &power_names,
        &hero_skill_pools,
    );
    switch_hero_visuals(
        &source,
        &hero_anims_map,
        desired_class,
        &mut renderer,
        &mut gpu,
        &mut skin_templates,
        &mut clips,
        &mut weapon_apps,
        &mut hero_app_sno,
        &mut hero_weapon_sno,
        &mut hero_anims,
        &mut hero_skin,
        &mut hero_static,
        view_max_tex,
    );
    world.hero.default_weapon_app_sno = hero_weapon_sno;
    world.hero.recompute_stats(&world.exp_table);
    world.hero.hp = world.hero.max_hp;
    let mut act_switch_timer: Option<f32> = None;
    let mut qlog = QuestLog::new(story.clone());
    qlog.rewards = Some(world.drop_policy.quest_rewards);
    qlog.lore = lore_entries;
    if let Some(ref sv) = loaded_save {
        qlog.restore_completed(&sv.completed_quests);
        if let Some(cp) = &sv.quest_checkpoint {
            if !qlog.restore_checkpoint(cp, &sv.area_id) {
                eprintln!(
                    "Checkpoint no longer matches this campaign, using the first unfinished quest"
                );
            }
        }
    }
    if let Some(b) = quest_boss(&qlog, &all_bosses, &world.area_id) {
        boss_def = Some(b);
    }
    if let Some(ev) = qlog.on_enter_area(&world.area_id) {
        handle_quest_event(&mut world, ev);
    }
    if let (WorldSource::Pack(pack), Some(ref bd)) = (&source, &boss_def) {
        if opts.spawn_boss || qlog.wants_boss_in_area(&world.area_id).is_some() {
            ensure_combat_skins_loaded(
                pack,
                &source,
                &mut renderer,
                &mut gpu,
                &[],
                Some(bd),
                true,
                &mut skin_templates,
                &mut clips,
                &mut weapon_apps,
                view_max_tex,
            );
        }
    }
    if opts.spawn_boss {
        spawn_configured_boss(&mut world, boss_def.as_ref());
        sync_monster_skins(
            &mut gpu,
            &world,
            &match &source {
                WorldSource::Pack(pack) => pack.world.monsters().to_vec(),
                WorldSource::Casc(_) => Vec::new(),
            },
            boss_def.as_ref(),
            &skin_templates,
            &mut area_gpu.monster_skins,
        );
    }
    eprintln!(
        "World `{}`: {} tiles, {} walkable squares, {} props ({} animated), {} monsters, clips={}, ui_sprites={} (atlas={}, menu={}, fx={}), font=`{}`, etc2_hw={}",
        area_gpu.area_title,
        world.nav.tiles.len(),
        world.nav.walkable_count(),
        area_gpu.props.len(),
        area_gpu.npc_skins.len(),
        world.monsters.len(),
        clips.len(),
        ui_sprites.len(),
        has_ui_atlas,
        has_menu_atlas,
        has_fx_atlas,
        renderer.hud.font_name(),
        gpu.caps().supports_etc2
    );

    let mut yaw = opts.yaw.unwrap_or(area_gpu.default_yaw);
    let mut pitch = opts.pitch.unwrap_or(area_gpu.default_pitch);
    let mut dist = if opts.dist > 0.0 {
        opts.dist
    } else {
        area_gpu.default_dist
    };
    let mut show_telemetry = opts.show_telemetry && !opts.no_hud;

    let mut mm_rgba = vec![0u8; MINIMAP_SIZE * MINIMAP_SIZE * 4];
    let mut last_mm_tick: u32 = u32::MAX;
    let archetypes: Vec<PackedMonsterArchetype> = match &source {
        WorldSource::Pack(pack) => pack.world.monsters().to_vec(),
        WorldSource::Casc(_) => Vec::new(),
    };

    // Optional deterministic combat bot steps before taking an action screenshot.
    if opts.sim_ticks > 0 {
        let pref = world.hero.class.preferred_combat_range();
        for tick in 0..opts.sim_ticks {
            let inp = if let Some(ti) = world.nearest_alive_monster(world.hero.pos, 300.0) {
                let mp = world.monsters[ti].pos;
                let dx = mp[0] - world.hero.pos[0];
                let dy = mp[1] - world.hero.pos[1];
                let d = (dx * dx + dy * dy).sqrt();
                let is_summon = matches!(world.hero.skills[3].effect, SkillEffect::Summon { .. });
                CombatInput {
                    move_x: if d > pref * 0.72 { dx } else { 0.0 },
                    move_y: if d > pref * 0.72 { dy } else { 0.0 },
                    cleave_pressed: d <= pref + 8.0 && tick.is_multiple_of(4),
                    cleave_held: d <= pref + 8.0,
                    whirlwind_held: d <= pref + 6.0 && tick % 20 < 12,
                    dash_pressed: tick == 4 && d > 18.0,
                    skill3_pressed: (is_summon && tick == 10)
                        || tick == opts.sim_ticks.saturating_sub(14).max(12),
                    skill4_pressed: tick == 6,
                    skill5_pressed: tick == opts.sim_ticks.saturating_sub(8).max(16),
                    dodge_dir: [0.0, 0.0],
                    potion_pressed: world.hero.hp < world.hero.max_hp * 0.6,
                    pickup_pressed: false,
                    dt: 1.0 / 30.0,
                }
            } else {
                CombatInput {
                    skill3_pressed: tick == 4
                        && matches!(world.hero.skills[3].effect, SkillEffect::Summon { .. }),
                    dt: 1.0 / 30.0,
                    ..Default::default()
                }
            };
            world.step(inp);
        }
        sync_monster_skins(
            &mut gpu,
            &world,
            &archetypes,
            boss_def.as_ref(),
            &skin_templates,
            &mut area_gpu.monster_skins,
        );
        sync_summon_skins(
            &mut gpu,
            &world,
            &archetypes,
            &skin_templates,
            &mut area_gpu.summon_skins,
        );
    }

    let is_packed = matches!(source, WorldSource::Pack(_));
    let mut ui = UiState::new();
    ui.has_save = loaded_save.is_some();
    if let WorldSource::Pack(pack) = &source {
        ui.world_nodes = pack.catalog.world_nodes();
    }
    let mut area_seeds: HashMap<String, u64> = HashMap::new();
    let mut explored_map: HashMap<String, HashSet<(i32, i32)>> = HashMap::new();
    reveal_minimap(&mut area_gpu.explored, world.hero.pos, 64.0);
    let mut particles = ParticleSystem::new(if rw <= 480 {
        MAX_PARTICLES_HANDHELD
    } else {
        MAX_PARTICLES_DESKTOP
    });
    let mut particle_quads: Vec<ParticleQuad> = Vec::with_capacity(particles.max_particles());
    // Pre-warm ambient rain/motes & brazier embers for instant atmosphere (and screenshots).
    prewarm_particles(
        &mut particles,
        &world,
        &area_weather,
        &area_lights,
        opts.sim_ticks > 0,
    );
    if opts.sim_ticks > 0 {
        // Also drain any combat hit/death bursts produced during deterministic --sim-ticks so
        // screenshots show live M7 slash arcs, sparks, shockwaves, and decals.
        drain_combat_vfx(&mut particles, &mut world);
        if matches!(
            world.hero.state,
            AnimState::Attack1 | AnimState::Attack2 | AnimState::Whirlwind
        ) || world.hero.kills > 0
        {
            particles.emit_slash_arc(
                world.hero.pos,
                world.hero.yaw,
                2.0,
                9.5,
                world.hero.class.accent_rgba(),
            );
        }
        particles.step(0.06);
        reveal_minimap(&mut area_gpu.explored, world.hero.pos, 64.0);
    }
    if opts.demo_gear {
        let hp = world.hero.pos;
        for (slot, rarity) in [
            (EquipSlot::Weapon, ItemRarity::Legendary),
            (EquipSlot::Offhand, ItemRarity::Rare),
            (EquipSlot::Helm, ItemRarity::Set),
            (EquipSlot::Chest, ItemRarity::Legendary),
            (EquipSlot::Shoulders, ItemRarity::Set),
            (EquipSlot::Gloves, ItemRarity::Rare),
            (EquipSlot::Boots, ItemRarity::Magic),
        ] {
            let Some(it) = world.spawn_forced_item(hp, slot, rarity) else {
                continue;
            };
            world.hero.inventory.add_to_bag(it);
            let last_idx = world.hero.inventory.bag.len() - 1;
            let _ = world.hero.inventory.equip_from_bag(last_idx);
        }
        world.drops.clear();
        world.hero.recompute_stats(&world.exp_table.clone());
        world.hero.hp = world.hero.max_hp;
    }
    if opts.demo_hud {
        world.kill_streak = 22;
        world.streak_timer = 4.2;
        world.streak_banner_kills = 22;
        world.streak_banner_timer = 2.6;
        world.hero.shrine_buff = Some((ShrineKind::Frenzied, 24.0));
        world.hero.buff_timer = 7.5;
        world.hero.shield_hp = (world.hero.max_hp * 0.16).round();
        world.hero.hp = (world.hero.max_hp * 0.84).round();
        world.hero.fury = (world.hero.max_fury * 0.72).round();
        world.hero.xp = (world.hero.xp_next as f32 * 0.62) as u32;
        world.hero.skill_cd_max[2] = 2.8;
        world.hero.skill_cds[2] = 1.45;
        world.hero.skill_cd_max[4] = 8.0;
        world.hero.skill_cds[4] = 3.2;
        world.hero.skill_runes[0] = 1;
        world.hero.skill_runes[3] = 2;
        world.not_ready_msg = Some(("该技能尚未就绪。".to_string(), 1.3));
        if world.active_boss().is_some() {
            let bname = boss_def
                .as_ref()
                .map(|b| b.name.clone())
                .unwrap_or_default();
            world.show_voice_banner(&bname, "", &area_gpu.area_title, 8.0);
            if let Some(b) = world.active_boss() {
                let bp = b.pos;
                world.popups.push(opend3_sim::combat::DamagePopup {
                    pos: [bp[0] + 1.8, bp[1] - 1.2, bp[2] + 9.5],
                    vel: [2.0, -1.0, 12.0],
                    value: 486,
                    kind: PopupKind::Crit,
                    color: None,
                    age: 0.08,
                    max_age: 0.9,
                });
                world.popups.push(opend3_sim::combat::DamagePopup {
                    pos: [bp[0] - 2.2, bp[1] + 1.5, bp[2] + 8.2],
                    vel: [-2.0, 1.5, 9.5],
                    value: 172,
                    kind: PopupKind::Normal,
                    color: Some([255, 196, 122, 255]),
                    age: 0.16,
                    max_age: 0.8,
                });
            }
        } else {
            world.show_voice_banner("", "", &area_gpu.area_title, 8.0);
        }
        if let Some(vb) = world.voice_banner.as_mut() {
            vb.age = 0.6;
        }
    }
    if opts.start_title && opts.ui_panel.is_none() {
        ui.open(UiPanel::Title, &mut world);
        ui.cursor = world.hero.class as usize;
    }
    if opts.demo_loot {
        let hp = world.hero.pos;
        let offsets = [
            (
                [hp[0] + 6.0, hp[1] + 2.0, hp[2]],
                EquipSlot::Weapon,
                ItemRarity::Legendary,
            ),
            (
                [hp[0] - 5.0, hp[1] + 5.0, hp[2]],
                EquipSlot::Chest,
                ItemRarity::Rare,
            ),
            (
                [hp[0] + 3.0, hp[1] - 6.0, hp[2]],
                EquipSlot::Helm,
                ItemRarity::Set,
            ),
            (
                [hp[0] - 7.0, hp[1] - 2.0, hp[2]],
                EquipSlot::Boots,
                ItemRarity::Magic,
            ),
        ];
        for (pos, slot, rarity) in offsets {
            let Some(item) = world.spawn_forced_item(pos, slot, rarity) else {
                continue;
            };
            if opts.ui_panel.is_some() {
                world.hero.inventory.add_to_bag(item);
            }
        }
        world.drops.push(opend3_sim::items::GroundDrop {
            id: 9001,
            pos: [hp[0] + 2.0, hp[1] + 7.0, hp[2]],
            kind: DropKind::HealthGlobe(0.28),
            age: 0.2,
        });
        world.drops.push(opend3_sim::items::GroundDrop {
            id: 9002,
            pos: [hp[0] - 3.0, hp[1] - 6.5, hp[2]],
            kind: DropKind::Gold(245),
            age: 0.2,
        });
    }
    if let Some(ref pname) = opts.ui_panel {
        let p = UiPanel::parse(pname);
        if p != UiPanel::None {
            if world.hero.inventory.bag.is_empty()
                && !matches!(p, UiPanel::Skills | UiPanel::Title | UiPanel::WorldMap)
            {
                let hp = world.hero.pos;
                for (slot, r) in [
                    (EquipSlot::Weapon, ItemRarity::Legendary),
                    (EquipSlot::Chest, ItemRarity::Rare),
                    (EquipSlot::Helm, ItemRarity::Set),
                    (EquipSlot::Ring1, ItemRarity::Magic),
                    (EquipSlot::Boots, ItemRarity::Common),
                ] {
                    let Some(it) = world.spawn_forced_item(hp, slot, r) else {
                        continue;
                    };
                    world.hero.inventory.add_to_bag(it);
                }
                world.drops.clear();
            }
            ui.open(p, &mut world);
            if pname.eq_ignore_ascii_case("class") || pname.eq_ignore_ascii_case("classes") {
                ui.tab = 2;
                ui.cursor = world.hero.class as usize;
            }
            if pname.eq_ignore_ascii_case("passive") || pname.eq_ignore_ascii_case("passives") {
                ui.panel = UiPanel::Skills;
                ui.tab = 1;
                ui.cursor = 0;
            }
            if p == UiPanel::Skills && ui.tab == 0 && opts.demo_gear {
                world.hero.skill_runes[0] = 1;
            }
            if pname.eq_ignore_ascii_case("lore") {
                ui.tab = 1;
            }
            if p == UiPanel::Title {
                ui.cursor = world.hero.class as usize;
            }
            if p == UiPanel::WorldMap {
                ui.cursor = world_map_cursor(&ui, &world.area_id);
            }
            if p == UiPanel::Dialogue {
                let conv = qlog
                    .first_talk_conversation()
                    .or_else(|| qlog.story.conversations.first().map(|c| c.sno));
                let lines = conv
                    .map(|c| conv_lines(&qlog.story, c, world.hero.class, &town_npcs))
                    .unwrap_or_default();
                qlog.start_dialogue(lines, None);
            }
        }
    }

    if let Some(out_ppm) = &opts.screenshot {
        if opts.play_intro {
            if let WorldSource::Pack(pack) = &source {
                if let Some(vp) = pack.video.as_ref() {
                    let clip_id = if crate::areas::dir().start_area()
                        == Some(canonical_area(&start_area).as_str())
                    {
                        let cid = class_intro_clip_id(world.hero.class);
                        if vp.clip(cid).is_some() {
                            cid
                        } else {
                            "intro"
                        }
                    } else {
                        "intro"
                    };
                    let crt = renderer.ensure_compose_rt(&mut gpu, opts.width, opts.height)?;
                    render_cutscene_frame_to_target(
                        vp,
                        clip_id,
                        0.28,
                        &mut renderer,
                        &mut gpu,
                        Some(crt),
                        opts.width,
                        opts.height,
                    )?;
                    renderer.save_screenshot(&mut gpu, crt, opts.width, opts.height, out_ppm)?;
                    gpu.commit();
                    println!(
                        "Saved {out_ppm} ({}x{}) | cutscene `{clip_id}` frame capture",
                        opts.width, opts.height
                    );
                    cleanup_gpu(
                        renderer,
                        &mut gpu,
                        area_gpu,
                        hero_skin,
                        hero_static,
                        skin_templates,
                        weapon_apps,
                    );
                    drop(gpu);
                    drop(win);
                    return Ok(());
                }
            }
        }
        let active_weapon = ensure_weapon_loaded(
            &source,
            &mut renderer,
            &mut gpu,
            &mut weapon_apps,
            world.hero.weapon_app_sno(),
            hero_weapon_sno,
            view_max_tex,
        );
        let active_offhand = resolve_offhand_loaded(
            &source,
            &mut renderer,
            &mut gpu,
            &mut weapon_apps,
            &world,
            view_max_tex,
        );
        if let Some(hs) = hero_skin.as_mut() {
            apply_paperdoll_dye(hs, &world, ui.panel == UiPanel::Title);
        }
        let crt = renderer.ensure_compose_rt(&mut gpu, opts.width, opts.height)?;
        let (eff_yaw, eff_pitch, eff_dist) = if ui.panel == UiPanel::Title {
            (45.0, 13.0, 15.8)
        } else {
            (yaw, pitch, dist)
        };
        particles.fill_quads(&mut particle_quads);
        renderer.upload_particles(&mut gpu, &particle_quads, eff_yaw, eff_pitch);
        let stats = render_frame(
            &mut renderer,
            &mut gpu,
            &ui_sprites,
            &world,
            &qlog,
            &mut area_gpu,
            &archetypes,
            boss_def.as_ref(),
            &town_npcs,
            &gizmos,
            &area_lights,
            &area_weather,
            &ui,
            &skin_templates,
            &clips,
            &weapon_apps,
            hero_app_sno,
            active_weapon,
            active_offhand,
            &hero_anims,
            hero_skin.as_mut(),
            hero_static.as_ref(),
            &mut mm_rgba,
            &mut last_mm_tick,
            eff_yaw,
            eff_pitch,
            eff_dist,
            rw,
            rh,
            opts.width,
            opts.height,
            60.0,
            show_telemetry,
            !opts.no_lightmap,
            is_packed,
            0.25,
            0,
            true,
            Some(crt),
            None,
        )?;
        renderer.save_screenshot(&mut gpu, crt, opts.width, opts.height, out_ppm)?;
        gpu.commit();
        let etc2_note = if stats.etc2_vram_bytes > 0 && !stats.native_etc2 {
            format!(
                " (etc2={:.1} MiB)",
                stats.etc2_vram_bytes as f64 / 1_048_576.0
            )
        } else {
            String::new()
        };
        println!(
            "Saved {out_ppm} ({}x{}, 3D {}x{}) | draws={} culled={} tris={} particles={} lights={} hud_verts={} textures={} vram={:.1} MiB{etc2_note} | monsters={} kills={} hp={:.0}/{:.0} pos=({:.1},{:.1},{:.1})",
            opts.width,
            opts.height,
            rw,
            rh,
            stats.draws,
            stats.culled,
            stats.triangles,
            stats.particles,
            stats.point_lights,
            renderer.hud.vertex_count(),
            stats.textures_cached,
            stats.vram_tex_bytes as f64 / 1_048_576.0,
            world.alive_monsters(),
            world.hero.kills,
            world.hero.hp,
            world.hero.max_hp,
            world.hero.pos[0],
            world.hero.pos[1],
            world.hero.pos[2]
        );
        cleanup_gpu(
            renderer,
            &mut gpu,
            area_gpu,
            hero_skin,
            hero_static,
            skin_templates,
            weapon_apps,
        );
        drop(gpu);
        drop(win);
        return Ok(());
    }

    if let WorldSource::Pack(pack) = &source {
        audio.set_area_bgm(world.area_outdoor, pack.audio.as_ref());
    }
    if ui.panel == UiPanel::None {
        announce_area(&mut world, &area_gpu.area_title);
    }

    let mut input = InputHost::new();
    let start_time = Instant::now();
    let mut last = start_time;
    let mut fps_smooth = 60.0f32;
    let mut perf_window_start = start_time;
    let mut perf_window_frames: u32 = 0;
    let mut perf_sim_ms: f32 = 0.0;
    let mut perf_aud_ms: f32 = 0.0;
    let mut perf_part_ms: f32 = 0.0;
    let mut perf_skin_ms: f32 = 0.0;
    let mut perf_r3d_ms: f32 = 0.0;
    let mut perf_mm_ms: f32 = 0.0;
    let mut perf_hud_ms: f32 = 0.0;
    let mut perf_cmp_ms: f32 = 0.0;
    let mut perf_sw_ms: f32 = 0.0;
    let mut keys = [false; 256];
    let mut mouse_left = false;
    let mut mouse_right = false;
    let mut prev_select = false;
    let mut prev_start = false;
    let mut prev_a = false;
    let mut prev_b = false;
    let mut prev_x = false;
    let mut prev_y = false;
    let mut prev_l1 = false;
    let mut prev_r1 = false;
    let mut prev_l2 = false;
    let mut prev_r2 = false;
    let mut prev_dpad = [false; 4];
    let mut prev_stick_dir = (0i8, 0i8);
    let mut frame_idx: u32 = 0;
    const FRAMES_PER_AREA: u32 = 100;
    const WARMUP_FRAMES: u32 = 10;
    const STREAM_FRAMES: u32 = FRAMES_PER_AREA * 3;
    let mut sample_start = Instant::now();
    let route = if opts.test_stream {
        if opts.start_title || opts.ui_panel.is_some() || opts.screenshot.is_some() {
            return Err("--test-stream requires a live gameplay window".into());
        }
        let act = directory
            .node(&world.area_id)
            .ok_or("unknown start area")?
            .act;
        let dungeon = directory
            .nodes
            .iter()
            .find(|n| n.act == act && n.is_drlg && n.id != world.area_id)
            .ok_or("stream test needs a dungeon in this act")?;
        Some([
            world.area_id.clone(),
            dungeon.id.clone(),
            world.area_id.clone(),
        ])
    } else {
        None
    };

    'main_loop: loop {
        let mut cleave_pressed = false;
        let mut dash_pressed = false;
        let mut skill3_pressed = false;
        let mut skill4_pressed = false;
        let mut skill5_pressed = false;
        let mut potion_pressed = false;
        let mut interact_pressed = false;
        let mut respawn_pressed = false;
        let mut toggle_inv = false;
        let mut toggle_skills = false;
        let mut toggle_quests = false;
        let mut toggle_map = false;
        let mut open_classes = false;
        let mut ui_confirm = false;
        let mut ui_new_game = false;
        let mut ui_tab = false;
        let mut ui_cycle_panel = false;
        let mut ui_salvage_bulk = false;
        let mut ui_move = (0i32, 0i32);
        let mut quick_save = false;
        let mut silent_save = false;
        let mut kbd_dodge_pressed = false;
        let mut switch_area = match (route.as_ref(), frame_idx) {
            (Some(path), n) if n > 0 && n.is_multiple_of(FRAMES_PER_AREA) => {
                Some(path[(n / FRAMES_PER_AREA) as usize].clone())
            }
            _ => None,
        };
        let mut force_reload_area = false;

        while let Some(ev) = win.poll_event() {
            match ev {
                SdlEvent::Quit => break 'main_loop,
                SdlEvent::WindowResized(w, h) => {
                    if w > 0 && h > 0 {
                        win_w = w as u32;
                        win_h = h as u32;
                        gpu.resize(win_w, win_h);
                    }
                }
                SdlEvent::KeyDown { scancode, repeat } => {
                    if scancode == SCANCODE_ESCAPE {
                        if ui.panel == UiPanel::Title {
                            if ui.confirm_new_game {
                                ui.confirm_new_game = false;
                                continue;
                            }
                            break 'main_loop;
                        }
                        if ui.is_open() {
                            if ui.panel == UiPanel::Dialogue {
                                qlog.close_dialogue();
                                if let Some(npc_id) = qlog.pending_talk_npc.take() {
                                    if let Some(ev) = qlog.on_talk_npc(&npc_id) {
                                        if handle_quest_event(&mut world, ev) {
                                            silent_save = true;
                                        }
                                    }
                                }
                            }
                            ui.close();
                            continue;
                        }
                        break 'main_loop;
                    }
                    if !repeat {
                        if ui.is_open() {
                            match scancode {
                                SCANCODE_N if ui.panel == UiPanel::Title && ui.has_save => {
                                    ui_new_game = true;
                                }
                                SCANCODE_I => toggle_inv = true,
                                SCANCODE_P => toggle_skills = true,
                                SCANCODE_L => toggle_quests = true,
                                SCANCODE_M => toggle_map = true,
                                SCANCODE_TAB => ui_tab = true,
                                SCANCODE_RETURN | SCANCODE_SPACE | SCANCODE_J => ui_confirm = true,
                                SCANCODE_Y => ui_salvage_bulk = true,
                                SCANCODE_LEFT | SCANCODE_A => ui_move.0 -= 1,
                                SCANCODE_RIGHT | SCANCODE_D => ui_move.0 += 1,
                                SCANCODE_UP | SCANCODE_W => ui_move.1 -= 1,
                                SCANCODE_DOWN | SCANCODE_S => ui_move.1 += 1,
                                _ => {}
                            }
                        } else {
                            match scancode {
                                SCANCODE_H => show_telemetry = !show_telemetry,
                                SCANCODE_I | SCANCODE_TAB => toggle_inv = true,
                                SCANCODE_P => toggle_skills = true,
                                SCANCODE_L => toggle_quests = true,
                                SCANCODE_C => open_classes = true,
                                SCANCODE_G => interact_pressed = true,
                                SCANCODE_J => cleave_pressed = true,
                                SCANCODE_SPACE => dash_pressed = true,
                                SCANCODE_U => skill3_pressed = true,
                                SCANCODE_5 => skill4_pressed = true,
                                SCANCODE_6 => skill5_pressed = true,
                                SCANCODE_F => potion_pressed = true,
                                SCANCODE_LSHIFT => kbd_dodge_pressed = true,
                                SCANCODE_R => respawn_pressed = true,
                                SCANCODE_M => toggle_map = true,
                                SCANCODE_O => {
                                    let muted = audio.toggle_mute(&win);
                                    world.push_toast(
                                        if muted {
                                            "音频已静音"
                                        } else {
                                            "音频已开启"
                                        },
                                        [0.85, 0.85, 0.85, 1.0],
                                    );
                                }
                                SCANCODE_F5 => quick_save = true,
                                SCANCODE_1 => {
                                    switch_area =
                                        crate::areas::dir().ids().first().map(|s| s.to_string())
                                }
                                SCANCODE_2 => {
                                    switch_area =
                                        crate::areas::dir().ids().get(1).map(|s| s.to_string())
                                }
                                SCANCODE_3 => {
                                    switch_area =
                                        crate::areas::dir().ids().get(2).map(|s| s.to_string())
                                }
                                SCANCODE_4 => {
                                    switch_area =
                                        crate::areas::dir().ids().get(3).map(|s| s.to_string())
                                }
                                _ => {}
                            }
                        }
                    }
                    if scancode < keys.len() {
                        keys[scancode] = true;
                    }
                }
                SdlEvent::KeyUp { scancode } => {
                    if scancode < keys.len() {
                        keys[scancode] = false;
                    }
                }
                SdlEvent::MouseButtonDown { button, .. } => {
                    if button == 1 {
                        mouse_left = true;
                        cleave_pressed = true;
                    } else if button == 3 {
                        mouse_right = true;
                    }
                }
                SdlEvent::MouseButtonUp { button, .. } => {
                    if button == 1 {
                        mouse_left = false;
                    } else if button == 3 {
                        mouse_right = false;
                    }
                }
                SdlEvent::MouseWheel { y, .. } => {
                    dist = (dist * if y > 0 { 0.88 } else { 1.12 }).clamp(22.0, 180.0);
                }
                SdlEvent::ControllerAdded { index } => {
                    win.open_controller(index);
                }
                SdlEvent::ControllerRemoved { .. } => {
                    win.prune_detached_controllers();
                }
                _ => {}
            }
        }

        let now = Instant::now();
        let now_sec = (now - start_time).as_secs_f64();
        let dt = (now - last).as_secs_f32().clamp(0.001, 0.08);
        last = now;
        fps_smooth = fps_smooth * 0.9 + (1.0 / dt) * 0.1;

        let inp = input.read(&win, now_sec);
        if frame_idx == 0 {
            eprintln!(
                "[input] controllers={:?} kbd_is_pad={}",
                inp.controllers, inp.keyboard_is_gamepad
            );
        }
        let edge = |b: Button, prev: bool| {
            inp.presses[b as usize] || (inp.mapped.down(b) && !prev && frame_idx > 0)
        };
        let sel = inp.mapped.down(Button::Select);
        let start_btn = inp.mapped.down(Button::Start);
        if sel && start_btn {
            break 'main_loop;
        }
        if edge(Button::Select, prev_select) && ui.panel != UiPanel::Title {
            toggle_inv = true;
        }
        let btn_a = inp.mapped.down(Button::A);
        let btn_b = inp.mapped.down(Button::B);
        let btn_x = inp.mapped.down(Button::X);
        let btn_y = inp.mapped.down(Button::Y);
        let btn_l1 = inp.mapped.down(Button::L1);
        let btn_r1 = inp.mapped.down(Button::R1);
        let btn_l2 = inp.mapped.down(Button::L2);
        let btn_r2 = inp.mapped.down(Button::R2);
        let dpad = [
            inp.mapped.down(Button::Left),
            inp.mapped.down(Button::Right),
            inp.mapped.down(Button::Up),
            inp.mapped.down(Button::Down),
        ];
        if ui.is_open() {
            if edge(Button::A, prev_a) {
                ui_confirm = true;
            }
            if edge(Button::B, prev_b) {
                if ui.panel == UiPanel::Title {
                    ui.confirm_new_game = false;
                } else {
                    if ui.panel == UiPanel::Dialogue {
                        qlog.close_dialogue();
                        if let Some(npc_id) = qlog.pending_talk_npc.take() {
                            if let Some(ev) = qlog.on_talk_npc(&npc_id) {
                                if handle_quest_event(&mut world, ev) {
                                    silent_save = true;
                                }
                            }
                        }
                    }
                    ui.close();
                }
            }
            if edge(Button::X, prev_x) && ui.panel == UiPanel::Title && ui.has_save {
                ui_new_game = true;
            }
            if edge(Button::Y, prev_y) {
                ui_salvage_bulk = true;
            }
            if edge(Button::L1, prev_l1) {
                ui_tab = true;
            }
            if edge(Button::R1, prev_r1) {
                ui_cycle_panel = true;
            }
            if edge(Button::Start, prev_start)
                && matches!(
                    ui.panel,
                    UiPanel::Inventory | UiPanel::Skills | UiPanel::Quests | UiPanel::WorldMap
                )
            {
                quick_save = true;
            }
            if edge(Button::Left, prev_dpad[0]) {
                ui_move.0 -= 1;
            }
            if edge(Button::Right, prev_dpad[1]) {
                ui_move.0 += 1;
            }
            if edge(Button::Up, prev_dpad[2]) {
                ui_move.1 -= 1;
            }
            if edge(Button::Down, prev_dpad[3]) {
                ui_move.1 += 1;
            }
            let (lsx, lsy) = inp.mapped.sticks[0];
            let stick_x: i8 = if lsx < -0.55 {
                -1
            } else if lsx > 0.55 {
                1
            } else if lsx.abs() < 0.35 {
                0
            } else {
                prev_stick_dir.0
            };
            let stick_y: i8 = if lsy < -0.55 {
                -1
            } else if lsy > 0.55 {
                1
            } else if lsy.abs() < 0.35 {
                0
            } else {
                prev_stick_dir.1
            };
            if stick_x != 0 && stick_x != prev_stick_dir.0 {
                ui_move.0 += stick_x as i32;
            }
            if stick_y != 0 && stick_y != prev_stick_dir.1 {
                ui_move.1 += stick_y as i32;
            }
            prev_stick_dir = (stick_x, stick_y);
        } else {
            prev_stick_dir = (0, 0);
            if edge(Button::Start, prev_start) {
                if !world.hero.is_alive()
                    || (qlog.all_done()
                        && !world.is_town
                        && world.alive_monsters() == 0
                        && !monster_stats.is_empty())
                {
                    respawn_pressed = true;
                } else {
                    toggle_map = true;
                }
            }
            if edge(Button::L1, prev_l1) {
                toggle_quests = true;
            }
            if edge(Button::A, prev_a) {
                let near_npc =
                    interaction_at(&town_npcs, &gizmos, &world.area_id, world.hero.pos, &qlog)
                        .is_some()
                        || world.nearest_interact_prop(world.hero.pos, 15.5).is_some()
                        || find_nearby_portal(&area_gpu.portals, world.hero.pos, 17.5).is_some();
                let near_drop = world.nearest_item_drop(world.hero.pos, 14.0).is_some();
                if (near_npc || near_drop) && can_interact(&world) {
                    interact_pressed = true;
                } else {
                    cleave_pressed = true;
                }
            }
            if edge(Button::B, prev_b) {
                dash_pressed = true;
            }
            if edge(Button::Y, prev_y) {
                potion_pressed = true;
            }
            if edge(Button::R1, prev_r1) {
                skill3_pressed = true;
            }
            if edge(Button::L2, prev_l2) {
                skill4_pressed = true;
            }
            if edge(Button::R2, prev_r2) {
                skill5_pressed = true;
            }
        }
        prev_select = sel;
        prev_start = start_btn;
        prev_a = btn_a;
        prev_b = btn_b;
        prev_x = btn_x;
        prev_y = btn_y;
        prev_l1 = btn_l1;
        prev_r1 = btn_r1;
        prev_l2 = btn_l2;
        prev_r2 = btn_r2;
        prev_dpad = dpad;

        if toggle_inv {
            if ui.panel == UiPanel::Inventory {
                ui.close();
            } else {
                ui.open(UiPanel::Inventory, &mut world);
            }
        }
        if toggle_skills {
            if ui.panel == UiPanel::Skills {
                ui.close();
            } else {
                ui.open(UiPanel::Skills, &mut world);
            }
        }
        if toggle_quests {
            if ui.panel == UiPanel::Quests {
                ui.close();
            } else {
                ui.open(UiPanel::Quests, &mut world);
            }
        }
        if toggle_map {
            if ui.panel == UiPanel::WorldMap {
                ui.close();
            } else {
                ui.open(UiPanel::WorldMap, &mut world);
                ui.cursor = world_map_cursor(&ui, &world.area_id);
            }
        }
        if ui_cycle_panel {
            let next = match ui.panel {
                UiPanel::Inventory => Some(UiPanel::Skills),
                UiPanel::Skills => Some(UiPanel::Quests),
                UiPanel::Quests => Some(UiPanel::WorldMap),
                UiPanel::WorldMap => Some(UiPanel::Inventory),
                _ => None,
            };
            if let Some(np) = next {
                ui.open(np, &mut world);
                if np == UiPanel::WorldMap {
                    ui.cursor = world_map_cursor(&ui, &world.area_id);
                }
            }
        }
        if ui_new_game && ui.panel == UiPanel::Title && ui.has_save {
            if !ui.confirm_new_game {
                ui.confirm_new_game = true;
                world.sound_events.push(SoundEvent::UiClick);
            } else {
                let chosen = HeroClass::from_index(ui.cursor);
                world.hero.level = 1;
                world.hero.xp = 0;
                world.hero.kills = 0;
                world.hero.inventory = Inventory::new();
                world.summons.clear();
                world.drops.clear();
                let saved_lore = std::mem::take(&mut qlog.lore);
                qlog = QuestLog::new(story.clone());
                qlog.rewards = Some(world.drop_policy.quest_rewards);
                qlog.lore = saved_lore;
                act_switch_timer = None;
                if let Some(start) = opts
                    .act
                    .and_then(|a| directory.hub(a))
                    .or_else(|| directory.start_area())
                {
                    switch_area = Some(start.to_owned());
                    force_reload_area = true;
                }
                ui.has_save = false;
                ui.confirm_new_game = false;
                ui.pending_class_switch = Some(chosen);
                ui.pending_new_game_intro = Some(chosen);
                ui.close();
                if let Some(ref sp) = save_path {
                    let _ = std::fs::remove_file(sp);
                }
                world.sound_events.push(SoundEvent::QuestUpdate);
                world.push_toast("已开启新的冒险", [1.0, 0.88, 0.42, 1.0]);
            }
        }
        if open_classes {
            ui.open(UiPanel::Skills, &mut world);
            ui.tab = 2;
            ui.cursor = world.hero.class as usize;
        }
        if ui.is_open() {
            ui.journal_lengths = [
                qlog.active_quest().map_or(0, |q| q.steps.len()),
                qlog.lore.len(),
            ];
            if ui_move != (0, 0) {
                ui.move_cursor(ui_move.0, ui_move.1, &world);
                world.sound_events.push(SoundEvent::UiClick);
            }
            if ui_tab {
                ui.toggle_tab(&mut world);
            }
            if ui_confirm {
                if ui.panel == UiPanel::Dialogue {
                    let (more, voice_key) = qlog.advance_dialogue();
                    let aud_pack = match &source {
                        WorldSource::Pack(pack) => pack.audio.as_ref(),
                        WorldSource::Casc(_) => None,
                    };
                    if let Some(vk) = voice_key {
                        audio.play_voice_key(&vk, aud_pack);
                    }
                    if !more {
                        ui.close();
                        if let Some(npc_id) = qlog.pending_talk_npc.take() {
                            if let Some(ev) = qlog.on_talk_npc(&npc_id) {
                                if handle_quest_event(&mut world, ev) {
                                    silent_save = true;
                                }
                            }
                        }
                    }
                } else {
                    ui.confirm(&mut world);
                }
            }
            if ui_salvage_bulk {
                if ui.panel == UiPanel::Skills && ui.tab == 0 {
                    let slot = ui.skill_slot.min(ACTIVE_SKILL_SLOTS - 1);
                    let next_r = world.hero.cycle_skill_rune(slot);
                    let rlabel = if next_r == 0 {
                        "无符文".to_string()
                    } else {
                        let sk = &world.hero.skills[slot];
                        let (_, _, _, _, el) = sk.rune_style(next_r);
                        format!("{} ({el})", sk.rune_names[(next_r - 1) as usize])
                    };
                    world.sound_events.push(SoundEvent::UiClick);
                    world.push_toast(
                        format!("槽位 {} 符文：{rlabel}", slot + 1),
                        world.hero.skill_color(slot),
                    );
                } else if ui.panel == UiPanel::WorldMap {
                    if let Some(node) = ui.world_nodes.get(ui.cursor) {
                        if node.is_drlg {
                            let cur = area_seeds.get(&node.id).copied().unwrap_or(node.seed);
                            let next_seed = cur
                                .wrapping_mul(6364136223846793005)
                                .wrapping_add(1442695040888963407)
                                ^ (u64::from(frame_idx) + 1);
                            area_seeds.insert(node.id.clone(), next_seed);
                            switch_area = Some(node.id.clone());
                            force_reload_area = true;
                            ui.close();
                            world.push_toast(
                                format!("刷新地城种子: #{:x}", next_seed & 0xFFFF),
                                [0.76, 0.58, 0.98, 1.0],
                            );
                        }
                    }
                } else {
                    ui.salvage_bulk(&mut world);
                }
            }
        }
        if let Some(next_cls) = ui.pending_class_switch.take() {
            world.summons.clear();
            world
                .hero
                .set_class(next_cls, &power_names, &world.exp_table.clone());
            apply_hero_skill_pools(&mut world.hero, &hero_skill_pools);
            switch_hero_visuals(
                &source,
                &hero_anims_map,
                next_cls,
                &mut renderer,
                &mut gpu,
                &mut skin_templates,
                &mut clips,
                &mut weapon_apps,
                &mut hero_app_sno,
                &mut hero_weapon_sno,
                &mut hero_anims,
                &mut hero_skin,
                &mut hero_static,
                view_max_tex,
            );
            world.hero.default_weapon_app_sno = hero_weapon_sno;
            world.hero.recompute_stats(&world.exp_table);
            world.hero.hp = world.hero.max_hp;
            if ui.panel != UiPanel::Title {
                world.push_toast(
                    format!("已切换职业：{}", next_cls.name_zh()),
                    next_cls.accent_rgba(),
                );
            }
        }
        if let Some(intro_cls) = ui.pending_new_game_intro.take() {
            if !opts.no_intro && opts.screenshot.is_none() {
                if let WorldSource::Pack(pack) = &source {
                    if let Some(vp) = pack.video.as_ref() {
                        let cid = class_intro_clip_id(intro_cls);
                        if vp.clip(cid).is_some() {
                            let quit = play_cutscene_interactive(
                                vp,
                                cid,
                                &mut win,
                                &mut gpu,
                                &mut renderer,
                                &mut audio,
                                &mut win_w,
                                &mut win_h,
                            )?;
                            if quit {
                                break 'main_loop;
                            }
                        }
                    }
                }
            }
            // A new character starts at the selected act’s hub.
            if let Some(start) = opts
                .act
                .and_then(|a| directory.hub(a))
                .or_else(|| directory.start_area())
            {
                switch_area = Some(start.to_string());
                force_reload_area = true;
            }
        }
        if interact_pressed && !ui.is_open() && !world.try_pickup_nearest_item(14.0) {
            let target = interaction_at(&town_npcs, &gizmos, &world.area_id, world.hero.pos, &qlog);
            if let Some(Interaction::Gizmo(gz)) = target {
                let gid = gz.id.clone();
                let gname = gz.name.clone();
                world.spawn_ring(gz.pos, 1.5, 14.0, [1.0, 0.88, 0.36, 0.92], 0.55);
                world.push_toast(format!("已交互：{gname}"), [1.0, 0.88, 0.42, 1.0]);
                if let Some(ev) = qlog.on_interact_gizmo(&gid) {
                    if handle_quest_event(&mut world, ev) {
                        silent_save = true;
                    }
                }
            } else if let Some(Interaction::Npc(npc)) = target {
                let aud_pack = match &source {
                    WorldSource::Pack(pack) => pack.audio.as_ref(),
                    WorldSource::Casc(_) => None,
                };
                let quest_conv = qlog.talk_conversation(&npc.id);
                match npc.role {
                    npc_role::BLACKSMITH | npc_role::JEWELER if quest_conv.is_none() => {
                        ui.artisan = u8::from(npc.role == npc_role::JEWELER);
                        ui.open(UiPanel::Blacksmith, &mut world)
                    }
                    npc_role::MERCHANT if quest_conv.is_none() => {
                        ui.open(UiPanel::Merchant, &mut world)
                    }
                    _ => {
                        let conv = quest_conv.or_else(|| qlog.idle_conversation(&npc.id));
                        let lines = conv
                            .map(|c| conv_lines(&qlog.story, c, world.hero.class, &town_npcs))
                            .unwrap_or_default();
                        let talk = quest_conv.map(|_| npc.id.clone());
                        if lines.is_empty() {
                            if let Some(id) = talk {
                                if let Some(ev) = qlog.on_talk_npc(&id) {
                                    if handle_quest_event(&mut world, ev) {
                                        silent_save = true;
                                    }
                                }
                            } else {
                                world.push_toast(npc.name.clone(), [0.96, 0.86, 0.62, 1.0]);
                            }
                        } else {
                            if let Some(vk) = qlog.start_dialogue(lines, talk).map(str::to_string) {
                                audio.play_voice_key(&vk, aud_pack);
                            }
                            ui.open(UiPanel::Dialogue, &mut world);
                        }
                    }
                }
            } else if world.try_interact_nearest_prop(15.5) {
                // Chest opened or shrine activated (toast + SFX handled inside).
            } else if let Some(pt) = find_nearby_portal(&area_gpu.portals, world.hero.pos, 17.5) {
                switch_area = Some(pt.to_area.clone());
                world.sound_events.push(SoundEvent::UiClick);
            }
        }
        if quick_save {
            if let Some(ref sp) = save_path {
                if write_hero_save(sp, &world, &qlog, audio.is_muted()).is_ok() {
                    ui.has_save = true;
                    world.push_toast("进度已保存", [0.55, 0.92, 0.65, 1.0]);
                }
            } else {
                world.push_toast(
                    "未指定 --save-dir / GIZLET_SAVE_DIR",
                    [0.95, 0.72, 0.35, 1.0],
                );
            }
        } else if silent_save {
            if let Some(ref sp) = save_path {
                let _ = write_hero_save(sp, &world, &qlog, audio.is_muted());
                ui.has_save = true;
            }
        }

        if let Some(tp) = ui.pending_area_teleport.take() {
            switch_area = Some(tp);
        }
        if let Some(next_area) = switch_area {
            let next_canon = canonical_area(&next_area);
            if force_reload_area || next_canon != canonical_area(&world.area_id) {
                let switch_start = Instant::now();
                let seed_ov = area_seeds.get(&next_canon).copied().or(opts.drlg_seed);
                match prepare_area_with_seed(&source, &next_canon, opts.no_props, seed_ov) {
                    Ok(meta) => {
                        let keep_hero = world.hero.clone();
                        // Destroy old GPU buffers & evict unused skins/clips/textures BEFORE loading
                        // the next area to avoid 2× peak RAM on unified-memory handhelds (RK3326).
                        let old_area_id = world.area_id.clone();
                        let old_gpu = std::mem::replace(&mut area_gpu, LoadedAreaGpu::empty());
                        if !force_reload_area {
                            explored_map.insert(old_area_id, old_gpu.explored.clone());
                        } else {
                            explored_map.remove(&next_canon);
                        }
                        old_gpu.destroy(&renderer, &mut gpu);
                        let (ev_tex, freed_b) = evict_inactive_resources(
                            &mut renderer,
                            &mut gpu,
                            hero_app_sno,
                            hero_weapon_sno,
                            hero_static.as_ref(),
                            &mut skin_templates,
                            &mut clips,
                            &mut weapon_apps,
                        );
                        let next_is_town = crate::areas::dir().flags(&next_canon).safe;
                        let quest_b = quest_boss(&qlog, &all_bosses, &next_canon);
                        let need_boss = quest_b.is_some();
                        boss_def = quest_b.or_else(|| {
                            crate::areas::dir().boss(&all_bosses, &next_canon).cloned()
                        });
                        directory.set_seed(&next_canon, seed_ov);
                        let next_allowed = area_monster_pool(pack, &next_canon);
                        let quest_wave = !qlog.pending_spawns(&next_canon).is_empty();
                        if let WorldSource::Pack(pack) = &source {
                            if !next_is_town || need_boss || quest_wave {
                                let subset =
                                    filter_archetypes(pack.world.monsters(), &next_allowed);
                                ensure_combat_skins_loaded(
                                    pack,
                                    &source,
                                    &mut renderer,
                                    &mut gpu,
                                    &subset,
                                    boss_def.as_ref(),
                                    need_boss,
                                    &mut skin_templates,
                                    &mut clips,
                                    &mut weapon_apps,
                                    view_max_tex,
                                );
                            }
                        }
                        town_npcs.clone_from(&town_npcs_base);
                        gizmos.clone_from(&gizmos_base);
                        match load_area_from_meta(
                            &source,
                            &mut renderer,
                            &mut gpu,
                            opts,
                            meta,
                            Some(keep_hero),
                            &mut skin_templates,
                            &mut clips,
                            &monster_stats,
                            &next_allowed,
                            &mut town_npcs,
                            &mut gizmos,
                            &story,
                            &prop_templates,
                        ) {
                            Ok((new_world, new_gpu)) => {
                                world = new_world;
                                world.item_templates = item_templates.clone();
                                world.hero.set_catalog = set_catalog.clone();
                                world.affix_defs = affix_defs.clone();
                                world.craft_recipes = craft_recipes.clone();
                                world.gem_defs = gem_defs.clone();
                                world.gem_recipes = gem_recipes.clone();
                                world.exp_table = exp_table.clone();
                                world.hero.recompute_stats(&world.exp_table);
                                area_gpu = new_gpu;
                                if let Some(prev_exp) = explored_map.remove(&world.area_id) {
                                    area_gpu.explored = prev_exp;
                                }
                                reveal_minimap(&mut area_gpu.explored, world.hero.pos, 64.0);
                                yaw = opts.yaw.unwrap_or(area_gpu.default_yaw);
                                pitch = opts.pitch.unwrap_or(area_gpu.default_pitch);
                                dist = if opts.dist > 0.0 {
                                    opts.dist
                                } else {
                                    area_gpu.default_dist
                                };
                                last_mm_tick = u32::MAX;
                                if let WorldSource::Pack(pack) = &source {
                                    audio.set_area_bgm(world.area_outdoor, pack.audio.as_ref());
                                }
                                if let Some(ref sp) = save_path {
                                    let _ = write_hero_save(sp, &world, &qlog, audio.is_muted());
                                }
                                announce_area(&mut world, &area_gpu.area_title);
                                if let Some(ev) = qlog.on_world_rebuilt(&world.area_id) {
                                    if handle_quest_event(&mut world, ev) {
                                        if let Some(ref sp) = save_path {
                                            let _ = write_hero_save(
                                                sp,
                                                &world,
                                                &qlog,
                                                audio.is_muted(),
                                            );
                                        }
                                    }
                                }
                                particles.clear();
                                prewarm_particles(
                                    &mut particles,
                                    &world,
                                    &area_weather,
                                    &area_lights,
                                    false,
                                );
                                eprintln!(
                                    "Area -> `{}` ({} tiles, {} portals) | evicted_tex={ev_tex} freed={:.1} MiB switch_ms={:.1}",
                                    world.area_id,
                                    world.nav.tiles.len(),
                                    area_gpu.portals.len(),
                                    freed_b as f64 / 1_048_576.0,
                                    switch_start.elapsed().as_secs_f64()*1000.0
                                );
                            }
                            Err(e) => {
                                return Err(format!("failed to upload area `{next_canon}`: {e}"))
                            }
                        }
                    }
                    Err(e) => eprintln!("Area switch failed: {e}"),
                }
            }
        }

        if respawn_pressed {
            let allowed = area_monster_pool(pack, &world.area_id);
            if !world.hero.is_alive() {
                world.hero.respawn(area_gpu.spawn);
                if !world.is_town && !allowed.is_empty() && world.alive_monsters() == 0 {
                    world.spawn_wave_filtered(&monster_stats, &allowed, WAVE_MONSTER_COUNT);
                }
            } else if !world.is_town && !allowed.is_empty() {
                world.spawn_wave_filtered(&monster_stats, &allowed, WAVE_MONSTER_COUNT);
            }
        }

        let mut sx = inp.mapped.sticks[0].0;
        let mut sy = -inp.mapped.sticks[0].1;
        if inp.mapped.down(Button::Left) || keys[SCANCODE_A] || keys[SCANCODE_LEFT] {
            sx -= 1.0;
        }
        if inp.mapped.down(Button::Right) || keys[SCANCODE_D] || keys[SCANCODE_RIGHT] {
            sx += 1.0;
        }
        if inp.mapped.down(Button::Up) || keys[SCANCODE_W] || keys[SCANCODE_UP] {
            sy += 1.0;
        }
        if inp.mapped.down(Button::Down) || keys[SCANCODE_S] || keys[SCANCODE_DOWN] {
            sy -= 1.0;
        }

        if keys[SCANCODE_Q] {
            yaw -= 75.0 * dt;
        }
        if keys[SCANCODE_E] {
            yaw += 75.0 * dt;
        }
        if keys[SCANCODE_EQUALS] {
            dist = (dist * (1.0 - 0.9 * dt)).max(22.0);
        }
        if keys[SCANCODE_MINUS] {
            dist = (dist * (1.0 + 0.9 * dt)).min(180.0);
        }

        let yr = yaw.to_radians();
        let fwd = (-yr.cos(), -yr.sin());
        let right = (-yr.sin(), yr.cos());
        let wx = right.0 * sx + fwd.0 * sy;
        let wy = right.1 * sx + fwd.1 * sy;

        // Nintendo Switch Right-Stick Dodge Roll (flick magnitude > 0.62) or keyboard Shift
        let rx = inp.mapped.sticks[1].0;
        let ry = -inp.mapped.sticks[1].1;
        let rmag = (rx * rx + ry * ry).sqrt();
        let dodge_dir = if rmag > 0.62 {
            [right.0 * rx + fwd.0 * ry, right.1 * rx + fwd.1 * ry]
        } else if kbd_dodge_pressed {
            if wx * wx + wy * wy > 0.04 {
                [wx, wy]
            } else {
                [world.hero.yaw.cos(), world.hero.yaw.sin()]
            }
        } else {
            [0.0, 0.0]
        };

        let t_sim0 = Instant::now();
        if !ui.is_open() {
            world.sync_quest_props(&qlog);
            world.step(CombatInput {
                move_x: wx,
                move_y: wy,
                cleave_pressed,
                cleave_held: (btn_a || keys[SCANCODE_J] || mouse_left) && !interact_pressed,
                whirlwind_held: btn_x
                    || inp.presses[Button::X as usize]
                    || keys[SCANCODE_K]
                    || mouse_right,
                dash_pressed,
                skill3_pressed,
                skill4_pressed,
                skill5_pressed,
                dodge_dir,
                potion_pressed,
                pickup_pressed: false,
                dt,
            });
        }
        perf_sim_ms += t_sim0.elapsed().as_secs_f32() * 1000.0;

        let rk = std::mem::take(&mut world.recent_kills);
        let here = world.area_id.clone();
        let site_hit = !world.defeated_sites.is_empty();
        let ev = report_site_deaths(&mut world, &mut qlog, &archetypes).or_else(|| {
            qlog.on_defeats(
                &here,
                rk,
                world.boss_defeated_ids.iter().map(String::as_str).chain(
                    world
                        .defeated_kinds
                        .iter()
                        .filter_map(|&idx| archetypes.get(idx).map(|m| m.id.as_str())),
                ),
            )
        });
        world.boss_defeated_ids.clear();
        world.defeated_kinds.clear();
        let ev = ev.or_else(|| {
            if world.destroyed_markers.is_empty() || !world.hero.is_alive() || ui.is_open() {
                return None;
            }
            qlog.on_destroyed(&here, world.destroyed_markers.iter().map(String::as_str))
        });
        world.destroyed_markers.clear();
        // An event can change the step. A second event from that same combat
        // tick must not also complete the next objective.
        let ev = ev.or_else(|| {
            if rk != 0 || site_hit || ui.is_open() {
                return None;
            }
            if !world.hero.is_alive() {
                return None;
            }
            if let Some(trigger) = active_volume(&gizmos, &world, &qlog) {
                return qlog.on_trigger(&trigger.id);
            }
            qlog.on_scene_position(&world.area_id, &world.nav, world.hero.pos)
        });
        if let Some(ev) = ev {
            if handle_quest_event(&mut world, ev) {
                if let Some(ref sp) = save_path {
                    let _ = write_hero_save(sp, &world, &qlog, audio.is_muted());
                    ui.has_save = true;
                }
            }
        }
        // Act finished: travel on to the next installed act's pack.
        if act_switch_timer.is_none() && !qlog.story.quests.is_empty() && qlog.all_done() {
            if let Some(n) = transition.next {
                world.push_toast(
                    format!("本幕完成，即将前往第 {n} 幕"),
                    [1.0, 0.85, 0.4, 1.0],
                );
                act_switch_timer = Some(3.0);
            }
        }
        if let Some(t) = act_switch_timer.as_mut() {
            *t -= dt;
            if *t <= 0.0 {
                transition.hero = Some(hero_snapshot(&world, &qlog, audio.is_muted()));
                break 'main_loop;
            }
        }
        if let WorldSource::Pack(pack) = &source {
            let mut sites = Vec::new();
            for req in qlog.take_spawns(&here) {
                match req {
                    SpawnRequest::Site(site) => sites.push(site),
                    SpawnRequest::Actor(id) => {
                        if let Some(b) = all_bosses.iter().find(|b| b.id == id) {
                            boss_def = Some(b.clone());
                            ensure_combat_skins_loaded(
                                pack,
                                &source,
                                &mut renderer,
                                &mut gpu,
                                &[],
                                Some(b),
                                true,
                                &mut skin_templates,
                                &mut clips,
                                &mut weapon_apps,
                                view_max_tex,
                            );
                            spawn_configured_boss(&mut world, Some(b));
                        } else if let Some(idx) =
                            pack.world.monsters().iter().position(|m| m.id == id)
                        {
                            let subset = filter_archetypes(pack.world.monsters(), &[idx]);
                            ensure_combat_skins_loaded(
                                pack,
                                &source,
                                &mut renderer,
                                &mut gpu,
                                &subset,
                                None,
                                false,
                                &mut skin_templates,
                                &mut clips,
                                &mut weapon_apps,
                                view_max_tex,
                            );
                            world.add_encounter(&monster_stats, &[idx], 1);
                        }
                    }
                    SpawnRequest::Wave(n) => {
                        let pool = area_monster_pool(pack, &here);
                        let subset = filter_archetypes(pack.world.monsters(), &pool);
                        ensure_combat_skins_loaded(
                            pack,
                            &source,
                            &mut renderer,
                            &mut gpu,
                            &subset,
                            None,
                            false,
                            &mut skin_templates,
                            &mut clips,
                            &mut weapon_apps,
                            view_max_tex,
                        );
                        world.add_encounter(&monster_stats, &pool, n as usize);
                    }
                }
            }
            if !sites.is_empty() {
                let first = world.monsters.len();
                spawn_quest_sites(&mut world, &monster_stats, &archetypes, &sites)?;
                let kinds: Vec<_> = world.monsters[first..].iter().map(|m| m.kind_idx).collect();
                let subset = filter_archetypes(&archetypes, &kinds);
                ensure_combat_skins_loaded(
                    pack,
                    &source,
                    &mut renderer,
                    &mut gpu,
                    &subset,
                    None,
                    false,
                    &mut skin_templates,
                    &mut clips,
                    &mut weapon_apps,
                    view_max_tex,
                );
            }
        }
        if let Some(phase) = world.pending_boss_phase_event.take() {
            if world.active_boss().is_some() {
                let name = boss_def
                    .as_ref()
                    .map(|d| d.name.clone())
                    .unwrap_or_default();
                world.show_voice_banner(&name, "", format!("进入第 {phase} 阶段"), 4.0);
            }
        }

        let reveal_cell = (
            (world.hero.pos[0] / 5.0).floor() as i32,
            (world.hero.pos[1] / 5.0).floor() as i32,
        );
        if area_gpu.last_reveal_cell != Some(reveal_cell) {
            area_gpu.last_reveal_cell = Some(reveal_cell);
            reveal_minimap(&mut area_gpu.explored, world.hero.pos, 60.0);
        }
        let mut sfx = world.drain_sound_events();
        if std::mem::take(&mut area_gpu.hero_anim_event) && !ui.is_open() {
            match world.hero.state {
                AnimState::Run => sfx.push(SoundEvent::Footstep),
                AnimState::Attack1 | AnimState::Attack2 => sfx.push(SoundEvent::Swing),
                _ => {}
            }
        }
        drain_combat_vfx(&mut particles, &mut world);
        emit_combat_particles(
            &mut particles,
            &world,
            &sfx,
            &area_weather,
            &area_lights,
            dt,
        );
        particles.step(dt);
        let aud_pack = match &source {
            WorldSource::Pack(pack) => pack.audio.as_ref(),
            WorldSource::Casc(_) => None,
        };
        if let Some(vk) = world.pending_voice_key.take() {
            audio.play_voice_key(&vk, aud_pack);
        }
        let t_aud0 = Instant::now();
        audio.play_events(&sfx, aud_pack);
        audio.pump(&win);
        perf_aud_ms += t_aud0.elapsed().as_secs_f32() * 1000.0;

        let active_weapon = ensure_weapon_loaded(
            &source,
            &mut renderer,
            &mut gpu,
            &mut weapon_apps,
            world.hero.weapon_app_sno(),
            hero_weapon_sno,
            view_max_tex,
        );

        if is_packed {
            if !world.summons.is_empty() && skin_templates.len() <= 1 {
                if let WorldSource::Pack(pack) = &source {
                    let allowed = area_monster_pool(pack, &world.area_id);
                    let subset = filter_archetypes(pack.world.monsters(), &allowed);
                    ensure_combat_skins_loaded(
                        pack,
                        &source,
                        &mut renderer,
                        &mut gpu,
                        &subset,
                        boss_def.as_ref(),
                        false,
                        &mut skin_templates,
                        &mut clips,
                        &mut weapon_apps,
                        view_max_tex,
                    );
                }
            }
            if world.monsters.iter().any(|m| m.is_boss) {
                if let (WorldSource::Pack(pack), Some(ref bd)) = (&source, &boss_def) {
                    if !skin_templates.contains_key(&bd.app_sno) {
                        ensure_combat_skins_loaded(
                            pack,
                            &source,
                            &mut renderer,
                            &mut gpu,
                            &[],
                            Some(bd),
                            true,
                            &mut skin_templates,
                            &mut clips,
                            &mut weapon_apps,
                            view_max_tex,
                        );
                    }
                }
            }
            sync_monster_skins(
                &mut gpu,
                &world,
                &archetypes,
                boss_def.as_ref(),
                &skin_templates,
                &mut area_gpu.monster_skins,
            );
            sync_summon_skins(
                &mut gpu,
                &world,
                &archetypes,
                &skin_templates,
                &mut area_gpu.summon_skins,
            );
        }

        let active_offhand = resolve_offhand_loaded(
            &source,
            &mut renderer,
            &mut gpu,
            &mut weapon_apps,
            &world,
            view_max_tex,
        );
        let mut armor_changed = false;
        if let Some(hs) = hero_skin.as_mut() {
            armor_changed = apply_paperdoll_dye(hs, &world, ui.panel == UiPanel::Title);
        }
        let (eff_yaw, eff_pitch, eff_dist) = if ui.panel == UiPanel::Title {
            (45.0 + 13.0 * (now_sec as f32 * 0.45).sin(), 13.0, 15.8)
        } else {
            (yaw, pitch, dist)
        };
        let t_part0 = Instant::now();
        particles.fill_quads(&mut particle_quads);
        renderer.upload_particles(&mut gpu, &particle_quads, eff_yaw, eff_pitch);
        perf_part_ms += t_part0.elapsed().as_secs_f32() * 1000.0;
        let mut ft = FrameTiming::default();
        let frame_stats = render_frame(
            &mut renderer,
            &mut gpu,
            &ui_sprites,
            &world,
            &qlog,
            &mut area_gpu,
            &archetypes,
            boss_def.as_ref(),
            &town_npcs,
            &gizmos,
            &area_lights,
            &area_weather,
            &ui,
            &skin_templates,
            &clips,
            &weapon_apps,
            hero_app_sno,
            active_weapon,
            active_offhand,
            &hero_anims,
            hero_skin.as_mut(),
            hero_static.as_ref(),
            &mut mm_rgba,
            &mut last_mm_tick,
            eff_yaw,
            eff_pitch,
            eff_dist,
            rw,
            rh,
            win_w,
            win_h,
            fps_smooth,
            show_telemetry,
            !opts.no_lightmap,
            is_packed,
            now_sec,
            frame_idx,
            frame_idx == 0 || armor_changed,
            None,
            Some(&mut ft),
        )?;
        let t_sw0 = Instant::now();
        gpu.commit();
        win.swap();
        let sw_ms = t_sw0.elapsed().as_secs_f32() * 1000.0;
        frame_idx = frame_idx.wrapping_add(1);
        if let Some(path) = &route {
            if frame_idx % FRAMES_PER_AREA == WARMUP_FRAMES {
                sample_start = Instant::now();
            }
            if frame_idx.is_multiple_of(FRAMES_PER_AREA) {
                let fps = f64::from(FRAMES_PER_AREA - WARMUP_FRAMES)
                    / sample_start.elapsed().as_secs_f64();
                let expected = &path[(frame_idx / FRAMES_PER_AREA - 1) as usize];
                if &world.area_id != expected
                    || frame_stats.triangles == 0
                    || frame_stats.draws == 0
                {
                    return Err(format!("frame {frame_idx} did not render {expected}"));
                }
                let peak = peak_rss_kib()?;
                println!("stream frame={frame_idx} area={expected} draws={} triangles={} steady_fps={fps:.1} peak_rss_kib={peak:?}",frame_stats.draws,frame_stats.triangles);
                if peak.is_some_and(|k| k.saturating_mul(1024) >= 1_000_000_000) {
                    return Err("stream test reached 1 GB RSS".into());
                }
                if frame_idx == STREAM_FRAMES {
                    println!("PASS --test-stream | frames={frame_idx} switches=2");
                    break 'main_loop;
                }
            }
        }
        perf_window_frames += 1;
        perf_skin_ms += ft.skin_ms;
        perf_r3d_ms += ft.r3d_ms;
        perf_mm_ms += ft.mm_ms;
        perf_hud_ms += ft.hud_ms;
        perf_cmp_ms += ft.cmp_ms;
        perf_sw_ms += sw_ms;
        let perf_dt = perf_window_start.elapsed().as_secs_f32();
        if perf_dt >= 3.0 {
            let nf = perf_window_frames.max(1) as f32;
            let avg_fps = perf_window_frames as f32 / perf_dt;
            let avg_ms = (perf_dt * 1000.0) / nf;
            eprintln!(
                "[perf] area={} panel={:?} res={}x{} render={}x{} fps={:.1} avg_ms={:.1} (sim={:.1} aud={:.1} part={:.1} skin={:.1} r3d={:.1} mm={:.1} hud={:.1} cmp={:.1} swap={:.1} draws={} tris={} culled={})",
                world.area_id,
                ui.panel,
                win_w,
                win_h,
                rw,
                rh,
                avg_fps,
                avg_ms,
                perf_sim_ms / nf,
                perf_aud_ms / nf,
                perf_part_ms / nf,
                perf_skin_ms / nf,
                perf_r3d_ms / nf,
                perf_mm_ms / nf,
                perf_hud_ms / nf,
                perf_cmp_ms / nf,
                perf_sw_ms / nf,
                frame_stats.draws,
                frame_stats.triangles,
                frame_stats.culled
            );
            perf_window_start = Instant::now();
            perf_window_frames = 0;
            perf_sim_ms = 0.0;
            perf_aud_ms = 0.0;
            perf_part_ms = 0.0;
            perf_skin_ms = 0.0;
            perf_r3d_ms = 0.0;
            perf_mm_ms = 0.0;
            perf_hud_ms = 0.0;
            perf_cmp_ms = 0.0;
            perf_sw_ms = 0.0;
        }
    }

    let saved = save_path
        .as_ref()
        .map(|sp| write_hero_save(sp, &world, &qlog, audio.is_muted()))
        .transpose();
    cleanup_gpu(
        renderer,
        &mut gpu,
        area_gpu,
        hero_skin,
        hero_static,
        skin_templates,
        weapon_apps,
    );
    saved?;
    if opts.test_stream && frame_idx < STREAM_FRAMES {
        return Err("stream test interrupted".into());
    }
    Ok(())
}

fn cleanup_gpu(
    renderer: Renderer,
    gpu: &mut GfxDevice,
    area_gpu: LoadedAreaGpu,
    hero_skin: Option<SkinInstance>,
    hero_static: Option<GpuAppearance>,
    skin_templates: HashMap<i32, SkinTemplate>,
    weapon_apps: HashMap<i32, GpuAppearance>,
) {
    area_gpu.destroy(&renderer, gpu);
    if let Some(inst) = hero_skin {
        inst.destroy(gpu);
    }
    if let Some(ga) = hero_static {
        renderer.destroy_appearance(gpu, ga);
    }
    for tmpl in skin_templates.into_values() {
        tmpl.destroy(gpu);
    }
    for ga in weapon_apps.into_values() {
        renderer.destroy_appearance(gpu, ga);
    }
    renderer.destroy(gpu);
}

#[derive(Default, Clone, Copy)]
struct FrameTiming {
    skin_ms: f32,
    r3d_ms: f32,
    mm_ms: f32,
    hud_ms: f32,
    cmp_ms: f32,
}

#[allow(clippy::too_many_arguments)]
fn render_frame(
    renderer: &mut Renderer,
    gpu: &mut GfxDevice,
    ui_sprites: &HashMap<String, [f32; 4]>,
    world: &CombatWorld,
    qlog: &QuestLog,
    area_gpu: &mut LoadedAreaGpu,
    archetypes: &[PackedMonsterArchetype],
    boss_def: Option<&PackedBossDef>,
    town_npcs: &[PackedTownNpc],
    gizmos: &[PackedGizmo],
    area_lights: &[PackedAreaLight],
    area_weather: &[PackedAreaWeather],
    ui: &UiState,
    skin_templates: &HashMap<i32, SkinTemplate>,
    clips: &HashMap<(i32, i32), PackedAnimClip>,
    weapon_apps: &HashMap<i32, GpuAppearance>,
    hero_app_sno: i32,
    hero_weapon_sno: i32,
    hero_offhand_sno: i32,
    hero_anims: &[i32; ANIM_SLOT_COUNT],
    mut hero_skin: Option<&mut SkinInstance>,
    hero_static: Option<&GpuAppearance>,
    mm_rgba: &mut [u8],
    last_mm_tick: &mut u32,
    yaw_deg: f32,
    pitch_deg: f32,
    dist: f32,
    rw: u32,
    rh: u32,
    sw: u32,
    sh: u32,
    fps: f32,
    show_telemetry: bool,
    use_lightmap: bool,
    is_packed: bool,
    now_sec: f64,
    frame_idx: u32,
    force_skin: bool,
    compose_target: Option<RenderTargetId>,
    mut timing: Option<&mut FrameTiming>,
) -> Result<FrameStats, String> {
    let sh_off = world.shake_offset(now_sec);
    let target = if ui.panel == UiPanel::Title {
        [
            world.hero.pos[0],
            world.hero.pos[1],
            world.hero.pos[2] + 3.5,
        ]
    } else {
        [
            world.hero.pos[0] + sh_off[0],
            world.hero.pos[1] + sh_off[1],
            world.hero.pos[2] + 3.2,
        ]
    };
    let mut frame = make_frame(
        target,
        yaw_deg,
        pitch_deg,
        dist,
        rw as f32 / rh as f32,
        true,
        320.0,
    );
    if let Some(wt) = area_weather.iter().find(|w| w.area_id == world.area_id) {
        frame.sun_color = [wt.sun_color[0], wt.sun_color[1], wt.sun_color[2], 0.0];
        frame.hemi_sky = [wt.hemi_sky[0], wt.hemi_sky[1], wt.hemi_sky[2], 0.0];
        frame.hemi_ground = [wt.hemi_ground[0], wt.hemi_ground[1], wt.hemi_ground[2], 0.0];
        frame.fog_color = [
            wt.fog_color[0],
            wt.fog_color[1],
            wt.fog_color[2],
            wt.fog_start,
        ];
        frame.fog_params[0] = 1.0 / wt.fog_range.max(10.0);
    } else if world.area_outdoor {
        frame.sun_color = [0.76, 0.56, 0.40, 0.0];
        frame.hemi_sky = [0.34, 0.36, 0.46, 0.0];
        frame.hemi_ground = [0.16, 0.12, 0.09, 0.0];
        frame.fog_color = [0.14, 0.11, 0.10, 78.0];
        frame.fog_params[0] = 1.0 / 165.0;
    } else {
        frame.sun_color = [0.58, 0.62, 0.78, 0.0];
        frame.hemi_sky = [0.22, 0.28, 0.42, 0.0];
        frame.hemi_ground = [0.09, 0.08, 0.11, 0.0];
        frame.fog_color = [0.06, 0.07, 0.11, 70.0];
        frame.fog_params[0] = 1.0 / 145.0;
    }
    let mut pt_lights: Vec<([f32; 3], f32, [f32; 3])> = Vec::with_capacity(8);
    let h_col = world.hero.class.accent_rgba();
    if ui.panel == UiPanel::Title {
        // Dramatic Diablo III character-select showcase lighting: warm amber front-left torch
        // key + cool cathedral sapphire backlight rim + subtle class-colored pedestal underglow.
        frame.sun_color = [0.62, 0.48, 0.40, 0.0];
        frame.hemi_sky = [0.18, 0.25, 0.42, 0.0];
        frame.hemi_ground = [0.07, 0.06, 0.06, 0.0];
        let flick = 1.0 + (now_sec as f32 * 4.8).sin() * 0.07;
        pt_lights.push((
            [
                world.hero.pos[0] + 7.5,
                world.hero.pos[1] + 5.0,
                world.hero.pos[2] + 7.2,
            ],
            24.0,
            [1.18 * flick, 0.74 * flick, 0.36 * flick],
        ));
        pt_lights.push((
            [
                world.hero.pos[0] - 6.5,
                world.hero.pos[1] - 7.5,
                world.hero.pos[2] + 8.5,
            ],
            22.0,
            [0.32, 0.56, 1.15],
        ));
        pt_lights.push((
            [
                world.hero.pos[0] + 1.5,
                world.hero.pos[1] + 1.5,
                world.hero.pos[2] + 1.8,
            ],
            12.0,
            [h_col[0] * 0.62, h_col[1] * 0.62, h_col[2] * 0.62],
        ));
    } else {
        // Warm hero personal lantern light with subtle class tint
        pt_lights.push((
            [
                world.hero.pos[0],
                world.hero.pos[1],
                world.hero.pos[2] + 6.5,
            ],
            25.0,
            [
                0.68 + h_col[0] * 0.32,
                0.54 + h_col[1] * 0.28,
                0.40 + h_col[2] * 0.24,
            ],
        ));
    }
    let t_f = now_sec as f32;
    for (li, al) in area_lights
        .iter()
        .filter(|l| l.area_id == world.area_id)
        .enumerate()
    {
        if pt_lights.len() >= 6 {
            break;
        }
        let wave = (t_f * (5.5 + li as f32 * 1.7) + li as f32 * 2.1).sin();
        let inten = al.intensity * (1.0 + wave * al.flicker);
        pt_lights.push((
            al.pos,
            al.radius,
            [
                al.color[0] * inten,
                al.color[1] * inten,
                al.color[2] * inten,
            ],
        ));
    }
    // Dynamic combat flash lights from hazards, projectiles, or active boss
    for hz in world.hazards.iter().take(2) {
        if pt_lights.len() >= 8 {
            break;
        }
        pt_lights.push((
            [hz.pos[0], hz.pos[1], hz.pos[2] + 4.5],
            hz.radius * 1.4,
            [hz.color[0] * 1.25, hz.color[1] * 1.25, hz.color[2] * 1.25],
        ));
    }
    if pt_lights.len() < 8 {
        if let Some(p) = world.projectiles.first() {
            pt_lights.push((
                p.pos,
                16.0,
                [p.color[0] * 1.2, p.color[1] * 1.2, p.color[2] * 1.2],
            ));
        } else if let Some(b) = world.active_boss() {
            pt_lights.push((
                [b.pos[0], b.pos[1], b.pos[2] + 7.5],
                26.0,
                [1.1, 0.28, 0.20],
            ));
        }
    }
    frame.set_point_lights(&pt_lights[..pt_lights.len().min(4)]);
    let cull_r = if ui.panel == UiPanel::Title {
        dist * 1.25 + 14.0
    } else {
        dist * 1.32 + 16.0
    };
    let cull = CullSphere {
        center: target,
        radius: cull_r,
    };

    // Evaluate CPU skinning (Hero & Boss at 30 Hz 2-way stagger; NPCs & normal mobs
    // frustum-culled + 20 Hz 4-way stagger; finished dead corpses skipped).
    let t_skin0 = Instant::now();
    let skin_frustum = Frustum::from_view_proj_z01(&frame.view_proj);
    if let (Some(hs), Some(tmpl)) = (hero_skin.as_deref_mut(), skin_templates.get(&hero_app_sno)) {
        if let Some(clip) = pick_clip(clips, hero_app_sno, hero_anims, world.hero.state) {
            let ct = world.hero.state_time * world.hero.state.playback_speed()
                + if world.hero.state == AnimState::Idle {
                    0.35
                } else {
                    0.0
                };
            let hit_evt = hs.update_staggered_ex(
                gpu,
                tmpl,
                clip,
                ct,
                world.hero.state.is_looping(),
                now_sec,
                frame_idx,
                if world.hero.state != AnimState::Idle {
                    0
                } else {
                    1
                },
                1.0 / 30.0,
                force_skin,
            );
            if hit_evt {
                area_gpu.hero_anim_event = true;
            }
        }
    }

    let c2 = cull_r * cull_r;
    for (pi, inst) in area_gpu.npc_skins.iter_mut() {
        let p = &area_gpu.props[*pi];
        let dx = p.pos[0] - target[0];
        let dy = p.pos[1] - target[1];
        if !force_skin && dx * dx + dy * dy > c2 {
            continue;
        }
        if !force_skin
            && !skin_frustum.intersects_aabb(
                [p.pos[0] - 5.0, p.pos[1] - 5.0, p.pos[2] - 1.0],
                [p.pos[0] + 5.0, p.pos[1] + 5.0, p.pos[2] + 10.0],
            )
        {
            continue;
        }
        if let (Some(tmpl), Some(clip)) = (
            skin_templates.get(&p.app_sno),
            clips.get(&(p.app_sno, p.idle_anim_sno)),
        ) {
            inst.update_staggered_ex(
                gpu,
                tmpl,
                clip,
                now_sec as f32 + p.phase_offset,
                true,
                now_sec,
                frame_idx,
                3,
                1.0 / 18.0,
                force_skin,
            );
        }
    }

    for m in &world.monsters {
        // Stop re-skinning dead corpses once their death animation has settled on the ground.
        if !force_skin && !m.is_alive() && m.state_time > 1.6 {
            continue;
        }
        let dx = m.pos[0] - target[0];
        let dy = m.pos[1] - target[1];
        if !force_skin && !m.is_boss && dx * dx + dy * dy > c2 {
            continue;
        }
        let pad = if m.is_boss { 9.0 } else { 5.5 };
        if !force_skin
            && !skin_frustum.intersects_aabb(
                [m.pos[0] - pad, m.pos[1] - pad, m.pos[2] - 1.0],
                [m.pos[0] + pad, m.pos[1] + pad, m.pos[2] + pad * 2.0],
            )
        {
            continue;
        }
        let (app_sno, anims_arr) = if m.is_boss {
            let Some(bd) = boss_def else { continue };
            (bd.app_sno, &bd.anims)
        } else {
            let Some(arch) = archetypes.get(m.kind_idx) else {
                continue;
            };
            (arch.app_sno, &arch.anims)
        };
        if let (Some(inst), Some(tmpl)) = (
            area_gpu.monster_skins.get_mut(&m.id),
            skin_templates.get(&app_sno),
        ) {
            if let Some(clip) = pick_clip(clips, app_sno, anims_arr, m.state) {
                let speed = if m.state == AnimState::Attack1 || m.state == AnimState::Attack2 {
                    1.15
                } else {
                    1.0
                };
                let (slot_mask, interval) = if m.is_boss {
                    (1, 1.0 / 30.0)
                } else {
                    (3, 1.0 / 20.0)
                };
                inst.update_staggered_ex(
                    gpu,
                    tmpl,
                    clip,
                    m.state_time * speed,
                    m.state.is_looping(),
                    now_sec,
                    frame_idx,
                    slot_mask,
                    interval,
                    force_skin,
                );
            }
        }
    }

    if let Some(t) = timing.as_deref_mut() {
        t.skin_ms = t_skin0.elapsed().as_secs_f32() * 1000.0;
    }

    // Update minimap BEFORE building `draws` (which borrows `&area_gpu.tile_apps`),
    // skipping rasterization completely on Title screen or full-screen modal panels.
    let modal_blocks_hud = ui.is_open() && ui.panel != UiPanel::Dialogue;
    let t_mm0 = Instant::now();
    if ui.panel != UiPanel::Title && !modal_blocks_hud {
        let mm_tick = (now_sec * 5.0) as u32;
        if force_skin || *last_mm_tick != mm_tick {
            *last_mm_tick = mm_tick;
            update_minimap(renderer, gpu, world, area_gpu, yaw_deg, mm_rgba);
        }
    }
    if let Some(t) = timing.as_deref_mut() {
        t.mm_ms = t_mm0.elapsed().as_secs_f32() * 1000.0;
    }

    // Build draw calls
    let mut draws = Vec::with_capacity(
        area_gpu.tile_apps.len() + area_gpu.props.len() + world.monsters.len() * 2 + 2,
    );
    let mut shadows = Vec::with_capacity(area_gpu.props.len() / 2 + world.monsters.len() + 1);
    let mut fx_rings: Vec<([f32; 3], f32, [f32; 4])> = Vec::with_capacity(world.rings.len() + 4);

    if let Some(wp) = area_gpu.waypoint_pos {
        let pulse = (now_sec as f32 * 2.0).sin() * 0.5 + 0.5;
        fx_rings.push((
            wp,
            4.2 + pulse * 0.45,
            [0.42, 0.72, 0.88, 0.22 + pulse * 0.12],
        ));
    }

    for (ga, mat) in &area_gpu.tile_apps {
        draws.push(DrawCall {
            appearance: ga,
            model: *mat,
            tint: [1.0, 1.0, 1.0, 1.0],
            use_lightmap,
            lm_gain: 0.94,
        });
    }

    for (pi, p) in area_gpu.props.iter().enumerate() {
        if p.step_speaker
            .is_some_and(|i| !town_npcs.get(i).is_some_and(|n| npc_visible(n, qlog)))
        {
            continue;
        }
        if let Some(inst) = area_gpu.npc_skins.get(&pi) {
            draws.push(DrawCall {
                appearance: &inst.appearance,
                model: p.model,
                tint: [1.0, 1.0, 1.0, 1.0],
                use_lightmap: false,
                lm_gain: 1.0,
            });
            if p.has_shadow {
                shadows.push((p.pos, 2.2));
            }
        } else if let Some(ga) = area_gpu.prop_apps.get(&p.app_sno) {
            draws.push(DrawCall {
                appearance: ga,
                model: p.model,
                tint: [1.0, 1.0, 1.0, 1.0],
                use_lightmap: false,
                lm_gain: 1.0,
            });
            if p.has_shadow {
                shadows.push((p.pos, 2.2));
            }
        }
    }

    for ip in &world.interact_props {
        if ip.opened {
            continue;
        }
        if let Some(ga) = area_gpu.prop_apps.get(&ip.app_sno) {
            draws.push(DrawCall {
                appearance: ga,
                model: translation(ip.pos),
                tint: match ip.kind {
                    WorldPropKind::Chest { rare: true } => [1.35, 1.18, 0.72, 1.0],
                    WorldPropKind::Shrine(_) => [1.22, 1.26, 1.32, 1.0],
                    _ => [1.05, 1.02, 0.98, 1.0],
                },
                use_lightmap: false,
                lm_gain: 1.0,
            });
            shadows.push((ip.pos, ip.radius * 0.9));
        }
    }

    let shadow_sun = [frame.sun_dir[0], frame.sun_dir[1], frame.sun_dir[2]];
    for m in &world.monsters {
        let weapon_sno = if m.is_boss {
            boss_def.map_or(-1, |b| b.weapon_app_sno)
        } else {
            archetypes.get(m.kind_idx).map_or(-1, |a| a.weapon_app_sno)
        };
        let model = from_quat_pos_scale(rotation_z(m.yaw), m.pos, m.scale());
        let tint = if m.hit_flash > 0.0 {
            [1.65, 1.25, 1.15, 1.0]
        } else if !m.is_alive() {
            [0.62, 0.62, 0.68, 1.0]
        } else if m.freeze_timer > 0.0 {
            [0.55, 1.25, 1.85, 1.0]
        } else if m.stun_timer > 0.0 {
            [1.65, 1.48, 0.72, 1.0]
        } else if m.shield_timer > 0.0 {
            [1.85, 1.70, 0.85, 1.0]
        } else if m.is_elite {
            [1.30, 1.12, 0.62, 1.0]
        } else {
            [1.0, 1.0, 1.0, 1.0]
        };
        if let Some(inst) = area_gpu.monster_skins.get(&m.id) {
            draws.push(DrawCall {
                appearance: &inst.appearance,
                model,
                tint,
                use_lightmap: false,
                lm_gain: 1.0,
            });
            if weapon_sno > 0 {
                if let (Some(wlocal), Some(wgpu)) =
                    (inst.right_weapon_local, weapon_apps.get(&weapon_sno))
                {
                    let wmodel = mul_mat4(model, wlocal);
                    draws.push(DrawCall {
                        appearance: wgpu,
                        model: wmodel,
                        tint,
                        use_lightmap: false,
                        lm_gain: 1.0,
                    });
                }
            }
            if m.is_alive() {
                // Directional elongated contact shadow (2 tris vs 24K+ planar boss silhouette copy).
                shadows.push((m.pos, if m.is_boss { 2.45 } else { 2.1 } * m.scale()));
                if m.is_boss {
                    let pulse = (now_sec as f32 * 3.4).sin() * 0.5 + 0.5;
                    let col = if m.boss_phase >= 3 {
                        [1.0, 0.22, 0.16, 0.72 + pulse * 0.2]
                    } else if m.boss_phase == 2 {
                        [0.32, 0.92, 0.84, 0.65 + pulse * 0.2]
                    } else {
                        [1.0, 0.42, 0.20, 0.62 + pulse * 0.2]
                    };
                    fx_rings.push((m.pos, 5.2 + pulse * 0.5, col));
                    if let Some(tg) = m.boss_telegraph {
                        let frac = 1.0 - (tg.timer / tg.max_timer.max(0.01)).clamp(0.0, 1.0);
                        fx_rings.push((tg.pos, tg.radius, [1.0, 0.22, 0.18, 0.85]));
                        fx_rings.push((tg.pos, tg.radius * frac, [1.0, 0.88, 0.42, 0.72]));
                    }
                } else if m.is_elite {
                    let pulse = (now_sec as f32 * 3.0).sin() * 0.5 + 0.5;
                    fx_rings.push((
                        m.pos,
                        3.6 + pulse * 0.4,
                        [1.0, 0.78, 0.22, 0.45 + pulse * 0.18],
                    ));
                }
            }
        }
    }

    // Summons (reusing Skeleton archetype skinned with ethereal class tint)
    if let Some(s_arch) = archetypes.get(2).or_else(|| archetypes.first()) {
        if let Some(tmpl) = skin_templates.get(&s_arch.app_sno) {
            for s in &world.summons {
                if let Some(inst) = area_gpu.summon_skins.get_mut(&s.id) {
                    if let Some(clip) = pick_clip(clips, s_arch.app_sno, &s_arch.anims, s.state) {
                        inst.update_staggered(
                            gpu,
                            tmpl,
                            clip,
                            s.state_time * 1.15,
                            s.state.is_looping(),
                            now_sec,
                            frame_idx,
                            force_skin,
                        );
                    }
                }
            }
        }
        for s in &world.summons {
            let ac = s.owner_class.accent_rgba();
            let model = from_quat_pos_scale(rotation_z(s.yaw), s.pos, 0.88);
            if let Some(inst) = area_gpu.summon_skins.get(&s.id) {
                draws.push(DrawCall {
                    appearance: &inst.appearance,
                    model,
                    tint: [
                        0.55 + ac[0] * 0.95,
                        0.55 + ac[1] * 0.95,
                        0.55 + ac[2] * 0.95,
                        1.0,
                    ],
                    use_lightmap: false,
                    lm_gain: 1.0,
                });
            }
            shadows.push((s.pos, 1.7));
            fx_rings.push((s.pos, 2.5, [ac[0], ac[1], ac[2], 0.52]));
        }
    }

    let hero_yaw = if ui.panel == UiPanel::Title {
        // Face directly toward the character-select showcase camera (45°) with a heroic 3/4 turn.
        (45.0_f32 - 20.0).to_radians()
    } else {
        world.hero.yaw
    };
    let hero_pos = if world.hero.dodge_timer > 0.0 {
        let frac = 1.0
            - (world.hero.dodge_timer / opend3_sim::combat::HERO_DODGE_DURATION).clamp(0.0, 1.0);
        let hop = (frac * std::f32::consts::PI).sin() * 1.4;
        [
            world.hero.pos[0],
            world.hero.pos[1],
            world.hero.pos[2] + hop,
        ]
    } else {
        world.hero.pos
    };
    let hero_model = from_quat_pos_scale(rotation_z(hero_yaw), hero_pos, 1.0);
    let hero_tint = if world.hero.hit_flash > 0.0 {
        [2.6, 1.1, 1.0, 1.0]
    } else if !world.hero.is_alive() {
        [0.6, 0.55, 0.55, 1.0]
    } else {
        [1.0, 1.0, 1.0, 1.0]
    };
    let hero_sproj = shadow_projection_matrix(shadow_sun, world.hero.pos[2]);
    let hero_shadow_tint = [0.015, 0.012, 0.025, 0.16];
    if let Some(hs) = hero_skin.as_deref() {
        let dye_flag = if hs.submesh_colors.is_empty() {
            1.0
        } else {
            -1.0
        };
        draws.push(DrawCall {
            appearance: &hs.appearance,
            model: hero_model,
            tint: hero_tint,
            use_lightmap: false,
            lm_gain: dye_flag,
        });
        draws.push(DrawCall {
            appearance: &hs.appearance,
            model: mul_mat4(hero_sproj, hero_model),
            tint: hero_shadow_tint,
            use_lightmap: false,
            lm_gain: -2.0,
        });
        if hero_weapon_sno > 0 {
            if let (Some(wlocal), Some(wgpu)) =
                (hs.right_weapon_local, weapon_apps.get(&hero_weapon_sno))
            {
                let wmodel = mul_mat4(hero_model, wlocal);
                draws.push(DrawCall {
                    appearance: wgpu,
                    model: wmodel,
                    tint: hero_tint,
                    use_lightmap: false,
                    lm_gain: 1.0,
                });
                draws.push(DrawCall {
                    appearance: wgpu,
                    model: mul_mat4(hero_sproj, wmodel),
                    tint: [0.015, 0.012, 0.025, 0.22],
                    use_lightmap: false,
                    lm_gain: -2.0,
                });
            }
        }
        if hero_offhand_sno > 0 {
            if let (Some(olocal), Some(ogpu)) =
                (hs.left_weapon_local, weapon_apps.get(&hero_offhand_sno))
            {
                let omodel = mul_mat4(hero_model, olocal);
                draws.push(DrawCall {
                    appearance: ogpu,
                    model: omodel,
                    tint: hero_tint,
                    use_lightmap: false,
                    lm_gain: 1.0,
                });
                draws.push(DrawCall {
                    appearance: ogpu,
                    model: mul_mat4(hero_sproj, omodel),
                    tint: [0.015, 0.012, 0.025, 0.20],
                    use_lightmap: false,
                    lm_gain: -2.0,
                });
            }
        }
    } else if let Some(hstat) = hero_static {
        draws.push(DrawCall {
            appearance: hstat,
            model: hero_model,
            tint: hero_tint,
            use_lightmap: false,
            lm_gain: 1.0,
        });
        draws.push(DrawCall {
            appearance: hstat,
            model: mul_mat4(hero_sproj, hero_model),
            tint: hero_shadow_tint,
            use_lightmap: false,
            lm_gain: -2.0,
        });
    }
    shadows.push((world.hero.pos, 1.85));

    for r in &world.rings {
        let t = (r.age / r.max_age.max(1e-4)).clamp(0.0, 1.0);
        let rad = r.start_r + (r.end_r - r.start_r) * t;
        let alpha = r.color[3] * (1.0 - t);
        fx_rings.push((r.pos, rad, [r.color[0], r.color[1], r.color[2], alpha]));
    }

    let mut fx_beams = Vec::new();
    let mut fx_orbs = Vec::new();
    let pulse = (now_sec as f32 * 3.6).sin() * 0.5 + 0.5;
    // 3D additive torch flame cores + warm atmospheric halos at each area light source.
    for (li, al) in area_lights
        .iter()
        .filter(|l| l.area_id == world.area_id)
        .enumerate()
    {
        if al.flicker < 0.08 && al.intensity < 0.7 {
            continue;
        }
        let wave = (t_f * (6.2 + li as f32 * 1.9) + li as f32 * 2.3).sin();
        let f = 1.0 + wave * al.flicker.max(0.08);
        // Outer warm halo
        fx_orbs.push(FxOrb {
            pos: al.pos,
            radius: (3.2 * f).clamp(2.2, 4.6),
            color: [al.color[0], al.color[1] * 0.78, al.color[2] * 0.45, 0.36],
        });
        // Bright flickering flame core
        fx_orbs.push(FxOrb {
            pos: [al.pos[0], al.pos[1], al.pos[2] + 0.35 + wave * 0.14],
            radius: (1.35 * f).clamp(0.95, 1.95),
            color: [
                (al.color[0] * 1.25).min(1.0),
                (al.color[1] * 1.15).min(1.0),
                (al.color[2] * 0.90 + 0.15).min(1.0),
                0.78,
            ],
        });
    }
    if world.hero.buff_timer > 0.0 || world.hero.shield_hp > 0.0 {
        let ac = world.hero.class.accent_rgba();
        fx_rings.push((
            world.hero.pos,
            4.2 + pulse * 0.5,
            [ac[0], ac[1], ac[2], 0.65],
        ));
    }
    for p in &world.projectiles {
        fx_orbs.push(FxOrb {
            pos: p.pos,
            radius: p.radius * (0.95 + pulse * 0.15),
            color: [p.color[0], p.color[1], p.color[2], 0.96],
        });
        fx_orbs.push(FxOrb {
            pos: [
                p.pos[0] - p.dir[0] * 2.2,
                p.pos[1] - p.dir[1] * 2.2,
                p.pos[2],
            ],
            radius: p.radius * 0.55,
            color: [p.color[0], p.color[1], p.color[2], 0.52],
        });
    }
    for p in &world.enemy_projectiles {
        fx_orbs.push(FxOrb {
            pos: p.pos,
            radius: p.radius * (1.0 + pulse * 0.18),
            color: [p.color[0], p.color[1], p.color[2], 0.98],
        });
    }
    for ip in &world.interact_props {
        if ip.opened {
            continue;
        }
        match ip.kind {
            WorldPropKind::Chest { rare } => {
                let c = if rare {
                    [1.0, 0.84, 0.24, 0.72 + pulse * 0.20]
                } else {
                    [0.88, 0.72, 0.36, 0.56 + pulse * 0.16]
                };
                fx_rings.push((ip.pos, 3.2 + pulse * 0.35, c));
                if rare {
                    fx_beams.push(FxBeam {
                        pos: ip.pos,
                        radius: 1.4,
                        height: 14.0,
                        color: [1.0, 0.84, 0.26, 0.45],
                    });
                }
            }
            WorldPropKind::Shrine(sk) => {
                let c = sk.color_rgba();
                fx_rings.push((ip.pos, 4.0 + pulse * 0.45, c));
                fx_beams.push(FxBeam {
                    pos: ip.pos,
                    radius: 1.5,
                    height: 19.0,
                    color: [c[0], c[1], c[2], 0.48],
                });
            }
            WorldPropKind::Destructible { .. } => {}
        }
    }
    for hz in &world.hazards {
        let c = hz.color;
        if hz.age < hz.delay {
            let frac = (hz.age / hz.delay.max(0.01)).clamp(0.0, 1.0);
            fx_rings.push((hz.pos, hz.radius, [c[0], c[1], c[2], 0.72]));
            fx_rings.push((hz.pos, hz.radius * frac, [1.0, 0.95, 0.85, 0.65]));
            // Falling meteor/orb visual during telegraph delay
            if !hz.from_enemy && hz.delay >= 0.3 {
                fx_orbs.push(FxOrb {
                    pos: [hz.pos[0], hz.pos[1], hz.pos[2] + (1.0 - frac) * 32.0 + 2.0],
                    radius: 3.4,
                    color: [c[0], c[1], c[2], 0.98],
                });
            }
        } else {
            fx_rings.push((
                hz.pos,
                hz.radius * (0.92 + pulse * 0.08),
                [c[0], c[1], c[2], 0.48 + pulse * 0.18],
            ));
            fx_orbs.push(FxOrb {
                pos: [hz.pos[0], hz.pos[1], hz.pos[2] + 1.4],
                radius: hz.radius * 0.24,
                color: [c[0], c[1], c[2], 0.62],
            });
        }
    }
    for npc in town_npcs {
        if npc.area_id == world.area_id && npc_visible(npc, qlog) {
            let col = if npc.role == npc_role::BLACKSMITH {
                [1.0, 0.72, 0.25, 0.42 + pulse * 0.16]
            } else if npc.role == npc_role::QUEST_GIVER {
                [1.0, 0.88, 0.32, 0.56 + pulse * 0.20]
            } else {
                [0.35, 0.90, 0.58, 0.42 + pulse * 0.16]
            };
            fx_rings.push((npc.pos, 3.8 + pulse * 0.35, col));
        }
    }
    for gz in gizmos {
        if gz.area_id == world.area_id
            && (qlog.wants_gizmo(&gz.id) || qlog.wants_destruction(&gz.area_id, &gz.id))
        {
            fx_rings.push((gz.pos, 4.4 + pulse * 0.5, [1.0, 0.88, 0.32, 0.68]));
            fx_beams.push(FxBeam {
                pos: gz.pos,
                radius: 1.6,
                height: 22.0,
                color: [1.0, 0.88, 0.42, 0.55],
            });
        }
    }
    for pt in &area_gpu.portals {
        let col = match pt.kind {
            portal_kind::DOOR => [0.92, 0.76, 0.42, 0.36],
            portal_kind::STAIRS_DOWN => [0.72, 0.48, 0.92, 0.38],
            portal_kind::STAIRS_UP => [0.46, 0.82, 0.72, 0.36],
            _ => [0.40, 0.72, 0.90, 0.34],
        };
        fx_rings.push((pt.pos, 3.6 + pulse * 0.35, col));
        fx_beams.push(FxBeam {
            pos: pt.pos,
            radius: 1.3 + pulse * 0.18,
            height: 11.0,
            color: [col[0], col[1], col[2], col[3] * 0.45],
        });
    }
    for d in &world.drops {
        match &d.kind {
            DropKind::Gold(_) => {
                fx_orbs.push(FxOrb {
                    pos: [d.pos[0], d.pos[1], d.pos[2] + 1.1 + pulse * 0.25],
                    radius: 1.35,
                    color: [1.0, 0.84, 0.24, 0.88],
                });
                fx_rings.push((d.pos, 1.5, [1.0, 0.82, 0.20, 0.45]));
            }
            DropKind::HealthGlobe(_) => {
                fx_orbs.push(FxOrb {
                    pos: [d.pos[0], d.pos[1], d.pos[2] + 1.9 + pulse * 0.35],
                    radius: 2.1,
                    color: [1.0, 0.18, 0.22, 0.95],
                });
                fx_rings.push((d.pos, 2.2 + pulse * 0.25, [1.0, 0.18, 0.22, 0.65]));
            }
            DropKind::Item(it) => {
                let c = it.rarity.color_rgba();
                let bh = it.rarity.beam_height();
                if bh > 0.1 {
                    let br = if it.rarity >= ItemRarity::Set {
                        2.2
                    } else {
                        1.4
                    };
                    fx_beams.push(FxBeam {
                        pos: d.pos,
                        radius: br + pulse * 0.2,
                        height: bh,
                        color: [c[0], c[1], c[2], 0.82],
                    });
                }
                fx_orbs.push(FxOrb {
                    pos: [d.pos[0], d.pos[1], d.pos[2] + 1.2],
                    radius: 1.6,
                    color: [c[0], c[1], c[2], 0.9],
                });
                fx_rings.push((d.pos, 2.2 + pulse * 0.3, [c[0], c[1], c[2], 0.68]));
            }
        }
    }

    let decal_list: Vec<([f32; 3], f32, [f32; 4])> = world
        .decals
        .iter()
        .map(|d| {
            let fade = (1.0 - (d.age / d.max_age).clamp(0.0, 1.0)).powf(0.6);
            (
                d.pos,
                d.radius,
                [d.color[0], d.color[1], d.color[2], d.color[3] * fade],
            )
        })
        .collect();
    renderer.set_decals(decal_list);

    // Build HUD before rendering so when `rw == sw && rh == sh` we merge 3D + HUD into
    // ONE single Mali-G31 swapchain pass (zero offscreen FBO copy, zero blit pass).
    let t_hud0 = Instant::now();
    let ui_scale: f32 = if sh <= 480 { 0.95 } else { 1.25 };
    if ui.panel == UiPanel::Title || modal_blocks_hud {
        renderer.hud.begin();
        renderer.hud.clear_minimap();
        draw_modal_panel(
            &mut renderer.hud,
            ui_sprites,
            ui,
            world,
            qlog,
            sw as f32,
            sh as f32,
            ui_scale,
        );
    } else {
        build_hud(
            renderer,
            ui_sprites,
            world,
            qlog,
            &area_gpu.area_title,
            archetypes,
            &frame.view_proj,
            sw,
            sh,
            fps,
            area_gpu.last_stats,
            show_telemetry,
            is_packed,
            true,
        );
        draw_world_overlays(
            &mut renderer.hud,
            ui_sprites,
            world,
            qlog,
            town_npcs,
            gizmos,
            &area_gpu.portals,
            &frame.view_proj,
            sw as f32,
            sh as f32,
            ui_scale,
            now_sec,
            false,
        );
        draw_modal_panel(
            &mut renderer.hud,
            ui_sprites,
            ui,
            world,
            qlog,
            sw as f32,
            sh as f32,
            ui_scale,
        );
    }
    if let Some(t) = timing.as_deref_mut() {
        t.hud_ms = t_hud0.elapsed().as_secs_f32() * 1000.0;
    }

    let (rt, stats) = {
        let t_r3d0 = Instant::now();
        let res = renderer.render_to_offscreen_fx_ex(
            gpu,
            rw,
            rh,
            area_gpu.clear_rgba,
            &frame,
            &draws,
            &shadows,
            &fx_rings,
            &fx_beams,
            &fx_orbs,
            Some(cull),
        )?;
        if let Some(t) = timing.as_deref_mut() {
            t.r3d_ms = t_r3d0.elapsed().as_secs_f32() * 1000.0;
        }
        res
    };
    let t_cmp0 = Instant::now();
    renderer.compose(gpu, rt, compose_target, sw, sh, true);
    if let Some(t) = timing {
        t.cmp_ms = t_cmp0.elapsed().as_secs_f32() * 1000.0;
    }
    area_gpu.last_stats = stats;
    Ok(stats)
}

fn update_minimap(
    renderer: &mut Renderer,
    gpu: &mut GfxDevice,
    world: &CombatWorld,
    area_gpu: &mut LoadedAreaGpu,
    yaw_deg: f32,
    buf: &mut [u8],
) {
    let yr = yaw_deg.to_radians();
    let fwd = (-yr.cos(), -yr.sin());
    let right = (-yr.sin(), yr.cos());
    let half = (MINIMAP_SIZE / 2) as f32;
    let step = NAV_CELL_SIZE * 1.15;
    let hpos = world.hero.pos;

    let base_key = (
        [
            (hpos[0] / 2.5).floor() as i32,
            (hpos[1] / 2.5).floor() as i32,
        ],
        (yaw_deg / 3.0).round() as i32,
        area_gpu.explored.len(),
    );
    if area_gpu.mm_base_rgba.len() != buf.len() || area_gpu.mm_base_key != base_key {
        area_gpu.mm_base_rgba.resize(buf.len(), 0);
        area_gpu.mm_base_key = base_key;
        let base = &mut area_gpu.mm_base_rgba;
        // Build compact walkability/seen grid so we can draw crisp Diablo III wall outlines
        // with smooth radial circular feathering instead of a solid grey square slab.
        let mut walk_grid = [0u8; MINIMAP_SIZE * MINIMAP_SIZE]; // 0=unseen, 1=blocked, 2=walkable-dim, 3=walkable-lit
        for py in 0..MINIMAP_SIZE {
            let dy = (half - (py as f32 + 0.5)) * step;
            let ry_n = (py as f32 + 0.5 - half) / half;
            for px in 0..MINIMAP_SIZE {
                let rx_n = (px as f32 + 0.5 - half) / half;
                if rx_n * rx_n + ry_n * ry_n > 0.98 * 0.98 {
                    continue;
                }
                let dx = ((px as f32 + 0.5) - half) * step;
                let wx = hpos[0] + right.0 * dx + fwd.0 * dy;
                let wy = hpos[1] + right.1 * dx + fwd.1 * dy;
                let fog_key = ((wx / 5.0).floor() as i32, (wy / 5.0).floor() as i32);
                let in_sight = (wx - hpos[0]).powi(2) + (wy - hpos[1]).powi(2) <= 62.0 * 62.0;
                let seen = world.is_town || in_sight || area_gpu.explored.contains(&fog_key);
                if !seen {
                    continue;
                }
                walk_grid[py * MINIMAP_SIZE + px] = if let Some(sq) = world.nav.sample(wx, wy) {
                    if sq.is_walkable() {
                        if in_sight || world.is_town {
                            3
                        } else {
                            2
                        }
                    } else {
                        1
                    }
                } else {
                    1
                };
            }
        }
        for py in 0..MINIMAP_SIZE {
            let ry_n = (py as f32 + 0.5 - half) / half;
            for px in 0..MINIMAP_SIZE {
                let rx_n = (px as f32 + 0.5 - half) / half;
                let rad = (rx_n * rx_n + ry_n * ry_n).sqrt();
                let i = (py * MINIMAP_SIZE + px) * 4;
                if rad >= 0.96 {
                    base[i..i + 4].copy_from_slice(&[0, 0, 0, 0]);
                    continue;
                }
                let feather = ((0.96 - rad) / 0.16).clamp(0.0, 1.0);
                let cell = walk_grid[py * MINIMAP_SIZE + px];
                let mut is_edge = false;
                if cell >= 2 {
                    for (ox, oy) in [(-1i32, 0i32), (1, 0), (0, -1), (0, 1)] {
                        let nx = px as i32 + ox;
                        let ny = py as i32 + oy;
                        if nx >= 0
                            && ny >= 0
                            && (nx as usize) < MINIMAP_SIZE
                            && (ny as usize) < MINIMAP_SIZE
                            && walk_grid[ny as usize * MINIMAP_SIZE + nx as usize] < 2
                        {
                            is_edge = true;
                            break;
                        }
                    }
                }
                let mut col: [u8; 4] = match (cell, is_edge) {
                    (3, true) => [216, 192, 138, 224],
                    (2, true) => [142, 126, 94, 178],
                    (3, false) => [92, 80, 64, 108],
                    (2, false) => [54, 48, 38, 86],
                    (1, _) => [12, 11, 14, 120],
                    _ => [8, 8, 12, 92],
                };
                col[3] = (col[3] as f32 * feather).round() as u8;
                base[i..i + 4].copy_from_slice(&col);
            }
        }
    }
    buf.copy_from_slice(&area_gpu.mm_base_rgba);

    let mut plot = |wx: f32, wy: f32, r: i32, col: [u8; 4]| {
        let rx = wx - hpos[0];
        let ry = wy - hpos[1];
        let px = (half + (rx * right.0 + ry * right.1) / step).round() as i32;
        let py = (half - (rx * fwd.0 + ry * fwd.1) / step).round() as i32;
        let rdx = (px as f32 - half) / half;
        let rdy = (py as f32 - half) / half;
        if rdx * rdx + rdy * rdy > 0.86 * 0.86 {
            return;
        }
        for oy in -r..=r {
            for ox in -r..=r {
                if r > 0 && ox * ox + oy * oy > r * r + 1 {
                    continue;
                }
                let x = px + ox;
                let y = py + oy;
                if x >= 0 && y >= 0 && (x as usize) < MINIMAP_SIZE && (y as usize) < MINIMAP_SIZE {
                    let i = (y as usize * MINIMAP_SIZE + x as usize) * 4;
                    buf[i..i + 4].copy_from_slice(&col);
                }
            }
        }
    };

    for &pi in area_gpu.npc_skins.keys() {
        let p = area_gpu.props[pi].pos;
        plot(p[0], p[1], 1, [90, 210, 240, 235]);
    }
    for pt in &area_gpu.portals {
        let fog_key = (
            (pt.pos[0] / 5.0).floor() as i32,
            (pt.pos[1] / 5.0).floor() as i32,
        );
        if world.is_town || area_gpu.explored.contains(&fog_key) {
            plot(pt.pos[0], pt.pos[1], 1, [110, 215, 255, 245]);
        }
    }
    for ip in &world.interact_props {
        if ip.opened || matches!(ip.kind, WorldPropKind::Destructible { .. }) {
            continue;
        }
        let fog_key = (
            (ip.pos[0] / 5.0).floor() as i32,
            (ip.pos[1] / 5.0).floor() as i32,
        );
        if area_gpu.explored.contains(&fog_key) {
            let col = match ip.kind {
                WorldPropKind::Chest { rare: true } => [255, 224, 68, 255],
                WorldPropKind::Chest { rare: false } => [216, 178, 86, 235],
                WorldPropKind::Shrine(_) => [92, 242, 168, 255],
                WorldPropKind::Destructible { .. } => continue,
            };
            plot(ip.pos[0], ip.pos[1], 1, col);
        }
    }
    for m in &world.monsters {
        if !m.is_alive() {
            continue;
        }
        let d2 = (m.pos[0] - hpos[0]).powi(2) + (m.pos[1] - hpos[1]).powi(2);
        if !m.is_boss && d2 > 68.0 * 68.0 {
            continue;
        }
        if m.is_boss {
            plot(m.pos[0], m.pos[1], 2, [255, 86, 210, 255]);
        } else if m.is_elite {
            plot(m.pos[0], m.pos[1], 1, [255, 200, 52, 255]);
        } else {
            plot(m.pos[0], m.pos[1], 1, [235, 58, 52, 255]);
        }
    }
    plot(hpos[0], hpos[1], 1, [255, 238, 120, 255]);
    renderer.hud.update_minimap(gpu, buf);
}

#[allow(clippy::too_many_arguments)]
fn build_hud(
    renderer: &mut Renderer,
    ui_sprites: &HashMap<String, [f32; 4]>,
    world: &CombatWorld,
    qlog: &QuestLog,
    area_title: &str,
    archetypes: &[PackedMonsterArchetype],
    vp: &Mat4,
    sw: u32,
    sh: u32,
    fps: f32,
    stats: FrameStats,
    show_telemetry: bool,
    _is_packed: bool,
    show_minimap: bool,
) {
    let hud = &mut renderer.hud;
    hud.begin();
    let scale: f32 = if sh <= 480 { 0.95 } else { 1.25 };
    let pad = (9.0 * scale).round();
    let lh = hud.text_height(scale);
    let swf = sw as f32;
    let shf = sh as f32;

    // 1. World-space mini monster HP bars (damaged monsters & elites)
    let top_bar_guard = pad + 42.0 * scale;
    for m in &world.monsters {
        if !m.is_alive() {
            continue;
        }
        if world.target_monster_id == Some(m.id) && !m.is_elite {
            continue;
        }
        if !m.is_elite && m.hp >= m.max_hp - 0.5 {
            continue;
        }
        let head = [m.pos[0], m.pos[1], m.pos[2] + 9.2 * m.scale()];
        if let Some([sx, sy]) = project_to_screen(vp, head, sw, sh) {
            if sx < -40.0 || sx > swf + 40.0 || sy < top_bar_guard || sy > shf - 90.0 * scale {
                continue;
            }
            let bw = (if m.is_elite { 48.0 } else { 36.0 }) * scale;
            let bh = (5.0 * scale).round().max(4.0);
            let bx = sx - bw * 0.5;
            let by = sy - bh;
            let frac = (m.hp / m.max_hp.max(1.0)).clamp(0.0, 1.0);
            hud.rect(bx - 1.0, by - 1.0, bw + 2.0, bh + 2.0, [10, 10, 12, 200]);
            let col = if m.is_elite {
                [235, 165, 36, 240]
            } else {
                [205, 38, 38, 240]
            };
            hud.rect(bx, by, bw * frac, bh, col);
        }
    }

    // 2. Dynamic ballistic floating damage / crit / elemental / heal / level-up numbers
    for p in &world.popups {
        if let Some([sx, sy]) = project_to_screen(vp, p.pos, sw, sh) {
            let t = (p.age / p.max_age.max(1e-4)).clamp(0.0, 1.0);
            let alpha = ((1.0 - t * t) * 255.0).clamp(0.0, 255.0) as u8;
            let punch = if p.age < 0.14 {
                1.0 + (1.0 - p.age / 0.14) * 0.42
            } else {
                1.0
            };
            let (text, pscale, col) = match p.kind {
                PopupKind::Normal => {
                    let mut c = p.color.unwrap_or([248, 242, 224, alpha]);
                    c[3] = alpha;
                    (
                        format!("{}", p.value),
                        scale * (0.94 + (punch - 1.0) * 0.45),
                        c,
                    )
                }
                PopupKind::Crit => (
                    format!("{}!", p.value),
                    scale * 1.24 * punch,
                    [255, 214, 52, alpha],
                ),
                PopupKind::HeroHit => (
                    format!("-{}", p.value),
                    scale * 1.04 * (0.92 + punch * 0.18),
                    [255, 70, 66, alpha],
                ),
                PopupKind::Heal => (format!("+{}", p.value), scale * 1.12, [86, 238, 118, alpha]),
                PopupKind::LevelUp => (
                    format!("升级 Lv.{}!", p.value),
                    scale * 1.45,
                    [255, 232, 92, alpha],
                ),
                PopupKind::Gold => (
                    format!("+{}G", p.value),
                    scale * 0.94,
                    [255, 218, 72, alpha],
                ),
            };
            let tw = hud.measure_text(&text, pscale);
            let tx = sx - tw * 0.5;
            let out_col = [8, 6, 8, alpha];
            let off = if p.kind == PopupKind::Crit { 1.4 } else { 1.0 };
            hud.text(tx - off, sy, pscale, &text, out_col);
            hud.text(tx + off, sy, pscale, &text, out_col);
            hud.text(tx, sy - off, pscale, &text, out_col);
            hud.text(tx, sy + off, pscale, &text, out_col);
            hud.text(tx, sy, pscale, &text, col);
        }
    }

    // 3. Optional top-left debug telemetry (hidden by default; toggleable via H / --telemetry)
    if show_telemetry {
        let line1 = if world.is_town {
            format!(
                "Lv.{} {} | 击杀 {} | {}G",
                world.hero.level,
                world.hero.class.name_zh(),
                world.hero.kills,
                world.hero.inventory.gold
            )
        } else {
            format!(
                "Lv.{} {} | 第{}波 | 剩余 {} | {}G",
                world.hero.level,
                world.hero.class.name_zh(),
                world.wave,
                world.alive_monsters(),
                world.hero.inventory.gold
            )
        };
        let vram_mb = stats.vram_tex_bytes as f64 / 1_048_576.0;
        let line2 = if stats.etc2_vram_bytes > 0 && !stats.native_etc2 {
            format!(
                "FPS {:3.0} | D {} | {}k | P {} | ETC2 {:.0}M",
                fps,
                stats.draws,
                stats.triangles / 1000,
                stats.particles,
                stats.etc2_vram_bytes as f64 / 1_048_576.0
            )
        } else {
            format!(
                "FPS {:3.0} | D {} | {}k | P {} | {:.0}M",
                fps,
                stats.draws,
                stats.triangles / 1000,
                stats.particles,
                vram_mb
            )
        };
        let lw = hud
            .measure_text(&line1, scale * 0.86)
            .max(hud.measure_text(&line2, scale * 0.78))
            + pad * 1.6;
        let bh = lh * 1.75 + pad;
        hud.rect(pad, pad, lw, bh, [10, 12, 16, 165]);
        hud.rect_outline(pad, pad, lw, bh, 1.0, [138, 112, 68, 175]);
        hud.text(
            pad * 1.6,
            pad * 1.3,
            scale * 0.86,
            &line1,
            [242, 224, 176, 250],
        );
        hud.text(
            pad * 1.6,
            pad * 1.3 + lh * 0.90,
            scale * 0.78,
            &line2,
            [185, 180, 166, 230],
        );
    }

    // 4. Top-center borderless Switch area title (e.g. "大教堂一层" / "新崔斯特姆")
    let title_sc = scale * 1.02;
    let atw = hud.measure_text(area_title, title_sc);
    let atx = (swf - atw) * 0.5;
    hud.text(atx + 1.5, pad + 1.5, title_sc, area_title, [6, 5, 8, 225]);
    hud.text(atx, pad, title_sc, area_title, [246, 240, 226, 248]);

    // 5. Below top-center area title: Death banner OR Boss HP bar OR Target HP bar
    let top_sub_y = pad + lh * 1.15 + 2.0;
    let active_boss = world.active_boss();
    let target_m = world
        .target_monster_id
        .and_then(|id| world.monsters.iter().find(|m| m.id == id && m.is_alive()));
    if !world.hero.is_alive() {
        draw_banner(
            hud,
            swf,
            top_sub_y,
            scale,
            "你已阵亡 — 按 R / Start 复活",
            [255, 110, 100, 255],
            [185, 42, 42, 225],
        );
    } else if let Some(b) = active_boss {
        let bname = b.boss_name.as_deref().unwrap_or("骷髅王");
        let title = format!("{bname} · 阶段 {}/3", b.boss_phase);
        let frac = (b.hp / b.max_hp.max(1.0)).clamp(0.0, 1.0);
        let fw = if sw <= 660 {
            (238.0 * scale).min(swf * 0.44)
        } else {
            (304.0 * scale).min(swf * 0.48)
        };
        let fh = (fw * 62.0 / 256.0).round();
        let fx = (swf - fw) * 0.5;
        let fy = top_sub_y + lh * 0.72;
        let tw = hud.measure_text(&title, scale * 0.88);
        hud.text(
            (swf - tw) * 0.5 + 1.2,
            top_sub_y + 1.2,
            scale * 0.88,
            &title,
            [6, 4, 6, 235],
        );
        hud.text(
            (swf - tw) * 0.5,
            top_sub_y,
            scale * 0.88,
            &title,
            [255, 206, 118, 255],
        );
        let bar_tint = if b.boss_phase >= 3 {
            [255, 90, 72, 255]
        } else if b.boss_phase == 2 {
            [240, 116, 210, 255]
        } else {
            [255, 255, 255, 255]
        };
        if let Some(&frame_uv) = ui_sprites.get("menu:boss_frame") {
            let bx = fx + fw * 0.095;
            let bw = fw * 0.81;
            let by = fy + fh * 0.21;
            let bh = fh * 0.24;
            hud.menu_sprite(fx, fy, fw, fh, frame_uv, [255, 255, 255, 255]);
            hud.rect(bx, by, bw, bh, [22, 7, 9, 220]);
            if let Some(&fill_uv) = ui_sprites.get("menu:boss_fill") {
                hud.menu_sprite_clipped_left(bx, by, bw, bh, fill_uv, frac, bar_tint);
            } else {
                hud.rect(bx, by, bw * frac, bh, [206, 28, 34, 250]);
            }
            hud.rect(bx + bw * 0.30, by, 1.5, bh, [255, 224, 140, 210]);
            hud.rect(bx + bw * 0.65, by, 1.5, bh, [255, 224, 140, 210]);
            let hp_txt = format!("{:.0} / {:.0}", b.hp, b.max_hp);
            let hsc = scale * 0.62;
            let hw = hud.measure_text(&hp_txt, hsc);
            let hh = hud.text_height(hsc);
            let hty = by + (bh - hh) * 0.5 - 0.5;
            hud.text(
                (swf - hw) * 0.5 + 1.0,
                hty + 1.0,
                hsc,
                &hp_txt,
                [8, 4, 6, 240],
            );
            hud.text((swf - hw) * 0.5, hty, hsc, &hp_txt, [255, 248, 242, 252]);
        } else {
            let bw = fw * 0.84;
            let bh = (13.0 * scale).round();
            let bx = (swf - bw) * 0.5;
            let by = top_sub_y + lh * 0.95 + 3.0;
            hud.rect(bx - 4.0, by - 3.0, bw + 8.0, bh + 6.0, [14, 9, 11, 215]);
            hud.rect_outline(
                bx - 4.0,
                by - 3.0,
                bw + 8.0,
                bh + 6.0,
                1.5,
                [232, 174, 70, 235],
            );
            hud.rect(bx, by, bw * frac, bh, [206, 28, 34, 250]);
        }
    } else if let Some(m) = target_m {
        let base_name = archetypes
            .get(m.kind_idx)
            .map(|a| a.name.as_str())
            .unwrap_or("敌人");
        let is_goblin = m.behavior == MonsterBehavior::Goblin;
        let title = if is_goblin {
            if m.goblin_alerted {
                format!(
                    "★ 盗宝地精 ★（逃离 {:.1}s）",
                    m.goblin_escape_timer.max(0.0)
                )
            } else {
                "★ 盗宝地精 ★".to_string()
            }
        } else if m.is_elite {
            format!("精英 · {base_name}")
        } else {
            base_name.to_string()
        };
        let frac = (m.hp / m.max_hp.max(1.0)).clamp(0.0, 1.0);
        let tw = hud.measure_text(&title, scale * 0.82);
        let affix_line = if is_goblin {
            "携带传奇宝藏 · 逃跑中".to_string()
        } else if m.is_elite && !m.affixes.is_empty() {
            m.affixes
                .iter()
                .map(|a| a.name_zh())
                .collect::<Vec<_>>()
                .join(" · ")
        } else {
            String::new()
        };
        hud.text(
            (swf - tw) * 0.5 + 1.0,
            top_sub_y + 1.0,
            scale * 0.82,
            &title,
            [6, 6, 8, 225],
        );
        hud.text(
            (swf - tw) * 0.5,
            top_sub_y,
            scale * 0.82,
            &title,
            if is_goblin {
                [255, 204, 64, 255]
            } else if m.is_elite {
                [255, 218, 96, 255]
            } else {
                [242, 228, 210, 255]
            },
        );
        let after_y = if m.is_elite {
            if let Some(&frame_uv) = ui_sprites.get("menu:boss_frame") {
                let fw = (204.0 * scale).min(swf * 0.38);
                let fh = (fw * 62.0 / 256.0).round();
                let fx = (swf - fw) * 0.5;
                let fy = top_sub_y + lh * 0.65;
                let bx = fx + fw * 0.095;
                let bw = fw * 0.81;
                let by = fy + fh * 0.21;
                let bh = fh * 0.24;
                hud.menu_sprite(fx, fy, fw, fh, frame_uv, [255, 238, 196, 255]);
                hud.rect(bx, by, bw, bh, [24, 12, 8, 220]);
                if let Some(&fill_uv) = ui_sprites.get("menu:boss_fill") {
                    hud.menu_sprite_clipped_left(
                        bx,
                        by,
                        bw,
                        bh,
                        fill_uv,
                        frac,
                        [255, 206, 88, 255],
                    );
                } else {
                    hud.rect(bx, by, bw * frac, bh, [224, 148, 28, 245]);
                }
                fy + fh - 3.0 * scale
            } else {
                let bw = (176.0 * scale).min(swf * 0.34);
                let bh = (9.5 * scale).round();
                let bx = (swf - bw) * 0.5;
                let by = top_sub_y + lh * 0.88 + 2.0;
                hud.rect(bx - 1.0, by - 1.0, bw + 2.0, bh + 2.0, [14, 10, 12, 225]);
                hud.rect(bx, by, bw * frac, bh, [224, 148, 28, 245]);
                by + bh + 2.0
            }
        } else if let Some(&base_uv) = ui_sprites.get("menu:enemy_bar_base") {
            let fw = (168.0 * scale).min(swf * 0.32);
            let fh = (fw * 26.0 / 168.0).round().max(12.0);
            let fx = (swf - fw) * 0.5;
            let fy = top_sub_y + lh * 0.85 + 1.0;
            hud.menu_sprite(fx, fy, fw, fh, base_uv, [255, 255, 255, 245]);
            let bx = fx + fw * 0.06;
            let bw = fw * 0.88;
            let by = fy + fh * 0.24;
            let bh = fh * 0.52;
            if let Some(&fill_uv) = ui_sprites.get("menu:enemy_bar_fill") {
                hud.menu_sprite_clipped_left(bx, by, bw, bh, fill_uv, frac, [255, 255, 255, 255]);
            } else {
                hud.rect(bx, by, bw * frac, bh, [196, 32, 34, 245]);
            }
            fy + fh + 2.0
        } else {
            let bw = (176.0 * scale).min(swf * 0.34);
            let bh = (9.5 * scale).round();
            let bx = (swf - bw) * 0.5;
            let by = top_sub_y + lh * 0.88 + 2.0;
            hud.rect(bx - 1.0, by - 1.0, bw + 2.0, bh + 2.0, [14, 10, 12, 225]);
            hud.rect(bx, by, bw * frac, bh, [196, 32, 34, 245]);
            by + bh + 2.0
        };
        if !affix_line.is_empty() {
            let aw = hud.measure_text(&affix_line, scale * 0.66);
            hud.text(
                (swf - aw) * 0.5 + 1.0,
                after_y + 1.0,
                scale * 0.66,
                &affix_line,
                [6, 6, 8, 225],
            );
            hud.text(
                (swf - aw) * 0.5,
                after_y,
                scale * 0.66,
                &affix_line,
                [168, 224, 255, 245],
            );
        }
    } else if !world.is_town && world.alive_monsters() == 0 && !archetypes.is_empty() {
        let msg = if qlog.all_done() {
            format!("第 {} 波已清空！按 R / Start 下一波", world.wave)
        } else {
            "此处敌人已清空，按 Start 打开地图".to_owned()
        };
        draw_banner(
            hud,
            swf,
            top_sub_y,
            scale,
            &msg,
            [255, 224, 118, 255],
            [198, 158, 68, 215],
        );
    }

    // 6. Top-right circular architectural Switch minimap with official gothic compass rim
    if show_minimap {
        let mm_px = (86.0 * scale).round();
        let mm_x = swf - pad - mm_px - 2.0 * scale;
        let mm_y = pad + 1.0 * scale;
        let mm_cx = mm_x + mm_px * 0.5;
        let mm_cy = mm_y + mm_px * 0.5;
        let mm_r = mm_px * 0.5;
        hud.circle_disc(mm_cx, mm_cy, mm_r + 1.5, 32, [8, 7, 10, 148]);
        hud.draw_minimap(mm_x, mm_y, mm_px, mm_px, 232);
        if let Some(&ring_uv) = ui_sprites.get("menu:minimap_ring") {
            let rim_pad = 6.0 * scale;
            hud.menu_sprite(
                mm_x - rim_pad,
                mm_y - rim_pad,
                mm_px + rim_pad * 2.0,
                mm_px + rim_pad * 2.0,
                ring_uv,
                [255, 240, 206, 255],
            );
        } else {
            hud.circle_ring(
                mm_cx,
                mm_cy,
                mm_r - 1.5,
                mm_r + 1.8,
                32,
                [168, 134, 78, 220],
            );
            hud.circle_ring(mm_cx, mm_cy, mm_r + 1.8, mm_r + 3.0, 32, [34, 24, 16, 210]);
        }
    }

    // 7. Bottom-left Nintendo Switch / Console HUD cluster:
    //    Swirling Class Resource Orb + Sculpted Level Medallion + Buff Row + Metallic Crimson HP Bar +
    //    Segmented Cerulean XP Bar + 6 Circular Blizzard Skill Buttons (A/X/B/R1/L2/R2) + Potion
    let orb_r = (28.5 * scale).round();
    let orb_cx = 12.0 * scale + orb_r;
    let orb_cy = shf - 12.0 * scale - orb_r;

    let sk_r = (15.0 * scale).round();
    let sk_gap = (5.0 * scale).round();
    let sk_step = sk_r * 2.0 + sk_gap;
    let sk_x0 = orb_cx + orb_r + 16.0 * scale + sk_r;
    let sk_cy = shf - 18.0 * scale - sk_r;
    let sk_right = sk_x0 + (ACTIVE_SKILL_SLOTS as f32 - 1.0) * sk_step + sk_r;

    let xp_h = (4.0 * scale).round().max(3.0);
    let xp_y = sk_cy - sk_r - xp_h - 6.0 * scale;
    let hp_h = (12.0 * scale).round().max(10.0);
    let hp_y = xp_y - hp_h - 3.0 * scale;
    let hp_x = orb_cx + orb_r * 0.56;
    let hp_w = (sk_right - hp_x).max(120.0 * scale);

    // 7a. Sculpted Metallic Crimson Switch HP Bar (tucked cleanly behind orb's right edge)
    let hp_frac = (world.hero.hp / world.hero.max_hp.max(1.0)).clamp(0.0, 1.0);
    hud.rect_grad_v(
        hp_x - 2.0,
        hp_y - 2.0,
        hp_w + 4.0,
        hp_h + 4.0,
        [24, 16, 14, 242],
        [10, 6, 8, 248],
    );
    let fill_w = hp_w * hp_frac;
    if fill_w > 1.0 {
        if let Some(&fill_uv) = ui_sprites
            .get("menu:bar_fill")
            .or_else(|| ui_sprites.get("menu:boss_fill"))
        {
            hud.menu_sprite_clipped_left(
                hp_x,
                hp_y,
                hp_w,
                hp_h,
                fill_uv,
                hp_frac,
                [255, 224, 214, 255],
            );
        } else {
            hud.rect_grad_v(
                hp_x,
                hp_y,
                fill_w,
                hp_h,
                [226, 42, 38, 252],
                [136, 12, 18, 252],
            );
        }
        // Subtle liquid sheen along upper edge
        hud.rect_grad_v(
            hp_x,
            hp_y,
            fill_w,
            hp_h * 0.42,
            [255, 166, 132, 72],
            [255, 90, 72, 0],
        );
    }
    if world.hero.shield_hp > 0.5 {
        let sh_frac = (world.hero.shield_hp / world.hero.max_hp.max(1.0)).clamp(0.0, 0.35);
        let sw_b = hp_w * sh_frac;
        let sx_b = (hp_x + fill_w - sw_b * 0.4).clamp(hp_x, hp_x + hp_w - sw_b);
        hud.rect_grad_v(
            sx_b,
            hp_y,
            sw_b,
            hp_h,
            [144, 228, 255, 195],
            [64, 152, 226, 165],
        );
    }
    // Forged dark-bronze double bezel around HP bar
    hud.rect_outline(
        hp_x - 2.0,
        hp_y - 2.0,
        hp_w + 4.0,
        hp_h + 4.0,
        1.4,
        [156, 122, 68, 236],
    );
    hud.rect_outline(
        hp_x - 3.0,
        hp_y - 3.0,
        hp_w + 6.0,
        hp_h + 6.0,
        1.0,
        [36, 24, 16, 225],
    );
    let hp_txt = format!("{:.0}/{:.0}", world.hero.hp, world.hero.max_hp);
    let htw = hud.measure_text(&hp_txt, scale * 0.56);
    let hth = hud.text_height(scale * 0.56);
    let hty = hp_y + (hp_h - hth) * 0.5 - 0.5;
    hud.text(
        hp_x + hp_w - htw - 4.0 * scale + 1.0,
        hty + 1.0,
        scale * 0.56,
        &hp_txt,
        [8, 4, 5, 240],
    );
    hud.text(
        hp_x + hp_w - htw - 4.0 * scale,
        hty,
        scale * 0.56,
        &hp_txt,
        [255, 244, 236, 242],
    );

    // 7b. Recessed Segmented Cerulean XP Bar directly under HP bar (using CASC ExperienceBarFill01)
    let xp_frac = (world.hero.xp as f32 / world.hero.xp_next.max(1) as f32).clamp(0.0, 1.0);
    hud.rect(hp_x - 1.0, xp_y, hp_w + 2.0, xp_h, [10, 14, 22, 232]);
    hud.rect_outline(hp_x - 1.0, xp_y, hp_w + 2.0, xp_h, 0.9, [88, 96, 118, 200]);
    if xp_frac > 0.005 {
        if let Some(&xp_uv) = ui_sprites.get("menu:xp_fill") {
            hud.menu_sprite_clipped_left(
                hp_x,
                xp_y + 0.5,
                hp_w,
                (xp_h - 1.0).max(2.0),
                xp_uv,
                xp_frac,
                [122, 214, 255, 255],
            );
        } else {
            hud.rect(
                hp_x,
                xp_y + 0.5,
                hp_w * xp_frac,
                (xp_h - 1.0).max(2.0),
                [56, 172, 248, 245],
            );
        }
    }
    for tick in 1..5 {
        let tx = hp_x + hp_w * (tick as f32 / 5.0);
        hud.rect(tx, xp_y, 1.0, xp_h, [18, 16, 14, 220]);
    }

    // 7c. Compact circular Potion button right next to the HP bar (`Y`)
    let pot_r = (11.5 * scale).round();
    let pot_cx = hp_x + hp_w + 15.0 * scale;
    let pot_cy = hp_y + hp_h * 0.42;
    let pot_ready = world.hero.potion_cd <= 0.05;
    hud.circle_disc(pot_cx, pot_cy, pot_r + 1.5, 20, [14, 9, 10, 225]);
    if let Some(&uv) = ui_sprites.get("icon:potion") {
        let tint = if pot_ready {
            [255, 255, 255, 255]
        } else {
            [120, 118, 128, 230]
        };
        hud.sprite(
            pot_cx - pot_r,
            pot_cy - pot_r,
            pot_r * 2.0,
            pot_r * 2.0,
            uv,
            tint,
        );
    } else {
        hud.circle_disc(
            pot_cx,
            pot_cy,
            pot_r - 1.0,
            20,
            if pot_ready {
                [188, 28, 36, 240]
            } else {
                [64, 34, 38, 220]
            },
        );
    }
    if !pot_ready {
        let frac = (world.hero.potion_cd / HERO_POTION_COOLDOWN).clamp(0.0, 1.0);
        hud.radial_cooldown(pot_cx, pot_cy, pot_r, frac, [8, 8, 14, 185]);
        let cds = format!("{:.0}", world.hero.potion_cd.ceil());
        let cw = hud.measure_text(&cds, scale * 0.56);
        hud.text(
            pot_cx - cw * 0.5,
            pot_cy - 5.0 * scale,
            scale * 0.56,
            &cds,
            [255, 240, 220, 245],
        );
    }
    hud.circle_ring(
        pot_cx,
        pot_cy,
        pot_r - 1.0,
        pot_r + 1.2,
        20,
        if pot_ready {
            [208, 166, 90, 240]
        } else {
            [92, 82, 74, 210]
        },
    );
    draw_keycap_pill(hud, pot_cx, pot_cy + pot_r + 2.0 * scale, "Y", scale * 0.48);

    // 7d. Buff Icons Row directly above the HP bar (Shrine + Combat Buff + Shield + Passives)
    let mut buffs: Vec<(String, Option<String>, [u8; 4])> = Vec::with_capacity(6);
    if let Some((sk, rem)) = world.hero.shrine_buff {
        let key = match sk {
            ShrineKind::Blessed => "buff:blessed",
            ShrineKind::Frenzied => "buff:frenzied",
            ShrineKind::Enlightened => "buff:enlightened",
            ShrineKind::Fortune => "buff:fortune",
            ShrineKind::Healing => "buff:healing",
        };
        buffs.push((
            key.to_string(),
            Some(format!("{:.0}", rem.ceil())),
            [255, 224, 96, 255],
        ));
    }
    if world.hero.buff_timer > 0.05 {
        let buff_sno = world
            .hero
            .skills
            .iter()
            .find(|s| matches!(s.effect, SkillEffect::Buff { .. }))
            .map(|s| s.power_sno)
            .unwrap_or(world.hero.skills[4].power_sno);
        let sk_key = format!("skill:{buff_sno}");
        let key = if ui_sprites.contains_key(&sk_key) {
            sk_key
        } else {
            "buff:hero".to_string()
        };
        buffs.push((
            key,
            Some(format!("{:.0}", world.hero.buff_timer.ceil())),
            [255, 196, 86, 255],
        ));
    }
    if world.hero.shield_hp > 0.5 {
        let key = format!("skill:{}", world.hero.skills[5].power_sno);
        let key = if ui_sprites.contains_key(&key) {
            key
        } else {
            "buff:shield".to_string()
        };
        buffs.push((key, None, [118, 224, 255, 255]));
    }
    for &psno in &world.hero.equipped_passives {
        if buffs.len() >= 6 {
            break;
        }
        let sk_key = format!("skill:{psno}");
        let key = if ui_sprites.contains_key(&sk_key) {
            sk_key
        } else {
            "buff:blessed".to_string()
        };
        buffs.push((key, None, [168, 212, 118, 255]));
    }
    let buff_sz = (19.0 * scale).round();
    let buff_gap = (4.0 * scale).round();
    let buff_x0 = orb_cx + orb_r + 10.0 * scale;
    let buff_y = hp_y - buff_sz - 6.0 * scale;
    for (bi, (bkey, timer, rim)) in buffs.iter().enumerate() {
        let bx = buff_x0 + bi as f32 * (buff_sz + buff_gap);
        hud.rect_grad_v(
            bx,
            buff_y,
            buff_sz,
            buff_sz,
            [28, 22, 16, 236],
            [12, 10, 10, 242],
        );
        if let Some(&uv) = ui_sprites.get(bkey.as_str()) {
            hud.sprite(
                bx + 1.5,
                buff_y + 1.5,
                buff_sz - 3.0,
                buff_sz - 3.0,
                uv,
                [255, 255, 255, 255],
            );
        }
        if let Some(&fuv) = ui_sprites.get("buff:frame") {
            hud.sprite(
                bx - 1.0,
                buff_y - 1.0,
                buff_sz + 2.0,
                buff_sz + 2.0,
                fuv,
                *rim,
            );
        } else {
            hud.rect_outline(bx, buff_y, buff_sz, buff_sz, 1.1, [168, 138, 82, 228]);
        }
        if let Some(ref ts) = timer {
            let tw = hud.measure_text(ts, scale * 0.50);
            hud.text(
                bx + (buff_sz - tw) * 0.5 + 1.0,
                buff_y + 1.5,
                scale * 0.50,
                ts,
                [6, 6, 8, 240],
            );
            hud.text(
                bx + (buff_sz - tw) * 0.5,
                buff_y + 0.5,
                scale * 0.50,
                ts,
                [255, 248, 210, 255],
            );
        }
    }

    // 7e. 6 Circular Switch Skill Slots (`A / X / B / R1 / L2 / R2`) with Blizzard `*_Round` icons
    const SLOT_BINDS: [&str; ACTIVE_SKILL_SLOTS] = ["A", "X", "B", "R1", "L2", "R2"];
    for i in 0..ACTIVE_SKILL_SLOTS {
        let cx = sk_x0 + i as f32 * sk_step;
        let sk = &world.hero.skills[i];
        let ready = world.hero.is_skill_ready(i);
        let cd = world.hero.skill_cds[i];
        let cooldown = sk
            .cast(world.hero.skill_runes[i])
            .cooldown
            .unwrap_or(sk.cooldown);
        let cd_max = world.hero.skill_cd_max[i].max(cooldown).max(0.28);
        let rune = world.hero.skill_runes[i];
        let scol = world.hero.skill_color(i);
        let scol_u8 = [
            (scol[0].clamp(0.0, 1.0) * 255.0) as u8,
            (scol[1].clamp(0.0, 1.0) * 255.0) as u8,
            (scol[2].clamp(0.0, 1.0) * 255.0) as u8,
            245,
        ];

        hud.circle_disc(cx, sk_cy, sk_r + 1.8, 24, [10, 8, 9, 235]);
        let sk_key = format!("skill:{}", sk.power_sno);
        if let Some(&uv) = ui_sprites.get(&sk_key) {
            let tint = if ready {
                [255, 255, 255, 255]
            } else {
                [128, 128, 138, 240]
            };
            hud.sprite(cx - sk_r, sk_cy - sk_r, sk_r * 2.0, sk_r * 2.0, uv, tint);
        } else {
            let fallback_col = if ready {
                [
                    (scol[0] * 175.0) as u8,
                    (scol[1] * 175.0) as u8,
                    (scol[2] * 175.0) as u8,
                    235,
                ]
            } else {
                [42, 40, 44, 225]
            };
            hud.circle_disc(cx, sk_cy, sk_r - 1.0, 24, fallback_col);
            let lbl = &sk.short_name;
            let lw = hud.measure_text(lbl, scale * 0.56);
            hud.text(
                cx - lw * 0.5,
                sk_cy - 5.5 * scale,
                scale * 0.56,
                lbl,
                [252, 246, 230, 245],
            );
        }

        if cd > 0.05 {
            let frac = (cd / cd_max).clamp(0.0, 1.0);
            hud.radial_cooldown(cx, sk_cy, sk_r, frac, [8, 8, 16, 192]);
            let cd_txt = if cd >= 9.5 {
                format!("{:.0}", cd.ceil())
            } else {
                format!("{:.1}", cd)
            };
            let cw = hud.measure_text(&cd_txt, scale * 0.62);
            hud.text(
                cx - cw * 0.5 + 1.0,
                sk_cy - 5.5 * scale + 1.0,
                scale * 0.62,
                &cd_txt,
                [6, 6, 8, 240],
            );
            hud.text(
                cx - cw * 0.5,
                sk_cy - 5.5 * scale,
                scale * 0.62,
                &cd_txt,
                [255, 242, 206, 255],
            );
        }

        let rim_col = if !ready {
            [112, 102, 92, 225]
        } else if rune > 0 {
            scol_u8
        } else {
            [236, 206, 146, 255]
        };
        if let Some(&fuv) = ui_sprites.get(if ready {
            "menu:sk_circle_eq"
        } else {
            "menu:sk_circle"
        }) {
            let fr = sk_r + 3.2 * scale;
            hud.menu_sprite(cx - fr, sk_cy - fr, fr * 2.0, fr * 2.0, fuv, rim_col);
        } else {
            hud.circle_ring(cx, sk_cy, sk_r - 1.2, sk_r + 1.5, 24, rim_col);
        }
        draw_keycap_pill(
            hud,
            cx,
            sk_cy + sk_r + 1.0 * scale,
            SLOT_BINDS[i],
            scale * 0.54,
        );
    }

    // 7f. Swirling Class Resource Orb (drawn LAST in the cluster so it overlaps HP/XP left edge cleanly)
    let fury_frac = (world.hero.fury / world.hero.max_fury.max(1.0)).clamp(0.0, 1.0);
    let globe_key = format!("globe:{}", world.hero.class.id().to_ascii_lowercase());
    if let Some(&guv) = ui_sprites.get("menu:glow_round") {
        let (_, res_bright) = world.hero.class.resource_colors();
        let gr = orb_r + 11.0 * scale;
        hud.menu_sprite(
            orb_cx - gr,
            orb_cy - gr,
            gr * 2.0,
            gr * 2.0,
            guv,
            [res_bright[0], res_bright[1], res_bright[2], 64],
        );
    }
    hud.circle_disc(orb_cx, orb_cy, orb_r + 3.2, 32, [10, 8, 10, 244]);
    if let Some(&uv) = ui_sprites.get(&globe_key) {
        let ox = orb_cx - orb_r;
        let oy = orb_cy - orb_r;
        let od = orb_r * 2.0;
        // Darkened empty orb backdrop
        hud.sprite(ox, oy, od, od, uv, [52, 48, 56, 175]);
        // Vibrant rising resource fill clipped cleanly from bottom
        hud.sprite_clipped_bottom(ox, oy, od, od, uv, fury_frac, [255, 255, 255, 255]);
        if let Some(&sw_uv) = ui_sprites.get("fx:cast_sweep") {
            hud.sprite(ox, oy, od, od, sw_uv, [255, 255, 255, 58]);
        }
    } else {
        let (res_dark, res_bright) = world.hero.class.resource_colors();
        hud.globe(
            orb_cx,
            orb_cy,
            orb_r,
            fury_frac,
            [24, 16, 18, 230],
            res_dark,
            res_bright,
            [168, 134, 78, 235],
        );
    }
    hud.circle_ring(
        orb_cx,
        orb_cy,
        orb_r - 1.0,
        orb_r + 2.2,
        32,
        [196, 160, 92, 248],
    );
    hud.circle_ring(
        orb_cx,
        orb_cy,
        orb_r + 2.2,
        orb_r + 3.5,
        32,
        [82, 64, 38, 235],
    );
    let f_str = format!("{:.0}", world.hero.fury);
    let ftw = hud.measure_text(&f_str, scale * 0.72);
    hud.text(
        orb_cx - ftw * 0.5 + 1.0,
        orb_cy - 6.0 * scale + 1.0,
        scale * 0.72,
        &f_str,
        [6, 6, 8, 235],
    );
    hud.text(
        orb_cx - ftw * 0.5,
        orb_cy - 6.0 * scale,
        scale * 0.72,
        &f_str,
        [255, 248, 236, 245],
    );
    if world.hero.discipline_max() > 0. {
        let amount = format!(
            "{:.0}/{:.0}",
            world.hero.discipline,
            world.hero.discipline_max()
        );
        let fs = scale * 0.54;
        let x = orb_cx - hud.measure_text(&amount, fs) * 0.5;
        let y = orb_cy + 6. * scale;
        hud.text(x, y + 1., fs, &amount, [5, 8, 15, 245]);
        hud.text(x, y, fs, &amount, [133, 218, 255, 255]);
    }
    // Sculpted bronze/paragon circular level medallion tucked at bottom-right of orb
    let lv_str = format!("{}", world.hero.level);
    let lv_sc = scale * 0.62;
    let lvw = hud.measure_text(&lv_str, lv_sc);
    let lvh = hud.text_height(lv_sc);
    let lvr = (8.0 * scale).max(lvw * 0.5 + 3.0);
    let lvcx = orb_cx + orb_r - 3.5 * scale;
    let lvcy = orb_cy + orb_r - 4.5 * scale;
    hud.circle_disc(lvcx, lvcy, lvr + 1.4, 20, [8, 8, 12, 240]);
    hud.circle_disc(lvcx, lvcy, lvr, 20, [18, 24, 38, 245]);
    hud.circle_ring(lvcx, lvcy, lvr - 1.0, lvr + 1.2, 20, [188, 156, 94, 245]);
    hud.text(
        lvcx - lvw * 0.5 + 0.8,
        lvcy - lvh * 0.5 + 0.8,
        lv_sc,
        &lv_str,
        [4, 6, 12, 240],
    );
    hud.text(
        lvcx - lvw * 0.5,
        lvcy - lvh * 0.5 - 0.5,
        lv_sc,
        &lv_str,
        [168, 220, 255, 255],
    );

    // 8. Left red `X` skill-not-ready prompt cleanly above the buff row & orb (matching Switch screenshot)
    if let Some((ref msg, rem)) = world.not_ready_msg {
        let fade = (rem / 0.35).clamp(0.0, 1.0);
        let a = (fade * 255.0) as u8;
        let nx = 14.0 * scale;
        let ny = (buff_y - 22.0 * scale).min(orb_cy - orb_r - 24.0 * scale);
        let ir = 7.5 * scale;
        hud.circle_disc(nx + ir, ny + ir, ir, 16, [186, 26, 26, a]);
        hud.circle_ring(nx + ir, ny + ir, ir - 1.0, ir + 0.8, 16, [252, 124, 112, a]);
        let xw = hud.measure_text("X", scale * 0.64);
        hud.text(
            nx + ir - xw * 0.5,
            ny + 1.5 * scale,
            scale * 0.64,
            "X",
            [255, 246, 244, a],
        );
        hud.text(
            nx + ir * 2.0 + 7.0 * scale + 1.0,
            ny + 1.0 * scale + 1.0,
            scale * 0.78,
            msg,
            [6, 4, 6, a],
        );
        hud.text(
            nx + ir * 2.0 + 7.0 * scale,
            ny + 1.0 * scale,
            scale * 0.78,
            msg,
            [248, 242, 234, a],
        );
    }

    // 9. Center-bottom Switch Kill-Streak / Massacre Crimson Glow Banner ("22杀！")
    if world.streak_banner_timer > 0.0 && world.streak_banner_kills >= 3 {
        let fade = (world.streak_banner_timer / 0.55).clamp(0.0, 1.0);
        let a = (fade * 255.0) as u8;
        let bw = 224.0 * scale;
        let bh = 46.0 * scale;
        let bx = (swf - bw) * 0.5;
        let by = shf - 110.0 * scale;
        let is_gold = world.streak_banner_kills >= 50;
        let sprite_tint = if is_gold {
            [255, 220, 110, a]
        } else {
            [255, 84, 72, a]
        };
        let fx_key = if is_gold {
            "fx:streak_gold"
        } else {
            "fx:streak_red"
        };
        if let Some(&uv) = ui_sprites.get(fx_key) {
            hud.sprite(bx, by, bw, bh, uv, sprite_tint);
        } else {
            let core = if is_gold {
                [188, 126, 20, (fade * 175.0) as u8]
            } else {
                [168, 18, 22, (fade * 185.0) as u8]
            };
            hud.rect_grad_h(
                bx,
                by + 8.0 * scale,
                bw * 0.5,
                bh - 16.0 * scale,
                [core[0], core[1], core[2], 0],
                core,
            );
            hud.rect_grad_h(
                bx + bw * 0.5,
                by + 8.0 * scale,
                bw * 0.5,
                bh - 16.0 * scale,
                core,
                [core[0], core[1], core[2], 0],
            );
        }
        let stxt = format!("{}杀！", world.streak_banner_kills);
        let ssc = scale * 1.12;
        let stw = hud.measure_text(&stxt, ssc);
        let sth = hud.text_height(ssc);
        let stx = (swf - stw) * 0.5;
        let sty = by + (bh - sth) * 0.5;
        hud.text(stx + 1.5, sty + 1.5, ssc, &stxt, [12, 4, 4, a]);
        hud.text(stx, sty, ssc, &stxt, [255, 248, 242, a]);
    }
}

fn draw_keycap_pill(
    hud: &mut opend3_render::hud::HudRenderer,
    cx: f32,
    cy: f32,
    label: &str,
    sc: f32,
) {
    let tw = hud.measure_text(label, sc);
    let th = hud.text_height(sc);
    let is_face = label.len() == 1;
    if is_face {
        let r = (th * 0.62 + 1.8).max(6.2);
        let (fill, rim) = match label {
            "A" => ([32, 24, 18, 246], [228, 184, 96, 250]),
            "B" => ([44, 18, 18, 246], [218, 96, 86, 245]),
            "X" => ([18, 28, 42, 246], [116, 178, 238, 245]),
            "Y" => ([24, 34, 24, 246], [136, 208, 122, 245]),
            _ => ([24, 22, 26, 246], [186, 168, 132, 240]),
        };
        hud.circle_disc(cx, cy, r + 1.2, 16, [6, 5, 8, 238]);
        hud.circle_disc(cx, cy, r, 16, fill);
        hud.circle_ring(cx, cy, r - 1.1, r + 0.6, 16, rim);
        hud.text(
            cx - tw * 0.5 + 0.6,
            cy - th * 0.5 + 0.4,
            sc,
            label,
            [6, 4, 6, 230],
        );
        hud.text(
            cx - tw * 0.5,
            cy - th * 0.5 - 0.4,
            sc,
            label,
            [252, 246, 232, 255],
        );
    } else {
        let ph = (th + 3.0).max(11.5);
        let r = ph * 0.5;
        let core_w = (tw + 3.0).max(8.0);
        let x0 = cx - core_w * 0.5;
        let y0 = cy - r;
        hud.circle_disc(x0, cy, r + 1.0, 12, [6, 5, 8, 236]);
        hud.circle_disc(x0 + core_w, cy, r + 1.0, 12, [6, 5, 8, 236]);
        hud.rect(x0, y0 - 1.0, core_w, ph + 2.0, [6, 5, 8, 236]);
        hud.circle_disc(x0, cy, r - 0.2, 12, [30, 27, 32, 246]);
        hud.circle_disc(x0 + core_w, cy, r - 0.2, 12, [30, 27, 32, 246]);
        hud.rect_grad_v(
            x0,
            y0 + 0.2,
            core_w,
            ph - 0.4,
            [48, 42, 46, 248],
            [20, 18, 22, 248],
        );
        hud.rect(x0, y0, core_w, 1.0, [176, 152, 108, 225]);
        hud.rect(x0, y0 + ph - 1.0, core_w, 1.0, [118, 98, 68, 210]);
        hud.text(
            cx - tw * 0.5 + 0.6,
            cy - th * 0.5 + 0.4,
            sc,
            label,
            [6, 4, 6, 230],
        );
        hud.text(
            cx - tw * 0.5,
            cy - th * 0.5 - 0.4,
            sc,
            label,
            [246, 238, 222, 255],
        );
    }
}

fn draw_banner(
    hud: &mut opend3_render::hud::HudRenderer,
    swf: f32,
    pad: f32,
    scale: f32,
    text: &str,
    fg: [u8; 4],
    border: [u8; 4],
) {
    let ts = scale * 0.90;
    let tw = hud.measure_text(text, ts);
    let th = hud.text_height(ts);
    let bw = (tw + pad * 1.8).min(swf * 0.52);
    let bx = (swf - bw) * 0.5;
    hud.rect(bx, pad, bw, th + 8.0, [14, 14, 18, 195]);
    hud.rect_outline(bx, pad, bw, th + 8.0, 1.0, border);
    hud.text((swf - tw) * 0.5, pad + 3.0, ts, text, fg);
}

fn convert_item_templates(packed: &[PackedItemTemplate]) -> Vec<ItemTemplate> {
    packed
        .iter()
        .map(|p| ItemTemplate {
            id: p.id.clone(),
            name: p.name.clone(),
            slot: EquipSlot::from_u8(p.slot).unwrap_or(EquipSlot::Weapon),
            rarity_hint: ItemRarity::from_u8(p.rarity_hint),
            item_level: p.item_level,
            req_level: p.req_level,
            base_gold: p.base_gold,
            app_sno: p.app_sno,
            dmg_min: p.dmg_min,
            dmg_max: p.dmg_max,
            aps: p.aps,
            armor: p.armor,
            armor_delta: p.armor_delta,
            type_hashes: p.type_hashes.clone(),
            affix_slots: Vec::new(),
            intrinsic: p.intrinsic.clone(),
            usable: p.usable,
        })
        .collect()
}

fn convert_affixes(packed: &[opend3_pack::PackedAffix]) -> Vec<opend3_sim::items::AffixDef> {
    packed
        .iter()
        .filter_map(|a| {
            Some(opend3_sim::items::AffixDef {
                id: a.id.clone(),
                kind: opend3_sim::items::AffixKind::from_u8(a.kind)?,
                min: a.min,
                max: a.max,
                ilvl_min: a.ilvl_min,
                ilvl_max: a.ilvl_max,
                group: a.group,
                family: -1,
                item_types: a.item_types.clone(),
                legendary_only: a.legendary_only,
                modifiers: a.modifiers.clone(),
            })
        })
        .collect()
}

fn convert_gems(packed: &[opend3_pack::PackedGem]) -> Vec<opend3_sim::items::GemDef> {
    packed
        .iter()
        .map(|g| opend3_sim::items::GemDef {
            id: g.id.clone(),
            name: g.name.clone(),
            item_level: g.item_level,
            effects: g
                .effects
                .iter()
                .filter_map(|&(t, k, v)| Some((t, opend3_sim::items::AffixKind::from_u8(k)?, v)))
                .collect(),
        })
        .collect()
}

fn convert_recipes(packed: &[opend3_pack::PackedRecipe]) -> Vec<opend3_sim::items::CraftRecipe> {
    packed
        .iter()
        .filter_map(|r| {
            Some(opend3_sim::items::CraftRecipe {
                id: r.id.clone(),
                name: r.name.clone(),
                slot: EquipSlot::from_u8(r.slot)?,
                rarity: ItemRarity::from_u8(r.rarity),
                gold_cost: r.gold,
                parts_cost: r.materials[0],
                dust_cost: r.materials[1],
                crystal_cost: r.materials[2],
                soul_cost: r.materials[3],
                breath_cost: r.materials[4],
                gem_cost: r.gems.clone(),
                equipment_cost: r.equipment.clone(),
                artisan: r.artisan,
                level: r.level,
                result: r.result.clone(),
                fixed_affixes: r.fixed_affixes.clone(),
                random_affixes: r.random_affixes,
            })
        })
        .collect()
}

fn ensure_weapon_loaded(
    source: &WorldSource,
    renderer: &mut Renderer,
    gpu: &mut GfxDevice,
    weapon_apps: &mut HashMap<i32, GpuAppearance>,
    desired_sno: i32,
    fallback_sno: i32,
    max_tex: u32,
) -> i32 {
    if desired_sno > 0 {
        if weapon_apps.contains_key(&desired_sno) {
            return desired_sno;
        }
        if let Ok(ga) = upload_static_app(source, renderer, gpu, desired_sno, max_tex.min(256)) {
            weapon_apps.insert(desired_sno, ga);
            return desired_sno;
        }
    }
    fallback_sno
}

pub(crate) fn can_interact(world: &CombatWorld) -> bool {
    world.hero.is_alive()
        && world
            .nearest_alive_monster(world.hero.pos, HERO_CLEAVE_RANGE + 2.)
            .is_none()
}

#[derive(Clone, Copy)]
pub(crate) enum Interaction<'a> {
    Npc(&'a PackedTownNpc),
    Gizmo(&'a PackedGizmo),
}

/// The same target must win in the client and the headless input driver.
pub(crate) fn npc_visible(npc: &PackedTownNpc, log: &QuestLog) -> bool {
    match npc.role {
        npc_role::STEP_SPEAKER => log.talk_conversation(&npc.id).is_some(),
        npc_role::STEP_OBSERVER => npc_role::observer_step(&npc.id)
            .is_some_and(|(_, quest, step)| log.observing_step(quest, step, &npc.area_id)),
        _ => true,
    }
}

/// Give active objectives priority, then use actual distance, not catalog order.
pub(crate) fn interaction_at<'a>(
    npcs: &'a [PackedTownNpc],
    gizmos: &'a [PackedGizmo],
    area: &str,
    pos: [f32; 3],
    log: &QuestLog,
) -> Option<Interaction<'a>> {
    let dist = |p: [f32; 3]| (p[0] - pos[0]).powi(2) + (p[1] - pos[1]).powi(2);
    let active = npcs
        .iter()
        .filter(|n| {
            n.area_id == area
                && dist(n.pos) < 18. * 18.
                && n.role != npc_role::STEP_OBSERVER
                && log.npc_marker(&n.id).is_some()
                && npc_visible(n, log)
        })
        .min_by(|a, b| dist(a.pos).total_cmp(&dist(b.pos)));
    let gizmo = find_nearby_gizmo(gizmos, area, pos, 18., log);
    match (active, gizmo) {
        (Some(n), Some(g)) if dist(n.pos) < dist(g.pos) => Some(Interaction::Npc(n)),
        (_, Some(g)) => Some(Interaction::Gizmo(g)),
        (Some(n), None) => Some(Interaction::Npc(n)),
        _ => find_nearby_npc(npcs, area, pos, 18.).map(Interaction::Npc),
    }
}

fn find_nearby_npc<'a>(
    npcs: &'a [PackedTownNpc],
    area_id: &str,
    pos: [f32; 3],
    max_dist: f32,
) -> Option<&'a PackedTownNpc> {
    let mut best = None;
    let mut best_d2 = max_dist * max_dist;
    for n in npcs {
        if n.area_id != area_id
            || matches!(n.role, npc_role::STEP_SPEAKER | npc_role::STEP_OBSERVER)
        {
            continue;
        }
        let d2 = (n.pos[0] - pos[0]).powi(2) + (n.pos[1] - pos[1]).powi(2);
        if d2 < best_d2 {
            best_d2 = d2;
            best = Some(n);
        }
    }
    best
}

fn sync_summon_skins(
    gpu: &mut GfxDevice,
    world: &CombatWorld,
    archetypes: &[PackedMonsterArchetype],
    skin_templates: &HashMap<i32, SkinTemplate>,
    summon_skins: &mut HashMap<u32, SkinInstance>,
) {
    let alive_ids: HashSet<u32> = world.summons.iter().map(|s| s.id).collect();
    let dead_ids: Vec<u32> = summon_skins
        .keys()
        .copied()
        .filter(|id| !alive_ids.contains(id))
        .collect();
    for id in dead_ids {
        if let Some(inst) = summon_skins.remove(&id) {
            inst.destroy(gpu);
        }
    }
    let Some(s_arch) = archetypes.get(2).or_else(|| archetypes.first()) else {
        return;
    };
    let Some(tmpl) = skin_templates.get(&s_arch.app_sno) else {
        return;
    };
    for s in &world.summons {
        if summon_skins.contains_key(&s.id) {
            continue;
        }
        if let Ok(inst) = SkinInstance::new(gpu, tmpl, s.id) {
            summon_skins.insert(s.id, inst);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn switch_hero_visuals(
    source: &WorldSource,
    hero_anims_map: &HashMap<String, PackedHeroAnims>,
    class: HeroClass,
    renderer: &mut Renderer,
    gpu: &mut GfxDevice,
    skin_templates: &mut HashMap<i32, SkinTemplate>,
    clips: &mut HashMap<(i32, i32), PackedAnimClip>,
    weapon_apps: &mut HashMap<i32, GpuAppearance>,
    hero_app_sno: &mut i32,
    hero_weapon_sno: &mut i32,
    hero_anims: &mut [i32; ANIM_SLOT_COUNT],
    hero_skin: &mut Option<SkinInstance>,
    hero_static: &mut Option<GpuAppearance>,
    max_tex: u32,
) {
    let WorldSource::Pack(pack) = source else {
        return;
    };
    let Some(info) = hero_anims_map.get(class.id()) else {
        return;
    };
    if info.weapon_app_sno > 0 {
        *hero_weapon_sno = ensure_weapon_loaded(
            source,
            renderer,
            gpu,
            weapon_apps,
            info.weapon_app_sno,
            *hero_weapon_sno,
            max_tex,
        );
    }
    if info.app_sno <= 0 || (*hero_app_sno == info.app_sno && hero_skin.is_some()) {
        *hero_anims = info.anims;
        return;
    }
    if load_skin_template(pack, renderer, gpu, skin_templates, info.app_sno) {
        for a in info.anims {
            load_clip(pack, clips, info.app_sno, a);
        }
        if let Ok(inst) = SkinInstance::new(gpu, &skin_templates[&info.app_sno], 0) {
            if let Some(old) = hero_skin.take() {
                old.destroy(gpu);
            }
            if let Some(old) = hero_static.take() {
                renderer.destroy_appearance(gpu, old);
            }
            *hero_app_sno = info.app_sno;
            *hero_anims = info.anims;
            *hero_skin = Some(inst);
        }
    }
}

fn armor_tier_for_slot(world: &CombatWorld, slot: EquipSlot, empty_tier: u8) -> u8 {
    match world.hero.inventory.equipped_at(slot) {
        None => empty_tier,
        Some(it) => match it.rarity {
            ItemRarity::Common | ItemRarity::Magic => 1,
            ItemRarity::Rare => 2,
            ItemRarity::Set | ItemRarity::Legendary => 3,
        },
    }
}

fn apply_paperdoll_dye(hs: &mut SkinInstance, world: &CombatWorld, is_title: bool) -> bool {
    let tiers = if is_title {
        // Showcase every class in authentic Blizzard sculpted Character-Select armor.
        match world.hero.class {
            HeroClass::Crusader | HeroClass::Necromancer => [3, 3, 3, 3],
            _ => [2, 2, 2, 2],
        }
    } else {
        // Real-time 3D paperdoll tier swapping based on equipped gear rarity (NKD/LIT/MED/HVY).
        let chest = armor_tier_for_slot(world, EquipSlot::Chest, 1);
        let gloves = armor_tier_for_slot(world, EquipSlot::Gloves, 1);
        let boots = armor_tier_for_slot(world, EquipSlot::Boots, 1);
        let legs = chest.max(boots).clamp(1, 3);
        [chest, legs, gloves, boots]
    };
    let changed = hs.set_armor_tiers(tiers);

    let n = hs.appearance.submeshes.len();
    if n == 0 {
        return changed;
    }
    let slots = [
        EquipSlot::Chest,
        EquipSlot::Helm,
        EquipSlot::Shoulders,
        EquipSlot::Gloves,
        EquipSlot::Boots,
    ];
    let mut tints: Vec<[u8; 4]> = Vec::new();
    for s in slots {
        if let Some(it) = world.hero.inventory.equipped_at(s) {
            if it.rarity >= ItemRarity::Magic {
                let c = it.rarity.color_rgba();
                // Subtle metallic rarity accent while preserving authentic Blizzard armor textures.
                tints.push([
                    ((0.68 + c[0] * 0.32) * 255.0) as u8,
                    ((0.68 + c[1] * 0.32) * 255.0) as u8,
                    ((0.68 + c[2] * 0.32) * 255.0) as u8,
                    255,
                ]);
            }
        }
    }
    if tints.is_empty() || is_title {
        hs.submesh_colors.clear();
        return changed;
    }
    hs.submesh_colors.resize(n, [255, 255, 255, 255]);
    for i in 0..n {
        hs.submesh_colors[i] = tints[i % tints.len()];
    }
    changed
}

fn resolve_offhand_loaded(
    source: &WorldSource,
    renderer: &mut Renderer,
    gpu: &mut GfxDevice,
    weapon_apps: &mut HashMap<i32, GpuAppearance>,
    world: &CombatWorld,
    max_tex: u32,
) -> i32 {
    if world
        .hero
        .inventory
        .equipped_at(EquipSlot::Offhand)
        .is_none()
    {
        return -1;
    }
    let desired = match world.hero.class {
        HeroClass::Wizard => 14841,       // orb_norm_base_01
        HeroClass::WitchDoctor => 141547, // mojo_norm_base_01
        _ => 405428,                      // p1_crushield_norm_unique_01
    };
    ensure_weapon_loaded(source, renderer, gpu, weapon_apps, desired, -1, max_tex)
}

fn prewarm_particles(
    ps: &mut ParticleSystem,
    world: &CombatWorld,
    weathers: &[PackedAreaWeather],
    lights: &[PackedAreaLight],
    combat_burst: bool,
) {
    let wt = weathers.iter().find(|w| w.area_id == world.area_id);
    for _ in 0..24 {
        if let Some(w) = wt {
            ps.emit_weather(
                world.hero.pos,
                w.rain_rate,
                w.mote_rate,
                w.mote_color,
                1.0 / 30.0,
            );
        }
        for l in lights.iter().filter(|l| l.area_id == world.area_id).take(4) {
            if l.flicker >= 0.16 {
                ps.emit_trail(l.pos, 0.9, 0.7, [l.color[0], l.color[1], l.color[2], 0.55]);
            }
        }
        ps.step(1.0 / 30.0);
    }
    if combat_burst {
        let ac = world.hero.class.accent_rgba();
        ps.emit_slash_arc(world.hero.pos, world.hero.yaw, 2.35, 9.6, ac);
        ps.emit_burst_tile(
            [
                world.hero.pos[0],
                world.hero.pos[1],
                world.hero.pos[2] + 4.5,
            ],
            20,
            14.0,
            1.3,
            0.55,
            [ac[0], ac[1], ac[2], 0.92],
            6.0,
            fx_tile::HIT_SPARK,
            None,
        );
        for hz in &world.hazards {
            ps.emit_burst_tile(
                [hz.pos[0], hz.pos[1], hz.pos[2] + 2.5],
                16,
                10.0,
                1.5,
                0.6,
                hz.color,
                -2.0,
                fx_tile::FIRE_CLOUD,
                None,
            );
        }
        ps.step(0.08);
    }
}

fn reveal_minimap(explored: &mut HashSet<(i32, i32)>, pos: [f32; 3], radius: f32) {
    let cx = (pos[0] / 5.0).floor() as i32;
    let cy = (pos[1] / 5.0).floor() as i32;
    let r = (radius / 5.0).ceil() as i32;
    let r2 = r * r;
    for dy in -r..=r {
        for dx in -r..=r {
            if dx * dx + dy * dy <= r2 {
                explored.insert((cx + dx, cy + dy));
            }
        }
    }
}

fn drain_combat_vfx(ps: &mut ParticleSystem, world: &mut CombatWorld) {
    for hb in world.hit_bursts.drain(..) {
        ps.emit_hit_burst(hb.pos, hb.color, hb.is_crit);
    }
    for db in world.death_bursts.drain(..) {
        ps.emit_death_burst(db.pos, db.is_skeleton, db.is_boss);
    }
    for pr in &world.projectiles {
        ps.emit_trail_tile(
            [pr.pos[0], pr.pos[1], pr.pos[2] + 3.0],
            1.05,
            0.24,
            pr.color,
            fx_tile::ARCANE_TRAIL,
        );
    }
    for pr in &world.enemy_projectiles {
        ps.emit_trail_tile(
            [pr.pos[0], pr.pos[1], pr.pos[2]],
            0.85,
            0.20,
            pr.color,
            fx_tile::FIRE_CLOUD,
        );
    }
    for hz in world.hazards.iter().take(4) {
        ps.emit_trail_tile(
            [hz.pos[0], hz.pos[1], hz.pos[2] + 1.2],
            hz.radius * 0.20,
            0.44,
            hz.color,
            fx_tile::FIRE_CLOUD,
        );
    }
}

fn emit_combat_particles(
    ps: &mut ParticleSystem,
    world: &CombatWorld,
    sfx: &[SoundEvent],
    weathers: &[PackedAreaWeather],
    lights: &[PackedAreaLight],
    dt: f32,
) {
    if let Some(w) = weathers.iter().find(|w| w.area_id == world.area_id) {
        ps.emit_weather(world.hero.pos, w.rain_rate, w.mote_rate, w.mote_color, dt);
    } else if world.area_outdoor {
        ps.emit_weather(world.hero.pos, 0.0, 26.0, [0.95, 0.62, 0.28], dt);
    } else if !world.is_town {
        ps.emit_weather(world.hero.pos, 0.0, 22.0, [0.58, 0.72, 0.96], dt);
    }
    let hpos = world.hero.pos;
    let ac = world.hero.class.accent_rgba();
    if world.hero.dodge_timer > 0.0 {
        ps.emit_trail_tile(
            [hpos[0], hpos[1], hpos[2] + 0.8],
            1.4,
            0.30,
            [0.82, 0.76, 0.66, 0.65],
            fx_tile::DUST,
        );
    } else if matches!(world.hero.state, AnimState::Dash | AnimState::Whirlwind) {
        let tile = if world.hero.state == AnimState::Whirlwind {
            fx_tile::WHIRLWIND
        } else {
            fx_tile::ARCANE_TRAIL
        };
        ps.emit_trail_tile([hpos[0], hpos[1], hpos[2] + 2.8], 1.45, 0.35, ac, tile);
    }
    for l in lights.iter().filter(|l| l.area_id == world.area_id).take(4) {
        if l.flicker >= 0.16 {
            ps.emit_trail_tile(
                l.pos,
                1.05,
                0.65,
                [l.color[0], l.color[1], l.color[2], 0.55],
                fx_tile::FIRE_CLOUD,
            );
        }
    }
    for ev in sfx {
        match ev {
            SoundEvent::Cleave | SoundEvent::SkillCast => {
                ps.emit_slash_arc(hpos, world.hero.yaw, 2.2, 9.6, ac);
            }
            SoundEvent::Whirlwind => {
                ps.emit_slash_arc(hpos, world.hero.yaw, 4.8, 9.8, ac);
            }
            SoundEvent::Charge => {
                ps.emit_shockwave(hpos, 1.8, 28.0, 0.28, ac);
            }
            SoundEvent::Dodge => {
                ps.emit_burst_tile(
                    [hpos[0], hpos[1], hpos[2] + 0.9],
                    8,
                    10.0,
                    1.2,
                    0.34,
                    [0.85, 0.78, 0.66, 0.70],
                    8.0,
                    fx_tile::DUST,
                    Some(hpos[2] + 0.15),
                );
            }
            SoundEvent::BossRoar => {
                if let Some(b) = world.monsters.iter().find(|m| m.is_boss) {
                    ps.emit_shockwave(b.pos, 3.0, 46.0, 0.48, [0.42, 0.88, 1.0, 0.88]);
                }
            }
            SoundEvent::MonsterDeath { .. } => {}
            SoundEvent::LevelUp | SoundEvent::QuestComplete => {
                ps.emit_burst(
                    [hpos[0], hpos[1], hpos[2] + 3.0],
                    32,
                    18.0,
                    1.2,
                    0.75,
                    [1.0, 0.90, 0.34, 0.96],
                    -4.0,
                );
            }
            _ => {}
        }
    }
}

/// Only a live, typed trigger in the current area may react to movement.
/// The input driver calls this same selector after simulation ticks.
pub(crate) fn active_volume<'a>(
    gizmos: &'a [PackedGizmo],
    world: &CombatWorld,
    log: &QuestLog,
) -> Option<&'a PackedGizmo> {
    if !world.hero.is_alive() || log.current_dialogue_line().is_some() {
        return None;
    }
    gizmos.iter().find(|g| {
        g.area_id == world.area_id
            && g.volumes.iter().any(|v| v.contains(world.hero.pos))
            && log.wants_trigger(&g.id)
    })
}

fn find_nearby_gizmo<'a>(
    gizmos: &'a [PackedGizmo],
    area_id: &str,
    pos: [f32; 3],
    max_dist: f32,
    log: &QuestLog,
) -> Option<&'a PackedGizmo> {
    let mut best = None;
    let mut best_d2 = max_dist * max_dist;
    for g in gizmos {
        if g.area_id != area_id
            || !log.wants_gizmo(&g.id)
            || (!g.volumes.is_empty() && log.wants_trigger(&g.id))
        {
            continue;
        }
        let d2 = (g.pos[0] - pos[0]).powi(2) + (g.pos[1] - pos[1]).powi(2);
        if d2 < best_d2 {
            best_d2 = d2;
            best = Some(g);
        }
    }
    best
}

/// Area-entry banner with the area's localized title from data.
fn announce_area(world: &mut CombatWorld, title: &str) {
    if !title.is_empty() {
        world.push_toast(format!("进入：{title}"), [0.96, 0.86, 0.62, 1.0]);
    }
}

/// Shared with the headless campaign so that actions have the same stats.
pub(crate) fn monster_table(pack: &PackRuntime) -> Vec<MonsterStats> {
    let dir = crate::areas::dir();
    let meta: HashMap<_, _> = pack
        .catalog
        .monster_meta()
        .into_iter()
        .map(|m| (m.id, (m.behavior, m.is_skeleton)))
        .collect();
    pack.world
        .monsters()
        .iter()
        .map(|m| {
            let (bh, skel) = meta.get(&m.id).copied().unwrap_or_default();
            MonsterStats {
                monster_type: dir.monster_types.get(&m.id).copied(),
                max_hp: m.max_hp,
                damage: m.damage,
                move_speed: m.move_speed,
                radius: m.radius,
                aggro_range: m.aggro_range,
                attack_range: m.attack_range,
                xp: m.xp,
                behavior: MonsterBehavior::from_u8(bh),
                is_skeleton: skel,
            }
        })
        .collect()
}

pub(crate) fn spawn_configured_boss(world: &mut CombatWorld, boss_def: Option<&PackedBossDef>) {
    if let Some(bd) = boss_def {
        let id = world.spawn_boss(
            &bd.id, &bd.name, bd.max_hp, bd.damage, bd.radius, bd.scale, bd.xp, None,
        );
        let dir = crate::areas::dir();
        if let Some(b) = world
            .monsters
            .iter_mut()
            .find(|m| m.id == id && m.boss_id.as_deref() == Some(bd.id.as_str()))
        {
            b.monster_type = dir.monster_types.get(&bd.id).copied();
            world.set_monster_skills(id, dir.skills(&bd.id));
        }
    }
}

fn handle_quest_event(world: &mut CombatWorld, ev: QuestEvent) -> bool {
    match ev {
        QuestEvent::StepAdvanced {
            quest_title,
            step_title,
        } => {
            world.sound_events.push(SoundEvent::QuestUpdate);
            world.push_toast(format!("任务更新：{step_title}"), [1.0, 0.88, 0.38, 1.0]);
            world.show_voice_banner(&quest_title, "", &step_title, 4.5);
            true
        }
        QuestEvent::QuestCompleted {
            quest_title,
            xp,
            gold,
            item_rarity,
            ..
        } => {
            let item = world
                .grant_quest_reward(xp, gold, item_rarity)
                .map(|it| it.display_name())
                .unwrap_or_default();
            world.push_toast(
                format!("任务完成：{quest_title}！+{xp}XP +{gold}G {item}"),
                [1.0, 0.68, 0.24, 1.0],
            );
            true
        }
    }
}

/// Boss the active quest step wants killed in `area_id`, if packed.
fn quest_boss(qlog: &QuestLog, bosses: &[PackedBossDef], area_id: &str) -> Option<PackedBossDef> {
    let id = qlog.wants_boss_in_area(area_id)?;
    bosses.iter().find(|b| b.id == id).cloned()
}

/// Monster kinds for quest waves in `area_id`: the area's own, else the nearest area's
/// by graph links and portals (towns borrow from the wilds next to them).
pub(crate) fn area_monster_pool(pack: &PackRuntime, area_id: &str) -> Vec<usize> {
    let dir = crate::areas::dir();
    let portals = pack.catalog.portals();
    let mut seen = vec![area_id.to_string()];
    let mut frontier = vec![area_id.to_string()];
    let act = dir.node(area_id).map(|n| n.act);
    while !frontier.is_empty() {
        let mut next = Vec::new();
        for a in &frontier {
            let own = dir.allowed_monsters(area_id, a);
            if !own.is_empty() {
                return own;
            }
            let linked = dir.node(a).map(|n| n.links.clone()).unwrap_or_default();
            let through_portals = portals
                .iter()
                .filter(|p| &p.from_area == a || &p.to_area == a)
                .map(|p| {
                    if &p.from_area == a {
                        p.to_area.clone()
                    } else {
                        p.from_area.clone()
                    }
                });
            for other in linked.into_iter().chain(through_portals) {
                if !seen.contains(&other) && dir.node(&other).map(|n| n.act) == act {
                    seen.push(other.clone());
                    next.push(other);
                }
            }
        }
        if next.is_empty() {
            break;
        }
        frontier = next;
    }
    Vec::new()
}

fn actor_hint(spawn: [f32; 3], k: usize) -> [f32; 2] {
    let ang = k as f32 * 1.3;
    [spawn[0] + 9.0 * ang.cos(), spawn[1] + 9.0 * ang.sin()]
}

/// Keep authored points exactly when accessible. Otherwise project onto the
/// spawn island, using the arrival ring only for missing coordinates.
pub(crate) fn place_unanchored(
    npcs: &mut [PackedTownNpc],
    gizmos: &mut [PackedGizmo],
    area_id: &str,
    nav: &NavWorld,
    spawn: [f32; 3],
    tiles: &[(i32, [f32; 2])],
) {
    let mut actors = npcs
        .iter_mut()
        .enumerate()
        .filter(|(_, n)| n.area_id == area_id)
        .map(|(k, n)| (k, &mut n.pos))
        .chain(
            gizmos
                .iter_mut()
                .enumerate()
                .filter(|(_, g)| g.area_id == area_id)
                .map(|(k, g)| (k + 64, &mut g.pos)),
        )
        .peekable();
    if actors.peek().is_none() {
        return;
    }
    // Area preparation checks the same component and propagates failures.
    let Ok(component) = nav.component(spawn) else {
        return;
    };
    for (k, pos) in actors {
        if !component.contains(*pos) {
            let hint = if pos[0].is_finite() && pos[1].is_finite() {
                [pos[0], pos[1]]
            } else {
                actor_hint(spawn, k)
            };
            if let Some(point) = component.nearest(hint) {
                *pos = point;
            }
        }
    }
    // The objective must actually have a reachable point in its original
    // bounds. Keep the manual fallback on layouts where no such tile exists.
    for gizmo in gizmos
        .iter_mut()
        .filter(|g| g.area_id == area_id && !g.volumes.is_empty())
    {
        for zone in std::mem::take(&mut gizmo.volumes) {
            let local = tiles
                .iter()
                .filter(|(scene, _)| *scene == zone.scene)
                .map(|(_, offset)| zone.translated(*offset));
            for volume in (zone.scene == -1).then_some(zone).into_iter().chain(local) {
                let [x, y, _] = volume.center;
                if let Some(point) = component.nearest_where([x, y], |p| volume.contains(p)) {
                    if gizmo.volumes.is_empty() {
                        gizmo.pos = point;
                    }
                    gizmo.volumes.push(volume);
                }
            }
        }
    }
}

pub(crate) fn place_portals(
    nav: &NavWorld,
    hint: Option<[f32; 2]>,
    portals: &mut [PackedPortal],
) -> Result<(), String> {
    let spawn = nav.find_spawn(hint).ok_or("no walkable portal spawn")?;
    let component = nav.component(spawn)?;
    for i in 0..portals.len() {
        let p = &portals[i];
        // The runtime breaks exact XY ties in favour of the last portal.
        // Keep that authored destination and relocate only shadowed alternatives.
        if component.contains(p.pos)
            && find_nearby_portal(portals, p.pos, 17.5).is_some_and(|q| q.to_area == p.to_area)
        {
            continue;
        }
        let hint = if p.pos[0].is_finite() && p.pos[1].is_finite() {
            [p.pos[0], p.pos[1]]
        } else {
            [spawn[0], spawn[1]]
        };
        // Two destinations on exactly the same point would shadow one another.
        let point = component
            .nearest_where(hint, |q| {
                !portals
                    .iter()
                    .any(|other| other.to_area != p.to_area && other.pos[..2] == q[..2])
            })
            .ok_or_else(|| format!("no reachable position for portal to {}", p.to_area))?;
        portals[i].pos = point;
    }
    Ok(())
}

/// A conversation's lines for the hero's class, with speakers named from the NPC list.
pub(crate) fn conv_lines(
    story: &Story,
    conv: i32,
    class: HeroClass,
    npcs: &[PackedTownNpc],
) -> Vec<opend3_sim::quest::DialogueLine> {
    let Some(c) = story.conversation(conv) else {
        return Vec::new();
    };
    opend3_sim::story::dialogue_lines(c, class, class.name_zh(), |id| {
        npcs.iter()
            .find(|n| n.id == id)
            .map(|n| n.name.clone())
            .unwrap_or_else(|| id.to_string())
    })
}

pub(crate) fn world_map_cursor(ui: &UiState, area_id: &str) -> usize {
    let cur = canonical_area(area_id);
    if !ui.world_nodes.is_empty() {
        ui.world_nodes.iter().position(|n| n.id == cur).unwrap_or(0)
    } else {
        0
    }
}

pub(crate) fn find_nearby_portal(
    portals: &[PackedPortal],
    pos: [f32; 3],
    max_dist: f32,
) -> Option<&PackedPortal> {
    let mut best: Option<&PackedPortal> = None;
    let mut best_d2 = max_dist * max_dist;
    for pt in portals {
        let d2 = (pt.pos[0] - pos[0]).powi(2) + (pt.pos[1] - pos[1]).powi(2);
        if d2 <= best_d2 {
            best_d2 = d2;
            best = Some(pt);
        }
    }
    best
}

#[allow(clippy::too_many_arguments)]
fn ensure_combat_skins_loaded(
    pack: &PackRuntime,
    source: &WorldSource,
    renderer: &mut Renderer,
    gpu: &mut GfxDevice,
    archetypes: &[PackedMonsterArchetype],
    boss_def: Option<&PackedBossDef>,
    need_boss: bool,
    skin_templates: &mut HashMap<i32, SkinTemplate>,
    clips: &mut HashMap<(i32, i32), PackedAnimClip>,
    weapon_apps: &mut HashMap<i32, GpuAppearance>,
    view_max_tex: u32,
) {
    for arch in archetypes {
        if !skin_templates.contains_key(&arch.app_sno)
            && load_skin_template(pack, renderer, gpu, skin_templates, arch.app_sno)
        {
            for a in arch.anims {
                load_clip(pack, clips, arch.app_sno, a);
            }
        }
        if arch.weapon_app_sno > 0 && !weapon_apps.contains_key(&arch.weapon_app_sno) {
            if let Ok(ga) = upload_static_app(
                source,
                renderer,
                gpu,
                arch.weapon_app_sno,
                view_max_tex.min(256),
            ) {
                weapon_apps.insert(arch.weapon_app_sno, ga);
            }
        }
    }
    if need_boss {
        if let Some(bd) = boss_def {
            if !skin_templates.contains_key(&bd.app_sno)
                && load_skin_template(pack, renderer, gpu, skin_templates, bd.app_sno)
            {
                for a in bd.anims {
                    load_clip(pack, clips, bd.app_sno, a);
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn evict_inactive_resources(
    renderer: &mut Renderer,
    gpu: &mut GfxDevice,
    hero_app_sno: i32,
    hero_weapon_sno: i32,
    hero_static: Option<&GpuAppearance>,
    skin_templates: &mut HashMap<i32, SkinTemplate>,
    clips: &mut HashMap<(i32, i32), PackedAnimClip>,
    weapon_apps: &mut HashMap<i32, GpuAppearance>,
) -> (usize, usize) {
    let drop_skins: Vec<i32> = skin_templates
        .keys()
        .copied()
        .filter(|&k| k != hero_app_sno)
        .collect();
    for k in drop_skins {
        if let Some(t) = skin_templates.remove(&k) {
            t.destroy(gpu);
        }
    }
    clips.retain(|&(app_sno, _), _| app_sno == hero_app_sno);
    let drop_weps: Vec<i32> = weapon_apps
        .keys()
        .copied()
        .filter(|&k| k != hero_weapon_sno)
        .collect();
    for k in drop_weps {
        if let Some(ga) = weapon_apps.remove(&k) {
            renderer.destroy_appearance(gpu, ga);
        }
    }
    let mut keep: HashSet<TextureId> = HashSet::new();
    if let Some(t) = skin_templates.get(&hero_app_sno) {
        t.collect_textures(&mut keep);
    }
    if let Some(ga) = hero_static {
        Renderer::collect_appearance_textures(ga, &mut keep);
    }
    if let Some(ga) = weapon_apps.get(&hero_weapon_sno) {
        Renderer::collect_appearance_textures(ga, &mut keep);
    }
    renderer.evict_unused_textures(gpu, &keep)
}

fn write_hero_save(
    path: &std::path::Path,
    world: &CombatWorld,
    qlog: &QuestLog,
    muted: bool,
) -> Result<(), String> {
    hero_snapshot(world, qlog, muted).write_atomic(path)
}

pub(crate) fn hero_snapshot(world: &CombatWorld, qlog: &QuestLog, muted: bool) -> SaveData {
    SaveData {
        version: SAVE_FORMAT_VERSION,
        hero_class: world.hero.class.id().into(),
        area_id: world.area_id.clone(),
        level: world.hero.level,
        xp: world.hero.xp,
        kills: world.hero.kills,
        muted,
        inventory: world.hero.inventory.clone(),
        completed_quests: qlog.completed.clone(),
        quest_checkpoint: qlog.checkpoint(),
        skill_snos: world
            .hero
            .skills
            .iter()
            .map(|s| s.power_sno.max(0) as u32)
            .collect(),
        skill_runes: world.hero.skill_runes.to_vec(),
        passive_snos: Some(world.hero.equipped_passives.clone()),
    }
}

fn build_hero_skill_pools(
    pack: &PackRuntime,
    power_names: &HashMap<i32, String>,
    cast_inputs: &opend3_pack::model::casts::CastTable,
    elements: &opend3_pack::model::runes::Elements,
    hits: &opend3_pack::model::hits::HitTable,
) -> HashMap<HeroClass, (Vec<SkillSpec>, Vec<PassiveSpec>)> {
    let entries = pack.catalog.skill_catalog();
    let mut out = HashMap::new();
    for cls in HeroClass::ALL {
        let starters = cls.build_skills(power_names);
        let mut actives = Vec::new();
        let mut passives = Vec::new();
        let mut seen_a = HashSet::new();
        let mut seen_p = HashSet::new();
        for e in entries
            .iter()
            .filter(|e| HeroClass::from_str_loose(&e.hero_id) == Some(cls) || e.hero_id == cls.id())
        {
            if e.is_passive {
                if seen_p.insert(e.power_sno) {
                    passives.push(PassiveSpec::from_catalog(
                        e.power_sno,
                        &e.internal_name,
                        &e.display_name,
                        e.unlock_level,
                    ));
                }
            } else if seen_a.insert(e.power_sno) {
                let mut skill = synthesize_skill_spec(
                    cls,
                    &starters,
                    e.power_sno,
                    e.category,
                    e.unlock_level,
                    &e.internal_name,
                    &e.display_name,
                    e.runes.clone(),
                    e.dmg_formula.clone(),
                    e.sf_scalars,
                );
                skill.elements = elements.get(&e.power_sno).copied();
                if skill.effect.single_hit() {
                    if let Some(row) = hits.get(&e.power_sno) {
                        skill.hits = *row;
                    }
                }
                if let Some(values) = cast_inputs.get(&e.power_sno) {
                    skill.casts = *values;
                }
                actives.push(skill);
            }
        }
        // Guarantee all 4 starter skills are present even if a SkillKit omits one.
        for s in &starters {
            if !actives.iter().any(|a| a.power_sno == s.power_sno) {
                actives.push(s.clone());
            }
        }
        let starter_rank = |sno: i32| -> usize {
            starters
                .iter()
                .position(|s| s.power_sno == sno)
                .unwrap_or(100)
        };
        actives.sort_by_key(|s| (starter_rank(s.power_sno), s.unlock_level, s.power_sno));
        passives.sort_by_key(|p| (p.unlock_level, p.power_sno));
        out.insert(cls, (actives, passives));
    }
    out
}

fn restore_hero(
    world: &mut CombatWorld,
    opts: &Opts,
    loaded_save: Option<&SaveData>,
    power_names: &HashMap<i32, String>,
    hero_skill_pools: &HashMap<HeroClass, (Vec<SkillSpec>, Vec<PassiveSpec>)>,
) -> HeroClass {
    let mut desired_class = opts
        .hero_class
        .as_deref()
        .and_then(HeroClass::from_str_loose)
        .unwrap_or(HeroClass::Barbarian);
    if let Some(sv) = loaded_save {
        world.hero.level = sv.level.max(1);
        world.hero.xp = sv.xp;
        world.hero.kills = sv.kills;
        world.hero.inventory = sv.inventory.clone();
        if opts.hero_class.is_none() {
            if let Some(saved_cls) = HeroClass::from_str_loose(&sv.hero_class) {
                desired_class = saved_cls;
            }
        }
    }
    world
        .hero
        .set_class(desired_class, power_names, &world.exp_table);
    apply_hero_skill_pools(&mut world.hero, hero_skill_pools);
    if let Some(sv) = loaded_save {
        if opts.hero_class.is_none()
            || HeroClass::from_str_loose(&sv.hero_class) == Some(desired_class)
        {
            if let Some(passives) = &sv.passive_snos {
                world.hero.restore_passives(passives);
            }
            for (slot, &sno) in sv.skill_snos.iter().take(ACTIVE_SKILL_SLOTS).enumerate() {
                let _ = world.hero.equip_skill_by_sno(slot, sno as i32);
            }
            for (slot, &rn) in sv.skill_runes.iter().take(ACTIVE_SKILL_SLOTS).enumerate() {
                world.hero.skill_runes[slot] = rn.min(5);
            }
        }
    }
    desired_class
}

fn apply_hero_skill_pools(
    hero: &mut HeroSim,
    pools: &HashMap<HeroClass, (Vec<SkillSpec>, Vec<PassiveSpec>)>,
) {
    if let Some((a, p)) = pools.get(&hero.class) {
        hero.set_skill_pools(a.clone(), p.clone());
    }
}

/// Resolve against the packed roster once per placement. Never substitute an
/// ambient actor or pick one arbitrarily when IDs collide.
pub(crate) fn spawn_quest_sites(
    world: &mut CombatWorld,
    stats: &[MonsterStats],
    actors: &[PackedMonsterArchetype],
    sites: &[KillSite],
) -> Result<(), String> {
    world.add_quest_sites(stats, sites, |id| {
        let mut found = actors.iter().enumerate().filter(|(_, a)| a.id == id);
        let (index, _) = found.next()?;
        found.next().is_none().then_some(index)
    })
}

/// Consume the entire tick, even when a death advances the step. Never
/// replay leftover events against the next set of objectives.
pub(crate) fn report_site_deaths(
    world: &mut CombatWorld,
    log: &mut QuestLog,
    actors: &[PackedMonsterArchetype],
) -> Option<QuestEvent> {
    world.defeated_sites.drain(..).find_map(|death| {
        let actor = actors.get(death.kind_idx)?;
        log.on_site_defeat(&world.area_id, &actor.id, &death)
    })
}

fn filter_archetypes(
    all: &[PackedMonsterArchetype],
    allowed: &[usize],
) -> Vec<PackedMonsterArchetype> {
    let mut seen = HashSet::new();
    allowed
        .iter()
        .filter(|&&i| seen.insert(i))
        .filter_map(|&i| all.get(i).cloned())
        .collect()
}

fn area_prop_seed(area_id: &str, seed_override: Option<u64>) -> u64 {
    let mut h = seed_override.unwrap_or(0x9E37_79B9_7F4A_7C15);
    for b in area_id.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x1000_0000_01B3);
    }
    h
}

/// Linux reports a high water mark for the entire process, including loading.
fn peak_rss_kib() -> Result<Option<u64>, String> {
    if !cfg!(target_os = "linux") {
        return Ok(None);
    }
    let status = std::fs::read_to_string("/proc/self/status").map_err(|e| e.to_string())?;
    let value = status.lines().find_map(|line| {
        line.strip_prefix("VmHWM:")?
            .split_whitespace()
            .next()?
            .parse()
            .ok()
    });
    value
        .map(Some)
        .ok_or_else(|| "Linux did not report VmHWM".into())
}
