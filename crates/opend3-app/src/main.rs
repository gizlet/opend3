//! `opend3` CLI and interactive client built on `gizlet/game-kit`.

use std::collections::HashMap;
use std::env;
use std::process;
use std::time::{Duration, Instant};

use game_kit_gfx::{BackendPreference, GfxDevice};
use game_kit_host::input::{Button, InputHost};
use game_kit_host::sdl::{SdlEvent, WindowConfig};
use opend3_formats::appearance::Appearance;
use opend3_formats::casc::CascArchive;
use opend3_formats::scene::Scene;
use opend3_formats::{SnoGroup, NAV_CELL_SIZE};
use opend3_pack::preset::{
    collect_scene_props, load_area_preset, resolve_area_title, resolve_hero_appearance_sno,
};
use opend3_pack::{build_pack, PackMode, PackOptions, PackProfile, PackRuntime};
use opend3_render::hud::MINIMAP_SIZE;
use opend3_render::math::{
    from_quat_pos_scale, look_at_rh, mul_mat4, normalize3, perspective_rh_z01, rotation_z,
    translation, Mat4, MAT4_IDENTITY,
};
use opend3_render::{CullSphere, DrawCall, FrameParams, GpuAppearance, Renderer};
use opend3_sim::{NavTile, NavWorld, PlayerState};

const SCANCODE_A: usize = 4;
const SCANCODE_D: usize = 7;
const SCANCODE_E: usize = 8;
const SCANCODE_H: usize = 11;
const SCANCODE_Q: usize = 20;
const SCANCODE_S: usize = 22;
const SCANCODE_W: usize = 26;
const SCANCODE_ESCAPE: usize = 41;
const SCANCODE_MINUS: usize = 45;
const SCANCODE_EQUALS: usize = 46;
const SCANCODE_RIGHT: usize = 79;
const SCANCODE_LEFT: usize = 80;
const SCANCODE_DOWN: usize = 81;
const SCANCODE_UP: usize = 82;

fn usage() -> ! {
    eprintln!(
        "opend3 — Clean-room isometric ARPG engine (zero bundled assets)\n\
         \n\
         Usage:\n\
           opend3 inspect --data <dir> [--locale zhCN] [--search <text>] [--group <name>] [--sno <id>]\n\
           opend3 model   --data <dir> (--name <name> | --sno <id>) [view options]\n\
           opend3 scene   --data <dir> (--name <name> | --sno <id>) [view options]\n\
           opend3 world   --data <dir> [--area tristram|cain|cathedral|inn] [view options]\n\
           opend3 pack    --data <casc_dir> --out <pack_dir> [pack options]\n\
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
           --backend <mode>      auto | gl | vk (default: auto)\n\
           --locale <code>       Preferred locale package (e.g. zhCN, enUS)\n\
         \n\
         Pack options:\n\
           --out <dir>           Output directory (writes `<dir>/.opend3/`)\n\
           --mode <mode>         subset (default, 4 playable areas) | full (all scenes)\n\
           --profile <name>      rk3326 (default) | h700 | desktop\n\
           --lightmap-tex <dim>  Override baked lightmap max dimension\n\
           --floor-tex <dim>     Override baked 5-layer floor texture size (default: 1024)\n\
           --chunk-size <units>  Override static chunk batch size (default: 120)\n\
           --qem-ratio <f32>     Override scene QEM surviving triangle ratio (0.1..=1.0)\n\
           --limit-scenes <n>    Cap extra scenes in `full` mode"
    );
    process::exit(2);
}

#[derive(Default)]
struct Opts {
    data: Option<String>,
    out: Option<String>,
    mode: Option<String>,
    profile: Option<String>,
    locale: Option<String>,
    area: String,
    search: Option<String>,
    group: Option<String>,
    name: Option<String>,
    sno: Option<i32>,
    look: usize,
    all_subobjs: bool,
    no_props: bool,
    no_hud: bool,
    no_lightmap: bool,
    test_walk: bool,
    max_tex: Option<u32>,
    lightmap_tex: Option<u32>,
    floor_tex: Option<u32>,
    chunk_size: Option<f32>,
    qem_ratio: Option<f32>,
    limit_scenes: Option<usize>,
    width: u32,
    height: u32,
    render_width: u32,
    render_height: u32,
    yaw: Option<f32>,
    pitch: Option<f32>,
    dist: f32,
    screenshot: Option<String>,
    backend: BackendPreference,
}

fn parse_opts(args: &[String]) -> Opts {
    let mut o = Opts {
        area: "tristram".to_string(),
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
        eprintln!("Missing required --data <dir>");
        usage();
    });

    let res = match cmd {
        "pack" => run_pack(data, &opts),
        "world" => {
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
                    let arc = open_casc(data, opts.locale.as_deref());
                    run_world(WorldSource::Casc(Box::new(arc)), &opts)
                }
                Err(e) => Err(e),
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
                    "  assets: appearances={} textures={} (baked_floors={})",
                    m.appearance_count, m.texture_count, m.baked_floor_count
                );
                println!(
                    "  meshopt: batches {} -> {} | tris {} -> {}",
                    m.batches_before, m.batches_after, m.tris_before, m.tris_after
                );
                println!(
                    "  size: textures={:.2} MiB world={:.2} MiB total={:.2} MiB",
                    m.textures_bytes as f64 / 1_048_576.0,
                    m.world_bytes as f64 / 1_048_576.0,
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

    let report = build_pack(data, out, &po)?;
    let m = &report.manifest;
    println!(
        "PASS pack -> {out}/.opend3/ ({}/{}, {:.2}s) | apps={} tex={} (floors={} skipped={}) | batches {} -> {} | tris {} -> {} | {:.2} MiB",
        m.mode,
        m.profile,
        report.elapsed_secs,
        m.appearance_count,
        m.texture_count,
        m.baked_floor_count,
        report.skipped_textures,
        m.batches_before,
        m.batches_after,
        m.tris_before,
        m.tris_after,
        m.total_bytes as f64 / 1_048_576.0
    );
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

fn make_frame(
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

enum WorldSource {
    Casc(Box<CascArchive>),
    Pack(Box<PackRuntime>),
}

struct PropInstance {
    app_sno: i32,
    model: Mat4,
    pos: [f32; 3],
    has_shadow: bool,
}

struct WorldMeta {
    area_title: String,
    spawn_hint: Option<[f32; 2]>,
    default_yaw: f32,
    default_pitch: f32,
    default_dist: f32,
    clear_rgba: [f32; 4],
    tile_apps_meta: Vec<(i32, f32, f32)>,
    hero_app_sno: i32,
    props: Vec<PropInstance>,
    nav: NavWorld,
}

fn prepare_world(source: &WorldSource, opts: &Opts) -> Result<WorldMeta, String> {
    match source {
        WorldSource::Casc(arc) => {
            let preset = load_area_preset(arc, &opts.area)?;
            let area_title = resolve_area_title(arc, preset.display_key, preset.fallback_title);
            let mut nav = NavWorld::default();
            let mut scenes = Vec::new();
            let mut tile_apps_meta = Vec::new();
            for spec in &preset.tiles {
                let raw = arc.read_sno(spec.scene_sno).map_err(|e| e.to_string())?;
                let sc = Scene::parse(&raw).map_err(|e| e.to_string())?;
                if sc.walkable_count() == 0 && preset.tiles.len() > 1 {
                    continue;
                }
                nav.push_tile(NavTile::from_scene(&sc, spec.origin_x, spec.origin_y));
                tile_apps_meta.push((sc.appearance_sno, spec.origin_x, spec.origin_y));
                scenes.push((sc, spec.origin_x, spec.origin_y));
            }
            let props = if opts.no_props {
                Vec::new()
            } else {
                collect_scene_props(arc, &scenes)
                    .into_iter()
                    .map(|p| PropInstance {
                        app_sno: p.app_sno,
                        model: from_quat_pos_scale(p.quat_xyzw, p.pos, p.scale),
                        pos: p.pos,
                        has_shadow: p.has_shadow,
                    })
                    .collect()
            };
            Ok(WorldMeta {
                area_title,
                spawn_hint: preset.spawn_hint,
                default_yaw: preset.default_yaw,
                default_pitch: preset.default_pitch,
                default_dist: preset.default_dist,
                clear_rgba: preset.clear_rgba,
                tile_apps_meta,
                hero_app_sno: resolve_hero_appearance_sno(arc),
                props,
                nav,
            })
        }
        WorldSource::Pack(pack) => {
            let area = pack.world.area(&opts.area).ok_or_else(|| {
                format!(
                    "area `{}` not in pack (available: {})",
                    opts.area,
                    pack.manifest.areas.join(", ")
                )
            })?;
            let mut nav = NavWorld::default();
            let mut tile_apps_meta = Vec::with_capacity(area.tiles.len());
            for t in &area.tiles {
                nav.push_tile(NavTile {
                    origin_x: t.origin_x,
                    origin_y: t.origin_y,
                    squares_x: t.squares_x as usize,
                    squares_y: t.squares_y as usize,
                    squares: t.squares.clone(),
                });
                tile_apps_meta.push((t.app_sno, t.origin_x, t.origin_y));
            }
            let props = if opts.no_props {
                Vec::new()
            } else {
                area.props
                    .iter()
                    .map(|p| PropInstance {
                        app_sno: p.app_sno,
                        model: from_quat_pos_scale(p.quat_xyzw, p.pos, p.scale),
                        pos: p.pos,
                        has_shadow: p.has_shadow,
                    })
                    .collect()
            };
            Ok(WorldMeta {
                area_title: area.title.clone(),
                spawn_hint: area.spawn_hint,
                default_yaw: area.default_yaw,
                default_pitch: area.default_pitch,
                default_dist: area.default_dist,
                clear_rgba: area.clear_rgba,
                tile_apps_meta,
                hero_app_sno: pack.world.hero_app_sno(),
                props,
                nav,
            })
        }
    }
}

fn upload_world_app(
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

fn run_world(source: WorldSource, opts: &Opts) -> Result<(), String> {
    let WorldMeta {
        area_title,
        spawn_hint,
        default_yaw,
        default_pitch,
        default_dist,
        clear_rgba,
        tile_apps_meta,
        hero_app_sno,
        props,
        nav,
    } = prepare_world(&source, opts)?;

    if opts.test_walk {
        let (spawn, end, dist_moved, blocks) = nav.run_walk_smoke(spawn_hint)?;
        println!(
            "PASS --test-walk area=`{}` ({area_title}) | tiles={} walkable={} | spawn=({:.1},{:.1},{:.1}) end=({:.1},{:.1},{:.1}) moved={:.1} wall_blocks={}",
            opts.area,
            nav.tiles.len(),
            nav.walkable_count(),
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

    let spawn = nav
        .find_spawn(spawn_hint)
        .ok_or_else(|| "no walkable spawn square".to_string())?;
    let mut player = PlayerState {
        pos: spawn,
        yaw: 0.35,
        speed: 26.0,
    };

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

    let title = format!("opend3 — {area_title}");
    let mut cfg = WindowConfig::new(&title, opts.width as i32, opts.height as i32);
    cfg.hidden = hidden;
    let (win, mut gpu) = GfxDevice::create_window_and_device(&cfg, opts.backend)?;
    let mut renderer = Renderer::new(&mut gpu)?;
    eprintln!(
        "World `{area_title}`: {} tiles, {} walkable squares, {} props, font=`{}`, etc2_hw={}",
        tile_apps_meta.len(),
        nav.walkable_count(),
        props.len(),
        renderer.hud.font_name(),
        gpu.caps().supports_etc2
    );

    let view_max_tex = opts.max_tex.unwrap_or(512);
    let mut tile_apps = Vec::with_capacity(tile_apps_meta.len());
    for &(app_sno, ox, oy) in &tile_apps_meta {
        let gpu_app = upload_world_app(&source, &mut renderer, &mut gpu, app_sno, view_max_tex)?;
        tile_apps.push((gpu_app, translation([ox, oy, 0.0])));
    }

    let mut app_cache: HashMap<i32, GpuAppearance> = HashMap::new();
    for p in &props {
        if app_cache.contains_key(&p.app_sno) {
            continue;
        }
        if let Ok(ga) = upload_world_app(
            &source,
            &mut renderer,
            &mut gpu,
            p.app_sno,
            view_max_tex.min(256),
        ) {
            app_cache.insert(p.app_sno, ga);
        }
    }

    let hero_app = upload_world_app(&source, &mut renderer, &mut gpu, hero_app_sno, view_max_tex)?;

    let mut yaw = opts.yaw.unwrap_or(default_yaw);
    let pitch = opts.pitch.unwrap_or(default_pitch);
    let mut dist = if opts.dist > 0.0 {
        opts.dist
    } else {
        default_dist
    };
    let mut show_hud = !opts.no_hud;
    let mut win_w = opts.width;
    let mut win_h = opts.height;

    let mut mm_rgba = vec![0u8; MINIMAP_SIZE * MINIMAP_SIZE * 4];
    let mut last_mm_key: Option<(i32, i32, i32)> = None;

    let update_minimap_if_needed =
        |renderer: &mut Renderer,
         gpu: &mut GfxDevice,
         nav: &NavWorld,
         pos: [f32; 3],
         yaw_deg: f32,
         buf: &mut [u8],
         last_key: &mut Option<(i32, i32, i32)>| {
            let key = (
                (pos[0] / NAV_CELL_SIZE).floor() as i32,
                (pos[1] / NAV_CELL_SIZE).floor() as i32,
                (yaw_deg / 5.0).round() as i32,
            );
            if *last_key == Some(key) {
                return;
            }
            *last_key = Some(key);
            let yr = yaw_deg.to_radians();
            let fwd = (-yr.cos(), -yr.sin());
            let right = (-yr.sin(), yr.cos());
            let half = (MINIMAP_SIZE / 2) as f32;
            let step = NAV_CELL_SIZE * 1.3;
            for py in 0..MINIMAP_SIZE {
                let dy = (half - py as f32) * step;
                for px in 0..MINIMAP_SIZE {
                    let dx = (px as f32 - half) * step;
                    let wx = pos[0] + right.0 * dx + fwd.0 * dy;
                    let wy = pos[1] + right.1 * dx + fwd.1 * dy;
                    let i = (py * MINIMAP_SIZE + px) * 4;
                    if (px as f32 - half).abs() <= 1.2 && (py as f32 - half).abs() <= 1.2 {
                        buf[i..i + 4].copy_from_slice(&[255, 212, 82, 255]);
                    } else if let Some(sq) = nav.sample(wx, wy) {
                        if sq.is_walkable() {
                            buf[i..i + 4].copy_from_slice(&[135, 118, 92, 185]);
                        } else {
                            buf[i..i + 4].copy_from_slice(&[28, 30, 36, 150]);
                        }
                    } else {
                        buf[i..i + 4].copy_from_slice(&[10, 12, 16, 110]);
                    }
                }
            }
            renderer.hud.update_minimap(gpu, buf);
        };

    let build_hud = |renderer: &mut Renderer,
                     sw: u32,
                     sh: u32,
                     area_title: &str,
                     player: &PlayerState,
                     fps: f32,
                     draws: usize,
                     tris: usize,
                     vram_mb: f64,
                     etc2_mb: Option<f64>| {
        let hud = &mut renderer.hud;
        hud.begin();
        let scale: f32 = if sh <= 480 { 1.0 } else { 1.35 };
        let pad = (10.0 * scale).round();
        let lh = hud.text_height(scale);

        // Top-left compact telemetry pill
        let info = format!(
            "FPS {:4.0} | D {} | {}k tris | {:.0}M",
            fps,
            draws,
            tris / 1000,
            vram_mb
        );
        let coord = match etc2_mb {
            Some(em) => format!(
                "({:.1}, {:.1}, {:.1}) | ETC2 {:.0}M",
                player.pos[0], player.pos[1], player.pos[2], em
            ),
            None => format!(
                "({:.1}, {:.1}, {:.1})",
                player.pos[0], player.pos[1], player.pos[2]
            ),
        };
        let lw = hud
            .measure_text(&info, scale)
            .max(hud.measure_text(&coord, scale))
            + pad * 2.0;
        let box_h = lh * 2.1 + pad * 1.4;
        hud.rect(pad, pad, lw, box_h, [12, 14, 18, 180]);
        hud.rect_outline(pad, pad, lw, box_h, 1.0, [145, 118, 72, 200]);
        hud.text(pad * 1.8, pad * 1.5, scale, &info, [235, 224, 200, 255]);
        hud.text(
            pad * 1.8,
            pad * 1.5 + lh * 1.05,
            scale,
            &coord,
            [180, 174, 160, 240],
        );

        // Top-right area title + minimap
        let mm_px = (96.0 * scale).round();
        let tw = hud.measure_text(area_title, scale * 1.15);
        let rw_box = (mm_px + pad).max(tw + pad * 1.6);
        let rx = sw as f32 - pad - rw_box;
        let title_h = lh * 1.3 + pad * 0.8;
        let mm_x = rx + (rw_box - mm_px) * 0.5;
        let mm_y = pad + title_h;
        hud.rect(
            rx,
            pad,
            rw_box,
            title_h + mm_px + pad * 0.6,
            [12, 14, 18, 180],
        );
        hud.rect_outline(
            rx,
            pad,
            rw_box,
            title_h + mm_px + pad * 0.6,
            1.0,
            [145, 118, 72, 200],
        );
        hud.rect_outline(
            mm_x - 1.0,
            mm_y - 1.0,
            mm_px + 2.0,
            mm_px + 2.0,
            1.0,
            [92, 78, 52, 175],
        );
        hud.text(
            rx + (rw_box - tw) * 0.5,
            pad + pad * 0.45,
            scale * 1.15,
            area_title,
            [244, 208, 128, 255],
        );
        hud.place_minimap(mm_x, mm_y, mm_px, mm_px);

        // Bottom hint bar
        let hint = "WASD/Stick Move  Q/E or L1/R1 Rotate  +/- Zoom  H HUD  Esc/Sel+Start Quit";
        let hw = hud.measure_text(hint, scale * 0.85) + pad * 2.0;
        let hh = lh * 0.9 + pad;
        let hx = ((sw as f32 - hw) * 0.5).max(pad);
        let hy = sh as f32 - pad - hh;
        hud.rect(hx, hy, hw.min(sw as f32 - pad * 2.0), hh, [12, 14, 18, 155]);
        hud.text(
            hx + pad,
            hy + pad * 0.45,
            scale * 0.85,
            hint,
            [198, 190, 174, 225],
        );
    };

    let render_world_frame = |renderer: &mut Renderer,
                              gpu: &mut GfxDevice,
                              player: &PlayerState,
                              yaw_deg: f32,
                              dist: f32,
                              sw: u32,
                              sh: u32,
                              fps: f32,
                              show_hud: bool,
                              compose_target: Option<game_kit_gfx::RenderTargetId>|
     -> Result<opend3_render::FrameStats, String> {
        let target = [player.pos[0], player.pos[1], player.pos[2] + 3.0];
        let frame = make_frame(
            target,
            yaw_deg,
            pitch,
            dist,
            rw as f32 / rh as f32,
            true,
            320.0,
        );
        let cull = CullSphere {
            center: target,
            radius: dist * 1.45 + 20.0,
        };

        let mut draws = Vec::with_capacity(tile_apps.len() + props.len() + 1);
        for (ga, mat) in &tile_apps {
            draws.push(DrawCall {
                appearance: ga,
                model: *mat,
                tint: [1.0, 1.0, 1.0, 1.0],
                use_lightmap: !opts.no_lightmap,
                lm_gain: 1.2,
            });
        }
        let mut shadows = Vec::with_capacity(props.len() / 2 + 1);
        for p in &props {
            if let Some(ga) = app_cache.get(&p.app_sno) {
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
        draws.push(DrawCall {
            appearance: &hero_app,
            model: from_quat_pos_scale(rotation_z(player.yaw), player.pos, 1.0),
            tint: [1.0, 1.0, 1.0, 1.0],
            use_lightmap: false,
            lm_gain: 1.0,
        });
        shadows.push((player.pos, 2.4));

        let (rt, stats) = renderer.render_to_offscreen(
            gpu,
            rw,
            rh,
            clear_rgba,
            &frame,
            &draws,
            &shadows,
            Some(cull),
        )?;
        if show_hud {
            let etc2_mb = if stats.etc2_vram_bytes > 0 && !stats.native_etc2 {
                Some(stats.etc2_vram_bytes as f64 / 1_048_576.0)
            } else {
                None
            };
            build_hud(
                renderer,
                sw,
                sh,
                &area_title,
                player,
                fps,
                stats.draws,
                stats.triangles,
                stats.vram_tex_bytes as f64 / 1_048_576.0,
                etc2_mb,
            );
        }
        renderer.compose(gpu, rt, compose_target, sw, sh, show_hud);
        Ok(stats)
    };

    if let Some(out_ppm) = &opts.screenshot {
        update_minimap_if_needed(
            &mut renderer,
            &mut gpu,
            &nav,
            player.pos,
            yaw,
            &mut mm_rgba,
            &mut last_mm_key,
        );
        let crt = renderer.ensure_compose_rt(&mut gpu, opts.width, opts.height)?;
        let stats = render_world_frame(
            &mut renderer,
            &mut gpu,
            &player,
            yaw,
            dist,
            opts.width,
            opts.height,
            60.0,
            show_hud,
            Some(crt),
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
            "Saved {out_ppm} ({}x{}, 3D {}x{}) | draws={} culled={} tris={} hud_verts={} textures={} vram={:.1} MiB{etc2_note} | pos=({:.1},{:.1},{:.1})",
            opts.width,
            opts.height,
            rw,
            rh,
            stats.draws,
            stats.culled,
            stats.triangles,
            renderer.hud.vertex_count(),
            stats.textures_cached,
            stats.vram_tex_bytes as f64 / 1_048_576.0,
            player.pos[0],
            player.pos[1],
            player.pos[2]
        );
        renderer.destroy_appearance(&mut gpu, hero_app);
        for (ga, _) in tile_apps {
            renderer.destroy_appearance(&mut gpu, ga);
        }
        for ga in app_cache.into_values() {
            renderer.destroy_appearance(&mut gpu, ga);
        }
        renderer.destroy(&mut gpu);
        drop(gpu);
        drop(win);
        return Ok(());
    }

    let mut input = InputHost::new();
    let start_time = Instant::now();
    let mut last = start_time;
    let mut fps_smooth = 60.0f32;
    let mut keys = [false; 256];
    let mut prev_select = false;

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
                SdlEvent::KeyDown { scancode, repeat } => {
                    if scancode == SCANCODE_ESCAPE {
                        break 'main_loop;
                    }
                    if scancode == SCANCODE_H && !repeat {
                        show_hud = !show_hud;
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
                    dist = (dist * if y > 0 { 0.88 } else { 1.12 }).clamp(18.0, 200.0);
                }
                _ => {}
            }
        }
        let now = Instant::now();
        let dt = (now - last).as_secs_f32().clamp(0.001, 0.1);
        last = now;
        fps_smooth = fps_smooth * 0.9 + (1.0 / dt) * 0.1;

        let inp = input.read(&win, (now - start_time).as_secs_f64());
        let sel = inp.mapped.down(Button::Select);
        if sel && inp.mapped.down(Button::Start) {
            break 'main_loop;
        }
        if sel && !prev_select {
            show_hud = !show_hud;
        }
        prev_select = sel;

        let mut sx = inp.mapped.sticks[0].0;
        let mut sy = -inp.mapped.sticks[0].1; // stick down (+y) -> screen backward (-y)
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

        if inp.mapped.down(Button::L1) || keys[SCANCODE_Q] {
            yaw -= 75.0 * dt;
        }
        if inp.mapped.down(Button::R1) || keys[SCANCODE_E] {
            yaw += 75.0 * dt;
        }
        if keys[SCANCODE_EQUALS] {
            dist = (dist * (1.0 - 0.9 * dt)).max(18.0);
        }
        if keys[SCANCODE_MINUS] {
            dist = (dist * (1.0 + 0.9 * dt)).min(200.0);
        }

        // Transform screen-space move input into Z-up world coordinates relative to camera yaw.
        let yr = yaw.to_radians();
        let fwd = (-yr.cos(), -yr.sin());
        let right = (-yr.sin(), yr.cos());
        let wx = right.0 * sx + fwd.0 * sy;
        let wy = right.1 * sx + fwd.1 * sy;
        player.step_walk(&nav, wx, wy, dt);

        if show_hud {
            update_minimap_if_needed(
                &mut renderer,
                &mut gpu,
                &nav,
                player.pos,
                yaw,
                &mut mm_rgba,
                &mut last_mm_key,
            );
        }
        render_world_frame(
            &mut renderer,
            &mut gpu,
            &player,
            yaw,
            dist,
            win_w,
            win_h,
            fps_smooth,
            show_hud,
            None,
        )?;
        gpu.commit();
        win.swap();
        std::thread::sleep(Duration::from_millis(1));
    }

    renderer.destroy_appearance(&mut gpu, hero_app);
    for (ga, _) in tile_apps {
        renderer.destroy_appearance(&mut gpu, ga);
    }
    for ga in app_cache.into_values() {
        renderer.destroy_appearance(&mut gpu, ga);
    }
    renderer.destroy(&mut gpu);
    Ok(())
}
