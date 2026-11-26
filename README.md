# Battlefield Respawn

A free and open source, data-compatible recreation of the **Refractor** and
**Refractor 2** engines: the engines behind Battlefield 1942, Battlefield Vietnam,
Battlefield 2 and Battlefield 2142.

The goal is a modern engine that runs the original games' content and mods
(Desert Combat, Forgotten Hope, Project Reality, Forgotten Hope 2, ...), with
new features and modern rendering.

**Current focus: Battlefield 1942.**

## Legal

This project contains **no EA/DICE code or assets**. It is written from scratch
from observation of the data formats. To play, you need your own copy of the
original game. Retail data goes in `gamedata/`, which is git-ignored and must
never be committed.

## Status

| Component | State |
|---|---|
| `.rfa` archives (BF1942/BFV), with an LZO1X decompressor | ✅ verified on retail `Objects.rfa` and `shaders.rfa` |
| `.zip` archives (BF2/2142) | ✅ stored + deflate |
| Virtual filesystem (case-insensitive, mount priority) | ✅ |
| `.con` script interpreter (`if`/`elseIf`, `run`/`include` args, `const`/`var`, comments) | ✅ runs all 1,751 scripts in `Objects.rfa` with 0 errors |
| Template registries (Object, Geometry, Weapon, Ai, AiPlugin, LodSelector, Kit) | ✅ data only |
| Level loading: init, static objects, game modes (`Object.*`) | ✅ Marshall Island: 1,231 objects, all templates resolved |
| Terrain heightmap + DDS (DXT1/3/5) colour map, TGA | ✅ objects sit within 0.2 m of terrain on average |
| `.sm` standard mesh | ⏳ next: needs `standardMesh.rfa` |
| Renderer, physics, networking | ⏳ |

See [docs/ROADMAP.md](docs/ROADMAP.md) and the format notes in [docs/formats](docs/formats).

## Building

Requires CMake 3.20+, a C++20 compiler and zlib.

```bash
cmake -S . -B build -G Ninja
cmake --build build
ctest --test-dir build --output-on-failure
```

## Tools

```bash
# List / verify / extract an archive
build/respawn-archive verify gamedata/objects.rfa
build/respawn-archive extract gamedata/objects.rfa out/

# Load every object script the way the game does, and report coverage
build/respawn-con --mount gamedata/objects.rfa --scan objects --dump willy
```

```bash
# Load a level and render a top-down overview
build/respawn-map --mount gamedata/marshall_island.rfa --mount gamedata/objects.rfa \
    --level marshall_island --png overview.png
```

`respawn-con` prints the templates it built and the script commands it doesn't
handle yet. That list is the compatibility to-do list.
