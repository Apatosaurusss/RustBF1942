# Roadmap (BF1942 first)

1. **Data access**: `.rfa`, VFS, `.con` interpreter. *(done)*
2. **Startup**: run `Mods/bf1942/Init.con` end to end and log every unhandled command.
3. **Models**: `.sm` standard mesh, then `.rs` materials and `.dds`/`.tga` textures,
   then `.tm` tree mesh. Add a `respawn-mesh` tool that converts to glTF.
4. **Maps** *(data loading done: terrain, placement, game modes)*: level `.rfa` → `init.con`, terrain (`.raw` heightmap + textures),
   `StaticObjects.con` placement, game-mode objects (spawns, control points).
5. **Viewer**: a free camera flying around a full map.
6. **Renderer**: a modern graphics API, physically based lighting, shadows.
7. **Gameplay**: physics, vehicles, weapons, networking.
8. **Our own content**: Blender add-on for `.sm`, a map editor, and a CC0 sample map,
   so the engine can be developed and tested without any EA data.
9. **Later**: Battlefield Vietnam, then Refractor 2 (BF2 / 2142).

## Retail files needed

Your own install, `Mods/bf1942/Archives/`: `standardMesh.rfa`, `texture.rfa`,
`treeMesh.rfa`, `animations.rfa`, one level from `bf1942/levels/` (e.g. Wake), plus
`Mods/bf1942/Init.con` and `Init/`.
Already used: `objects.rfa`, `shaders.rfa`, `Marshall_Island.rfa`.
