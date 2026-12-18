//! `opend3` CLI and interactive client built on `gizlet/game-kit`.

use std::env;
use std::process;
use std::time::{Duration, Instant};

use game_kit_gfx::{BackendPreference, GfxDevice};
use game_kit_host::sdl::{SdlEvent, WindowConfig};
use opend3_formats::appearance::Appearance;
use opend3_formats::casc::CascArchive;
use opend3_formats::scene::Scene;
use opend3_formats::SnoGroup;
use opend3_render::math::{look_at_rh, mul_mat4, normalize3, perspective_rh_z01, MAT4_IDENTITY};
use opend3_render::{DrawCall, FrameParams, Renderer};

const SCANCODE_A: usize = 4;
const SCANCODE_D: usize = 7;
const SCANCODE_Q: usize = 20;
const SCANCODE_S: usize = 22;
const SCANCODE_W: usize = 26;
const SCANCODE_ESCAPE: usize = 41;
const SCANCODE_EQUALS: usize = 46;
const SCANCODE_MINUS: usize = 45;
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
         \n\
         View options:\n\
           --look <idx>          Appearance look index (default: 0)\n\
           --all-subobjs         Render all subobjects (including alternate armor/gibs)\n\
           --max-tex <dim>       Max texture dimension via mip-skip (default: 512)\n\
           --width <px>          Window width (default: 960)\n\
           --height <px>         Window height (default: 720)\n\
           --render-width <px>   Offscreen 3D width (default: window width; e.g. 448 for RK3326)\n\
           --render-height <px>  Offscreen 3D height (default: window height; e.g. 336 for RK3326)\n\
           --yaw <deg>           Camera orbit yaw in degrees\n\
           --pitch <deg>         Camera orbit pitch in degrees\n\
           --dist <units>        Camera distance (0 = auto-fit)\n\
           --no-lightmap         Disable baked autoLM sampling\n\
           --screenshot <ppm>    Render one frame offscreen, save PPM, and exit\n\
           --backend <mode>      auto | gl | vk (default: auto)\n\
           --locale <code>       Preferred locale package (e.g. zhCN, enUS)"
    );
    process::exit(2);
}

#[derive(Default)]
struct Opts {
    data: Option<String>,
    locale: Option<String>,
    search: Option<String>,
    group: Option<String>,
    name: Option<String>,
    sno: Option<i32>,
    look: usize,
    all_subobjs: bool,
    max_tex: u32,
    width: u32,
    height: u32,
    render_width: u32,
    render_height: u32,
    yaw: Option<f32>,
    pitch: Option<f32>,
    dist: f32,
    no_lightmap: bool,
    screenshot: Option<String>,
    backend: BackendPreference,
}

fn parse_opts(args: &[String]) -> Opts {
    let mut o = Opts {
        max_tex: 512,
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
            "--locale" => o.locale = Some(next(&mut i).to_string()),
            "--search" => o.search = Some(next(&mut i).to_string()),
            "--group" => o.group = Some(next(&mut i).to_string()),
            "--name" => o.name = Some(next(&mut i).to_string()),
            "--sno" => o.sno = Some(next(&mut i).parse().unwrap_or_else(|_| usage())),
            "--look" => o.look = next(&mut i).parse().unwrap_or_else(|_| usage()),
            "--all-subobjs" => o.all_subobjs = true,
            "--max-tex" => o.max_tex = next(&mut i).parse().unwrap_or_else(|_| usage()),
            "--width" => o.width = next(&mut i).parse().unwrap_or_else(|_| usage()),
            "--height" => o.height = next(&mut i).parse().unwrap_or_else(|_| usage()),
            "--render-width" => o.render_width = next(&mut i).parse().unwrap_or_else(|_| usage()),
            "--render-height" => o.render_height = next(&mut i).parse().unwrap_or_else(|_| usage()),
            "--yaw" => o.yaw = Some(next(&mut i).parse().unwrap_or_else(|_| usage())),
            "--pitch" => o.pitch = Some(next(&mut i).parse().unwrap_or_else(|_| usage())),
            "--dist" => o.dist = next(&mut i).parse().unwrap_or_else(|_| usage()),
            "--no-lightmap" => o.no_lightmap = true,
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

    let t0 = Instant::now();
    let arc = CascArchive::open(data, opts.locale.as_deref()).unwrap_or_else(|e| {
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

    let res = match cmd {
        "inspect" => run_inspect(&arc, &opts),
        "model" => run_view(&arc, &opts, false),
        "scene" => run_view(&arc, &opts, true),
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
    eprintln!(
        "Appearance `{label}` ({app_sno}): bones={} subobjs={} looks={} mats={}",
        app.bones.len(),
        app.subobjects.len(),
        app.looks.len(),
        app.materials.len()
    );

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
    eprintln!(
        "Gfx backend={:?} gles={} etc2={} renderer=\"{}\"",
        gpu.caps().backend,
        gpu.caps().is_gles,
        gpu.caps().supports_etc2,
        gpu.caps().renderer_name
    );

    let mut renderer = Renderer::new(&mut gpu)?;
    let gpu_app = renderer.upload_appearance(
        &mut gpu,
        arc,
        &app,
        opts.look,
        opts.max_tex,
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

    let mut yaw = opts.yaw.unwrap_or(if is_scene { 45.0 } else { 35.0 });
    let mut pitch = opts.pitch.unwrap_or(if is_scene { 48.0 } else { 22.0 });
    let mut dist = if opts.dist > 0.0 {
        opts.dist
    } else if is_scene {
        85.0
    } else {
        radius * 1.45
    };

    let build_frame = |yaw_deg: f32, pitch_deg: f32, dist: f32| -> FrameParams {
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
        let far = (dist + radius * 4.0).max(500.0);
        let proj = perspective_rh_z01(45.0f32.to_radians(), rw as f32 / rh as f32, near, far);
        let sun = normalize3([0.55, 0.40, 0.73]);
        FrameParams {
            view_proj: mul_mat4(proj, view),
            sun_dir: [sun[0], sun[1], sun[2], 0.0],
            sun_color: [0.95, 0.90, 0.82, 0.0],
            hemi_sky: [0.36, 0.42, 0.54, 0.0],
            hemi_ground: [0.22, 0.20, 0.18, 0.0],
            fog_color: if is_scene {
                [0.08, 0.10, 0.13, 140.0]
            } else {
                [0.10, 0.11, 0.14, 0.0]
            },
            fog_params: [
                if is_scene { 1.0 / 180.0 } else { 0.0 },
                eye[0],
                eye[1],
                eye[2],
            ],
        }
    };

    let clear = if is_scene {
        [0.08, 0.10, 0.13, 1.0]
    } else {
        [0.11, 0.12, 0.15, 1.0]
    };

    if let Some(out_ppm) = &opts.screenshot {
        let frame = build_frame(yaw, pitch, dist);
        let dc = [DrawCall {
            appearance: &gpu_app,
            model: MAT4_IDENTITY,
            tint: [1.0, 1.0, 1.0, 1.0],
            use_lightmap: is_scene && !opts.no_lightmap,
            lm_gain: 1.2,
        }];
        let (rt, stats) = renderer.render_to_offscreen(&mut gpu, rw, rh, clear, &frame, &dc)?;
        renderer.save_screenshot(&mut gpu, rt, rw, rh, out_ppm)?;
        gpu.commit();
        println!(
            "Saved {out_ppm} ({rw}x{rh}) | submeshes={} draws={} tris={} verts={} textures={} vram={:.1} MiB | target=({:.1},{:.1},{:.1}) dist={:.1}",
            gpu_app.submeshes.len(),
            stats.draws,
            stats.triangles,
            gpu_app.total_vertices,
            stats.textures_cached,
            stats.vram_tex_bytes as f64 / 1_048_576.0,
            center[0],
            center[1],
            center[2],
            dist
        );
        renderer.destroy(&mut gpu);
        drop(gpu);
        drop(win);
        return Ok(());
    }

    let mut keys = [false; 256];
    let mut last = Instant::now();
    'main_loop: loop {
        while let Some(ev) = win.poll_event() {
            match ev {
                SdlEvent::Quit => break 'main_loop,
                SdlEvent::WindowResized(w, h) => {
                    if w > 0 && h > 0 {
                        gpu.resize(w as u32, h as u32);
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

        let frame = build_frame(yaw, pitch, dist);
        let dc = [DrawCall {
            appearance: &gpu_app,
            model: MAT4_IDENTITY,
            tint: [1.0, 1.0, 1.0, 1.0],
            use_lightmap: is_scene && !opts.no_lightmap,
            lm_gain: 1.2,
        }];
        let (rt, _) = renderer.render_to_offscreen(&mut gpu, rw, rh, clear, &frame, &dc)?;
        renderer.blit_to_screen(&mut gpu, rt);
        gpu.commit();
        win.swap();
        std::thread::sleep(Duration::from_millis(1));
    }

    renderer.destroy(&mut gpu);
    Ok(())
}
