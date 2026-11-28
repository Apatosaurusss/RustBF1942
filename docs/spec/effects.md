# Visual effects (BF1942 1.61 behaviour)

Status: first pass. Written from the retail scripts (`Objects/Effects/**`,
`Objects/HandWeapons/**`, `Game/damage_system/**`) and study of the 1.61 executable.
Scope: effect templates, how emitters spawn particles, how particles move and look, and
which game events start which effect. Sound scripts on effect bundles are out of scope.

Source tags as in the other specs: **[exe]**, **[data]**, **[exe+data]**, **[inferred]**
(our best reading, not proven).

Units: metres, seconds, degrees. Curves use percent of a lifetime (0..100).

---

## 1. Template kinds [data]

Effects are ordinary `ObjectTemplate`s. Retail uses four effect kinds:

| Kind | Count | Role |
|---|---|---|
| `EffectBundle` | 213 | A group of emitters and other bundles with local transforms. What the game starts. |
| `Emitter` | 364 | Spawns copies of one particle template over a time window. |
| `SpriteParticle` | 244 | A camera-facing textured quad. |
| `Particle` | 80 | A small mesh (`geometry`): muzzle flash planes, shell casings, decals. |

`Bundle` and `SimpleObject` also appear in effect folders (debris with physics); they are
not particles and are out of scope here.

Two effect scripts are UTF-16 stubs with no content (`e_explbazooka/effects.con` is just a
byte-order mark); the real bazooka explosion lives in
`effects/common/effects.con`. Template names are case-insensitive and some names are
created twice (the later `create` replaces the earlier one).

## 2. Script values

### 2.1 Random values (CRD) [exe]

Most numeric properties are `CRD_<TYPE>/a/b/mirror` (see weapons spec 4.4): `CRD_NONE`
gives `a`, `CRD_UNIFORM` a uniform draw between `a` and `b` (either order),
`CRD_EXPONENTIAL` `-ln(u)*a`, `CRD_NORMAL` `a + b*N(0,1)`. A non-zero `mirror` flips the
sign with 50 % odds. Each CRD is drawn once per use: per emitter start (delay, emitter
lifetime), per particle (everything else).

### 2.2 Curves over time [exe+data]

`...OverTime` properties are lists of keys `pct/value|pct/value|...` with `pct` in 0..100 of
the particle's (or emitter's) lifetime. The executable resamples each list into a 101-entry
table at load time and reads it with linear interpolation between neighbouring entries.
Before the first key the first value holds; after the last key the last value holds. A
property given with no keys keeps the default table (every entry 1).

- `sizeOverTime pct/s`, `gravityModifierOverTime`, `dragOverTime`,
  `rotationSpeedOverTime`, `XYSizeRatioOverTime`, `animationSpeedOverTime`,
  `intensityOverTime`: multipliers (default 1).
- `alphaOverTime pct/a` (mesh particles): alpha 0..1.
- `colorRGBAOverTime pct/r/g/b/a`: colour and alpha in 0..255 (default white, opaque).

Vectors are `x/y/z`; `sizeModifier 1/1/1` scales a mesh particle per axis.

## 3. Effect bundles [data]

- `addTemplate <name>` adds a child: an `Emitter` or another `EffectBundle` (the
  `*Cascades*` and `*_Expl` bundles in `effects/common` combine two bundles).
- `setPosition x/y/z` and `setRotation yaw/pitch/roll` apply to the most recent child,
  in the bundle's frame, Refractor axes (x right, y up, z forward).
- `timeToLive CRD`: the bundle's lifetime; `-1` means the bundle lives until its children
  are done. A bundle that dies stops its emitters; particles already spawned live on
  **[inferred]**.
- `lodDistance` on a bundle: not drawn beyond this camera distance **[inferred]**.
- `addWorkOnMaterial`, `min/maxDistanceUnderWaterSurface`: water-only bundles; ignored.

## 4. Emitters

### 4.1 Properties [data]

| Property | Meaning |
|---|---|
| `template` | Particle template to spawn. |
| `timeToLive CRD` | How long the emitter emits (default 10 s **[exe]**). |
| `delay CRD` | Wait before emitting. |
| `intensity CRD` | Particles per second (default draws in 0..1 **[exe]**). |
| `intensityOverTime` | Multiplier over the emitter's lifetime. |
| `intensityAtSpeed v` | If non-zero, intensity scales with emitter speed / v **[exe]**. |
| `relativePositionIn{Right,Up,Dof} CRD` | Spawn offset per axis, emitter frame. |
| `positionalSpeedIn{Right,Up,Dof} CRD` | Start velocity per axis, emitter frame. |
| `rotationalSpeedIn{Right,Up,Dof} CRD` | Angular velocity (deg/s) of mesh particles. |
| `startRotation CRD` | Initial roll about the emitter's forward axis (mesh particles). |
| `addEmitterSpeed 1`, `emitterSpeedScale k` | Add k × the emitter's own velocity to each particle. |
| `looping 1` | Restart when the lifetime ends (fires, smoke columns). |
| `startProbability p` | On start, the emitter runs only with probability p (default 1). |
| `lodDistance d` | No particles when the camera is farther than d (default 300 **[exe]**). |
| `showInFirstPerson 1` / `showInThirdPerson 1` | Only in that view. Neither: both. |
| `startAtCreation`, `addChild`, `noPhysics`, `hasOverDamage`, `moveToWaterSurface` | Attachment and special cases; see 8. |

Axes: Right = +x, Up = +y, Dof (direction of flight) = +z in Refractor's left-handed
frame, i.e. −z in Respawn's right-handed frame.

### 4.2 Timing [exe]

On start the emitter draws its delay `D` and lifetime `T` and sets its next-particle time
to 0. Each update with step `dt`:

1. While the delay is running, subtract `dt`; nothing else happens. The part of `dt`
   left over when the delay ends is used for this update.
2. Advance the emitter age by `dt` (the first update after the delay counts from 0).
3. If age ≥ `T` (or `T` = 0): a non-looping emitter stops. A looping one draws new `D`
   and `T` (`T` at least 0.01 s), resets age to 0 and continues.
4. While next-particle time ≤ age: spawn one particle, then add the interval
   `1 / (intensity × intensityOverTime(age/T) × effectsQuality × speedFactor)` to the
   next-particle time. A fresh intensity draw is made for each interval. An interval with
   zero or non-finite rate is 100 s.

So the first particle appears the moment the delay ends, and an emitter emits about
`1 + intensity × T` particles: a decal emitter (`intensity 2`, `T` 0.1 s) gives exactly one,
a muzzle flash (`intensity 10`, `T` 0.1 s) one or two.

Particles spawned in one update are spread along the emitter's motion during that update
(each at the fraction of `dt` its spawn time falls at), so fast emitters leave even trails.

### 4.3 Spawning a particle [exe]

- Position: emitter position + its rotation × (relativePosition draws).
- Velocity: emitter rotation × (positionalSpeed draws), plus `emitterSpeedScale` × the
  emitter's velocity when `addEmitterSpeed` is set.
- A mesh particle also takes the emitter's rotation, rolled by `startRotation` about the
  forward axis, and spins at the rotationalSpeed draws.

## 5. Particles

### 5.1 Common properties [data]

| Property | Meaning |
|---|---|
| `timeToLive CRD` | Lifetime. |
| `size CRD` | Sprite width in metres; for mesh particles a uniform scale (default 1). |
| `sizeOverTime` | Multiplier on size. |
| `gravityModifier CRD` (+ `OverTime`) | Fraction of gravity. Negative values rise (smoke). |
| `drag CRD` (+ `OverTime`) | Air resistance. |

### 5.2 Motion [inferred]

Per frame: `v.y -= 10 × gravityModifier × gravityModifierOverTime × dt` (the projectile
gravity of 10 m/s²; see weapons spec 1), then `v *= 1 / (1 + drag × dragOverTime × dt)`,
then `p += v × dt`. Particles do not collide (only two retail `Particle`s set
`setHasCollisionPhysics`).

### 5.3 SpriteParticle [data, blending exe]

| Property | Meaning |
|---|---|
| `texture <name>` | Texture under `texture/` (`.tga` or `.dds`). |
| `colorRGBAOverTime` | Colour and alpha over the lifetime (multiplies the texture). |
| `destBlendMode` | `BMOne`: additive (`src × srcAlpha + dst`; fire, flashes, sparks). `BMInvSourceAlpha`: alpha blend (smoke, dust). |
| `srcBlendMode` | Default `BMSourceAlpha`. |
| `initRotation CRD` | Roll in degrees at spawn. |
| `rotationSpeed CRD` (+ `OverTime`) | Roll speed, deg/s. |
| `XYSizeRatio CRD` (+ `OverTime`) | Height / width. |
| `numAnimationFrames n`, `initAnimationFrame`, `animationSpeed` | Texture is n frames side by side (flipbook) **[inferred]**. |
| `hasStaticColor`, `useMipMaps`, `alphaTestRef`, `turnsInMovingDirection`, `useUVRotation` | Rarely used; see 8. |

Sprites face the camera and are fogged like the scene **[inferred]**. Additive sprites fade
to nothing in fog rather than to the fog colour.

### 5.4 Particle (mesh) [data]

- `geometry <name>`: a `GeometryTemplate` or `StandardMesh:<file>`. The mesh's `.rs`
  shader gives texture and blending (muzzle flashes `blendDest one`, decals
  `invsourceAlpha`).
- `alphaOverTime`: alpha over the lifetime.
- `sizeModifier x/y/z`: per-axis scale.

Decal meshes (`Decal_{Stone,Wood,Metal}_m1`) are 0.2 m quads in the x–z plane facing +y;
their emitters offset them `relativePositionInUp 0.001`, so the emitter's up axis is the
surface normal. They live 15 s (`alphaOverTime 0/1|70/1|100/0`).

## 6. Which effect, when [data]

### 6.1 Weapon fire

A weapon template's children include effect bundles with a `setPosition` in the weapon's
frame, e.g. K98: `e_MuzzGun` at 0/0.05/0.84 and `e_Shell792D` at 0/0.05/0.41. Children with
`startOnEffects 0` start on each shot. `startOnEffects 1` (K98 and BAR casings) starts
on the weapon's secondary effect trigger **[inferred]**; Respawn starts them on the shot too,
without their emitter delay.

Muzzle bundles have a third-person flash (`em_MuzzGun`, mesh `muzzGun_m1`), a first-person
flash plane (`em_1P_MuzzGun`, mesh `e_muzzGun_m1`) and an additive glow sprite (`e_fire4`).
Casing bundles have first- and third-person casing meshes ejected to the right.

### 6.2 Impacts

The material table cell `[projectile material][surface material]` names the effect
(`MaterialManager.setEffectTemplate`). Examples: bullet (219) on a soldier zone (40–42):
`e_blood01`; on ground: `e_richoGround`; on stone: `RichoStoneDecal` = `e_richoStone` +
`em_RichoStoneDecal`; bazooka (226) on anything: `e_ExplBazooka`, or the
`BazookaCascades*` bundles. A projectile with `hasCollisionEffect 1` starts it at the hit.

Orientation **[inferred]**: the bundle's up axis is the surface normal; its forward axis is
the incoming direction projected onto the surface.

### 6.3 Destruction

`addArmorEffect <hp> <effect> <x/y/z>` on a vehicle starts `effect` at that offset when its
hit points fall to `hp`: `0` at destruction (e.g. Sherman: `e_ExplGas`, `e_scrapmetal`),
higher values for burning and smoking states (`e_PanzFire` at 12, `e_PanzDamage` at 50).

## 7. Defaults from the executable [exe]

Emitter template: lifetime 10 s, lodDistance 300, startProbability 1, emitterSpeedScale 1,
intensity draws in 0..1, intensityOverTime 1 everywhere.

## 8. Not covered yet

- Emitter attachment (`addChild`, `startAtCreation`): Respawn emits in world space.
- `hasOverDamage`, `moveToWaterSurface`, `intensityAtSpeed` for vehicle dust and wakes.
- Flipbook frame order and `animationSpeed` units.
- The exact particle drag formula and sprite size (full width assumed).
- Debris `Bundle`s with physics (`e_scrap*`, `e_gibb*`).
- Sounds on bundles (`loadSoundScript`).
