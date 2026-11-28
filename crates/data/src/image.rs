//! Texture decoding (DDS, TGA) and PNG output.

use std::io::Write;
use std::path::Path;

use crate::log_warn;

/// 8-bit RGBA image, rows top to bottom.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Image {
    pub width: i32,
    pub height: i32,
    pub rgba: Vec<u8>,
}

impl Image {
    pub fn new(width: i32, height: i32) -> Image {
        Image { width, height, rgba: vec![0; width.max(0) as usize * height.max(0) as usize * 4] }
    }

    fn offset(&self, x: i32, y: i32) -> usize {
        (y as usize * self.width as usize + x as usize) * 4
    }

    /// The RGBA pixel at (x, y). Panics when out of range.
    pub fn at(&self, x: i32, y: i32) -> &[u8] {
        let o = self.offset(x, y);
        &self.rgba[o..o + 4]
    }

    pub fn at_mut(&mut self, x: i32, y: i32) -> &mut [u8] {
        let o = self.offset(x, y);
        &mut self.rgba[o..o + 4]
    }
}

fn le32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

fn rgb565(c: u16) -> [u8; 4] {
    let (r, g, b) = ((c >> 11) & 31, (c >> 5) & 63, c & 31);
    [((r << 3) | (r >> 2)) as u8, ((g << 2) | (g >> 4)) as u8, ((b << 3) | (b >> 2)) as u8, 255]
}

/// Decode the 8-byte colour part of a DXT block into 16 RGBA pixels.
fn colour_block(p: &[u8], px: &mut [[u8; 4]; 16], dxt1: bool) {
    let c0 = u16::from_le_bytes([p[0], p[1]]);
    let c1 = u16::from_le_bytes([p[2], p[3]]);
    let mut pal = [rgb565(c0), rgb565(c1), [0; 4], [0; 4]];
    for i in 0..3 {
        let (a, b) = (pal[0][i] as u32, pal[1][i] as u32);
        if !dxt1 || c0 > c1 {
            pal[2][i] = ((2 * a + b) / 3) as u8;
            pal[3][i] = ((a + 2 * b) / 3) as u8;
        } else {
            pal[2][i] = ((a + b) / 2) as u8;
            pal[3][i] = 0;
        }
    }
    pal[2][3] = 255;
    pal[3][3] = if dxt1 && c0 <= c1 { 0 } else { 255 };
    let bits = le32(p, 4);
    for (i, out) in px.iter_mut().enumerate() {
        *out = pal[((bits >> (2 * i)) & 3) as usize];
    }
}

const fn fourcc(s: &[u8; 4]) -> u32 {
    u32::from_le_bytes(*s)
}

/// DirectDraw Surface: DXT1, DXT3, DXT5 and uncompressed 32/24-bit RGB(A).
/// Decodes the top mip level only.
pub fn decode_dds(d: &[u8]) -> Option<Image> {
    if d.len() < 128 || le32(d, 0) != fourcc(b"DDS ") {
        return None;
    }
    let (h, w) = (le32(d, 12) as i64, le32(d, 16) as i64);
    let (pf_flags, cc, bpp) = (le32(d, 80), le32(d, 84), le32(d, 88));
    if w <= 0 || h <= 0 || w > 16384 || h > 16384 {
        return None;
    }
    let (w, h) = (w as i32, h as i32);
    const BASE: usize = 128;

    let mut kind = 0; // 1 = DXT1, 3 = DXT3, 5 = DXT5
    if pf_flags & 0x4 != 0 {
        kind = match cc {
            c if c == fourcc(b"DXT1") => 1,
            c if c == fourcc(b"DXT3") => 3,
            c if c == fourcc(b"DXT5") => 5,
            _ => {
                log_warn!("dds: unsupported fourcc");
                return None;
            }
        };
    }

    if kind != 0 {
        let (bw, bh) = ((w + 3) / 4, (h + 3) / 4);
        let block_size = if kind == 1 { 8 } else { 16 };
        if d.len() < BASE + bw as usize * bh as usize * block_size {
            return None;
        }
        let mut img = Image::new(w, h);
        let mut px = [[0u8; 4]; 16];
        for by in 0..bh {
            for bx in 0..bw {
                let o = BASE + (by as usize * bw as usize + bx as usize) * block_size;
                let b = &d[o..o + block_size];
                colour_block(if kind == 1 { b } else { &b[8..] }, &mut px, kind == 1);
                if kind == 3 {
                    for (i, p) in px.iter_mut().enumerate() {
                        let a = (b[i / 2] >> ((i & 1) * 4)) & 15;
                        p[3] = a * 17;
                    }
                } else if kind == 5 {
                    let mut a = [0u32; 8];
                    a[0] = b[0] as u32;
                    a[1] = b[1] as u32;
                    if a[0] > a[1] {
                        for i in 1..7 {
                            a[i + 1] = ((7 - i as u32) * a[0] + i as u32 * a[1]) / 7;
                        }
                    } else {
                        for i in 1..5 {
                            a[i + 1] = ((5 - i as u32) * a[0] + i as u32 * a[1]) / 5;
                        }
                        a[6] = 0;
                        a[7] = 255;
                    }
                    let mut bits = 0u64;
                    for i in 0..6 {
                        bits |= (b[2 + i] as u64) << (8 * i);
                    }
                    for (i, p) in px.iter_mut().enumerate() {
                        p[3] = a[((bits >> (3 * i)) & 7) as usize] as u8;
                    }
                }
                for (i, p) in px.iter().enumerate() {
                    let (x, y) = (bx * 4 + (i & 3) as i32, by * 4 + (i >> 2) as i32);
                    if x < w && y < h {
                        img.at_mut(x, y).copy_from_slice(p);
                    }
                }
            }
        }
        return Some(img);
    }

    if pf_flags & 0x40 != 0 && (bpp == 32 || bpp == 24) {
        // Uncompressed BGR(A).
        let stride = (bpp / 8) as usize;
        if d.len() < BASE + w as usize * h as usize * stride {
            return None;
        }
        let alpha = pf_flags & 0x1 != 0 && bpp == 32;
        let mut img = Image::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let o = BASE + (y as usize * w as usize + x as usize) * stride;
                let s = &d[o..o + stride];
                img.at_mut(x, y).copy_from_slice(&[s[2], s[1], s[0], if alpha { s[3] } else { 255 }]);
            }
        }
        return Some(img);
    }
    log_warn!("dds: unsupported pixel format (flags {pf_flags:#x}, bpp {bpp})");
    None
}

/// Truevision TGA: uncompressed or RLE, 24/32-bit, as used for BF1942 lightmaps.
pub fn decode_tga(d: &[u8]) -> Option<Image> {
    if d.len() < 18 {
        return None;
    }
    let (id_len, has_map, ty) = (d[0] as usize, d[1] != 0, d[2]);
    let map_first = d[3] as usize | (d[4] as usize) << 8;
    let map_len = d[5] as usize | (d[6] as usize) << 8;
    let map_bits = d[7] as usize;
    let w = d[12] as i32 | (d[13] as i32) << 8;
    let h = d[14] as i32 | (d[15] as i32) << 8;
    let (bpp, desc) = (d[16] as usize, d[17]);
    // 1/9: colour-mapped (BF1942 object lightmaps), 2/10: true colour, 3/11: grey.
    let (mapped, grey, rle) = match ty {
        1 => (true, false, false),
        9 => (true, false, true),
        2 => (false, false, false),
        10 => (false, false, true),
        3 => (false, true, false),
        11 => (false, true, true),
        _ => return None,
    };
    let ok_depth = if mapped { bpp == 8 && has_map } else if grey { bpp == 8 } else { bpp == 24 || bpp == 32 };
    if !ok_depth || w <= 0 || h <= 0 {
        return None;
    }
    let entry = map_bits.div_ceil(8);
    let map_start = 18 + id_len;
    let map_bytes = if has_map { map_len * entry } else { 0 };
    let palette = d.get(map_start..map_start + map_bytes)?;
    let bytes = bpp / 8;
    // RGBA of one stored pixel.
    let colour = |s: &[u8]| -> Option<[u8; 4]> {
        if mapped {
            let i = (s[0] as usize).checked_sub(map_first)?;
            let e = palette.get(i * entry..i * entry + entry)?;
            Some(match entry {
                2 => {
                    let v = u16::from_le_bytes([e[0], e[1]]);
                    let c = |x: u16| ((x & 31) * 255 / 31) as u8;
                    [c(v >> 10), c(v >> 5), c(v), 255]
                }
                3 => [e[2], e[1], e[0], 255],
                4 => [e[2], e[1], e[0], e[3]],
                _ => return None,
            })
        } else if grey {
            Some([s[0], s[0], s[0], 255])
        } else {
            Some([s[2], s[1], s[0], if bytes == 4 { s[3] } else { 255 }])
        }
    };
    let mut p = map_start + map_bytes;
    let mut img = Image::new(w, h);
    let top_down = desc & 0x20 != 0;
    let n = w as usize * h as usize;
    let mut i = 0usize;
    let put = |img: &mut Image, c: [u8; 4], i: &mut usize| {
        let (x, y) = ((*i % w as usize) as i32, (*i / w as usize) as i32);
        let y = if top_down { y } else { h - 1 - y };
        img.at_mut(x, y).copy_from_slice(&c);
        *i += 1;
    };
    while i < n {
        if !rle {
            let c = colour(d.get(p..p + bytes)?)?;
            put(&mut img, c, &mut i);
            p += bytes;
        } else {
            let hdr = *d.get(p)?;
            p += 1;
            let count = (hdr & 127) as usize + 1;
            if hdr & 128 != 0 {
                let c = colour(d.get(p..p + bytes)?)?;
                for _ in 0..count.min(n - i) {
                    put(&mut img, c, &mut i);
                }
                p += bytes;
            } else {
                for _ in 0..count {
                    if i >= n {
                        break;
                    }
                    let c = colour(d.get(p..p + bytes)?)?;
                    put(&mut img, c, &mut i);
                    p += bytes;
                }
            }
        }
    }
    Some(img)
}

/// Encode as an 8-bit RGBA PNG.
pub fn encode_png(img: &Image) -> Vec<u8> {
    let (w, h) = (img.width.max(0) as usize, img.height.max(0) as usize);
    let mut raw = Vec::with_capacity(h * (w * 4 + 1));
    for row in img.rgba.chunks_exact(w * 4).take(h) {
        raw.push(0);
        raw.extend_from_slice(row);
    }
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::new(6));
    z.write_all(&raw).expect("in-memory write");
    let z = z.finish().expect("in-memory write");

    let mut out = vec![0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
    let mut chunk = |ty: &[u8; 4], body: &[u8]| {
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend_from_slice(ty);
        out.extend_from_slice(body);
        let crc = crc32fast::hash(&out[start..]);
        out.extend_from_slice(&crc.to_be_bytes());
    };
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&(w as u32).to_be_bytes());
    ihdr.extend_from_slice(&(h as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA
    chunk(b"IHDR", &ihdr);
    chunk(b"IDAT", &z);
    chunk(b"IEND", &[]);
    out
}

/// A RIFF palette (`.pal`, "PAL data" chunk): RGB of each entry.
/// BF1942 object lightmaps store palette indices; `objectlightmaps/palette.pal` holds the colours.
pub fn parse_riff_pal(d: &[u8]) -> Option<Vec<[u8; 3]>> {
    if d.get(0..4)? != b"RIFF" || d.get(8..16)? != b"PAL data" {
        return None;
    }
    let n = u16::from_le_bytes([*d.get(22)?, *d.get(23)?]) as usize;
    let e = d.get(24..24 + 4 * n)?;
    Some(e.chunks_exact(4).map(|c| [c[0], c[1], c[2]]).collect())
}

/// Replace each pixel by `palette[red]` (for index images decoded with a grey ramp).
pub fn remap_by_red(img: &mut Image, palette: &[[u8; 3]]) {
    for p in img.rgba.chunks_exact_mut(4) {
        if let Some(c) = palette.get(p[0] as usize) {
            p[..3].copy_from_slice(c);
        }
    }
}

pub fn write_png(img: &Image, file: &Path) -> bool {
    std::fs::write(file, encode_png(img)).is_ok()
}
