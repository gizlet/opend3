//! Read-only CASC + BLTE + `CoreTOC.dat` archive reader.
//!
//! Only unencrypted BLTE frames (`N` raw and `Z` zlib) are supported; encrypted frames (`E`)
//! return `FormatError::Unsupported` without attempting decryption.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use flate2::read::ZlibDecoder;

use crate::{
    read_i32, read_u16, read_u16_be, read_u32, read_u32_be, FormatError, Result, SnoGroup,
};

const D3_ROOT_SIG: u32 = 0x8007_D0C4;
const D3_DIR_SIG: u32 = 0xEAF1_FE87;
const CORETOC_GROUPS: usize = 70;
const LOCAL_ENTRY_HEADER_SIZE: usize = 30;

#[derive(Clone, Debug)]
pub struct BuildInfo {
    pub branch: String,
    pub version: String,
    pub build_key: String,
    pub cdn_key: String,
    pub tags: String,
}

#[derive(Clone, Copy, Debug)]
struct IdxEntry {
    archive_id: u32,
    offset: u64,
    size: u32,
}

#[derive(Clone, Copy, Debug)]
struct EncEntry {
    ekey9: [u8; 9],
    file_size: u64,
}

#[derive(Default)]
struct DirPackage {
    sno: HashMap<i32, [u8; 16]>,
    sub: Vec<(i32, u32, [u8; 16])>,
    sub_map: HashMap<(i32, u32), [u8; 16]>,
    named: HashMap<String, [u8; 16]>,
}

#[derive(Clone, Debug)]
pub struct TocEntry {
    pub group: i32,
    pub sno_id: i32,
    pub name: String,
}

#[derive(Clone, Debug, Default)]
pub struct GroupStat {
    pub group: i32,
    pub name: &'static str,
    pub count: usize,
    pub uncompressed_bytes: u64,
}

#[derive(Clone, Debug)]
pub struct ArchiveSummary {
    pub build: BuildInfo,
    pub idx_entries: usize,
    pub encoding_entries: usize,
    pub toc_entries: usize,
    pub packages: Vec<String>,
    pub active_locale: Option<String>,
    pub base_sno_count: usize,
    pub base_missing_local: usize,
    pub video_bytes: u64,
    pub locale_bytes: u64,
    pub groups: Vec<GroupStat>,
}

pub struct CascArchive {
    data_dir: PathBuf,
    build: BuildInfo,
    idx: HashMap<[u8; 9], IdxEntry>,
    ck_to_ek: HashMap<[u8; 16], EncEntry>,
    packages: BTreeMap<String, DirPackage>,
    active_locale: Option<String>,
    toc: HashMap<i32, TocEntry>,
    by_name: HashMap<(i32, String), i32>,
    fds: RefCell<HashMap<u32, File>>,
}

impl CascArchive {
    /// Open an unencrypted local CASC installation directory containing `.build.info` and `Data/`.
    pub fn open<P: AsRef<Path>>(root: P, preferred_locale: Option<&str>) -> Result<Self> {
        let root = root.as_ref();
        let build = parse_build_info(&root.join(".build.info"))?;
        let data_dir = root.join("Data").join("data");
        if !data_dir.is_dir() {
            return Err(FormatError::NotFound(format!(
                "missing Data/data under {}",
                root.display()
            )));
        }
        if build.build_key.len() < 4 {
            return Err(FormatError::Invalid(
                "short Build Key in .build.info".into(),
            ));
        }
        let cfg_path = root
            .join("Data")
            .join("config")
            .join(&build.build_key[0..2])
            .join(&build.build_key[2..4])
            .join(&build.build_key);
        let cfg = parse_kv_config(&cfg_path)?;

        let idx = load_latest_indices(&data_dir)?;
        let fds = RefCell::new(HashMap::new());

        let enc_vals = cfg
            .get("encoding")
            .ok_or_else(|| FormatError::Invalid("missing `encoding` in build config".into()))?;
        let enc_ek_hex = enc_vals
            .get(1)
            .ok_or_else(|| FormatError::Invalid("missing encoding EKey".into()))?;
        let enc_ek = parse_hex16(enc_ek_hex)?;
        let enc_bytes = read_ekey_raw(&data_dir, &idx, &fds, &enc_ek[..9])?;
        let ck_to_ek = parse_encoding(&enc_bytes)?;

        let root_vals = cfg
            .get("root")
            .ok_or_else(|| FormatError::Invalid("missing `root` in build config".into()))?;
        let root_ck = parse_hex16(&root_vals[0])?;
        let root_enc = ck_to_ek
            .get(&root_ck)
            .ok_or_else(|| FormatError::NotFound("root CKey not in encoding table".into()))?;
        let root_bytes = read_ekey_raw(&data_dir, &idx, &fds, &root_enc.ekey9)?;
        let pkg_keys = parse_d3_root(&root_bytes)?;

        let mut packages = BTreeMap::new();
        for (name, ck) in pkg_keys {
            if let Some(enc) = ck_to_ek.get(&ck) {
                if idx.contains_key(&enc.ekey9) {
                    let bytes = read_ekey_raw(&data_dir, &idx, &fds, &enc.ekey9)?;
                    packages.insert(name, parse_d3_dir(&bytes)?);
                }
            }
        }

        let base = packages
            .get("Base")
            .ok_or_else(|| FormatError::NotFound("`Base` package missing locally".into()))?;
        let toc_ck = base
            .named
            .get("CoreTOC.dat")
            .ok_or_else(|| FormatError::NotFound("CoreTOC.dat missing in Base".into()))?;
        let toc_enc = ck_to_ek
            .get(toc_ck)
            .ok_or_else(|| FormatError::NotFound("CoreTOC.dat not in encoding".into()))?;
        let toc_bytes = read_ekey_raw(&data_dir, &idx, &fds, &toc_enc.ekey9)?;
        let (toc, by_name) = parse_core_toc(&toc_bytes)?;

        let active_locale = pick_locale(&packages, preferred_locale);

        Ok(Self {
            data_dir,
            build,
            idx,
            ck_to_ek,
            packages,
            active_locale,
            toc,
            by_name,
            fds,
        })
    }

    pub fn build(&self) -> &BuildInfo {
        &self.build
    }

    pub fn active_locale(&self) -> Option<&str> {
        self.active_locale.as_deref()
    }

    pub fn toc_entry(&self, sno_id: i32) -> Option<&TocEntry> {
        self.toc.get(&sno_id)
    }

    pub fn sno_name(&self, sno_id: i32) -> Option<&str> {
        self.toc.get(&sno_id).map(|e| e.name.as_str())
    }

    pub fn find_sno(&self, group: i32, name: &str) -> Option<i32> {
        self.by_name
            .get(&(group, name.to_ascii_lowercase()))
            .copied()
    }

    pub fn search(&self, group: Option<i32>, query: &str, limit: usize) -> Vec<&TocEntry> {
        let q = query.to_ascii_lowercase();
        let mut hits: Vec<&TocEntry> = self
            .toc
            .values()
            .filter(|e| group.is_none_or(|g| e.group == g))
            .filter(|e| q.is_empty() || e.name.to_ascii_lowercase().contains(&q))
            .collect();
        hits.sort_by(|a, b| a.group.cmp(&b.group).then_with(|| a.name.cmp(&b.name)));
        hits.truncate(limit);
        hits
    }

    pub fn all_in_group(&self, group: i32) -> Vec<&TocEntry> {
        let mut out: Vec<&TocEntry> = self.toc.values().filter(|e| e.group == group).collect();
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }

    pub fn all_toc_entries(&self) -> impl Iterator<Item = &TocEntry> {
        self.toc.values()
    }

    /// Read an SNO payload directly from `Base` (skipping locale overrides).
    pub fn read_sno_base(&self, sno_id: i32) -> Result<Vec<u8>> {
        let base = &self.packages["Base"];
        let ck = base
            .sno
            .get(&sno_id)
            .ok_or_else(|| FormatError::NotFound(format!("SNO {sno_id} not in Base")))?;
        self.read_ckey(ck)
    }

    /// Read a sub-entry `(sno_id, fid)` (e.g. a `SoundBank` sample), preferring active locale.
    pub fn read_sub(&self, sno_id: i32, fid: u32) -> Result<Vec<u8>> {
        if let Some(loc) = &self.active_locale {
            if let Some(pkg) = self.packages.get(loc) {
                if let Some(ck) = pkg.sub_map.get(&(sno_id, fid)) {
                    if let Ok(bytes) = self.read_ckey(ck) {
                        return Ok(bytes);
                    }
                }
            }
        }
        self.read_sub_base(sno_id, fid)
    }

    pub fn read_sub_base(&self, sno_id: i32, fid: u32) -> Result<Vec<u8>> {
        let base = &self.packages["Base"];
        let ck = base
            .sub_map
            .get(&(sno_id, fid))
            .ok_or_else(|| FormatError::NotFound(format!("sub ({sno_id}, {fid}) not in Base")))?;
        self.read_ckey(ck)
    }

    pub fn has_sub(&self, sno_id: i32, fid: u32) -> bool {
        if let Some(loc) = &self.active_locale {
            if self
                .packages
                .get(loc)
                .is_some_and(|p| p.sub_map.contains_key(&(sno_id, fid)))
            {
                return true;
            }
        }
        self.packages
            .get("Base")
            .is_some_and(|p| p.sub_map.contains_key(&(sno_id, fid)))
    }

    /// Read an SNO payload, preferring the active locale package when present, else `Base`.
    pub fn read_sno(&self, sno_id: i32) -> Result<Vec<u8>> {
        if let Some(loc) = &self.active_locale {
            if let Some(pkg) = self.packages.get(loc) {
                if let Some(ck) = pkg.sno.get(&sno_id) {
                    if let Ok(bytes) = self.read_ckey(ck) {
                        return Ok(bytes);
                    }
                }
            }
        }
        let base = &self.packages["Base"];
        let ck = base
            .sno
            .get(&sno_id)
            .ok_or_else(|| FormatError::NotFound(format!("SNO {sno_id} not in archive")))?;
        self.read_ckey(ck)
    }

    pub fn read_named(&self, package: &str, name: &str) -> Result<Vec<u8>> {
        let pkg = self
            .packages
            .get(package)
            .ok_or_else(|| FormatError::NotFound(format!("package {package} not present")))?;
        let ck = pkg
            .named
            .get(name)
            .ok_or_else(|| FormatError::NotFound(format!("{package}/{name} not found")))?;
        self.read_ckey(ck)
    }

    /// List all locally-present named files `(package, path, uncompressed_size)` across packages.
    pub fn list_named(&self) -> Vec<(String, String, u64)> {
        let mut out = Vec::new();
        for (pname, pkg) in &self.packages {
            for (nm, ck) in &pkg.named {
                if let Some(enc) = self.ck_to_ek.get(ck) {
                    if self.idx.contains_key(&enc.ekey9) {
                        out.push((pname.clone(), nm.clone(), enc.file_size));
                    }
                }
            }
        }
        out
    }

    fn read_ckey(&self, ck: &[u8; 16]) -> Result<Vec<u8>> {
        let enc = self
            .ck_to_ek
            .get(ck)
            .ok_or_else(|| FormatError::NotFound("CKey missing from encoding".into()))?;
        read_ekey_raw(&self.data_dir, &self.idx, &self.fds, &enc.ekey9)
    }

    pub fn summary(&self) -> ArchiveSummary {
        let base = &self.packages["Base"];
        let mut counts: BTreeMap<i32, usize> = BTreeMap::new();
        let mut sizes: BTreeMap<i32, u64> = BTreeMap::new();
        let mut missing = 0usize;

        for (&sid, ck) in &base.sno {
            let g = self.toc.get(&sid).map_or(-1, |e| e.group);
            *counts.entry(g).or_default() += 1;
            if let Some(enc) = self.ck_to_ek.get(ck) {
                if self.idx.contains_key(&enc.ekey9) {
                    *sizes.entry(g).or_default() += enc.file_size;
                } else {
                    missing += 1;
                }
            }
        }
        for &(sid, _, ref ck) in &base.sub {
            let g = self.toc.get(&sid).map_or(-1, |e| e.group);
            if let Some(enc) = self.ck_to_ek.get(ck) {
                if self.idx.contains_key(&enc.ekey9) {
                    *sizes.entry(g).or_default() += enc.file_size;
                }
            }
        }

        let mut video_bytes = 0u64;
        for pkg in self.packages.values() {
            for (nm, ck) in &pkg.named {
                let lower = nm.to_ascii_lowercase();
                if lower.ends_with(".ogv") || lower.ends_with(".bik") || lower.ends_with(".mp4") {
                    if let Some(enc) = self.ck_to_ek.get(ck) {
                        if self.idx.contains_key(&enc.ekey9) {
                            video_bytes += enc.file_size;
                        }
                    }
                }
            }
        }

        let locale_bytes = self
            .active_locale
            .as_deref()
            .and_then(|l| self.packages.get(l))
            .map(|pkg| {
                pkg.sno
                    .values()
                    .chain(pkg.sub.iter().map(|(_, _, ck)| ck))
                    .filter_map(|ck| self.ck_to_ek.get(ck))
                    .filter(|enc| self.idx.contains_key(&enc.ekey9))
                    .map(|enc| enc.file_size)
                    .sum()
            })
            .unwrap_or(0);

        let mut groups: Vec<GroupStat> = counts
            .into_iter()
            .map(|(g, count)| GroupStat {
                group: g,
                name: SnoGroup::name_from_id(g),
                count,
                uncompressed_bytes: sizes.get(&g).copied().unwrap_or(0),
            })
            .collect();
        groups.sort_by_key(|a| std::cmp::Reverse(a.uncompressed_bytes));

        ArchiveSummary {
            build: self.build.clone(),
            idx_entries: self.idx.len(),
            encoding_entries: self.ck_to_ek.len(),
            toc_entries: self.toc.len(),
            packages: self.packages.keys().cloned().collect(),
            active_locale: self.active_locale.clone(),
            base_sno_count: base.sno.len(),
            base_missing_local: missing,
            video_bytes,
            locale_bytes,
            groups,
        }
    }
}

fn pick_locale(packages: &BTreeMap<String, DirPackage>, preferred: Option<&str>) -> Option<String> {
    if let Some(pref) = preferred {
        if let Some(k) = packages.keys().find(|k| k.eq_ignore_ascii_case(pref)) {
            return Some(k.clone());
        }
    }
    for cand in [
        "zhCN", "enUS", "zhTW", "enGB", "jaJP", "koKR", "deDE", "frFR", "esES", "ruRU",
    ] {
        if packages.contains_key(cand) {
            return Some(cand.to_string());
        }
    }
    packages
        .keys()
        .find(|k| !matches!(k.as_str(), "Base" | "Mac" | "Windows" | "Core"))
        .cloned()
}

fn parse_build_info(path: &Path) -> Result<BuildInfo> {
    let text = fs::read_to_string(path)?;
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let header = lines
        .next()
        .ok_or_else(|| FormatError::Invalid("empty .build.info".into()))?;
    let cols: Vec<&str> = header
        .split('|')
        .map(|c| c.split('!').next().unwrap_or(c))
        .collect();
    let mut fallback = None;
    for line in lines {
        let vals: Vec<&str> = line.split('|').collect();
        let get = |name: &str| -> String {
            cols.iter()
                .position(|&c| c == name)
                .and_then(|i| vals.get(i))
                .copied()
                .unwrap_or("")
                .to_string()
        };
        let info = BuildInfo {
            branch: get("Branch"),
            version: get("Version"),
            build_key: get("Build Key"),
            cdn_key: get("CDN Key"),
            tags: get("Tags"),
        };
        if get("Active") == "1" {
            return Ok(info);
        }
        if fallback.is_none() {
            fallback = Some(info);
        }
    }
    fallback.ok_or_else(|| FormatError::Invalid("no rows in .build.info".into()))
}

fn parse_kv_config(path: &Path) -> Result<HashMap<String, Vec<String>>> {
    let text = fs::read_to_string(path)?;
    let mut map = HashMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            map.insert(
                k.trim().to_string(),
                v.split_whitespace().map(|s| s.to_string()).collect(),
            );
        }
    }
    Ok(map)
}

fn parse_hex16(s: &str) -> Result<[u8; 16]> {
    let s = s.trim();
    if s.len() != 32 {
        return Err(FormatError::Invalid(format!(
            "expected 32 hex chars, got {}",
            s.len()
        )));
    }
    let mut out = [0u8; 16];
    for i in 0..16 {
        out[i] = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16)
            .map_err(|_| FormatError::Invalid(format!("bad hex in {s}")))?;
    }
    Ok(out)
}

fn load_latest_indices(data_dir: &Path) -> Result<HashMap<[u8; 9], IdxEntry>> {
    let mut latest: HashMap<u8, (u32, PathBuf)> = HashMap::new();
    for entry in fs::read_dir(data_dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if name.len() == 14 && name.ends_with(".idx") {
            let Ok(bucket) = u8::from_str_radix(&name[0..2], 16) else {
                continue;
            };
            let Ok(ver) = u32::from_str_radix(&name[2..10], 16) else {
                continue;
            };
            match latest.get(&bucket) {
                Some(&(prev, _)) if prev >= ver => {}
                _ => {
                    latest.insert(bucket, (ver, entry.path()));
                }
            }
        }
    }
    if latest.is_empty() {
        return Err(FormatError::NotFound("no .idx files in Data/data".into()));
    }

    let mut idx = HashMap::with_capacity(300_000);
    for (_, path) in latest.into_values() {
        let raw = fs::read(&path)?;
        if raw.len() < 0x20 {
            continue;
        }
        let hdr_size = read_u32(&raw, 0)? as usize;
        let _ver = read_u16(&raw, 8)?;
        let size_bytes = raw[12] as usize;
        let off_bytes = raw[13] as usize;
        let key_bytes = raw[14] as usize;
        let off_bits = raw[15] as u32;
        if key_bytes < 9 || off_bytes > 8 || size_bytes > 8 {
            return Err(FormatError::Unsupported(format!(
                "unexpected .idx widths key={key_bytes} off={off_bytes} size={size_bytes}"
            )));
        }
        let pos = (8 + hdr_size + 15) & !15;
        let entries_size = read_u32(&raw, pos)? as usize;
        let start = pos + 8;
        let stride = key_bytes + off_bytes + size_bytes;
        let count = entries_size / stride;
        let off_mask = (1u64 << off_bits) - 1;
        for i in 0..count {
            let o = start + i * stride;
            if o + stride > raw.len() {
                break;
            }
            let mut key = [0u8; 9];
            key.copy_from_slice(&raw[o..o + 9]);
            let mut val = 0u64;
            for &b in &raw[o + key_bytes..o + key_bytes + off_bytes] {
                val = (val << 8) | (b as u64);
            }
            let mut sz = 0u64;
            for (bi, &b) in raw[o + key_bytes + off_bytes..o + stride]
                .iter()
                .enumerate()
            {
                sz |= (b as u64) << (bi * 8);
            }
            idx.insert(
                key,
                IdxEntry {
                    archive_id: (val >> off_bits) as u32,
                    offset: val & off_mask,
                    size: sz as u32,
                },
            );
        }
    }
    Ok(idx)
}

fn read_ekey_raw(
    data_dir: &Path,
    idx: &HashMap<[u8; 9], IdxEntry>,
    fds: &RefCell<HashMap<u32, File>>,
    ekey9: &[u8],
) -> Result<Vec<u8>> {
    let mut key = [0u8; 9];
    key.copy_from_slice(&ekey9[..9]);
    let entry = *idx
        .get(&key)
        .ok_or_else(|| FormatError::NotFound("EKey not present in local .idx".into()))?;
    if (entry.size as usize) < LOCAL_ENTRY_HEADER_SIZE + 8 {
        return Err(FormatError::Invalid(
            "CASC entry shorter than header".into(),
        ));
    }
    let mut blob = vec![0u8; entry.size as usize];
    {
        let mut map = fds.borrow_mut();
        let file = match map.entry(entry.archive_id) {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(e) => {
                let p = data_dir.join(format!("data.{:03}", entry.archive_id));
                e.insert(File::open(p)?)
            }
        };
        file.seek(SeekFrom::Start(entry.offset))?;
        file.read_exact(&mut blob)?;
    }
    decode_blte(&blob[LOCAL_ENTRY_HEADER_SIZE..])
}

/// Decode an unencrypted BLTE frame (`N` raw, `Z` zlib).
pub fn decode_blte(body: &[u8]) -> Result<Vec<u8>> {
    if body.len() < 8 || &body[0..4] != b"BLTE" {
        return Err(FormatError::Invalid("missing BLTE magic".into()));
    }
    let hdr_size = read_u32_be(body, 4)? as usize;
    let mut out = Vec::new();
    if hdr_size == 0 {
        decode_blte_chunk(&body[8..], &mut out)?;
        return Ok(out);
    }
    if body.len() < 12 || body[8] != 0x0F {
        return Err(FormatError::Invalid("invalid BLTE extended header".into()));
    }
    let n_chunks = ((body[9] as usize) << 16) | ((body[10] as usize) << 8) | (body[11] as usize);
    let table_end = 12 + n_chunks * 24;
    if table_end > body.len() || table_end > hdr_size {
        return Err(FormatError::Invalid(
            "BLTE chunk table out of bounds".into(),
        ));
    }
    let mut total_decomp = 0usize;
    let mut metas = Vec::with_capacity(n_chunks);
    for i in 0..n_chunks {
        let off = 12 + i * 24;
        let csz = read_u32_be(body, off)? as usize;
        let dsz = read_u32_be(body, off + 4)? as usize;
        total_decomp = total_decomp.saturating_add(dsz);
        metas.push(csz);
    }
    out.reserve(total_decomp);
    let mut pos = hdr_size;
    for csz in metas {
        let end = pos
            .checked_add(csz)
            .ok_or_else(|| FormatError::Invalid("BLTE chunk offset overflow".into()))?;
        let chunk = body
            .get(pos..end)
            .ok_or_else(|| FormatError::Invalid("BLTE chunk out of bounds".into()))?;
        decode_blte_chunk(chunk, &mut out)?;
        pos = end;
    }
    Ok(out)
}

fn decode_blte_chunk(chunk: &[u8], out: &mut Vec<u8>) -> Result<()> {
    let (&mode, payload) = chunk
        .split_first()
        .ok_or_else(|| FormatError::Invalid("empty BLTE chunk".into()))?;
    match mode {
        b'N' => out.extend_from_slice(payload),
        b'Z' => {
            let mut dec = ZlibDecoder::new(payload);
            dec.read_to_end(out)?;
        }
        b'E' => {
            return Err(FormatError::Unsupported(
                "encrypted BLTE chunk ('E') is not supported".into(),
            ));
        }
        other => {
            return Err(FormatError::Unsupported(format!(
                "unsupported BLTE chunk mode 0x{other:02x}"
            )));
        }
    }
    Ok(())
}

fn parse_encoding(enc: &[u8]) -> Result<HashMap<[u8; 16], EncEntry>> {
    if enc.len() < 22 || &enc[0..2] != b"EN" {
        return Err(FormatError::Invalid(
            "missing EN magic in encoding file".into(),
        ));
    }
    let ck_len = enc[3] as usize;
    let ek_len = enc[4] as usize;
    if ck_len != 16 || ek_len < 9 {
        return Err(FormatError::Unsupported(format!(
            "unsupported encoding key sizes ck={ck_len} ek={ek_len}"
        )));
    }
    let c_page_kb = read_u16_be(enc, 5)? as usize;
    let c_page_cnt = read_u32_be(enc, 9)? as usize;
    let espec_sz = read_u32_be(enc, 18)? as usize;
    let c_page_sz = c_page_kb * 1024;
    let c_data_off = 22 + espec_sz + c_page_cnt * (ck_len + 16);

    let mut map = HashMap::with_capacity(c_page_cnt * 100);
    for pi in 0..c_page_cnt {
        let mut p = c_data_off + pi * c_page_sz;
        let end = (p + c_page_sz).min(enc.len());
        while p < end {
            let key_cnt = enc[p] as usize;
            if key_cnt == 0 {
                break;
            }
            let entry_len = 6 + ck_len + key_cnt * ek_len;
            if p + entry_len > end {
                break;
            }
            let mut file_size = 0u64;
            for &b in &enc[p + 1..p + 6] {
                file_size = (file_size << 8) | (b as u64);
            }
            let mut ck = [0u8; 16];
            ck.copy_from_slice(&enc[p + 6..p + 22]);
            let mut ekey9 = [0u8; 9];
            ekey9.copy_from_slice(&enc[p + 22..p + 31]);
            map.insert(ck, EncEntry { ekey9, file_size });
            p += entry_len;
        }
    }
    Ok(map)
}

fn parse_d3_root(raw: &[u8]) -> Result<Vec<(String, [u8; 16])>> {
    if read_u32(raw, 0)? != D3_ROOT_SIG {
        return Err(FormatError::Invalid("bad D3 root signature".into()));
    }
    let cnt = read_u32(raw, 4)? as usize;
    let mut p = 8;
    let mut out = Vec::with_capacity(cnt);
    for _ in 0..cnt {
        if p + 16 > raw.len() {
            return Err(FormatError::Invalid("truncated D3 root entry".into()));
        }
        let mut ck = [0u8; 16];
        ck.copy_from_slice(&raw[p..p + 16]);
        p += 16;
        let nul = raw[p..]
            .iter()
            .position(|&b| b == 0)
            .ok_or_else(|| FormatError::Invalid("unterminated root package name".into()))?;
        let name = String::from_utf8_lossy(&raw[p..p + nul]).into_owned();
        p += nul + 1;
        out.push((name, ck));
    }
    Ok(out)
}

fn parse_d3_dir(raw: &[u8]) -> Result<DirPackage> {
    if read_u32(raw, 0)? != D3_DIR_SIG {
        return Err(FormatError::Invalid("bad D3 directory signature".into()));
    }
    let mut p = 4;
    let n_sno = read_u32(raw, p)? as usize;
    p += 4;
    let mut sno = HashMap::with_capacity(n_sno);
    for _ in 0..n_sno {
        let mut ck = [0u8; 16];
        ck.copy_from_slice(
            raw.get(p..p + 16)
                .ok_or_else(|| FormatError::Invalid("truncated dir SNO entry".into()))?,
        );
        let sid = read_i32(raw, p + 16)?;
        sno.insert(sid, ck);
        p += 20;
    }
    let n_sub = read_u32(raw, p)? as usize;
    p += 4;
    let mut sub = Vec::with_capacity(n_sub);
    let mut sub_map = HashMap::with_capacity(n_sub);
    for _ in 0..n_sub {
        let mut ck = [0u8; 16];
        ck.copy_from_slice(
            raw.get(p..p + 16)
                .ok_or_else(|| FormatError::Invalid("truncated dir sub entry".into()))?,
        );
        let sid = read_i32(raw, p + 16)?;
        let fid = read_u32(raw, p + 20)?;
        sub.push((sid, fid, ck));
        sub_map.insert((sid, fid), ck);
        p += 24;
    }
    let n_named = read_u32(raw, p)? as usize;
    p += 4;
    let mut named = HashMap::with_capacity(n_named);
    for _ in 0..n_named {
        let mut ck = [0u8; 16];
        ck.copy_from_slice(
            raw.get(p..p + 16)
                .ok_or_else(|| FormatError::Invalid("truncated dir named entry".into()))?,
        );
        p += 16;
        let nul = raw[p..]
            .iter()
            .position(|&b| b == 0)
            .ok_or_else(|| FormatError::Invalid("unterminated dir named entry".into()))?;
        let name = String::from_utf8_lossy(&raw[p..p + nul]).into_owned();
        p += nul + 1;
        named.insert(name, ck);
    }
    Ok(DirPackage {
        sno,
        sub,
        sub_map,
        named,
    })
}

type ParsedToc = (HashMap<i32, TocEntry>, HashMap<(i32, String), i32>);

fn parse_core_toc(raw: &[u8]) -> Result<ParsedToc> {
    let base_off = CORETOC_GROUPS * 12 + 4;
    if raw.len() < base_off {
        return Err(FormatError::Invalid("CoreTOC.dat too short".into()));
    }
    let mut toc = HashMap::with_capacity(220_000);
    let mut by_name = HashMap::with_capacity(220_000);
    for gi in 0..CORETOC_GROUPS {
        let count = read_u32(raw, gi * 4)? as usize;
        let offset = read_u32(raw, CORETOC_GROUPS * 4 + gi * 4)? as usize;
        if count == 0 {
            continue;
        }
        let entries_start = base_off + offset;
        let str_base = entries_start + count * 12;
        for j in 0..count {
            let ep = entries_start + j * 12;
            let group = read_i32(raw, ep)?;
            let sno_id = read_i32(raw, ep + 4)?;
            let name_off = read_u32(raw, ep + 8)? as usize;
            let sp = str_base + name_off;
            if sp >= raw.len() {
                return Err(FormatError::Invalid(
                    "CoreTOC name offset out of bounds".into(),
                ));
            }
            let nul = raw[sp..]
                .iter()
                .position(|&b| b == 0)
                .unwrap_or(raw.len() - sp);
            let name = String::from_utf8_lossy(&raw[sp..sp + nul]).into_owned();
            by_name.insert((group, name.to_ascii_lowercase()), sno_id);
            toc.insert(
                sno_id,
                TocEntry {
                    group,
                    sno_id,
                    name,
                },
            );
        }
    }
    Ok((toc, by_name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{write::ZlibEncoder, Compression};
    use std::io::Write;

    #[test]
    fn blte_decodes_raw_and_zlib_and_rejects_encrypted() {
        let mut raw_frame = b"BLTE\x00\x00\x00\x00Nhello".to_vec();
        assert_eq!(decode_blte(&raw_frame).unwrap(), b"hello");

        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        enc.write_all(b"world").unwrap();
        let z = enc.finish().unwrap();
        raw_frame.truncate(8);
        raw_frame.push(b'Z');
        raw_frame.extend_from_slice(&z);
        assert_eq!(decode_blte(&raw_frame).unwrap(), b"world");

        let enc_frame = b"BLTE\x00\x00\x00\x00Esecret";
        assert!(matches!(
            decode_blte(enc_frame),
            Err(FormatError::Unsupported(_))
        ));
    }
}
