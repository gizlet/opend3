//! Audio playback & offline decode verification over `game-kit-host::audio::AudioMixer`.
//!
//! Decodes `FSB5` FADPCM SFX in pure Rust (`opend3_formats::soundbank`) and `OggS` Vorbis
//! BGM/voice tracks via `game_kit_host::audio::decode_ogg_vorbis`, crossfading BGM on area switch.

use std::io::Cursor;
use std::sync::mpsc::{self, Receiver};

use game_kit_host::audio::{
    decode_ogg_vorbis, resample_stereo, AudioClip, AudioMixer, PcmSource, OUTPUT_SAMPLE_RATE,
};
use game_kit_host::sdl::SdlWindow;
use lewton::inside_ogg::OggStreamReader;
use opend3_formats::soundbank::decode_fsb5_to_pcm_i16;
use opend3_pack::{AudioPack, AUDIO_CODEC_FSB5, AUDIO_CODEC_OGG};
use opend3_sim::combat::SoundEvent;
use opend3_sim::items::ItemRarity;

/// Packet-by-packet streaming Ogg Vorbis source (`lewton`) that decodes ~20 ms chunks on demand
/// instead of expanding a 2–3 minute track into tens of MiB of uncompressed PCM upfront.
struct StreamingOggSource {
    loop_bytes: Option<Vec<u8>>,
    reader: Option<OggStreamReader<Cursor<Vec<u8>>>>,
    sample_rate: u32,
    channels: usize,
    pending: Vec<i16>,
    pending_pos: usize,
    label: String,
    looping: bool,
    finished: bool,
}

impl StreamingOggSource {
    fn open(raw: Vec<u8>, label: String, looping: bool) -> Option<Self> {
        if raw.len() < 4 || &raw[0..4] != b"OggS" {
            return None;
        }
        let loop_bytes = if looping { Some(raw.clone()) } else { None };
        let reader = OggStreamReader::new(Cursor::new(raw)).ok()?;
        let sample_rate = reader.ident_hdr.audio_sample_rate.max(8000);
        let channels = (reader.ident_hdr.audio_channels as usize).max(1);
        Some(Self {
            loop_bytes,
            reader: Some(reader),
            sample_rate,
            channels,
            pending: Vec::with_capacity(4096),
            pending_pos: 0,
            label,
            looping,
            finished: false,
        })
    }

    fn refill(&mut self) -> bool {
        self.pending.clear();
        self.pending_pos = 0;
        for _ in 0..8 {
            let next_pck = match self.reader.as_mut() {
                Some(r) => r.read_dec_packet_itl(),
                None => return false,
            };
            match next_pck {
                Ok(Some(pck)) => {
                    if pck.is_empty() {
                        continue;
                    }
                    let mut stereo = Vec::with_capacity((pck.len() / self.channels.max(1)) * 2 + 2);
                    if self.channels == 1 {
                        for s in pck {
                            stereo.push(s);
                            stereo.push(s);
                        }
                    } else {
                        let frames = pck.len() / self.channels;
                        for f in 0..frames {
                            let o = f * self.channels;
                            stereo.push(pck[o]);
                            stereo.push(pck[o + 1]);
                        }
                    }
                    if self.sample_rate == OUTPUT_SAMPLE_RATE {
                        self.pending = stereo;
                    } else {
                        self.pending =
                            resample_stereo(&stereo, self.sample_rate, OUTPUT_SAMPLE_RATE);
                    }
                    if !self.pending.is_empty() {
                        return true;
                    }
                }
                Ok(None) | Err(_) => {
                    if self.looping {
                        if let Some(ref raw) = self.loop_bytes {
                            if let Ok(r) = OggStreamReader::new(Cursor::new(raw.clone())) {
                                self.sample_rate = r.ident_hdr.audio_sample_rate.max(8000);
                                self.channels = (r.ident_hdr.audio_channels as usize).max(1);
                                self.reader = Some(r);
                                continue;
                            }
                        }
                    }
                    self.reader = None;
                    self.finished = true;
                    return false;
                }
            }
        }
        false
    }
}

impl PcmSource for StreamingOggSource {
    fn read_stereo_i16(&mut self, out: &mut [i16]) -> usize {
        let mut written = 0;
        let max_even = out.len() & !1;
        while written < max_even && !self.finished {
            if self.pending_pos >= self.pending.len() && !self.refill() {
                break;
            }
            let avail = (self.pending.len() - self.pending_pos).min(max_even - written);
            out[written..written + avail]
                .copy_from_slice(&self.pending[self.pending_pos..self.pending_pos + avail]);
            self.pending_pos += avail;
            written += avail;
        }
        written & !1
    }

    fn is_finished(&self) -> bool {
        self.finished && self.pending_pos >= self.pending.len()
    }

    fn current_label(&self) -> Option<String> {
        Some(self.label.clone())
    }

    fn set_looping(&mut self, looping: bool) {
        self.looping = looping;
    }
}

/// Mixes a streaming Ogg Vorbis BGM track with an optional simultaneous streaming ambient
/// loop (rain/wind outdoors, cathedral star-hiss indoors) inside a single `PcmSource` with
/// zero extra mixer channels and `< 500 KiB` compressed RAM.
struct LayeredOggSource {
    bgm: StreamingOggSource,
    ambient: Option<StreamingOggSource>,
    amb_gain: f32,
    amb_buf: Vec<i16>,
    label: String,
}

impl PcmSource for LayeredOggSource {
    fn read_stereo_i16(&mut self, out: &mut [i16]) -> usize {
        let n = self.bgm.read_stereo_i16(out);
        if n == 0 {
            return 0;
        }
        if let Some(amb) = self.ambient.as_mut() {
            if self.amb_buf.len() < n {
                self.amb_buf.resize(n, 0);
            }
            let an = amb.read_stereo_i16(&mut self.amb_buf[..n]);
            let g = self.amb_gain;
            for i in 0..an {
                let mixed = (out[i] as f32) + (self.amb_buf[i] as f32) * g;
                out[i] = mixed.clamp(-32768.0, 32767.0) as i16;
            }
        }
        n
    }

    fn is_finished(&self) -> bool {
        self.bgm.is_finished()
    }

    fn current_label(&self) -> Option<String> {
        Some(self.label.clone())
    }

    fn set_looping(&mut self, looping: bool) {
        self.bgm.set_looping(looping);
        if let Some(amb) = self.ambient.as_mut() {
            amb.set_looping(looping);
        }
    }
}

/// Decodes any streaming `PcmSource` on a dedicated background worker thread into a small
/// bounded `sync_channel` of stereo PCM chunks so `audio.pump()` on the main thread spends
/// `< 0.05 ms/frame` instead of 3-5 ms decoding dual Ogg Vorbis streams on RK3326 Core 0.
struct ThreadedPcmSource {
    rx: mpsc::Receiver<Vec<i16>>,
    cur: Vec<i16>,
    cur_pos: usize,
    finished: bool,
    label: Option<String>,
}

impl ThreadedPcmSource {
    fn spawn(mut inner: Box<dyn PcmSource + Send>) -> Self {
        let label = inner.current_label();
        let (tx, rx) = mpsc::sync_channel::<Vec<i16>>(4);
        let _ = std::thread::Builder::new()
            .name("opend3-ogg-stream".into())
            .spawn(move || {
                const CHUNK_SAMPLES: usize = 4096;
                loop {
                    let mut buf = vec![0i16; CHUNK_SAMPLES];
                    let n = inner.read_stereo_i16(&mut buf);
                    if n == 0 {
                        break;
                    }
                    buf.truncate(n);
                    if tx.send(buf).is_err() {
                        break;
                    }
                }
            });
        Self {
            rx,
            cur: Vec::new(),
            cur_pos: 0,
            finished: false,
            label,
        }
    }
}

impl PcmSource for ThreadedPcmSource {
    fn read_stereo_i16(&mut self, out: &mut [i16]) -> usize {
        let mut written = 0usize;
        while written < out.len() {
            if self.cur_pos < self.cur.len() {
                let avail = self.cur.len() - self.cur_pos;
                let take = avail.min(out.len() - written);
                out[written..written + take]
                    .copy_from_slice(&self.cur[self.cur_pos..self.cur_pos + take]);
                self.cur_pos += take;
                written += take;
                continue;
            }
            match self.rx.try_recv() {
                Ok(chunk) => {
                    self.cur = chunk;
                    self.cur_pos = 0;
                }
                Err(mpsc::TryRecvError::Empty) => {
                    // Worker is decoding the next chunk; pad silence briefly rather than blocking frame render.
                    if written == 0 {
                        out.fill(0);
                        return out.len();
                    }
                    break;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.finished = true;
                    break;
                }
            }
        }
        written
    }

    fn is_finished(&self) -> bool {
        self.finished && self.cur_pos >= self.cur.len()
    }

    fn current_label(&self) -> Option<String> {
        self.label.clone()
    }

    fn set_looping(&mut self, _looping: bool) {}
}

struct LoopingClipSource {
    /// Interleaved stereo `i16` when `mono == false`, or mono `i16` (50% RAM) when `mono == true`.
    samples: Vec<i16>,
    cursor: usize,
    label: String,
    looping: bool,
    mono: bool,
}

impl PcmSource for LoopingClipSource {
    fn read_stereo_i16(&mut self, out: &mut [i16]) -> usize {
        if self.samples.is_empty() {
            return 0;
        }
        let mut written = 0;
        if self.mono {
            let max_frames = out.len() / 2;
            let mut frames = 0;
            while frames < max_frames {
                if self.cursor >= self.samples.len() {
                    if self.looping {
                        self.cursor = 0;
                    } else {
                        break;
                    }
                }
                let s = self.samples[self.cursor];
                self.cursor += 1;
                out[frames * 2] = s;
                out[frames * 2 + 1] = s;
                frames += 1;
            }
            return frames * 2;
        }
        while written < out.len() {
            if self.cursor >= self.samples.len() {
                if self.looping {
                    self.cursor = 0;
                } else {
                    break;
                }
            }
            let avail = (self.samples.len() - self.cursor).min(out.len() - written);
            out[written..written + avail]
                .copy_from_slice(&self.samples[self.cursor..self.cursor + avail]);
            self.cursor += avail;
            written += avail;
        }
        written & !1
    }

    fn is_finished(&self) -> bool {
        self.samples.is_empty() || (!self.looping && self.cursor >= self.samples.len())
    }

    fn current_label(&self) -> Option<String> {
        Some(self.label.clone())
    }

    fn set_looping(&mut self, looping: bool) {
        self.looping = looping;
    }
}

pub fn decode_packed_audio_clip(codec: u8, bytes: &[u8]) -> Result<AudioClip, String> {
    match codec {
        AUDIO_CODEC_FSB5 => {
            let pcm = decode_fsb5_to_pcm_i16(bytes).map_err(|e| e.to_string())?;
            if pcm.samples.is_empty() {
                return Err("FSB5 decoded to 0 samples".into());
            }
            let stereo: Vec<i16> = if pcm.channels <= 1 {
                let mut v = Vec::with_capacity(pcm.samples.len() * 2);
                for &s in &pcm.samples {
                    v.push(s);
                    v.push(s);
                }
                v
            } else if pcm.channels == 2 {
                pcm.samples
            } else {
                let ch = pcm.channels as usize;
                let frames = pcm.samples.len() / ch;
                let mut v = Vec::with_capacity(frames * 2);
                for f in 0..frames {
                    v.push(pcm.samples[f * ch]);
                    v.push(pcm.samples[f * ch + 1]);
                }
                v
            };
            let resampled = if pcm.sample_rate == OUTPUT_SAMPLE_RATE {
                stereo
            } else {
                resample_stereo(&stereo, pcm.sample_rate, OUTPUT_SAMPLE_RATE)
            };
            Ok(AudioClip { samples: resampled })
        }
        AUDIO_CODEC_OGG => decode_ogg_vorbis(bytes),
        other => Err(format!("unsupported packed audio codec {other}")),
    }
}

pub fn clip_rms(clip: &AudioClip) -> f32 {
    if clip.samples.is_empty() {
        return 0.0;
    }
    let sum: f64 = clip
        .samples
        .iter()
        .map(|&s| {
            let f = s as f64 / 32768.0;
            f * f
        })
        .sum();
    (sum / clip.samples.len() as f64).sqrt() as f32
}

/// Headless audio self-test: decode every SFX and BGM entry in `audio.od3aud` and verify
/// non-empty, finite, non-silent PCM.
pub fn verify_audio_pack(pack: &AudioPack) -> Result<usize, String> {
    let keys = pack.keys();
    if keys.is_empty() {
        return Err("audio pack contains 0 entries".into());
    }
    for key in &keys {
        let (codec, raw) = pack.read(key).map_err(|e| format!("{key}: {e}"))?;
        let clip = decode_packed_audio_clip(codec, &raw)
            .map_err(|e| format!("decode `{key}` failed: {e}"))?;
        let rms = clip_rms(&clip);
        if clip.samples.len() < 128 || !rms.is_finite() || rms <= 1e-5 {
            return Err(format!(
                "audio `{key}` produced invalid/silent PCM (samples={}, rms={rms:.6})",
                clip.samples.len()
            ));
        }
        println!(
            "  audio `{key}` codec={codec} raw={}B dur={:.2}s rms={rms:.4}",
            raw.len(),
            clip.duration_secs()
        );
    }
    Ok(keys.len())
}

pub struct GameAudio {
    mixer: AudioMixer,
    current_bgm: String,
    pending_bgm: Option<Receiver<(String, AudioClip)>>,
}

impl GameAudio {
    pub fn disabled() -> Self {
        Self {
            mixer: AudioMixer::disabled(),
            current_bgm: String::new(),
            pending_bgm: None,
        }
    }

    pub fn open(win: &SdlWindow, muted: bool) -> Self {
        let mut mixer = AudioMixer::try_open(win);
        mixer.set_master_volume(0.82);
        mixer.set_music_volume(0.42);
        mixer.set_max_sfx_voices(10);
        if muted && !mixer.is_muted() {
            mixer.toggle_mute(win);
        }
        Self {
            mixer,
            current_bgm: String::new(),
            pending_bgm: None,
        }
    }

    pub fn is_muted(&self) -> bool {
        self.mixer.is_muted()
    }

    pub fn toggle_mute(&mut self, win: &SdlWindow) -> bool {
        self.mixer.toggle_mute(win);
        self.mixer.is_muted()
    }

    pub fn set_area_bgm(&mut self, area_id: &str, pack: Option<&AudioPack>) {
        if !self.mixer.is_active() {
            return;
        }
        let is_outdoor = matches!(
            area_id,
            "town_attack"
                | "tristram"
                | "old_ruins"
                | "weeping_hollow"
                | "festering_woods"
                | "highlands"
        );
        let (key, amb_key, amb_gain) = if is_outdoor {
            ("bgm_tristram", "amb_tristram", 0.36f32)
        } else {
            ("bgm_cathedral", "amb_dungeon", 0.34f32)
        };
        let combined_id = format!("{key}+{amb_key}");
        if self.current_bgm == combined_id {
            return;
        }
        let Some(pack) = pack else { return };
        let Ok((codec, raw)) = pack.read(key) else {
            return;
        };
        self.current_bgm = combined_id.clone();
        let label = combined_id;
        if codec == AUDIO_CODEC_OGG {
            if let Some(bgm_src) = StreamingOggSource::open(raw, key.to_string(), true) {
                let amb_src = pack
                    .read(amb_key)
                    .ok()
                    .filter(|(c, _)| *c == AUDIO_CODEC_OGG)
                    .and_then(|(_, ab)| StreamingOggSource::open(ab, amb_key.to_string(), true));
                let layered = LayeredOggSource {
                    bgm: bgm_src,
                    ambient: amb_src,
                    amb_gain,
                    amb_buf: Vec::new(),
                    label,
                };
                self.pending_bgm = None;
                self.mixer.play_music_source(
                    Box::new(ThreadedPcmSource::spawn(Box::new(layered))),
                    0.44,
                    1.2,
                    None,
                );
                return;
            }
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.pending_bgm = Some(rx);
        let _ = std::thread::Builder::new()
            .name("opend3-bgm-decode".into())
            .spawn(move || {
                if let Ok(mut clip) = decode_packed_audio_clip(codec, &raw) {
                    // In-place mono downmix (halves PCM RAM without double-allocating).
                    let frames = clip.samples.len() / 2;
                    for f in 0..frames {
                        let m = (clip.samples[f * 2] as i32 + clip.samples[f * 2 + 1] as i32) / 2;
                        clip.samples[f] = m as i16;
                    }
                    clip.samples.truncate(frames);
                    clip.samples.shrink_to_fit();
                    let _ = tx.send((label, clip));
                }
            });
    }

    pub fn play_voice_key(&mut self, key: &str, pack: Option<&AudioPack>) {
        if key.is_empty() || !self.mixer.is_active() || self.mixer.is_muted() {
            return;
        }
        let Some(pack) = pack else { return };
        let Ok((codec, raw)) = pack.read(key) else {
            return;
        };
        if let Ok(clip) = decode_packed_audio_clip(codec, &raw) {
            self.mixer.play_voice_clip(clip, 0.95);
        }
    }

    /// Play a non-looping Ogg Vorbis cutscene track via packet-by-packet streaming (0 startup
    /// decode stall and only ~2.6 MiB RAM instead of expanding 163s to full PCM).
    pub fn play_cutscene_ogg(&mut self, ogg_bytes: &[u8]) {
        if ogg_bytes.is_empty() || !self.mixer.is_active() || self.mixer.is_muted() {
            return;
        }
        if let Some(src) =
            StreamingOggSource::open(ogg_bytes.to_vec(), "cutscene".to_string(), false)
        {
            self.current_bgm.clear();
            self.pending_bgm = None;
            self.mixer.play_music_source(
                Box::new(ThreadedPcmSource::spawn(Box::new(src))),
                0.85,
                0.0,
                None,
            );
        }
    }

    /// Silence any active cutscene track immediately before starting normal gameplay BGM.
    pub fn stop_cutscene_audio(&mut self) {
        if !self.mixer.is_active() {
            return;
        }
        self.current_bgm.clear();
        self.pending_bgm = None;
        self.mixer.play_music_source(
            Box::new(LoopingClipSource {
                samples: Vec::new(),
                cursor: 0,
                label: String::new(),
                looping: false,
                mono: true,
            }),
            0.0,
            0.0,
            None,
        );
    }

    pub fn play_events(&mut self, events: &[SoundEvent], pack: Option<&AudioPack>) {
        if !self.mixer.is_active() || self.mixer.is_muted() || events.is_empty() {
            return;
        }
        let Some(pack) = pack else { return };
        for &ev in events.iter().take(6) {
            let (key, gain) = match ev {
                SoundEvent::Cleave => ("sfx_cleave", 0.72),
                SoundEvent::Whirlwind => ("sfx_whirlwind", 0.65),
                SoundEvent::Charge => ("sfx_charge", 0.80),
                SoundEvent::HeroHit => ("sfx_hero_hit", 0.75),
                SoundEvent::MonsterHit { is_skeleton: false } => ("sfx_zombie_hit", 0.55),
                SoundEvent::MonsterHit { is_skeleton: true } => ("sfx_skeleton_hit", 0.45),
                SoundEvent::MonsterDeath { is_skeleton: false } => ("sfx_zombie_death", 0.75),
                SoundEvent::MonsterDeath { is_skeleton: true } => ("sfx_skeleton_death", 0.72),
                SoundEvent::GoldPickup => ("sfx_gold", 0.68),
                SoundEvent::GlobePickup => ("sfx_potion", 0.62),
                SoundEvent::ItemDrop(r) if r >= ItemRarity::Rare => ("sfx_legendary_drop", 0.90),
                SoundEvent::ItemDrop(_) => ("sfx_item_drop", 0.62),
                SoundEvent::ItemPickup => ("sfx_item_drop", 0.60),
                SoundEvent::ItemEquip => ("sfx_item_equip", 0.78),
                SoundEvent::LevelUp => ("sfx_level_up", 0.92),
                SoundEvent::Potion => ("sfx_potion", 0.80),
                SoundEvent::UiOpen => ("sfx_ui_open", 0.65),
                SoundEvent::UiClick => ("sfx_ui_click", 0.55),
                SoundEvent::SkillCast => ("sfx_cleave", 0.62),
                SoundEvent::Summon => ("sfx_level_up", 0.58),
                SoundEvent::BossRoar => ("sfx_boss_roar", 0.92),
                SoundEvent::QuestUpdate => ("sfx_quest_update", 0.85),
                SoundEvent::QuestComplete => ("sfx_quest_complete", 0.95),
                SoundEvent::Footstep => ("sfx_zombie_hit", 0.10),
                SoundEvent::Swing => ("sfx_cleave", 0.24),
                SoundEvent::Dodge => ("sfx_charge", 0.45),
                SoundEvent::GoblinGiggle => ("sfx_goblin_giggle", 0.88),
                SoundEvent::GoblinDeath => ("sfx_goblin_death", 0.92),
            };
            self.mixer.play_cached_with(key, gain, || {
                let (codec, raw) = pack.read(key).ok()?;
                decode_packed_audio_clip(codec, &raw).ok()
            });
        }
    }

    pub fn pump(&mut self, win: &SdlWindow) {
        if let Some(rx) = &self.pending_bgm {
            match rx.try_recv() {
                Ok((label, clip)) => {
                    self.mixer.play_music_source(
                        Box::new(LoopingClipSource {
                            samples: clip.samples,
                            cursor: 0,
                            label,
                            looping: true,
                            mono: true,
                        }),
                        0.42,
                        1.2,
                        None,
                    );
                    self.pending_bgm = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => self.pending_bgm = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        self.mixer.pump(win);
    }
}
