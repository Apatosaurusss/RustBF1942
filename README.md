# Battlefield Respawn

A free and open source, data-compatible recreation of the **Refractor** and
**Refractor 2** engines: the engines behind Battlefield 1942, Battlefield Vietnam,
Battlefield 2 and Battlefield 2142.

The goal is a modern engine that runs the original games' content and mods
(Desert Combat, Forgotten Hope, Project Reality, Forgotten Hope 2, ...), with
new features and modern rendering.

**Current focus: Battlefield 1942.**

## Legal and provenance

Respawn follows the approach of [IW4L](https://github.com/vladtrc/iw4L): a
standalone engine that reads your own installed game data. It **ships no EA/DICE
assets** and never patches or replaces your game files. To play, you need your
own copy of Battlefield 1942.

It is not a clean-room project. Besides the data formats and the game's own
scripts, the original `BF1942.exe` (1.61) was studied with Ghidra to learn how
the engine behaves. What was learned is written down as plain-language
behaviour specs in [docs/spec](docs/spec) (formulas, constants, order of
operations), and the engine is new Rust code written from those specs. The
repository contains **no decompiled code**, addresses or binaries from the
original game; keep it that way in contributions.

Retail data for tests goes in `gamedata/`, which is git-ignored and must never
be committed.

## Quick start

Install Rust (rustup), then from the repository root:

```bash
cargo map marshall_island          # fly around a level from your install
cargo levels                       # list the levels the launcher can find
```

The launcher finds the game through the registry (or `--game <dir>`, `RESPAWN_GAME`,
a `.env` file, or `./gamedata`). `--mod xpack1` / `--mod xpack2` load an expansion
with its mod path stack, like the game. `--walk` starts on foot.

Controls: **F** switches between flying and walking, F1 hides the HUD.
Flying: WASD, E/Q up/down, Shift faster, scroll wheel speed, hold the right mouse
button (or press M) to look. Walking: WASD, mouse look (Esc frees the cursor),
Space jump, C crouch, Z prone, hold Left Alt to walk slowly, left mouse fire, R reload,
1-5 weapon (K98, Thompson, BAR, Bazooka, Colt).

## Status

| Component | State |
|---|---|
| `.rfa` archives (BF1942/BFV), with an LZO1X decompressor | ✅ every retail archive reads, entries are read on demand |
| `.zip` archives (BF2/2142) | ✅ stored + deflate |
| Virtual filesystem (case-insensitive, mount priority, patch archives, mod stacks) | ✅ |
| `.con` script interpreter (`if`/`elseIf`, `run`/`include` args, `const`/`var`, comments) | ✅ runs all 1,751 scripts in `Objects.rfa` with 0 errors |
| Template registries (Object, Geometry, Weapon, Ai, AiPlugin, LodSelector, Kit) | ✅ data only |
| Level loading: init, static objects, game modes, spawner vehicles, level-local objects/meshes/textures | ✅ all 51 levels in a retail install load |
| Terrain heightmap + DDS (DXT1/3/5) colour map, TGA | ✅ |
| `.sm` standard mesh (+ OBJ/glTF export) | ✅ all 1,445 retail meshes, byte-exact round trip |
| `.tm` tree mesh | ✅ all 111 retail trees ([format](docs/formats/tm.md)) |
| Renderer (Bevy + wgpu): terrain, meshes, `.rs` materials, trees, sky, water, fog, sun shadows | ✅ map viewer, ~140 fps |
| Animated meshes, lightmaps, detail textures, effects | ⏳ |
| Simulation: fixed 30 Hz tick, collision world (terrain + object collision meshes), soldier movement | ✅ first pass: walk the maps on foot |
| Weapons and damage: material table from the game's scripts, fire/reload/magazines, projectiles (30 Hz, swept-segment hits), direct-hit damage | ✅ first pass: shoot in walk mode; reproduces the spec's K98, Thompson and bazooka-vs-Sherman numbers |
| Gameplay: hit points, soldiers as targets, vehicles, explosions, game modes | ⏳ specs in [docs/spec](docs/spec) |
| Networking | ⏳ spec in [docs/spec/networking.md](docs/spec/networking.md) |

See [docs/ROADMAP.md](docs/ROADMAP.md) and the format notes in [docs/formats](docs/formats).

## Layout

| Path | What |
|---|---|
| `crates/data` | Formats: VFS, archives, `.con` scripts, templates, terrain, images, `.sm`/`.tm`, plus the `respawn-archive`, `respawn-con`, `respawn-map`, `respawn-mesh` tools |
| `crates/level` | Engine-independent level loading: install discovery, mounting, template expansion, materials |
| `crates/render` | Bevy renderer for a loaded level |
| `crates/sim` | Engine-independent simulation: 30 Hz tick clock, collision world, soldier movement |
| `apps/launcher` | The `respawn` binary (`map`, `levels`, `info`) |
| `docs/formats`, `docs/spec` | File formats and behaviour specs |
| `legacy/cpp` | The original C++ prototype, kept for reference |

## Building

Written in Rust (stable, 2021 edition). Requires a Rust toolchain from
[rustup](https://rustup.rs); on Windows that uses the MSVC build tools.

```bash
cargo build --release
cargo test                     # retail-data tests run when gamedata/ holds the archives
```

`RESPAWN_GAMEDATA=<dir>` points the tests at another folder of retail archives.

## Tools

```bash
# List / verify / extract an archive
cargo run --release --bin respawn-archive -- verify gamedata/objects.rfa
cargo run --release --bin respawn-archive -- extract gamedata/objects.rfa out/

# Load every object script the way the game does, and report coverage
cargo run --release --bin respawn-con -- --mount gamedata/objects.rfa --scan objects --dump willy
```

```bash
# Load a level and render a top-down overview
cargo run --release --bin respawn-map -- --mount gamedata/marshall_island.rfa --mount gamedata/objects.rfa     --level marshall_island --png overview.png
```

```bash
# Inspect, validate and convert StandardMesh (.sm) files
cargo run --release --bin respawn-mesh -- --mount gamedata/standardmesh.rfa check
cargo run --release --bin respawn-mesh -- --mount gamedata/standardmesh.rfa gltf <mesh.sm> willy.glb
```

The built binaries are in `target/release/`.

`respawn-con` prints the templates it built and the script commands it doesn't
handle yet. That list is the compatibility to-do list.
