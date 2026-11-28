# LightmapShadowBits.lsb (Battlefield 1942)

`bf1942/levels/<map>/textures/LightmapShadowBits.lsb`: a run-length mask of which
ground texels lie in baked shadow. It sits next to the terrain colour-map tiles
(`<texBaseName>XXxZZ.dds`) and has the same resolution. The engine reads it with the
terrain and uses it to darken objects standing in the shadow of buildings and hills.
Determined from the retail maps; every retail file parses to its exact length.

All values are little-endian.

## Layout

There is no file header. The file is one record per colour-map tile that exists. The
records follow the world's 256 m tile cells row by row (z outer, x inner). A cell maps
to a tile using `texOffsetX`/`texOffsetY`, as for the colour map.

```
u32 width                 // texels per row (1024 in retail); 0 = empty record, nothing follows
u32 rows                  // 1024 in retail
u32 extra[rows]           // run count of row i, minus one
rows x {
    u16 run[1 + extra[i]] // bits 0-10: run length; bit 13 (0x2000): run is in shadow
}
```

- Each row's runs add up to `width`.
- Row 0 is the tile's south edge, as in the colour-map image.
- At 1024 texels per 256 m tile, one texel is 25 cm.

## Use in Respawn

Objects without a baked lightmap use BF1942's fixed-function vertex lighting:
`texture x (ambientColor + globalAmbientColor + diffuseColor x max(N.L, 0) x sun) x 2`.
This mask decides `sun` (0 in shadow, 1 in the open):

- **Static objects and trees:** the mask is sampled on the sun side of the object, 3 to
  8 m out. The mask also holds each object's own baked shadow, which falls away from
  the sun, so sampling under the object would shade nearly everything.
- **Vehicles and soldiers:** they aren't in the baked mask. Every frame, the ground
  under each one is sampled (the centre and four points 0.8 m around it).
