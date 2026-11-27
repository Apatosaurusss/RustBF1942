# Battlefield 1942 networking: behaviour spec

Status: first complete draft (transport and replication core studied in detail; per-object
data layouts and client move encoding still open, see the end). Written from study of the
retail 1.61 program, the shipped script data and public community knowledge. It describes behaviour and wire formats in
neutral terms; it contains no original code.

Tags: **[exe]** seen in the 1.61 program, **[data]** seen in shipped scripts/settings,
**[web]** public community knowledge, **[inferred]** our reading, not directly confirmed.

All multi-byte integers on the wire are **little-endian** unless stated (x86 host order).

---

## 1. Overview [exe]

- Pure client/server over **UDP**. The server is authoritative for game state. A
  listen server runs the server and a local client in the same process.
- Two layers on the game port:
  1. a **connection layer** (packet types, connect handshake, sequence numbers, acks,
     ping/clock sync, timeouts), and
  2. a **game layer** inside data packets: a bit stream carrying *game events*
     (reliable or unreliable messages, `GE*` names) and *ghost* (replicated object)
     updates with priorities.
- The design is the "notify" model familiar from Tribes/Torque: every data packet is
  sent once, unreliably; the receiver acknowledges with a sequence number plus a
  32-bit history mask; the sender learns per packet "delivered" or "lost" and the
  upper layers decide what to resend (reliable events, dirty ghost state). There is
  no transport-level retransmission. [exe for the mechanism; the Tribes comparison is
  inferred]
- The network I/O runs on its own thread that polls the socket roughly every 10 ms
  and drains all waiting datagrams into per-connection receive queues; the game
  thread consumes those queues each frame. [exe]

## 2. Socket and ports [exe]

| Item | Value |
|---|---|
| Protocol | UDP over IPv4 (`AF_INET`, datagram) |
| Default game port | 14567 [web; the `game.serverPort` setting overrides] |
| GameSpy query port | `game.gameSpyPort` (retail default 23000 [web]) |
| GameSpy LAN port | `game.gameSpyLANPort` (default 22000 [web]) |
| ASE (All-Seeing Eye) query port | `game.ASEPort` (default: game port + 123 [web], i.e. 14690) |
| Socket mode | non-blocking (`FIONBIO`) |
| Broadcast | `SO_BROADCAST` enabled for LAN discovery |
| Address reuse | `SO_REUSEADDR` set when binding to a fixed port |
| Max datagram read | 1472 bytes (0x5C0) |
| Reported transport limits | max packet 1448, recommended 1064, per-packet IP/UDP overhead 28 bytes |

- A server binds `INADDR_ANY` (or `game.serverIP`) on the game port. A client binds
  an ephemeral port.
- Host names are resolved with a DNS lookup; `host:port` strings are split at the last
  `:`.
- Debug knob `packetDropRatio` (0..1) makes the sender randomly drop that fraction of
  outgoing datagrams (loss simulation). [exe]

## 3. Connection-layer packet header [exe]

Every game-port datagram (except the out-of-band PunkBuster prefix, section 3.3) starts
with a 7-byte header:

| Byte | Bits | Field |
|---|---|---|
| 0 | 8 | `connId`: connection id assigned by the server (1 in a connect request) |
| 1..2 | bits 0-5 | `seq`: 6-bit sequence number of this packet (mod 64) |
| 1..2 | bits 6-11 | `ack`: 6-bit sequence number of the latest packet received from the peer |
| 1..2 | bits 12-15 | `type`: packet type, see table |
| 3..6 | 32 | `ackMask`: receive history; bit 0 = packet `ack`, bit n = packet `ack - n` (1 = received) |

The u16 at bytes 1..2 is little-endian, so byte 1 holds `seq` and the low two bits of
`ack`; byte 2 holds the high four bits of `ack` and `type` in its top nibble.

### 3.1 Packet types

| Type | Name (ours) | Size (bytes) | Direction | Body after the 7-byte header |
|---|---|---|---|---|
| 1 | ConnectRequest | 84 | C to S | see 4.1 |
| 2 | ConnectAccept | 13 | S to C | `u8 assignedConnId` at 8, `u32 serverTimeMs` at 9 |
| 3 | ConnectReject | 16 | S to C | `u32 reason` at 8 (byte 7 unused) |
| 4 | ConnectConfirm | 8 | C to S | none (byte 7 padding) |
| 5 | Disconnect | 524 | either | `u32 reason` at 8, NUL-terminated message text at 12 (up to 512 bytes) |
| 7 | Ping | 13 | either | `u32 senderTimeMs` at 8, `u8 hasSeq` at 12 |
| 8 | Pong | 17 | either | `u32 echoedTimeMs` at 8, `u32 responderTimeMs` at 12, `u8 hasSeq` at 16 |
| 9 | LanQuery | small | C to S (broadcast) | none known |
| 10 | LanReply | 136 | S to C | 128-byte NUL-padded string at 8 (server identity) [inferred: name or address] |
| 15 | Data | 9 + n | either | `u16 length` at 7, `length` bytes of game payload at 9 |

- Size checks are exact: a packet of a known type with the wrong length is dropped.
- Data packets: `length + 9` must not exceed 1472. Larger payloads are refused
  ("packet splitting is not supported"); the game layer must keep each packet's
  bit stream under ~1463 bytes.
- In Ping/Pong, when `hasSeq` = 1 the `seq` field of the header carries the sequence
  number of the last *data* packet the sender sent. The receiver advances its receive
  history to that number, marking the skipped numbers as lost. This lets a peer that
  sends only control packets still learn about losses at the tail. [exe]

### 3.2 Sequence, ack and loss rules [exe]

- Each side keeps `nextSendSeq` (starts at 1), `lastRecvSeq` (starts 0), a 32-bit
  `recvMask`, and `lastAckedSeq`.
- **Receiving a data packet**: `d = (seq - lastRecvSeq) mod 64`. If `d == 0` or
  `d >= 32` the packet is a duplicate/old/far-future packet and is **dropped**. Otherwise
  `recvMask = (recvMask << d) | 1` (the `d-1` skipped numbers become 0 = lost), and
  `lastRecvSeq = seq`. There is no reordering buffer: late packets are lost.
- If the receive queue (256 entries) is full the packet is counted as lost (mask bit 0)
  and the upper layer is told "receive queue overflow".
- **Processing an ack** (in any packet): `d = (ack - lastAckedSeq) mod 64`; if `d < 32`,
  for each newly covered sequence number from oldest to newest the sender looks at the
  matching `ackMask` bit and queues a *notify* (1 = delivered, 0 = lost) for the game
  layer, then sets `lastAckedSeq = ack`. More notifies than packets in flight is a
  protocol error (the connection reports an error event).
- **Send window**: the sender keeps at most 32 queued packets; it stops sending data when
  `nextSendSeq - lastAckedSeq` would exceed 30, and counts a "send stalled" statistic.
- Every outgoing packet (data and control) carries the current `ack`/`ackMask`.

### 3.3 Out-of-band PunkBuster packets [exe]

A datagram on the game port that starts with the 7 bytes `FF FF FF FF 'P' 'B' '_'` is not
parsed as a game packet; it is copied whole and handed to PunkBuster (client or server
side) together with the sender address. Respawn can ignore these (log and drop).

## 4. Connection lifecycle [exe]

### 4.1 ConnectRequest body (84 bytes total)

| Offset | Size | Field |
|---|---|---|
| 0 | 7 | header, `connId` = 1, `type` = 1, seq/ack fields 0 |
| 7 | 1 | padding |
| 8 | 4 | protocol magic `0x00001002` |
| 12 | 4 | game network version (must equal the server's exactly) |
| 16 | 64 | password, NUL-padded (client copies at most 32 characters; longer than 31 is refused locally) |
| 80 | 4 | 4-byte reconnect token (checked against the server's reconnect list) [inferred meaning] |

### 4.2 Client side

1. Reset connection state; state = Connecting.
2. Send ConnectRequest. Wait up to `timeout/3` for a reply, polling the socket; retry up
   to **3 times** in total, then fail with "connection timed out".
3. On **ConnectAccept**: remember the assigned `connId`; set the clock offset from the
   server time; send **ConnectConfirm** (type 4); state = Connected. Start fast pings
   (see 4.4).
4. On **ConnectReject**: stop, report `reason` (table 4.5).

### 4.3 Server side

On a ConnectRequest (exactly 84 bytes) the server checks, in this order:

1. Source address on the **ban list** → reject `0x16` (banned).
2. A connection from the same address and port already exists → treat as a repeated
   request: resend ConnectAccept (no new connection).
3. Password: if the server has no reserved slots, a wrong (non-empty server) password →
   reject `0x11`. With reserved slots, it must match either the server password or the
   reserved-slot password, else reject `0x1E`.
4. Protocol value at offset 8 must be `0x1002` and the version at offset 12 must equal the
   server's. A value lower than expected → reject `0x17` (client too old); higher →
   reject `0x18` (client too new). The offset-8 value is checked first.
5. Capacity: reserved-slot password holders use a reserved slot. Others are refused when
   `players + reservedSlots + reconnectSlots >= maxPlayers` (reject `2` "server full",
   or `0x1E` when only reserved slots are left). A request whose 4-byte token is on the
   reconnect list consumes a reconnect slot instead.
6. Allocate a `connId` from the free-id pool, create the connection (state Pending),
   send **ConnectAccept**. On **ConnectConfirm** the connection becomes Connected and the
   game layer is told "player connected".

### 4.4 Keepalive, ping and clock sync

- Times are milliseconds from a high-resolution counter, relative to the connection start.
- **Timeout**: if nothing has been received for `connectionTimeout` ms (configurable)
  in state Connecting or Connected, the connection raises a timeout event and is dropped.
- **Ping**: each side sends a Ping. The other side answers with a Pong that echoes the
  ping's time and adds its own clock. RTT = now - echoed time; min/max/average RTT are kept.
- **Client ping schedule**: right after connecting the client pings every **200 ms**; it
  collects 32 RTT samples below 1000 ms, then sorts them and estimates the clock offset
  from samples whose RTT is at or below a low percentile
  (`offset = serverTime + rtt/2 - localTime`), NTP-style. After the 32 samples it pings
  every **3000 ms** (an interval that is capped at 3000 ms).
- The ping value shown in the scoreboard is this RTT; `useAutoPingAdjust` and
  `setPingFilter` change how it is filtered/presented [inferred from names].

### 4.5 Reject / disconnect reason codes [exe]

| Code | Meaning |
|---|---|
| 2 | server full |
| 4 | could not create socket / timed out connecting |
| 6 | send failed |
| 0x11 | wrong password |
| 0x12 | still connecting (try again) |
| 0x16 | banned |
| 0x17 | client version older than server |
| 0x18 | client version newer / protocol mismatch / malformed reply |
| 0x1E | only reserved slots free, or wrong reserved password |

Other connection-layer events seen by the game layer: 1 connected, 10 timeout,
0xD disconnect received / protocol error, 0xE receive queue overflow.

## 5. Game-layer bit stream [exe]

The payload of a Data packet is a bit stream.

### 5.1 Bit order and primitives

- Bits are packed **LSB first**: bit position `p` lives in byte `p >> 3`, bit `p & 7`.
  An n-bit value is written low bit first and may straddle bytes. A reader reproduces this
  exactly; an over-run sets a sticky error flag and the whole section is discarded.

| Primitive | Encoding |
|---|---|
| `uint(n)` | low `n` bits of the value (n ≤ 32) |
| `bool` | 1 bit |
| `sint(n)` | 1 sign bit (1 = negative), then magnitude in `n-1` bits (sign-magnitude, not two's complement) |
| `range(v, min, max)` | `v - min` in `k` bits, `k` = smallest k with `2^k - 1 ≥ max - min + 1`. Note: one bit more than needed when the count is a power of two (e.g. 0..63 uses 7 bits). Reproduce this quirk for compatibility. |
| `unorm(n)` | value in [0,1] scaled to `2^n - 1` and truncated to an integer, `uint(n)` |
| `snorm(n)` | value in [-1,1] mapped to `(v+1)/2`, then `unorm(n)` |
| `rangedFloat(n, R)` | value in [-R,R] → `snorm(v/R, n)` |
| `float32` | raw IEEE-754 bits, `uint(32)` |
| `bytes(len)` | `len*8` raw bits |
| `quat(n)` | 1 bit = sign of w, then x, y, z each `snorm(n)`; receiver rebuilds `w = ±sqrt(1 - x²-y²-z²)` |
| `position` | see 5.2 |

Out-of-range values on write set the stream error flag rather than clamping.

### 5.2 Compressed positions and the compression point

Each stream holds a *compression point* (a reference position, normally the receiving
player's own control-object position written earlier in the same packet). Positions are
written as:

| Field | Bits |
|---|---|
| selector | 2 |
| selector 0 | three `float32` (absolute x, y, z) |
| selector 1..3 | three `sint(B)` values = `round_toward_zero((p - ref) / precision)` per axis |

Two bit-width tables exist (selected by the caller):

| Selector | Table A bits/axis | Table B bits/axis |
|---|---|---|
| 1 | 20 | 12 |
| 2 | 16 | 10 |
| 3 | 12 | 8 |

The writer picks the *smallest* encoding whose range fits: selector 3 if
`|p - ref| / precision < 2^(B3-1)`, else 2, else 1, else absolute. A global switch can
disable compression (always selector 0).

## 6. Data packet payload: stream managers [exe]

A data packet's payload is built by up to five *stream managers* (more is an error);
retail uses four, written in a fixed order: the event manager(s), the ghost manager and
the control-object/move stream. Layout:

| Field | Bits | Notes |
|---|---|---|
| `debugPacketNo` | 32 | only when a debug flag is set; absent in retail [exe] |
| `sectionMask` | 6 | one bit per manager that wrote a section in this packet |
| sections | ... | each present manager's section, in manager order |

If no manager writes anything the packet is not sent (except keepalive control packets).
Each manager records what it put in each packet so it can react to the per-packet
delivered/lost notify (section 3.2).

Per connection type the sender has a **per-packet size budget** (section 8); managers
stop adding items when the budget is reached, and a manager that runs out of room rolls
back to before the item that did not fit.

### 6.1 Reliable ordered event section ("event bundle")

| Field | Bits |
|---|---|
| `count` | 8 (1..255 events) |
| `bundleSeq` | 5 (mod 32) |
| `isResend` | 1 |
| events | `count` × (`eventId` 7 bits + event body) |

- Reliable events are queued; each packet carries at most one new bundle, numbered with
  the next 5-bit bundle sequence. A new bundle is only started while the number of
  unacknowledged bundles is below a window limit.
- On a **lost** notify for a packet that carried a bundle, the whole bundle (same
  `bundleSeq`, same events) is put on a resend queue and is sent again, ahead of new
  bundles, with `isResend` = 1.
- The receiver stores bundles by `bundleSeq` and executes them strictly in order starting
  at the next expected number; out-of-order bundles wait. A duplicate sequence number is
  treated as a stream error.
- Unreliable/one-shot events use the same per-event encoding inside other sections.

### 6.2 Ghost (replication) section — server to client

Header (written last into 41 reserved bits at the section start):

| Field | Bits |
|---|---|
| `serverTime` | 32 (simulation tick / time stamp of this snapshot) |
| `ghostCount` | 8 |
| `hasControlObject` | 1 |

Then, in order:

1. **Control-object block** (if `hasControlObject`), see 7.2.
2. **Ghost removals** queued for this client.
3. **Ghost updates**, highest accumulated priority first, at most 40 attempts per packet;
   the writer stops when fewer than 3 bits remain.

Each ghost entry:

| Field | Bits | Notes |
|---|---|---|
| `op` | 2 | 1 = update/create, 2 = end marker (reader stops), 3 = remove |
| `netId` | 16 | networkable object id |
| `isInitial` | 1 | update only: object being created on this client |
| `length` | 11 | update only: bit length of the object data that follows (max 2047) |
| object data | `length` | written by the object's networkable class (see 7.1) |

The explicit length lets a client skip an update for an object it does not know.

## 7. Replication model [exe, data]

### 7.1 Networkables, ghosts, dirty state

- Every replicated object has a *networkable* part chosen by its template
  (`ObjectTemplate.networkableInfo <InfoName>`) and a 16-bit networkable id. Networkable
  classes seen: SimpleObject, RotationalBundle, FreeCamera, Spring, Item, BFSoldier,
  PlayerControlObject, Kit, Projectile, FireArms, ControlPoint, Engine, Objective.
- The server keeps, **per client**, a ghost record for each object in that client's
  scope: state (new / active / being removed), base priority, accumulated priority,
  times sent, and a 384-bit (12 × 32) **dirty mask** of state groups that changed and are
  not yet known to be delivered. Ghost record ids come from a pool of 1023.
- Object data is written field-group by field-group according to the dirty mask; the
  mask bits sent are remembered with the packet.
- **On delivered**: nothing to do (bits stay clear); for the control object the
  acknowledged baseline index is recorded (7.2).
- **On lost**: the bits that packet carried are OR-ed back into the ghost's dirty mask,
  minus bits that a newer in-flight packet already carries, and the ghost's priority is
  set to the urgent value 10000 so it goes out next. Removals that were lost are re-queued.

### 7.2 Control object (the client's own soldier or vehicle) [exe]

Sent first in the ghost section, with a delta-against-baseline scheme:

| Field | Bits | Notes |
|---|---|---|
| `blockBits` | 12 | total size of this block (must be ≤ 4095) |
| `lastInputId` | `sint(32)` | the latest client move/input number the server has applied; the client uses it to drop acknowledged moves and replay the rest |
| `resetFlag` | 1 | one-shot (e.g. respawn/teleport) |
| `refPosition` | position (precision 1.0, table A) | becomes the stream's compression point for the rest of the packet |
| `controlNetId` | 16 | networkable id of the controlled object |
| `isDelta` | 1 | 0 = full state stored as new baseline; 1 = delta against an acknowledged baseline |
| `baselineIndex` | 3 | 0..7 |
| state | rest | full or delta state |

- The server keeps **8 baselines** (1026 bytes each) per client. A full write goes to slot
  `(previous + 1) mod 8`. When a packet carrying a full write is acknowledged, that slot
  becomes the delta reference; later packets send `isDelta = 1` and that index. Until an
  ack arrives (or after the controlled object changes) full writes are sent.
- The block is written only when there is a new applied input to report.

### 7.3 Scope and priority [exe]

Re-evaluated per client every **0.1 s**; priorities accumulate every send tick.

For each candidate object, against the client's camera position `C` and view direction:

```
d = |object - C|
if d² ≥ viewDistance²            → not in scope (priority 0)
inView  = 1 if the object is inside the view cone (dot test against the camera's
          half field of view) else 0
distance = 1 - d / viewDistance
speed    = min(1, |velocity|² / 1600)          // |v| = 40 m/s saturates
bonus    = 0.3 for one object class (likely soldiers) else 0
priority = (bonus + speed + inView + distance) × basePriority
```

- `basePriority` comes from `NetworkableInfo.setBasePriority` (default assumed 1.0
  [inferred]). `0` means "never scoped by distance" (passenger seats, free camera).
- `c_NIGhostAlways` = **-1.0**: always in scope for every client regardless of distance
  (flags, kits, control points, spy-plane projectile).
- Players of the same team are always kept in scope with a tiny priority (0.03), so the
  minimap/name tags work beyond view distance.
- The client's own control object is excluded (it goes through 7.2).
- Every send tick each dirty or new/removing ghost adds its priority to an accumulator;
  the send queue is a max-heap on the accumulator; a ghost that is written has its
  accumulator reset to 0. Newly scoped ghosts start at 10000 (urgent).
- Objects leaving scope get a removal entry (op 3).

### 7.4 NetworkableInfo script settings [data, exe]

`NetworkableInfo.createNewInfo <name>` then, applying to the active info:

| Command | Values | Effect |
|---|---|---|
| `setPredictionMode` | `PMNone`=0, `PMLinear`=1, `PMCubic`=2, `PMUsePhysics`=3 | how clients move the object between updates |
| `setBasePriority` | float, or `c_NIGhostAlways` (-1) | scope/priority weight (7.3) |
| `setHasOrientation` | 0/1 | include rotation in the replicated state |
| `setIsControlledBy` | int | which side controls the object (0 seen on soldiers and free camera) [inferred] |
| `setIsUnique` | 0/1 | one shared instance (springs) [inferred] |
| `setForceNetworkableId` | 0/1 | object gets a networkable id even if normally local (hand fire-arms) |
| `deleteInfo` | name | remove |
| `Game.globalPredictionMode` | enum | overrides prediction mode for all objects (debug) |

Retail usage counts: `PMLinear` 198, `PMNone` 16, `PMUsePhysics` 2, `PMCubic` 0.
`PMLinear` for vehicles, soldiers and projectiles; `PMNone` for weapons, seats, kits,
flags, control points, free camera.

Prediction modes on the client [inferred from names and settings]:

- `PMNone`: snap to each received state.
- `PMLinear`: extrapolate position with the last received velocity, blend corrections
  over `interpolationTime` (default 200 ms, section 8).
- `PMCubic`: cubic interpolation between received states (unused in retail).
- `PMUsePhysics`: run the local physics simulation for the object and correct towards
  server state.
- Sleeping physics on the client is controlled by `clientsideSleepingPhysics` and
  `clientsideSleepingPhysicsDist` [exe names].

## 8. Rates and bandwidth [exe]

- The simulation ticks at **30 Hz** (a 30.0 constant used to turn tick counts into
  seconds and as the fast upload rate).
- The client picks a **connection type** (`game.connectionType`, enum `CT*`). It is sent to
  the server (GEConnectionType) and the server clamps it to
  `game.serverMaxAllowedConnectionType` (default 5). The type selects one row:

| Type | Name | Client upload Hz (`commandRate`) | Server send Hz to this client | Client packet budget | Server packet budget | interpolation ms | extrapolation ms [inferred] |
|---|---|---|---|---|---|---|---|
| 0 | CTConnecting | 10 | 4 | 160 | 260 | 200 | 200 |
| 1 | CTModem28Kbps | 10 | 4 | 160 | 260 | 200 | 200 |
| 2 | CTModem56Kbps | 30 | 10 | 160 | 350 | 200 | 200 |
| 3 | CTCable128Kbps | 30 | 20 | 320 | 400 | 200 | 200 |
| 4 | CTCable256Kbps | 30 | 20 | 320 | 512 | 200 | 200 |
| 5 | CTLanT1 | 30 | 20 | 320 | 640 | 200 | 200 |

  The budget unit is most likely bytes per packet [inferred]; e.g. LAN = 20 × 640 ≈ 12.8 KB/s
  down per client.
- Server send loop: each client has a countdown; every frame it is reduced by the frame
  time; when it reaches zero it is re-armed with `1 / sendHz` (carrying the overshoot), the
  ghost priorities are accumulated, scope is refreshed if 0.1 s has passed, and one packet
  is built and handed to the connection layer. If the send window is full (section 3.2)
  the client is flagged "choked" and skipped this round.
- `game.serverBandwidthChokeLimit` is stored with the server settings and reported to the
  browser (`bandwidth_choke_limit`); the in-game `bandwidthChokeLimit` setter limits the
  server's total outgoing rate [inferred: exact algorithm not traced].
- Client knobs: `commandRate`, `interpolationTime`, `clientsidePrediction`,
  `useAutoPingAdjust`, `showNetGraph`, `networkStatsGatheringEnabled`, `showNetworkInfo`
  ("Sent: x p/s Rcvd: y p/s Ping n ms").

## 9. Client input and server authority [exe, inferred]

- The client samples its controls every tick and uploads at `commandRate`. A move holds
  the player-input vector: 55 named inputs (`c_PI*`; 47 for another control set), each a
  float, plus two 64-bit masks (which inputs are digital/triggered this frame, which carry
  an analog value). Each move has an increasing input id.
- The server applies moves to the player's control object and is authoritative for
  movement, damage, scoring and object creation; the client predicts its own control
  object (`clientsidePrediction`) and reconciles with the control-object block
  (`lastInputId` + baseline state), replaying unacknowledged moves.
- Firing is an input; projectiles and hits are simulated on the server. No server-side
  rewind (lag compensation) was found; players lead targets by their ping, as reported by
  the community [web]. `GEHitFromPos` only drives the on-screen hit-direction indicator.
- `GESpawnRequest`, `GESetTeam`, vehicle enter/exit requests travel client to server as
  events; the server answers with authoritative events (GESetVehicle, GEExitVehicle,
  GECreatePlayer...).

## 10. Game events [exe]

Each event is `eventId` (7 bits) followed by its body. Ids and names are from the
program's own name table; the field lists are the write order observed; meanings are ours.

| Id | Name | Body (write order) | Notes |
|---|---|---|---|
| 0 | (event bundle) | see 6.1 | container |
| 2 | GEAckEvent | `uint(8) len`, `bytes(len)` | |
| 3 | GEDebugEvent | | debug |
| 4 | GESimulation | `sint(32)` / `bool` + `uint(32)` (two variants) | sim tick / time sync [inferred] |
| 5 | GECreateMultipleObjects | `uint(32)`, `uint(16)`, `uint(4)` ... | spawn several objects from one template |
| 6 | GEDestroyObject | `netId` | |
| 7 | GECreateObject | `uint(32) templateId`, `uint(16) netId`, `bool`, transform | |
| 8 | GECreatePlayer | `uint(3)`, `uint(4)`, `bool`, `uint(8)`, 4 × `uint(16)`, `bool`, `bytes(32) name` | player id, team, kit, ai flag... |
| 9 | GESetDefaultVehicle | | |
| 10 | GESetVehicle | `bool`, `uint(8)` | enter vehicle / seat |
| 11 | GEExitVehicle | | |
| 12 | GEDestroyPlayer | | |
| 13 | GESetPlayerName | `uint(8)` player, `uint(8) len`? + bytes, `uint(8)` | |
| 14 | GESetTempCamera | | |
| 15 | GEConnectionType | `range(0..5)` (3 bits) | client to server |
| 16 | GEUpdateRate | | server to client rate change |
| 17 | GECreatePlayerAck | | |
| 18 | GEVote | 5 × `uint(8)`, `bytes(4)`, `range(4)`, `range(3)` | kick / team-kick / map votes |
| 19 | GEMap | `bool`, 3 × `uint(8)`, two length-prefixed strings | map list / map vote info |
| 20 | GEChallenge | `bytes(10)`, `sint(32) seed`, `uint(8) len`, `bytes(len)`, `bytes(8)` | content check challenge, server to client |
| 21 | GEChallengeResponse | `bytes(73)`, 3 × `uint(32)`, `sint(32)`, `bytes(32)`, `uint(1)` | checksums of archives, CD-key hash [inferred] |
| 22 | (unnamed) | `bytes(4)`, `bool`, `bool`, `bytes(4)`, 2 × `uint(32)`, `bool` | server view/HUD settings to client [inferred] |
| 23 | (unnamed) | `uint(8)`, string, `sint(8)` | server text message [inferred] |
| 25 | GECheckSumEvent | | |
| 26 | GEServerInfoEvent | three `uint(8) len` + string pairs | server name, mod, map [inferred] |
| 27 | GEServerInfoEvent2 | | |
| 30 | GEFlagHolder | `bool`, `uint(8)` | CTF |
| 35 | GEHandlePickup | | kit / flag pickup |
| 36 | GEGameStatus | `uint(8)`, `bytes(5)`, `uint(8) len`, string | round state, timers |
| 37 | GEControlPointCaptured | | |
| 39 | (unnamed) | `uint(2)` | |
| 40 | GEChatFragment | 4 × `bool`, `uint(8)`, `uint(8)`, `uint(4)`, `uint(8) len`? + bytes | chat split into fragments; team/all flags; flood control on server (`CHAT_FLOOD_ERROR`) |
| 41 | (unnamed) | 2 × `uint(32)` | |
| 42 | GEScoreMsg | `range(0..10)` type, `uint(8)` player, if type 3 or 6: `uint(8)` victim, `uint(32)` weapon, `uint(8)` | kill feed: types include Kill, Death, DeathNoMsg, Spawned, FlagCapture, Attack, Defence, TK |
| 43 | GEPunkBusterFragment | `bool`, `uint(32)`, `uint(16)`, `uint(16) len`, bytes | PunkBuster payload tunnelled through events |
| 47 | GESpawnRequest | | client to server |
| 48-50 | GEStatsKills / Shots / Hits | | per-player statistics |
| 51 | GESuicide | | |
| 52 | GEDatabaseComplete | 2 × `uint(16)` | object database for the level sent |
| 53 | GEDatabaseCompleteAck | | |
| 54 | GESetLevel | variant A: `uint(8)`, string, `uint(8)`, string; variant B: `bytes(64)` ×2, `uint(8)`, `uint(8)`, `uint(16)`, `uint(8)`, `uint(16)`, `uint(16)`, `uint(8)`, `uint(32)`, `uint(32)` | map + mod + game mode + settings |
| 55 | (unnamed) | `bytes(64)` | |
| 57 | GESetTeam | `uint(8)` player, `uint(8)` team | |
| 58 | GERadioMessage | `uint(16)`, `bool`, `uint(8)` | |
| 59 | GETriggerObjectSpawner | `uint(8)` | |
| 60 | GEHitFromPos | `uint(3)` direction, `uint(8)` | hit indicator |
| 61 | GERemoteCommand | `bytes(9)`, `bytes(64)` | remote console (admin) |

"string" = an 8-bit length followed by that many bytes, unless shown as fixed `bytes(n)`.

## 11. Join, map load and map change [exe, inferred]

1. Connection handshake (section 4).
2. Server sends server info and **GEChallenge** (content check). The client hashes its
   archives (e.g. `Mods/BF1942/Archives/objects.rfa`), mixes them with the challenge seed
   and answers **GEChallengeResponse**; with `game.serverContentCheck` on, a mismatch
   gets the client kicked. Unpure mods are allowed only with the matching server setting.
3. **GESetLevel** tells the client map, mod and game mode; the client loads the level
   (the connection stays alive on pings during the load) and reports completion
   (**GEDatabaseComplete/Ack**).
4. The server creates the player (**GECreatePlayer**, client answers
   **GECreatePlayerAck**), assigns team (**GESetTeam**) and starts ghosting.
5. Map change: the server sends a new GESetLevel; ghosts are dropped and rebuilt.
   For a listen-server restart, `+reconnectSlots n` / `+reconnectPassword` let clients of
   the previous round rejoin into reserved reconnect slots (section 4.3).

## 12. Server browser and master servers [exe, web]

- **GameSpy QR (query and reporting), UDP**, query port `game.gameSpyPort` (default
  **23000**), LAN port `game.gameSpyLANPort` (default **22000**). Gamename `bfield1942`.
  Plain-text backslash-delimited key/value protocol:
  - Queries: `\basic\`, `\info\`, `\rules\`, `\players\`, `\status\`
    (= basic+info+rules+players), `\echo\<x>` (answer `\echoresponse\<x>`), `\secure\`.
  - Answers end with `\final\` and carry `\queryid\<n>.<part>`; large answers are split.
  - Heartbeat to the master: `\heartbeat\<queryport>\gamename\bfield1942`, and
    `\statechanged\1` when settings change.
  - Keys used: `hostname gamever location gametype gamemode mapname numplayers maxplayers
    hostport password dedicated version mapId gameId active_mods reservedslots
    sv_punkbuster official_stats content_check unpure_mods status roundTime
    roundTimeRemain tickets1 tickets2 averageFPS` and rules such as `time_limit
    score_limit number_of_rounds spawn_wave_time spawn_delay game_start_delay
    soldier_friendly_fire vehicle_friendly_fire ..._on_splash ticket_ratio
    allied_team_ratio axis_team_ratio auto_balance_teams free_camera external_view
    allow_nose_cam name_tag_distance name_tag_distance_scope kickback kickback_on_splash
    tk_mode hit_indicator bot_skill cpu_given_to_ai bandwidth_choke_limit`;
    per-player keys `playername_N score_N kills_N deaths_N ping_N team_N`;
    team keys `teamname_0/1` (`allied`, `axis`). Game modes `conquest`, `objectivemode`,
    `ctf`, `tdm`, `coop`.
  - The master list request uses `\gamename\...\gamever\...\validate\<key>\enctype\2\final\`
    with GameSpy's encrypted list; GameSpy shut down in 2014 [web], so Respawn only needs
    the server-side query responder plus a community master.
- **LAN discovery**: client broadcasts to `255.255.255.255` on the GameSpy LAN query ports
  (scanning a small range from 23000) and/or connection-layer type 9; servers answer.
- **ASE (All-Seeing Eye)** query responder on `game.ASEPort` via `ASEHost.dll`
  (masters `master.udpsoft.com`, `master2.udpsoft.com`) [exe]; default port = game port
  + 123 [web].
- **Version check**: the client fetches a GameSpy MOTD/version URL over HTTP [exe]; not
  needed.

## 13. Anti-cheat and identity hooks (note only) [exe]

- **CD key**: GameSpy CD-key validation on internet servers ("Invalid CD Key"); the server
  keeps a per-player key hash used by `admin.banPlayerKey` / `addKeyToBanList`. Respawn:
  replace with its own identity, keep the ban list concept (address and key bans, with
  "Perm", "Round" and timed bans).
- **PunkBuster**: raw out-of-band packets prefixed `FF FF FF FF "PB_"` on the game port,
  plus `GEPunkBusterFragment` events; switches `game.serverPunkBuster`,
  `game.clientPunkBuster`. Respawn: ignore.
- **Content check**: GEChallenge/GEChallengeResponse (section 11).

## 14. Server network settings [exe]

| Setting | Default | Notes |
|---|---|---|
| `game.serverPort` | 14567 | game UDP port |
| `game.serverIP` | any | bind address |
| `game.serverMaxPlayers` | 64 | connection limit |
| `game.serverNumReservedSlots`, `game.serverReservedPassword` | 0, "" | 4.3 |
| `game.serverPassword` | "" | 4.3 |
| `game.serverInternet` | 0 | internet (GameSpy/CD key) vs LAN |
| `game.serverMaxAllowedConnectionType` | 5 (CTLanT1) | cap on client connection type |
| `game.serverBandwidthChokeLimit` | 0 | see 8 |
| `game.gameSpyPort` / `game.gameSpyLANPort` / `game.ASEPort` | 23000 / 22000 / web: 14690 | section 12 |
| connection timeout | 30000 ms | client and server objects |
| `admin.*` | | kick/ban/vote commands; ban lists by address and key |

---

## Respawn implementation notes

- **Two layers, as in retail.** Implement a small `netcode` crate: UDP socket, connection
  table keyed by address + connId, the 7-byte header, packet types, 6-bit seq/ack with a
  32-bit mask, ping/clock sync, and per-packet delivered/lost notifies. Keep the exact
  numbers (64 modulus, window 30/32, 1472-byte limit, 3 connect tries, 30 s timeout,
  200 ms then 3000 ms pings) so that a wire-compatible mode is possible later.
- **Bit stream** with LSB-first packing and the primitives in 5.1, including the
  `range` extra-bit quirk and sign-magnitude `sint`. Unit-test against hand-made vectors.
- **Notify-driven reliability** rather than resending raw packets: reliable event
  bundles (5-bit ordered sequence, resend whole bundle on loss), ghost dirty masks OR-ed
  back on loss, control-object baselines (8 slots) acknowledged by delivery.
- **Ghosting**: per-client scope at 10 Hz, priority formula from 7.3, max-heap send
  queue with accumulators, 40 ghosts/packet cap, 11-bit per-object length so unknown
  objects can be skipped. Use `NetworkableInfo` script values as data (prediction mode,
  base priority, ghost-always).
- **Rates**: drive per-client send rate and per-packet budget from the connection-type
  table (section 8); 30 Hz simulation. Consider modern defaults (e.g. CTLanT1 for
  everyone) while keeping the table for compatibility.
- **Client**: input moves with ids at `commandRate`, client-side prediction of the
  control object with replay on correction, `PMLinear` extrapolation and 200 ms
  interpolation for other ghosts.
- **Authority**: server-authoritative hits as in retail; optional lag compensation can be
  a Respawn extension, off in compatibility mode.
- **Browser**: implement the GameSpy-style `\status\` responder on 23000 (it is what the
  community master servers and tools poll) and LAN broadcast; skip CD key, PunkBuster,
  ASE and the HTTP version check.
- Keep this document free of program code; tests should use our own captures.

## Open questions / experiments

All of these are for a local, offline test setup (retail client and retail dedicated
server on the same machine or LAN), recorded with a packet capture tool:

1. **Network version value** in the ConnectRequest (offset 12) for 1.61, and whether the
   magic `0x1002` differs between versions/mods. Capture one connect.
2. Exact **ConnectRequest bytes 3..7 and 80..83** (reconnect token meaning).
3. **LanQuery/LanReply** (types 9/10) sizes and the 128-byte string content.
4. **Stream manager order** and the meaning of each `sectionMask` bit; which manager
   carries unreliable events and which carries client moves.
5. **Client move encoding** (bit layout of the 55 inputs and masks, input id width).
6. **Per-class object data layouts** for each networkable (soldier, vehicle,
   projectile, control point...): which dirty bits map to which fields, quantisation
   precision of positions/rotations/velocities, use of table A vs table B.
7. Confirm the **budget unit** (bytes vs bits) in the connection-type table by measuring
   average packet sizes per connection type.
8. **Bandwidth choke** algorithm: run the server with a low `serverBandwidthChokeLimit`
   and many clients, observe send rates.
9. Exact **event bodies** for events with conditional fields (GECreateObject transform,
   GESimulation variants, GEVote) and which events are reliable vs unreliable.
10. **Clock sync** percentile and correction step; ping filter (`setPingFilter`) effect.
11. **GameSpy answers**: capture `\status\` from a retail server for exact key order and
    splitting into `\queryid\` parts; ASE default port.
12. Timeout behaviour during **level load** (does the server extend the 30 s timeout?).
