#pragma once
#include "core/Vfs.h"
#include <cstdint>
#include <filesystem>
#include <optional>
#include <vector>

namespace respawn {

// 8-bit RGBA image, rows top to bottom.
struct Image {
    int width = 0, height = 0;
    std::vector<std::uint8_t> rgba;

    Image() = default;
    Image(int w, int h) : width(w), height(h), rgba(size_t(w) * h * 4, 0) {}
    std::uint8_t* at(int x, int y) { return &rgba[(size_t(y) * width + x) * 4]; }
    const std::uint8_t* at(int x, int y) const { return &rgba[(size_t(y) * width + x) * 4]; }
};

// DirectDraw Surface: DXT1, DXT3, DXT5 and uncompressed 32/24-bit RGB(A).
// Decodes the top mip level only.
std::optional<Image> decodeDds(const Bytes& data);

// Truevision TGA: uncompressed or RLE, 24/32-bit, as used for BF1942 lightmaps.
std::optional<Image> decodeTga(const Bytes& data);

bool writePng(const Image& img, const std::filesystem::path& file);

} // namespace respawn
