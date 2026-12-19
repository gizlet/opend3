//! 100% pure-Rust cutscene playback & smoke verification over `video.od3vid`.
//!
//! Decodes one baseline JPEG frame at a time via `zune-jpeg` and Ogg Vorbis audio via
//! `game-kit-host` (`lewton`), keeping peak RAM `< 2 MiB` on RK3326 handhelds.

use std::time::{Duration, Instant};

use game_kit_gfx::{
    GfxDevice, RenderTargetId, SamplerDesc, TextureDesc, TextureFormat, TextureMip,
};
use game_kit_host::audio::decode_ogg_vorbis;
use game_kit_host::input::{Button, InputHost};
use game_kit_host::sdl::{SdlEvent, SdlWindow};
use opend3_pack::VideoPack;
use opend3_render::Renderer;
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;
use zune_jpeg::JpegDecoder;

use crate::audio::{clip_rms, GameAudio};
use crate::SCANCODE_ESCAPE;

const SCANCODE_RETURN: usize = 40;
const SCANCODE_SPACE: usize = 44;

/// Decode a single JPEG frame into tightly-packed RGBA8 bytes matching `(expected_w, expected_h)`.
pub fn decode_jpeg_rgba(jpeg: &[u8], out_rgba: &mut Vec<u8>) -> Result<(u32, u32), String> {
    let opts = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGBA);
    let mut dec = JpegDecoder::new_with_options(jpeg, opts);
    dec.decode_headers()
        .map_err(|e| format!("jpeg header decode failed: {e:?}"))?;
    let (w, h) = dec
        .dimensions()
        .ok_or_else(|| "jpeg dimensions missing".to_string())?;
    let pixels = dec
        .decode()
        .map_err(|e| format!("jpeg decode failed: {e:?}"))?;
    out_rgba.clear();
    if pixels.len() == w * h * 4 {
        out_rgba.extend_from_slice(&pixels);
    } else if pixels.len() == w * h * 3 {
        out_rgba.reserve(w * h * 4);
        for rgb in pixels.as_chunks::<3>().0 {
            out_rgba.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
        }
    } else if pixels.len() == w * h {
        out_rgba.reserve(w * h * 4);
        for &g in &pixels {
            out_rgba.extend_from_slice(&[g, g, g, 255]);
        }
    } else {
        return Err(format!(
            "unexpected decoded jpeg buffer size {} for {}x{}",
            pixels.len(),
            w,
            h
        ));
    }
    Ok((w as u32, h as u32))
}

/// Headless `--test-video` self-test: verifies every clip's metadata, decodes sample frames
/// (first, 25%, middle, 75%, last) into RGBA, checks non-black luminance, and decodes audio PCM.
pub fn verify_video_pack(vp: &VideoPack) -> Result<usize, String> {
    let clips = vp.clips();
    if clips.is_empty() {
        return Err("video.od3vid contains 0 clips".into());
    }
    let mut rgba = Vec::new();
    for meta in &clips {
        if meta.width == 0 || meta.height == 0 || meta.frame_count < 4 {
            return Err(format!(
                "invalid video clip `{}` ({}x{}, {} frames)",
                meta.id, meta.width, meta.height, meta.frame_count
            ));
        }
        let fc = meta.frame_count as usize;
        let probes = [0, fc / 4, fc / 2, (fc * 3) / 4, fc - 1];
        let mut min_luma = 255u8;
        let mut max_luma = 0u8;
        for &idx in &probes {
            let jpg = vp
                .read_frame(&meta.id, idx)
                .map_err(|e| format!("read frame {idx} of `{}` failed: {e}", meta.id))?;
            let (w, h) = decode_jpeg_rgba(&jpg, &mut rgba)?;
            if w != u32::from(meta.width) || h != u32::from(meta.height) {
                return Err(format!(
                    "frame {idx} dimension mismatch: got {w}x{h}, expected {}x{}",
                    meta.width, meta.height
                ));
            }
            for px in rgba.as_chunks::<4>().0.iter().step_by(7) {
                let l = px[0].max(px[1]).max(px[2]);
                if l < min_luma {
                    min_luma = l;
                }
                if l > max_luma {
                    max_luma = l;
                }
            }
        }
        if max_luma < 16 || max_luma.saturating_sub(min_luma) < 24 {
            return Err(format!(
                "video `{}` sampled frames appear flat/blank (luma={min_luma}..{max_luma})",
                meta.id
            ));
        }
        let aud_raw = vp
            .read_audio(&meta.id)
            .map_err(|e| format!("read audio of `{}` failed: {e}", meta.id))?;
        let (aud_dur, rms) = if !aud_raw.is_empty() {
            let clip = decode_ogg_vorbis(&aud_raw)
                .map_err(|e| format!("decode audio of `{}` failed: {e}", meta.id))?;
            let rms = clip_rms(&clip);
            if clip.samples.len() < 256 || !rms.is_finite() || rms <= 1e-5 {
                return Err(format!(
                    "video `{}` audio produced invalid/silent PCM (rms={rms:.6})",
                    meta.id
                ));
            }
            (clip.duration_secs(), rms)
        } else {
            (0.0, 0.0)
        };
        println!(
            "  video `{}` ({}) {}x{} @ {:.1}fps frames={} dur={:.1}s max_luma={} audio={:.1}s rms={:.4}",
            meta.id,
            meta.title,
            meta.width,
            meta.height,
            meta.fps(),
            meta.frame_count,
            meta.duration_secs(),
            max_luma,
            aud_dur,
            rms
        );
    }
    Ok(clips.len())
}

/// Render a single letterboxed cutscene frame + skip prompt to an offscreen target (used by
/// `--screenshot` when `--play-intro` is passed) so CI/visual review can inspect CG playback.
#[allow(clippy::too_many_arguments)]
pub fn render_cutscene_frame_to_target(
    vp: &VideoPack,
    clip_id: &str,
    frame_frac: f32,
    renderer: &mut Renderer,
    gpu: &mut GfxDevice,
    target: Option<RenderTargetId>,
    sw: u32,
    sh: u32,
) -> Result<(), String> {
    let meta = vp
        .clip(clip_id)
        .ok_or_else(|| format!("cutscene `{clip_id}` not found in video.od3vid"))?;
    let idx =
        ((meta.frame_count.saturating_sub(1) as f32) * frame_frac.clamp(0.0, 1.0)).round() as usize;
    let jpg = vp.read_frame(clip_id, idx).map_err(|e| e.to_string())?;
    let mut rgba = Vec::new();
    let (vw, vh) = decode_jpeg_rgba(&jpg, &mut rgba)?;
    let tex = gpu.create_texture(&TextureDesc {
        width: vw,
        height: vh,
        format: TextureFormat::Rgba8,
        sampler: SamplerDesc::linear_clamp(),
        mips: &[TextureMip {
            width: vw,
            height: vh,
            data: &rgba,
        }],
        generate_mipmaps: false,
        label: "opend3_video_shot",
    })?;
    renderer.hud.set_custom_tex(Some(tex));
    draw_cutscene_hud(
        renderer,
        meta.title.as_str(),
        vw,
        vh,
        sw,
        sh,
        idx,
        meta.frame_count,
    );
    renderer.compose_hud_only(gpu, target, sw, sh, [0.0, 0.0, 0.0, 1.0]);
    renderer.hud.set_custom_tex(None);
    gpu.destroy_texture(tex);
    Ok(())
}

/// Play an interactive full-screen letterboxed cutscene from `video.od3vid`, synchronized to
/// wall clock + Ogg Vorbis audio. Returns `Ok(true)` if the user requested window close (`Quit`).
#[allow(clippy::too_many_arguments)]
pub fn play_cutscene_interactive(
    vp: &VideoPack,
    clip_id: &str,
    win: &mut SdlWindow,
    gpu: &mut GfxDevice,
    renderer: &mut Renderer,
    audio: &mut GameAudio,
    win_w: &mut u32,
    win_h: &mut u32,
) -> Result<bool, String> {
    let Some(meta) = vp.clip(clip_id).cloned() else {
        return Ok(false);
    };
    if meta.frame_count == 0 {
        return Ok(false);
    }
    let vw = u32::from(meta.width);
    let vh = u32::from(meta.height);
    let mut rgba = vec![0u8; (vw * vh * 4) as usize];
    if let Ok(first_jpg) = vp.read_frame(clip_id, 0) {
        let _ = decode_jpeg_rgba(&first_jpg, &mut rgba);
    }
    let tex = gpu.create_texture(&TextureDesc {
        width: vw,
        height: vh,
        format: TextureFormat::Rgba8,
        sampler: SamplerDesc::linear_clamp(),
        mips: &[TextureMip {
            width: vw,
            height: vh,
            data: &rgba,
        }],
        generate_mipmaps: false,
        label: "opend3_video_frame",
    })?;
    renderer.hud.set_custom_tex(Some(tex));

    if let Ok(aud) = vp.read_audio(clip_id) {
        audio.play_cutscene_ogg(&aud);
    }

    let mut input = InputHost::new();
    let fps = meta.fps();
    let start = Instant::now();
    let mut last_frame_uploaded: usize = 0;
    let mut needs_redraw = true;
    let mut frames_drawn: u32 = 0;
    let mut quit_requested = false;
    let mut prev_skip_btns = true; // ignore any held button on entry
    eprintln!(
        "[video] playing `{}` ({}x{} @ {:.1}fps, {} frames)",
        clip_id, vw, vh, fps, meta.frame_count
    );

    'vid: loop {
        while let Some(ev) = win.poll_event() {
            match ev {
                SdlEvent::Quit => {
                    quit_requested = true;
                    break 'vid;
                }
                SdlEvent::WindowResized(w, h) => {
                    if w > 0 && h > 0 {
                        *win_w = w as u32;
                        *win_h = h as u32;
                        gpu.resize(*win_w, *win_h);
                        needs_redraw = true;
                    }
                }
                SdlEvent::KeyDown {
                    scancode,
                    repeat: false,
                } => {
                    if matches!(scancode, SCANCODE_ESCAPE | SCANCODE_SPACE | SCANCODE_RETURN) {
                        break 'vid;
                    }
                }
                _ => {}
            }
        }
        let elapsed = start.elapsed().as_secs_f64();
        let inp = input.read(win, elapsed);
        let skip_down = inp.mapped.down(Button::B)
            || inp.mapped.down(Button::Start)
            || inp.mapped.down(Button::A)
            || inp.mapped.down(Button::Select);
        let skip_press = inp.presses[Button::B as usize]
            || inp.presses[Button::Start as usize]
            || inp.presses[Button::A as usize]
            || inp.presses[Button::Select as usize];
        if ((skip_down && !prev_skip_btns) || skip_press) && elapsed > 0.25 {
            break 'vid;
        }
        prev_skip_btns = skip_down;

        let target_idx = (elapsed * fps).floor() as usize;
        if target_idx >= meta.frame_count as usize {
            break 'vid;
        }
        if target_idx != last_frame_uploaded {
            if let Ok(jpg) = vp.read_frame(clip_id, target_idx) {
                if let Ok((dw, dh)) = decode_jpeg_rgba(&jpg, &mut rgba) {
                    if dw == vw && dh == vh {
                        gpu.update_texture_region(tex, 0, 0, vw, vh, &rgba);
                        last_frame_uploaded = target_idx;
                        needs_redraw = true;
                    }
                }
            }
        }
        audio.pump(win);
        if needs_redraw {
            draw_cutscene_hud(
                renderer,
                &meta.title,
                vw,
                vh,
                *win_w,
                *win_h,
                last_frame_uploaded,
                meta.frame_count,
            );
            renderer.compose_hud_only(gpu, None, *win_w, *win_h, [0.0, 0.0, 0.0, 1.0]);
            gpu.commit();
            win.swap();
            needs_redraw = false;
            frames_drawn += 1;
        }
        std::thread::sleep(Duration::from_millis(16));
    }

    eprintln!(
        "[video] finished `{}` after {:.1}s ({} frames drawn)",
        clip_id,
        start.elapsed().as_secs_f32(),
        frames_drawn
    );
    audio.stop_cutscene_audio();
    renderer.hud.set_custom_tex(None);
    gpu.destroy_texture(tex);
    Ok(quit_requested)
}

#[allow(clippy::too_many_arguments)]
fn draw_cutscene_hud(
    renderer: &mut Renderer,
    title: &str,
    vw: u32,
    vh: u32,
    sw: u32,
    sh: u32,
    frame_idx: usize,
    frame_count: u32,
) {
    let hud = &mut renderer.hud;
    hud.begin();
    let swf = sw as f32;
    let shf = sh as f32;
    let scale: f32 = if sh <= 480 { 0.90 } else { 1.15 };

    // Aspect-preserving letterbox rect
    let src_ar = (vw as f32) / (vh.max(1) as f32);
    let dst_ar = swf / shf.max(1.0);
    let (dw, dh) = if src_ar > dst_ar {
        (swf, swf / src_ar)
    } else {
        (shf * src_ar, shf)
    };
    let dx = (swf - dw) * 0.5;
    let dy = (shf - dh) * 0.5;
    hud.draw_custom(dx, dy, dw, dh, [255, 255, 255, 255]);

    // Subtle cinema bar title (top-left) + skip hint (bottom-right) + thin playback progress bar
    let sc = scale * 0.72;
    if !title.is_empty() {
        hud.text(14.0 * scale, 10.0 * scale, sc, title, [212, 188, 134, 195]);
    }
    let hint = "按 B / Start / Esc 跳过";
    let hw = hud.measure_text(hint, sc);
    let hx = swf - hw - 16.0 * scale;
    let hy = shf - 24.0 * scale;
    hud.rect(
        hx - 8.0,
        hy - 3.0,
        hw + 16.0,
        hud.text_height(sc) + 6.0,
        [8, 8, 10, 165],
    );
    hud.rect_outline(
        hx - 8.0,
        hy - 3.0,
        hw + 16.0,
        hud.text_height(sc) + 6.0,
        1.0,
        [178, 148, 86, 170],
    );
    hud.text(hx, hy, sc, hint, [242, 232, 206, 235]);

    let frac = (frame_idx as f32 / frame_count.max(1) as f32).clamp(0.0, 1.0);
    hud.rect(0.0, shf - 3.0, swf, 3.0, [24, 20, 22, 180]);
    hud.rect(0.0, shf - 3.0, swf * frac, 3.0, [206, 158, 68, 220]);
}
