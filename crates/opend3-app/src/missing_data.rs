//! Friendly handheld on-screen guide rendered when `opend3` is launched without local game data.
//!
//! Because OpenD3 is a 100% clean-room open-source engine with zero bundled Blizzard assets,
//! users installing the standalone engine `.gzl` on a handheld see clear Chinese setup steps
//! instead of exiting silently to a log file.

use std::time::{Duration, Instant};

use game_kit_gfx::GfxDevice;
use game_kit_host::input::{Button, InputHost};
use game_kit_host::sdl::{SdlEvent, WindowConfig};
use opend3_render::Renderer;

use crate::ui::draw_wrapped_text;
use crate::Opts;

pub fn show_missing_data_screen(checked_path: &str, opts: &Opts) -> Result<(), String> {
    let hidden = opts.screenshot.is_some();
    let mut cfg = WindowConfig::new(
        "OpenD3 — 未检测到游戏素材",
        opts.width as i32,
        opts.height as i32,
    );
    cfg.hidden = hidden;
    let (win, mut gpu) = GfxDevice::create_window_and_device(&cfg, opts.backend)?;
    let mut renderer = Renderer::new(&mut gpu)?;

    if let Some(out_ppm) = &opts.screenshot {
        let crt = renderer.ensure_compose_rt(&mut gpu, opts.width, opts.height)?;
        draw_missing_data_hud(&mut renderer, checked_path, opts.width, opts.height);
        renderer.compose_hud_only(
            &mut gpu,
            Some(crt),
            opts.width,
            opts.height,
            [0.04, 0.03, 0.04, 1.0],
        );
        renderer.save_screenshot(&mut gpu, crt, opts.width, opts.height, out_ppm)?;
        gpu.commit();
        println!(
            "Saved {out_ppm} ({}x{}) | missing-data handheld screen",
            opts.width, opts.height
        );
        renderer.destroy(&mut gpu);
        drop(gpu);
        drop(win);
        return Ok(());
    }

    let mut input = InputHost::new();
    let mut win_w = opts.width;
    let mut win_h = opts.height;
    let start = Instant::now();
    let mut prev_any = true;

    'wait_exit: loop {
        while let Some(ev) = win.poll_event() {
            match ev {
                SdlEvent::Quit => break 'wait_exit,
                SdlEvent::WindowResized(w, h) => {
                    if w > 0 && h > 0 {
                        win_w = w as u32;
                        win_h = h as u32;
                        gpu.resize(win_w, win_h);
                    }
                }
                SdlEvent::KeyDown { repeat: false, .. } if start.elapsed().as_secs_f64() > 0.25 => {
                    break 'wait_exit;
                }
                _ => {}
            }
        }
        let elapsed = start.elapsed().as_secs_f64();
        let inp = input.read(&win, elapsed);
        let any_btn = inp.mapped.down(Button::A)
            || inp.mapped.down(Button::B)
            || inp.mapped.down(Button::X)
            || inp.mapped.down(Button::Y)
            || inp.mapped.down(Button::Start)
            || inp.mapped.down(Button::Select);
        if any_btn && !prev_any && elapsed > 0.35 {
            break 'wait_exit;
        }
        prev_any = any_btn;

        draw_missing_data_hud(&mut renderer, checked_path, win_w, win_h);
        renderer.compose_hud_only(&mut gpu, None, win_w, win_h, [0.04, 0.03, 0.04, 1.0]);
        gpu.commit();
        win.swap();
        std::thread::sleep(Duration::from_millis(16));
    }

    renderer.destroy(&mut gpu);
    drop(gpu);
    drop(win);
    Ok(())
}

fn draw_missing_data_hud(renderer: &mut Renderer, checked_path: &str, sw: u32, sh: u32) {
    let hud = &mut renderer.hud;
    hud.begin();
    let swf = sw as f32;
    let shf = sh as f32;
    let scale: f32 = if sh <= 480 { 0.95 } else { 1.25 };

    // Dark cathedral-toned backdrop with subtle crimson header accent
    hud.rect(0.0, 0.0, swf, shf, [14, 10, 12, 255]);
    hud.rect(0.0, 0.0, swf, 4.0 * scale, [172, 34, 34, 245]);

    let pw = (swf * 0.88).min(640.0 * scale);
    let ph = (shf * 0.82).min(410.0 * scale);
    let px = (swf - pw) * 0.5;
    let py = (shf - ph) * 0.5;
    hud.panel(px, py, pw, ph, "OPEND3 · 未检测到游戏素材", scale);

    let sc = scale * 0.78;
    let mut y = py + 38.0 * scale;
    let x = px + 18.0 * scale;
    let content_w = pw - 36.0 * scale;

    draw_wrapped_text(
        hud,
        x,
        y,
        content_w,
        sc * 0.95,
        "OpenD3 是 100% 净室开源引擎，不包含任何暴雪受版权保护的游戏素材。",
        [244, 212, 124, 255],
    );
    y += 38.0 * scale;

    hud.text(
        x,
        y,
        sc * 0.92,
        "1. 在电脑上从您正版购买的《暗黑破坏神 III》打包：",
        [236, 228, 210, 255],
    );
    y += 20.0 * scale;
    let cmd_box_h = 34.0 * scale;
    hud.rect(x, y, content_w, cmd_box_h, [22, 18, 22, 240]);
    hud.rect_outline(x, y, content_w, cmd_box_h, 1.0, [118, 92, 54, 210]);
    draw_wrapped_text(
        hud,
        x + 8.0 * scale,
        y + 5.0 * scale,
        content_w - 16.0 * scale,
        sc * 0.74,
        "opend3 pack --data <游戏目录> --out <输出目录> --profile rk3326 --with-videos",
        [142, 218, 252, 255],
    );
    y += cmd_box_h + 14.0 * scale;

    hud.text(
        x,
        y,
        sc * 0.92,
        "2. 将生成的 .opend3/ 目录复制到掌机以下任意路径后重启：",
        [236, 228, 210, 255],
    );
    y += 22.0 * scale;
    for path_hint in [
        "•  /data/opend3-data/.opend3/",
        "•  /media/tf1/opend3-data/.opend3/",
        "•  当前应用目录下的 Data/.opend3/",
    ] {
        hud.text(
            x + 8.0 * scale,
            y,
            sc * 0.84,
            path_hint,
            [162, 232, 174, 255],
        );
        y += 18.0 * scale;
    }

    y += 8.0 * scale;
    let shown = if checked_path.is_empty() {
        "(未设置 --data)"
    } else {
        checked_path
    };
    draw_wrapped_text(
        hud,
        x,
        y,
        content_w,
        sc * 0.74,
        &format!("已检测路径：{shown}"),
        [176, 168, 154, 225],
    );

    // Bottom exit CTA
    let foot = "按任意键 / A / B / Start / Esc 退出";
    let fw = hud.measure_text(foot, sc * 0.90);
    let fh = hud.text_height(sc * 0.90);
    let bx = (swf - fw - 28.0 * scale) * 0.5;
    let by = py + ph - 36.0 * scale;
    hud.rect(
        bx,
        by,
        fw + 28.0 * scale,
        fh + 10.0 * scale,
        [76, 22, 20, 235],
    );
    hud.rect_outline(
        bx,
        by,
        fw + 28.0 * scale,
        fh + 10.0 * scale,
        1.4,
        [224, 182, 90, 245],
    );
    hud.text(
        bx + 14.0 * scale,
        by + 5.0 * scale,
        sc * 0.90,
        foot,
        [252, 242, 216, 255],
    );
}
