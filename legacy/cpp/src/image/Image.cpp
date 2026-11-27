#include "image/Image.h"
#include "core/Log.h"

#include <array>
#include <cstring>
#include <fstream>
#include <zlib.h>

namespace respawn {

namespace {

std::uint32_t le32(const Bytes& b, size_t o) {
    return std::uint32_t(b[o]) | std::uint32_t(b[o + 1]) << 8 | std::uint32_t(b[o + 2]) << 16 | std::uint32_t(b[o + 3]) << 24;
}
std::uint16_t le16(const std::uint8_t* p) { return std::uint16_t(p[0] | p[1] << 8); }

void rgb565(std::uint16_t c, std::uint8_t out[4]) {
    int r = (c >> 11) & 31, g = (c >> 5) & 63, b = c & 31;
    out[0] = std::uint8_t((r << 3) | (r >> 2));
    out[1] = std::uint8_t((g << 2) | (g >> 4));
    out[2] = std::uint8_t((b << 3) | (b >> 2));
    out[3] = 255;
}

// Decode the 8-byte colour part of a DXT block into 16 RGBA pixels.
void colourBlock(const std::uint8_t* p, std::uint8_t px[16][4], bool dxt1) {
    std::uint16_t c0 = le16(p), c1 = le16(p + 2);
    std::uint8_t pal[4][4];
    rgb565(c0, pal[0]);
    rgb565(c1, pal[1]);
    for (int i = 0; i < 3; ++i) {
        if (!dxt1 || c0 > c1) {
            pal[2][i] = std::uint8_t((2 * pal[0][i] + pal[1][i]) / 3);
            pal[3][i] = std::uint8_t((pal[0][i] + 2 * pal[1][i]) / 3);
        } else {
            pal[2][i] = std::uint8_t((pal[0][i] + pal[1][i]) / 2);
            pal[3][i] = 0;
        }
    }
    pal[2][3] = 255;
    pal[3][3] = (dxt1 && c0 <= c1) ? 0 : 255;
    std::uint32_t bits = std::uint32_t(p[4]) | std::uint32_t(p[5]) << 8 | std::uint32_t(p[6]) << 16 | std::uint32_t(p[7]) << 24;
    for (int i = 0; i < 16; ++i) std::memcpy(px[i], pal[(bits >> (2 * i)) & 3], 4);
}

constexpr std::uint32_t fourcc(char a, char b, char c, char d) {
    return std::uint32_t(a) | std::uint32_t(b) << 8 | std::uint32_t(c) << 16 | std::uint32_t(d) << 24;
}

} // namespace

std::optional<Image> decodeDds(const Bytes& d) {
    if (d.size() < 128 || le32(d, 0) != fourcc('D', 'D', 'S', ' ')) return std::nullopt;
    int h = int(le32(d, 12)), w = int(le32(d, 16));
    std::uint32_t pfFlags = le32(d, 80), cc = le32(d, 84), bpp = le32(d, 88);
    if (w <= 0 || h <= 0 || w > 16384 || h > 16384) return std::nullopt;
    Image img(w, h);
    const size_t base = 128;

    int kind = 0;  // 1 = DXT1, 3 = DXT3, 5 = DXT5
    if (pfFlags & 0x4) {
        if (cc == fourcc('D', 'X', 'T', '1')) kind = 1;
        else if (cc == fourcc('D', 'X', 'T', '3')) kind = 3;
        else if (cc == fourcc('D', 'X', 'T', '5')) kind = 5;
        else { log::warn("dds: unsupported fourcc"); return std::nullopt; }
    }

    if (kind) {
        int bw = (w + 3) / 4, bh = (h + 3) / 4;
        size_t blockSize = kind == 1 ? 8 : 16;
        if (d.size() < base + size_t(bw) * bh * blockSize) return std::nullopt;
        std::uint8_t px[16][4];
        for (int by = 0; by < bh; ++by)
            for (int bx = 0; bx < bw; ++bx) {
                const std::uint8_t* b = &d[base + (size_t(by) * bw + bx) * blockSize];
                colourBlock(kind == 1 ? b : b + 8, px, kind == 1);
                if (kind == 3) {
                    for (int i = 0; i < 16; ++i) {
                        int a = (b[i / 2] >> ((i & 1) * 4)) & 15;
                        px[i][3] = std::uint8_t(a * 17);
                    }
                } else if (kind == 5) {
                    std::uint8_t a[8] = {b[0], b[1]};
                    if (a[0] > a[1]) for (int i = 1; i < 7; ++i) a[i + 1] = std::uint8_t(((7 - i) * a[0] + i * a[1]) / 7);
                    else { for (int i = 1; i < 5; ++i) a[i + 1] = std::uint8_t(((5 - i) * a[0] + i * a[1]) / 5); a[6] = 0; a[7] = 255; }
                    std::uint64_t bits = 0;
                    for (int i = 0; i < 6; ++i) bits |= std::uint64_t(b[2 + i]) << (8 * i);
                    for (int i = 0; i < 16; ++i) px[i][3] = a[(bits >> (3 * i)) & 7];
                }
                for (int i = 0; i < 16; ++i) {
                    int x = bx * 4 + (i & 3), y = by * 4 + (i >> 2);
                    if (x < w && y < h) std::memcpy(img.at(x, y), px[i], 4);
                }
            }
        return img;
    }

    if ((pfFlags & 0x40) && (bpp == 32 || bpp == 24)) {  // uncompressed BGR(A)
        size_t stride = bpp / 8;
        if (d.size() < base + size_t(w) * h * stride) return std::nullopt;
        bool alpha = (pfFlags & 0x1) && bpp == 32;
        for (int y = 0; y < h; ++y)
            for (int x = 0; x < w; ++x) {
                const std::uint8_t* s = &d[base + (size_t(y) * w + x) * stride];
                std::uint8_t* o = img.at(x, y);
                o[0] = s[2]; o[1] = s[1]; o[2] = s[0]; o[3] = alpha ? s[3] : 255;
            }
        return img;
    }
    log::warn("dds: unsupported pixel format (flags {:#x}, bpp {})", pfFlags, bpp);
    return std::nullopt;
}

std::optional<Image> decodeTga(const Bytes& d) {
    if (d.size() < 18) return std::nullopt;
    int idLen = d[0], type = d[2];
    int w = d[12] | d[13] << 8, h = d[14] | d[15] << 8, bpp = d[16], desc = d[17];
    if ((type != 2 && type != 10) || (bpp != 24 && bpp != 32) || w <= 0 || h <= 0) return std::nullopt;
    size_t p = 18 + idLen + (d[1] ? (d[5] | d[6] << 8) * ((d[7] + 7) / 8) : 0);
    int bytes = bpp / 8;
    Image img(w, h);
    bool topDown = desc & 0x20;
    size_t n = size_t(w) * h, i = 0;
    auto put = [&](const std::uint8_t* s) {
        int x = int(i % w), y = int(i / w);
        std::uint8_t* o = img.at(x, topDown ? y : h - 1 - y);
        o[0] = s[2]; o[1] = s[1]; o[2] = s[0]; o[3] = bytes == 4 ? s[3] : 255;
        ++i;
    };
    while (i < n) {
        if (type == 2) {
            if (p + bytes > d.size()) return std::nullopt;
            put(&d[p]); p += bytes;
        } else {
            if (p >= d.size()) return std::nullopt;
            int hdr = d[p++], count = (hdr & 127) + 1;
            if (hdr & 128) {
                if (p + bytes > d.size()) return std::nullopt;
                for (int k = 0; k < count && i < n; ++k) put(&d[p]);
                p += bytes;
            } else {
                for (int k = 0; k < count && i < n; ++k) {
                    if (p + bytes > d.size()) return std::nullopt;
                    put(&d[p]); p += bytes;
                }
            }
        }
    }
    return img;
}

bool writePng(const Image& img, const std::filesystem::path& file) {
    std::vector<std::uint8_t> raw;
    raw.reserve(size_t(img.height) * (img.width * 4 + 1));
    for (int y = 0; y < img.height; ++y) {
        raw.push_back(0);
        const std::uint8_t* row = img.at(0, y);
        raw.insert(raw.end(), row, row + img.width * 4);
    }
    uLongf zlen = compressBound(uLong(raw.size()));
    std::vector<std::uint8_t> z(zlen);
    if (compress2(z.data(), &zlen, raw.data(), uLong(raw.size()), 6) != Z_OK) return false;
    z.resize(zlen);

    std::ofstream f(file, std::ios::binary);
    if (!f) return false;
    auto be32 = [](std::vector<std::uint8_t>& v, std::uint32_t x) { for (int i = 3; i >= 0; --i) v.push_back(std::uint8_t(x >> (8 * i))); };
    auto chunk = [&](const char* type, const std::vector<std::uint8_t>& body) {
        std::vector<std::uint8_t> c;
        be32(c, std::uint32_t(body.size()));
        c.insert(c.end(), type, type + 4);
        c.insert(c.end(), body.begin(), body.end());
        be32(c, std::uint32_t(crc32(0, c.data() + 4, uInt(c.size() - 4))));
        f.write(reinterpret_cast<const char*>(c.data()), std::streamsize(c.size()));
    };
    static const std::uint8_t sig[8] = {0x89, 'P', 'N', 'G', '\r', '\n', 0x1a, '\n'};
    f.write(reinterpret_cast<const char*>(sig), 8);
    std::vector<std::uint8_t> ihdr;
    be32(ihdr, std::uint32_t(img.width));
    be32(ihdr, std::uint32_t(img.height));
    ihdr.insert(ihdr.end(), {8, 6, 0, 0, 0});  // 8-bit RGBA
    chunk("IHDR", ihdr);
    chunk("IDAT", z);
    chunk("IEND", {});
    return bool(f);
}

} // namespace respawn
