#pragma once
#include "core/Vfs.h"
#include "world/Math.h"

#include <array>
#include <cstdint>
#include <optional>
#include <string>
#include <vector>

namespace respawn::model {

// One vertex of a render mesh. uv1 (lightmap) is only stored in format 0x2411.
struct SmVertex {
    Vec3 position;
    Vec3 normal;
    std::array<float, 2> uv0{};
    std::array<float, 2> uv1{};
};

enum class SmPrimitive : std::uint32_t {
    TriangleList = 4,   // Direct3D D3DPT_TRIANGLELIST
    TriangleStrip = 5,  // Direct3D D3DPT_TRIANGLESTRIP (some patch-1.6 meshes)
};

// Triangles drawn with one material (a subshader in the matching .rs file).
struct SmMaterial {
    std::string name;                 // original spelling, e.g. "Willy_Hul_M1_Material0"
    SmPrimitive primitive = SmPrimitive::TriangleList;
    std::uint32_t format = 0x411;     // 0x411 = pos/normal/uv0, 0x2411 = + uv1
    std::uint32_t flags = 0;          // render hints (see docs/formats/sm.md)
    std::vector<SmVertex> vertices;
    std::vector<std::uint16_t> indices;  // local to this material's vertices

    bool hasUv1() const { return (format & 0x2000) != 0; }
    std::uint32_t stride() const { return hasUv1() ? 40 : 32; }

    // The indices as a triangle list in the file's winding. Strips are expanded
    // the Direct3D way (every odd triangle flipped) and degenerate triangles dropped.
    std::vector<std::array<std::uint16_t, 3>> triangles() const;
};

struct SmLod {
    std::vector<SmMaterial> materials;
    bool empty() const { return materials.empty(); }
};

// A collision block. Vertices and faces are decoded; the rest (probably a
// query tree) is kept as raw bytes so the block can be written back unchanged.
struct SmCollision {
    struct Vertex { Vec3 position; std::uint16_t material = 0; };
    struct Face { std::array<std::uint16_t, 3> v{}; std::uint16_t material = 0; };
    std::uint32_t version = 0;
    std::vector<Vertex> vertices;
    std::vector<Face> faces;
    Bytes raw;  // the whole block as stored
};

// Battlefield 1942 StandardMesh (.sm). See docs/formats/sm.md.
struct StandardMesh {
    std::uint32_t version = 9;
    Vec3 boundsMin, boundsMax;
    std::uint8_t unknownV10 = 0;           // only stored when version >= 10
    std::vector<SmCollision> collision;
    std::vector<SmLod> lods;               // render LODs, finest first
    std::vector<std::vector<SmLod>> extraMeshSets;  // optional second mesh set (shadow?)
    Bytes trailer;

    // Parse a file. Every read is bounds-checked; on failure returns nullopt and,
    // if `error` is given, a description including the byte offset.
    static std::optional<StandardMesh> parse(const Bytes& data, std::string* error = nullptr);
    static std::optional<StandardMesh> load(const Vfs& vfs, std::string_view path, std::string* error = nullptr);

    // Write the mesh back in the same layout. Parsing a retail file and
    // serializing it again reproduces the original bytes.
    Bytes serialize() const;

    // Number of LODs that contain geometry.
    size_t usedLodCount() const;
};

} // namespace respawn::model
