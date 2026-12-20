//! `opend3` CLI and interactive client built on `gizlet/game-kit`.

mod areas;
mod audio;
mod coverage_cmd;
mod coverage_cmd_dump;
mod missing_data;
mod story_test;
mod ui;
mod video;
mod world;

use std::env;
use std::process;
use std::time::{Duration, Instant};

use game_kit_gfx::{BackendPreference, GfxDevice};
use game_kit_host::sdl::{SdlEvent, WindowConfig};
use opend3_formats::appearance::Appearance;
use opend3_formats::audit::audit_archive;
use opend3_formats::casc::CascArchive;
use opend3_formats::scene::Scene;
use opend3_formats::SnoGroup;
use opend3_pack::{build_pack, PackMode, PackOptions, PackProfile, PackRuntime};
use opend3_render::math::{look_at_rh, mul_mat4, normalize3, perspective_rh_z01, MAT4_IDENTITY};
use opend3_render::{DrawCall, FrameParams, Renderer};

use crate::world::{run_world, WorldSource};

pub(crate) const SCANCODE_A: usize = 4;
pub(crate) const SCANCODE_D: usize = 7;
pub(crate) const SCANCODE_E: usize = 8;
pub(crate) const SCANCODE_H: usize = 11;
pub(crate) const SCANCODE_Q: usize = 20;
pub(crate) const SCANCODE_S: usize = 22;
pub(crate) const SCANCODE_W: usize = 26;
pub(crate) const SCANCODE_ESCAPE: usize = 41;
pub(crate) const SCANCODE_MINUS: usize = 45;
pub(crate) const SCANCODE_EQUALS: usize = 46;
pub(crate) const SCANCODE_RIGHT: usize = 79;
pub(crate) const SCANCODE_LEFT: usize = 80;
pub(crate) const SCANCODE_DOWN: usize = 81;
pub(crate) const SCANCODE_UP: usize = 82;

fn usage() -> ! {
    eprintln!(
        "opend3 — Clean-room isometric ARPG engine (zero bundled assets)\n\
         \n\
         Usage:\n\
           opend3 inspect --data <dir> [--locale zhCN] [--search <text>] [--group <name>] [--sno <id>]\n\
           opend3 audit   --data <casc_dir> [--group <name>] [--limit <n>]\n\
           opend3 coverage --data <casc_dir> [--act <1-5>] [--verbose] [--json]\n\
           opend3 model   --data <dir> (--name <name> | --sno <id>) [view options]\n\
           opend3 scene   --data <dir> (--name <name> | --sno <id>) [view options]\n\
           opend3 world   --data <dir> [--area tristram|cain|inn|old_ruins|cathedral|cath_l1|cath_l2|crypt] [view options]\n\
           opend3 pack    --data <casc_dir> --out <pack_dir> [--acts 1,2] [pack options]\n\
         \n\
         View & world options (`--data` auto-detects `.opend3/pack.json` or raw CASC):\n\
           --area <id>           World preset: tristram (default), cain, cathedral, inn\n\
           --look <idx>          Appearance look index (default: 0)\n\
           --all-subobjs         Render all subobjects (including alternate armor/gibs)\n\
           --no-props            Skip MarkerSet actor props in `world` mode\n\
           --no-hud              Hide HUD overlay in `world` mode\n\
           --no-lightmap         Disable baked autoLM sampling\n\
           --max-tex <dim>       Max texture dimension (default: 512 in view; overrides profile in pack)\n\
           --width <px>          Window width (default: 960)\n\
           --height <px>         Window height (default: 720)\n\
           --render-width <px>   Offscreen 3D width (default: window width; e.g. 448 for RK3326)\n\
           --render-height <px>  Offscreen 3D height (default: window height; e.g. 336 for RK3326)\n\
           --yaw <deg>           Camera orbit yaw in degrees\n\
           --pitch <deg>         Camera orbit pitch in degrees\n\
           --dist <units>        Camera distance (0 = auto-fit)\n\
           --screenshot <ppm>    Render one frame offscreen, save PPM, and exit\n\
           --test-walk           Run headless NavMesh walk/collision smoke test and exit\n\
           --test-combat         Run headless combat/AI smoke test on a packed area and exit\n\
           --test-loot           Run headless loot/equip/blacksmith/vendor/save smoke test and exit\n\
           --test-skills         Run headless 7-class skill/affix smoke test and exit\n\
           --test-skills-all     Exercise every catalog active skill & rune across all 7 classes\n\
           --test-props          Test destructibles, chests, shrines & all 8 monster behaviors\n\
           --test-quest          Play the first data quest step that asks for a boss: wave, 3-phase boss, reward, save\n\
           --test-story          Drive every packed quest (or `--act N`) through its data steps headlessly\n\
           --test-audio          Decode every packed SFX/BGM clip and verify non-silent PCM\n\
           --test-video          Decode sample cutscene frames + audio from video.od3vid\n\
           --test-drlg           Run headless seeded DRLG generation & NavMesh connectivity test\n\
           --test-world-graph    Traverse all connected Act I areas/portals headlessly\n\
           --seed <u64>          Override DRLG dungeon seed for the target area\n\
           --class <name>        Hero class: barbarian|demonhunter|wizard|witchdoctor|monk|crusader|necromancer\n\
           --spawn-boss          Spawn the Skeleton King boss immediately in the current area\n\
           --title               Start on the live 3D Title / Character Select screen\n\
           --play-intro          Play opening cinematic from video.od3vid before entering the game\n\
           --no-intro            Skip automatic opening cinematic when launching with --title\n\
           --demo-gear           Equip sample Legendary/Set/Rare/Magic gear + offhand before --screenshot\n\
           --demo-hud            Seed Switch HUD kill-streak, shrine buffs, radial CDs & notice before --screenshot\n\
           --telemetry           Show top-left FPS/VRAM debug overlay at startup (also toggleable via H)\n\
           --no-audio            Disable runtime audio playback\n\
           --save-dir <dir>      Directory for save.json (defaults to $GIZLET_SAVE_DIR)\n\
           --sim-ticks <n>       Advance deterministic combat AI for N ticks before --screenshot\n\
           --ui-panel <name>     Open modal panel before --screenshot (inv|blacksmith|merchant|skills|quests|dialogue|title|map)\n\
           --demo-loot           Spawn sample dropped gear near hero before --screenshot\n\
           --backend <mode>      auto | gl | vk (default: auto)\n\
           --locale <code>       Preferred locale package (e.g. zhCN, enUS)\n\
         \n\
         Pack options:\n\
           --out <dir>           Output directory (writes `<dir>/.opend3/`)\n\
           --mode <mode>         subset (default, 4 playable areas) | full (all scenes)\n\
           --profile <name>      rk3326 (default) | h700 | desktop\n\
           --lightmap-tex <dim>  Override baked lightmap max dimension\n\
           --floor-tex <dim>     Override baked 5-layer floor texture size (default: 512 rk3326)\n\
           --chunk-size <units>  Override static chunk batch size (default: 120)\n\
           --qem-ratio <f32>     Override scene QEM surviving triangle ratio (0.1..=1.0)\n\
           --limit-scenes <n>    Cap extra scenes in `full` mode\n\
           --split-gzla          Also emit Gizlet `.gzla` Schema 1 staging dirs under `<out>/gzla/`\n\
           --with-videos         Transcode CASC `.ogv` opening cinematic into `.opend3/video.od3vid` (requires host `ffmpeg`)"
    );
    process::exit(2);
}

#[derive(Default)]
pub(crate) struct Opts {
    pub(crate) act: Option<u8>,
    pub(crate) acts: Option<Vec<u8>>,
    pub(crate) json: bool,
    pub(crate) verbose: bool,
    pub(crate) data: Option<String>,
    pub(crate) out: Option<String>,
    pub(crate) mode: Option<String>,
    pub(crate) profile: Option<String>,
    pub(crate) locale: Option<String>,
    pub(crate) area: String,
    pub(crate) search: Option<String>,
    pub(crate) group: Option<String>,
    pub(crate) name: Option<String>,
    pub(crate) sno: Option<i32>,
    pub(crate) look: usize,
    pub(crate) all_subobjs: bool,
    pub(crate) no_props: bool,
    pub(crate) no_hud: bool,
    pub(crate) no_lightmap: bool,
    pub(crate) test_walk: bool,
    pub(crate) test_combat: bool,
    pub(crate) test_boss: bool,
    pub(crate) test_loot: bool,
    pub(crate) test_skills: bool,
    pub(crate) test_skills_all: bool,
    pub(crate) test_props: bool,
    pub(crate) test_quest: bool,
    pub(crate) test_story: bool,
    pub(crate) story_only: bool,
    pub(crate) test_audio: bool,
    pub(crate) test_video: bool,
    pub(crate) test_drlg: bool,
    pub(crate) test_world_graph: bool,
    pub(crate) drlg_seed: Option<u64>,
    pub(crate) split_gzla: bool,
    pub(crate) with_videos: bool,
    pub(crate) hero_class: Option<String>,
    pub(crate) spawn_boss: bool,
    pub(crate) start_title: bool,
    pub(crate) play_intro: bool,
    pub(crate) no_intro: bool,
    pub(crate) demo_gear: bool,
    pub(crate) demo_hud: bool,
    pub(crate) demo_missing_data: bool,
    pub(crate) show_telemetry: bool,
    pub(crate) no_audio: bool,
    pub(crate) demo_loot: bool,
    pub(crate) save_dir: Option<String>,
    pub(crate) ui_panel: Option<String>,
    pub(crate) limit: Option<usize>,
    pub(crate) sim_ticks: u32,
    pub(crate) max_tex: Option<u32>,
    pub(crate) lightmap_tex: Option<u32>,
    pub(crate) floor_tex: Option<u32>,
    pub(crate) chunk_size: Option<f32>,
    pub(crate) qem_ratio: Option<f32>,
    pub(crate) limit_scenes: Option<usize>,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) render_width: u32,
    pub(crate) render_height: u32,
    pub(crate) yaw: Option<f32>,
    pub(crate) pitch: Option<f32>,
    pub(crate) dist: f32,
    pub(crate) screenshot: Option<String>,
    pub(crate) backend: BackendPreference,
}

fn parse_opts(args: &[String]) -> Opts {
    let mut o = Opts {
        area: String::new(),
        width: 960,
        height: 720,
        ..Default::default()
    };
    let mut i = 0;
    while i < args.len() {
        let next = |i: &mut usize| -> &str {
            *i += 1;
            args.get(*i).map(|s| s.as_str()).unwrap_or_else(|| usage())
        };
        match args[i].as_str() {
            "--data" => o.data = Some(next(&mut i).to_string()),
            "--out" => o.out = Some(next(&mut i).to_string()),
            "--mode" => o.mode = Some(next(&mut i).to_string()),
            "--profile" => o.profile = Some(next(&mut i).to_string()),
            "--locale" => o.locale = Some(next(&mut i).to_string()),
            "--area" => o.area = next(&mut i).to_ascii_lowercase(),
            "--search" => o.search = Some(next(&mut i).to_string()),
            "--group" => o.group = Some(next(&mut i).to_string()),
            "--name" => o.name = Some(next(&mut i).to_string()),
            "--sno" => o.sno = Some(next(&mut i).parse().unwrap_or_else(|_| usage())),
            "--look" => o.look = next(&mut i).parse().unwrap_or_else(|_| usage()),
            "--all-subobjs" => o.all_subobjs = true,
            "--no-props" => o.no_props = true,
            "--no-hud" => o.no_hud = true,
            "--no-lightmap" => o.no_lightmap = true,
            "--test-walk" => o.test_walk = true,
            "--test-combat" => o.test_combat = true,
            "--test-boss" => o.test_boss = true,
            "--test-loot" => o.test_loot = true,
            "--test-skills" => o.test_skills = true,
            "--test-skills-all" => o.test_skills_all = true,
            "--test-props" => o.test_props = true,
            "--test-quest" => o.test_quest = true,
            "--test-story" => o.test_story = true,
            "--story-only" => o.story_only = true,
            "--test-audio" => o.test_audio = true,
            "--test-video" => o.test_video = true,
            "--test-drlg" => o.test_drlg = true,
            "--test-world-graph" => o.test_world_graph = true,
            "--seed" => o.drlg_seed = Some(next(&mut i).parse().unwrap_or_else(|_| usage())),
            "--split-gzla" => o.split_gzla = true,
            "--with-videos" => o.with_videos = true,
            "--class" => o.hero_class = Some(next(&mut i).to_string()),
            "--spawn-boss" => o.spawn_boss = true,
            "--title" => o.start_title = true,
            "--play-intro" => o.play_intro = true,
            "--no-intro" => o.no_intro = true,
            "--demo-gear" => o.demo_gear = true,
            "--demo-hud" => o.demo_hud = true,
            "--demo-missing-data" => o.demo_missing_data = true,
            "--telemetry" => o.show_telemetry = true,
            "--no-audio" => o.no_audio = true,
            "--demo-loot" => o.demo_loot = true,
            "--save-dir" => o.save_dir = Some(next(&mut i).to_string()),
            "--ui-panel" => o.ui_panel = Some(next(&mut i).to_string()),
            "--limit" => o.limit = Some(next(&mut i).parse().unwrap_or_else(|_| usage())),
            "--act" => o.act = Some(next(&mut i).parse().unwrap_or_else(|_| usage())),
            "--json" => o.json = true,
            "--acts" => {
                o.acts = Some(
                    next(&mut i)
                        .split(',')
                        .map(|a| a.trim().parse().unwrap_or_else(|_| usage()))
                        .collect(),
                )
            }
            "--verbose" => o.verbose = true,
            "--sim-ticks" => o.sim_ticks = next(&mut i).parse().unwrap_or_else(|_| usage()),
            "--max-tex" => o.max_tex = Some(next(&mut i).parse().unwrap_or_else(|_| usage())),
            "--lightmap-tex" => {
                o.lightmap_tex = Some(next(&mut i).parse().unwrap_or_else(|_| usage()))
            }
            "--floor-tex" => o.floor_tex = Some(next(&mut i).parse().unwrap_or_else(|_| usage())),
            "--chunk-size" => o.chunk_size = Some(next(&mut i).parse().unwrap_or_else(|_| usage())),
            "--qem-ratio" => o.qem_ratio = Some(next(&mut i).parse().unwrap_or_else(|_| usage())),
            "--limit-scenes" => {
                o.limit_scenes = Some(next(&mut i).parse().unwrap_or_else(|_| usage()))
            }
            "--width" => o.width = next(&mut i).parse().unwrap_or_else(|_| usage()),
            "--height" => o.height = next(&mut i).parse().unwrap_or_else(|_| usage()),
            "--render-width" => o.render_width = next(&mut i).parse().unwrap_or_else(|_| usage()),
            "--render-height" => o.render_height = next(&mut i).parse().unwrap_or_else(|_| usage()),
            "--yaw" => o.yaw = Some(next(&mut i).parse().unwrap_or_else(|_| usage())),
            "--pitch" => o.pitch = Some(next(&mut i).parse().unwrap_or_else(|_| usage())),
            "--dist" => o.dist = next(&mut i).parse().unwrap_or_else(|_| usage()),
            "--screenshot" => o.screenshot = Some(next(&mut i).to_string()),
            "--backend" => {
                o.backend = match next(&mut i) {
                    "gl" => BackendPreference::Gl,
                    "vk" | "vulkan" => BackendPreference::Vulkan,
                    "auto" => BackendPreference::Auto,
                    _ => usage(),
                };
            }
            "--help" | "-h" => usage(),
            other => {
                eprintln!("Unknown argument: {other}");
                usage();
            }
        }
        i += 1;
    }
    o
}

fn open_casc(data: &str, locale: Option<&str>) -> CascArchive {
    let t0 = Instant::now();
    let arc = CascArchive::open(data, locale).unwrap_or_else(|e| {
        eprintln!("Failed to open CASC archive at {data}: {e}");
        process::exit(1);
    });
    eprintln!(
        "Opened CASC {} {} (locale={:?}) in {:.2}s",
        arc.build().branch,
        arc.build().version,
        arc.active_locale(),
        t0.elapsed().as_secs_f32()
    );
    arc
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || matches!(args[0].as_str(), "--help" | "-h") {
        usage();
    }
    let cmd = args[0].as_str();
    let opts = parse_opts(&args[1..]);
    let data = opts.data.as_deref().unwrap_or_else(|| {
        if cmd == "world" && opts.demo_missing_data {
            ""
        } else {
            eprintln!("Missing required --data <dir>");
            usage();
        }
    });

    let res = match cmd {
        "pack" => run_pack(data, &opts),
        "audit" => {
            let arc = open_casc(data, opts.locale.as_deref());
            run_audit(&arc, &opts)
        }
        "coverage" => {
            let arc = open_casc(data, opts.locale.as_deref());
            coverage_cmd::run_coverage(&arc, &opts)
        }
        "world" => {
            let is_headless_smoke = opts.test_walk
                || opts.test_combat
                || opts.test_boss
                || opts.test_loot
                || opts.test_skills
                || opts.test_skills_all
                || opts.test_props
                || opts.test_quest
                || opts.test_story
                || opts.test_audio
                || opts.test_video
                || opts.test_drlg
                || opts.test_world_graph;
            if opts.demo_missing_data {
                missing_data::show_missing_data_screen(data, &opts)
            } else {
                let t0 = Instant::now();
                match PackRuntime::try_open(data) {
                    Ok(Some(pack)) => {
                        eprintln!(
                            "Opened pack v{} ({}/{}, source={} {}, locale={}) in {:.2}s",
                            pack.manifest.version,
                            pack.manifest.mode,
                            pack.manifest.profile,
                            pack.manifest.source_branch,
                            pack.manifest.source_version,
                            pack.manifest.locale,
                            t0.elapsed().as_secs_f32()
                        );
                        run_world(WorldSource::Pack(Box::new(pack)), &opts)
                    }
                    Ok(None) => {
                        let has_casc = std::path::Path::new(data).join(".build.info").is_file();
                        if has_casc {
                            let arc = open_casc(data, opts.locale.as_deref());
                            run_world(WorldSource::Casc(Box::new(arc)), &opts)
                        } else if !is_headless_smoke {
                            missing_data::show_missing_data_screen(data, &opts)
                        } else {
                            Err(format!(
                                "no `.opend3/pack.json` or `.build.info` found in `{data}`"
                            ))
                        }
                    }
                    Err(e) => Err(e),
                }
            }
        }
        "inspect" => match PackRuntime::try_open(data) {
            Ok(Some(pack)) => {
                let m = &pack.manifest;
                println!("Packed dataset: {data}/.opend3/pack.json (v{})", m.version);
                println!(
                    "  mode={} profile={} locale={} source={} {}",
                    m.mode, m.profile, m.locale, m.source_branch, m.source_version
                );
                println!(
                    "  caps: max_tex={} lightmap_max={} floor_tex={} qem_ratio={:.2}",
                    m.max_tex, m.lightmap_max, m.floor_tex, m.qem_ratio
                );
                println!("  areas: {}", m.areas.join(", "));
                println!(
                    "  assets: appearances={} clips={} monsters={} items={} audio={} textures={} (baked_floors={})",
                    m.appearance_count,
                    m.clip_count,
                    m.monster_count,
                    m.item_count,
                    m.audio_count,
                    m.texture_count,
                    m.baked_floor_count
                );
                println!(
                    "  meshopt: batches {} -> {} | tris {} -> {}",
                    m.batches_before, m.batches_after, m.tris_before, m.tris_after
                );
                println!(
                    "  size: textures={:.2} MiB world={:.2} MiB catalog={:.1} KiB audio={:.2} MiB total={:.2} MiB",
                    m.textures_bytes as f64 / 1_048_576.0,
                    m.world_bytes as f64 / 1_048_576.0,
                    m.catalog_bytes as f64 / 1024.0,
                    m.audio_bytes as f64 / 1_048_576.0,
                    m.total_bytes as f64 / 1_048_576.0
                );
                Ok(())
            }
            Ok(None) => {
                let arc = open_casc(data, opts.locale.as_deref());
                run_inspect(&arc, &opts)
            }
            Err(e) => Err(e),
        },
        "model" => {
            let arc = open_casc(data, opts.locale.as_deref());
            run_view(&arc, &opts, false)
        }
        "scene" => {
            let arc = open_casc(data, opts.locale.as_deref());
            run_view(&arc, &opts, true)
        }
        other => {
            eprintln!("Unknown subcommand: {other}");
            usage();
        }
    };
    if let Err(e) = res {
        eprintln!("Error: {e}");
        process::exit(1);
    }
}

fn run_pack(data: &str, opts: &Opts) -> Result<(), String> {
    let out = opts
        .out
        .as_deref()
        .ok_or_else(|| "Missing required --out <dir> for `pack`".to_string())?;
    let profile = match opts.profile.as_deref() {
        Some(p) => PackProfile::parse(p)?,
        None => PackProfile::Rk3326,
    };
    let mut po = PackOptions::for_profile(profile);
    if let Some(m) = opts.mode.as_deref() {
        po.mode = PackMode::parse(m)?;
    }
    if let Some(v) = opts.max_tex {
        po.max_tex_dim = v;
    }
    if let Some(v) = opts.lightmap_tex {
        po.lightmap_max_dim = v;
    }
    if let Some(v) = opts.floor_tex {
        po.floor_bake_size = v;
    }
    if let Some(v) = opts.chunk_size {
        po.chunk_size = v;
    }
    if let Some(v) = opts.qem_ratio {
        po.scene_qem_ratio = v;
    }
    po.locale = opts.locale.clone();
    po.limit_scenes = opts.limit_scenes;
    po.split_gzla = opts.split_gzla;
    po.with_videos = opts.with_videos;
    if let Some(acts) = &opts.acts {
        po.acts = acts.clone();
    }

    if opts.story_only {
        let msg = opend3_pack::packer::refresh_story(data, out, &po)?;
        println!("PASS pack --story-only -> {out} | {msg}");
        return Ok(());
    }
    let report = build_pack(data, out, &po)?;
    let m = &report.manifest;
    println!(
        "PASS pack -> {out}/.opend3/ ({}/{}, {:.2}s) | apps={} clips={} monsters={} items={} audio={} tex={} (floors={} skipped={}) | batches {} -> {} | tris {} -> {} | {:.2} MiB",
        m.mode,
        m.profile,
        report.elapsed_secs,
        m.appearance_count,
        m.clip_count,
        m.monster_count,
        m.item_count,
        m.audio_count,
        m.texture_count,
        m.baked_floor_count,
        report.skipped_textures,
        m.batches_before,
        m.batches_after,
        m.tris_before,
        m.tris_after,
        m.total_bytes as f64 / 1_048_576.0
    );
    for sh in &report.gzla_shards {
        println!(
            "  gzla stage `{}` (mount=`{}`, {} files, {:.2} MiB) -> {}",
            sh.name,
            sh.mount,
            sh.file_count,
            sh.total_bytes as f64 / 1_048_576.0,
            sh.stage_dir.display()
        );
    }
    Ok(())
}

fn run_audit(arc: &CascArchive, opts: &Opts) -> Result<(), String> {
    let only_group = match opts.group.as_deref() {
        Some(g) => Some(
            g.parse::<i32>()
                .ok()
                .or_else(|| SnoGroup::id_from_name(g))
                .ok_or_else(|| format!("unknown SNO group `{g}`"))?,
        ),
        None => None,
    };
    let t0 = Instant::now();
    let results = audit_archive(arc, only_group, opts.limit);
    let mut tot_ok = 0usize;
    let mut tot_err = 0usize;
    let mut tot_panic = 0usize;
    let mut tot_miss = 0usize;
    for r in &results {
        tot_ok += r.ok;
        tot_err += r.err;
        tot_panic += r.panicked;
        tot_miss += r.missing;
        println!(
            "  [{:2}] {:16} {:6}  checked={:5}/{:5}  ok={:5}  err={:4}  panic={:2}  miss={:4}",
            r.group, r.name, r.mode, r.checked, r.total, r.ok, r.err, r.panicked, r.missing
        );
        for s in &r.sample_errors {
            println!("       ! {s}");
        }
    }
    println!(
        "Audit done in {:.2}s: groups={} ok={} err={} panic={} miss={}",
        t0.elapsed().as_secs_f32(),
        results.len(),
        tot_ok,
        tot_err,
        tot_panic,
        tot_miss
    );
    if tot_panic > 0 {
        return Err(format!("audit recorded {tot_panic} panics"));
    }
    Ok(())
}

fn run_inspect(arc: &CascArchive, opts: &Opts) -> Result<(), String> {
    if let Some(sid) = opts.sno {
        let entry = arc.toc_entry(sid);
        let raw = arc.read_sno(sid).map_err(|e| e.to_string())?;
        let (ver, hdr_sid) = opend3_formats::read_sno_header(&raw).map_err(|e| e.to_string())?;
        println!(
            "SNO {sid} (hdr={hdr_sid}, ver={ver}, len={} bytes): {:?}",
            raw.len(),
            entry
        );
        if let Some(e) = entry {
            if e.group == SnoGroup::Appearance as i32 {
                let app = Appearance::parse(&raw).map_err(|e| e.to_string())?;
                println!(
                    "  Appearance: bones={} subobjs={} looks={} mats={} verts={} tris={}",
                    app.bones.len(),
                    app.subobjects.len(),
                    app.looks.len(),
                    app.materials.len(),
                    app.total_vertices(),
                    app.total_triangles()
                );
            } else if e.group == SnoGroup::Scene as i32 {
                let sc = Scene::parse(&raw).map_err(|e| e.to_string())?;
                println!(
                    "  Scene: {}x{} squares ({} walkable), marker_sets={}, appearance_sno={}",
                    sc.squares_x,
                    sc.squares_y,
                    sc.walkable_count(),
                    sc.marker_set_snos.len(),
                    sc.appearance_sno
                );
            }
        }
        return Ok(());
    }

    if let Some(q) = &opts.search {
        let grp = opts.group.as_deref().and_then(SnoGroup::id_from_name);
        let hits = arc.search(grp, q, 50);
        println!("Matches ({} shown):", hits.len());
        for h in hits {
            println!(
                "  [{:2}] {:14} {:7} {}",
                h.group,
                SnoGroup::name_from_id(h.group),
                h.sno_id,
                h.name
            );
        }
        return Ok(());
    }

    let s = arc.summary();
    println!("Branch:   {} ({})", s.build.branch, s.build.version);
    println!(
        "Packages: {:?} (active locale: {:?})",
        s.packages, s.active_locale
    );
    println!(
        "Index:    {} idx entries, {} encoding entries, {} CoreTOC entries",
        s.idx_entries, s.encoding_entries, s.toc_entries
    );
    println!(
        "Base SNO: {} total, {} missing locally",
        s.base_sno_count, s.base_missing_local
    );
    println!(
        "Locale:   {:.1} MiB | Videos: {:.1} MiB",
        s.locale_bytes as f64 / 1_048_576.0,
        s.video_bytes as f64 / 1_048_576.0
    );
    println!("Top SNO groups by uncompressed size:");
    for g in s.groups.iter().take(20) {
        println!(
            "  [{:2}] {:18} {:6} files  {:8.1} MiB",
            g.group,
            g.name,
            g.count,
            g.uncompressed_bytes as f64 / 1_048_576.0
        );
    }
    Ok(())
}

fn resolve_sno(arc: &CascArchive, group: SnoGroup, opts: &Opts) -> Result<i32, String> {
    if let Some(sid) = opts.sno {
        return Ok(sid);
    }
    let name = opts
        .name
        .as_deref()
        .ok_or_else(|| "specify --name <name> or --sno <id>".to_string())?;
    if let Some(sid) = arc.find_sno(group as i32, name) {
        return Ok(sid);
    }
    let hits = arc.search(Some(group as i32), name, 5);
    if hits.is_empty() {
        return Err(format!("no {:?} matching `{name}`", group));
    }
    eprintln!(
        "Matched `{}` (SNO {}) for `{name}`",
        hits[0].name, hits[0].sno_id
    );
    Ok(hits[0].sno_id)
}

pub(crate) fn make_frame(
    center: [f32; 3],
    yaw_deg: f32,
    pitch_deg: f32,
    dist: f32,
    aspect: f32,
    is_scene: bool,
    far_hint: f32,
) -> FrameParams {
    let yr = yaw_deg.to_radians();
    let pr = pitch_deg.clamp(5.0, 85.0).to_radians();
    let eye = [
        center[0] + dist * pr.cos() * yr.cos(),
        center[1] + dist * pr.cos() * yr.sin(),
        center[2] + dist * pr.sin(),
    ];
    let view = look_at_rh(eye, center, [0.0, 0.0, 1.0]);
    let near = if is_scene {
        1.0
    } else {
        (dist * 0.02).max(0.05)
    };
    let far = (dist + far_hint).max(500.0);
    let proj = perspective_rh_z01(45.0f32.to_radians(), aspect, near, far);
    let sun = normalize3([0.55, 0.40, 0.73]);
    FrameParams {
        view_proj: mul_mat4(proj, view),
        sun_dir: [sun[0], sun[1], sun[2], 0.0],
        sun_color: [0.95, 0.90, 0.82, 0.0],
        hemi_sky: [0.36, 0.42, 0.54, 0.0],
        hemi_ground: [0.22, 0.20, 0.18, 0.0],
        fog_color: if is_scene {
            [0.07, 0.09, 0.12, 130.0]
        } else {
            [0.10, 0.11, 0.14, 0.0]
        },
        fog_params: [
            if is_scene { 1.0 / 160.0 } else { 0.0 },
            eye[0],
            eye[1],
            eye[2],
        ],
        light_pos: [[0.0; 4]; 8],
        light_color: [[0.0; 4]; 8],
    }
}

fn run_view(arc: &CascArchive, opts: &Opts, is_scene: bool) -> Result<(), String> {
    let (app_sno, spawn_hint, label) = if is_scene {
        let sc_sno = resolve_sno(arc, SnoGroup::Scene, opts)?;
        let raw = arc.read_sno(sc_sno).map_err(|e| e.to_string())?;
        let sc = Scene::parse(&raw).map_err(|e| e.to_string())?;
        let nm = arc.sno_name(sc_sno).unwrap_or("scene").to_string();
        eprintln!(
            "Scene `{nm}` ({sc_sno}): {}x{} nav squares ({} walkable), marker_sets={}, app={}",
            sc.squares_x,
            sc.squares_y,
            sc.walkable_count(),
            sc.marker_set_snos.len(),
            sc.appearance_sno
        );
        (sc.appearance_sno, sc.find_spawn_local(), nm)
    } else {
        let sid = resolve_sno(arc, SnoGroup::Appearance, opts)?;
        let nm = arc.sno_name(sid).unwrap_or("model").to_string();
        (sid, None, nm)
    };

    let raw_app = arc.read_sno(app_sno).map_err(|e| e.to_string())?;
    let app = Appearance::parse(&raw_app).map_err(|e| e.to_string())?;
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

    let title = format!("opend3 — {label}");
    let mut cfg = WindowConfig::new(&title, opts.width as i32, opts.height as i32);
    cfg.hidden = hidden;
    let (win, mut gpu) = GfxDevice::create_window_and_device(&cfg, opts.backend)?;
    let mut renderer = Renderer::new(&mut gpu)?;
    let gpu_app = renderer.upload_appearance(
        &mut gpu,
        arc,
        &app,
        opts.look,
        opts.max_tex.unwrap_or(512),
        opts.all_subobjs,
    )?;
    let bmin = gpu_app.bounds.min;
    let bmax = gpu_app.bounds.max;
    let center = spawn_hint.unwrap_or([
        (bmin[0] + bmax[0]) * 0.5,
        (bmin[1] + bmax[1]) * 0.5,
        (bmin[2] + bmax[2]) * 0.5,
    ]);
    let ext = [bmax[0] - bmin[0], bmax[1] - bmin[1], bmax[2] - bmin[2]];
    let radius = (ext[0] * ext[0] + ext[1] * ext[1] + ext[2] * ext[2])
        .sqrt()
        .max(1.0);

    let mut yaw = opts.yaw.unwrap_or(if is_scene { 45.0 } else { -25.0 });
    let mut pitch = opts.pitch.unwrap_or(if is_scene { 48.0 } else { 18.0 });
    let mut dist = if opts.dist > 0.0 {
        opts.dist
    } else if is_scene {
        80.0
    } else {
        radius * 1.45
    };
    let clear = if is_scene {
        [0.07, 0.09, 0.12, 1.0]
    } else {
        [0.11, 0.12, 0.15, 1.0]
    };

    if let Some(out_ppm) = &opts.screenshot {
        let frame = make_frame(
            center,
            yaw,
            pitch,
            dist,
            rw as f32 / rh as f32,
            is_scene,
            radius * 4.0,
        );
        let dc = [DrawCall {
            appearance: &gpu_app,
            model: MAT4_IDENTITY,
            tint: [1.0, 1.0, 1.0, 1.0],
            use_lightmap: is_scene && !opts.no_lightmap,
            lm_gain: 1.2,
        }];
        let (rt, stats) =
            renderer.render_to_offscreen(&mut gpu, rw, rh, clear, &frame, &dc, &[], None)?;
        renderer.save_screenshot(&mut gpu, rt, rw, rh, out_ppm)?;
        gpu.commit();
        println!(
            "Saved {out_ppm} ({rw}x{rh}) | draws={} tris={} textures={} vram={:.1} MiB",
            stats.draws,
            stats.triangles,
            stats.textures_cached,
            stats.vram_tex_bytes as f64 / 1_048_576.0,
        );
        renderer.destroy_appearance(&mut gpu, gpu_app);
        renderer.destroy(&mut gpu);
        drop(gpu);
        drop(win);
        return Ok(());
    }

    let mut win_w = opts.width;
    let mut win_h = opts.height;
    let mut keys = [false; 256];
    let mut last = Instant::now();
    'main_loop: loop {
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
                SdlEvent::KeyDown { scancode, .. } => {
                    if scancode == SCANCODE_ESCAPE || scancode == SCANCODE_Q {
                        break 'main_loop;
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
                SdlEvent::MouseWheel { y, .. } => {
                    dist = (dist * if y > 0 { 0.88 } else { 1.12 }).clamp(0.5, 1000.0);
                }
                _ => {}
            }
        }
        let now = Instant::now();
        let dt = (now - last).as_secs_f32().min(0.1);
        last = now;
        if keys[SCANCODE_LEFT] || keys[SCANCODE_A] {
            yaw -= 70.0 * dt;
        }
        if keys[SCANCODE_RIGHT] || keys[SCANCODE_D] {
            yaw += 70.0 * dt;
        }
        if keys[SCANCODE_UP] || keys[SCANCODE_W] {
            pitch = (pitch + 45.0 * dt).clamp(5.0, 85.0);
        }
        if keys[SCANCODE_DOWN] || keys[SCANCODE_S] {
            pitch = (pitch - 45.0 * dt).clamp(5.0, 85.0);
        }
        if keys[SCANCODE_EQUALS] {
            dist = (dist * (1.0 - 0.9 * dt)).max(0.5);
        }
        if keys[SCANCODE_MINUS] {
            dist = (dist * (1.0 + 0.9 * dt)).min(1000.0);
        }

        let frame = make_frame(
            center,
            yaw,
            pitch,
            dist,
            rw as f32 / rh as f32,
            is_scene,
            radius * 4.0,
        );
        let dc = [DrawCall {
            appearance: &gpu_app,
            model: MAT4_IDENTITY,
            tint: [1.0, 1.0, 1.0, 1.0],
            use_lightmap: is_scene && !opts.no_lightmap,
            lm_gain: 1.2,
        }];
        let (rt, _) =
            renderer.render_to_offscreen(&mut gpu, rw, rh, clear, &frame, &dc, &[], None)?;
        renderer.compose(&mut gpu, rt, None, win_w, win_h, false);
        gpu.commit();
        win.swap();
        std::thread::sleep(Duration::from_millis(1));
    }

    renderer.destroy_appearance(&mut gpu, gpu_app);
    renderer.destroy(&mut gpu);
    Ok(())
}
