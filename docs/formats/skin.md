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
u16 boneCount
boneCount x { u16 length; char name[length] }   // the bones `bone` indexes, by name
```

Soldier skins list only the bones they use, in their own order (`usbody.skn` starts with
`Bip01 Spine3`), so `bone` is resolved by name in the skeleton, not by index.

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

## Soldiers

A soldier (`BFSoldier`, e.g. `USSoldier` in `objects/soldiers/ussoldier/objects.con`)
names its skeleton with `createSkeleton animations/USSoldier.ske` (67 bones: a 3ds Max
Biped `Bip01`, finger bones, forearm twist bones `Bone01..09`, attachment bones `A` for
the helmet, `backpack`, `HipPack`). Its parts are `SimpleObject`s with AnimatedMesh
geometry: the third-person body, head and hands, and (`setIsFirstPersonPart 1`) the
first-person body and hands. Close-up faces are bundles with their own face skeleton.
Kits (`game.setKit <team> <i> <kit>` in a level's `init.con`) add `KitPart`s placed on a
bone (`setBoneName A`) and the hand weapons; `game.setTeamSkin <team> <soldier>` picks
the soldier per team.

Skeleton matrices are parent-relative, column vectors (`parent = R * child + t`, R in
the first three columns of each row). The root bone hangs from a frame with x right, y
forward and z down. Skin offsets are in each bone's frame; a vertex is
`sum(weight * bone(offset))` over its influences. The offsets of one vertex do not agree
on a single rigid bind pose (up to 5 cm apart), so this weighted sum, not inverse bind
matrices, is the skinning rule.

Soldier `.sm` files and skin positions are in a mesh space with x left, y forward and z
up: the skeleton space turned half way about y. A rigid part on a bone (a weapon on its
base bone, a helmet on `A`) sees its `.sm` (Refractor axes) turned the same half turn:
bone frame = `(-x, y, -z)` of the mesh. Hand weapon skeletons (`animations/K98.ske`)
have the soldier's `Bip01 R Hand` as root; the weapon's main geometry sits on the root's
first child (`BaseK98`) and its moving parts on the bones named by
`bindToSkeletonPart`.

## Open questions

- The exact role of `setBoneOriginOffset`.
- What `setSkeletonCollisionBone <bone> a b material` arguments mean (Respawn puts its
  own spheres along the head, spine and limb bones).
