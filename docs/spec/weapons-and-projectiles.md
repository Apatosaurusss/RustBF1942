# Weapons and projectiles (BF1942 1.61 behaviour)

Status: complete first pass (all sections filled; open items listed at the end), written from study of the retail 1.61 executable and the retail
`.con` scripts. Scope: everything from "the player pulls the trigger" to "the projectile
touches something". What happens after contact (damage tables, materials, explosion
falloff) belongs to the damage/materials spec.

Source tags:

- **[exe]**: read from the executable's behaviour.
- **[data]**: read from the retail scripts (`Objects/**`, `Game/**`).
- **[exe+data]**: rule from the exe, values from the scripts.
- **[inferred]**: our best reading; not proven. Each one should become an experiment.

Units: metres, seconds, m/s. "Tick" = one fixed simulation step (see 1).

---

## 1. Simulation clock [exe]

- Weapons, deviation, recoil and projectile physics all advance on a fixed **30 Hz tick**
  (dt = 1/30 s). Several script values are stored per tick internally, so the rate matters
  for compatibility.
- Some per-second script values are converted to per-tick values when loaded
  (`coolDownPerSec` is divided by 30). Others are **already per tick** in the scripts and are
  applied unscaled every tick: all deviation decay rates and the movement/turn deviation
  growth (section 5). A Respawn tick rate other than 30 Hz must rescale these.
- Earth gravity is **-10 m/s²** (the `gravity` console value; the cheat presets set the moon
  to about -1.67 and "space" to -0.1).

## 2. Objects involved [exe+data]

| Script class | Role |
|---|---|
| `FireArms` | vehicle and stationary guns (tank guns, MGs, artillery, AA) |
| `HandFireArms` | soldier weapons; a `FireArms` plus stance-aware deviation and soldier recoil |
| `Projectile` | anything a weapon launches: bullets, shells, rockets, grenades, mines |

A weapon holds one **projectile template** (`projectileTemplate`), optionally a **tracer
template** (`setTracerTemplate`), and a list of **projectile positions** (muzzles).

## 3. Firing pipeline (one trigger pull) [exe]

On a fire request, in this order:

1. **Overheat gate.** If heat is at least 1.0 (and the weapon is not a charge weapon, see
   9), the shot is refused. If no overheat lockout is running, a lockout of
   `timeDelayOnOverHeat` seconds starts. Nothing else happens.
2. **Fire delay gate.** If the weapon's fire-delay timer is still running, the request is
   remembered and fires automatically when the timer runs out. Otherwise the timer is reset
   to `fireDelay` and firing continues. The timer also starts at `fireDelay` when the weapon
   is created, so the first throw of a grenade (fireDelay 0.8 or 1.0) lands that long after
   the button press. Only grenades, mines and explosive packs set it.
3. **Special magazine types.** `magType 1` weapons (tools that drain or regenerate a
   counter) and `magType 2` weapons (special handlers) leave the normal path here.
4. **Empty magazine.** If the current magazine has fewer than 1 round (and is not
   infinite, -1), no shot is fired. With `autoReload 1`, a reload starts instead.
5. **Pick the launch frame** (section 4).
6. **Spawn projectiles.** Spawning depends on how many projectile positions there are:
   - none: one projectile from `projectilePosition`;
   - one: one projectile from that position;
   - several, `asynchronyFire 0`: one projectile from **every** position in the same tick
     (multi-barrel volley). If the magazine holds fewer rounds than there are barrels and
     `blastAmmoCount` is off, only as many barrels as rounds fire;
   - several, `asynchronyFire 1`: one barrel per shot, cycling round-robin.
7. **Rate-of-fire timer** = `1 / roundOfFire` seconds. **`roundOfFire` is rounds per
   second**, not per minute.
8. **Fire impulse.** If `fireingForce > 0`, the vehicle carrying the weapon gets an impulse
   of that size opposite to the barrel direction (tank recoil rock).
9. **Fire deviation grows**: `fireAccum = min(fireAccum + fireDev.add, fireDev.max)`.
10. **Heat grows**: `heat += heatAddWhenFire` (charge weapons reset heat to 0 instead).
11. **Soldier recoil** (hand weapons with `setHasRecoilForce 1`): a recoil kick is
    queued on the soldier (section 6), and the tick number is stored in a 10-entry history
    so the kick can be replayed when a network correction rewinds the soldier.
12. **Barrel recoil animation**: if `recoilSpeed > 0`, the barrel slides back by up to
    `recoilSize`, following a sine curve that lasts about π / `recoilSpeed` seconds.
    This is visual only.
13. `hideDuringFireTime` hides the weapon model for that long (thrown items).

Ammunition is taken from the current magazine on each spawned projectile [inferred: the
decrement itself is in the projectile creation path; count per projectile, not per trigger
pull].

## 4. Shot creation: position, direction, speed [exe]

### 4.1 Launch frame

- Weapons with `fireInCameraDof 1` (all soldier hand weapons) launch from the **camera
  frame** of the player using the weapon: camera position, camera forward. The bullet goes
  where the crosshair points, wherever the weapon model is.
- Other weapons launch from the weapon object's own frame (tank barrel, MG barrel).
- Spawn position = frame origin + `projectilePosition.x` × right + `.y` × up + `.z` ×
  forward. Each muzzle's offset is added on top in the same frame. Example: MG42
  `projectilePosition 0/0/2` spawns the bullet 2 m ahead of the pivot along the barrel.
- The projectile object takes the launch frame's **orientation**, before deviation is applied.

### 4.2 Muzzle velocity

```
v = forward * velocity                       (normal weapons)
v = forward * velocity * heat                (velocityDependentOnHeat weapons, see 9)
```

Then deviation (4.3), then:

- `rotationalSpeed x/y/z` (in the launch frame) is given as the projectile's spin
  (grenades: 8/0/0, a tumble).
- `addRootSpeed 1` (default 1; hand weapons set 0): the velocity of the vehicle carrying the
  weapon is added, and the vertical component gets an extra `-(2/30) × gravity` (+0.67 m/s
  at g = -10). [inferred: this makes up for two ticks of gravity drop before the shell's first
  physics step.]

### 4.3 Deviation (spread) formula

Given the current total deviation `D` (section 5) and the frame's right/up axes:

```
if D > 0.01:
    a = uniform(-D, +D)        // vertical
    b = uniform(-D, +D)        // horizontal
    v += up    * (velocity * 0.01) * a
    v += right * (velocity * 0.01) * b
```

- The scale uses the template `velocity`, not the heat-scaled speed.
- **Distribution: independent uniform on each axis**, so the spread is a square, not a disc.
  `D` is "percent of distance": at range R the miss is at most ±D·R/100 per axis.
  D = 1 is about 0.57° half-angle per axis.
- **Seeding is deterministic.** Each shot reseeds the generator from the simulation tick
  number plus the barrel index (mod 1024), looked up in a fixed 1024-entry table. The second
  axis uses the table entry 512 places further on. Any peer that knows the tick and the barrel
  gets the same spread, so no per-bullet random numbers cross the network.
- Generator: a two-stage Park–Miller style generator (multipliers 24112 and 26143, modulus
  2³¹−1). A draw gives `u = ((state >> 7) + 1) / 2²⁴`, in (0, 1].

### 4.4 Script random values (CRD) [exe]

Many weapon values are written `CRD_<TYPE>/a/b/mirror`. A sample is:

| Type | Sample |
|---|---|
| `CRD_NONE` | `a` |
| `CRD_UNIFORM` | uniform in [a, b] |
| `CRD_EXPONENTIAL` | −ln(u)·a (mean a) |
| `CRD_NORMAL` | a + b·N(0,1) (polar Box–Muller) |

If `mirror` is non-zero, the sign is flipped at random with 50% odds.

## 5. Deviation state [exe+data]

The total deviation `D` is rebuilt every tick. Generic `FireArms` (vehicle and stationary guns):

```
fireAccum = max(0, fireAccum - fireDev.dec)          // per tick
D = minDev + fireAccum + oneShotExtra
```

`HandFireArms` (soldiers) add stance and movement terms:

```
m   = setDevMod[stance]        // stance 0,1,2 = stand, crouch, prone [inferred order]
D   = minDev + speedAccum + turnAccum + miscAccum + fireAccum + oneShotExtra
```

Each accumulator X has (max, add…, dec) from its script command. Every tick:

```
grow = sum of the adds whose input is active this tick, each times m
if grow == 0:            X = max(0, X - dec/m)
elif X >= m*max:         X = max(m*max, X - dec/m)     // above cap: decay down to the cap
else:                    X = min(m*max, X + grow - dec/m)
```

| Command | Arguments, in script order | Grows when |
|---|---|---|
| `setFireDev` | max, addPerShot, decPerTick | each shot (not stance-scaled) |
| `setMinDev` | constant floor | always (**not** stance-scaled) |
| `setSpeedDev` | max, addStrafe, addForward, dec | a movement input axis is above 0.01 in size (on/off, not proportional) [inferred: which axis is which] |
| `setTurnDev` | max, addA, addB, dec | look input: add × \|look input\| on each look axis (proportional) |
| `setMiscDev` | max, add, dec | a soldier state flag, [inferred] jumping/airborne |
| `setDevMod` | standing, crouching, prone multipliers | scales caps and growth, divides decay |

The fire accumulator does **not** follow this rule. It only grows at the moment of a shot
(`fireAccum = min(fireAccum + add, max)`, with the unscaled `max` and `add`, section 3 step 9).
On hand weapons it decays at `dec/m` per tick; on generic `FireArms` at `dec` per tick.

Notes:
- `minDev` and the per-shot fire growth are the same in every stance. Stance only changes
  how far movement/turn/misc deviation can grow, how fast everything decays, and recoil (6).
- Decay values are **per tick**: Thompson `fireDev.dec 0.06` decays 1.8/s standing still
  with m = 1.
- `oneShotExtra` is a one-tick extra term that other systems can add; it is cleared after
  use [inferred: AI or special cases].

## 6. Soldier recoil [exe+data]

- On each shot, two values are drawn from the weapon's CRDs: `pitchKick` from
  `setRecoilForceUp` and `yawKick` from `setRecoilForceLeftRight`. The generator is seeded
  from the tick, so the draws are deterministic.
- A recoil counter starts at **8** ticks, or **20** ticks if `setGoBackOnRecoil 1` (the
  default is 1).
- Each tick while the counter is above zero, `curve[counter] × kick × m` (m = the stance
  devMod, 1 for vehicles) is **added to the soldier's look input** (pitch and yaw axes), as if
  the mouse had moved. Then the counter drops by one. The zoom-FOV scaling of mouse input is
  applied before recoil is added, so zooming does not reduce recoil.
- Curves, indexed by counter value (first applied value is the highest index):

  - No go-back (8 ticks), from index 8 down to 1:
    -0.20, -0.16, -0.13, -0.10, -0.07, -0.05, -0.03, -0.01 (sum -0.75).
  - Go-back (20 ticks), from index 20 down to 1:
    -0.20, -0.16, -0.13, -0.10, -0.07, -0.05, -0.03, -0.01, +0.01, +0.03, +0.05, +0.07,
    +0.09, +0.12, +0.12, +0.09, +0.07, +0.05, +0.03, +0.02 (sum 0).

  So a go-back kick climbs for 8 ticks and then returns to the original aim within 0.67 s.
  A no-go-back kick leaves a net offset of 0.75 × kick × m.
- [inferred] The sign convention is that negative = muzzle up. The conversion from look-input
  units to degrees is the soldier's look sensitivity (see the soldier/input spec).

## 7. Fire modes, timing, magazines and reload [exe+data]

### 7.1 Trigger handling

- Fire input (default input id 8 = primary fire) arrives every tick while held.
- A shot is allowed when the rate-of-fire timer, the reload timer and the overheat lockout
  have all run out.
- `fireOnce 1` = **semi-automatic**: while the button stays held, no further shot is
  allowed. The player must release it for at least one tick. `altFireOnce` does the same for
  the alternate input (zoom).
- `fireOnce 0` = **automatic**: holding the button fires whenever the rate-of-fire timer
  expires.
- `autoFire 1` fires continuously without input (no retail weapon uses it).
- There is **no burst mode** in 1.61. Multi-barrel guns fire volleys (section 3, step 6).

### 7.2 Effective fire interval

The rate-of-fire timer starts at `1/roundOfFire` and drops by 1/30 each tick, so the real
interval is a whole number of ticks. Working in 32-bit floats:

| Weapon | roundOfFire | Ticks | Interval | Effective rate |
|---|---|---|---|---|
| K98 | 0.37 | 82 | 2.73 s | 22 rpm |
| K98Sniper | 0.30 | ~100 | 3.33 s | 18 rpm |
| Thompson | 10 | 3 | 0.100 s | 600 rpm |
| MG42 (stationary) | 15 | 2 | 0.067 s | 900 rpm |
| Sherman gun | 0.35 | 86 | 2.87 s | 21 rpm |
| Priest gun | 0.2 | ~150–151 | ~5.0 s | 12 rpm |

[inferred] The exact tick count can be off by one, depending on whether the timer
decrement runs before or after the trigger check in the same tick.

### 7.3 Magazines

- A weapon starts with `numOfMag` magazines of `magSize` rounds (template defaults: 3 × 30).
  `startUnloaded 1` puts an empty magazine first.
- `numOfMag -1` = **infinite**: one magazine that refills to `magSize` on every reload.
- `magSize -1` in the current magazine = infinite rounds.

### 7.4 Reload

- A reload starts on the reload input (default id 24), or automatically when the magazine
  is empty and `autoReload 1`. It is refused when:
  - `magSize` is 0, or `magType` is 1;
  - `allowReloadOnEmptyClipOnly 1` and rounds remain;
  - the magazine is already full;
  - fewer than 2 magazines remain (finite weapons);
  - the rate-of-fire or reload timer is still running.
- The reload takes `reloadTime` seconds. When it finishes, **the current magazine is
  thrown away together with any rounds left in it**, and the next magazine becomes current.
  Partial magazines are never kept: the "keep partial magazines" branch in the exe has no
  script command and is always off.
- Zooming is cancelled when a reload starts.
- `ejectClipTime` starts a separate eject timer (used for animations).

## 8. MG heat [exe+data]

- `heatAddWhenFire` is added to heat on every shot (MG42: 0.04).
- **Cooling** of `coolDownPerSec/30` per tick only happens on ticks where **both** the
  rate-of-fire timer and the overheat lockout have run out.
- Heat is checked at the **next** fire attempt (section 3, step 1). At heat ≥ 1.0 the shot is
  refused and a lockout of `timeDelayOnOverHeat` starts. **No cooling during the lockout.**
- Worked example, MG42 (`0.04`, `coolDownPerSec 0.4`, `timeDelayOnOverHeat 2`, 2-tick
  interval): each shot cycle adds 0.04 and cools one tick (0.0133). Net +0.0267 per shot,
  so it overheats after about 38 rounds (≈2.5 s of fire). It is then locked for 2 s. After
  that it cools at 0.4/s and may fire again as soon as heat drops below 1.0.
  [inferred: in practice the player must let go for heat to drain, or the gun "stutters" one
  shot at a time just under 1.0.]

## 9. Charge weapons: `velocityDependentOnHeat` [exe+data]

Grenades use this. Here "heat" is a **charge**:

- While fire is held, the charge grows by `heatAddWhenFire` per tick, up to 1.0
  (grenades: 0.03/tick, so a full charge takes 34 ticks ≈ 1.1 s).
- On release with charge > 0.01, the grenade is thrown at `velocity × charge`
  (grenades: up to 25 m/s). The charge then resets to 0.
- Charge weapons never overheat.
- [inferred] There is also a press path that sets the charge straight to 1.0. Which input
  path the retail grenade uses must be tested (see Open questions).

## 10. Projectile flight [exe+data]

### 10.1 Physics flavours

Projectile templates enable, by default, **mobile + collision + response + point**
physics. Scripts switch these off one by one:

| Kind | Physics | Retail examples |
|---|---|---|
| Point projectile | moving point + swept segment test | all bullets, tank shells, artillery, rockets |
| Body projectile | full rigid body with bouncing response (`setHasPointPhysics 0`) | grenades, mines |

### 10.2 Integration (each 30 Hz tick, 4 sub-steps) [exe]

```
a = (0, g * gravityModifier, 0) + drag acceleration        // g = -10
repeat 4 times:  v += a * dt/4 ;  x += v * dt/4
```

Semi-implicit Euler with acceleration held constant over the tick. Per tick:
`v' = v + a·dt` and `x' = x + v·dt + 0.625·a·dt²`.

- **`gravityModifier` default is 1.0.** Every retail bullet sets `gravityModifier 0`, so
  bullets fly straight. Tank shells and artillery do not set it: they get full gravity.
  Bazooka/Panzerschreck rockets use 0.2.
- **Drag**: the physics node supports drag, proportional to (velocity − wind) × π·r² ×
  drag / mass, and up to 25× stronger when submerged. No retail `Projectile` sets drag; the
  `drag` lines in the scripts belong to particle effects. [inferred: drag = 0 for all retail
  projectiles.]
- No air-density or Magnus terms.

### 10.3 Lifetime

- `timeToLive` is a CRD sampled at spawn (template default 3 s; bullets 1 s; tank and
  artillery shells 10 s; MG bullets 3 s).
- At expiry: `hasOnTimeEffect 1` → the projectile **detonates** (grenades). Otherwise it is
  removed silently.

### 10.4 Proximity fuse

- `explodeNearEnemyDistance R > 0` (default −1 = off): after the projectile has lived longer
  than `ProximityFusePrimer` seconds (default −1 = at once), every tick it looks for objects
  within R. It detonates if a qualifying **vehicle** is close enough. Soldiers never trigger
  it.
- Retail users: AA guns (R 10, primer 0.1), Flak 38 (10), ship AA (10), sea mines (50),
  land mines (3).
- [inferred] The vehicle filter compares mass and height difference (aircraft count as
  "near" by height band). Details are left open.

### 10.5 Tracers

- `setTracerTemplate <tmpl> <CRD>`: every N-th round is replaced by the tracer template.
  N is drawn from the CRD each time a tracer is used (MG42 and Browning:
  `CRD_NONE/2` → every 2nd round).
- `Tracer_Projectile` is an ordinary collidable projectile (velocity, gravity 0, TTL 3 s),
  so a tracer is a **real bullet**, not a cosmetic copy. It can hit and deal damage like the
  round it replaces [inferred; confirm with the damage spec].
- `tracerScaler` (tracer: 50) stretches the tracer mesh along its velocity as it ages:
  length factor ≈ min(age × speed × 20, speed / tracerScaler). Visual only.
- Non-tracer projectiles faster than 150 m/s get render/physics flags that mark them as
  "fast" [inferred: not drawn]. So bullets are invisible and tracers are the only visible
  rounds.

## 11. Collision test along the path [exe]

Point projectiles are **not hitscan**. Every tick, after integrating:

1. Build the **swept segment** from `x − v_rel·dt` to `x`. `v_rel` is the velocity relative
   to the object being tested, so moving targets are handled.
2. Test the segment against:
   - the **terrain** heightfield;
   - the **water plane**: a hit where the segment crosses the water height at that x/z.
     If `detonateOnWaterCollision 0`, water hits are ignored (default 1);
   - **object collision meshes**: each object's collision LOD 1, the projectile/bullet
     LOD, from the broad-phase candidates.
3. Of all hits found this tick, keep the **earliest** (farthest from the segment's end)
   and deliver that one hit to the projectile.
4. Hits on collision material **90** are skipped [inferred: shoot-through material, e.g.
   foliage/fences; check materialmanagerdefine].
5. **Self-hit guard**: a projectile never hits the soldier of the player who fired it.

### 11.1 Server lag compensation (soldiers only)

On the **server**, when a projectile owned by a **remote player** is tested against an
**on-foot soldier**, the soldier's collision mesh is temporarily moved back in time:

```
rewind = collisionLatency (default 0.1 s) + min(shooter ping, 0.2 s)
ticks  = min(14, rewind * 30)              // fraction kept
pos    = lerp between two entries of the soldier's 16-tick position history
```

After the test, the soldier is put back. Soldiers inside vehicles, and vehicles, are not
rewound. `collisionLatency` is a console variable.

### 11.2 What a hit does to the projectile (handoff to damage spec)

When the earliest hit is delivered:

- The hit (target, contact point, normal, material) goes to the damage system. If the
  projectile template's `material` is unset, the struck surface's material is used.
- `isSticky 1` + hit object → the projectile attaches to the object and keeps living.
- `dieAtObjectHit 1` + hit object → it dies.
- Hit on world/terrain → it dies if `dieAfterColl 1` (**default 1**) or
  `hasCollisionEffect 1`. Otherwise the response physics bounces it (grenades:
  `dieAfterColl 0`).
- On death, projectiles with `damageType` 1 or 4 explode (radius / `material2` /
  `forceOnExplosion` → damage spec).

**No penetration, no bullet ricochet.** A bullet stops at the first thing it touches. The
only "ricochet" is a body projectile (grenade) bouncing.

### 11.3 Damage-at-range input

A projectile remembers its spawn point. The damage system uses distance from that point for
`minDamage` / `distToStartLoseDamage` / `distToMinDamage` falloff (described in the damage
spec).

## 12. Client and server roles [exe+data]

- **Projectiles without `networkableInfo`** (all bullets, tracers, tank and artillery
  shells, rockets) are **spawned locally on every peer** whenever a weapon fires. The
  local shooter sees the shot at once. Every peer computes the same spread from the shared
  tick number (4.3). These projectiles are never replicated.
- **Projectiles with `networkableInfo`** (`ProjectileInfo`: grenades, land mines, explosive
  packs, floating mines) are spawned **only on the server** and replicated to clients as
  networked objects. A client's weapon skips spawning them.
- Lag compensation (11.1) runs on the server only.
- [inferred] The server's copy of each local-spawn projectile is the one that counts for
  damage. A client's copy is visual and predictive. Fire events reach other peers as weapon
  input/state through the vehicle or soldier networkable. To confirm against the network spec.

---

## 13. Worked examples [exe+data]

### K98 (bolt rifle)
- `velocity 1000`, projectile `gravityModifier 0`, TTL 1 s → straight line, 1000 m range,
  about 33 m per tick. One swept segment of ~33 m is tested per tick.
- Semi-auto (`fireOnce 1`), one shot per 82 ticks (2.73 s). 5 magazines × 5 rounds.
  `reloadTime 1.6`, and reloading throws away the rounds left in the magazine.
- Spread: `minDev 0.25` and `fireDev 0 0 0`, so a stationary shooter always has D = 0.25:
  ±0.25 m per axis at 100 m, in any stance.
- Running (`setSpeedDev 1.5 0.4 0.4 0.1`, standing m = 1): grows by 0.4 − 0.1 = 0.3 per tick
  up to the cap of 1.5 (5 ticks). D = 1.75 → ±1.75 m at 100 m. After stopping it decays
  0.1/tick (15 ticks). Prone (m = 0.5): cap 0.75, decay 0.2/tick.
- Jumping (`setMiscDev 2.5 2.5 0.1`): reaches the cap of 2.5 in one tick.
- Recoil: kick up uniform [1.2, 1.2], left-right uniform [−0.1, −0.3], go-back curve.
- K98Sniper: `velocity 2000` (2000 m range at TTL 1 s), `setSpeedDev 0.8 0.2 0.2 0.1`,
  scoped, `unZoomBetweenFireTime 3`.

### Thompson (SMG)
- `velocity 1000`, gravity 0, TTL 1 s. Automatic, 3-tick interval (600 rpm). 5 × 30 rounds,
  `reloadTime 4.8`.
- `setFireDev 2.0 0.35 0.06`, `setMinDev 0.4`, `setDevMod 1.2 1.05 0.9`.
  Standing still on full auto: each shot +0.35, decay 0.06/1.2 = 0.05 per tick × 3 ticks.
  Net +0.20 per shot → fire deviation caps at 2.0 after 10 shots (1 s). D goes from 0.4 to
  2.4 (±2.4 m at 100 m). After release it decays to the floor in 40 ticks (1.3 s).
  Prone (m 0.9): decay 0.067/tick.
- Recoil: up uniform [0.21, 0.25] × m, sideways uniform [−0.1, 0.1] × m, go-back.
- Thompson projectile falloff: `minDamage 0.5`, `distToStartLoseDamage 50`,
  `distToMinDamage 100` (weapon-level values; the damage spec decides the priority over the
  projectile-level 40/80).

### MG42 (stationary)
- `velocity 1000`, bullet gravity 0, TTL 3 s → up to 3000 m.
  `projectilePosition 0/0/2`.
- 2-tick interval (900 rpm), one 500-round belt, `autoReload 1`, `reloadTime 0.1`.
- `setFireDev 0.9 0.25 0.05`, `setMinDev 0.7` (no stance terms; generic FireArms).
  Full auto: +0.25 per shot, −0.05 × 2 per shot → net +0.15 → cap 0.9 after 6 shots.
  D = 1.6.
- Every 2nd round is a `Tracer_Projectile`.
- Heat: overheats after ≈38 continuous rounds; 2 s lockout (section 8).
- `recoilSpeed 50` (barrel animation only; no soldier recoil on stationary guns).

### Sherman main gun
- `velocity 100` (yes, 100 m/s), shell gravity 1.0 (default) → g = −10, TTL 10 s.
- Drop: 5 m after 1 s (100 m out), 20 m after 2 s (200 m). The gunner must aim well above
  the target. That is the characteristic BF1942 tank arc.
- 86-tick interval (2.87 s). `fireingForce 110` impulse rocks the tank.
  `recoilSpeed 10 / recoilSize 3`: barrel slides back over ~0.31 s.
- No deviation set: all deviation is 0, so the shell flies exactly along the barrel.
- `addRootSpeed` default 1: the tank's own velocity is added to the shell.
- Hits: point physics, first contact kills the shell (`dieAfterColl` default 1), and
  `damageType 1` makes it explode (`material2 206`, default radius 10).

### Priest / Wespe artillery
- Priest: `velocity 100`, gravity 1.0, TTL 10 s, ~150–151-tick fire interval (~5 s), explosion
  `radius 15`. `projectilePosition 0/0/1`.
- Without the lifetime limit, the 45° range would be v²/g = 1000 m. But the shell is
  removed after 10 s with no detonation (no `hasOnTimeEffect`). It only lands if its time
  of flight is under 10 s: elevation ≤ 30°, giving a **maximum effective range ≈ 866 m**.
  Higher-angle shots vanish in mid-air.
- BF1942 1.61 has **no mortar** (mortars arrive with Secret Weapons of WWII). Hand-thrown
  indirect fire = grenades (below).

### Stick grenade (GrenadeAxis)
- Charge weapon: 0.03 charge/tick, thrown at 25 × charge m/s (full charge after ~1.1 s).
- `fireDelay 0.8`: the first throw after the weapon is created spawns 0.8 s after the
  release; a later throw is deferred only if it comes within 0.8 s of the previous one
  (section 3, step 2). `rotationalSpeed 8/0/0` tumble.
- Body physics (no point physics), bounces (`dieAfterColl 0`), detonates at 3 s
  (`hasOnTimeEffect 1`), `radius 15`.
- Networked (`ProjectileInfo`): spawned on the server only.

---

## Respawn implementation notes

1. **Fixed 30 Hz weapon/projectile tick, like retail.** The Respawn simulation runs at a
   fixed 30 Hz, so the per-tick script constants (deviation adds and decays, recoil curve
   lengths, the 1/30 cooling divisor, whole-tick fire intervals) apply unchanged. Weapons and
   projectiles step inside that fixed-step loop, independent of render rate; rendering
   interpolates projectile positions between ticks. The tick number is also the spread and
   recoil seed (4.3, 6), so it must be the same counter on every peer.
2. **Deterministic spread is a protocol feature.** Use a seeded generator keyed by
   `(tick, barrel_index)` so client and server agree without sending per-bullet data. Use our
   own 1024-entry table generated from a fixed seed. Bit-matching the original table only
   matters for retail interop.
3. **Template structs**: `FireArmsTemplate` with the fields in sections 3–9 and the defaults
   listed (magSize 30, numOfMag 3, reloadTime 1, roundOfFire 10, velocity 200,
   addRootSpeed 1, goBackOnRecoil 1, inputFire 8, inputReload 24, everything else 0).
   `ProjectileTemplate` defaults: gravityModifier 1, TTL 3 s, radius 10, dieAfterColl 1,
   detonateOnWaterCollision 1, minDamage 1, explodeNearEnemyDistance −1,
   ProximityFusePrimer −1, forceOnExplosion 150, physics flags all on.
4. **Point projectiles**: swept segment per tick against terrain heightfield, water plane,
   and the bullet LOD of object collision meshes. Pick the earliest hit and give each
   target object its own relative velocity. 1000 m/s gives 33 m segments, so the
   broad-phase must handle long thin queries.
5. **Integrator**: implement the 4-sub-step semi-implicit Euler exactly. With constant
   gravity it differs from the analytic parabola by 0.625 vs 0.5 · a·dt² per tick
   (≈ 1.4 mm extra drop per tick at g = −10, growing linearly: ≈ 8 cm after 2 s of
   flight). Using it keeps shell arcs matching the original.
6. **Ammo model**: a `VecDeque<i32>` of magazines; reload pops the front (throwing away the
   rest of the rounds). Infinite = refill.
7. **Server-side lag compensation**: keep 16 ticks of soldier positions and rewind on-foot
   soldiers by `collisionLatency + min(ping, 0.2)` (cap 14 ticks) for remote shooters.
8. **Networking split**: local-spawn for non-networkable projectiles, server-spawn and
   replication for networkable ones. Mark each template by whether it has a networkable
   info, as the original does.
9. **Script compatibility traps**: `roundOfFire` is rounds per second. `setFireDev` script
   order is (max, add, dec). `setSpeedDev`/`setTurnDev` take (max, add, add, dec) and
   `setMiscDev` (max, add, dec). `setDevMod` order is stand, crouch, prone. Template values
   like `gravityModifier` on a `Projectile` are plain floats, while on effects they are
   CRDs. The parser must accept both.

## Open questions / experiments

1. **Stance index order** for `setDevMod`: confirm 0 = stand, 1 = crouch, 2 = prone in-game
   (fire prone vs standing with a K98 while moving and compare spread).
2. **Speed-deviation axes**: which movement input feeds `add1` vs `add2` of `setSpeedDev`
   (strafe vs forward). Retail values are always equal, so this only matters for mods.
3. **Misc deviation trigger**: jumping, airborne, or landing?
4. **Recoil units and sign**: measure camera pitch change per K98 shot to calibrate
   look-input units to degrees.
5. **Fire-interval off-by-one**: record a Thompson and an MG42 at 30 Hz (demo or frame
   capture) to confirm 3 and 2 ticks.
6. **Grenade charge input path**: does a tap throw a ~1 m/s lob (charge 0.03) or full
   strength? Measure short-tap vs held throw distance.
7. **MG42 overheat**: confirm ≈38 rounds to overheat and the 2 s lockout with no cooling.
   Check whether holding the trigger after lockout gives single "stutter" shots.
8. **Tracer damage**: does a tracer round deal the weapon's normal damage? Its template has
   its own `material 225`.
9. **Material 90**: what surface is it, and is it really shoot-through?
10. **Fast-projectile flag (>150 m/s)**: confirm it only hides rendering and does not
    change collision.
11. **Proximity fuse vehicle filter**: work out the mass and height rules exactly (AA vs
    aircraft).
12. **Remote fire replication**: how does a remote soldier's shot reach other clients
    (input replication vs fire event)? Read with the network spec.
13. **physicsFrequency**: the per-template `physicsFrequency` value may sub-step physics
    for some objects. Check whether any projectile path uses it.
14. **Ammo decrement point**: confirm one round per projectile for multi-barrel volleys.
15. **Grenade fire delay**: confirm that only the first throw after picking up/switching to
    a grenade is delayed by `fireDelay`, and whether switching weapons re-creates the weapon
    (restarting the delay).
16. **Weapon vs projectile damage falloff**: which of the Thompson's weapon-level (50/100)
    and projectile-level (40/80) falloff values wins. Settle with the damage spec.
