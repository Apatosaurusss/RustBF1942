# BF1942 level layout

Determined from retail `Marshall_Island.rfa`. A level archive holds
`bf1942/levels/<name>/`:

| File | Purpose |
|---|---|
| `init.con` | Renderer, fog, water, team skins and kits; runs `init/skyandsun` and `init/terrain` |
| `init/terrain.con` | `GeometryTemplate.create patchTerrain ...`: heightmap, size, scale, textures, water level |
| `staticobjects.con` | Scenery placement: `Object.create`, `absolutePosition x/y/z`, `rotation yaw/pitch/roll` |
| `<mode>.con` (`conquest`, `ctf`, `tdm`) | Tickets, then runs `<mode>/*.con`. Object spawns and control points only when `v_arg1 == host` |
| `<mode>/controlpoints.con`, `objectspawns.con`, `soldierspawns.con` | Game-mode placements (plus `*templates.con`) |
| `heightmap.raw` | `u16` little-endian, N×N (512×512), row = z (south→north), column = x (west→east) |
| `materialmap.raw` | `u8` per cell, `materialSize`² (512²): physics/sound material ids |
| `textures/txXXxZZ.dds` | Terrain colour map, a 4×4 grid of 1024² DXT3 tiles. `XX` = column (x), `ZZ` = row (z) |
| `textures/detail.dds` | Tiled detail texture |
| `textures/ingamemap.dds` | Minimap |
| `objectlightmaps/*.tga` | Per-object baked lightmaps, named `<geometry>_<x>-<y>-<z>.tga` |
| `menu/thumbnail.dds` | Menu thumbnail |
| `*.bak` | Editor backups, ignored by the game |

## Terrain

- World coordinates: x east, y up, z north, in metres. The map covers `0..worldSize` on x and z.
- Height in metres = `raw * yScale / 256`. On Marshall Island, placed objects are
  within 0.2 m of this surface on average, which confirms the formula and axis order.
- Below `waterLevel` is sea. `seaFloorLevel` clamps the sea floor.
- Within each colour tile, the image's first row is the tile's south edge.
