#include "core/RfaArchive.h"
#include "core/Log.h"
#include "core/Lzo.h"
#include "core/Path.h"

#include <fstream>

namespace respawn {

namespace {
bool rd32(const Bytes& b, size_t o, std::uint32_t& v) {
    if (o > b.size() || b.size() - o < 4) return false;
    v = static_cast<std::uint32_t>(b[o]) | (static_cast<std::uint32_t>(b[o + 1]) << 8) |
        (static_cast<std::uint32_t>(b[o + 2]) << 16) | (static_cast<std::uint32_t>(b[o + 3]) << 24);
    return true;
}
} // namespace

std::unique_ptr<RfaArchive> RfaArchive::open(const std::filesystem::path& file) {
    std::ifstream f(file, std::ios::binary);
    if (!f) return nullptr;
    auto a = std::unique_ptr<RfaArchive>(new RfaArchive());
    a->file_ = file;
    a->data_.assign(std::istreambuf_iterator<char>(f), std::istreambuf_iterator<char>());
    const Bytes& d = a->data_;

    std::uint32_t dirOffset, flag, count;
    if (!rd32(d, 0, dirOffset) || !rd32(d, 4, flag) || !rd32(d, dirOffset, count)) {
        log::warn("rfa: bad header in {}", file.string());
        return nullptr;
    }
    a->compressed_ = flag != 0;
    size_t p = size_t(dirOffset) + 4;
    for (std::uint32_t i = 0; i < count; ++i) {
        std::uint32_t nameLen;
        if (!rd32(d, p, nameLen) || nameLen > d.size() - p - 4) { log::warn("rfa: truncated directory in {}", file.string()); return nullptr; }
        Entry e;
        e.name.assign(reinterpret_cast<const char*>(&d[p + 4]), nameLen);
        p += 4 + nameLen;
        std::uint32_t unk;
        if (!rd32(d, p, e.storedSize) || !rd32(d, p + 4, e.size) || !rd32(d, p + 8, e.offset) || !rd32(d, p + 20, unk)) {
            log::warn("rfa: truncated entry in {}", file.string());
            return nullptr;
        }
        p += 24;
        a->entries_[path::normalize(e.name)] = std::move(e);
    }
    return a;
}

std::optional<Bytes> RfaArchive::read(const std::string& p) const {
    auto it = entries_.find(p);
    if (it == entries_.end()) return std::nullopt;
    const Entry& e = it->second;

    if (!compressed_) {
        if (e.offset > data_.size() || data_.size() - e.offset < e.size) return std::nullopt;
        return Bytes(data_.begin() + e.offset, data_.begin() + e.offset + e.size);
    }

    std::uint32_t segCount;
    if (!rd32(data_, e.offset, segCount) || segCount > 0x10000) return std::nullopt;
    size_t base = size_t(e.offset) + 4 + size_t(segCount) * 12;
    Bytes out(e.size);
    size_t written = 0;
    for (std::uint32_t s = 0; s < segCount; ++s) {
        std::uint32_t csize, usize, off;
        size_t h = size_t(e.offset) + 4 + size_t(s) * 12;
        if (!rd32(data_, h, csize) || !rd32(data_, h + 4, usize) || !rd32(data_, h + 8, off)) return std::nullopt;
        size_t src = base + off;
        if (src > data_.size() || data_.size() - src < csize || usize > out.size() - written) {
            log::warn("rfa: segment out of range in {}", e.name);
            return std::nullopt;
        }
        auto n = lzo::decompress1x(&data_[src], csize, out.data() + written, usize);
        if (n != static_cast<std::ptrdiff_t>(usize)) {
            log::warn("rfa: LZO error in {} segment {}", e.name, s);
            return std::nullopt;
        }
        written += usize;
    }
    if (written != e.size) { log::warn("rfa: size mismatch for {}", e.name); return std::nullopt; }
    return out;
}

std::vector<std::string> RfaArchive::list() const {
    std::vector<std::string> out;
    for (auto& [k, _] : entries_) out.push_back(k);
    return out;
}

} // namespace respawn
