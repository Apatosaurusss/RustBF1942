# Skins (`.skn`) and skeletons (`.ske`) for AnimatedMesh (Battlefield 1942)

An `AnimatedMesh` geometry (tank and half-track tracks, flags, soldiers) is an ordinary
`.sm` StandardMesh plus a skin that ties its vertices to bones:

```
GeometryTemplate.create AnimatedMesh Sherman_TrackL_M1
GeometryTemplate.file Sherman_TrackL_M1                    // standardmesh/sherman_trackl_m1.sm
GeometryTemplate.setSkin animations/Sherman_TrackL_M1.skn
```

The object that uses it (`AnimatedBundle`) names a skeleton with
`ObjectTemplate.createSkeleton animations/shermanTrackL.ske`. Little-endian throughout.

## `.ske`

```
u32 version (1)
u32 boneCount
boneCount x {
    u16  nameLength; char name[nameLength]     // includes the terminating 0, e.g. "bone0"
    i16  parent                                // -1 = none (all track bones are roots)
    f32  matrix[3][4]                          // row-major 3x4: rotation | translation
}
```

For tracks every bone has an identity rotation and its translation is the position of
one road wheel (e.g. `(-1, 0.12, 2.05)` = `ShermanWheelL3Dummy`'s `setPosition`).

## `.skn`

```
u32 version (1)
u32 vertexCount
vertexCount x {
    f32 position[3]               // bind position, mesh space (as in the .sm)
    u8  influenceCount
    influenceCount x { u16 bone; f32 weight; f32 offset[3] }   // offset relative to the bone
}
trailer                           // not decoded (50 bytes on the Sherman track)
```

The skin lists each position once; the mesh repeats positions per material and LOD, so
mesh vertices are matched to skin vertices by position. Track vertices have one
influence of weight 1. A few retail skins are empty (e.g. `m3a1_trackr_m1.skn`).

## Posing tracks

In the vehicle template, the track bundle's children that carry `useAsBone <offset>`
are the bones, in order (`ShermanWheelL3Dummy`, `ShermanWheelL3`, ...). Respawn places
bone *i* at that child's `setPosition` plus the `useAsBone` offset and deforms each
vertex to `sum(weight * (bone + offset))`. For the Sherman this lowers the track's
bottom run by about 0.3 m from the bind pose, so it wraps the wheels as in the game.
`setBoneOriginOffset` (the suspension pivot) is not used yet [inferred].

## Open questions

- The `.skn` trailer, and the exact role of `setBoneOriginOffset`.
- Soldier skeletons (`.ske` with parents) and `.baf` animations.
