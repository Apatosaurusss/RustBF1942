# Roadmap (BF1942 first)

1. **Data access**: `.rfa`, VFS, `.con` interpreter. *(done)*
2. **Startup**: run `Mods/bf1942/Init.con` end to end and log every unhandled command.
3. **Models** *(done: `.sm`, `.rs`, `.dds`/`.tga`, `.tm`, glTF export)*. Next: animated meshes, skeletons, `.baf` animations.
4. **Maps** *(done)*: level archives, terrain, placement, game modes, spawner vehicles, level-local content.
5. **Viewer** *(done)*: `cargo map <level>`, Bevy + wgpu, free camera.
6. **Renderer**: lightmaps, detail textures, water shader, effects, LOD selection.
7. **Behaviour specs** *(in progress, [docs/spec](spec))*: written from the original exe
   and the game's data (see the README's provenance section).
8. **Gameplay** (from the specs): fixed 30 Hz simulation and soldier movement *(first
   pass done: `--walk`)*; next weapons and projectiles, damage, vehicles, game modes, bots.
9. **Networking** (from the spec): client/server, replication, server browser.
10. **Our own content**: Blender add-on for `.sm`, a map editor, and a CC0 sample map,
   so the engine can be developed and tested without any EA data.
11. **Later**: Battlefield Vietnam, then Refractor 2 (BF2 / 2142).

## Game data

The launcher reads a retail install directly (found through the registry). Tests use
`gamedata/` (git-ignored): `objects.rfa`, `standardmesh.rfa`, `standardmesh_001.rfa`,
`texture.rfa`, `treemesh.rfa`, `shaders.rfa`, `marshall_island.rfa`.
