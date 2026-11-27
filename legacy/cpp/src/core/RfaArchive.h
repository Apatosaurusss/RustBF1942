#pragma once
#include "core/Vfs.h"
#include <filesystem>
#include <map>
#include <memory>

namespace respawn {

// Battlefield 1942 / Vietnam .rfa archive (read-only).
// Layout (little-endian), as observed in retail BF1942 archives:
//   u32 directoryOffset, u32 compressedFlag (1), ...file data...
//   at directoryOffset: u32 count, then per entry:
//     u32 nameLength, char name[nameLength],
//     u32 storedSize, u32 size, u32 dataOffset, u32 unk0, u32 unk1, u32 unk2
//   compressed file data at dataOffset:
//     u32 segmentCount, segmentCount x {u32 compressed, u32 size, u32 offset},
//     then LZO1X segments; offsets are relative to the end of the segment table.
// See docs/formats/rfa.md.
class RfaArchive final : public IMount {
public:
    static std::unique_ptr<RfaArchive> open(const std::filesystem::path& file);

    bool exists(const std::string& p) const override { return entries_.contains(p); }
    std::optional<Bytes> read(const std::string& p) const override;
    std::vector<std::string> list() const override;
    std::string describe() const override { return "rfa:" + file_.string(); }

    struct Entry {
        std::string name;  // original spelling
        std::uint32_t storedSize = 0, size = 0, offset = 0;
    };
    const std::map<std::string, Entry>& entries() const { return entries_; }
    bool compressed() const { return compressed_; }

private:
    std::filesystem::path file_;
    Bytes data_;
    bool compressed_ = false;
    std::map<std::string, Entry> entries_;
};

} // namespace respawn
