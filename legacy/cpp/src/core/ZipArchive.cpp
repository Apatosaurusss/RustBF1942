#include "core/ZipArchive.h"
#include "core/Log.h"
#include "core/Path.h"

#include <fstream>
#include <zlib.h>

namespace respawn {

namespace {
std::uint16_t rd16(const Bytes& b, size_t o) { return static_cast<std::uint16_t>(b[o] | (b[o + 1] << 8)); }
std::uint32_t rd32(const Bytes& b, size_t o) {
    return static_cast<std::uint32_t>(b[o]) | (static_cast<std::uint32_t>(b[o + 1]) << 8) |
           (static_cast<std::uint32_t>(b[o + 2]) << 16) | (static_cast<std::uint32_t>(b[o + 3]) << 24);
}
} // namespace

std::unique_ptr<ZipArchive> ZipArchive::open(const std::filesystem::path& file) {
    std::ifstream f(file, std::ios::binary);
    if (!f) return nullptr;
    auto z = std::unique_ptr<ZipArchive>(new ZipArchive());
    z->file_ = file;
    z->data_.assign(std::istreambuf_iterator<char>(f), std::istreambuf_iterator<char>());
    const Bytes& d = z->data_;
    if (d.size() < 22) return nullptr;

    // Locate end-of-central-directory record (scan back over optional comment).
    size_t eocd = std::string::npos;
    size_t minPos = d.size() > 22 + 0xFFFF ? d.size() - 22 - 0xFFFF : 0;
    for (size_t i = d.size() - 22 + 1; i-- > minPos;)
        if (rd32(d, i) == 0x06054b50) { eocd = i; break; }
    if (eocd == std::string::npos) { log::warn("zip: no EOCD in {}", file.string()); return nullptr; }

    std::uint16_t count = rd16(d, eocd + 10);
    size_t p = rd32(d, eocd + 16);
    for (std::uint16_t i = 0; i < count; ++i) {
        if (p + 46 > d.size() || rd32(d, p) != 0x02014b50) { log::warn("zip: bad central directory in {}", file.string()); return nullptr; }
        Entry e;
        e.method = rd16(d, p + 10);
        e.crc = rd32(d, p + 16);
        e.compressedSize = rd32(d, p + 20);
        e.size = rd32(d, p + 24);
        std::uint16_t nameLen = rd16(d, p + 28), extraLen = rd16(d, p + 30), commentLen = rd16(d, p + 32);
        e.localHeaderOffset = rd32(d, p + 42);
        if (p + 46 + nameLen > d.size()) return nullptr;
        std::string name(reinterpret_cast<const char*>(&d[p + 46]), nameLen);
        if (!name.empty() && name.back() != '/' && name.back() != '\\')
            z->entries_[path::normalize(name)] = e;
        p += 46 + nameLen + extraLen + commentLen;
    }
    return z;
}

std::optional<Bytes> ZipArchive::read(const std::string& p) const {
    auto it = entries_.find(p);
    if (it == entries_.end()) return std::nullopt;
    const Entry& e = it->second;
    size_t lh = e.localHeaderOffset;
    if (lh + 30 > data_.size() || rd32(data_, lh) != 0x04034b50) return std::nullopt;
    size_t start = lh + 30 + rd16(data_, lh + 26) + rd16(data_, lh + 28);
    if (start + e.compressedSize > data_.size()) return std::nullopt;

    Bytes out;
    if (e.method == 0) {
        out.assign(data_.begin() + start, data_.begin() + start + e.size);
    } else if (e.method == 8) {
        out.resize(e.size);
        z_stream s{};
        if (inflateInit2(&s, -MAX_WBITS) != Z_OK) return std::nullopt;
        s.next_in = const_cast<Bytef*>(&data_[start]);
        s.avail_in = e.compressedSize;
        s.next_out = out.data();
        s.avail_out = e.size;
        int rc = inflate(&s, Z_FINISH);
        inflateEnd(&s);
        if (rc != Z_STREAM_END) { log::warn("zip: inflate failed for {}", p); return std::nullopt; }
    } else {
        log::warn("zip: unsupported compression method {} for {}", e.method, p);
        return std::nullopt;
    }
    if (crc32(0L, out.data(), static_cast<uInt>(out.size())) != e.crc) {
        log::warn("zip: CRC mismatch for {}", p);
        return std::nullopt;
    }
    return out;
}

std::vector<std::string> ZipArchive::list() const {
    std::vector<std::string> out;
    for (auto& [k, _] : entries_) out.push_back(k);
    return out;
}

} // namespace respawn
