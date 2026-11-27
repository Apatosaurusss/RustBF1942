# StandardMesh `.sm` (Battlefield 1942)

Determined from retail `standardMesh.rfa` (1,285 meshes) and `StandardMesh_001.rfa`
(229 meshes). With the layout below, every file parses to its exact end. All values are
little-endian, `u32` unless noted. Strings are `u32 length` + bytes, without a terminator.

## File

```
u32  version                   // 9 (906 files) or 10 (608 files)
u32  0
f32  boundsMin[3], boundsMax[3]   // the exact min/max of the LOD 0 positions (1 exception, below)
u8   unknown                   // version >= 10 only: 0 or 1
u32  collisionCount            // 0, 1 or 2
collisionCount x { u32 size; u8 data[size] }   // see "Collision"
MeshSet render                 // the visible mesh
u32  shadowCount               // 0 or 1
shadowCount x MeshSet          // a second, usually simpler mesh: shadow volume? (unconfirmed)
u32  size; u8 trailer[size]    // see "Trailer"
```

### MeshSet

```
u32 lodCount                   // 1 (v9) or 6 (most v10). Unused LODs have 0 materials
lodCount x Lod
```

### Lod: all material headers first, then all material data

```
u32 materialCount
materialCount x {
    string name        // e.g. "Mustang_prp1_M2_Material0", the key of a subshader in the .rs file
    u32    0, 0, 0     // always 0
    u32    primitive   // 4 = triangle list, 5 = triangle strip (Direct3D D3DPT_*)
    u32    format      // 0x411 (stride 32) or 0x2411 (stride 40: adds a second UV set)
    u32    stride      // bytes per vertex
    u32    vertexCount
    u32    indexCount  // a multiple of 3 for lists
    u32    flags       // 0, 1, 2, 4, 9, 12. See below
}
materialCount x {
    u8  vertices[vertexCount * stride]
    u16 indices[indexCount]   // local to this material's vertices
}
```

Vertex layout:

| Offset | Format 0x411 | Format 0x2411 |
|---|---|---|
| 0 | `f32 position[3]` | same |
| 12 | `f32 normal[3]` | same |
| 24 | `f32 uv0[2]` (diffuse) | same |
| 32 | | `f32 uv1[2]` (lightmap, probably) |

Triangle strips (52 meshes in the patch archive, e.g. first-person bodies) follow the
Direct3D rules: triangle `k` is `(i[k], i[k+1], i[k+2])`, with the first two swapped when `k`
is odd. Triangles with a repeated index are degenerate joins and are skipped. With these
rules, 99% of the strip triangles agree with the normals as described below.

Axes are the same as the world (x east, y up, z north, a left-handed system as in
Direct3D); units are metres. For 96% of retail triangles, `cross(v1 - v0, v2 - v0)` points
the same way as the vertex normals (counted over a sample of 80,000 triangles).
Converting to a right-handed format (glTF, OBJ) therefore means negating z on positions
and normals and also reversing the triangle winding.

`flags`, compared against the `.rs` subshader with the same name: 2 is mostly `transparent`
materials, 1 mostly `twosided` and/or alpha-tested ones, 4 only on format 0x2411. Not yet
confirmed; the `.rs` file is the source of truth for render state.

## Collision

Each block is self-describing (its length prefix allows skipping it):

```
u32 magic        // 0xEB97C2FA
u32 version      // 5
u32 vertexCount
vertexCount x { f32 position[3]; u16 material; u16 padding }   // padding is uninitialized
u32 faceCount
faceCount x { u16 v0, v1, v2; u16 material }
...              // remaining bytes: probably a BSP / AABB tree for queries, not yet decoded
```

Two blocks are present on vehicles (e.g. tank hulls). The second is probably a coarser
mesh for vehicle-to-world or projectile tests (unconfirmed). The `material` values are
material ids that appear in the object definitions' material settings.

## Trailer

```
u32 magic        // 0x99C3C2FC
u32 version      // 3 or 4
u32 polygonCount // usually 0
polygonCount x { u32 n; f32 points[n][3] }   // quads on buildings: portals or occluders?
...              // the rest is undecoded, often uninitialized memory (text fragments)
```

The minimum size is 54 bytes. Nothing in it is needed for rendering.

## Bounds exception

`standardmesh/sexton_hull_l1.sm` (patch archive): the header's z range (-3.435 .. 2.599)
is larger than the mesh (-3.240 .. 2.570). Probably left over from an edit. Loaders should
not rely on the bounds being tight; `respawn-mesh check` reports it as a warning.

## Open questions

- The version-10 `u8` after the bounds.
- The meaning of the material `flags`, the purpose of the optional second MeshSet, and
  what in the trailer and in the collision tree data is meaningful.
- How the LOD distances are chosen (probably `LodSelector` templates in the `.con` files).
