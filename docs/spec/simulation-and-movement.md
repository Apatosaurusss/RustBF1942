# Simulation loop, soldier movement and basic physics (BF1942 1.61)

Plain-language behaviour spec for Respawn. It describes **what the original engine
does** (order of operations, constants, formulas), not how its code is written. It
was produced by studying the retail `BF1942.exe` 1.61 and the retail scripts; it
contains no decompiled code, addresses or internal names, in line with the IW4L
approach described in the README.

### Provenance tags

- **[exe]**: behaviour or constant observed in the program itself.
- **[data]**: value taken from the retail scripts (`Objects.rfa`, `animations.rfa`,
  `Game/` scripts). Mods change these.
- **[exe+data]**: rule from the program, numbers from the scripts.
- **[inferred]**: our reading of partly-visible behaviour, or arithmetic on the above.
  Treat as a hypothesis until checked against the running game (see the last section).

Units: metres, seconds, kilograms, degrees unless noted. "Up" is +Y.

---

## 1. Main loop and simulation tick

### 1.1 Fixed simulation tick: 30 Hz [exe]

- The game world is simulated at a **fixed rate of 30 ticks per second**
  (tick length `dt = 1/30 s`). The same 30 Hz constant is the network update rate,
  the input sampling rate and the reference rate several gameplay formulas are
  normalised to (see 2.3 and 4.4).
- A tick clock keeps the time of the last consumed tick. Every frame it counts how
  many **whole** ticks have elapsed since then and advances by exactly that many
  ticks (the remainder carries over).
- [inferred] At 100 fps a typical frame runs 0 or 1 ticks; at 20 fps it runs 1 or 2.
- **Catch-up limit:** if more than 10 ticks are pending (a long stall, loading), the
  clock is reset to "now" and only **one** tick is run. The world-step runner has a
  second guard: if asked for more than 9 ticks at once it runs one.
- Player input is **sampled once per tick**, not once per frame: for every pending
  tick the engine reads the game-control map and each local player's input and
  queues one input record per tick.
- A client also counts ticks; its game time is `tickCount / 30`.

### 1.2 Frame rate and rendering [exe]

- Rendering is decoupled from the tick. The frame loop is capped by `lockFps`
  (console variable): the loop busy-waits until `1 / lockFps` seconds have passed
  since the previous frame. **Default `lockFps` is 100**; a render setting can
  switch it between 100 and 60. A **dedicated server uses 60** (twice the tick rate)
  and sleeps, instead of spinning, for the unused part of each frame.
- If a frame produces no new tick, it still renders (the `extrapolateFrame` debug
  variable exists, so rendered positions are extrapolated between ticks) [inferred
  for the exact extrapolation rule].
- `engineSpeed` (default 1.0) scales real time only on a special timing path (used
  outside normal play); on that path the frame time is clamped to at least 0.01 s.

### 1.3 Order of one frame [exe]

1. Wait for the frame cap (above).
2. Window/message pump and the input tick sampler (1.1); repeat until at least one
   tick is pending or the game is quitting.
3. Network: receive and process packets; then hand the pending tick count and
   `dt = 1/30` to the game-mode/network manager, which runs the **world step**
   (1.4) once per pending tick.
4. Dedicated server only: terrain/patch update and server bookkeeping.
5. Timers and scripted events (accumulated real time; fire when their period is
   reached).
6. Per-frame object housekeeping (deferred deletes, effects), sound, camera.
7. Render (not on a dedicated server), then menus/console overlay.
8. Dedicated server: sleep the rest of the frame.

### 1.4 Order of one world step (one 30 Hz tick) [exe]

Server (and listen server):

1. Apply this tick's input to every player's controlled object (soldier or vehicle
   seat). Bots' AI writes into the same per-player input records, so **AI runs before
   physics** and is indistinguishable from a human's input from here on.
2. Object update pass: every active object gets `update(dt)`. Objects live in a
   map keyed by id, so the order is by object id. The soldier's movement controller
   (section 2) runs here: it turns input into forces/velocity changes; it does not
   move the soldier itself.
3. Per-player vehicle/seat bookkeeping.
4. **Integrate** every awake physics body (section 4).
5. **Collision detection and response** (section 5): contacts, friction, damage.
6. Post-physics per-player work (camera, entering/exiting, kits).
7. Network send of this tick's state [inferred for exact placement].

The client step is the same shape with client-side prediction of the local player
(`clientsidePrediction`, `clientsideSleepingPhysics` console variables) between
steps 2 and 5 [exe for the existence and order, inferred for prediction details].

**Respawn rule:** keep this order. Movement code writes into a body's accumulators;
only the integrator moves bodies; contacts are resolved after integration.

---

## 2. Soldier movement

### 2.1 Stances and base speeds [exe+data]

The soldier's speed is a table in the program, multiplied by a per-animation-state
factor from `animations.rfa` (`AnimationStateMachine.setSpeed <forward> <turn>
<strafe>`).

| Stance | Forward | Backward | Strafe | Walk (stand only) |
|---|---|---|---|---|
| Standing | 6.0 m/s | 4.0 m/s | 4.0 m/s | x 1/3 |
| Crouching | 2.0 m/s | 2.0 m/s | 2.0 m/s | n/a |
| Prone | 1.0 m/s | 1.0 m/s | 1.0 m/s | n/a |

- Stance comes from the lower-body animation state flags (`c_AsmIsCrouching`,
  `c_AsmIsLying`); a state with neither is "standing". Swimming and climbing are
  further flags (2.6, 2.7).
- The **walk** key (`c_PIWalk`) multiplies the standing speeds by 1/3 (so walking
  forward is 2 m/s); it has no effect crouched or prone.
- Every ordinary state in the retail data has `setSpeed 1 1 1`. Exceptions [data]:
  ladder climbing `0.7 0 0`, idle on ladder `1 0 0`, the dive from running to prone
  (`Lb_RunStandToLie`) `6 1 1`, hit reactions `0 1 0`, explosion tumbles, parachute
  and vehicle states `0` (no self-propelled movement).
- A per-soldier speed factor (default 1.0) also multiplies the result [exe]. The
  `ObjectTemplate.SpeedMod 0.5` line in `CommonSoldierData.inc` is **not** this
  factor (it sits with the armour settings and vehicles use it too) [inferred].

### 2.2 From input to desired velocity [exe]

1. Inputs are bytes in -127..127, normalised to -1..1 (`x / 127`).
2. Each axis is shaped **quadratically with sign**: `s = sign(x) * x^2`. Keyboard
   input is ±1, so it gives full speed.
3. Forward speed `= s_throttle * table[stance][forward or backward] * stateForward
   * soldierFactor * walkFactor`; strafe likewise with the strafe column and the
   state's strafe factor.
4. Desired velocity `= forwardAxis * forwardSpeed + rightAxis * strafeSpeed`, using
   the soldier's horizontal facing.
5. The desired velocity is **clamped to the stance's forward speed**, so running
   diagonally is not faster than running straight (6 m/s, not 7.2).
6. Analog-ish inputs under 0.1 in magnitude are treated as 0; above it, digital
   inputs snap to ±1. Values with magnitude < 0.001 or > 99999 are zeroed.
7. Turning (mouse) is applied as a yaw rate normalised to 30 Hz:
   `turn = 30 * input * dt` per tick, limited per stance (standing turn limits
   `setTurnLeftRightAngle 20 14` and `setPointUpDownAngle 38 38` in the data;
   prone pitch `setLiePointUpDownAngle 0 -6`) [exe+data].

### 2.3 Applying movement to the body [exe]

The controller never sets the position. Each tick it adds to the body's
acceleration accumulator (section 4):

- **On the ground, not jumping:** add `0.75 * desiredVelocity` (horizontal) as an
  acceleration at the body's centre. Ground contact friction (5.2) and drag then
  bring the soldier to a steady speed.
  [inferred] With a 30 Hz tick the drive term alone changes velocity by only
  `0.025 * desired` per tick, so the practical speed depends on how contact friction
  feeds back. **Measure** real speeds in-game before tuning (section 9).
- **Airborne** (no contacts this tick): no drive force is added; there is **no air
  control** beyond what animation/turning does [exe].
- **Jump** (the `c_PIAction` input moves the lower body into `Lb_StandJump` or
  `Lb_RunJump`; the impulse is applied on the tick the jump state starts):
  `k = min(1, dot(desiredVelocity, groundNormal) + 1)`
  `acceleration = 30 * ( -0.25 * vx,  6 * k * n_y - 0.25 * vy,  -0.25 * vz )`
  where `n` is the averaged ground normal and `v` the desired velocity; the
  desired velocity is then cleared for that tick. Over one 1/30 s tick that is a
  vertical velocity change of `6 * k * n_y` m/s.
  [inferred] On flat ground: 6 m/s up; apex height `6^2 / (2 * 14.73) = 1.22 m`;
  time to apex 0.41 s. Jumping up a slope facing uphill gives `k < 1` (lower jump).
- While a **carried object** forces a pose (a fixed weapon, a vehicle seat) the
  controller adds nothing.
- A **sprint/dive impulse** exists only as the `Lb_RunStandToLie` speed factor
  (6x for that short animation).

### 2.4 Falling and fall damage [exe+data]

- Gravity is the world value (4.1): **-14.73 m/s^2**, not 9.81.
- If the soldier is falling faster than **8 m/s** and is more than **10 m** above
  the ground directly below, the lower and upper body switch to the free-fall
  ("parachute fall") animation states [exe]. Every soldier template carries a
  `Parachute` child (`CommonSoldierData.inc`) that can be opened from there [data]. Parachute template values: `setParachuteDrag 24`,
  `setParachuteSpeed 30` [data] (meaning [inferred]: drag while open, and the
  speed above which it opens / caps).
- **Fall damage is ordinary collision damage** (5.4): the impact speed along the
  contact normal, the attacker material group (the ground's) against the defender
  group (soldier materials 40-42), and `MaterialManager.damageMod` [exe+data].
  Ground groups vs soldier: `damageMod 0.001`; water vs soldier: `0.000015`
  [data]. Damage under 1 HP is ignored [exe]. The exact speed exponent is
  **unconfirmed** (section 9).

### 2.5 Slopes, steps and stairs [exe+data, partly inferred]

- There is no step-height or slope-angle constant for soldiers in the program
  [inferred from absence]. Walking up slopes and steps comes from contact
  friction and the drive force: steep ground simply cannot hold the soldier.
- Contacts whose normal has `n_y > 0.65` (about 49 degrees from vertical) count
  as **ground** for the movement/ladder logic [exe]; `n_y > 0.1` marks "touching
  something below" for the airborne test [exe]; `n_y > 0.3` selects the landing
  animation after an explosion tumble [exe].
- Stairs work because stair materials have **friction 10** (materials 96 stone,
  97 wood, 98 iron stairs; ground is 0.5-1.1) [data].

### 2.6 Swimming and water [exe+data]

- Deep water switches the lower body into the swim states (`Lb_StartSwim`,
  `Lb_Floating`, `Lb_SwimForward/Backward`, flag `c_AsmIsSwimming`, weapon hidden)
  [data]. Swim states use `setSpeed 1 1 1`, so swim speed is the standing table
  times the in-water drag (4.3, which is 25x in water) [inferred].
- A body's drag is multiplied by up to **25** when submerged (4.3) [exe].
- Water damage settings on the soldier: `DamageFromWater 1`, `WaterDamageDelay 90`,
  `hpLostWhileDamageFromWater 1` [data] (drowning after a delay; units [inferred]
  ticks or seconds).

### 2.7 Ladders [exe+data]

- Ladders are geometry with materials **192 (wood) or 193 (metal)**; the program
  treats contact materials **192-195** with a ladder-flagged object as "ladder"
  and remembers that object and material [exe+data].
- While on a ladder the lower body uses the climb states (`c_AsmIsClimbing`):
  forward input climbs at **0.7 x** the standing forward speed (`setSpeed 0.7 0 0`,
  no turning or strafing) [data].
- Leaving the top plays `Lb_ClimbLadderEnd*` / `Lb_ClimbLadderExit` (speed 1) [data];
  a "StopClimbing" event ends it [exe].

### 2.8 Leaning, stance changes [exe, meaning partly inferred]

- A per-soldier offset moves towards +0.8 or -0.4 at 3 units per second, with an
  associated angle clamped to ±20 degrees [exe]; we read it as the head/upper-body
  lean and look offset [inferred].
- Stance changes are animation transitions (`Lb_StandToCrouch`, `Lb_CrouchToLie`,
  `Lb_LieToStand`, ...). Going prone while running uses `Lb_RunStandToLie`.
  Standing up from prone is refused if blocked [inferred].

### 2.9 Soldier collision shape [data, exe]

- **Hit detection** uses a skeleton collision mesh (`GeometryTemplate.create
  SkeletonCollisionMesh BodyCollision`, file `bodycollision_m1`) whose parts follow
  bones, plus per-bone spheres from `setSkeletonCollisionBone <bone> <radius>
  <vertical offset> <material>` [data]:

  | Bone | Radius | Offset | Material |
  |---|---|---|---|
  | Head | 0.02 | 2 | 40 |
  | Spine2 | 0.08 | -0.45 | 41 |
  | Forearms | 0.02 | 0 | 42 |
  | Calves | 0.03 | 0.3 | 42 |
  | Feet | 0.035 | 0 | 42 |

- **World collision** (walking) uses the same body with mobile, collision and
  response physics enabled (`hasMobilePhysics 1`, `hasCollisionPhysics 1`,
  `hasResponsePhysics 1`), **mass 100, drag 1.0, material 40** [data]. Eye heights
  per stance (`setPoseCameraPos`): standing 0.65, crouching 0.12, prone -0.7
  relative to the soldier origin [data]. [inferred] The bounding box of the
  collision mesh is what the drag area (4.3) is computed from.

### 2.10 Ladders and gravity [exe]

- While the soldier is attached to a ladder object (2.7), the movement controller
  sets the soldier body's **gravity modifier to 0** and adds **no** ground-drive or
  jump acceleration. Off the ladder the modifier is set back to **1** every tick.
- Attachment happens in the contact callback: the first contact with material
  192-195 on an object flagged as a ladder, while not already attached, stores that
  object and material. Attachment is dropped when the ladder link reports
  "stop climbing" or the soldier enters a vehicle/dies.
- [inferred] Climbing motion itself comes from the climb animation state speed
  (0.7 x 6 m/s forward = 4.2 m/s up) applied along the ladder; the exact way the
  up-velocity is produced is not yet isolated (section 9).

### 2.11 Other per-tick movement details [exe]

- **"Touching below" flag.** Cleared each tick, set by any contact with
  `n_y > 0.1` whose material is not 1 (material 1 is the low-friction "slide"
  terrain, friction 0.1). This flag is the "not airborne" test used by the
  free-fall/landing logic.
- **Ground normal.** Each tick the contact callback keeps the contact normal with
  the **largest `n_y`** (the most "floor-like" contact). That stored normal is the
  `n` used by the jump formula (2.3), and whether it came from terrain (no other
  object) is remembered.
- **Jump direction factor.** In `k = min(1, dot(d, n) + 1)`, `d` is the desired
  velocity with its vertical part removed and then **normalised** (a zero vector
  stays zero, so a standing jump has `k = 1`).
- **Material 99** contacts are not physical: they fire a scripted event and are
  otherwise ignored.
- **Extra drive flag.** A second drive term of `5 x desiredVelocity` (as an
  acceleration) is added on ticks when a particular movement-state bit is set.
  [inferred] That bit is most likely the swimming state, where drag is far
  higher (4.3); unconfirmed (section 9).
- **Carried items.** Each carried item can report a push (a vector of length
  > 1, in the soldier's local frame); it is rotated to world space and added as
  an acceleration. [inferred] This is how stationary-weapon/kit recoil or
  push-back reaches the body.

---

## 3. The soldier tick, in order (implementation recipe)

This consolidates sections 2 and 4-5 into the order one soldier experiences
inside one 30 Hz world step. Everything is [exe] unless tagged; constants are the
retail ones.

1. **Input record for this tick** (one per tick, 1.1). Bytes -127..127.
2. **Stance** from the lower-body animation state: stand / crouch / prone /
   swim / climb (2.1). Walk key only matters standing.
3. **Axis shaping:** `x = byte / 127`; `s = sign(x) * x^2`.
4. **Speeds:**
   - forward column: forward if `throttle > 0`, backward if `throttle <= 0`;
   - `fwdSpeedMax = table[stance][fwd/back] * soldierSpeedFactor * stateFwd`;
   - `fwd = s_throttle * fwdSpeedMax`, then `x 1/3` if walking and standing;
   - `strafe = s_strafe * table[stance].strafe * stateFactor`, also `x 1/3`
     when walking and standing.
5. **Desired velocity:** `d = facingForward * fwd + facingRight * strafe`
   (horizontal facing vectors). If `|d| > fwdSpeedMax`, scale `d` to
   `fwdSpeedMax` (note: the clamp uses the speed limit **before** the walk
   factor).
6. **Gravity switch:** ladder-attached -> gravity modifier 0, add nothing more,
   skip to step 9. Otherwise gravity modifier 1.
7. **Drive or jump** (exactly one of them):
   - jump starting this tick: add acceleration
     `30 * (-0.25 d_x, 6 k n_y - 0.25 d_y, -0.25 d_z)`, then zero `d`;
   - otherwise, if the body reports ground contact for drive: add acceleration
     `0.75 * d` at the body origin.
8. **Extras:** carried-item pushes; the `5 x d` term when its state bit is set.
9. **Integrate** the body (section 4): drag, velocity, position, rotation, then
   the next tick's gravity is pre-loaded.
10. **Collide** (section 5): penetration push-out, normal response, friction and
    resistance (stored for the next integration), collision damage, ladder
    attachment, ground-normal and "touching below" bookkeeping.
11. **Post-physics:** animation state machine picks free-fall when
    `v_y < -8` and height above ground `> 10` (2.4); landing animation choice
    after a tumble uses `n_y > 0.3`.

Because friction, resistance and gravity are written **after** the integration of
the tick that produced them, every contact effect reaches the velocity **one tick
later** [exe]. Respawn must reproduce this one-tick lag to get the same feel and
the same steady speeds.

---

## 4. Rigid-body integration

### 4.1 World constants [exe]

| Setting | Default | Notes |
|---|---|---|
| Gravity | **-14.73 m/s^2** (Y) | `physics.gravity`; 1.5 x Earth. Particles use their own -9.82. |
| Wind | 0, 0, 0 | `physics.wind`; drag works on velocity relative to wind. |
| Air density zero at height | 1000 m | [inferred] lift/drag fade with altitude for wings. |
| Per-body gravity modifier | 1.0 | Soldiers set 0 on ladders (2.10). |

### 4.2 Body state and accumulators [exe]

Each mobile body keeps:

- linear velocity, angular velocity;
- an **acceleration accumulator** (linear and angular, "add acceleration at a
  point"); adding at a point also adds `(point - centreOfMass) x a` to the angular
  accumulator;
- a **friction accumulator** that **averages** rather than sums: each new friction
  sample is blended as `f = (count * f + new) / (count + 1)`, count++;
- an **impulse path** that adds directly to velocity (and `r x dv` to angular
  velocity);
- mass (default 1), drag coefficient (default 0.1), gravity modifier (default 1),
  per-axis inertia modifiers (default 1, 1, 1), centre-of-mass offset.

Only the root of a body hierarchy accepts friction; child parts forward their
accelerations and impulses to the root.

### 4.3 Drag [exe]

Done at the start of integration, only if `drag > 0`:

- Take the body's bounding box extents `(ex, ey, ez)`. The drag area facing each
  body axis is `0.785 * (product of the other two extents)` (0.785 = pi/4: an
  ellipse inscribed in the face).
- **Submersion factor** `w = 1 + 24 * s`, where `s` = submerged depth / box height
  clamped to 0..1 (so 1 in air, 25 fully under water).
- `u = w * v - wind` (note the factor scales the **velocity**, so in water the
  quadratic drag below grows with `w^2`, up to 625x) [exe; the physical meaning is
  odd but that is what is computed].
- Linear drag acceleration:
  `a_drag = -(drag / mass) * |u| * sum_i A_i * (u . e_i) * e_i`
  over the three body axes `e_i` with areas `A_i`. Quadratic in speed, larger
  across the broad face.
- The same scheme is applied to angular velocity (angular drag).
- Bodies without a usable box use a simple fallback with drag 0.1 and mass 1.

### 4.4 Velocity and position [exe]

In this order, per awake body, once per tick (`dt = 1/30`):

1. Drag (4.3) into the acceleration accumulator.
2. Sanity: non-finite accumulators are zeroed; `|a| > 1000` is scaled back to
   1000; an averaged friction with `|f| > 250` is **discarded** for this tick.
3. `v += dt * a + dt * f` (acceleration and averaged friction both).
4. Position follows from the new velocity (semi-implicit Euler)
   [inferred for the exact call, the ordering is exe].
5. Angular: for bodies without inertia data,
   `w += dt * 31.847 * (angularAccel + angularFriction)` (31.847 = 1 / 0.0314);
   otherwise each axis is divided by its inertia modifier term. `|angAccel|` is
   capped at 1000; an angular step with squared size above 10^6 is dropped. The
   orientation is then rotated about `w / |w|` by `|w|` when `|w|^2 > 1e-6`.
6. Clear all accumulators and the friction counter.
7. Pre-load next tick: `a_y += gravity * gravityModifier`.

### 4.5 Sleeping [exe]

An awake body is put to sleep after its step unless any of these holds:
`|a|^2 >= 2.5`, `|v|^2 >= 0.25` (0.5 m/s), or the angular rate measure `>= 0.25`.
A sleeping body skips integration; any of the above (from a push, a contact or a
script) wakes it. Bodies of the wheel (Spring) type skip this test [inferred from a type
check in the same place].

---

## 5. Collision and response

### 5.1 Contacts [exe]

- Each contact carries a point, a normal (pointing out of the other surface), a
  penetration vector, the two material ids and the relative velocity.
- **Penetration** is resolved by moving the body out directly (position set, not
  a force).
- Soldier-specific contact rules are in 2.5, 2.7, 2.10 and 2.11.

### 5.2 Material friction and resistance [exe+data]

Per contact the two materials' `materialFriction`, `materialElasticity` and
`materialResistance` are **averaged** (`(a + b) / 2`).

- **Coulomb friction expressed per tick.** With `mu` the averaged friction and
  `n_y` the normal's up component:
  - static (sticking) limit on the tangential velocity change per tick:
    `mu * n_y * 22.095 / 30` (22.095 = 1.5 x 14.73);
  - kinetic (sliding) limit: `mu * n_y * 14.73 / 30`.
  A contact remembers whether it is sticking or sliding; it starts sliding when
  the needed change exceeds the static limit and sticks again when it falls under
  the kinetic one (hysteresis). The friction acceleration
  (`30 x` the clamped change) goes into the **averaging** friction accumulator.
- **Wheels** (Spring parts) use much steeper normal scaling:
  static `mu * n_y^5 * 70.704 / 30` (4.8 g), kinetic `mu * n_y^5 * 47.136 / 30`
  (3.2 g); grip collapses on slopes.
- **Resistance:** if the averaged resistance `r > 0`, add acceleration
  `-r * v_tangential` (rolling/ground resistance).

Retail values [data]: default terrain material 0: friction 1.0, resistance 0.02;
material 1 (slide): 0.1 / 0.1; most ground 0.5-1.1 / 0.01-0.1; stairs 96-98:
friction 10, resistance 1; grenade 70: friction 2, elasticity 2, resistance 2.
Every other retail material has elasticity 0. Soldier materials 40-42 set no
friction, so they take the engine default (unknown, section 9).

### 5.3 Normal response and elasticity [exe, partly inferred]

- The normal velocity to remove is turned into an acceleration at the contact
  point: `a = 30 * (1 + e) * 0.5 * dv_n`, where `e` is the averaged elasticity.
  [inferred] The 0.5 splits the response between the two bodies; with `e = 0`
  and a static world this halves the closing speed each tick, and the push-out
  (5.1) handles the rest.
- With `e = 2` (grenades on anything) the factor is 1.5: grenades bounce.

### 5.4 Collision damage [exe+data]

- Damage is based on the impact speed along the contact normal.
- Attacker material group (the thing hit) vs defender group (the body taking
  damage) selects `MaterialManager.damageMod`; the defender's `materialDamage`
  and armour also apply. Damage below 1 HP is not applied.
- Wheels ignore impacts slower than 8 m/s.
- The exponent on the speed is **not confirmed** (section 9).

---

## 6. Vehicle physics building blocks (outline)

Vehicles are hierarchies of ordinary bodies plus special parts, configured in each
vehicle's `physics.con`. Parts add accelerations/impulses to the root body
through the same accumulators (section 4). Formulas below are [inferred] unless
tagged; defaults are [exe], script values [data].

### 6.1 Common rotational-part settings [data]

Most parts animate a rotation driven by an input:
`setMinRotation`, `setMaxRotation` (degrees per axis), `setMaxSpeed`,
`setAcceleration` (degrees/s and degrees/s^2), `setInputToPitch/Yaw/Roll`
(which control drives which axis), `setAutomaticReset 1` (spring back when the
input is released), `rememberExcessInput`.

### 6.2 Engine [exe+data]

- Template defaults [exe]: torque 60, differential 10, gear up 0.7, gear down 0.3,
  `noPropellerEffectAtSpeed` 100; two built-in curves: a torque-vs-rpm-ish curve
  (0.7, 0.8, 0.9, 1.0, 0.85, 0.7 at 0, 10, 30, 60, 85, 100 %) and a gear-ratio
  curve (3.5, 2.2, 1.5, 1.1, 0.94 at 20, 40, 60, 80, 100 %).
- Script examples [data]: Willys `setEngineType c_ETCar`, torque 10.5,
  differential 7, 5 gears, gear up 0.95, gear down 0.4, max rotation speed/accel
  55000. Spitfire `c_ETPlane`, torque 15, differential 5, gear up 0.7 / down 0.3,
  `noPropellerEffectAtSpeed 70`, throttle on the roll axis (-0.3..0.3).
- [inferred] Car engine: throttle drives engine rotation toward its max; the
  current gear ratio from the curve times torque gives a drive force applied
  through the wheels tagged `c_PGFEngineGrip`; shift up above `gearUp` of the
  rev range, down below `gearDown`. Plane engine: thrust along the nose,
  fading to zero propeller effect at `noPropellerEffectAtSpeed` m/s.

### 6.3 Wing [exe+data]

- Defaults [exe]: wingLift 1, flapLift 0.1, pitchOffset 0, regulateToLift 4.91
  (= g/3), wingToRegulatorRatio 1.
- Spitfire [data]: mass 2500, drag 0.09, inertia modifiers 0.85/0.833/0.84;
  ailerons ("RudderFront") wingLift 2.4, flapLift 2.3, +-30 degrees, input roll;
  elevators wingLift 0.5, flapLift 0.7, -10..20 degrees, input pitch; rudder
  wingLift 1.5, flapLift 1.5, +-15 degrees, input yaw; vertical body wing lift 2;
  air brakes flapLift 2, regulateToLift 4.91.
- [inferred] Each wing produces a force along its normal proportional to
  `wingLift * (airspeed component across the wing)` plus `flapLift * flapAngle *
  airspeed`, applied at its position offset (so off-centre wings create torque);
  `regulateToLift` caps or regulates the lift towards that acceleration, so a
  level plane holds about `g/3` from wings plus its engine/attitude. Lift fades
  to 0 at 1000 m (4.1).

### 6.4 Spring (wheels, suspension) [exe+data]

- Willys [data]: `setStrength 25`, `setDamping 5`, rear wheels `c_PGFEngineGrip`.
  Spitfire wheels: strength 24, damping 12, `c_PGFRollGripWhenOccupied`.
- [inferred] Suspension acceleration along the spring axis
  `= strength * compression - damping * compressionRate`, applied at the wheel
  mount. Wheel friction uses the steep `n_y^5` rule (5.2).

### 6.5 LandingGear [exe]

- Defaults: gear goes down at height 30 m, up at 20 m [inferred: hysteresis on
  height and speed], with engine input thresholds 0.65 (down) and 0.85 (up).

### 6.6 Floating / FloatingBundle (boats) [exe+data]

- Elco 80 [data]: floaters with `setHullHeight 1`, `setFloatMaxLift 8`,
  `setFloatMinLift 8` (bow/stern) or `9` / `3` (middle), `setSinkingSpeedMod`
  3 or 1.
- [inferred] Each floater samples water depth at its point; the upward
  acceleration rises from `floatMinLift` to `floatMaxLift` as depth goes from 0 to
  `hullHeight`; `sinkingSpeedMod` scales how fast a destroyed boat goes down.
  In-water drag of the hull uses the submersion factor (4.3).

---

## 7. Worked examples (retail values)

All [inferred] arithmetic on the [exe]/[data] rules above.

1. **Running forward, keyboard.** `x = 127/127 = 1`, `s = 1`. Standing forward
   6 m/s, factors 1 -> `d = 6` forward. Drive `0.75 * 6 = 4.5 m/s^2`, i.e.
   `+0.15 m/s` per tick before contact effects.
2. **Diagonal run.** Forward 6 + strafe 4 -> `|d| = 7.21` -> clamped to 6.
   Each component scaled by 0.832: 4.99 forward, 3.33 sideways.
3. **Walking.** Forward `6 / 3 = 2 m/s`; backward walk `4 / 3 = 1.33 m/s`.
4. **Half-pushed stick.** byte 64 -> 0.504 -> shaped 0.254 -> 1.52 m/s standing.
5. **Standing jump on flat ground.** `k = 1`, `n_y = 1`: `+6 m/s` vertical in the
   jump tick (gravity's `-0.49 m/s` per tick also applies). Apex
   `6^2 / (2 * 14.73) = 1.22 m` after 0.41 s; back down after 0.81 s.
6. **Running jump up a 20 degree slope.** `n = (0, 0.940, -0.342)` relative to
   the run direction: `dot = -0.342`, `k = 0.658`, vertical change
   `6 * 0.658 * 0.940 = 3.71 m/s` (apex 0.47 m). The horizontal term
   `-0.25 * d` removes 1.5 m/s of a 6 m/s run in that tick.
7. **Ladder.** `0.7 * 6 = 4.2 m/s` forward input while climbing, gravity off.
8. **Free fall.** From rest, `v_y = -8 m/s` after `8 / 14.73 = 0.54 s` and
   2.17 m. The free-fall state needs also > 10 m clearance, so a 12 m drop
   triggers it; impact speed from 12 m: `sqrt(2 * 14.73 * 12) = 18.8 m/s`.
9. **Friction limits for a soldier on grass** (mu 0.8 if the soldier material
   averages with an unknown default; using 0.8): static `0.8 * 22.095 / 30 =
   0.59 m/s` per tick, kinetic `0.39 m/s` per tick; on stairs (mu 10, plus
   resistance 1) `7.4 m/s` per tick: stairs grip completely.
10. **Jeep on a 30 degree slope.** `n_y = 0.866`, `n_y^5 = 0.487`: wheel grip
    is under half of the flat value.
11. **Spitfire parasitic drag at 70 m/s** (box ~ 11 x 3 x 9 m, nose face
    `0.785 * 11 * 3 = 25.9 m^2`): `0.09 / 2500 * 70 * 25.9 * 70 = 4.6 m/s^2`
    along the nose (box size is an assumption).
12. **In-water drag factor.** Fully submerged body: `w = 25`, so the drag term
    is 625x the dry value at the same speed.

---

## 8. Respawn implementation notes

- **Tick:** fixed 30 Hz (`dt = 1/30`), accumulator with whole-tick stepping,
  >10 pending ticks -> reset and run 1. Input records per tick. Render
  interpolates between the last two states.
- **Order per tick** exactly as 1.4 and section 3. One-tick lag for contact
  friction, resistance and gravity is intentional; keep it (pre-load gravity at
  the end of each integration; contact terms go into the next tick's
  accumulators).
- **Soldier controller:** pure function `(input record, stance, flags, ground
  normal) -> accelerations` returning drive/jump/gravity-modifier. Unit-test it
  against the worked examples in section 7 (speeds, clamping, jump `k`).
- **Body:** one struct per mobile body with velocity, angular velocity,
  accumulators (summing acceleration, averaging friction, direct impulses),
  mass, drag, gravity modifier, inertia modifiers, box extents. Clamps:
  `|a| <= 1000`, friction dropped above 250, non-finite -> 0. Sleep thresholds
  as 4.5.
- **Drag:** implement 4.3 literally including `w` scaling the velocity; gate it
  behind a feature flag so it can be compared with a `w`-on-drag variant once
  measured.
- **Contacts:** keep material triples (friction, elasticity, resistance)
  averaged per contact; store sticking/sliding per contact pair across ticks.
  Use a capsule for the soldier's world collision until the body mesh is
  available (height ~1.8 standing, ~1.1 crouched, ~0.4 prone [inferred]); keep
  per-bone spheres for hit detection only.
- **Speed calibration risk:** if the drive acceleration is added literally
  (`0.75 * d`) against retail friction, the soldier would not reach 6 m/s
  (section 9). Until measured, implement the controller behind a trait with two
  versions: `Retail` (literal) and `Calibrated` (velocity-target: on the ground
  set horizontal velocity toward `d` with the same 0.75 gain per tick,
  skipping static friction for the soldier's own drive). Ship `Calibrated`
  if `Retail` does not reproduce measured speeds.
- **Data:** all numbers tagged [data] must come from the loaded scripts, not
  constants; the [exe] tables (speeds, 0.75, jump 6, 22.095/14.73, 4.8g/3.2g,
  clamps) are engine constants in a single `physics_consts` module.
- **Determinism:** use `f32` with fixed operation order; the server is
  authoritative, client prediction replays the same function.

---

## 9. Open questions / experiments

All experiments use the retail game on a local server (read-only observation;
nothing from the retail files enters the repo).

1. **Real run speeds.** Time a soldier running/walking/crouching/prone over a
   measured distance (e.g. between two map objects whose positions are in the
   level scripts). Expect 6 / 2 / 2 / 1 m/s if the table is a true speed.
2. **How the drive reaches full speed.** Which ground-contact gate enables the
   `0.75 * d` drive, and does the soldier's own contact skip static friction?
   Measure time-to-full-speed from standstill (frame-step a recording at 30 Hz).
3. **Soldier material friction default.** Materials 40-42 set no friction;
   find the engine default (affects slopes and sliding).
4. **Jump.** Measure standing jump apex (expect ~1.22 m) and whether running jumps
   lose ~1.5 m/s horizontally.
5. **Fall damage curve.** Drop a soldier from 5, 10, 15, 20, 30 m onto grass
   and record HP lost; fit the speed exponent with `damageMod 0.001`.
6. **Water.** Confirm the `w^2` drag reading by measuring swim speed and the
   sinking rate of a dropped object; identify the bit that adds `5 x d`.
7. **Ladders.** Measure climb speed (expect 4.2 m/s) and how the up-velocity is
   produced with gravity off.
8. **Drowning units.** `WaterDamageDelay 90`, `hpLostWhileDamageFromWater 1`:
   ticks or seconds? Time it.
9. **Slopes.** Find the steepest walkable grass slope (expect around
   `n_y = 0.65`, 49 degrees, if ground classification decides it; lower if
   friction does).
10. **Wing/engine formulas** (6.2-6.6) are outlines only; derive them from
    flight tests (stall speed, top speed, climb rate of the Spitfire with
    the values in 6.3) before implementing vehicles.
11. **Angular integration units:** whether the orientation step uses `|w|` per
    tick or `|w| * dt`.
