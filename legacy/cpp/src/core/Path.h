#pragma once
#include <string>
#include <string_view>

namespace respawn::path {

// Refractor paths are case-insensitive and use either '\' or '/'.
// normalize() lower-cases, converts to '/', collapses "//" and resolves "." / "..".
std::string normalize(std::string_view p);
std::string parent(std::string_view normalized);
std::string join(std::string_view base, std::string_view rel);
bool iequals(std::string_view a, std::string_view b);
std::string toLower(std::string_view s);

} // namespace respawn::path
