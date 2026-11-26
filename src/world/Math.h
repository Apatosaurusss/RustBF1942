#pragma once
#include <optional>
#include <string_view>

namespace respawn {

struct Vec3 {
    float x = 0, y = 0, z = 0;
};

// Parse Refractor vectors written as "x/y/z" (missing components are 0).
std::optional<Vec3> parseVec3(std::string_view s);

} // namespace respawn
