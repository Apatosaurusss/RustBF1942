//! Archive containers: `.rfa` (BF1942 / BFV, LZO1X compressed) and `.zip`
//! (BF2 / 2142).

pub mod lzo;
pub mod rfa;
pub mod zip;

pub use rfa::RfaArchive;
pub use zip::ZipArchive;

/// Little-endian u16 at `o`, or `None` past the end.
pub(crate) fn rd16(b: &[u8], o: usize) -> Option<u16> {
    let s = b.get(o..o.checked_add(2)?)?;
    Some(u16::from_le_bytes([s[0], s[1]]))
}

/// Little-endian u32 at `o`, or `None` past the end.
pub(crate) fn rd32(b: &[u8], o: usize) -> Option<u32> {
    let s = b.get(o..o.checked_add(4)?)?;
    Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}
