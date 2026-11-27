# TreeMesh `.tm` (Battlefield 1942)

Trees, bushes, palms and plants. Determined from retail `treeMesh.rfa` (111 files) and
the engine's loader. Every retail file parses with the layout below. Little-endian.
Strings are `u32 length` + bytes, no terminator.

## File

```
u32  version            // 3 (the loader rejects anything else)
u32  0
u32  8
f32  boundsMin[3], boundsMax[3]
f32  boundsMin[3], boundsMax[3]   // second box, equal to the first in retail files
4 x part list:
    u32 count
    count x { u32 firstIndex; u32 count; string texture }
[collision block]       // optional, see below
u32  vertexCount
vertexCount x Vertex    // 44 bytes each
u32  indexCount
u16  indices[indexCount]
n x 40-byte sprite records   // billboard data, not decoded yet
```

### Part lists

| List | Contents | `count` unit |
|---|---|---|
| 0 | leaf clusters | 24 indices (8 triangles) |
| 1 | trunk and branches | 1 triangle (3 indices) |
| 2 | leaf clusters | 24 indices |
| 3 | unused in retail files | |

`firstIndex` is the part's first index in the shared index buffer. In every retail
file, the end of the last part (`firstIndex + count * unit`) equals `indexCount`.
The texture is named directly, e.g. `texture/KE_leaf_T`; there is no `.rs` file.
Leaf textures have an alpha channel: draw leaves alpha-tested and double-sided.

### Vertex

| Offset | Field |
|---|---|
| 0 | `f32 position[3]` |
| 12 | `f32 normal[3]` (leaf normals are not always unit length) |
| 24 | `u8 rgba[4]` (usually 0x80 grey) |
| 28 | `f32 uv0[2]` |
| 36 | `f32 extra[2]` (zero in samples; possibly sway parameters) |

Axes and winding are as in `.sm`: left-handed, so converting to a right-handed format
negates z and reverses the winding.

## Collision block

When the `u32` after the part lists is `0xEB97C2FA`, a collision block follows,
in the same layout as the collision blocks of `.sm` files (magic, version 5,
vertices, faces, then an undecoded query tree), but **without a length prefix**.
When there is no collision, that `u32` is 0 and is followed directly by the vertex count.

Because the query-tree tail is not decoded, Respawn locates the geometry by scanning
forward for the first offset where a vertex block, an index block whose indices are
all below the vertex count, an index count equal to the end of the last part, and a
tail of whole 40-byte records fit the file exactly. This finds the right offset in
every retail file.

## Open questions

- The query-tree part of collision blocks (also undecoded in `.sm`).
- The 40-byte sprite records (likely the distant billboard).
- The `extra[2]` vertex floats and the `u32 8` in the header.
