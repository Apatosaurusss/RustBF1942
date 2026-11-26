# RFA archive (Battlefield 1942 / Vietnam)

Determined from retail `Objects.rfa` (2,788 files) and `shaders.rfa` (12 files).
All values are little-endian `u32` unless noted.

## Header

| Offset | Field |
|---|---|
| 0 | `directoryOffset` |
| 4 | `compressed`: 1 in every retail archive seen so far |
| 8 | Unknown, up to the first file's data (0x94 bytes in `shaders.rfa`) |

## Directory (at `directoryOffset`)

```
u32 count
count x {
    u32  nameLength
    char name[nameLength]      // e.g. "Objects/Vehicles/Land/Willy/Objects.con"
    u32  storedSize            // bytes at dataOffset, including segment table
    u32  size                  // uncompressed size
    u32  dataOffset            // absolute
    u32  unknown0              // 0 so far
    u32  unknown1              // 0 so far
    u32  unknown2              // 0x028a0220 in every entry so far
}
```

Four bytes follow the directory (purpose unknown).

## Compressed file data (at `dataOffset`)

```
u32 segmentCount
segmentCount x { u32 compressedSize, u32 uncompressedSize, u32 offset }
segment data...                // offset is relative to the end of this table
```

Each segment is a raw **LZO1X** stream ending in the `11 00 00` marker.
The segments are decompressed one after another to rebuild the file.

## Open questions

- Header bytes 8 to the first file: possibly a hash or padding.
- The meaning of `unknown2` (0x028a0220) and of the 4-byte trailer.
- Whether uncompressed archives (`compressed == 0`) exist (some mods?). The reader
  treats them as raw data at `dataOffset`.
