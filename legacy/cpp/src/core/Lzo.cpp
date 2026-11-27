#include "core/Lzo.h"

namespace respawn::lzo {

std::ptrdiff_t decompress1x(const std::uint8_t* in, std::size_t inSize, std::uint8_t* out, std::size_t outSize) {
    const std::uint8_t* ip = in;
    const std::uint8_t* const ipEnd = in + inSize;
    std::uint8_t* op = out;
    std::uint8_t* const opEnd = out + outSize;

    auto need = [&](std::size_t n) { return static_cast<std::size_t>(ipEnd - ip) >= n; };
    auto room = [&](std::size_t n) { return static_cast<std::size_t>(opEnd - op) >= n; };
    auto copyLiterals = [&](std::size_t n) {
        if (!need(n) || !room(n)) return false;
        for (std::size_t i = 0; i < n; ++i) *op++ = *ip++;
        return true;
    };
    auto copyMatch = [&](std::size_t dist, std::size_t len) {
        if (dist == 0 || dist > static_cast<std::size_t>(op - out) || !room(len)) return false;
        const std::uint8_t* m = op - dist;
        for (std::size_t i = 0; i < len; ++i) *op++ = *m++;  // may overlap: byte-wise on purpose
        return true;
    };
    // Length extension: zero bytes add 255 each, final byte adds its value.
    auto extend = [&](std::size_t base, std::size_t& t) {
        while (true) {
            if (!need(1)) return false;
            if (*ip != 0) break;
            t += 255; ++ip;
        }
        t += base + *ip++;
        return true;
    };

    if (!need(1)) return -1;
    std::size_t t = 0;
    std::size_t state = 0;  // literals following the previous match (0..3), or 4 after a long literal run
    if (*ip > 17) {
        t = *ip++ - 17u;
        if (!copyLiterals(t)) return -1;
        state = t < 4 ? t : 4;
    }

    while (true) {
        if (!need(1)) return -1;
        t = *ip++;
        std::size_t dist = 0, len = 0;

        if (t < 16) {
            if (state == 0) {
                // Literal run.
                if (t == 0 && !extend(15, t)) return -1;
                if (!copyLiterals(t + 3)) return -1;
                state = 4;
                continue;
            }
            if (!need(1)) return -1;
            if (state == 4) {  // 3-byte match, distance 2049..3072
                dist = 1 + 0x800 + (t >> 2) + (static_cast<std::size_t>(*ip++) << 2);
                len = 3;
            } else {           // 2-byte match, distance 1..1024
                dist = 1 + (t >> 2) + (static_cast<std::size_t>(*ip++) << 2);
                len = 2;
            }
            state = t & 3;
        } else if (t >= 64) {  // M2
            if (!need(1)) return -1;
            dist = 1 + ((t >> 2) & 7) + (static_cast<std::size_t>(*ip++) << 3);
            len = (t >> 5) + 1;
            state = t & 3;
        } else if (t >= 32) {  // M3
            len = t & 31;
            if (len == 0 && !extend(31, len)) return -1;
            len += 2;
            if (!need(2)) return -1;
            dist = 1 + (ip[0] >> 2) + (static_cast<std::size_t>(ip[1]) << 6);
            state = ip[0] & 3;
            ip += 2;
        } else {               // M4 (16..31), or end-of-stream marker
            len = t & 7;
            if (len == 0 && !extend(7, len)) return -1;
            len += 2;
            if (!need(2)) return -1;
            std::size_t d = ((t & 8) << 11) + (ip[0] >> 2) + (static_cast<std::size_t>(ip[1]) << 6);
            state = ip[0] & 3;
            ip += 2;
            if (d == 0) return op - out;  // EOF marker (0x11 0x00 0x00)
            dist = d + 0x4000;
        }
        if (!copyMatch(dist, len)) return -1;
        if (state && !copyLiterals(state)) return -1;
    }
}

} // namespace respawn::lzo
