#pragma once
#include "core/Vfs.h"
#include "script/ConInterpreter.h"
#include "world/Math.h"

#include <cstdint>
#include <map>
#include <optional>
#include <string>
#include <vector>

namespace respawn {

// An object placed in the level with `Object.create <template>`.
struct ObjectInstance {
    std::string templateName;   // lower-cased
    Vec3 position;              // absolutePosition: x east, y up, z north (metres)
    Vec3 rotation;              // yaw / pitch / roll in degrees
    Vec3 scale{1, 1, 1};        // Object.geometry.scale
    int team = 0;
    int osId = -1;              // object spawner id
    std::string name;
    std::string sourceFile;
};

// Implements the `Object.*` script namespace (level placement).
class World {
public:
    void bind(script::ConInterpreter& con);
    const std::vector<ObjectInstance>& objects() const { return objects_; }
private:
    void handle(const script::Args& a, const script::CallSite& s);
    std::vector<ObjectInstance> objects_;
};

// BF1942 heightfield terrain (GeometryTemplate of type patchTerrain).
struct Terrain {
    int resolution = 0;     // samples per side
    float worldSize = 0;    // metres per side
    float yScale = 1;
    float waterLevel = 0;
    float seaFloorLevel = 0;
    std::string heightmapFile, materialMapFile, texBaseName, detailTexName;
    std::vector<std::uint16_t> heights;  // row-major, row = z, column = x
    std::vector<std::uint8_t> materials;

    // Height of sample (i, j) in metres: raw * yScale / 256.
    float sample(int i, int j) const;
    // Bilinear height at world position (x, z).
    float heightAt(float x, float z) const;

    static std::optional<Terrain> load(const Vfs& vfs, const std::map<std::string, script::Args>& props);
};

} // namespace respawn
