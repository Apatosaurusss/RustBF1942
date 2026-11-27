//! Battlefield 1942 / Vietnam `.rfa` archive (read-only).
//!
//! Layout (little-endian), as observed in retail BF1942 archives:
//!   u32 directoryOffset, u32 compressedFlag (1), ...file data...
//!   at directoryOffset: u32 count, then per entry:
//!     u32 nameLength, char name[nameLength],
//!     u32 storedSize, u32 size, u32 dataOffset, u32 unk0, u32 unk1, u32 unk2
//!   compressed file data at dataOffset:
//!     u32 segmentCount, segmentCount x {u32 compressed, u32 size, u32 offset},
//!     then LZO1X segments; offsets are relative to the end of the segment table.
//! See docs/formats/rfa.md.
//!
//! Only the directory is held in memory. File data is read on demand, so
//! mounting every archive of a mod (several hundred MB) stays cheap.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use super::{lzo, rd32};
use crate::vfs::Mount;
use crate::{latin1_decode, log_warn, path};

#[derive(Clone, Debug, Default)]
pub struct RfaEntry {
    /// Original spelling.
    pub name: String,
    pub stored_size: u32,
    pub size: u32,
    pub offset: u32,
}

pub struct RfaArchive {
    file: PathBuf,
    handle: Mutex<File>,
    file_len: u64,
    compressed: bool,
    entries: BTreeMap<String, RfaEntry>,
}

impl RfaArchive {
    pub fn open(file: &Path) -> Option<RfaArchive> {
        let bad = |what: &str| {
            log_warn!("rfa: {what} in {}", file.display());
        };
        let mut handle = File::open(file).ok()?;
        let file_len = handle.metadata().ok()?.len();
        let mut header = [0u8; 8];
        if handle.read_exact(&mut header).is_err() {
            bad("bad header");
            return None;
        }
        let dir_offset = u64::from(rd32(&header, 0)?);
        let flag = rd32(&header, 4)?;
        if dir_offset + 4 > file_len {
            bad("bad header");
            return None;
        }
        // The directory runs from dir_offset to the end of the file.
        let mut dir = Vec::with_capacity((file_len - dir_offset) as usize);
        handle.seek(SeekFrom::Start(dir_offset)).ok()?;
        handle.read_to_end(&mut dir).ok()?;
        let d = &dir[..];

        let count = rd32(d, 0)?;
        let mut entries = BTreeMap::new();
        let mut p = 4usize;
        for _ in 0..count {
            let name_len = match rd32(d, p) {
                Some(n) if (n as usize) <= d.len() - p - 4 => n as usize,
                _ => {
                    bad("truncated directory");
                    return None;
                }
            };
            let name = latin1_decode(&d[p + 4..p + 4 + name_len]);
            p += 4 + name_len;
            let fields = (rd32(d, p), rd32(d, p + 4), rd32(d, p + 8), rd32(d, p + 20));
            let (Some(stored_size), Some(size), Some(offset), Some(_)) = fields else {
                bad("truncated entry");
                return None;
            };
            p += 24;
            entries.insert(path::normalize(&name), RfaEntry { name, stored_size, size, offset });
        }
        Some(RfaArchive { file: file.to_path_buf(), handle: Mutex::new(handle), file_len, compressed: flag != 0, entries })
    }

    pub fn entries(&self) -> &BTreeMap<String, RfaEntry> {
        &self.entries
    }

    pub fn compressed(&self) -> bool {
        self.compressed
    }

    /// `len` bytes at `offset` in the archive file, or `None` past its end.
    fn read_at(&self, offset: u64, len: u64) -> Option<Vec<u8>> {
        if offset.checked_add(len)? > self.file_len {
            return None;
        }
        let mut buf = vec![0u8; len as usize];
        let mut f = self.handle.lock().ok()?;
        f.seek(SeekFrom::Start(offset)).ok()?;
        f.read_exact(&mut buf).ok()?;
        Some(buf)
    }

    fn read_entry(&self, e: &RfaEntry) -> Option<Vec<u8>> {
        let size = e.size as usize;
        if !self.compressed {
            return self.read_at(u64::from(e.offset), u64::from(e.size));
        }

        // Read the entry's stored bytes (segment table + LZO data) in one go. The
        // stored size is not trusted to cover the segments: fall back to the rest
        // of the file when a segment reaches past it.
        let seg_count = rd32(&self.read_at(u64::from(e.offset), 4)?, 0)?;
        if seg_count > 0x10000 {
            return None;
        }
        let table_len = 4 + seg_count as usize * 12;
        let mut blob = self.read_at(u64::from(e.offset), u64::from(e.stored_size).max(table_len as u64))?;
        let mut segs = Vec::with_capacity(seg_count as usize);
        let mut needed = table_len;
        for s in 0..seg_count as usize {
            let h = 4 + s * 12;
            let (csize, usize_, off) = (rd32(&blob, h)? as usize, rd32(&blob, h + 4)? as usize, rd32(&blob, h + 8)? as usize);
            needed = needed.max(table_len.checked_add(off)?.checked_add(csize)?);
            segs.push((csize, usize_, off));
        }
        if needed > blob.len() {
            blob = self.read_at(u64::from(e.offset), needed as u64).or_else(|| {
                log_warn!("rfa: segment out of range in {}", e.name);
                None
            })?;
        }

        let mut out = vec![0u8; size];
        let mut written = 0usize;
        for (s, &(csize, usize_, off)) in segs.iter().enumerate() {
            let src = table_len + off;
            if usize_ > out.len() - written {
                log_warn!("rfa: segment out of range in {}", e.name);
                return None;
            }
            let n = lzo::decompress1x(&blob[src..src + csize], &mut out[written..written + usize_]);
            if n != Some(usize_) {
                log_warn!("rfa: LZO error in {} segment {s}", e.name);
                return None;
            }
            written += usize_;
        }
        if written != size {
            log_warn!("rfa: size mismatch for {}", e.name);
            return None;
        }
        Some(out)
    }
}

impl Mount for RfaArchive {
    fn exists(&self, p: &str) -> bool {
        self.entries.contains_key(p)
    }
    fn read(&self, p: &str) -> Option<Vec<u8>> {
        self.read_entry(self.entries.get(p)?)
    }
    fn list(&self) -> Vec<String> {
        self.entries.keys().cloned().collect()
    }
    fn describe(&self) -> String {
        format!("rfa:{}", self.file.display())
    }
}
