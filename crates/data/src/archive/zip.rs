//! Read-only zip reader (stored + deflate), the container format used by
//! Battlefield 2 / 2142 content archives. No zip64 / encryption support.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use super::{rd16, rd32};
use crate::vfs::Mount;
use crate::{latin1_decode, log_warn, path};

#[derive(Clone, Copy, Debug, Default)]
struct Entry {
    method: u16,
    compressed_size: u32,
    size: u32,
    local_header_offset: u32,
    crc: u32,
}

pub struct ZipArchive {
    file: PathBuf,
    data: Vec<u8>,
    entries: BTreeMap<String, Entry>,
}

impl ZipArchive {
    pub fn open(file: &Path) -> Option<ZipArchive> {
        let data = std::fs::read(file).ok()?;
        let d = &data[..];
        if d.len() < 22 {
            return None;
        }

        // Locate the end-of-central-directory record (scan back over an optional comment).
        let min_pos = d.len().saturating_sub(22 + 0xFFFF);
        let Some(eocd) = (min_pos..=d.len() - 22).rev().find(|&i| rd32(d, i) == Some(0x0605_4b50)) else {
            log_warn!("zip: no EOCD in {}", file.display());
            return None;
        };

        let count = rd16(d, eocd + 10)?;
        let mut p = rd32(d, eocd + 16)? as usize;
        let mut entries = BTreeMap::new();
        for _ in 0..count {
            if p.checked_add(46).map_or(true, |e| e > d.len()) || rd32(d, p) != Some(0x0201_4b50) {
                log_warn!("zip: bad central directory in {}", file.display());
                return None;
            }
            let e = Entry {
                method: rd16(d, p + 10)?,
                crc: rd32(d, p + 16)?,
                compressed_size: rd32(d, p + 20)?,
                size: rd32(d, p + 24)?,
                local_header_offset: rd32(d, p + 42)?,
            };
            let (name_len, extra_len, comment_len) =
                (rd16(d, p + 28)? as usize, rd16(d, p + 30)? as usize, rd16(d, p + 32)? as usize);
            let name = latin1_decode(d.get(p + 46..p + 46 + name_len)?);
            if !name.is_empty() && !name.ends_with('/') && !name.ends_with('\\') {
                entries.insert(path::normalize(&name), e);
            }
            p += 46 + name_len + extra_len + comment_len;
        }
        Some(ZipArchive { file: file.to_path_buf(), data, entries })
    }
}

impl Mount for ZipArchive {
    fn exists(&self, p: &str) -> bool {
        self.entries.contains_key(p)
    }

    fn read(&self, p: &str) -> Option<Vec<u8>> {
        let e = *self.entries.get(p)?;
        let d = &self.data[..];
        let lh = e.local_header_offset as usize;
        if rd32(d, lh) != Some(0x0403_4b50) {
            return None;
        }
        let start = lh + 30 + rd16(d, lh + 26)? as usize + rd16(d, lh + 28)? as usize;
        let body = d.get(start..start.checked_add(e.compressed_size as usize)?)?;

        let out = match e.method {
            0 => d.get(start..start + e.size as usize)?.to_vec(),
            8 => {
                let mut out = Vec::with_capacity(e.size as usize);
                let mut dec = flate2::read::DeflateDecoder::new(body).take(e.size as u64 + 1);
                if dec.read_to_end(&mut out).is_err() || out.len() != e.size as usize {
                    log_warn!("zip: inflate failed for {p}");
                    return None;
                }
                out
            }
            m => {
                log_warn!("zip: unsupported compression method {m} for {p}");
                return None;
            }
        };
        if crc32fast::hash(&out) != e.crc {
            log_warn!("zip: CRC mismatch for {p}");
            return None;
        }
        Some(out)
    }

    fn list(&self) -> Vec<String> {
        self.entries.keys().cloned().collect()
    }

    fn describe(&self) -> String {
        format!("zip:{}", self.file.display())
    }
}
