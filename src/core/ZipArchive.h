#pragma once
#include "core/Vfs.h"
#include <filesystem>
#include <map>
#include <memory>

namespace respawn {

// Read-only zip reader (stored + deflate), the container format used by
// Battlefield 2 / 2142 content archives. No zip64 / encryption support.
class ZipArchive final : public IMount {
public:
    static std::unique_ptr<ZipArchive> open(const std::filesystem::path& file);

    bool exists(const std::string& p) const override { return entries_.contains(p); }
    std::optional<Bytes> read(const std::string& p) const override;
    std::vector<std::string> list() const override;
    std::string describe() const override { return "zip:" + file_.string(); }

private:
    struct Entry {
        std::uint16_t method = 0;
        std::uint32_t compressedSize = 0, size = 0, localHeaderOffset = 0, crc = 0;
    };
    std::filesystem::path file_;
    Bytes data_;
    std::map<std::string, Entry> entries_;
};

} // namespace respawn
