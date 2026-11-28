# Bone animations (`.baf`) (Battlefield 1942)

Keyframed bone animations for skinned soldiers, hand weapons and a few vehicle parts.
They live in `animations.rfa` under `animations/` (1,154 files in the base game), named
from the animation state scripts (`animations/AnimationStates*.con`), e.g.

```
AnimationStateMachine.addAnimation Animations/StandWalkRun/LowerBody/3PWalkLower.baf 0.7 1
```

Little-endian throughout. Parser: `crates/data/src/model/baf.rs`.

## Layout

```
u32 version                     // 3; the engine rejects anything else
u16 boneCount
boneCount x {
    u16  length
    char name[length]           // includes the trailing 0, e.g. "Bip01 L Thigh"
}
u32 frameCount
u8  precision                   // position scale: value / 2^precision (14 or 15 seen)
boneCount x {
    u16 wordCount               // total u16 words in the seven tracks that follow
    7 x {                       // qx, qy, qz, qw, px, py, pz
        u16 n
        u16 words[n]            // run-length coded, below
    }
}
```

Nothing follows the last bone. The engine lower-cases bone names and drops trailing
spaces before matching them to skeleton bones (`k98.ske` has `"SIKTE      "`).

## Tracks

Each track decodes to exactly `frameCount` signed 16-bit values. It is a list of runs;
a run starts with a header word:

| bits | meaning |
|---|---|
| 0-6 | number of frames in the run |
| 7 | 1 = repeat: one value follows and holds for all frames of the run; 0 = one value per frame |
| 8-15 | length of the run in words, header included (the offset to the next header) |

So a constant track for 18 frames is `0x0292, v` (repeat, 18 frames, 2 words), and 18
distinct values are `0x1312` followed by 18 words.

Values:

- rotation `qx qy qz qw`: value / 32767, a quaternion (re-normalize after decoding);
- position `px py pz`: value / 2^precision, metres, relative to the parent bone.

## Meaning

Each bone's keys are its transform relative to its parent, in the same frames as the
`.ske` skeleton (see skin.md): the positions match the skeleton's translations (a calf
sits 0.480 m from its thigh in both). The stored quaternion is the inverse of the
parent-from-child rotation that the `.ske` matrix holds: conjugate it (negate x, y, z)
before use. Checked on toe and calf bones, whose skeleton matrices are plain rotations
about z.

Animations name only the bones they drive. Soldiers combine two at a time:

- lower body (`.../LowerBody/3P*Lower.baf`): `Bip01` (the root), pelvis, legs and
  `Spine Root`; the root's position is about 1 m along -z of the skeleton's root frame,
  which is up (skin.md);
- upper body per weapon (`StandWalkRun/3p/<weapon>/3P*Upper<weapon>.baf`): spine, neck,
  head, arms, hands, fingers and forearm twist bones.

First-person animations (`StandWalkRun/1p/...`, `WeaponHandling/1p/...`) start at
`Bip01 Spine`; hand-weapon animations (`Weapons/<weapon>/<weapon>Reload.baf`) drive the
weapon skeleton's parts (a K98's `Load` bolt).

## Playback [inferred]

The scripts give each animation a speed (`0.8` standing, `0.7` walking, `1.6` running,
negative for backwards). Respawn plays `speed x 30` frames per second and interpolates
between frames (slerp, lerp). The engine's own time base is not confirmed; reloads are
stretched to the weapon's `reloadTime`.

## Open questions

- The exact frame rate and how `setMorphFactor` blends states (Respawn cross-fades for
  0.2 s).
- How `center1pHands` and the camera place the first-person skeleton (Respawn aligns
  the weapon's idle frame to a fixed grip point in front of the camera).
