//! Offline 2DUI Console/Switch sprite atlas packer.
//!
//! Reads official `2DUI_*` textures from the user's unencrypted CASC dataset (including the
//! Console/Switch round skill icon atlases `2DUI_Skills_*_Round`, class resource globes,
//! hero portraits, buff icons, console equipment icons, and massacre streak FX), crops only
//! the needed `TexFrame` sub-rectangles at crisp resolution, and shelf-packs them into a
//! single `1024×1024` RGBA8 atlas (`ui/atlas`) so the handheld HUD renders all icons in a
//! single texture bind.

use std::collections::HashMap;

use game_kit_pack::dds::DecodedTexture;
use opend3_formats::casc::CascArchive;
use opend3_formats::texture::{decode_texture_sno, TexFrame, TextureHeader};

use crate::catalog::{PackedSkillEntry, PackedUiSprite};

pub const UI_ATLAS_KEY: &str = "ui/atlas";
pub const UI_MENU_ATLAS_KEY: &str = "ui/menu_atlas";
pub const FX_ATLAS_KEY: &str = "fx/atlas";
pub const UI_ATLAS_DIM: u32 = 1024;
pub const UI_MENU_ATLAS_W: u32 = 1024;
pub const UI_MENU_ATLAS_H: u32 = 2048;
pub const FX_ATLAS_DIM: u32 = 512;
const PAD: u32 = 2;

struct ShelfPacker {
    w: u32,
    h: u32,
    rgba: Vec<u8>,
    cur_x: u32,
    cur_y: u32,
    row_h: u32,
}

impl ShelfPacker {
    fn new(w: u32, h: u32) -> Self {
        Self {
            w,
            h,
            rgba: vec![0u8; (w as usize) * (h as usize) * 4],
            cur_x: PAD,
            cur_y: PAD,
            row_h: 0,
        }
    }

    fn alloc(&mut self, sw: u32, sh: u32) -> Option<(u32, u32)> {
        if sw == 0 || sh == 0 || sw + PAD * 2 > self.w || sh + PAD * 2 > self.h {
            return None;
        }
        if self.cur_x + sw + PAD > self.w {
            self.cur_x = PAD;
            self.cur_y += self.row_h + PAD;
            self.row_h = 0;
        }
        if self.cur_y + sh + PAD > self.h {
            return None;
        }
        let pos = (self.cur_x, self.cur_y);
        self.cur_x += sw + PAD;
        self.row_h = self.row_h.max(sh);
        Some(pos)
    }

    /// Blit a cropped & bilinear-resampled sprite into the atlas, returning normalized UVs.
    #[allow(clippy::too_many_arguments)]
    fn blit_crop(
        &mut self,
        src: &DecodedTexture,
        u0: f32,
        v0: f32,
        u1: f32,
        v1: f32,
        dst_w: u32,
        dst_h: u32,
        circle_mask: bool,
    ) -> Option<[f32; 4]> {
        let (ox, oy) = self.alloc(dst_w, dst_h)?;
        let sw = src.width.max(1) as f32;
        let sh = src.height.max(1) as f32;
        let sx0 = (u0.clamp(0.0, 1.0) * sw).clamp(0.0, sw - 1.0);
        let sy0 = (v0.clamp(0.0, 1.0) * sh).clamp(0.0, sh - 1.0);
        let sx1 = (u1.clamp(0.0, 1.0) * sw).clamp(sx0 + 1.0, sw);
        let sy1 = (v1.clamp(0.0, 1.0) * sh).clamp(sy0 + 1.0, sh);
        let cw = (sx1 - sx0).max(1.0);
        let ch = (sy1 - sy0).max(1.0);

        for dy in 0..dst_h {
            let fy = (dy as f32 + 0.5) / dst_h as f32;
            let sy = sy0 + fy * ch - 0.5;
            for dx in 0..dst_w {
                let fx = (dx as f32 + 0.5) / dst_w as f32;
                let sx = sx0 + fx * cw - 0.5;
                let mut px = sample_bilinear(src, sx, sy);
                if circle_mask {
                    let rx = fx - 0.5;
                    let ry = fy - 0.5;
                    let r = (rx * rx + ry * ry).sqrt();
                    let mask = ((0.49 - r) / 0.035).clamp(0.0, 1.0);
                    px[3] = ((px[3] as f32) * mask).round() as u8;
                }
                let di = (((oy + dy) * self.w + (ox + dx)) as usize) * 4;
                self.rgba[di..di + 4].copy_from_slice(&px);
            }
        }
        // Inset by 0.5 texel so linear filtering never bleeds neighboring icons.
        let inv_w = 1.0 / self.w as f32;
        let inv_h = 1.0 / self.h as f32;
        Some([
            (ox as f32 + 0.5) * inv_w,
            (oy as f32 + 0.5) * inv_h,
            ((ox + dst_w) as f32 - 0.5) * inv_w,
            ((oy + dst_h) as f32 - 0.5) * inv_h,
        ])
    }

    fn finish(self) -> DecodedTexture {
        DecodedTexture {
            width: self.w,
            height: self.h,
            rgba: self.rgba,
            has_alpha: true,
        }
    }
}

fn sample_bilinear(src: &DecodedTexture, x: f32, y: f32) -> [u8; 4] {
    let w = src.width as i32;
    let h = src.height as i32;
    let x0 = (x.floor() as i32).clamp(0, w - 1);
    let y0 = (y.floor() as i32).clamp(0, h - 1);
    let x1 = (x0 + 1).clamp(0, w - 1);
    let y1 = (y0 + 1).clamp(0, h - 1);
    let tx = (x - x.floor()).clamp(0.0, 1.0);
    let ty = (y - y.floor()).clamp(0.0, 1.0);
    let p = |px: i32, py: i32| -> [f32; 4] {
        let i = ((py * w + px) as usize) * 4;
        [
            src.rgba[i] as f32,
            src.rgba[i + 1] as f32,
            src.rgba[i + 2] as f32,
            src.rgba[i + 3] as f32,
        ]
    };
    let c00 = p(x0, y0);
    let c10 = p(x1, y0);
    let c01 = p(x0, y1);
    let c11 = p(x1, y1);
    let mut out = [0u8; 4];
    for ch in 0..4 {
        let top = c00[ch] + (c10[ch] - c00[ch]) * tx;
        let bot = c01[ch] + (c11[ch] - c01[ch]) * tx;
        out[ch] = (top + (bot - top) * ty).round().clamp(0.0, 255.0) as u8;
    }
    out
}

fn load_ui_tex(arc: &CascArchive, sno_id: i32) -> Option<(DecodedTexture, Vec<TexFrame>)> {
    let raw = arc.read_sno(sno_id).ok()?;
    let hdr = TextureHeader::parse(&raw).ok()?;
    let dec = decode_texture_sno(&raw, 0).ok()?;
    Some((dec, hdr.frames))
}

fn norm_key(s: &str) -> String {
    let mut low = s.to_ascii_lowercase();
    for suf in ["_round_x1", "_round", "_x1", "_p6"] {
        if let Some(stripped) = low.strip_suffix(suf) {
            low = stripped.to_string();
        }
    }
    for pre in ["x1_", "p6_", "p4_", "p2_"] {
        if let Some(stripped) = low.strip_prefix(pre) {
            low = stripped.to_string();
        }
    }
    low = low.replace("necro_", "necromancer_");
    low.chars().filter(|c| c.is_ascii_alphanumeric()).collect()
}

pub struct BuiltUiAtlas {
    pub texture: DecodedTexture,
    pub sprites: Vec<PackedUiSprite>,
    pub unique_frames: usize,
    pub matched_skills: usize,
}

/// Build the single `1024×1024` Console/Switch 2DUI atlas and sprite UV catalog from CASC.
pub fn build_ui_atlas(
    arc: &CascArchive,
    skill_catalog: &[PackedSkillEntry],
) -> Option<BuiltUiAtlas> {
    let mut packer = ShelfPacker::new(UI_ATLAS_DIM, UI_ATLAS_DIM);
    let mut sprites: Vec<PackedUiSprite> = Vec::new();
    let mut unique_frames = 0usize;

    // 1. High-priority HUD sprites FIRST so shelf packing never drops globes, banners, portraits,
    //    buffs, or console equipment/potion icons before skill sheets fill the remaining space.
    let globes: &[(&str, i32)] = &[
        ("globe:barbarian", 225849),
        ("globe:demonhunter", 225853),
        ("globe:wizard", 223567),
        ("globe:witchdoctor", 225869),
        ("globe:monk", 225851),
        ("globe:crusader", 359168),
        ("globe:necromancer", 477059),
        ("globe:health", 453729),
    ];
    for &(key, sno) in globes {
        let Some((dec, frames)) = load_ui_tex(arc, sno)
            .or_else(|| (sno == 477059).then(|| load_ui_tex(arc, 476787)).flatten())
        else {
            continue;
        };
        let (u0, v0, u1, v1) = frames
            .get(frames.len() / 3)
            .or_else(|| frames.first())
            .map_or((0.0, 0.0, 1.0, 1.0), |f| (f.u0, f.v0, f.u1, f.v1));
        if let Some(uv) = packer.blit_crop(&dec, u0, v0, u1, v1, 72, 72, true) {
            unique_frames += 1;
            sprites.push(PackedUiSprite {
                key: key.to_string(),
                u0: uv[0],
                v0: uv[1],
                u1: uv[2],
                v1: uv[3],
            });
        }
    }
    if let Some((dec, _)) = load_ui_tex(arc, 308861) {
        if let Some(uv) = packer.blit_crop(&dec, 0.0, 0.0, 1.0, 0.5, 64, 64, true) {
            unique_frames += 1;
            sprites.push(PackedUiSprite {
                key: "fx:cast_sweep".into(),
                u0: uv[0],
                v0: uv[1],
                u1: uv[2],
                v1: uv[3],
            });
        }
    }

    // 2. Switch massacre / kill-streak red & gold glow banners (`2DUIConsoleTextFX` #270049)
    if let Some((dec, frames)) = load_ui_tex(arc, 270049) {
        for &(key, fname) in &[
            ("fx:streak_red", "console_textfx_glow1"),
            ("fx:streak_gold", "console_textfx_glow5"),
        ] {
            if let Some(fr) = frames.iter().find(|f| f.name.to_ascii_lowercase() == fname) {
                if let Some(uv) = packer.blit_crop(&dec, fr.u0, fr.v0, fr.u1, fr.v1, 224, 52, false)
                {
                    unique_frames += 1;
                    sprites.push(PackedUiSprite {
                        key: key.to_string(),
                        u0: uv[0],
                        v0: uv[1],
                        u1: uv[2],
                        v1: uv[3],
                    });
                }
            }
        }
    }

    // 3. Hero portraits (`2DUIPortraits` #37056 + `2DUIPortraits_p6` #476461 for Necromancer)
    let mut got_necro_portrait = false;
    if let Some((dec, frames)) = load_ui_tex(arc, 37056) {
        let wants: &[(&str, &str)] = &[
            ("portrait:barbarian", "portrait_barbarian_male"),
            ("portrait:demonhunter", "portrait_demonhunter_female"),
            ("portrait:wizard", "portrait_wizard_female"),
            ("portrait:witchdoctor", "portrait_witchdoctor_male"),
            ("portrait:monk", "portrait_monk_male"),
            ("portrait:crusader", "portrait_crusader_male"),
            ("portrait:necromancer", "portrait_necromancer"),
        ];
        for &(key, pat) in wants {
            if let Some(fr) = frames
                .iter()
                .find(|f| f.name.to_ascii_lowercase().contains(pat))
            {
                if let Some(uv) = packer.blit_crop(&dec, fr.u0, fr.v0, fr.u1, fr.v1, 56, 56, true) {
                    unique_frames += 1;
                    if key == "portrait:necromancer" {
                        got_necro_portrait = true;
                    }
                    sprites.push(PackedUiSprite {
                        key: key.to_string(),
                        u0: uv[0],
                        v0: uv[1],
                        u1: uv[2],
                        v1: uv[3],
                    });
                }
            }
        }
    }
    if !got_necro_portrait {
        if let Some((dec, frames)) = load_ui_tex(arc, 476461) {
            let picked = frames
                .iter()
                .find(|f| {
                    let l = f.name.to_ascii_lowercase();
                    l.contains("necro") && l.contains("male") && !l.contains("female")
                })
                .or_else(|| {
                    frames
                        .iter()
                        .find(|f| f.name.to_ascii_lowercase().contains("necro"))
                })
                .or_else(|| frames.first());
            if let Some(fr) = picked {
                if let Some(uv) = packer.blit_crop(&dec, fr.u0, fr.v0, fr.u1, fr.v1, 56, 56, true) {
                    unique_frames += 1;
                    sprites.push(PackedUiSprite {
                        key: "portrait:necromancer".to_string(),
                        u0: uv[0],
                        v0: uv[1],
                        u1: uv[2],
                        v1: uv[3],
                    });
                }
            }
        }
    }

    // 4. Buff & Shrine icons (`2DUIBuffIcons` #37023)
    if let Some((dec, frames)) = load_ui_tex(arc, 37023) {
        let pick_frame = |pats: &[&str], idx_fallback: usize| -> Option<&TexFrame> {
            for pat in pats {
                if let Some(fr) = frames
                    .iter()
                    .find(|f| f.name.to_ascii_lowercase().contains(pat))
                {
                    return Some(fr);
                }
            }
            frames.get(idx_fallback)
        };
        let buff_specs: &[(&str, &[&str], usize)] = &[
            ("buff:frame", &["buffframe"], 0),
            ("buff:blessed", &["shrine_blessed", "blessed", "armor"], 18),
            ("buff:frenzied", &["shrine_frenz", "frenz", "haste"], 20),
            (
                "buff:enlightened",
                &["shrine_enlight", "enlight", "xp", "experience"],
                22,
            ),
            (
                "buff:fortune",
                &["shrine_fortune", "fortune", "magicfind", "gold"],
                24,
            ),
            ("buff:healing", &["heal", "regen", "health"], 26),
            ("buff:hero", &["shrine_empow", "empower", "power"], 28),
            ("buff:shield", &["shield", "absorb", "protect"], 30),
        ];
        for &(key, pats, fb) in buff_specs {
            if let Some(fr) = pick_frame(pats, fb) {
                if let Some(uv) = packer.blit_crop(&dec, fr.u0, fr.v0, fr.u1, fr.v1, 36, 36, false)
                {
                    unique_frames += 1;
                    sprites.push(PackedUiSprite {
                        key: key.to_string(),
                        u0: uv[0],
                        v0: uv[1],
                        u1: uv[2],
                        v1: uv[3],
                    });
                }
            }
        }
    }

    // 5. Console equipment slot & potion icons (`2DUIConsoleIcons` #365055)
    if let Some((dec, frames)) = load_ui_tex(arc, 365055) {
        let find_ci = |pats: &[&str], fb: usize| -> Option<&TexFrame> {
            for pat in pats {
                if let Some(fr) = frames.iter().find(|f| {
                    let l = f.name.to_ascii_lowercase();
                    l.contains(pat) && !l.contains("selected")
                }) {
                    return Some(fr);
                }
            }
            frames.get(fb)
        };
        // EquipSlot order: 0=Weapon, 1=Offhand, 2=Helm, 3=Chest, 4=Shoulders,
        //                  5=Gloves, 6=Boots, 7=Amulet, 8=Ring1, 9=Ring2
        let slot_specs: &[(&str, &[&str], usize)] = &[
            ("slot:0", &["weaponslot_sword", "sword", "axe"], 4),
            (
                "slot:1",
                &["shield", "offhand", "mojo", "orb", "quiver"],
                20,
            ),
            ("slot:2", &["helm", "head"], 24),
            ("slot:3", &["chest", "torso", "armor"], 28),
            ("slot:4", &["shoulder", "pauldron"], 32),
            ("slot:5", &["glove", "hand", "bracer"], 36),
            ("slot:6", &["boot", "feet", "legs"], 40),
            ("slot:7", &["amulet", "neck"], 44),
            ("slot:8", &["ring"], 48),
            ("slot:9", &["ring"], 48),
            ("icon:potion", &["potion", "health"], 52),
            ("icon:gold", &["gold", "coin", "bag"], 56),
        ];
        let mut cached_frames = HashMap::<String, [f32; 4]>::new();
        for &(key, pats, fb) in slot_specs {
            if let Some(fr) = find_ci(pats, fb) {
                let uv = if let Some(&u) = cached_frames.get(&fr.name) {
                    u
                } else if let Some(u) =
                    packer.blit_crop(&dec, fr.u0, fr.v0, fr.u1, fr.v1, 40, 40, false)
                {
                    unique_frames += 1;
                    cached_frames.insert(fr.name.clone(), u);
                    u
                } else {
                    continue;
                };
                sprites.push(PackedUiSprite {
                    key: key.to_string(),
                    u0: uv[0],
                    v0: uv[1],
                    u1: uv[2],
                    v1: uv[3],
                });
            }
        }
    }

    // 6. Console/Switch round skill atlases (all 7 classes + X1 + General) at 44×44 (~350 slots)
    let round_atlases: &[(&str, i32)] = &[
        ("barbarian", 237365),   // 2DUI_Skills_Barbarian_Round
        ("demonhunter", 260989), // 2DUI_Skills_DemonHunter_Round
        ("wizard", 243103),      // 2DUI_Skills_Wizard_Round
        ("witchdoctor", 242216), // 2DUI_Skills_Witchdoctor_Round
        ("monk", 242201),        // 2DUI_Skills_Monk_Round
        ("crusader", 355154),    // 2DUI_Skills_Crusader_Round_X1
        ("necromancer", 476187), // 2DUI_Skills_Necromancer_Round
        ("x1", 357207),          // 2DUI_Skills_Round_X1
        ("general", 243113),     // 2DUI_Skills_All_General_Round
    ];
    let mut norm_to_uv: HashMap<String, [f32; 4]> = HashMap::new();
    let mut class_fallback_uv: HashMap<String, Vec<(String, [f32; 4])>> = HashMap::new();
    let mut general_uvs: HashMap<String, [f32; 4]> = HashMap::new();

    for &(cls_tag, sno) in round_atlases {
        let Some((dec, frames)) = load_ui_tex(arc, sno) else {
            continue;
        };
        for fr in &frames {
            let fl = fr.name.to_ascii_lowercase();
            if fl.contains("_bw") || fl.contains("disabled") || fl.contains("inactive") {
                continue;
            }
            let Some(uv) = packer.blit_crop(&dec, fr.u0, fr.v0, fr.u1, fr.v1, 44, 44, false) else {
                continue;
            };
            unique_frames += 1;
            let nk = norm_key(&fr.name);
            norm_to_uv.insert(nk.clone(), uv);
            if cls_tag == "general" {
                general_uvs.insert(fl, uv);
            } else {
                let bucket = if cls_tag == "x1" {
                    if fl.starts_with("barb") {
                        "barbarian"
                    } else if fl.starts_with("demon") {
                        "demonhunter"
                    } else if fl.starts_with("wiz") {
                        "wizard"
                    } else if fl.starts_with("witch") {
                        "witchdoctor"
                    } else if fl.starts_with("monk") {
                        "monk"
                    } else if fl.starts_with("cru") {
                        "crusader"
                    } else {
                        "necromancer"
                    }
                } else {
                    cls_tag
                };
                class_fallback_uv
                    .entry(bucket.to_string())
                    .or_default()
                    .push((nk, uv));
            }
        }
    }

    // Bind every active & passive skill Power SNO to its best matching round icon UV.
    let mut matched_skills = 0usize;
    let mut seen_skill_snos = HashMap::<i32, [f32; 4]>::new();
    for sk in skill_catalog {
        if seen_skill_snos.contains_key(&sk.power_sno) {
            continue;
        }
        let toc_name = arc.sno_name(sk.power_sno).unwrap_or(&sk.internal_name);
        let cls_key = sk.hero_id.to_ascii_lowercase();
        let cand_keys = [
            norm_key(toc_name),
            norm_key(&sk.internal_name),
            norm_key(&format!("{cls_key}_{}", sk.internal_name)),
            norm_key(&format!("{cls_key}_{toc_name}")),
        ];

        let mut found = cand_keys.iter().find_map(|k| norm_to_uv.get(k).copied());
        if found.is_none() {
            if let Some(list) = class_fallback_uv.get(&cls_key) {
                let target = &cand_keys[0];
                let short_t = target.strip_prefix(&cls_key).unwrap_or(target);
                if short_t.len() >= 4 {
                    found = list
                        .iter()
                        .find(|(fk, _)| {
                            let short_f = fk.strip_prefix(&cls_key).unwrap_or(fk);
                            short_f.contains(short_t) || short_t.contains(short_f)
                        })
                        .map(|(_, uv)| *uv);
                }
                if found.is_none() && !list.is_empty() {
                    let idx = (sk.power_sno.unsigned_abs() as usize) % list.len();
                    found = Some(list[idx].1);
                }
            }
        }
        if found.is_none() {
            found = general_uvs
                .get("general_attack_melee_round")
                .or_else(|| general_uvs.values().next())
                .copied();
        }
        if let Some(uv) = found {
            if cand_keys.iter().any(|k| norm_to_uv.contains_key(k)) {
                matched_skills += 1;
            }
            seen_skill_snos.insert(sk.power_sno, uv);
            sprites.push(PackedUiSprite {
                key: format!("skill:{}", sk.power_sno),
                u0: uv[0],
                v0: uv[1],
                u1: uv[2],
                v1: uv[3],
            });
        }
    }

    if sprites.is_empty() {
        return None;
    }

    Some(BuiltUiAtlas {
        texture: packer.finish(),
        sprites,
        unique_frames,
        matched_skills,
    })
}

pub struct BuiltMenuAtlas {
    pub texture: DecodedTexture,
    pub sprites: Vec<PackedUiSprite>,
}

/// Find the tight UV bounding box of non-transparent pixels (`alpha > threshold`) inside `[u0,v0]..[u1,v1]`.
fn alpha_bbox_uv(
    src: &DecodedTexture,
    u0: f32,
    v0: f32,
    u1: f32,
    v1: f32,
    threshold: u8,
) -> [f32; 4] {
    let w = src.width.max(1);
    let h = src.height.max(1);
    let x0 = ((u0.clamp(0.0, 1.0) * w as f32).floor() as u32).min(w - 1);
    let y0 = ((v0.clamp(0.0, 1.0) * h as f32).floor() as u32).min(h - 1);
    let x1 = ((u1.clamp(0.0, 1.0) * w as f32).ceil() as u32).clamp(x0 + 1, w);
    let y1 = ((v1.clamp(0.0, 1.0) * h as f32).ceil() as u32).clamp(y0 + 1, h);
    let mut min_x = x1;
    let mut min_y = y1;
    let mut max_x = x0;
    let mut max_y = y0;
    for y in y0..y1 {
        let row = (y * w) as usize;
        for x in x0..x1 {
            let a = src.rgba[(row + x as usize) * 4 + 3];
            if a > threshold {
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x + 1);
                max_y = max_y.max(y + 1);
            }
        }
    }
    if min_x >= max_x || min_y >= max_y {
        return [u0, v0, u1, v1];
    }
    [
        min_x as f32 / w as f32,
        min_y as f32 / h as f32,
        max_x as f32 / w as f32,
        max_y as f32 / h as f32,
    ]
}

fn find_frame<'a>(frames: &'a [TexFrame], name: &str) -> Option<&'a TexFrame> {
    frames
        .iter()
        .find(|f| f.name.eq_ignore_ascii_case(name))
        .or_else(|| {
            let needle = name.to_ascii_lowercase();
            frames
                .iter()
                .find(|f| f.name.to_ascii_lowercase().contains(&needle))
        })
}

/// Build the dedicated `1024×2048` gothic menu, Switch HUD & modal UI atlas (`ui/menu_atlas`)
/// from official Blizzard CASC sheets: zhCN Diablo III logo, 7 sculpted class crests + energy
/// glows, embossed crimson gothic buttons, hero-select list bars, carved stone window corners,
/// console dividers/frames, Switch skill circles & rune gems, inventory slots & rarity backdrops,
/// tooltip filigree caps, waypoint stone tiles & markers, conversation base, and circular minimap rim.
pub fn build_menu_atlas(arc: &CascArchive) -> Option<BuiltMenuAtlas> {
    let mut packer = ShelfPacker::new(UI_MENU_ATLAS_W, UI_MENU_ATLAS_H);
    let mut sprites: Vec<PackedUiSprite> = Vec::new();
    let mut push_sp = |key: &str, uv: [f32; 4]| {
        sprites.push(PackedUiSprite {
            key: key.to_string(),
            u0: uv[0],
            v0: uv[1],
            u1: uv[2],
            v1: uv[3],
        });
    };

    // 1. Official Simplified Chinese Diablo III Reaper of Souls Logo (alpha-tight cropped)
    // Fallback to Eternal Collection / base zhCN logo if Reaper of Souls SNO is absent.
    for logo_sno in [329838, 480399, 229312] {
        if let Some((dec, frames)) = load_ui_tex(arc, logo_sno) {
            let (fu0, fv0, fu1, fv1) = frames
                .first()
                .map(|f| (f.u0, f.v0, f.u1, f.v1))
                .unwrap_or((0.0, 0.0, 1.0, 1.0));
            let tight = alpha_bbox_uv(&dec, fu0, fv0, fu1, fv1, 22);
            let aspect = ((tight[2] - tight[0]) * dec.width as f32)
                / (((tight[3] - tight[1]) * dec.height as f32).max(1.0));
            let dst_w = 380u32;
            let dst_h = ((dst_w as f32 / aspect.clamp(0.8, 3.0)).round() as u32).clamp(110, 240);
            if let Some(uv) = packer.blit_crop(
                &dec, tight[0], tight[1], tight[2], tight[3], dst_w, dst_h, false,
            ) {
                push_sp("menu:logo", uv);
                break;
            }
        }
    }

    // 2. All 7 official sculpted 3D class crests + class-colored horizontal energy glow
    //    (top 24% of each BattleNetHeroCreate_Details* card) + bottom gold flourish (bottom 6%).
    let mut packed_flourish = false;
    for (sno, entries) in [
        (
            220375,
            &[
                (
                    "menu:crest_barbarian",
                    "BattleNetHeroCreate_DetailsBarbarian",
                ),
                (
                    "menu:crest_demonhunter",
                    "BattleNetHeroCreate_DetailsDemonHunter",
                ),
                ("menu:crest_monk", "BattleNetHeroCreate_DetailsMonk"),
            ][..],
        ),
        (
            220376,
            &[
                (
                    "menu:crest_witchdoctor",
                    "BattleNetHeroCreate_DetailsWitchDoctor",
                ),
                ("menu:crest_wizard", "BattleNetHeroCreate_DetailsWizard"),
                ("menu:crest_crusader", "BattleNetHeroCreate_DetailsCrusader"),
            ][..],
        ),
        (
            472581,
            &[(
                "menu:crest_necromancer",
                "BattleNetHeroCreate_DetailsNecromancer",
            )][..],
        ),
    ] {
        if let Some((dec, frames)) = load_ui_tex(arc, sno) {
            for &(key, fname) in entries {
                if let Some(fr) = find_frame(&frames, fname) {
                    let v_span = fr.v1 - fr.v0;
                    let crest_v1 = fr.v0 + v_span * 0.235;
                    let tight = alpha_bbox_uv(&dec, fr.u0, fr.v0, fr.u1, crest_v1, 12);
                    if let Some(uv) = packer.blit_crop(
                        &dec, tight[0], tight[1], tight[2], tight[3], 212, 108, false,
                    ) {
                        push_sp(key, uv);
                    }
                    if !packed_flourish {
                        let fl_v0 = fr.v0 + v_span * 0.945;
                        let ft = alpha_bbox_uv(&dec, fr.u0, fl_v0, fr.u1, fr.v1, 10);
                        if let Some(uv) =
                            packer.blit_crop(&dec, ft[0], ft[1], ft[2], ft[3], 220, 24, false)
                        {
                            push_sp("menu:flourish", uv);
                            packed_flourish = true;
                        }
                    }
                }
            }
        }
    }

    // 3. Official embossed Diablo III gothic buttons & directional chevrons (2DUIButtons = 37024)
    if let Some((dec, frames)) = load_ui_tex(arc, 37024) {
        for (key, fname, dw, dh) in [
            ("menu:btn_red_norm", "D3_Btn_Basic_Normal", 256u32, 44u32),
            ("menu:btn_red_over", "D3_Btn_Basic_Mouseover", 256, 44),
            ("menu:btn_dark", "D3_Btn_Basic_Inactive", 256, 44),
            ("menu:btn_small", "MenuSmallFrame", 140, 30),
            ("menu:close_btn", "D3_CloseBtn_Framed_Normal", 36, 36),
            ("menu:arrow_l", "D3_Btn_ArrowLeft_Mouseover", 32, 58),
            ("menu:arrow_r", "D3_Btn_ArrowRight_Mouseover", 32, 58),
        ] {
            if let Some(fr) = find_frame(&frames, fname) {
                if let Some(uv) = packer.blit_crop(&dec, fr.u0, fr.v0, fr.u1, fr.v1, dw, dh, false)
                {
                    push_sp(key, uv);
                }
            }
        }
    }

    // 4. Hero select gothic list slots & crimson glow highlight (2DUI_Bnet_HeroSelect = 165606)
    if let Some((dec, frames)) = load_ui_tex(arc, 165606) {
        for (key, fname, dw, dh) in [
            (
                "menu:slot_base",
                "BattleNetHeroSelect_BaseSlot",
                244u32,
                58u32,
            ),
            ("menu:slot_glow", "BattleNetHeroSelect_BaseGlow", 244, 58),
            ("menu:act1_banner", "BattleNetHeroSelect_ActI", 210, 148),
        ] {
            if let Some(fr) = find_frame(&frames, fname) {
                if let Some(uv) = packer.blit_crop(&dec, fr.u0, fr.v0, fr.u1, fr.v1, dw, dh, false)
                {
                    push_sp(key, uv);
                }
            }
        }
    }

    // 5. Console Hero FrontEnd divider, bevelled slate frame & Diablo D badge (2DUIConsoleHeroFrontEnd = 272499)
    if let Some((dec, frames)) = load_ui_tex(arc, 272499) {
        for (key, fname, dw, dh) in [
            ("menu:divider", "Console_HeroCreate_Divider", 240u32, 22u32),
            (
                "menu:video_frame",
                "Console_HeroCreate_VideoFrame",
                224,
                126,
            ),
            (
                "menu:diablo_badge",
                "Console_HeroType_StandardSelected",
                56,
                56,
            ),
        ] {
            if let Some(fr) = find_frame(&frames, fname) {
                if let Some(uv) = packer.blit_crop(&dec, fr.u0, fr.v0, fr.u1, fr.v1, dw, dh, false)
                {
                    push_sp(key, uv);
                }
            }
        }
    }

    // 6. Hero Create ornate header glow & carved demon-head frame (2DUI_Bnet_HeroCreate = 142476)
    if let Some((dec, frames)) = load_ui_tex(arc, 142476) {
        for (key, fname, dw, dh) in [
            (
                "menu:header_glow",
                "BattleNetHeroCreate_Header",
                220u32,
                60u32,
            ),
            ("menu:demon_frame", "BnetHeroCreation_ErrorDialog", 260, 118),
        ] {
            if let Some(fr) = find_frame(&frames, fname) {
                if let Some(uv) = packer.blit_crop(&dec, fr.u0, fr.v0, fr.u1, fr.v1, dw, dh, false)
                {
                    push_sp(key, uv);
                }
            }
        }
    }

    // 7. Carved stone-iron Diablo III window corners with inner crimson filigree (2DUIWindowCorners = 37080)
    if let Some((dec, frames)) = load_ui_tex(arc, 37080) {
        for (key, fname) in [
            ("menu:corner_tl", "FrameCornerUpperLeft"),
            ("menu:corner_tr", "FrameCornerUpperRight"),
            ("menu:corner_bl", "FrameCornerLowerLeft"),
            ("menu:corner_br", "FrameCornerLowerRight"),
        ] {
            if let Some(fr) = find_frame(&frames, fname) {
                if let Some(uv) = packer.blit_crop(&dec, fr.u0, fr.v0, fr.u1, fr.v1, 48, 48, false)
                {
                    push_sp(key, uv);
                }
            }
        }
    }

    // 8. Official gothic crimson/gold menu tabs (2DUITabs = 167895)
    if let Some((dec, frames)) = load_ui_tex(arc, 167895) {
        for (key, fname) in [
            ("menu:tab_char_on", "Tab_Character_Selected"),
            ("menu:tab_char_off", "Tab_Character_Unselected"),
            ("menu:tab_quest_on", "Tab_Quest_Selected"),
            ("menu:tab_quest_off", "Tab_Quest_Unselected"),
            ("menu:tab_craft_on", "Tab_Craft_Selected"),
            ("menu:tab_craft_off", "Tab_Craft_Unselected"),
            ("menu:tab_journal_on", "Tab_Journal_Selected"),
            ("menu:tab_journal_off", "Tab_Journal_Unselected"),
        ] {
            if let Some(fr) = find_frame(&frames, fname) {
                if let Some(uv) = packer.blit_crop(&dec, fr.u0, fr.v0, fr.u1, fr.v1, 42, 62, false)
                {
                    push_sp(key, uv);
                }
            }
        }
    }

    // 9. Official horned demon-skull Boss & Enemy Health Bars (2DUIBossBar = 37021)
    if let Some((dec, frames)) = load_ui_tex(arc, 37021) {
        for (key, fname, dw, dh, tight_crop) in [
            ("menu:boss_frame", "RareHealthbar", 256u32, 62u32, true),
            (
                "menu:boss_fill",
                "ObjectiveMeter_Fill_Full_red",
                210,
                20,
                true,
            ),
            (
                "menu:enemy_bar_base",
                "EnemyHealthbar_Static_Base",
                168,
                26,
                true,
            ),
            (
                "menu:enemy_bar_fill",
                "EnemyHealthbar_Static_Full",
                154,
                14,
                true,
            ),
        ] {
            if let Some(fr) = find_frame(&frames, fname) {
                let b = if tight_crop {
                    alpha_bbox_uv(&dec, fr.u0, fr.v0, fr.u1, fr.v1, 14)
                } else {
                    [fr.u0, fr.v0, fr.u1, fr.v1]
                };
                if let Some(uv) = packer.blit_crop(&dec, b[0], b[1], b[2], b[3], dw, dh, false) {
                    push_sp(key, uv);
                }
            }
        }
    }

    // 10. Official Story NPC Portraits for non-blocking Voice Bar (2DUIPortraits = 37056)
    if let Some((dec, frames)) = load_ui_tex(arc, 37056) {
        for (key, fname) in [
            ("menu:npc_leah", "Portrait_Leah"),
            ("menu:npc_cain", "Portrait_Cain"),
            ("menu:npc_sking", "Portrait_Skeletonking"),
            ("menu:npc_blacksmith", "Portrait_Blacksmith_Jornham"),
        ] {
            if let Some(fr) = find_frame(&frames, fname) {
                if let Some(uv) = packer.blit_crop(&dec, fr.u0, fr.v0, fr.u1, fr.v1, 56, 56, true) {
                    push_sp(key, uv);
                }
            }
        }
    }

    // 11. Official Golden Quest Alert Exclamation Diamond (2DUIQuestAlert = 37057)
    if let Some((dec, frames)) = load_ui_tex(arc, 37057) {
        let (fu0, fv0, fu1, fv1) = frames
            .first()
            .map(|f| (f.u0, f.v0, f.u1, f.v1))
            .unwrap_or((0.0, 0.0, 1.0, 1.0));
        let tight = alpha_bbox_uv(&dec, fu0, fv0, fu1, fv1, 14);
        if let Some(uv) =
            packer.blit_crop(&dec, tight[0], tight[1], tight[2], tight[3], 40, 40, false)
        {
            push_sp("menu:quest_alert", uv);
        }
    }

    // 12. Official Non-Blocking Voice / Conversation Toast Background (2DUIConversation = 37030)
    if let Some((dec, frames)) = load_ui_tex(arc, 37030) {
        if let Some(fr) = find_frame(&frames, "Dialog_Base").or_else(|| frames.first()) {
            let tight = alpha_bbox_uv(&dec, fr.u0, fr.v0, fr.u1, fr.v1, 10);
            if let Some(uv) =
                packer.blit_crop(&dec, tight[0], tight[1], tight[2], tight[3], 380, 84, false)
            {
                push_sp("menu:dialog_base", uv);
            }
        }
    }

    // 13. Official Circular Gothic Minimap Rim (2DUIMiniMap = 174117)
    if let Some((dec, frames)) = load_ui_tex(arc, 174117) {
        if let Some(fr) = find_frame(&frames, "Minimap_Round") {
            let tight = alpha_bbox_uv(&dec, fr.u0, fr.v0, fr.u1, fr.v1, 12);
            if let Some(uv) = packer.blit_crop(
                &dec, tight[0], tight[1], tight[2], tight[3], 128, 128, false,
            ) {
                push_sp("menu:minimap_ring", uv);
            }
        }
    }

    // 14. Official Quest Tracker Gold Divider Line (2DUIObjectives = 115987)
    if let Some((dec, frames)) = load_ui_tex(arc, 115987) {
        if let Some(fr) = find_frame(&frames, "Objective_DividerLine") {
            let tight = alpha_bbox_uv(&dec, fr.u0, fr.v0, fr.u1, fr.v1, 10);
            if let Some(uv) =
                packer.blit_crop(&dec, tight[0], tight[1], tight[2], tight[3], 220, 12, false)
            {
                push_sp("menu:obj_divider", uv);
            }
        }
    }

    // 15. Official Quest / Lore List Rows, Checkboxes & Section Ribbon (2DUIQuestLore = 73422)
    if let Some((dec, frames)) = load_ui_tex(arc, 73422) {
        for (key, fname, dw, dh, tight_crop) in [
            ("menu:quest_row", "LoreButton_Normal", 256u32, 54u32, true),
            ("menu:quest_row_sel", "LoreButton_Mouseover", 256, 54, true),
            ("menu:reward_hdr", "RewardheaderFrame", 240, 30, true),
            ("menu:check_empty", "Checkbox_Empty", 24, 24, false),
            ("menu:check_done", "Checkbox_Filled", 24, 24, false),
            ("menu:reward_gold", "Reward_Gold", 32, 32, true),
            ("menu:reward_xp", "Reward_XP", 32, 32, true),
        ] {
            if let Some(fr) = find_frame(&frames, fname) {
                let b = if tight_crop {
                    alpha_bbox_uv(&dec, fr.u0, fr.v0, fr.u1, fr.v1, 10)
                } else {
                    [fr.u0, fr.v0, fr.u1, fr.v1]
                };
                if let Some(uv) = packer.blit_crop(&dec, b[0], b[1], b[2], b[3], dw, dh, false) {
                    push_sp(key, uv);
                }
            }
        }
    }

    // 16. Official Inventory Grid Slots, Rarity Backdrops & Selection Frame (2DUIInventoryGrid = 37044)
    if let Some((dec, frames)) = load_ui_tex(arc, 37044) {
        for (key, fname, dw, dh) in [
            ("menu:inv_slot", "InventoryGrid_Slot", 52u32, 52u32),
            ("menu:inv_select", "ItemSelectSmall", 52, 52),
            ("menu:qual_magic", "Quality_Small_Inventory_Magic", 52, 52),
            ("menu:qual_rare", "Quality_Small_Inventory_Rare", 52, 52),
            ("menu:qual_leg", "Quality_Small_Inventory_Legendary", 52, 52),
            ("menu:qual_set", "Quality_Small_Inventory_Set", 52, 52),
        ] {
            if let Some(fr) = find_frame(&frames, fname) {
                if let Some(uv) = packer.blit_crop(&dec, fr.u0, fr.v0, fr.u1, fr.v1, dw, dh, false)
                {
                    push_sp(key, uv);
                }
            }
        }
    }

    // 17. Official Sculpted Tooltip Filigree Caps & Metallic Dividers (2DUITooltip = 74078, 2DUITooltipArt = 37076)
    if let Some((dec, frames)) = load_ui_tex(arc, 74078) {
        for (key, fname, dw, dh) in [
            (
                "menu:tt_top",
                "Tooltip_Frame_Top_Filigree_Ancient",
                260u32,
                26u32,
            ),
            (
                "menu:tt_bot",
                "Tooltip_Frame_Bottom_Filigree_Ancient",
                260,
                28,
            ),
        ] {
            if let Some(fr) = find_frame(&frames, fname) {
                let b = alpha_bbox_uv(&dec, fr.u0, fr.v0, fr.u1, fr.v1, 10);
                if let Some(uv) = packer.blit_crop(&dec, b[0], b[1], b[2], b[3], dw, dh, false) {
                    push_sp(key, uv);
                }
            }
        }
    }
    if let Some((dec, frames)) = load_ui_tex(arc, 37076) {
        for (key, fname, dw, dh) in [
            ("menu:tt_stripe", "TooltipStripeThin", 200u32, 22u32),
            ("menu:tt_skill_frame", "TooltipSkillFrame", 48, 48),
        ] {
            if let Some(fr) = find_frame(&frames, fname) {
                let b = alpha_bbox_uv(&dec, fr.u0, fr.v0, fr.u1, fr.v1, 10);
                if let Some(uv) = packer.blit_crop(&dec, b[0], b[1], b[2], b[3], dw, dh, false) {
                    push_sp(key, uv);
                }
            }
        }
    }

    // 18. Official Waypoint Stone Buttons & Map Markers (2DUIWaypointMap = 344258)
    if let Some((dec, frames)) = load_ui_tex(arc, 344258) {
        for (key, fname, dw, dh) in [
            ("menu:wp_btn", "WaypointMap_ButtonUp", 176u32, 64u32),
            ("menu:wp_btn_sel", "WaypointMap_ButtonOver", 176, 64),
            ("menu:wp_town", "WaypointMap_ButtonTownUp", 176, 64),
            ("menu:wp_town_sel", "WaypointMap_ButtonTownOver", 176, 64),
            ("menu:wp_mk_town", "WaypointMap_MarkerTown", 36, 36),
            ("menu:wp_mk_quest", "WaypointMap_MarkerQuest", 36, 36),
            ("menu:wp_mk_boss", "WaypointMap_MarkerBoss", 36, 36),
            ("menu:wp_mk_pent", "WaypointMap_MarkerPentagram", 36, 36),
        ] {
            if let Some(fr) = find_frame(&frames, fname) {
                let b = alpha_bbox_uv(&dec, fr.u0, fr.v0, fr.u1, fr.v1, 10);
                if let Some(uv) = packer.blit_crop(&dec, b[0], b[1], b[2], b[3], dw, dh, false) {
                    push_sp(key, uv);
                }
            }
        }
    }

    // 19. Official Switch Console Skill Circles, Rune Crystals, Radial Ring & Quest Icons (2DUIConsoleIcons = 365055)
    if let Some((dec, frames)) = load_ui_tex(arc, 365055) {
        let is_center_hollow = |b: [f32; 4]| -> bool {
            let cx = (((b[0] + b[2]) * 0.5) * dec.width as f32) as u32;
            let cy = (((b[1] + b[3]) * 0.5) * dec.height as f32) as u32;
            let mut max_a = 0u8;
            for dy in -2i32..=2 {
                for dx in -2i32..=2 {
                    let x = (cx as i32 + dx).clamp(0, dec.width as i32 - 1) as u32;
                    let y = (cy as i32 + dy).clamp(0, dec.height as i32 - 1) as u32;
                    let a = dec.rgba[((y * dec.width + x) as usize) * 4 + 3];
                    max_a = max_a.max(a);
                }
            }
            max_a < 48
        };
        let pick_hollow = |candidates: &[&str]| -> Option<[f32; 4]> {
            for &name in candidates {
                if let Some(fr) = find_frame(&frames, name) {
                    let b = alpha_bbox_uv(&dec, fr.u0, fr.v0, fr.u1, fr.v1, 10);
                    if is_center_hollow(b) {
                        return Some(b);
                    }
                }
            }
            None
        };
        if let Some(b) = pick_hollow(&[
            "Console_SkillSelection_SkillIconCircle",
            "Console_SkillSelectionIconFrame",
        ]) {
            if let Some(uv) = packer.blit_crop(&dec, b[0], b[1], b[2], b[3], 56, 56, false) {
                push_sp("menu:sk_circle", uv);
            }
        }
        if let Some(b) = pick_hollow(&[
            "Console_SkillEquippedFrame",
            "Console_SkillSelectionIconFrame",
            "Console_SkillSelection_SkillIconCircle",
        ]) {
            if let Some(uv) = packer.blit_crop(&dec, b[0], b[1], b[2], b[3], 56, 56, false) {
                push_sp("menu:sk_circle_eq", uv);
            }
        }
        for (key, fname, dw, dh) in [
            (
                "menu:sk_sel",
                "Console_SkillSelectionIconSelected",
                64u32,
                64u32,
            ),
            (
                "menu:loot_ring",
                "Console_EquippedInventoryLootRing",
                56,
                56,
            ),
            ("menu:quest_chalice", "Console_Quest_Chalice", 40, 40),
            ("menu:rune_0", "Console_SkillSelectionRune00", 36, 36),
            ("menu:rune_1", "Console_SkillSelectionRune01", 32, 32),
            ("menu:rune_2", "Console_SkillSelectionRune02", 32, 32),
            ("menu:rune_3", "Console_SkillSelectionRune03", 32, 32),
            ("menu:rune_4", "Console_SkillSelectionRune04", 32, 32),
            ("menu:rune_5", "Console_SkillSelectionRune05", 32, 32),
            (
                "menu:rune_eq_1",
                "Console_SkillSelectionRune01_Equipped",
                32,
                32,
            ),
            (
                "menu:rune_eq_2",
                "Console_SkillSelectionRune02_Equipped",
                32,
                32,
            ),
            (
                "menu:rune_eq_3",
                "Console_SkillSelectionRune03_Equipped",
                32,
                32,
            ),
            (
                "menu:rune_eq_4",
                "Console_SkillSelectionRune04_Equipped",
                32,
                32,
            ),
            (
                "menu:rune_eq_5",
                "Console_SkillSelectionRune05_Equipped",
                32,
                32,
            ),
        ] {
            if let Some(fr) = find_frame(&frames, fname) {
                let b = alpha_bbox_uv(&dec, fr.u0, fr.v0, fr.u1, fr.v1, 10);
                if let Some(uv) = packer.blit_crop(&dec, b[0], b[1], b[2], b[3], dw, dh, false) {
                    push_sp(key, uv);
                }
            }
        }
    }

    // 20. Official Metallic Health Bar Frame, XP Bar Fill, Bullet & Soft Radial Glow
    if let Some((dec, frames)) = load_ui_tex(arc, 197258) {
        for (key, fname, dw, dh) in [
            ("menu:bar_base", "EnemyHPbar02_Base", 240u32, 36u32),
            ("menu:bar_fill", "EnemyHPbar02_Meter_Full", 210, 16),
        ] {
            if let Some(fr) = find_frame(&frames, fname) {
                let b = alpha_bbox_uv(&dec, fr.u0, fr.v0, fr.u1, fr.v1, 10);
                if let Some(uv) = packer.blit_crop(&dec, b[0], b[1], b[2], b[3], dw, dh, false) {
                    push_sp(key, uv);
                }
            }
        }
    }
    if let Some((dec, frames)) = load_ui_tex(arc, 37022) {
        for (key, fname, dw, dh) in [
            ("menu:xp_fill", "ExperienceBarFill01", 220u32, 10u32),
            ("menu:bullet", "BulletIcon", 16, 16),
        ] {
            if let Some(fr) = find_frame(&frames, fname) {
                let b = alpha_bbox_uv(&dec, fr.u0, fr.v0, fr.u1, fr.v1, 10);
                if let Some(uv) = packer.blit_crop(&dec, b[0], b[1], b[2], b[3], dw, dh, false) {
                    push_sp(key, uv);
                }
            }
        }
    }
    if let Some((dec, frames)) = load_ui_tex(arc, 37037) {
        if let Some(fr) = find_frame(&frames, "GlowRound") {
            if let Some(uv) = packer.blit_crop(&dec, fr.u0, fr.v0, fr.u1, fr.v1, 64, 64, false) {
                push_sp("menu:glow_round", uv);
            }
        }
    }

    if sprites.is_empty() {
        return None;
    }

    Some(BuiltMenuAtlas {
        texture: packer.finish(),
        sprites,
    })
}

/// Build the `512×512` (`4×4` grid of `128×128` tiles) hardware-ETC2 VFX flipbook/sprite atlas
/// (`fx/atlas`, ~341 KiB VRAM) from real Blizzard CASC VFX textures: fire/plasma rings, smoke,
/// sparks, curved weapon slash ribbons, arcane trails, lightning, blood spray, ground blood &
/// scorch decals, and bouncing bone-shatter shards.
pub fn build_fx_atlas(arc: &CascArchive) -> Option<DecodedTexture> {
    const TILE: u32 = 128;
    const DIM: u32 = FX_ATLAS_DIM;
    let mut rgba = vec![0u8; (DIM as usize) * (DIM as usize) * 4];
    let mut loaded = 0usize;

    // `(tile_idx, sno_id, tintable_luma, edge_feather, full_color_decal)`
    // `tintable_luma = true` normalizes chromatic CASC effects toward bright neutral RGB so
    // any class/elemental vertex tint lights up vividly without muddying complementary colors.
    let specs: &[(u32, i32, bool, bool, bool)] = &[
        (0, 90157, true, true, false), // Glow: a1dun_Leor_Fire_Gutter_Light_Glow
        (1, 472094, true, true, false), // Ring: flash_firePlasmaRing_blend
        (2, 366500, true, true, false), // FireCloud: DH_clusterArrow_teal_fireCloud4_alpha
        (3, 357429, true, true, false), // Smoke: X1_Monk_Epiphany_Fire_LookSmoke
        (4, 355132, true, true, false), // Sparks: X1_Crusader_SteedCharge_Sparks_Fire
        (5, 441612, true, true, false), // HitSpark: P4_CannibalBarbarian_WeaponThrow_HitFX_Sparks01
        (6, 216151, true, false, false), // SlashTrail: Barbarian_callOfTheAncients_glow_trailDiff_crimson
        (7, 162015, true, false, false), // Whirlwind: Barbarian_Whirlwind_swirlyRune_break_trail
        (8, 170490, true, false, false), // ArcaneTrail: arcane_galaxyTrails_Alpha_indigo
        (9, 179384, true, true, false),  // Lightning: a2dun_zolt_teslatower_FX_1_lightning
        (10, 349554, false, true, false), // BloodSpray: x1_adria_bloodSpray_04_reverse
        (11, 37993, false, true, true),  // BloodDecal: BloodSplatter_ground
        (12, 410346, false, true, true), // ScorchDecal: p1_DH_elementalArrow_fire_groundBurn
        (13, 291653, true, true, false), // Dust: x1_Westm_Fire_TileSmoke
        (14, 37991, true, true, false),  // BoneShard: high-contrast shatter splinters
    ];

    for &(tile_idx, sno_id, tintable, feather, is_decal) in specs {
        let Ok(raw) = arc.read_sno(sno_id) else {
            continue;
        };
        let Ok(dec) = decode_texture_sno(&raw, 256) else {
            continue;
        };
        loaded += 1;
        let ox = (tile_idx % 4) * TILE;
        let oy = (tile_idx / 4) * TILE;
        let sw = dec.width.max(1) as f32;
        let sh = dec.height.max(1) as f32;
        for dy in 0..TILE {
            let fy = (dy as f32 + 0.5) / TILE as f32;
            let sy = fy * sh - 0.5;
            for dx in 0..TILE {
                let fx = (dx as f32 + 0.5) / TILE as f32;
                let sx = fx * sw - 0.5;
                let px = sample_bilinear(&dec, sx, sy);
                let mut r = px[0] as f32 / 255.0;
                let mut g = px[1] as f32 / 255.0;
                let mut b = px[2] as f32 / 255.0;
                let src_a = px[3] as f32 / 255.0;
                let peak = r.max(g).max(b);
                let mut a = if is_decal {
                    if dec.has_alpha {
                        src_a
                    } else {
                        peak
                    }
                } else if dec.has_alpha && src_a < 0.99 {
                    (src_a * 0.65 + peak * 0.35).clamp(0.0, 1.0)
                } else {
                    peak
                };
                if tintable {
                    // Blend toward high-value neutral luminance so vertex color controls hue cleanly.
                    r = (peak * 0.86 + r * 0.14).clamp(0.0, 1.0);
                    g = (peak * 0.86 + g * 0.14).clamp(0.0, 1.0);
                    b = (peak * 0.86 + b * 0.14).clamp(0.0, 1.0);
                }
                if feather {
                    let rx = fx * 2.0 - 1.0;
                    let ry = fy * 2.0 - 1.0;
                    let rad = (rx * rx + ry * ry).sqrt();
                    let edge = ((1.0 - rad) / 0.16).clamp(0.0, 1.0);
                    a *= edge;
                    if !is_decal {
                        r *= edge;
                        g *= edge;
                        b *= edge;
                    }
                } else {
                    // Ribbon trails fade gently on top/bottom edges (y) while staying continuous along x.
                    let edge_y = (1.0 - (fy * 2.0 - 1.0).abs()) / 0.16;
                    let edge_x = (1.0 - (fx * 2.0 - 1.0).abs()) / 0.10;
                    let edge = edge_y.clamp(0.0, 1.0) * edge_x.clamp(0.0, 1.0);
                    a *= edge;
                    r *= edge;
                    g *= edge;
                    b *= edge;
                }
                let di = (((oy + dy) * DIM + (ox + dx)) as usize) * 4;
                rgba[di] = (r * 255.0).round().clamp(0.0, 255.0) as u8;
                rgba[di + 1] = (g * 255.0).round().clamp(0.0, 255.0) as u8;
                rgba[di + 2] = (b * 255.0).round().clamp(0.0, 255.0) as u8;
                rgba[di + 3] = (a * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }

    // Tile 15: crisp procedural radial glow for rain streaks & ambient dust motes.
    let ox = 3 * TILE;
    let oy = 3 * TILE;
    for dy in 0..TILE {
        let gy = (dy as f32 + 0.5) / TILE as f32 * 2.0 - 1.0;
        for dx in 0..TILE {
            let gx = (dx as f32 + 0.5) / TILE as f32 * 2.0 - 1.0;
            let r = (gx * gx + gy * gy).sqrt().min(1.0);
            let v = ((1.0 - r).powf(2.1) * 255.0).round() as u8;
            let di = (((oy + dy) * DIM + (ox + dx)) as usize) * 4;
            rgba[di..di + 4].copy_from_slice(&[v, v, v, v]);
        }
    }

    if loaded == 0 {
        return None;
    }
    Some(DecodedTexture {
        width: DIM,
        height: DIM,
        rgba,
        has_alpha: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shelf_packer_packs_and_normalizes_uvs() {
        let src = DecodedTexture {
            width: 8,
            height: 8,
            rgba: vec![255u8; 8 * 8 * 4],
            has_alpha: true,
        };
        let mut p = ShelfPacker::new(64, 64);
        let uv1 = p.blit_crop(&src, 0.0, 0.0, 1.0, 1.0, 16, 16, true).unwrap();
        let uv2 = p
            .blit_crop(&src, 0.0, 0.0, 1.0, 1.0, 16, 16, false)
            .unwrap();
        assert!(uv1[0] < uv1[2] && uv1[1] < uv1[3]);
        assert!(uv2[0] > uv1[2]);
        let tex = p.finish();
        // Corner pixel of circle-masked sprite should have alpha == 0.
        let corner_i = ((PAD * 64 + PAD) as usize) * 4;
        assert_eq!(tex.rgba[corner_i + 3], 0);
        // Center pixel should be opaque.
        let center_i = (((PAD + 8) * 64 + (PAD + 8)) as usize) * 4;
        assert_eq!(tex.rgba[center_i + 3], 255);
    }

    #[test]
    fn norm_key_matches_power_and_round_frame_names() {
        assert_eq!(
            norm_key("Barbarian_Cleave_Round"),
            norm_key("Barbarian_Cleave")
        );
        assert_eq!(
            norm_key("Crusader_Punish_Round_X1"),
            norm_key("X1_Crusader_Punish")
        );
        assert_eq!(
            norm_key("Necromancer_BoneSpear_Round"),
            norm_key("P6_Necro_BoneSpear")
        );
    }
}
