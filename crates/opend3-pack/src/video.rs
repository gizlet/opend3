//! O(1)-seekable cutscene archive `video.od3vid` (`b"OD3VID1\0"`, version 1) storing
//! pre-transcoded baseline JPEG frames plus an Ogg Vorbis audio track so handheld runtimes
//! decode video & audio in 100% pure Rust with zero external `.so` dependencies and `< 2 MiB` RAM.

use std::fs::{self, File};
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use game_kit_pack::binio::{BinReader, BinWriter};
use game_kit_pack::{PackError, Result};
use opend3_formats::casc::CascArchive;

pub const PACK_VIDEO_FILE: &str = "video.od3vid";

const OD3VID_MAGIC: [u8; 8] = *b"OD3VID1\0";
const OD3VID_VERSION: u32 = 1;
const HEADER_SIZE: usize = 32;

#[derive(Clone, Debug)]
pub struct VideoClipMeta {
    pub id: String,
    pub title: String,
    pub width: u16,
    pub height: u16,
    pub fps_num: u16,
    pub fps_den: u16,
    pub frame_count: u32,
    pub audio_len: u32,
}

impl VideoClipMeta {
    pub fn fps(&self) -> f64 {
        (self.fps_num.max(1) as f64) / (self.fps_den.max(1) as f64)
    }

    pub fn duration_secs(&self) -> f64 {
        self.frame_count as f64 / self.fps()
    }
}

pub struct VideoClipInput<'a> {
    pub id: &'a str,
    pub title: &'a str,
    pub width: u16,
    pub height: u16,
    pub fps_num: u16,
    pub fps_den: u16,
    pub frames: &'a [Vec<u8>],
    pub audio_ogg: &'a [u8],
}

pub fn write_video_pack<P: AsRef<Path>>(path: P, clips: &[VideoClipInput<'_>]) -> Result<u64> {
    if let Some(parent) = path.as_ref().parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let mut file = File::create(path.as_ref())?;
    file.write_all(&[0u8; HEADER_SIZE])?;
    let mut cur_offset = HEADER_SIZE as u64;

    let mut index = BinWriter::with_capacity(4096);
    index.write_u32(clips.len() as u32);
    for clip in clips {
        // Audio track
        let audio_off = cur_offset;
        let audio_len = u32::try_from(clip.audio_ogg.len())
            .map_err(|_| PackError::InvalidData(format!("video `{}` audio > 4 GiB", clip.id)))?;
        if audio_len > 0 {
            file.write_all(clip.audio_ogg)?;
            cur_offset += audio_len as u64;
        }

        // Frame payloads
        let mut frame_spans = Vec::with_capacity(clip.frames.len());
        for fr in clip.frames {
            let off = cur_offset;
            let len = u32::try_from(fr.len()).map_err(|_| {
                PackError::InvalidData(format!("video `{}` frame > 4 GiB", clip.id))
            })?;
            file.write_all(fr)?;
            cur_offset += len as u64;
            frame_spans.push((off, len));
        }

        index.write_str(clip.id);
        index.write_str(clip.title);
        index.write_u16(clip.width);
        index.write_u16(clip.height);
        index.write_u16(clip.fps_num);
        index.write_u16(clip.fps_den);
        index.write_u64(audio_off);
        index.write_u32(audio_len);
        index.write_u32(frame_spans.len() as u32);
        for (off, len) in frame_spans {
            index.write_u64(off);
            index.write_u32(len);
        }
    }

    let table_offset = cur_offset;
    let table_bytes = index.into_bytes();
    file.write_all(&table_bytes)?;
    cur_offset += table_bytes.len() as u64;

    let mut hdr = BinWriter::with_capacity(HEADER_SIZE);
    hdr.write_bytes(&OD3VID_MAGIC);
    hdr.write_u32(OD3VID_VERSION);
    hdr.write_u32(clips.len() as u32);
    hdr.write_u64(table_offset);
    hdr.write_u64(table_bytes.len() as u64);
    file.seek(SeekFrom::Start(0))?;
    file.write_all(hdr.as_bytes())?;
    file.flush()?;
    Ok(cur_offset)
}

struct ClipEntry {
    meta: VideoClipMeta,
    audio_off: u64,
    frames: Vec<(u64, u32)>,
}

pub struct VideoPack {
    file: File,
    #[cfg(not(unix))]
    lock: std::sync::Mutex<()>,
    clips: Vec<ClipEntry>,
}

impl VideoPack {
    pub fn open<P: AsRef<Path>>(path: P) -> Result<Self> {
        let file = File::open(path.as_ref())?;
        let file_len = file.metadata()?.len();
        if file_len < HEADER_SIZE as u64 {
            return Err(PackError::InvalidData("truncated video pack header".into()));
        }
        let mut hdr = [0u8; HEADER_SIZE];
        read_at(&file, 0, &mut hdr)?;
        let mut hr = BinReader::new(&hdr);
        if hr.read_array::<8>()? != OD3VID_MAGIC {
            return Err(PackError::InvalidData("bad video pack magic".into()));
        }
        let ver = hr.read_u32()?;
        if ver != OD3VID_VERSION {
            return Err(PackError::Unsupported(format!(
                "unsupported video pack version {ver}"
            )));
        }
        let _clip_count = hr.read_u32()?;
        let table_offset = hr.read_u64()?;
        let table_len = hr.read_u64()?;
        if table_offset < HEADER_SIZE as u64 || table_offset + table_len > file_len {
            return Err(PackError::InvalidData(
                "video pack table out of bounds".into(),
            ));
        }
        let mut table_buf = vec![0u8; table_len as usize];
        read_at(&file, table_offset, &mut table_buf)?;
        let mut tr = BinReader::new(&table_buf);
        let n = tr.read_u32()? as usize;
        let mut clips = Vec::with_capacity(n);
        for _ in 0..n {
            let id = tr.read_str()?;
            let title = tr.read_str()?;
            let width = tr.read_u16()?;
            let height = tr.read_u16()?;
            let fps_num = tr.read_u16()?;
            let fps_den = tr.read_u16()?;
            let audio_off = tr.read_u64()?;
            let audio_len = tr.read_u32()?;
            if audio_len > 0
                && (audio_off < HEADER_SIZE as u64 || audio_off + audio_len as u64 > table_offset)
            {
                return Err(PackError::InvalidData(format!(
                    "video `{id}` audio out of bounds"
                )));
            }
            let fc = tr.read_u32()? as usize;
            let mut frames = Vec::with_capacity(fc);
            for _ in 0..fc {
                let off = tr.read_u64()?;
                let len = tr.read_u32()?;
                if off < HEADER_SIZE as u64 || off + len as u64 > table_offset {
                    return Err(PackError::InvalidData(format!(
                        "video `{id}` frame out of bounds"
                    )));
                }
                frames.push((off, len));
            }
            clips.push(ClipEntry {
                meta: VideoClipMeta {
                    id,
                    title,
                    width,
                    height,
                    fps_num,
                    fps_den,
                    frame_count: fc as u32,
                    audio_len,
                },
                audio_off,
                frames,
            });
        }
        Ok(Self {
            file,
            #[cfg(not(unix))]
            lock: std::sync::Mutex::new(()),
            clips,
        })
    }

    pub fn clips(&self) -> Vec<VideoClipMeta> {
        self.clips.iter().map(|c| c.meta.clone()).collect()
    }

    pub fn clip(&self, id: &str) -> Option<&VideoClipMeta> {
        self.clips.iter().find(|c| c.meta.id == id).map(|c| &c.meta)
    }

    pub fn read_frame(&self, id: &str, frame_idx: usize) -> Result<Vec<u8>> {
        let clip = self
            .clips
            .iter()
            .find(|c| c.meta.id == id)
            .ok_or_else(|| PackError::NotFound(format!("video `{id}` not in pack")))?;
        let &(off, len) = clip
            .frames
            .get(frame_idx)
            .ok_or_else(|| PackError::NotFound(format!("frame {frame_idx} out of range")))?;
        let mut buf = vec![0u8; len as usize];
        #[cfg(not(unix))]
        let _guard = self.lock.lock().unwrap();
        read_at(&self.file, off, &mut buf)?;
        Ok(buf)
    }

    pub fn read_audio(&self, id: &str) -> Result<Vec<u8>> {
        let clip = self
            .clips
            .iter()
            .find(|c| c.meta.id == id)
            .ok_or_else(|| PackError::NotFound(format!("video `{id}` not in pack")))?;
        if clip.meta.audio_len == 0 {
            return Ok(Vec::new());
        }
        let mut buf = vec![0u8; clip.meta.audio_len as usize];
        #[cfg(not(unix))]
        let _guard = self.lock.lock().unwrap();
        read_at(&self.file, clip.audio_off, &mut buf)?;
        Ok(buf)
    }
}

fn find_ffmpeg() -> Option<PathBuf> {
    for cand in [
        "ffmpeg",
        "/opt/homebrew/bin/ffmpeg",
        "/usr/local/bin/ffmpeg",
    ] {
        if Command::new(cand)
            .arg("-version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
        {
            return Some(PathBuf::from(cand));
        }
    }
    None
}

struct TempDirGuard(PathBuf);
impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Offline transcode of Blizzard `.ogv` cutscenes from CASC into `<out_path>` (`video.od3vid`)
/// using `ffmpeg` on the host machine. Returns `Ok(None)` with a warning if `ffmpeg` is absent.
pub fn build_video_pack_from_casc(
    arc: &CascArchive,
    out_path: &Path,
    width: u16,
    height: u16,
    fps: u16,
    jpeg_q: u8,
) -> std::result::Result<Option<(usize, u64)>, String> {
    let Some(ffmpeg) = find_ffmpeg() else {
        eprintln!("Pack: skipping --with-videos (`ffmpeg` not found on PATH)");
        return Ok(None);
    };
    let named = arc.list_named();
    let pref_locale = arc.active_locale().unwrap_or("zhCN").to_ascii_lowercase();
    let pick_ogv = |patterns: &[&str]| -> Option<(String, String)> {
        for &pat in patterns {
            // Prefer exact non-stream file matching active locale first
            if let Some((pkg, name, _)) = named.iter().find(|(_, n, _)| {
                let l = n.to_ascii_lowercase();
                l.ends_with(".ogv")
                    && !l.contains("-stream.ogv")
                    && l.contains(&pref_locale)
                    && l.contains(pat)
            }) {
                return Some((pkg.clone(), name.clone()));
            }
            if let Some((pkg, name, _)) = named.iter().find(|(_, n, _)| {
                let l = n.to_ascii_lowercase();
                l.ends_with(".ogv") && l.contains(&pref_locale) && l.contains(pat)
            }) {
                return Some((pkg.clone(), name.clone()));
            }
            if let Some((pkg, name, _)) = named.iter().find(|(_, n, _)| {
                let l = n.to_ascii_lowercase();
                l.ends_with(".ogv") && !l.contains("-stream.ogv") && l.contains(pat)
            }) {
                return Some((pkg.clone(), name.clone()));
            }
            if let Some((pkg, name, _)) = named.iter().find(|(_, n, _)| {
                let l = n.to_ascii_lowercase();
                l.ends_with(".ogv") && l.contains(pat)
            }) {
                return Some((pkg.clone(), name.clone()));
            }
        }
        None
    };

    // Main intro CG at full requested HD resolution, plus all 7 official Act I class ink-painting
    // origin cutscenes at crisp 480x270 @ 15fps for authentic New Game startup.
    let class_w = width.min(480);
    let class_h = height.min(270);
    let class_fps = fps.min(15);
    type CutsceneSpec<'a> = (&'a str, &'a str, u16, u16, u16, &'a [&'a str]);
    let wanted: &[CutsceneSpec<'_>] = &[
        (
            "intro",
            "暗黑破坏神 III · 开场动画",
            width,
            height,
            fps,
            &["cinematic_1_intro.ogv", "cinematic_1_intro-stream.ogv"],
        ),
        (
            "intro_barbarian",
            "第一幕 · 野蛮人序章",
            class_w,
            class_h,
            class_fps,
            &["interstitial_act1_00_barb_m.ogv"],
        ),
        (
            "intro_demonhunter",
            "第一幕 · 猎魔人序章",
            class_w,
            class_h,
            class_fps,
            &["interstitial_act1_00_dhunter_f.ogv"],
        ),
        (
            "intro_wizard",
            "第一幕 · 魔法师序章",
            class_w,
            class_h,
            class_fps,
            &["interstitial_act1_00_wiz_f.ogv"],
        ),
        (
            "intro_witchdoctor",
            "第一幕 · 巫医序章",
            class_w,
            class_h,
            class_fps,
            &["interstitial_act1_00_witchdoc_m.ogv"],
        ),
        (
            "intro_monk",
            "第一幕 · 武僧序章",
            class_w,
            class_h,
            class_fps,
            &["interstitial_act1_00_monk_m.ogv"],
        ),
        (
            "intro_crusader",
            "第一幕 · 圣教军序章",
            class_w,
            class_h,
            class_fps,
            &["interstitial_act1_00_crusader_m.ogv"],
        ),
        (
            "intro_necromancer",
            "第一幕 · 死灵法师序章",
            class_w,
            class_h,
            class_fps,
            &["interstitial_act1_00_necromancer_m.ogv"],
        ),
    ];

    let tmp_root = out_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(format!(".od3vid_tmp_{}", std::process::id()));
    let _guard = TempDirGuard(tmp_root.clone());
    fs::create_dir_all(&tmp_root).map_err(|e| format!("failed to create video temp dir: {e}"))?;

    struct BuiltClip {
        id: String,
        title: String,
        width: u16,
        height: u16,
        fps: u16,
        frames: Vec<Vec<u8>>,
        audio_ogg: Vec<u8>,
    }
    let mut built = Vec::new();

    for &(id, title, cw, ch, cfps, pats) in wanted {
        let Some((pkg, name)) = pick_ogv(pats) else {
            continue;
        };
        let raw_ogv = arc
            .read_named(&pkg, &name)
            .map_err(|e| format!("failed to read cutscene `{name}` from CASC: {e}"))?;
        let clip_dir = tmp_root.join(id);
        fs::create_dir_all(&clip_dir)
            .map_err(|e| format!("failed to create clip temp dir: {e}"))?;
        let ogv_path = clip_dir.join("in.ogv");
        fs::write(&ogv_path, &raw_ogv).map_err(|e| format!("failed to stage ogv: {e}"))?;

        let vf = format!(
            "scale={cw}:{ch}:force_original_aspect_ratio=decrease,pad={cw}:{ch}:(ow-iw)/2:(oh-ih)/2:black,fps={cfps}"
        );
        let frame_pat = clip_dir.join("f_%05d.jpg");
        let st_v = Command::new(&ffmpeg)
            .args(["-y", "-loglevel", "error", "-i"])
            .arg(&ogv_path)
            .args([
                "-an",
                "-vf",
                &vf,
                "-c:v",
                "mjpeg",
                "-q:v",
                &jpeg_q.to_string(),
                "-pix_fmt",
                "yuvj420p",
            ])
            .arg(&frame_pat)
            .status()
            .map_err(|e| format!("failed to invoke ffmpeg for video frames: {e}"))?;
        if !st_v.success() {
            return Err(format!("ffmpeg video transcode failed for `{name}`"));
        }

        let aud_path = clip_dir.join("audio.ogg");
        // Stream-copy original Ogg Vorbis audio (lossless, zero re-encode, works on every ffmpeg).
        let copy_ok = Command::new(&ffmpeg)
            .args(["-y", "-loglevel", "error", "-i"])
            .arg(&ogv_path)
            .args(["-vn", "-c:a", "copy"])
            .arg(&aud_path)
            .status()
            .is_ok_and(|s| s.success());
        if !copy_ok {
            let _ = Command::new(&ffmpeg)
                .args(["-y", "-loglevel", "error", "-i"])
                .arg(&ogv_path)
                .args([
                    "-vn", "-ac", "1", "-ar", "22050", "-c:a", "vorbis", "-strict", "-2",
                ])
                .arg(&aud_path)
                .status();
        }
        let audio_ogg = fs::read(&aud_path).unwrap_or_default();

        let mut jpg_paths: Vec<PathBuf> = fs::read_dir(&clip_dir)
            .map_err(|e| format!("failed to read staged frames: {e}"))?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("jpg"))
            .collect();
        jpg_paths.sort();
        let mut frames = Vec::with_capacity(jpg_paths.len());
        for jp in jpg_paths {
            frames.push(fs::read(&jp).map_err(|e| format!("failed to read frame: {e}"))?);
        }
        if frames.is_empty() {
            continue;
        }
        built.push(BuiltClip {
            id: id.to_string(),
            title: title.to_string(),
            width: cw,
            height: ch,
            fps: cfps,
            frames,
            audio_ogg,
        });
    }

    if built.is_empty() {
        return Ok(None);
    }
    let inputs: Vec<VideoClipInput<'_>> = built
        .iter()
        .map(|b| VideoClipInput {
            id: &b.id,
            title: &b.title,
            width: b.width,
            height: b.height,
            fps_num: b.fps,
            fps_den: 1,
            frames: &b.frames,
            audio_ogg: &b.audio_ogg,
        })
        .collect();
    let bytes = write_video_pack(out_path, &inputs)
        .map_err(|e| format!("failed to write {PACK_VIDEO_FILE}: {e}"))?;
    Ok(Some((built.len(), bytes)))
}

#[cfg(unix)]
fn read_at(file: &File, offset: u64, buf: &mut [u8]) -> Result<()> {
    use std::os::unix::fs::FileExt;
    file.read_exact_at(buf, offset)?;
    Ok(())
}

#[cfg(not(unix))]
fn read_at(file: &File, offset: u64, buf: &mut [u8]) -> Result<()> {
    use std::io::Read;
    let mut f = file;
    f.seek(SeekFrom::Start(offset))?;
    f.read_exact(buf)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_pack_roundtrip() {
        let dir = std::env::temp_dir().join(format!("od3vid_test_{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let path = dir.join(PACK_VIDEO_FILE);
        let frames = vec![
            vec![0xFF, 0xD8, 1, 2, 0xFF, 0xD9],
            vec![0xFF, 0xD8, 3, 4, 0xFF, 0xD9],
        ];
        let audio = b"OggS_fake_test_payload".to_vec();
        let written = write_video_pack(
            &path,
            &[VideoClipInput {
                id: "intro",
                title: "测试动画",
                width: 426,
                height: 240,
                fps_num: 16,
                fps_den: 1,
                frames: &frames,
                audio_ogg: &audio,
            }],
        )
        .unwrap();
        assert!(written > 64);

        let vp = VideoPack::open(&path).unwrap();
        let metas = vp.clips();
        assert_eq!(metas.len(), 1);
        assert_eq!(metas[0].id, "intro");
        assert_eq!(metas[0].frame_count, 2);
        assert_eq!(vp.read_frame("intro", 0).unwrap(), frames[0]);
        assert_eq!(vp.read_frame("intro", 1).unwrap(), frames[1]);
        assert_eq!(vp.read_audio("intro").unwrap(), audio);
        let _ = fs::remove_dir_all(&dir);
    }
}
