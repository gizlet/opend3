//! Zero-dependency JSON manifest (`<output>/.opend3/pack.json`) for packed handheld datasets.

use std::fs;
use std::path::{Path, PathBuf};

use crate::archive::{
    PACK_DIR_NAME, PACK_FORMAT_VERSION, PACK_MANIFEST_FILE, PACK_MIN_READ_VERSION,
};

#[derive(Clone, Debug, PartialEq)]
pub struct PackManifest {
    pub version: u32,
    pub mode: String,
    pub profile: String,
    pub locale: String,
    pub source_branch: String,
    pub source_version: String,
    pub max_tex: u32,
    pub lightmap_max: u32,
    pub floor_tex: u32,
    pub qem_ratio: f32,
    pub areas: Vec<String>,
    pub appearance_count: usize,
    pub clip_count: usize,
    pub monster_count: usize,
    pub item_count: usize,
    pub audio_count: usize,
    pub texture_count: usize,
    pub baked_floor_count: usize,
    pub tris_before: usize,
    pub tris_after: usize,
    pub batches_before: usize,
    pub batches_after: usize,
    pub textures_bytes: u64,
    pub world_bytes: u64,
    pub catalog_bytes: u64,
    pub audio_bytes: u64,
    pub total_bytes: u64,
}

/// Acts of a split pack set: `<data_dir>/act<N>/.opend3/pack.json`, ascending.
pub fn act_pack_dirs<P: AsRef<Path>>(data_dir: P) -> Vec<(u8, PathBuf)> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(data_dir.as_ref()) else {
        return out;
    };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let Some(n) = name.strip_prefix("act").and_then(|n| n.parse::<u8>().ok()) else {
            continue;
        };
        if (1..=5).contains(&n) && name == format!("act{n}") && find_pack_dir(e.path()).is_some() {
            out.push((n, e.path()));
        }
    }
    out.sort();
    out
}

pub fn find_pack_dir<P: AsRef<Path>>(data_dir: P) -> Option<PathBuf> {
    let dir = data_dir.as_ref().join(PACK_DIR_NAME);
    if dir.join(PACK_MANIFEST_FILE).is_file() {
        Some(dir)
    } else {
        None
    }
}

impl PackManifest {
    pub fn to_json(&self) -> String {
        let areas_json: Vec<String> = self
            .areas
            .iter()
            .map(|a| format!("\"{}\"", escape_json(a)))
            .collect();
        format!(
            "{{\n  \
               \"version\": {},\n  \
               \"mode\": \"{}\",\n  \
               \"profile\": \"{}\",\n  \
               \"locale\": \"{}\",\n  \
               \"source_branch\": \"{}\",\n  \
               \"source_version\": \"{}\",\n  \
               \"max_tex\": {},\n  \
               \"lightmap_max\": {},\n  \
               \"floor_tex\": {},\n  \
               \"qem_ratio\": {:.4},\n  \
               \"areas\": [{}],\n  \
               \"appearance_count\": {},\n  \
               \"clip_count\": {},\n  \
               \"monster_count\": {},\n  \
               \"item_count\": {},\n  \
               \"audio_count\": {},\n  \
               \"texture_count\": {},\n  \
               \"baked_floor_count\": {},\n  \
               \"tris_before\": {},\n  \
               \"tris_after\": {},\n  \
               \"batches_before\": {},\n  \
               \"batches_after\": {},\n  \
               \"textures_bytes\": {},\n  \
               \"world_bytes\": {},\n  \
               \"catalog_bytes\": {},\n  \
               \"audio_bytes\": {},\n  \
               \"total_bytes\": {}\n\
             }}\n",
            self.version,
            escape_json(&self.mode),
            escape_json(&self.profile),
            escape_json(&self.locale),
            escape_json(&self.source_branch),
            escape_json(&self.source_version),
            self.max_tex,
            self.lightmap_max,
            self.floor_tex,
            self.qem_ratio,
            areas_json.join(", "),
            self.appearance_count,
            self.clip_count,
            self.monster_count,
            self.item_count,
            self.audio_count,
            self.texture_count,
            self.baked_floor_count,
            self.tris_before,
            self.tris_after,
            self.batches_before,
            self.batches_after,
            self.textures_bytes,
            self.world_bytes,
            self.catalog_bytes,
            self.audio_bytes,
            self.total_bytes,
        )
    }

    pub fn write_to_file<P: AsRef<Path>>(&self, path: P) -> Result<(), String> {
        fs::write(path.as_ref(), self.to_json())
            .map_err(|e| format!("failed to write {}: {e}", path.as_ref().display()))
    }

    pub fn read_from_file<P: AsRef<Path>>(path: P) -> Result<Self, String> {
        let text = fs::read_to_string(path.as_ref())
            .map_err(|e| format!("failed to read {}: {e}", path.as_ref().display()))?;
        Self::from_json(&text)
    }

    pub fn from_json(text: &str) -> Result<Self, String> {
        let version = parse_u64_field(text, "version")? as u32;
        if !(PACK_MIN_READ_VERSION..=PACK_FORMAT_VERSION).contains(&version) {
            return Err(format!("unsupported pack.json version {version}"));
        }
        Ok(Self {
            version,
            mode: parse_str_field(text, "mode")?,
            profile: parse_str_field(text, "profile")?,
            locale: parse_str_field(text, "locale").unwrap_or_default(),
            source_branch: parse_str_field(text, "source_branch").unwrap_or_default(),
            source_version: parse_str_field(text, "source_version").unwrap_or_default(),
            max_tex: parse_u64_field(text, "max_tex").unwrap_or(256) as u32,
            lightmap_max: parse_u64_field(text, "lightmap_max").unwrap_or(512) as u32,
            floor_tex: parse_u64_field(text, "floor_tex").unwrap_or(1024) as u32,
            qem_ratio: parse_f32_field(text, "qem_ratio").unwrap_or(1.0),
            areas: parse_str_array_field(text, "areas").unwrap_or_default(),
            appearance_count: parse_u64_field(text, "appearance_count").unwrap_or(0) as usize,
            clip_count: parse_u64_field(text, "clip_count").unwrap_or(0) as usize,
            monster_count: parse_u64_field(text, "monster_count").unwrap_or(0) as usize,
            item_count: parse_u64_field(text, "item_count").unwrap_or(0) as usize,
            audio_count: parse_u64_field(text, "audio_count").unwrap_or(0) as usize,
            texture_count: parse_u64_field(text, "texture_count").unwrap_or(0) as usize,
            baked_floor_count: parse_u64_field(text, "baked_floor_count").unwrap_or(0) as usize,
            tris_before: parse_u64_field(text, "tris_before").unwrap_or(0) as usize,
            tris_after: parse_u64_field(text, "tris_after").unwrap_or(0) as usize,
            batches_before: parse_u64_field(text, "batches_before").unwrap_or(0) as usize,
            batches_after: parse_u64_field(text, "batches_after").unwrap_or(0) as usize,
            textures_bytes: parse_u64_field(text, "textures_bytes").unwrap_or(0),
            world_bytes: parse_u64_field(text, "world_bytes").unwrap_or(0),
            catalog_bytes: parse_u64_field(text, "catalog_bytes").unwrap_or(0),
            audio_bytes: parse_u64_field(text, "audio_bytes").unwrap_or(0),
            total_bytes: parse_u64_field(text, "total_bytes").unwrap_or(0),
        })
    }
}

fn escape_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

fn find_value<'a>(text: &'a str, key: &str) -> Result<&'a str, String> {
    let needle = format!("\"{key}\"");
    let pos = text
        .find(&needle)
        .ok_or_else(|| format!("pack.json missing key `{key}`"))?;
    let rest = &text[pos + needle.len()..];
    let colon = rest
        .find(':')
        .ok_or_else(|| format!("pack.json malformed entry `{key}`"))?;
    Ok(rest[colon + 1..].trim_start())
}

fn parse_str_field(text: &str, key: &str) -> Result<String, String> {
    let v = find_value(text, key)?;
    let (s, _) = read_json_string(v)?;
    Ok(s)
}

fn parse_u64_field(text: &str, key: &str) -> Result<u64, String> {
    let v = find_value(text, key)?;
    let end = v.find(|c: char| !c.is_ascii_digit()).unwrap_or(v.len());
    v[..end]
        .parse::<u64>()
        .map_err(|_| format!("pack.json invalid integer for `{key}`"))
}

fn parse_f32_field(text: &str, key: &str) -> Result<f32, String> {
    let v = find_value(text, key)?;
    let end = v
        .find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E')))
        .unwrap_or(v.len());
    v[..end]
        .parse::<f32>()
        .map_err(|_| format!("pack.json invalid float for `{key}`"))
}

fn parse_str_array_field(text: &str, key: &str) -> Result<Vec<String>, String> {
    let mut v = find_value(text, key)?;
    if !v.starts_with('[') {
        return Err(format!("pack.json expected array for `{key}`"));
    }
    v = &v[1..];
    let mut out = Vec::new();
    loop {
        v = v.trim_start();
        if v.starts_with(']') {
            return Ok(out);
        }
        let (s, rest) = read_json_string(v)?;
        out.push(s);
        v = rest.trim_start();
        if let Some(after) = v.strip_prefix(',') {
            v = after;
        } else if v.starts_with(']') {
            return Ok(out);
        } else {
            return Err(format!("pack.json malformed array for `{key}`"));
        }
    }
}

fn read_json_string(v: &str) -> Result<(String, &str), String> {
    let bytes = v.as_bytes();
    if bytes.first() != Some(&b'"') {
        return Err("pack.json expected string".into());
    }
    let mut out = String::new();
    let mut chars = v[1..].char_indices();
    while let Some((i, ch)) = chars.next() {
        match ch {
            '"' => return Ok((out, &v[1 + i + 1..])),
            '\\' => match chars.next().map(|(_, c)| c) {
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some(other) => out.push(other),
                None => return Err("pack.json unterminated escape".into()),
            },
            c => out.push(c),
        }
    }
    Err("pack.json unterminated string".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_roundtrip() {
        let m = PackManifest {
            version: PACK_FORMAT_VERSION,
            mode: "subset".into(),
            profile: "rk3326".into(),
            locale: "zhCN".into(),
            source_branch: "cn".into(),
            source_version: "2.8.1.101167".into(),
            max_tex: 256,
            lightmap_max: 512,
            floor_tex: 1024,
            qem_ratio: 0.55,
            areas: vec!["tristram".into(), "cain".into()],
            appearance_count: 42,
            clip_count: 24,
            monster_count: 4,
            item_count: 80,
            audio_count: 16,
            texture_count: 120,
            baked_floor_count: 16,
            tris_before: 500_000,
            tris_after: 250_000,
            batches_before: 900,
            batches_after: 300,
            textures_bytes: 12_345_678,
            world_bytes: 4_567_890,
            catalog_bytes: 12_345,
            audio_bytes: 2_345_678,
            total_bytes: 19_271_591,
        };
        let got = PackManifest::from_json(&m.to_json()).unwrap();
        assert_eq!(got, m);
    }
}
