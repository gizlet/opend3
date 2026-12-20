//! Zero-dependency Gizlet `.gzla` Schema 1 split-asset staging generator.
//!
//! Produces ready-to-zip `.gzla` staging directories containing:
//! - `asset.json` (`{ "schema": 1, "id": "io.gizlet.opend3", "name": "<name>", "mount": "<mount>" }`)
//! - copied shard payload files
//! - sorted `CHECKSUMS` (lowercase hex SHA-256 of every entry including `asset.json`, LF endings)
//!
//! Zero copyrighted assets are stored in this repository; users invoke `opend3 pack --split-gzla`
//! against their own legally purchased local installation.

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::archive::{
    PACK_AUDIO_FILE, PACK_CATALOG_FILE, PACK_MANIFEST_FILE, PACK_TEXTURES_FILE, PACK_WORLD_FILE,
};
use crate::video::PACK_VIDEO_FILE;

pub const APP_ID: &str = "io.gizlet.opend3";

#[derive(Clone, Debug)]
pub struct GzlaShardReport {
    pub name: String,
    pub mount: String,
    pub stage_dir: PathBuf,
    pub file_count: usize,
    pub total_bytes: u64,
}

/// Emit `.gzla` Schema 1 staging directories beside `pack_dir` (`<out_dir>/gzla/<name>`):
/// the world (`world`, or `act<N>` for one act of a split pack), its audio and videos.
/// A split act mounts under `Data/act<N>/.opend3`, where the runtime discovers it.
pub fn write_split_gzla_stages(
    pack_dir: &Path,
    out_root: &Path,
    act: Option<u8>,
) -> Result<Vec<GzlaShardReport>, String> {
    if act.is_some_and(|a| !(1..=5).contains(&a)) {
        return Err("invalid act number for staging".into());
    }
    let gzla_root = out_root.join("gzla");
    let (prefix, base) = match act {
        Some(a) => (format!("act{a}"), format!("Data/act{a}/.opend3")),
        None => ("world".to_string(), "Data/.opend3".to_string()),
    };
    let world_files: &[&str] = &[
        PACK_MANIFEST_FILE,
        PACK_WORLD_FILE,
        PACK_TEXTURES_FILE,
        PACK_CATALOG_FILE,
    ];
    let mut shards: Vec<(String, String, &[&str])> = vec![
        (prefix.clone(), base.clone(), world_files),
        (
            format!("{prefix}-audio"),
            format!("{base}/audio"),
            &[PACK_AUDIO_FILE],
        ),
    ];
    if pack_dir.join(PACK_VIDEO_FILE).is_file() {
        shards.push((
            format!("{prefix}-videos"),
            format!("{base}/videos"),
            &[PACK_VIDEO_FILE],
        ));
    }

    let mut reports = Vec::with_capacity(shards.len());
    for (name, mount, files) in &shards {
        let (name, mount, files) = (name.as_str(), mount.as_str(), *files);
        let stage = gzla_root.join(name);
        let meta = format!(
            "{{\n  \"schema\": 1,\n  \"id\": \"{APP_ID}\",\n  \"name\": \"{name}\",\n  \"mount\": \"{mount}\"\n}}\n"
        );
        for fname in files {
            if !pack_dir.join(fname).is_file() {
                return Err(format!("missing required file for {name}: {fname}"));
            }
        }
        if stage.exists() {
            let own_stage = !stage.is_symlink()
                && fs::read_to_string(stage.join("asset.json")).is_ok_and(|s| s == meta)
                && fs::read_dir(&stage).is_ok_and(|mut entries| {
                    entries.all(|entry| {
                        entry.is_ok_and(|f| {
                            let filename = f.file_name();
                            let file = filename.to_string_lossy();
                            f.file_type().is_ok_and(|ty| ty.is_file())
                                && (matches!(file.as_ref(), "asset.json" | "CHECKSUMS")
                                    || files.contains(&file.as_ref()))
                        })
                    })
                });
            if !own_stage {
                return Err(format!(
                    "{} contains unrelated files or different stage metadata",
                    stage.display()
                ));
            }
            fs::remove_dir_all(&stage)
                .map_err(|e| format!("failed to clean {}: {e}", stage.display()))?;
        }
        fs::create_dir_all(&stage)
            .map_err(|e| format!("failed to create {}: {e}", stage.display()))?;

        let mut rel_entries: Vec<(String, PathBuf)> = Vec::new();
        let meta_path = stage.join("asset.json");
        fs::write(&meta_path, meta.as_bytes())
            .map_err(|e| format!("failed to write {}: {e}", meta_path.display()))?;
        rel_entries.push(("asset.json".to_string(), meta_path));

        let mut total_bytes = meta.len() as u64;
        for &fname in files.iter() {
            let src = pack_dir.join(fname);
            let dst = stage.join(fname);
            let n = fs::copy(&src, &dst).map_err(|e| {
                format!("failed to copy {} -> {}: {e}", src.display(), dst.display())
            })?;
            total_bytes += n;
            rel_entries.push((fname.to_string(), dst));
        }

        rel_entries.sort_by(|a, b| a.0.cmp(&b.0));
        let mut checksums = String::new();
        for (rel, path) in &rel_entries {
            let digest =
                sha256_file(path).map_err(|e| format!("failed to hash {}: {e}", path.display()))?;
            checksums.push_str(&format!("{digest}  {rel}\n"));
        }
        fs::write(stage.join("CHECKSUMS"), checksums.as_bytes())
            .map_err(|e| format!("failed to write CHECKSUMS in {}: {e}", stage.display()))?;

        reports.push(GzlaShardReport {
            name: name.to_string(),
            mount: mount.to_string(),
            stage_dir: stage,
            file_count: rel_entries.len(),
            total_bytes,
        });
    }
    Ok(reports)
}

/// Minimal FIPS 180-4 SHA-256 implementation (avoids adding an extra crate dependency).
pub fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(data);
    h.finalize()
}

fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut f = File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    let dig = h.finalize();
    let mut hex = String::with_capacity(64);
    for b in dig {
        hex.push_str(&format!("{b:02x}"));
    }
    Ok(hex)
}

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

struct Sha256 {
    state: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total_len: u64,
}

impl Sha256 {
    fn new() -> Self {
        Self {
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
                0x5be0cd19,
            ],
            buf: [0; 64],
            buf_len: 0,
            total_len: 0,
        }
    }

    fn update(&mut self, mut data: &[u8]) {
        self.total_len += data.len() as u64;
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                self.compress(&block);
                self.buf_len = 0;
            }
        }
        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            self.compress(&block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
        self.state[4] = self.state[4].wrapping_add(e);
        self.state[5] = self.state[5].wrapping_add(f);
        self.state[6] = self.state[6].wrapping_add(g);
        self.state[7] = self.state[7].wrapping_add(h);
    }

    fn finalize(mut self) -> [u8; 32] {
        let bit_len = self.total_len.wrapping_mul(8);
        self.update(&[0x80]);
        if self.buf_len > 56 {
            let zeros = [0u8; 64];
            let pad = 64 - self.buf_len;
            self.update(&zeros[..pad]);
        }
        let pad = 56 - self.buf_len;
        let zeros = [0u8; 64];
        self.update(&zeros[..pad]);
        let mut block = self.buf;
        block[56..64].copy_from_slice(&bit_len.to_be_bytes());
        self.compress(&block);
        let mut out = [0u8; 32];
        for (i, &word) in self.state.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stage_mounts_and_checksums_follow_the_selected_act() {
        let root = std::env::temp_dir().join(format!("opend3-stages-{}", std::process::id()));
        let pack = root.join("source");
        fs::create_dir_all(&pack).unwrap();
        for file in [
            PACK_MANIFEST_FILE,
            PACK_WORLD_FILE,
            PACK_TEXTURES_FILE,
            PACK_CATALOG_FILE,
            PACK_AUDIO_FILE,
        ] {
            fs::write(pack.join(file), file).unwrap();
        }
        assert!(write_split_gzla_stages(&pack, &root, Some(0)).is_err());
        let reports = write_split_gzla_stages(&pack, &root, Some(2)).unwrap();
        assert_eq!(reports.len(), 2);
        assert_eq!(reports[0].mount, "Data/act2/.opend3");
        assert_eq!(reports[1].mount, "Data/act2/.opend3/audio");
        for report in &reports {
            let sums = fs::read_to_string(report.stage_dir.join("CHECKSUMS")).unwrap();
            assert_eq!(sums.lines().count(), report.file_count);
            for line in sums.lines() {
                let (digest, file) = line.split_once("  ").unwrap();
                assert_eq!(sha256_file(&report.stage_dir.join(file)).unwrap(), digest);
            }
        }
        fs::write(pack.join(PACK_CATALOG_FILE), "new catalog").unwrap();
        write_split_gzla_stages(&pack, &root, Some(2)).unwrap();
        let stage = &reports[0].stage_dir;
        assert_eq!(
            fs::read_to_string(stage.join(PACK_CATALOG_FILE)).unwrap(),
            "new catalog"
        );
        fs::write(stage.join("unrelated"), "keep").unwrap();
        assert!(write_split_gzla_stages(&pack, &root, Some(2)).is_err());
        assert_eq!(fs::read_to_string(stage.join("unrelated")).unwrap(), "keep");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn sha256_matches_nist_vector() {
        let got: String = sha256_bytes(b"abc")
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(
            got,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
