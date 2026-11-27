# Hit detection and damage (BF1942 1.61 behaviour)

Status: first complete draft. Written from study of the retail 1.61 program and the
shipped `.con` scripts (`Game/bf1942/game/materialmanager*.con`, `damage_system/*.con`,
`collision_armor/*.con`, `Objects/**`) and the shipped collision meshes. It describes
behaviour in neutral terms; it contains no original code.

Scope: everything after "a projectile (or explosion, or collision) touches something":
material tables, the damage formula, how damage reaches hit points, explosions, soldier
hit zones, vehicle armour zones, friendly fire, kickback, team kills and who is
authoritative. How a projectile flies and finds its first contact is in
`weapons-and-projectiles.md` (sections 10 and 11). Collision (impact) damage is in
`simulation-and-movement.md` 5.4; it uses the same material table as here.

Tags: **[exe]** seen in the 1.61 program, **[data]** seen in shipped scripts/meshes,
**[exe+data]** rule from the program, values from the data, **[inferred]** our reading,
not directly confirmed (each should become an experiment).

Units: metres, seconds, hit points (HP). The simulation runs at a fixed 30 Hz.

---

## 1. Overview [exe]

```
projectile contact  ──►  direct damage  = base × falloff(range) × damageMod(att,def) × angle
     │                                   (one target, the struck surface's material)
     └─ damageType 1 ─►  explosion       = base2 × damageMod(att2,def) × radial(d) per object
                                          (every armoured object in the radius)
both ──► friendly-fire scale ──► hit point loss on the target's armour ──► death / critical
                              └─► kickback to a team-killing attacker
```

- All damage is computed **on the server only**. Clients simulate projectiles and play
  impact effects locally but never change hit points (section 10).
- A target can take damage only if it has an **armour** component
  (`ObjectTemplate.hasArmor 1`). Without armour a hit only plays effects and, for
  explosive rounds, still explodes.
- Damage is a float. Hit points are floats at run time; a value at or below 0.001 is
  treated as 0 (dead).

## 2. Material table [exe+data]

### 2.1 Materials

The **MaterialManager** holds up to 256 materials (ids 0..255 used by the data, plus a few
higher ids for later weapons, e.g. 256 DP, 257 bayonet). Each material record has:

| Field | Script command | Default | Meaning |
|---|---|---|---|
| attack group | `materialAttGroup` | -1 | row used when this material **deals** damage |
| defence group | `materialDefGroup` | -1 | column used when this material **receives** damage |
| damage | `materialDamage` | 0 | **base damage** when this material is the attacker |
| friction | `materialFriction` | 1.0 | contact physics (simulation spec) |
| elasticity | `materialElasticity` | 0 | contact physics |
| resistance | `materialResistance` | 0.01 | contact physics |

`MaterialManager.material <id>` selects (creating if needed) the record that the following
lines modify. In the shipped data every material uses its own id as both its attack and
defence group, except a few aliases (120 → group 119, 166 → group 165) [data].

An unknown material id falls back to material 0 [exe].

### 2.2 Material-pair cells

A sparse 2-D table of **cells** indexed by `[attackGroup][defenceGroup]`:

```
MaterialManager.attGroup 219          rem K98 bullet ...
MaterialManager.defGroup 40           rem ... hitting a soldier's head
MaterialManager.damageMod 10
MaterialManager.setEffectTemplate e_blood01
```

- `attGroup`/`defGroup` select a cell, creating it on first use. A newly created cell has
  `damageMod 1.0` and no effect [exe].
- `damageMod` sets the multiplier; `setEffectTemplate` sets the impact effect spawned at
  the contact point (blood, sparks, dust). `setCell` exists too (used 9 times) [data].
- **A pair with no cell has damageMod 0** (no damage) and no effect [exe]. So anything not
  listed in the tables is harmless, e.g. the Sherman shell's splash material 206 has no
  cells for tank armour 50-52 and so never damages tanks.
- Caution for data authors: because creating a cell gives it 1.0, a cell created only to
  attach an effect deals full damage [exe; easy to trip over].

The tables are loaded from `materialmanagerdefine.con` (materials) and
`materialmanagersettings.con`, which also `run`s one file per weapon in `damage_system/`
[data]. The shipped data defines ~6 700 cells and ~5 000 effect bindings [data].
`MaterialManager.getDamageMod`/`dumpMaterialList` are query/debug commands [exe].

### 2.3 Material id conventions in the shipped data [data]

| Ids | Use |
|---|---|
| 0-15 | terrain: 0 default, 1 water, 2-3 grass, 4-6 dirt/mud, 7 outside map, 8 gravel, 9 frozen, 10-11 sand, 12 rock, 13-15 roads |
| 39-69 | armour classes: **40 soldier head**, **41 soldier torso**, **42 soldier limbs**, 43-44 scout cars/jeeps, 45-49 light armour, 50-52 tank hull zones (sections 7), up to 69 other vehicles |
| 70 | grenade body (friction/elasticity 2.0) |
| 72 | PT-boat armour |
| 79-120, 165-195 | static objects / buildings (96-98 stairs, high friction) |
| 199-209 | **splash (explosion) materials**, e.g. 200 bazooka splash, 205 grenade splash, 206 tank-shell splash |
| 210-229 | hand weapons: 210-211 knives, 212 shovel, 213 aircraft guns, 214-215 pistols, 216-217 SMGs, 218-219 rifles, 220-221 auto rifles, 222-223 assault rifles, 224-225 MGs, 226-227 bazookas, 228-229 AA |
| 230-249 | vehicle guns (236/237 allied/axis light tank, 238/239 heavy tank, ...) |
| 250-255 | naval guns |
| 256, 257 | DP, bayonet (added later) |

Base damage (`materialDamage`) examples: rifle/SMG/pistol bullets 5; BAR 9; StG44 7;
MG 7 (224) / 5 (225); DP 6.2; bayonet 12; knives and shovel 4; bazooka 10; light tank
shell 10; heavy tank 13 (allied) / 11 (axis); battleship 20; splash 10 (204: 20,
207: 4, 208-209: 8); terrain 30; soldier/armour materials 0-10 [data].

## 3. Direct-hit damage formula [exe]

When a projectile's first contact (weapons spec 11) is an object with armour, the
server computes:

```
damage = base × rangeFactor × damageMod(attMat, defMat) × angleFactor
```

### 3.1 Base

- `attMat` is the projectile template's `material`. If the projectile has no material, the
  struck surface's material is used instead [exe].
- `base = materialDamage(attMat)` (section 2.1).

### 3.2 Range factor (distance falloff)

Distance `d` is measured from the projectile's **spawn point** to the contact point
(straight line, not path length). With the projectile template's `minDamage` (`m`,
default 1), `distToStartLoseDamage` (`d0`, default 0) and `distToMinDamage` (`d1`):

```
if m >= 1 or d0 <= 0:      rangeFactor = 1          (falloff disabled)
elif d <= d0:              rangeFactor = 1
elif d >= d1:              rangeFactor = m
else:                      rangeFactor = m + (1 - m) * (d1 - d) / (d1 - d0)
```

i.e. linear from 1.0 at `d0` to `m` at `d1`, flat beyond. Rifles set no falloff
(full damage at any range); SMGs and pistols use it [data].

These are **projectile** template settings. The same commands written into a weapon
(`FireArms`) template, as `thompson/objects.con` does (`minDamage 0.5`,
`distToStartLoseDamage 50`, `distToMinDamage 100`), are not accepted there: the commands
only work while a projectile template is active [exe], so those weapon-level lines have
no effect and the projectile values (`ThomsonProjectile`: 0.5 / 40 / 80) apply
[exe+data; effect inferred: confirm the console error at load].

### 3.3 Material pair

`damageMod(attMat, defMat)` is the cell `[attGroup(attMat)][defGroup(defMat)]` (2.2).
`defMat` is the material of the **struck collision face** (vehicles, section 7) or of the
**struck skeleton bone** (soldiers, section 6). It is *not* the object's
`ObjectTemplate.material` (that one is used for explosions, section 5).

### 3.4 Impact angle factor

```
c = | dot( normalize(projectile velocity), normalize(surface normal) ) |   // 1 = head-on
angleFactor = a + (1 - a) * sin(c * π/2)
```

`a` is the target armour's `angleMod` (default 1.0). With `a = 1` the factor is always 1;
with `a = 0` a grazing hit (c → 0) does no damage and a perpendicular hit full damage
[exe]. Every shipped `angleMod` is 1 (soldiers and 13 others) and the rest use the
default 1.0, so **the angle factor never changes damage in retail data** [data]. Keep it
for mods.

### 3.5 Threshold and dispatch

- If `damage > 0.01` it is sent to the game logic for application (section 4) together
  with the attacker (player id, team, weapon/vehicle) and the hit position [exe].
  Smaller values are dropped.
- A projectile never damages the object it was fired from / its owner's soldier
  (self-hit guard, weapons spec 11) [exe].
- Independently of damage, the cell's effect template (if any) is spawned at the contact
  point on every peer that simulates the projectile [exe].
- Then, if the projectile has `damageType 1` and `hasCollisionEffect 1`, it also
  **explodes** at the contact point pulled 0.1 × the travel direction (section 5) [exe].
  Hits on objects without armour (and on terrain/water) still do this.

Note `ObjectTemplate.damageMod` and `speedMod` on the armour (`damageMod` default 1.0) are
not used by the projectile formula [exe as far as seen]; `speedMod` belongs to
collision damage [inferred; see simulation spec 5.4].

## 4. From damage to hit points [exe]

### 4.1 Pipeline (server)

1. **Friendly-fire scale** (section 8): if the target is controlled by a player on the
   attacker's team, the damage is multiplied by the matching friendly-fire factor.
   Empty vehicles and unteamed attackers are never scaled.
2. **Record attacker**: the target armour remembers the last attacking player and the
   hit position relative to the target (used for kill credit and the hit indicator).
3. **Hit indicator** (when `game.serverHitIndication` / setting `hitindication` is on):
   for each player inside the target, the direction to the hit is reduced to one of
   **8 compass sectors** relative to that player's view (boundaries at ±22.5°, ±67.5°,
   ±112.5°, ±157.5°) and an intensity `clamp(damage / maxHitPoints, 0, 0.75)`. The
   local player gets it on the HUD; remote players get a `GEHitFromPos` event (3-bit
   sector, 8-bit intensity) [exe; quantisation inferred].
4. **Death check**: if `hp - damage < 0.001` the victims (all players in the target) are
   killed and scored (section 9) before the HP change.
5. **Kickback** (section 8) to the attacker when a teammate was hurt.
6. **HP change**: `hp = hp - damage`, and if `hp < 0.001` then `hp = 0`.

Healing (medic, `healFactor`/`selfHealFactor`) and repair (`repairFactor`) add HP, capped
at `maxHitPoints` [exe+data; rates belong to a gameplay spec].

### 4.2 State changes on each HP change

Every HP change is compared with the armour's `criticalDamage` threshold `c`:

| Transition | Event (ours) |
|---|---|
| HP drops to ≤ 0.001 | **Destroyed**: object flagged dead, "destroyed" notification, death explosion (4.4), wreck/effects |
| HP goes from above `c` to ≤ `c` | **Critical**: e.g. tank catches fire |
| HP goes from ≤ `c` to above `c` | **Repaired out of critical** |

When HP drops, the owning player's client is notified (when the server-side
`hitindication`-like setting is on) [exe; exact setting unclear].

### 4.3 Armour effects

`ObjectTemplate.addArmorEffect <hp> <effect> <offset>` attaches effects that run while
HP ≤ `<hp>`; 0 = when destroyed, -1 = destroyed in water [exe+data]. At most 32 effects per
damage level ("TBM: can't have more then 32 damage Effects") [exe]. Sherman:
`50 e_PanzDamage`, `12 e_PanzFire`, `0 e_ExplGas / e_scrapmetal / e_scrapmetalsmoke`,
`-1 WaterWaterExplosion` [data].

### 4.4 Death explosion

If the armour's `explosionDamage > 0.001`, the destroyed object explodes at its position
with `explosionRadius`, `explosionMaterial`, `explosionDamage` and `explosionForce`
(section 5), credited to the last attacker [exe]. Sherman: radius 8, damage 5 [data].
Soldiers have `explosionDamage 0` (no explosion) [data].

### 4.5 Over-time HP loss (armour tick) [exe+data]

Every tick the armour updates, but HP loss from these sources is applied **once per
accumulated second** (`amount × elapsed`, elapsed ≈ 1 s):

| Source | Condition | Amount (HP/s) | Applies to |
|---|---|---|---|
| Critical damage | `hp ≤ criticalDamage` and `hpLostWhileCriticalDamage ≠ 0` | `hpLostWhileCriticalDamage` (default 1) | vehicles only (not soldiers) |
| Upside down | `hpLostWhileUpSideDown > 0.01`, object on the ground/in contact, object up-axis y < 0.3 | `hpLostWhileUpSideDown` (default 1) | vehicles only |

Water damage runs on its own timers every tick:

| Source | Condition | Behaviour |
|---|---|---|
| Water | `damageFromWater 1` and the object counts as in water (soldier: submerged state; vehicles: below the water surface) | a timer starts at `waterDamageDelay`, counts down by dt; when it goes below 0 the object loses `hpLostWhileDamageFromWater` and the timer restarts at 1.0 s; leaving water resets it to the delay |
| Deep water | `damageFromDeepWater 1` and deeper than the deep-water depth | same with `deepWaterDamageDelay` and `hpLostWhileDamageFromDeepWater` |

Defaults: all `hpLost*` 1.0, delays 0. These ticks go through the same damage entry
point with no attacker (no friendly-fire scale, no kill credit beyond the last
attacker) [exe; credit rule inferred]. Examples [data]: Sherman `criticalDamage 12`,
`hpLostWhileCriticalDamage 1.5` (a burning Sherman at 12 HP dies in 8 s unless
repaired), `hpLostWhileUpSideDown 10` (10 s), `hpLostWhileDamageFromWater 10`. Soldier:
`DamageFromWater 1`, `WaterDamageDelay 90`, `hpLostWhileDamageFromWater 1` (1 HP/s after
90 s submerged [units inferred]).

Also: `damageForBeingOutSideWorld` (object and global setting) damages objects outside
the playable area [exe; behaviour not studied]. `Object.damage` / `Object.handleDamage`
are script commands that apply damage directly [exe].

## 5. Explosions [exe]

Triggered by explosive projectiles (`damageType 1`: on contact if `hasCollisionEffect 1`,
or at the end of life, e.g. grenades with `hasOnTimeEffect 1`) and by death explosions.
Inputs: centre `p`, `radius R`, splash material `M2`, base damage `B`, owner, force,
vertical modifier `YMod`.

For a projectile: `R = radius` (default 10), `M2 = material2`, `B = materialDamage(M2)`,
force from `forceOnExplosion` (default 150), `YMod = YModOnExplosion` [exe].

On the **server** only, every object whose bounds intersect the sphere is visited, and
also the parts/occupants attached to it. For each object `o` with armour:

1. **Soldier cover test**: for soldiers, a visibility test between the explosion and the
   soldier; if blocked, no damage [exe; test details inferred: probably a ray against
   terrain/static objects].
2. Skip the object excluded by the caller (the projectile's own owner object unless
   `damageOwner 1`) [inferred].
3. `mod = damageMod(M2, o.material)` using the object's **`ObjectTemplate.material`**
   (soldier: 40, Sherman: 50), not per-face/bone materials.
4. Distance `d = |(o.pos - p)| ` with the vertical component scaled by `YMod`.
   If `d < R`: `radial = clamp((R - d) / R, 0, 1)` (linear, 1 at the centre, 0 at R).
5. `damage = radial × mod × B × scale` (`scale` 1 for normal explosions).
6. Friendly-fire scale with the **on-splash** factors (section 8).
7. If the result > 0: apply through section 4, and push the object: impulse along the
   dominant local axis facing away from the blast, `force × radial × explosionForceMod`,
   capped by the target's `explosionForceMax` (soldier 600, `explosionForceMod 75`); soldiers
   in some states take 1/10 of the push, and soldiers also get an upward kick that
   shrinks with distance [exe; constants partly inferred].

Splash damage on soldiers uses material 40 (the head row!): grenade splash 205 vs 40 has
`damageMod 12`, so one grenade (`radius 15`, `B = 10`) deals `120 × radial` [data].

## 6. Soldier hit zones and headshots [exe+data]

A soldier's projectile collision is its **skeleton collision bones** from
`CommonSoldierData.inc`: `setSkeletonCollisionBone <bone> <radius> <up/down adjust>
<material>` [data]:

| Bone | Radius | Adjust | Material (zone) |
|---|---|---|---|
| Bip01_Head | 0.02 | 2 | **40 head** |
| Bip01_Spine2 | 0.08 | -0.45 | **41 torso** |
| Bip01_L/R_Forearm | 0.02 | 0.0 | 42 limbs |
| Bip01_L/R_Calf | 0.03 | 0.3 | 42 limbs |
| Bip01_L/R_Foot | 0.035 | 0 | 42 limbs |

The bones follow the animated skeleton (stance, aim), and the server tests the
lag-compensated pose (weapons spec 11.1). Bone shapes are capsules/spheres around the
bone with the listed radius; the meaning of the "adjust" value (2 for the head) is not
confirmed [inferred]. `ObjectTemplate.geometry BodyCollision` is the soldier's body for
physics/vehicle contact, not for bullets [inferred].

A **headshot** is simply a hit on material 40; there is no special rule, only bigger
`damageMod` values in the tables. Soldier HP: `HitPoints 30`, `MaxHitPoints 30` [data].

Typical damageMods vs (head 40 / torso 41 / limbs 42) [data]:

| Weapon (att material, base) | 40 | 41 | 42 | Damage head/torso/limb |
|---|---|---|---|---|
| K98 (219, 5) | 10 | 4 | 2 | 50 / 20 / 10 |
| Thompson (216, 5) | 3 | 1.8 | 1 | 15 / 9 / 5 (at ≤ 40 m) |
| Grenade splash (205, 10) | 12 | 4 | 4 | splash uses 40 only |
| Bazooka splash (200, 10) | 2.5 | 1.5 | 1 | splash uses 40 only |
| Tank shell splash (206, 10) | 8 | 8 | 8 | |

## 7. Vehicle armour zones via collision-face materials [exe+data]

A vehicle's projectile collision mesh (the bullet LOD of its collision geometry) carries a
**material id per face**. The struck face's id is `defMat` in 3.3, so armour thickness
is modelled by painting faces with different armour materials and giving each its own
row in the tables. There is no other per-zone logic [exe].

Sherman hull (`Sherman_Hull_M1`, +z is forward: the gun base sits at z +0.77) [data]:

| Material | Where (projectile LOD) | Area |
|---|---|---|
| 52 | front: glacis/nose (centroid z ≈ +2.4) and lower front | ≈ 5.5 m² |
| 51 | sides | ≈ 24 m² |
| 50 | top, rear, belly (centroid z ≈ -1.0) | ≈ 23 m² |

The turret (`Sherman_Tow_M1`) is mostly 52 with 50 underneath. `ObjectTemplate.material 50`
(used for splash) [data].

DamageMods vs light tank zones (50 / 51 / 52) [data]:

| Attacker | base | 50 rear/top | 51 side | 52 front |
|---|---|---|---|---|
| Sherman shell (236) | 10 | 10 | 5 | 4 |
| Panzer IV shell (237) | 10 | 10 | 5 | 4 |
| Bazooka direct (226/227) | 10 | 10 | 3.5 | 2.6 / 1.8 |
| Bazooka splash (200) | 10 | 0.1 | 0.1 | 0.1 |
| Splash 204 | 20 | 3.5 | 0.8 | 0.6 |
| Tank shell splash (206) | 10 | none (0) | none | none |

All shipped medium tanks (Sherman, Panzer IV, T-34, Tiger, M10, Chi-Ha, ...) use
`ObjectTemplate.material 50` and the 50/51/52 zone scheme [data]. Rifle bullets do almost
nothing to armour: K98 vs light armour 45 is 1.0 and vs 46-48 is 0 [data].

`collision_armor/*.con` (heavy/light/no/objective/plane/raft/ptraft armour) define the
**collision** (impact) rows for the same materials [data].

## 8. Friendly fire and kickback [exe+data]

Server settings (`game.server…` commands and the `<bf:setting>` names written to the
server's settings file) [exe]:

| Setting | Name in settings file | Stored | Used as |
|---|---|---|---|
| `serverSoldierFriendlyFire` | `soldierff` | integer percent | × 0.01, clamped 0..2 |
| `serverVehicleFriendlyFire` | `vehicleff` | integer percent | × 0.01, clamped 0..2 |
| `serverSoldierFriendlyFireOnSplash` | `soldierffonsplash` | integer percent | × 0.01, clamped 0..2 |
| `serverVehicleFriendlyFireOnSplash` | `vehicleffonsplash` | integer percent | × 0.01, clamped 0..2 |
| `serverKickBack` | `kickback` | float | multiplier |
| `serverKickBackOnSplash` | `kickbacksplash` | float | multiplier |
| `serverHitIndication` | `hitindication` | bool | 4.1 step 3 |
| `TKPunish` | `tkpunish` | bool | section 9 |

Game-logic defaults before settings are applied: soldier FF 0.3, vehicle FF 0.8, both
splash FF 1.0, kickbacks 0 [exe]. Server settings normally override these.

**Scale rule**: only when the attacker's team is 1 or 2 and the target is controlled by a
player whose team equals the attacker's team:

- target is a soldier → × soldier FF (direct) or × soldier FF on splash;
- target is anything else (vehicle with a driver/passenger) → × vehicle FF (direct) or
  on splash.

Empty vehicles and objects without a player take **full** damage from teammates [exe].
Self-damage (own grenade) is "same team", so it is scaled by the FF factor too
[inferred from the rule; check].

**Kickback**: after damage to a target whose occupant is on the attacker's team (and not
the attacker), the attacker's own object takes `damage × kickback` (direct) or
`damage × kickbackOnSplash`, if that exceeds 0.01. Kickback damage is applied with the
same pipeline but no attacker [exe].

`noFFSound 1` on a projectile suppresses the friendly-fire hit sound (grenades) [data].

## 9. Kills, team kills and punishment [exe, inferred]

When a hit kills (4.1 step 4), for each player inside the target:

- **No attacker** (environment, critical burn, water): the victim simply dies (counted as
  a suicide-like death) [exe].
- **Attacker on the other team**: kill score event (type "kill"), victim dies.
- **Attacker on the same team** (team kill), unless attacker = victim or either is a bot
  in some modes: TK score event, the attacker's TK counter +1, and the victim is
  marked with the attacker for the TK-punish prompt (`tkpunish`). If a TK limit is set and
  the counter reaches it, the attacker is killed/kicked [exe; exact limit setting
  inferred]. `spawnDelayPenaltyForTK` adds respawn delay; `timeToRemoveTK` on projectiles
  and `ScoreManager.TK`/`ObjectiveTK` set the score values [exe+data].
- A destroyed vehicle sends a `destroyVehicle` statistics record with the vehicle name and
  position [exe].
- Explosions report whether any enemy was hurt (used for statistics such as
  `setBulletsGivingDamage`) [exe].

## 10. Authority and networking [exe]

- **Server authoritative.** Damage, HP changes, deaths and kill credit happen only in the
  server's game logic; the armour HP subtraction itself refuses to run without the
  server-side game object. A listen server's local player goes through the same path.
- Clients simulate every replicated projectile and spawn impact effects from the
  material cells locally, so blood/sparks appear without a network message. They never
  apply damage.
- Clients learn HP through the replicated armour state of ghosts (networking spec 7) and
  deaths/kills through score events; the hit direction indicator arrives as
  `GEHitFromPos`.
- Hit detection against soldiers on the server is lag compensated (weapons spec 11.1);
  vehicles are not.
- A debug switch makes the local player invulnerable (all damage to objects of the local
  player returns 0) [exe; not exposed in normal play].

## 11. Worked examples [exe+data]

All on a server with FF settings 100%, angleMod 1 (retail).

**K98 vs soldier** (projectile material 219, base 5, no falloff; soldier 30 HP):
head 5 × 10 = **50** → one-shot kill; torso 5 × 4 = **20** → two hits; limb 5 × 2 = **10**
→ three hits. Range does not matter.

**Thompson vs soldier torso** (216, base 5, projectile falloff `0.5 / 40 / 80`, torso
mod 1.8): at 30 m `5 × 1 × 1.8 = 9` (4 hits to kill: 9×3 = 27 < 30); at 60 m
`rangeFactor = 0.5 + 0.5 × (80-60)/40 = 0.75` → `6.75` (5 hits); beyond 80 m `4.5`
(7 hits). Headshot within 40 m: 15 (2 hits).

**Colt vs soldier** (214, base 5, falloff `0.5 / 20 / 40`, mods head 3.5 / torso 2 /
limb 1): head at 10 m `17.5` (2 hits), at 30 m `17.5 × 0.75 = 13.1` (3 hits), beyond 40 m
`8.75` (4 hits); torso at 10 m `10` (3 hits).

**Bazooka vs Sherman** (Sherman 100 HP, critical 12): direct 226, base 10:
rear/top (50) `10 × 10 = 100` → destroyed in one hit; side (51) `35` → 3 hits; front (52)
`26` → 4 hits. Every hit also explodes with material 200 (`radius 4`, base 10, mod 0.1
vs material 50): at the contact point the hull centre is ~1-2 m away, so splash adds
`10 × 0.1 × (4-d)/4 ≈ 0.5-0.8`. After the third front hit (`100 - 78 = 22 HP`) the tank
is not yet critical; after the fourth it is dead.

**Sherman vs Panzer IV front** (236, base 10, mod 4): 40 per hit, so 3 hits
(100 → 60 → 20 → dead); with the second hit at 20 HP, still above `criticalDamage 12`.
Side 50 → 2 hits; rear 100 → 1 hit. Shell splash (206) never damages tanks (no cells).

**Grenade vs soldier** (GrenadeAxisProjectile: material2 205, base 10, `radius 15`;
splash vs soldier material 40 = mod 12; same team FF on splash 100%):
at 3 m `120 × (15-3)/15 = 96` (dead); at 10 m `120 × 5/15 = 40` (dead); at 12.5 m `20`;
at 14 m `8`. A soldier behind cover takes nothing (cover test). If the thrower's
teammate is at 10 m with `soldierffonsplash 50`, he takes 20; with
`kickbacksplash 0.5`, the thrower takes 10.

**Burning tank**: Sherman at 10 HP (≤ 12, critical) loses 1.5 HP each second: dead after
7 s (10 → 8.5 → … → ≈0), unless an engineer repairs it above 12.

## Respawn implementation notes

- **Material table**: `struct Material { att_group: i16, def_group: i16, damage: f32,
  friction: f32, elasticity: f32, resistance: f32 }` in a `Vec<Material>` indexed by id
  (grow to 258+). Cells: `HashMap<(u16 att, u16 def), Cell { damage_mod: f32, effect:
  Option<EffectId> }>`; lookup returns 0.0 when missing, `Cell::default()` has
  `damage_mod: 1.0`. Load from the retail `.con` files through the script interpreter;
  keep the "unknown id → material 0" fallback.
- **Armour component** on any object with `hasArmor`:
  `struct Armor { hp: f32, max_hp: f32, critical: f32, angle_mod: f32, material: MatId,
  hp_lost_critical: f32, hp_lost_upside_down: f32, water: WaterDamage, deep_water:
  WaterDamage, explosion: Option<ExplosionDef>, effects: Vec<(f32, EffectId, Vec3)>,
  last_attacker: Option<PlayerId>, second_accum: f32, dead: bool, critical_state: bool }`.
  Changes go through one `apply_hp_delta()` that fires Destroyed/Critical/Repaired.
- **One damage entry point** on the server: `fn damage(target, amount, cause: DamageCause)`
  with `DamageCause { attacker: Option<PlayerId>, team: Option<Team>, splash: bool,
  hit_pos: Vec3 }`. It applies FF scale, hit indicator, kill/TK scoring, kickback and the
  HP delta in the order of 4.1. Direct hits, explosions, over-time loss, collision damage
  and script `Object.damage` all call it.
- **Direct hit**: `base × range_factor × cell.damage_mod × angle_factor`, threshold 0.01.
  Store each projectile's spawn point. Pass the face material from the collision query
  (mesh face ids, soldier bone materials).
- **Explosion**: server-side sphere query (broad-phase), include attached parts and
  occupants, soldier cover ray, object material, linear radial falloff with `YMod` on the
  vertical axis, impulse capped by `explosionForceMax`.
- **Tick**: the sim is a fixed 30 Hz like retail. Water timers decrement by 1/30 per tick;
  the critical/upside-down accumulator applies after 30 ticks (≥ 1.0 s), multiplying by
  the accumulated time. Integer-tick accumulation avoids float drift.
- **Soldier hit zones**: capsules per collision bone from `setSkeletonCollisionBone`,
  posed from the animation on the server, rewound for lag compensation. Unit-test the
  K98 numbers above.
- **Networking**: clients never call `damage`. Replicate hp (and dead/critical flags)
  in the armour ghost state; send `GEHitFromPos` (3-bit sector, 8-bit intensity) to the
  hit player; impact effects stay client-local from the cell table.
- **Settings**: FF percent ints ×0.01 clamped to [0,2]; kickback floats; keep the
  retail game-logic defaults (0.3 / 0.8 / 1 / 1 / 0 / 0) for when no settings file is given.
- Keep this document free of program code; tests should use our own measurements.

## Open questions / experiments

All for a local offline setup (retail dedicated server + client), using the console
(`game.server…`, `MaterialManager.getDamageMod`) and HP readouts:

1. **Sherman one-shot from the rear**: confirm a bazooka/tank shell into material 50 does
   100 and destroys a full Sherman; confirm face orientation (52 = front).
2. **Thompson falloff source**: confirm weapon-level `minDamage` lines are rejected and the
   projectile's 40/80 values apply (shoot at 45 m vs 55 m).
3. **Soldier bone shapes**: capsule vs sphere, and the meaning of the "up/down adjust"
   column (head 2, spine -0.45). Measure hit boxes by firing at a stationary bot.
4. **Explosion cover test**: exactly what blocks it (terrain only? static objects?
   vehicles?) and from which point on the soldier it is cast.
5. **Explosion push constants**: soldier 1/10 condition, upward kick ratio, axis choice.
6. **`maxHitPoints` cap**: one armour setter clamps a value to 128; find which and whether
   vehicles with 500-10 000 HP are affected on clients.
7. **Water/deep-water** definitions (what counts as "in water" for soldiers; the deep-water
   depth), and confirm 90 s before a submerged soldier takes damage.
8. **Self-damage**: is a player's own grenade scaled by soldier FF on splash, or full?
9. **TK limit**: which setting is the TK-count threshold and whether reaching it kills or
   kicks; how `tkpunish` and `spawnDelayPenaltyForTK` interact.
10. **Hit-indicator intensity** quantisation (0.75 × 255?) and the HP-drop notification
    setting.
11. **Kill credit** for deaths from critical burn / upside-down / water after an enemy
    hit (does the last attacker get the kill?).
12. **Material 90** (skipped by bullets) and other shoot-through materials.
13. **`ObjectTemplate.damageMod`** on armour: confirm it is unused in hit damage.
