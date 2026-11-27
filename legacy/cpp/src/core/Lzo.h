#pragma once
#include <cstddef>
#include <cstdint>

namespace respawn::lzo {

// Bounds-checked LZO1X decompressor (clean-room, written from the public
// format description). Returns the number of bytes written, or -1 on
// malformed input / overrun.
std::ptrdiff_t decompress1x(const std::uint8_t* in, std::size_t inSize, std::uint8_t* out, std::size_t outSize);

} // namespace respawn::lzo
