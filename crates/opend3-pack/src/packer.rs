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
use opend3_formats::actor::Actor;
use opend3_formats::anim::Anim;
use opend3_formats::appearance::Appearance;
use opend3_formats::casc::CascArchive;
use opend3_formats::monster::Monster;
use opend3_formats::scene::Scene;
use opend3_formats::texture::decode_texture_sno;
use opend3_formats::SnoGroup;

use crate::anim::bake_anim_clip;
use crate::archive::{
    write_world_pack, PackedArea, PackedMonsterArchetype, PackedProp, PackedTile, WorldPack,
    WorldPackInput, OD3TEX_SPEC, PACK_AUDIO_FILE, PACK_CATALOG_FILE, PACK_DIR_NAME,
    PACK_FORMAT_VERSION, PACK_MANIFEST_FILE, PACK_TEXTURES_FILE, PACK_WORLD_FILE,
};
use crate::audio::{collect_core_audio, write_audio_pack, AudioPack};
use crate::catalog::{collect_game_catalog, CatalogPack};
use crate::floor::bake_five_layer_floor;
use crate::manifest::{find_pack_dir, PackManifest};
use crate::mesh::{optimize_appearance, MeshOptParams, MeshOptStats, TextureQueue, TextureSource};
use crate::preset::{
    collect_scene_props, load_area_preset, resolve_actor_combat_anims, resolve_area_title,
    resolve_hero_anims, resolve_hero_appearance_sno, resolve_monster_names, ALL_SUBSET_AREAS,
    HERO_WEAPON_APP_SNO, MONSTER_DEFS,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackMode {
    /// Pack the 4 playable areas (`tristram`, `cain`, `cathedral`, `inn`), props, hero, and textures.
    Subset,
    /// Pack the 4 playable areas plus all remaining scenes and referenced props/textures from CASC.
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
}

impl PackOptions {
    pub fn for_profile(profile: PackProfile) -> Self {
        match profile {
            PackProfile::Rk3326 => Self {
                mode: PackMode::Subset,
                profile,
                max_tex_dim: 256,
                lightmap_max_dim: 512,
                floor_bake_size: 1024,
                chunk_size: 120.0,
                scene_qem_ratio: 0.55,
                scene_qem_err: 0.45,
                prop_qem_ratio: 0.65,
                prop_qem_err: 0.18,
                locale: None,
                limit_scenes: None,
            },
            PackProfile::H700 => Self {
                mode: PackMode::Subset,
                profile,
                max_tex_dim: 256,
                lightmap_max_dim: 512,
                floor_bake_size: 1024,
                chunk_size: 120.0,
                scene_qem_ratio: 0.65,
                scene_qem_err: 0.22,
                prop_qem_ratio: 0.75,
                prop_qem_err: 0.12,
                locale: None,
                limit_scenes: None,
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
}

/// Opened runtime pack directory containing `pack.json`, `textures.od3tex`, `world.od3pak`,
/// and optional `catalog.od3cat` / `audio.od3aud` sidecars.
pub struct PackRuntime {
    pub manifest: PackManifest,
    pub world: WorldPack,
    pub textures: TexturePack,
    pub catalog: CatalogPack,
    pub audio: Option<AudioPack>,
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
        let audio = if aud_path.is_file() {
            Some(
                AudioPack::open(&aud_path)
                    .map_err(|e| format!("failed to open {PACK_AUDIO_FILE}: {e}"))?,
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
        }))
    }
}

/// Compile a read-only CASC installation into `<out_dir>/.opend3/`.
pub fn build_pack<P: AsRef<Path>>(
    casc_dir: P,
    out_dir: P,
    opts: &PackOptions,
) -> Result<PackReport, String> {
    let t0 = Instant::now();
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
    let mut areas = Vec::with_capacity(ALL_SUBSET_AREAS.len());

    for &area_id in ALL_SUBSET_AREAS {
        let preset = load_area_preset(&arc, area_id)?;
        let title = resolve_area_title(&arc, preset.display_key, preset.fallback_title);
        let is_single_tile = preset.tiles.len() == 1;
        let mut parsed_scenes = Vec::new();
        let mut tiles = Vec::new();
        for spec in &preset.tiles {
            let raw = arc.read_sno(spec.scene_sno).map_err(|e| e.to_string())?;
            let sc = Scene::parse(&raw).map_err(|e| e.to_string())?;
            if sc.walkable_count() == 0 && preset.tiles.len() > 1 {
                continue;
            }
            if sc.appearance_sno > 0 {
                needed_apps.insert(sc.appearance_sno, (true, is_single_tile));
            }
            tiles.push(PackedTile {
                origin_x: spec.origin_x,
                origin_y: spec.origin_y,
                app_sno: sc.appearance_sno,
                squares_x: sc.squares_x.min(u16::MAX as usize) as u16,
                squares_y: sc.squares_y.min(u16::MAX as usize) as u16,
                squares: sc.nav_squares.clone(),
            });
            parsed_scenes.push((sc, spec.origin_x, spec.origin_y));
        }
        let placements = collect_scene_props(&arc, &parsed_scenes);
        let mut props = Vec::with_capacity(placements.len());
        for p in placements {
            needed_apps.entry(p.app_sno).or_insert((false, false));
            if p.idle_anim_sno > 0 {
                needed_clips.insert((p.app_sno, p.idle_anim_sno));
            }
            props.push(PackedProp {
                app_sno: p.app_sno,
                quat_xyzw: p.quat_xyzw,
                pos: p.pos,
                scale: p.scale,
                has_shadow: p.has_shadow,
                idle_anim_sno: p.idle_anim_sno,
            });
        }
        areas.push(PackedArea {
            id: preset.id.to_string(),
            title,
            clear_rgba: preset.clear_rgba,
            spawn_hint: preset.spawn_hint,
            default_yaw: preset.default_yaw,
            default_pitch: preset.default_pitch,
            default_dist: preset.default_dist,
            tiles,
            props,
        });
    }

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
    let cat_summary = collect_game_catalog(
        &arc,
        hero_weapon_app_sno,
        &areas,
        &mut needed_apps,
        &mut needed_clips,
        &mut aset_cache,
    );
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
    let mut monsters = Vec::new();
    for def in MONSTER_DEFS {
        let Some(actor_sno) = arc.find_sno(SnoGroup::Actor as i32, def.actor_name) else {
            continue;
        };
        let Ok(raw_actor) = arc.read_sno(actor_sno) else {
            continue;
        };
        let Ok(actor) = Actor::parse(&raw_actor) else {
            continue;
        };
        if actor.appearance_sno <= 0 {
            continue;
        }
        needed_apps
            .entry(actor.appearance_sno)
            .or_insert((false, false));
        let weapon_app_sno = if def.weapon_app_sno > 0 && arc.read_sno(def.weapon_app_sno).is_ok() {
            needed_apps
                .entry(def.weapon_app_sno)
                .or_insert((false, false));
            def.weapon_app_sno
        } else {
            -1
        };
        let anims = resolve_actor_combat_anims(&arc, &mut aset_cache, actor.anim_set_sno);
        for a in anims {
            if a > 0 {
                needed_clips.insert((actor.appearance_sno, a));
            }
        }
        let display_name = monster_names
            .get(&def.actor_name.to_ascii_lowercase())
            .cloned()
            .unwrap_or_else(|| def.fallback_name.to_string());
        // Apply Monster v1492 scalars scaled by MonsterLevels (anchored to readable early-game HP).
        let (max_hp, damage, xp, aggro_range, attack_range) = if actor.monster_sno > 0 {
            arc.read_sno_base(actor.monster_sno)
                .ok()
                .and_then(|b| Monster::parse(&b).ok())
                .map(|m| {
                    let hp = (lv1_hp * 36.0 * m.hp_scalar).clamp(60.0, 260.0);
                    let dmg = (lv1_dmg * 5.2 * m.damage_scalar).clamp(8.0, 32.0);
                    let xp = ((def.xp as f32) * m.xp_scalar.clamp(0.5, 2.5)).round() as u32;
                    let aggro = m.aggro_radius.clamp(42.0, 75.0);
                    let atk = (m.attack_range + 2.8).clamp(6.8, 12.0);
                    (hp, dmg, xp, aggro, atk)
                })
                .unwrap_or((
                    def.max_hp,
                    def.damage,
                    def.xp,
                    def.aggro_range,
                    def.attack_range,
                ))
        } else {
            (
                def.max_hp,
                def.damage,
                def.xp,
                def.aggro_range,
                def.attack_range,
            )
        };
        monsters.push(PackedMonsterArchetype {
            id: def.id.to_string(),
            name: display_name,
            app_sno: actor.appearance_sno,
            weapon_app_sno,
            anims,
            max_hp,
            damage,
            move_speed: def.move_speed,
            radius: def.radius,
            aggro_range,
            attack_range,
            xp,
        });
    }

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
    let animated_app_ids: BTreeSet<i32> = needed_clips.iter().map(|&(a, _)| a).collect();
    let mut parsed_skel_apps: HashMap<i32, Appearance> = HashMap::new();
    for (idx, (&app_sno, &(is_scene, single_tile))) in needed_apps.iter().enumerate() {
        let Ok(raw) = arc.read_sno(app_sno) else {
            continue;
        };
        let Ok(app) = Appearance::parse(&raw) else {
            continue;
        };
        let params = MeshOptParams {
            is_scene,
            single_tile,
            chunk_size: opts.chunk_size,
            qem_ratio: if is_scene {
                opts.scene_qem_ratio
            } else {
                opts.prop_qem_ratio
            },
            qem_max_err: if is_scene {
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

    let catalog_bytes = cat_summary
        .catalog
        .write_to_file(pack_dir.join(PACK_CATALOG_FILE))
        .map_err(|e| format!("failed to write {PACK_CATALOG_FILE}: {e}"))?;

    let t_aud = Instant::now();
    let audio_assets = collect_core_audio(&arc);
    let audio_count = audio_assets.len();
    let audio_bytes = write_audio_pack(pack_dir.join(PACK_AUDIO_FILE), &audio_assets)
        .map_err(|e| format!("failed to write {PACK_AUDIO_FILE}: {e}"))?;
    eprintln!(
        "Pack: wrote {audio_count} audio clips ({:.2} MiB) in {:.2}s",
        audio_bytes as f64 / (1024.0 * 1024.0),
        t_aud.elapsed().as_secs_f32()
    );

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
        areas: areas.iter().map(|a| a.id.clone()).collect(),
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
        textures_bytes + world_bytes + catalog_bytes + audio_bytes + manifest_len;
    manifest.write_to_file(&manifest_path)?;

    let elapsed_secs = t0.elapsed().as_secs_f32();
    Ok(PackReport {
        manifest,
        elapsed_secs,
        skipped_textures,
    })
}
