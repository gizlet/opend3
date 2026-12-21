//! End-to-end offline packing pipeline (`CASC` -> `.opend3/{pack.json,textures.od3tex,world.od3pak}`)
//! and runtime pack handle (`PackRuntime`).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use game_kit_pack::dds::DecodedTexture;
use game_kit_pack::etc2::{encode_etc2_mipchain, EncodedEtc2Texture};
use game_kit_pack::texpack::{write_texture_pack_with_spec, TexturePack};
use opend3_formats::anim::Anim;
use opend3_formats::appearance::Appearance;
use opend3_formats::casc::CascArchive;
use opend3_formats::scene::Scene;
use opend3_formats::texture::decode_texture_sno;
use opend3_formats::SnoGroup;

use crate::anim::bake_anim_clip;
use crate::archive::{
    write_world_pack, PackedMonsterArchetype, WorldPack, WorldPackInput, OD3TEX_SPEC,
    PACK_AUDIO_FILE, PACK_CATALOG_FILE, PACK_DIR_NAME, PACK_FORMAT_VERSION, PACK_MANIFEST_FILE,
    PACK_TEXTURES_FILE, PACK_WORLD_FILE,
};
use crate::audio::{collect_core_audio, write_audio_pack, AudioPack};
use crate::catalog::{
    collect_game_catalog, CatalogPack, PackedAreaContent, PackedBossDef, PackedMonsterMeta,
    PackedMonsterSkills, PackedShake, PackedSkill,
};
use crate::floor::bake_five_layer_floor;
use crate::gzla::{write_split_gzla_stages, GzlaShardReport};
use crate::manifest::{find_pack_dir, PackManifest};
use crate::mesh::{optimize_appearance, MeshOptParams, MeshOptStats, TextureQueue, TextureSource};
use crate::preset::{
    collect_scene_props, resolve_hero_anims, resolve_hero_appearance_sno, resolve_monster_names,
    HERO_WEAPON_APP_SNO,
};
use crate::ui_atlas::{
    build_fx_atlas, build_menu_atlas, build_ui_atlas, FX_ATLAS_KEY, UI_ATLAS_KEY, UI_MENU_ATLAS_KEY,
};
use crate::video::{build_video_pack_from_casc, VideoPack, PACK_VIDEO_FILE};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackMode {
    /// Pack all areas and dependencies reached by the selected acts.
    Subset,
    /// Also collect unreferenced scenes and props from the entire archive.
    Full,
}

impl PackMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Subset => "subset",
            Self::Full => "full",
        }
    }

    pub fn parse(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "subset" => Ok(Self::Subset),
            "full" => Ok(Self::Full),
            other => Err(format!("unknown --mode `{other}` (expected subset|full)")),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackProfile {
    Rk3326,
    H700,
    Desktop,
}

impl PackProfile {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Rk3326 => "rk3326",
            Self::H700 => "h700",
            Self::Desktop => "desktop",
        }
    }

    pub fn parse(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "rk3326" => Ok(Self::Rk3326),
            "h700" | "a133p" => Ok(Self::H700),
            "desktop" => Ok(Self::Desktop),
            other => Err(format!(
                "unknown --profile `{other}` (expected rk3326|h700|desktop)"
            )),
        }
    }
}

#[derive(Clone, Debug)]
pub struct PackOptions {
    pub mode: PackMode,
    pub profile: PackProfile,
    pub max_tex_dim: u32,
    pub lightmap_max_dim: u32,
    pub floor_bake_size: u32,
    pub chunk_size: f32,
    pub scene_qem_ratio: f32,
    pub scene_qem_err: f64,
    pub prop_qem_ratio: f32,
    pub prop_qem_err: f64,
    pub locale: Option<String>,
    /// Optional cap on extra scenes in `PackMode::Full` (for quick verification).
    pub limit_scenes: Option<usize>,
    /// Also emit Gizlet `.gzla` Schema 1 split-asset staging directories (`<out>/gzla/`).
    pub split_gzla: bool,
    /// Optional override for the client-side offline loot model.
    pub loot_policy: Option<String>,
    /// This pack is one act of a split pack set (`<root>/act<N>/`).
    pub split_act: Option<u8>,
    /// Also transcode CASC `.ogv` cutscenes into `.opend3/video.od3vid` using host `ffmpeg`.
    pub with_videos: bool,
    /// Acts (1-5) whose areas are packed.
    pub acts: Vec<u8>,
    /// Tiles kept per stitched tileset pool.
    pub pool_tiles: usize,
    /// Optional build-time cap on monster kinds. The runtime separately limits
    /// the number of resident skins drawn from these weighted candidates.
    pub monsters_per_area: usize,
}

impl PackOptions {
    pub fn for_profile(profile: PackProfile) -> Self {
        match profile {
            PackProfile::Rk3326 => Self {
                mode: PackMode::Subset,
                profile,
                max_tex_dim: 1024,
                lightmap_max_dim: 512,
                floor_bake_size: 2048,
                chunk_size: 80.0,
                scene_qem_ratio: 0.44,
                scene_qem_err: 0.35,
                prop_qem_ratio: 0.72,
                prop_qem_err: 0.10,
                locale: None,
                limit_scenes: None,
                split_gzla: false,
                loot_policy: None,
                split_act: None,
                with_videos: false,
                acts: vec![1],
                pool_tiles: crate::world_build::DEFAULT_POOL_TILES,
                monsters_per_area: usize::MAX,
            },
            PackProfile::H700 => Self {
                mode: PackMode::Subset,
                profile,
                max_tex_dim: 512,
                lightmap_max_dim: 512,
                floor_bake_size: 1024,
                chunk_size: 120.0,
                scene_qem_ratio: 0.78,
                scene_qem_err: 0.14,
                prop_qem_ratio: 0.85,
                prop_qem_err: 0.08,
                locale: None,
                limit_scenes: None,
                split_gzla: false,
                loot_policy: None,
                split_act: None,
                with_videos: false,
                acts: vec![1],
                pool_tiles: crate::world_build::DEFAULT_POOL_TILES,
                monsters_per_area: usize::MAX,
            },
            PackProfile::Desktop => Self {
                mode: PackMode::Subset,
                profile,
                max_tex_dim: 512,
                lightmap_max_dim: 1024,
                floor_bake_size: 1024,
                chunk_size: 120.0,
                scene_qem_ratio: 0.80,
                scene_qem_err: 0.10,
                prop_qem_ratio: 0.85,
                prop_qem_err: 0.08,
                locale: None,
                limit_scenes: None,
                split_gzla: false,
                loot_policy: None,
                split_act: None,
                with_videos: false,
                acts: vec![1],
                pool_tiles: crate::world_build::DEFAULT_POOL_TILES,
                monsters_per_area: usize::MAX,
            },
        }
    }
}

impl Default for PackOptions {
    fn default() -> Self {
        Self::for_profile(PackProfile::Rk3326)
    }
}

#[derive(Clone, Debug)]
pub struct PackReport {
    pub manifest: PackManifest,
    pub elapsed_secs: f32,
    pub skipped_textures: usize,
    pub gzla_shards: Vec<GzlaShardReport>,
}

/// Opened runtime pack directory containing `pack.json`, `textures.od3tex`, `world.od3pak`,
/// and optional `catalog.od3cat` / `audio.od3aud` sidecars.
pub struct PackRuntime {
    pub manifest: PackManifest,
    pub world: WorldPack,
    pub textures: TexturePack,
    pub catalog: CatalogPack,
    pub audio: Option<AudioPack>,
    pub video: Option<VideoPack>,
}

impl PackRuntime {
    /// Detect and open `<data_dir>/.opend3/pack.json`. Returns `Ok(None)` if not a packed directory.
    pub fn try_open<P: AsRef<Path>>(data_dir: P) -> Result<Option<Self>, String> {
        let Some(pack_dir) = find_pack_dir(data_dir) else {
            return Ok(None);
        };
        let manifest = PackManifest::read_from_file(pack_dir.join(PACK_MANIFEST_FILE))?;
        let world = WorldPack::open(pack_dir.join(PACK_WORLD_FILE))
            .map_err(|e| format!("failed to open {PACK_WORLD_FILE}: {e}"))?;
        let textures = TexturePack::open_with_spec(pack_dir.join(PACK_TEXTURES_FILE), OD3TEX_SPEC)
            .map_err(|e| format!("failed to open {PACK_TEXTURES_FILE}: {e}"))?;
        let cat_path = pack_dir.join(PACK_CATALOG_FILE);
        let catalog = if cat_path.is_file() {
            CatalogPack::open(&cat_path)
                .map_err(|e| format!("failed to open {PACK_CATALOG_FILE}: {e}"))?
        } else {
            CatalogPack::default()
        };
        let aud_path = pack_dir.join(PACK_AUDIO_FILE);
        let aud_split = pack_dir.join("audio").join(PACK_AUDIO_FILE);
        let audio = if aud_path.is_file() {
            Some(
                AudioPack::open(&aud_path)
                    .map_err(|e| format!("failed to open {PACK_AUDIO_FILE}: {e}"))?,
            )
        } else if aud_split.is_file() {
            Some(
                AudioPack::open(&aud_split)
                    .map_err(|e| format!("failed to open audio/{PACK_AUDIO_FILE}: {e}"))?,
            )
        } else {
            None
        };
        let vid_path = pack_dir.join(PACK_VIDEO_FILE);
        let vid_split = pack_dir.join("videos").join(PACK_VIDEO_FILE);
        let video = if vid_path.is_file() {
            Some(
                VideoPack::open(&vid_path)
                    .map_err(|e| format!("failed to open {PACK_VIDEO_FILE}: {e}"))?,
            )
        } else if vid_split.is_file() {
            Some(
                VideoPack::open(&vid_split)
                    .map_err(|e| format!("failed to open videos/{PACK_VIDEO_FILE}: {e}"))?,
            )
        } else {
            None
        };
        Ok(Some(Self {
            manifest,
            world,
            textures,
            catalog,
            audio,
            video,
        }))
    }
}

fn packed_area_content(content: &crate::model::content::WorldContent) -> Vec<PackedAreaContent> {
    content
        .areas
        .iter()
        .map(|a| PackedAreaContent {
            area_id: a.area_id.clone(),
            monsters: a.monsters.clone(),
            weights: a.weights.clone(),
            bosses: a.bosses.clone(),
        })
        .collect()
}

fn packed_skillsets(content: &crate::model::content::WorldContent) -> Vec<PackedMonsterSkills> {
    let skills_of = |m: &crate::model::content::MonsterData| {
        use crate::model::powers::PowerArchetype as A;
        let mut out: Vec<PackedSkill> = Vec::new();
        for (i, p) in m.powers.iter().enumerate() {
            let kind = match p.archetype {
                A::AreaBurst => 0,
                A::Summon => 1,
                A::Movement => 2,
                A::Hazard => 3,
                A::Projectile if i > 0 || m.behavior != crate::model::content::behavior::RANGED => {
                    4
                }
                A::Buff => 5,
                A::OnDeath if p.params.damage > 0. => 6,
                A::Melee if i > 0 => 0,
                A::Melee | A::Projectile => 7,
                _ => continue,
            };
            out.push(PackedSkill {
                kind,
                params: p.params,
                range: p.range,
                cooldown: p.cooldown,
            });
        }
        out
    };
    let mut seen = BTreeSet::new();
    let mut result = Vec::new();
    for (m, boss) in content
        .monsters
        .iter()
        .map(|m| (m, false))
        .chain(content.bosses.iter().map(|b| (&b.monster, true)))
    {
        let skills = skills_of(m);
        if (boss || !skills.is_empty()) && seen.insert(&m.id) {
            result.push(PackedMonsterSkills {
                id: m.id.clone(),
                skills,
            });
        }
    }
    result
}

fn monster_meta(content: &crate::model::content::WorldContent) -> Vec<PackedMonsterMeta> {
    content
        .monsters
        .iter()
        .map(|m| PackedMonsterMeta {
            id: m.id.clone(),
            behavior: m.behavior,
            is_skeleton: m.is_skeleton,
            area_mask: 0,
        })
        .collect()
}

fn monster_types(content: &crate::model::content::WorldContent) -> BTreeMap<String, i32> {
    content
        .monsters
        .iter()
        .chain(content.bosses.iter().map(|b| &b.monster))
        .filter_map(|m| Some((m.id.clone(), m.info.stats.as_ref()?.monster_type)))
        .collect()
}

/// Development shortcut: rebuild only the story (quests, conversations, story NPCs and
/// gizmos) of an existing pack from the CASC data, leaving meshes, textures and audio as
/// they are. New voice clips are not added; run a full pack for those.
pub fn refresh_story<P: AsRef<Path>>(
    casc_dir: P,
    out_dir: P,
    opts: &PackOptions,
) -> Result<String, String> {
    let arc = CascArchive::open(casc_dir.as_ref(), opts.locale.as_deref())
        .map_err(|e| format!("failed to open CASC archive: {e}"))?;
    let pack = PackRuntime::try_open(out_dir.as_ref())?
        .ok_or_else(|| "--story-only needs an existing pack in --out".to_string())?;
    let pack_dir = find_pack_dir(out_dir.as_ref()).ok_or("pack dir not found")?;
    let model = crate::model::DataModel::build(&arc);
    let existing = pack
        .catalog
        .world_nodes()
        .into_iter()
        .map(|n| n.act)
        .collect::<BTreeSet<_>>();
    if existing != opts.acts.iter().copied().collect()
        || pack.manifest.source_version != arc.build().version
        || pack.manifest.locale != arc.active_locale().unwrap_or_default()
    {
        return Err(
            "story refresh requires the same installed acts, data version and locale".into(),
        );
    }
    let graph = model.campaign_graph(&arc, &opts.acts);
    if crate::world_build::world_nodes(&model, &graph) != pack.catalog.world_nodes() {
        return Err(
            "story refresh would change the world graph, run a full pack without --story-only"
                .into(),
        );
    }
    let content =
        crate::model::content::build_content(&arc, &model, &graph, opts.monsters_per_area);
    let mut story = crate::model::story::build_story(&arc, &model, &graph, &content, &opts.acts);
    crate::world_build::verify_quest_rooms(&arc, &model, &graph, &story, &pack.world)?;
    crate::model::items::merge_services(
        &mut story.npcs,
        crate::model::items::town_services(&arc, &model, &graph),
    );
    let mut apps = BTreeMap::new();
    let mut clips = BTreeSet::new();
    let mut aset_cache = HashMap::new();
    let scenes: Vec<_> = story
        .story
        .quests
        .iter()
        .flat_map(|q| &q.steps)
        .flat_map(|s| &s.sets)
        .flat_map(|s| &s.objectives)
        .filter_map(|o| Some((o.area.as_str(), o.scene?)))
        .collect();
    let actor_areas = story
        .npcs
        .iter()
        .chain(&story.gizmos)
        .map(|a| a.area_id.as_str())
        .chain(scenes.iter().map(|(area, _)| *area))
        .collect::<BTreeSet<_>>();
    let fixed_areas = graph
        .nodes
        .iter()
        .filter(|n| {
            actor_areas.contains(n.plan.id.as_str())
                && !matches!(n.plan.kind, crate::model::AreaLayoutKind::Stitched { .. })
        })
        .map(|n| pack.world.read_area(&n.plan.id).map_err(|e| e.to_string()))
        .collect::<Result<Vec<_>, _>>()?;
    // A matching graph alone cannot establish that an old pack contains
    // the same fixed tile. Check before replacing any catalog data.
    for (area, scene) in scenes {
        let matches = fixed_areas
            .iter()
            .filter(|a| a.id == area)
            .flat_map(|a| &a.tiles)
            .filter(|t| {
                [t.origin_x, t.origin_y] == scene.origin
                    && t.app_sno == scene.appearance
                    && [t.squares_x, t.squares_y] == scene.cells
            })
            .count();
        if matches != 1 {
            return Err(format!(
                "story refresh needs scene {} in {area}, run a full pack",
                scene.sno
            ));
        }
    }
    let (npcs, gizmos) = crate::catalog::story_actors_to_packed(
        &arc,
        &story,
        &fixed_areas,
        &mut apps,
        &mut clips,
        &mut aset_cache,
    );
    let missing_model = npcs
        .iter()
        .map(|n| n.app_sno)
        .chain(gizmos.iter().map(|g| g.app_sno))
        .any(|sno| sno > 0 && !pack.world.has_appearance(sno));
    let missing_actor = content
        .monsters
        .iter()
        .any(|m| !pack.world.monsters().iter().any(|p| p.id == m.id));
    let bosses = pack.catalog.bosses();
    let changed_boss = content.bosses.iter().any(|b| {
        let m = &b.monster;
        !bosses.iter().any(|p| {
            p.id == m.id
                && p.actor_sno == m.info.actor_sno
                && p.app_sno == m.info.appearance_sno
                && p.anims == m.info.anims
        })
    }) || bosses
        .iter()
        .any(|p| !content.bosses.iter().any(|b| b.monster.id == p.id));
    if changed_boss {
        return Err(
            "story refresh would change boss assets, run a full pack without --story-only".into(),
        );
    }
    let available_audio = pack
        .audio
        .as_ref()
        .map(|a| a.keys().into_iter().collect::<BTreeSet<_>>());
    let missing_voice = story.voices.iter().any(|(key, _, _)| {
        !available_audio
            .as_ref()
            .is_some_and(|keys| keys.contains(key))
    });
    if missing_actor || missing_model || missing_voice {
        return Err(format!("story refresh needs new assets (monster={missing_actor}, appearance={missing_model}, voice={missing_voice}), run a full pack without --story-only"));
    }
    let mut catalog = pack.catalog;
    catalog.set_area_content(&packed_area_content(&content));
    catalog.set_monster_meta(&monster_meta(&content));
    catalog.set_monster_skills(&packed_skillsets(&content));
    catalog.set_monster_types(&monster_types(&content));
    if let Some(text) = &opts.loot_policy {
        opend3_sim::items::DropPolicy::parse(text)?;
        catalog.set_section(crate::catalog::TAG_LOOT_POLICY, text.as_bytes().to_vec());
    }
    // Economy: keep the weapon models already packed.
    let economy = crate::model::items::build_economy(&arc);
    let mut weapon_apps: BTreeSet<i32> = catalog
        .items()
        .iter()
        .map(|i| i.app_sno)
        .filter(|&a| a > 0)
        .collect();
    let (mut items, affixes, recipes, gems, gem_recipes) =
        crate::catalog::economy_to_packed(&arc, &economy, &mut weapon_apps, &mut apps);
    for it in &mut items {
        if it.app_sno > 0 && !pack.world.has_appearance(it.app_sno) {
            it.app_sno = -1;
        }
    }
    catalog.set_items(&items);
    catalog.set_equipment_sets(&economy.sets);
    catalog.set_cast_inputs(&economy.cast_inputs, economy.discipline.as_ref());
    catalog.set_rune_data(&economy.runes);
    catalog.set_weapon_hits(&economy.hits);
    catalog.set_primary_gains(&economy.primary);
    catalog.set_affix_groups(&economy.groups);
    catalog.set_passive_rules(&economy.passives);
    catalog.set_passive_targets(&economy.passive_targets);
    catalog.set_passive_extras(&economy.passive_extras);
    catalog.set_healing_curve(economy.healing_curve.as_ref());
    catalog.set_affixes(&affixes);
    catalog.set_recipes(&recipes);
    catalog.set_gems(&gems, &gem_recipes);
    catalog.set_town_npcs(&npcs);
    catalog.set_gizmos(&gizmos);
    catalog.set_story(&story.story);
    let mut manifest = pack.manifest;
    let temp = pack_dir.join("catalog.od3cat.new");
    let updated = catalog.write_to_file(&temp).map_err(|e| e.to_string())?;
    fs::rename(temp, pack_dir.join(PACK_CATALOG_FILE)).map_err(|e| e.to_string())?;
    manifest.total_bytes = manifest.total_bytes.saturating_sub(manifest.catalog_bytes) + updated;
    manifest.catalog_bytes = updated;
    manifest.item_count = items.len();
    manifest.write_to_file(pack_dir.join(PACK_MANIFEST_FILE))?;
    if opts.split_gzla {
        write_split_gzla_stages(&pack_dir, out_dir.as_ref(), opts.split_act)?;
    } else if out_dir.as_ref().join("gzla").is_dir() {
        eprintln!(
            "Existing staging directories were not refreshed. Use --split-gzla to regenerate them."
        );
    }
    let st = &story.stats;
    Ok(format!(
        "story: {} quests, {} steps, {}/{} objectives bound ({} inferred, {} unresolved), {} conversations, {} NPCs, {} gizmos; economy: {} items, {} affixes, {} recipes, {} gems",
        st.quests,
        st.steps,
        st.concrete,
        st.objectives,
        st.approximate,
        st.scripted,
        st.conversations,
        npcs.len(),
        gizmos.len(),
        items.len(),
        affixes.len(),
        recipes.len(),
        gems.len()
    ))
}

/// Compile a read-only CASC installation into `<out_dir>/.opend3/`.
pub fn build_pack<P: AsRef<Path>>(
    casc_dir: P,
    out_dir: P,
    opts: &PackOptions,
) -> Result<PackReport, String> {
    let t0 = Instant::now();
    let weights = opts
        .loot_policy
        .as_deref()
        .unwrap_or(include_str!("../../opend3-sim/rules/loot.policy"));
    opend3_sim::items::DropPolicy::parse(weights)?;
    let arc = CascArchive::open(casc_dir.as_ref(), opts.locale.as_deref())
        .map_err(|e| format!("failed to open CASC archive: {e}"))?;
    eprintln!(
        "Pack: opened CASC {} {} (locale={:?}) in {:.2}s",
        arc.build().branch,
        arc.build().version,
        arc.active_locale(),
        t0.elapsed().as_secs_f32()
    );

    // Map `app_sno -> (is_scene, single_tile)` so each appearance uses the right QEM & chunk preset.
    let mut needed_apps: BTreeMap<i32, (bool, bool)> = BTreeMap::new();
    let mut needed_clips: BTreeSet<(i32, i32)> = BTreeSet::new();
    let t_model = Instant::now();
    let model = crate::model::DataModel::build(&arc);
    let built = crate::world_build::build_world(
        &arc,
        &model,
        &opts.acts,
        opts.pool_tiles,
        &mut needed_apps,
        &mut needed_clips,
    )?;
    eprintln!(
        "Pack: acts {:?} -> {} areas ({} stitched pool tiles, {} portals) from data in {:.2}s",
        opts.acts,
        built.nodes.len(),
        built.pools.len(),
        built.portals.len(),
        t_model.elapsed().as_secs_f32()
    );
    if opts.acts.is_empty()
        || opts
            .acts
            .iter()
            .any(|a| !built.nodes.iter().any(|n| n.act == *a))
    {
        return Err(format!(
            "requested acts {:?} contain missing world data",
            opts.acts
        ));
    }
    let mut areas = built.areas;
    let drlg_pool_tiles = built.pools;

    let mut aset_cache = HashMap::new();
    let hero_app_sno = resolve_hero_appearance_sno(&arc);
    needed_apps.entry(hero_app_sno).or_insert((false, false));
    let hero_weapon_app_sno = if arc.read_sno(HERO_WEAPON_APP_SNO).is_ok() {
        needed_apps
            .entry(HERO_WEAPON_APP_SNO)
            .or_insert((false, false));
        HERO_WEAPON_APP_SNO
    } else {
        -1
    };
    let hero_anims = resolve_hero_anims(&arc, &mut aset_cache);
    for a in hero_anims {
        if a > 0 {
            needed_clips.insert((hero_app_sno, a));
        }
    }

    let t_cat = Instant::now();
    let mut cat_summary = collect_game_catalog(
        &arc,
        hero_weapon_app_sno,
        (&model, &built.graph),
        &mut needed_apps,
        &mut needed_clips,
        &mut aset_cache,
    );
    let (world_nodes, portals) = (built.nodes, built.portals);
    cat_summary.catalog.set_drlg_pools(&drlg_pool_tiles);
    cat_summary.catalog.set_world_nodes(&world_nodes);
    cat_summary.catalog.set_portals(&portals);
    let mut shakes = Vec::new();
    for e in arc.all_in_group(SnoGroup::Shakes as i32) {
        if let Ok(raw) = arc.read_sno(e.sno_id) {
            if let Ok(sh) = opend3_formats::world_data::ShakeRecord::parse(&raw) {
                if sh.duration > 0.01 && sh.amplitude > 0.001 && shakes.len() < 64 {
                    shakes.push(PackedShake {
                        id: e.name.clone(),
                        sno_id: sh.sno_id,
                        duration: sh.duration.clamp(0.05, 2.0),
                        amplitude: sh.amplitude.clamp(0.05, 5.0),
                        frequency: sh.frequency.clamp(5.0, 120.0),
                    });
                }
            }
        }
    }
    cat_summary.catalog.set_shakes(&shakes);
    eprintln!(
        "Pack: catalog built ({} items, {} weapon models, {} heroes, {} powers, {} affixes, {} bosses, {} lore, {} town NPCs) in {:.2}s",
        cat_summary.item_count,
        cat_summary.packed_weapon_apps,
        cat_summary.hero_count,
        cat_summary.power_count,
        cat_summary.affix_count,
        cat_summary.boss_count,
        cat_summary.lore_count,
        cat_summary.npc_count,
        t_cat.elapsed().as_secs_f32()
    );
    let (lv1_hp, lv1_dmg) = cat_summary
        .monster_levels
        .first()
        .copied()
        .unwrap_or((3.26, 2.51));

    let monster_names = resolve_monster_names(&arc);
    let t_content = Instant::now();
    let content =
        crate::model::content::build_content(&arc, &model, &built.graph, opts.monsters_per_area);
    let mut monsters = Vec::new();
    // Monster level 1 scaling anchors readable early-game numbers; `Monster` scalars set the
    // relative strength of each kind.
    let stats_of = |m: &crate::model::content::MonsterData, boss: bool| {
        let s = m.info.stats.as_ref();
        let hp_scalar = s.map_or(1.0, |s| s.hp_scalar);
        let dmg_scalar = s.map_or(1.0, |s| s.damage_scalar);
        let xp_scalar = s.map_or(1.0, |s| s.xp_scalar);
        let ranged = m.behavior == crate::model::content::behavior::RANGED;
        let (hp_lo, hp_hi) = if boss { (600.0, 4200.0) } else { (40.0, 420.0) };
        let hp = (lv1_hp * 36.0 * hp_scalar).clamp(hp_lo, hp_hi);
        let dmg = (lv1_dmg * 5.2 * dmg_scalar).clamp(6.0, if boss { 40.0 } else { 32.0 });
        let xp = ((if boss { 400.0 } else { 30.0 }) * hp_scalar.sqrt() * xp_scalar.clamp(0.5, 2.5))
            .round() as u32;
        let aggro = s.map_or(48.0, |s| s.aggro_radius).clamp(42.0, 75.0);
        let reach = m.powers.first().map_or(6.0, |p| p.range);
        let atk = if m.behavior == opend3_sim::combat::MonsterBehavior::StationaryMelee as u8 {
            s.map_or(reach, |s| s.attack_range)
        } else if ranged {
            reach.clamp(24.0, 38.0)
        } else {
            reach.clamp(6.8, 12.0)
        };
        (hp, dmg, xp, aggro, atk)
    };
    let add_render = |m: &crate::model::content::MonsterData,
                      needed_apps: &mut BTreeMap<i32, (bool, bool)>,
                      needed_clips: &mut BTreeSet<(i32, i32)>| {
        needed_apps
            .entry(m.info.appearance_sno)
            .or_insert((false, false));
        for a in m.info.anims {
            if a > 0 {
                needed_clips.insert((m.info.appearance_sno, a));
            }
        }
    };
    let display = |m: &crate::model::content::MonsterData| {
        monster_names
            .get(&m.id)
            .cloned()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| m.info.name.clone())
    };
    for m in &content.monsters {
        add_render(m, &mut needed_apps, &mut needed_clips);
        let (max_hp, damage, xp, aggro_range, attack_range) = stats_of(m, false);
        monsters.push(PackedMonsterArchetype {
            id: m.id.clone(),
            name: display(m),
            app_sno: m.info.appearance_sno,
            weapon_app_sno: -1,
            anims: m.info.anims,
            max_hp,
            damage,
            move_speed: if m.behavior == opend3_sim::combat::MonsterBehavior::StationaryMelee as u8
            {
                0.
            } else {
                12.
            },
            radius: 2.3,
            aggro_range,
            attack_range,
            xp,
        });
    }
    let mut bosses = Vec::new();
    for b in &content.bosses {
        let m = &b.monster;
        if bosses.iter().any(|x: &PackedBossDef| x.id == m.id) {
            continue;
        }
        add_render(m, &mut needed_apps, &mut needed_clips);
        let (max_hp, damage, xp, _, _) = stats_of(m, true);
        bosses.push(PackedBossDef {
            id: m.id.clone(),
            name: display(m),
            actor_sno: m.info.actor_sno,
            app_sno: m.info.appearance_sno,
            weapon_app_sno: -1,
            anims: m.info.anims,
            max_hp,
            damage,
            radius: 3.4,
            scale: 1.3,
            xp,
        });
    }
    let area_content = packed_area_content(&content);
    cat_summary.catalog.set_bosses(&bosses);
    cat_summary.boss_count = bosses.len();
    cat_summary.catalog.set_area_content(&area_content);
    cat_summary
        .catalog
        .set_monster_skills(&packed_skillsets(&content));
    eprintln!(
        "Pack: content from data: {} monster kinds, {} bosses, {} areas in {:.2}s",
        monsters.len(),
        bosses.len(),
        area_content.len(),
        t_content.elapsed().as_secs_f32()
    );
    cat_summary
        .catalog
        .set_monster_meta(&monster_meta(&content));
    cat_summary
        .catalog
        .set_monster_types(&monster_types(&content));

    let t_story = Instant::now();
    let mut story =
        crate::model::story::build_story(&arc, &model, &built.graph, &content, &opts.acts);
    crate::world_build::pack_quest_rooms(
        &arc,
        &model,
        &built.graph,
        &story,
        &mut areas,
        &mut needed_apps,
        &mut needed_clips,
    )?;
    crate::model::items::merge_services(
        &mut story.npcs,
        crate::model::items::town_services(&arc, &model, &built.graph),
    );
    let (story_npcs, story_gizmos) = crate::catalog::story_actors_to_packed(
        &arc,
        &story,
        &areas,
        &mut needed_apps,
        &mut needed_clips,
        &mut aset_cache,
    );
    cat_summary.npc_count = story_npcs.len();
    cat_summary.catalog.set_town_npcs(&story_npcs);
    cat_summary.catalog.set_gizmos(&story_gizmos);
    cat_summary.catalog.set_story(&story.story);
    let st = &story.stats;
    eprintln!(
        "Pack: story from data: {} quests, {} steps, {}/{} objectives bound ({} inferred, {} unresolved), {} conversations ({} lines, {} voiced), {} NPCs, {} gizmos in {:.2}s",
        st.quests,
        st.steps,
        st.concrete,
        st.objectives,
        st.approximate,
        st.scripted,
        st.conversations,
        st.lines,
        st.voiced_lines,
        story_npcs.len(),
        story_gizmos.len(),
        t_story.elapsed().as_secs_f32()
    );

    if opts.mode == PackMode::Full {
        let mut extra = 0usize;
        for entry in arc.all_in_group(SnoGroup::Scene as i32) {
            if let Some(limit) = opts.limit_scenes {
                if extra >= limit {
                    break;
                }
            }
            if entry.name.to_ascii_lowercase().contains("mb313") {
                continue;
            }
            let Ok(raw) = arc.read_sno(entry.sno_id) else {
                continue;
            };
            let Ok(sc) = Scene::parse(&raw) else {
                continue;
            };
            if sc.appearance_sno <= 0 {
                continue;
            }
            let inserted = needed_apps
                .insert(sc.appearance_sno, (true, false))
                .is_none();
            if inserted {
                for p in collect_scene_props(&arc, &[(sc, 0.0, 0.0)]) {
                    needed_apps.entry(p.app_sno).or_insert((false, false));
                }
                extra += 1;
            }
        }
        eprintln!(
            "Pack: full mode collected {extra} additional scenes ({} total appearances)",
            needed_apps.len()
        );
    }

    let t_mesh = Instant::now();
    let mut tex_queue = TextureQueue::default();
    let mut mesh_stats = MeshOptStats::default();
    let mut packed_apps = Vec::with_capacity(needed_apps.len());
    let mut hero_app_snos: BTreeSet<i32> = cat_summary
        .catalog
        .hero_anims()
        .into_iter()
        .map(|h| h.app_sno)
        .collect();
    hero_app_snos.insert(hero_app_sno);
    let animated_app_ids: BTreeSet<i32> = needed_clips.iter().map(|&(a, _)| a).collect();
    let mut parsed_skel_apps: HashMap<i32, Appearance> = HashMap::new();
    for (idx, (&app_sno, &(is_scene, single_tile))) in needed_apps.iter().enumerate() {
        let Ok(raw) = arc.read_sno(app_sno) else {
            continue;
        };
        let Ok(app) = Appearance::parse(&raw) else {
            continue;
        };
        let is_hero_rig = !is_scene && hero_app_snos.contains(&app_sno);
        let is_oversized_boss = !is_scene && !is_hero_rig && app.total_triangles() > 8000;
        let params = MeshOptParams {
            is_scene,
            single_tile,
            keep_armor_tiers: is_hero_rig,
            chunk_size: opts.chunk_size,
            qem_ratio: if is_hero_rig {
                0.90
            } else if is_oversized_boss {
                0.30
            } else if is_scene {
                opts.scene_qem_ratio
            } else {
                opts.prop_qem_ratio
            },
            qem_max_err: if is_hero_rig {
                0.04
            } else if is_oversized_boss {
                0.14
            } else if is_scene {
                opts.scene_qem_err
            } else {
                opts.prop_qem_err
            },
            floor_bake_size: opts.floor_bake_size,
        };
        packed_apps.push(optimize_appearance(
            &arc,
            &app,
            params,
            &mut tex_queue,
            &mut mesh_stats,
        ));
        if animated_app_ids.contains(&app_sno) {
            parsed_skel_apps.insert(app_sno, app);
        }
        if (idx + 1).is_multiple_of(200) {
            eprintln!(
                "Pack: optimized {}/{} appearances...",
                idx + 1,
                needed_apps.len()
            );
        }
    }

    let t_anim = Instant::now();
    let mut anim_cache: HashMap<i32, Option<Anim>> = HashMap::new();
    let mut packed_clips = Vec::with_capacity(needed_clips.len());
    for (app_sno, anim_sno) in needed_clips {
        let Some(app) = parsed_skel_apps.get(&app_sno) else {
            continue;
        };
        let anim = anim_cache.entry(anim_sno).or_insert_with(|| {
            arc.read_sno(anim_sno)
                .ok()
                .and_then(|b| Anim::parse(&b).ok())
        });
        if let Some(anim) = anim.as_ref() {
            if let Some(clip) = bake_anim_clip(app, anim) {
                packed_clips.push(clip);
            }
        }
    }
    drop(parsed_skel_apps);
    drop(anim_cache);
    eprintln!(
        "Pack: baked {} animation clips ({} monster archetypes) in {:.2}s",
        packed_clips.len(),
        monsters.len(),
        t_anim.elapsed().as_secs_f32()
    );
    eprintln!(
        "Pack: optimized {} appearances in {:.2}s | batches {} -> {} | tris {} -> {} | {} textures queued",
        packed_apps.len(),
        t_mesh.elapsed().as_secs_f32(),
        mesh_stats.batches_before,
        mesh_stats.batches_after,
        mesh_stats.tris_before,
        mesh_stats.tris_after,
        tex_queue.items.len()
    );

    // Decode & bake textures on the main thread (CascArchive uses RefCell<File>).
    let t_dec = Instant::now();
    let mut decoded: Vec<(String, DecodedTexture, bool)> =
        Vec::with_capacity(tex_queue.items.len());
    let mut splat_cache: HashMap<i32, Option<DecodedTexture>> = HashMap::new();
    let mut baked_floor_count = 0usize;
    let mut skipped_textures = 0usize;
    for (key, src) in tex_queue.items {
        match src {
            TextureSource::Diffuse {
                sno_id,
                needs_alpha,
            } => {
                if let Some(dec) = arc
                    .read_sno(sno_id)
                    .ok()
                    .and_then(|b| decode_texture_sno(&b, opts.max_tex_dim).ok())
                {
                    let alpha = needs_alpha && dec.has_alpha;
                    decoded.push((key, dec, alpha));
                } else {
                    skipped_textures += 1;
                }
            }
            TextureSource::Lightmap { sno_id } => {
                if let Some(dec) = arc
                    .read_sno(sno_id)
                    .ok()
                    .and_then(|b| decode_texture_sno(&b, opts.lightmap_max_dim).ok())
                {
                    decoded.push((key, dec, false));
                } else {
                    skipped_textures += 1;
                }
            }
            TextureSource::BakedFloor { recipe, size } => {
                if let Some(dec) = bake_five_layer_floor(&arc, &recipe, size, &mut splat_cache) {
                    baked_floor_count += 1;
                    decoded.push((key, dec, false));
                } else {
                    skipped_textures += 1;
                }
            }
        }
    }
    drop(splat_cache);
    eprintln!(
        "Pack: decoded/baked {} textures ({baked_floor_count} 5-layer floors, {skipped_textures} skipped) in {:.2}s",
        decoded.len(),
        t_dec.elapsed().as_secs_f32()
    );

    let mut all_ui_sprites = Vec::new();
    if let Some(ui) = build_ui_atlas(&arc, &cat_summary.catalog.skill_catalog()) {
        eprintln!(
            "Pack: built Console/Switch 2DUI atlas ({}x{}, {} unique frames, {} sprites, {} exact skill icons)",
            ui.texture.width,
            ui.texture.height,
            ui.unique_frames,
            ui.sprites.len(),
            ui.matched_skills
        );
        all_ui_sprites.extend(ui.sprites);
        decoded.push((UI_ATLAS_KEY.to_string(), ui.texture, true));
    }
    if let Some(menu) = build_menu_atlas(&arc) {
        eprintln!(
            "Pack: built Gothic menu/character-select 2DUI atlas ({}x{}, {} sprites)",
            menu.texture.width,
            menu.texture.height,
            menu.sprites.len()
        );
        all_ui_sprites.extend(menu.sprites);
        decoded.push((UI_MENU_ATLAS_KEY.to_string(), menu.texture, true));
    }
    if let Some(fx_tex) = build_fx_atlas(&arc) {
        eprintln!(
            "Pack: built CASC VFX 4x4 sprite atlas ({}x{})",
            fx_tex.width, fx_tex.height
        );
        decoded.push((FX_ATLAS_KEY.to_string(), fx_tex, true));
    }
    if !all_ui_sprites.is_empty() {
        cat_summary.catalog.set_ui_sprites(&all_ui_sprites);
    }

    // Parallel ETC2 mipchain encoding using std::thread::scope (zero external threading crate).
    let t_etc = Instant::now();
    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .min(decoded.len().max(1));
    let next_idx = AtomicUsize::new(0);
    let total_tex = decoded.len();
    let encoded_groups: Vec<Vec<(String, EncodedEtc2Texture)>> = std::thread::scope(|s| {
        let mut handles = Vec::with_capacity(workers);
        let items = &decoded;
        let counter = &next_idx;
        for _ in 0..workers {
            handles.push(s.spawn(move || {
                let mut local = Vec::new();
                loop {
                    let i = counter.fetch_add(1, Ordering::Relaxed);
                    if i >= items.len() {
                        break;
                    }
                    let (ref key, ref dec, has_alpha) = items[i];
                    let enc = encode_etc2_mipchain(&dec.rgba, dec.width, dec.height, has_alpha);
                    local.push((key.clone(), enc));
                }
                local
            }));
        }
        handles
            .into_iter()
            .map(|h| h.join().expect("ETC2 worker panicked"))
            .collect()
    });
    let mut encoded: Vec<(String, EncodedEtc2Texture)> = Vec::with_capacity(total_tex);
    for g in encoded_groups {
        encoded.extend(g);
    }
    drop(decoded);
    eprintln!(
        "Pack: encoded {} ETC2 mipchains on {workers} threads in {:.2}s",
        encoded.len(),
        t_etc.elapsed().as_secs_f32()
    );

    let pack_dir = out_dir.as_ref().join(PACK_DIR_NAME);
    fs::create_dir_all(&pack_dir)
        .map_err(|e| format!("failed to create {}: {e}", pack_dir.display()))?;

    let tex_count = encoded.len();
    let textures_bytes = write_texture_pack_with_spec(
        pack_dir.join(PACK_TEXTURES_FILE),
        encoded,
        OD3TEX_SPEC,
        |k| k.to_string(),
    )
    .map_err(|e| format!("failed to write {PACK_TEXTURES_FILE}: {e}"))?
        as u64;

    let world_bytes = write_world_pack(
        pack_dir.join(PACK_WORLD_FILE),
        &WorldPackInput {
            areas: &areas,
            hero_app_sno,
            hero_weapon_app_sno,
            hero_anims,
            monsters: &monsters,
            appearances: &packed_apps,
            clips: &packed_clips,
        },
    )
    .map_err(|e| format!("failed to write {PACK_WORLD_FILE}: {e}"))?;

    cat_summary
        .catalog
        .set_section(crate::catalog::TAG_LOOT_POLICY, weights.as_bytes().to_vec());
    let catalog_bytes = cat_summary
        .catalog
        .write_to_file(pack_dir.join(PACK_CATALOG_FILE))
        .map_err(|e| format!("failed to write {PACK_CATALOG_FILE}: {e}"))?;

    let t_aud = Instant::now();
    let audio_assets = collect_core_audio(&arc, &story.voices);
    let audio_count = audio_assets.len();
    let audio_bytes = write_audio_pack(pack_dir.join(PACK_AUDIO_FILE), &audio_assets)
        .map_err(|e| format!("failed to write {PACK_AUDIO_FILE}: {e}"))?;
    eprintln!(
        "Pack: wrote {audio_count} audio clips ({:.2} MiB) in {:.2}s",
        audio_bytes as f64 / (1024.0 * 1024.0),
        t_aud.elapsed().as_secs_f32()
    );

    let mut video_bytes = 0u64;
    if opts.with_videos {
        let t_vid = Instant::now();
        let (vw, vh, vfps, vq) = match opts.profile {
            PackProfile::Rk3326 => (512, 288, 16, 3),
            PackProfile::H700 => (512, 288, 18, 3),
            PackProfile::Desktop => (640, 360, 20, 3),
        };
        if let Some((vcnt, vbytes)) =
            build_video_pack_from_casc(&arc, &pack_dir.join(PACK_VIDEO_FILE), vw, vh, vfps, vq)?
        {
            video_bytes = vbytes;
            eprintln!(
                "Pack: transcoded {vcnt} cutscene(s) ({vw}x{vh} @ {vfps}fps, {:.2} MiB) in {:.2}s",
                vbytes as f64 / (1024.0 * 1024.0),
                t_vid.elapsed().as_secs_f32()
            );
        }
    }

    let manifest_path = pack_dir.join(PACK_MANIFEST_FILE);
    let mut manifest = PackManifest {
        version: PACK_FORMAT_VERSION,
        mode: opts.mode.as_str().to_string(),
        profile: opts.profile.as_str().to_string(),
        locale: arc.active_locale().unwrap_or("").to_string(),
        source_branch: arc.build().branch.clone(),
        source_version: arc.build().version.clone(),
        max_tex: opts.max_tex_dim,
        lightmap_max: opts.lightmap_max_dim,
        floor_tex: opts.floor_bake_size,
        qem_ratio: opts.scene_qem_ratio,
        areas: world_nodes.iter().map(|a| a.id.clone()).collect(),
        appearance_count: packed_apps.len(),
        clip_count: packed_clips.len(),
        monster_count: monsters.len(),
        item_count: cat_summary.item_count,
        audio_count,
        texture_count: tex_count,
        baked_floor_count,
        tris_before: mesh_stats.tris_before,
        tris_after: mesh_stats.tris_after,
        batches_before: mesh_stats.batches_before,
        batches_after: mesh_stats.batches_after,
        textures_bytes,
        world_bytes,
        catalog_bytes,
        audio_bytes,
        total_bytes: textures_bytes + world_bytes + catalog_bytes + audio_bytes,
    };
    let manifest_len = manifest.to_json().len() as u64;
    manifest.total_bytes =
        textures_bytes + world_bytes + catalog_bytes + audio_bytes + video_bytes + manifest_len;
    manifest.write_to_file(&manifest_path)?;

    let gzla_shards = if opts.split_gzla {
        write_split_gzla_stages(&pack_dir, out_dir.as_ref(), opts.split_act)?
    } else {
        Vec::new()
    };

    let elapsed_secs = t0.elapsed().as_secs_f32();
    Ok(PackReport {
        manifest,
        elapsed_secs,
        skipped_textures,
        gzla_shards,
    })
}
