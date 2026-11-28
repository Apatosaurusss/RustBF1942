# Land vehicles: engine, gears, wheels, tracks (BF1942 1.61)

Plain-language behaviour spec for driving cars and tanks in Respawn. It describes
**what the original engine does**, not how its code is written. It was produced by
studying the retail `BF1942.exe` 1.61 and the retail vehicle scripts
(`Objects.rfa: objects/vehicles/land/*/objects.con, physics.con`). It contains no
decompiled code, addresses or internal names (IW4L approach, see the README).

It builds on [simulation-and-movement.md](simulation-and-movement.md): the 30 Hz
tick (1), rigid-body integration and drag (4), contacts and friction (5), and the
outline of vehicle parts (6). Provenance tags are the same: **[exe]**, **[data]**,
**[exe+data]**, **[inferred]**.

Units: metres, seconds, degrees in scripts. Refractor axes in scripts: x right,
y up, z forward (north at zero rotation). Rotations are yaw/pitch/roll degrees;
positive yaw turns right (clockwise seen from above).

---

## 1. How a land vehicle is put together [data]

A vehicle is a template tree under a `PlayerControlObject` (PCO) root:

```
PlayerControlObject Willy          mass 2500, drag 1.5, hitpoints...
  LodObject lodWilly                -> first child is the detailed bundle
    Bundle WillyComplex
      hull mesh, seats, camera, EntryPoint x2 (setEntryRadius 2.3)
      Engine WillyEngine            engine type, torque, differential, gears
        RotationalBundle WillyFrontWheelR   steering: yaw +-30, input c_PIYaw
          Spring WillyFrontSpringR          wheel mesh, grip, strength, damping
        Spring WillyBackSpringR             (driven wheel, no steering)
```

Tanks are the same with the wheels under the track bundles:

```
PlayerControlObject Sherman        mass 25000, drag 2
  ... Bundle ShermanComplex (hull mesh, EntryPoint x2 radius 3.6)
      Engine ShermanEngine          c_ETTank; throttle on roll, steering on yaw
        AnimatedBundle ShermanTrackL/R      track skin; road wheels drive its bones
          Spring ShermanWheelL3 x2          grip c_PGFEngineGrip, strength 18, damping 4
          Spring ShermanWheelL3Dummy...     grip c_PGFEngineDummyGrip, strength 0 (visual)
          SimpleObject wheels               sprockets/idlers (visual)
```

- Child positions (`addTemplate` + `setPosition` / `setRotation`) are relative to
  the parent; a wheel's position in the vehicle is the sum along the chain.
- Only **Spring** parts touch the ground. A spring is one wheel: its geometry is
  the wheel mesh and its position the wheel centre.
- The vehicle's other parts (turret, guns, seats, cameras) ride along rigidly for
  driving purposes.

### 1.1 Relevant settings [data]

| Setting | Where | Willys | Sherman | Panzer IV |
|---|---|---|---|---|
| `mass` | PCO | 2500 | 25000 | |
| `drag` | PCO | 1.5 | 2 | |
| `setEngineType` | Engine | `c_ETCar` | `c_ETTank` | `c_ETTank` |
| `setTorque` | Engine | 10.5 | 4.0 | 4 |
| `setDifferential` | Engine | 7 | 4.0 | 4 |
| `setNumberOfGears` | Engine | 5 | 5 | 5 |
| `setGearUp` / `setGearDown` | Engine | 0.95 / 0.4 | 0.95 / 0.45 | 0.95 / |
| `setGearChangeTime` | Engine | (default 1) | 0.05 | |
| throttle axis | Engine | roll, +-5000, speed/accel 55000 | roll, +-1, speed/accel 10 | same |
| steering axis | | front RotationalBundles yaw +-30, speed/accel 200 | Engine yaw +-1, speed/accel 4 | same |
| `setStrength` / `setDamping` | Spring | 25 / 5 | 18 / 4 | |
| `Grip` | Spring | front `RollGrip`, rear `EngineGrip` | `EngineGrip` (2 per side), dummies `EngineDummyGrip` | |
| `setEntryRadius` | EntryPoint | 2.3 | 3.6 | |
| `exitTimer` | PCO | 0.75 | 1 | |
| `setSoldierExitLocation` | PCO | | -2/0.5/0 | |

---

## 2. Engine [exe]

### 2.1 Template defaults [exe]

numberOfGears 1 (clamped to 1..5), differential 10, torque 60, gearUp 0.7,
gearDown 0.3, gearChangeTime 1, noPropellerEffectAtSpeed 100.

Two fixed 101-point curves (index 0..100; there is no script command to change
them). The points below are set explicitly [exe]; [inferred] the samples between
them are filled linearly:

- **torque curve** `T(i)`: 0.7 at 0, 0.8 at 10, 0.9 at 30, 1.0 at 60, 0.85 at 85,
  0.7 at 100.
- **gear ratio curve** `R(i)`: 3.5 at 20, 2.2 at 40, 1.5 at 60, 1.1 at 80,
  0.94 at 100 (index 0 holds 1.0 and is never used by a gear).

[inferred] `T` is read at `|rpm| * 100` (clamped 0..100); `R` is read at
`gear * 100 / numberOfGears`, so a 5-gear engine uses exactly the five ratios,
and a 1-gear engine uses 0.94.

### 2.2 Engine types [exe]

`c_ETPlane` 1, `c_ETCar` 2, `c_ETTank` 6, ... The value works as flags:
**2** = wheeled drive (clamp and average the wheel feedback, 2.5);
**4** = tracked (differential steering 2.4, peak feedback); 1 = propeller thrust
(aircraft, out of scope here).

### 2.3 Inputs [exe+data]

The engine is a rotational part: throttle drives its roll axis and, for tanks,
steering drives its yaw axis, with the rotation limits, speeds and accelerations
from the script (common rotational-part rules, simulation spec 6.1).

- [inferred] An axis moves its velocity toward `input * maxSpeed`, changing it by
  at most `acceleration * dt` per tick, then integrates and clamps to
  `[minRotation, maxRotation]`. With `setAutomaticReset 1` it returns to 0 at
  `maxSpeed` when the input is released.
- **Throttle** `t` = roll rotation / max roll rotation (-1..1).
  Steering `s` (tank) = yaw rotation / max yaw rotation.
- Willys: 5000 units at 55000 /s and 55000 /s^2: full throttle in about 0.43 s.
  Sherman: full throttle in about 0.45 s, full steering in about 0.7 s.
- [inferred] Automatic reset moves the axis straight back to 0 at `maxSpeed`.
- Car steering is not on the engine: the front wheels' RotationalBundles turn
  `+-30` degrees about their vertical axis at up to 200 deg/s (accel 200 deg/s^2).
- [inferred] A tank fed only steering (no throttle) still turns: the engine is
  fed `max(|t|, |s|)` (sign of `t`, positive when `t = 0`) so the tracks get
  rpm to work with (pivot turns are seen in the game; the exact source of the
  rpm is not visible).

### 2.4 One engine tick [exe]

The engine keeps `rpm` (-1..1.2), `gear` (1..n), a gear-change timer `tau`
(starts at 1), and the **wheel feedback** `F` gathered by its wheels during the
previous tick.

1. `tau -= dt / gearChangeTime`, not below 0.
2. **Braking flag**: set when the throttle opposes the engine's turning
   (`t < -0.1` while `rpm > 0`, or `t > 0.1` while `rpm < 0`).
3. `rpm += 0.05 * (t - F - 0.5 * rpm)`, then clamp to `[-1, 1.2]`.
   (Cruising with no load, `rpm` heads for `2t` and stops at 1.2; a loaded drive
   train holds it down.) If the engine is off, `rpm = 0`.
4. Shift up when `rpm > gearUp`, `tau == 0` and `gear < n`; shift down when
   `rpm < gearDown` and `gear > 1`. [inferred] A shift sets `tau = 1`.
   Reversing (negative rpm) therefore always stays in first gear.
5. Remember `F`, then clear it for this tick's wheels.

### 2.5 Wheel speed and feedback [exe]

- **Drive speed factor** `k = differential * 3.5 / R(gear)`: the ground speed
  (m/s) the driven wheels aim for at `rpm = 1`. In first gear of a 5-gear
  engine `k = differential` (Willys 7 m/s, Sherman 4 m/s); in fifth gear
  `k = differential * 3.72` (Willys 26 m/s, Sherman 14.9 m/s).
- **Drive fraction** per driven wheel: car `d = rpm`; tank (flag 4)
  `d = rpm * (1 - 1.5 s)` for wheels right of the engine (x > 0),
  `rpm * (1 + 1.5 s)` left of it, clamped to -1..1; wheels at x = 0 get `rpm`.
  Full right steering at full rpm: left track 1, right track -0.5.
- **Target ground speed** of a driven wheel: `u = d * k`.
- **Feedback** from each driven wheel after its friction is resolved (3.3):
  `f = k * (applied velocity change . wheel forward) / (T(|rpm|) * torque)`.
  - car: clamp `f` to -1..1 and keep a running average over the engine's wheels,
    each new sample entering as `F = 0.99 * (count * F + f) / (count + 1)`;
  - tank: keep the largest `f` in the direction of `rpm` (`max` when `rpm >= 0`,
    else `min`).

So **torque** does not limit the force on the ground (friction does, 3.3); it
sets how much the load pulls the rpm down. A low-torque engine labours and shifts
later; a high-torque one revs freely.

---

## 3. Wheels (Spring parts) [exe+data]

### 3.1 Grip types [exe]

`Grip` is a flag set: ContactGrip 1, RollGrip 2, EngineGrip 4,
RollGripWhenOccupied 8, DummyGrip 0x20, EngineDummyGrip 0x24 (engine + dummy),
StaticFriction 0x80.

- **Dummy + engine** (`EngineDummyGrip`): no ground contact at all. It only
  reports the engine's drive speed so the wheel and track texture can spin.
- **EngineGrip**: wants zero sideways speed and the engine's target speed `u`
  along the wheel's forward axis. While the braking flag is set it wants zero
  speed in every direction (brakes). During a gear change the target along the
  wheel blends toward its current speed: `(1 - tau/2) * u + (tau/2) * v_fwd`.
- **RollGrip**: wants zero sideways speed; rolls freely forward.
- **ContactGrip / none**: wants zero tangential speed (no rolling).

### 3.2 Suspension [inferred]

A spring is a raycast wheel: from the wheel centre down along the vehicle's up
axis. With `x` = how far the ground is above the wheel's lowest point
(compression, 0 when not touching) and `x'` its rate, the vehicle gets an
acceleration at the wheel mount along the contact normal:

`a = strength * x + damping * x'`  (only pushing, never pulling)

Accelerations add over wheels (section 4.2 of the simulation spec), so with all
`n` wheels loaded the static sag is `g / (n * strength)`: Willys `14.73 / 100 =
0.15 m`; Sherman (4 sprung road wheels) `14.73 / 72 = 0.20 m`. The damping
ratio is `n * damping / (2 sqrt(n * strength))`: Willys 1.0, Sherman 0.94, so the
script numbers give a well-damped ride as written.

### 3.3 Friction at the wheel [exe]

The tangential velocity change a wheel asks for (3.1) is limited per tick by
the wheel friction rule (simulation spec 5.2):

- sticking: `mu * n_y^5 * 70.704 / 30` (4.8 g),
- sliding: `mu * n_y^5 * 47.136 / 30` (3.2 g),

with hysteresis: a sticking wheel starts sliding when it needs more than the
sticking limit, and a sliding one sticks again when it needs less than the
sliding limit. `n_y` is the contact normal's up component, so grip collapses
on steep slopes (20 degrees: 73 %, 35 degrees: 37 %). The result goes into the
body's **averaging** friction accumulator at the contact point; it does not
depend on mass.

[inferred, Respawn choice] Applied at its point, a friction sample would also
pitch and roll the body; at 30 Hz the springy contacts cannot hold that and the
body rocks. Respawn lets friction turn the body only about the contact normal
(steering yaw on flat ground) and scales each sample so that alone it gives its
point exactly the requested change. Pitch and roll come from the springs and
hull contacts.

---

## 4. The body [exe, partly inferred]

- Mass, drag and the per-axis `inertiaModifier` are on the PCO (defaults 1, 0.1,
  1/1/1). Integration, drag and the friction accumulator follow simulation
  spec 4; gravity is 14.73 m/s^2.
- [inferred] Inertia per unit mass is that of the hull's bounding box,
  `(b^2 + c^2) / 12` about each axis, times `inertiaModifier`. Accelerations and
  friction applied at a point turn the body by `r x a` divided by that.
- [inferred] The hull collides with the world through its coarse collision mesh
  (block 0). Contacts push it out and remove the closing speed as in
  simulation spec 5.1-5.3, with ordinary (non-wheel) friction.
- [inferred, Respawn choice] Contacts are one-sided: collision triangles wind so
  that `(b - a) x (c - a)` points out of the object (checked on every Market
  Garden vehicle hull). Wheel rays only stand on outward faces, and a hull point
  that is already inside another object's hull (vehicles are spawned overlapping
  houses) gets no push, so the vehicle can drive out instead of being squeezed
  through or onto the object.

---

## 5. Entering and leaving [data, partly inferred]

- An `EntryPoint` child marks where a soldier may get in: within `setEntryRadius`
  of it (Willys 2.3 m, Sherman 3.6 m), the use key enters the vehicle's first
  free seat; the driver's seat is the PCO itself.
- Leaving: the soldier is put at `setSoldierExitLocation` (vehicle space) when the
  template sets it, else beside the driver's seat [inferred]. `exitTimer` is the
  delay before the vehicle accepts the next driver [inferred].
- `hasRestrictedExit 1` (tanks) limits exiting at speed [inferred].

---

## 6. Worked examples

All [inferred] arithmetic on the rules above.

1. **Willys, top speed on flat ground.** Fifth gear `k = 7 * 3.5 / 0.94 = 26.1`;
   unloaded rpm settles at 1.2, so the rear wheels aim for `31 m/s` (113 km/h);
   drag (`1.5 / 2500 * |v| * A . v`) makes the real top speed a little lower.
   Respawn's simulation of these rules: 30.7 m/s, 0-20 m/s in about 5 s.
2. **Willys, first gear.** `k = 7`: at rpm 0.95 (shift point) the wheels aim for
   6.7 m/s (24 km/h).
3. **Sherman, top speed.** Tracks clamp the drive fraction to 1, so fifth gear
   would aim for `14.9 m/s` (54 km/h). But a tank keeps the **peak** wheel
   feedback, and with torque 4 the pulling ticks give `F` above 1: the rpm
   settles around 0.85, under `gearUp` 0.95, so the Sherman stays in fourth
   (`k = 12.7`) at about 10.8 m/s (39 km/h) in Respawn's simulation.
4. **Sherman pivot turn.** Steering only, rpm about 1: left track `+4 m/s`, right
   track `-2 m/s` in first gear, tracks 2 m apart: yaw rate `6 / 2 = 3 rad/s`
   aimed for, centre speed `+1 m/s` (a tight turn, radius about 0.3 m).
5. **Grip on a slope.** A 25 degree hill (`n_y = 0.906`, `n_y^5 = 0.61`):
   sticking limit `0.61 * 2.36 = 1.44 m/s` per tick per wheel, far above the
   `g sin 25 / 30 = 0.21 m/s` per tick gravity takes away: a jeep climbs it.

## 7. To check in the running game

1. Willys and Sherman top speeds in each gear (stopwatch over a known distance).
2. Whether a tank pivots exactly in place or slowly creeps forward (2.3).
3. Suspension sag of a parked Willys vs. its model (3.2).
4. Body inertia: how fast a tank yaws on its own weight vs. this spec (4).
