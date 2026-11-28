//! Bone animations (`.baf`): per-bone rotation and position keys for skinned soldiers,
//! hand weapons and vehicle parts. See docs/formats/baf.md.
//!
//! ```text
//! u32 version (3)
//! u16 boneCount
//! boneCount x { u16 length; char name[length] }    // includes the trailing 0
//! u32 frameCount
//! u8  precision                                    // position = value / 2^precision
//! boneCount x {
//!     u16 wordCount                                // u16 words in the 7 tracks below
//!     7 x { u16 n; u16 words[n] }                  // qx qy qz qw px py pz, run-length coded
//! }
//! ```
//!
//! A track is a list of runs. Each run starts with a header word: the low byte's bit 7
//! says "repeat", its low 7 bits are the number of frames, and the high byte is the
//! run's length in words, header included. A repeat run holds one value for all its
//! frames; a plain run holds one value per frame. Values are `i16`: quaternion
//! components over 32767, positions over `2^precision`.

use crate::world::Vec3;
use crate::Vfs;

/// Frames per second at playback speed 1 [inferred: 3ds Max's default export rate].
pub const FRAME_RATE: f32 = 30.0;

/// One bone's keys, one entry per frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BoneTrack {
    /// Bone name as stored (e.g. "Bip01 L Thigh"); match with [`bone_key`].
    pub name: String,
    /// Rotation quaternions `[x, y, z, w]`, as stored. The rotation they describe is the
    /// inverse of the bone's child-to-parent rotation: conjugate before use (see the spec).
    pub rotations: Vec<[f32; 4]>,
    /// Translation relative to the parent bone, parent axes.
    pub positions: Vec<Vec3>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Animation {
    pub frames: usize,
    pub precision: u8,
    pub bones: Vec<BoneTrack>,
}

/// How the engine compares bone names: lower case, trailing spaces removed
/// (`k98.ske` has "SIKTE      ").
pub fn bone_key(name: &str) -> String {
    name.trim_end_matches([' ', '\0']).to_ascii_lowercase()
}

struct Reader<'a> {
    b: &'a [u8],
    p: usize,
}

impl Reader<'_> {
    fn u8(&mut self) -> Result<u8, String> {
        let v = *self.b.get(self.p).ok_or("truncated")?;
        self.p += 1;
        Ok(v)
    }
    fn u16(&mut self) -> Result<u16, String> {
        let s = self.b.get(self.p..self.p + 2).ok_or("truncated")?;
        self.p += 2;
        Ok(u16::from_le_bytes([s[0], s[1]]))
    }
    fn u32(&mut self) -> Result<u32, String> {
        let s = self.b.get(self.p..self.p + 4).ok_or("truncated")?;
        self.p += 4;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }
}

/// Decode one run-length coded track into exactly `frames` values.
fn decode_track(words: &[u16], frames: usize) -> Result<Vec<i16>, String> {
    let mut out = Vec::with_capacity(frames);
    let mut q = 0;
    while q < words.len() {
        let h = words[q];
        let count = usize::from(h & 0x7f);
        let len = usize::from(h >> 8);
        if len == 0 {
            return Err("run of length 0".into());
        }
        if h & 0x80 != 0 {
            let v = *words.get(q + 1).ok_or("truncated repeat run")? as i16;
            out.extend(std::iter::repeat_n(v, count));
        } else {
            let vals = words.get(q + 1..q + 1 + count).ok_or("truncated run")?;
            out.extend(vals.iter().map(|v| *v as i16));
        }
        q += len;
    }
    if out.len() != frames {
        return Err(format!("track has {} frames, expected {frames}", out.len()));
    }
    Ok(out)
}

impl Animation {
    pub fn parse(b: &[u8]) -> Result<Animation, String> {
        let mut r = Reader { b, p: 0 };
        let version = r.u32()?;
        if version != 3 {
            return Err(format!("unsupported animation version {version}"));
        }
        let n = usize::from(r.u16()?);
        let mut names = Vec::with_capacity(n);
        for _ in 0..n {
            let len = usize::from(r.u16()?);
            let s = b.get(r.p..r.p + len).ok_or("truncated bone name")?;
            r.p += len;
            names.push(crate::latin1_decode(s.split(|c| *c == 0).next().unwrap_or_default()));
        }
        let frames = r.u32()? as usize;
        if frames > 1 << 16 {
            return Err(format!("implausible frame count {frames}"));
        }
        let precision = r.u8()?;
        let pscale = 1.0 / (1u32 << precision.min(30)) as f32;
        let mut bones = Vec::with_capacity(n);
        for name in names {
            let total = usize::from(r.u16()?);
            let mut tracks: Vec<Vec<i16>> = Vec::with_capacity(7);
            let mut used = 0;
            for _ in 0..7 {
                let w = usize::from(r.u16()?);
                let words: Vec<u16> = (0..w).map(|_| r.u16()).collect::<Result<_, _>>()?;
                tracks.push(decode_track(&words, frames).map_err(|e| format!("{name}: {e}"))?);
                used += w;
            }
            if used != total {
                return Err(format!("{name}: {used} track words, header says {total}"));
            }
            let q = |t: usize, f: usize| f32::from(tracks[t][f]) / 32767.0;
            let rotations = (0..frames)
                .map(|f| {
                    let v = [q(0, f), q(1, f), q(2, f), q(3, f)];
                    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2] + v[3] * v[3]).sqrt();
                    if l > 1e-6 { [v[0] / l, v[1] / l, v[2] / l, v[3] / l] } else { [0.0, 0.0, 0.0, 1.0] }
                })
                .collect();
            let p = |t: usize, f: usize| f32::from(tracks[t][f]) * pscale;
            let positions = (0..frames).map(|f| Vec3 { x: p(4, f), y: p(5, f), z: p(6, f) }).collect();
            bones.push(BoneTrack { name, rotations, positions });
        }
        if r.p != b.len() {
            return Err(format!("{} trailing bytes", b.len() - r.p));
        }
        Ok(Animation { frames, precision, bones })
    }

    pub fn load(vfs: &Vfs, path: &str) -> Result<Animation, String> {
        Animation::parse(&vfs.read(path).ok_or("file not found")?)
    }

    /// The track for a bone, by [`bone_key`].
    pub fn bone(&self, name: &str) -> Option<&BoneTrack> {
        let k = bone_key(name);
        self.bones.iter().find(|b| bone_key(&b.name) == k)
    }

    /// Length in seconds at speed 1.
    pub fn duration(&self) -> f32 {
        self.frames.saturating_sub(1).max(1) as f32 / FRAME_RATE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes() -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(&3u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&6u16.to_le_bytes());
        b.extend_from_slice(b"Bip01\0");
        b.extend_from_slice(&3u32.to_le_bytes());
        b.push(14);
        let w = |b: &mut Vec<u8>, v: u16| b.extend_from_slice(&v.to_le_bytes());
        // Six repeat tracks (2 words each) and one plain track (4 words): 16 words.
        w(&mut b, 16);
        for v in [0u16, 0, 0, 32767, 0, 0] {
            w(&mut b, 2);
            w(&mut b, 0x0283);
            w(&mut b, v);
        }
        w(&mut b, 4);
        w(&mut b, 0x0403);
        for v in [-16384i16, -8192, 0] {
            w(&mut b, v as u16);
        }
        b
    }

    #[test]
    fn parse_runs() {
        let a = Animation::parse(&bytes()).unwrap();
        assert_eq!((a.frames, a.precision, a.bones.len()), (3, 14, 1));
        let t = a.bone("BIP01 ").unwrap();
        assert_eq!(t.rotations[2], [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(t.positions.iter().map(|p| p.z).collect::<Vec<_>>(), vec![-1.0, -0.5, 0.0]);
        let mut bad = bytes();
        bad.pop();
        assert!(Animation::parse(&bad).is_err());
        assert!(Animation::parse(&[2, 0, 0, 0]).is_err());
    }
}
