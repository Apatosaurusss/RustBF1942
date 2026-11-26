#pragma once
#include <cstdint>
#include <filesystem>
#include <memory>
#include <optional>
#include <string>
#include <string_view>
#include <vector>

namespace respawn {

using Bytes = std::vector<std::uint8_t>;

// A source of files: a real directory or an archive.
// Paths passed in are already normalized and relative to the mount.
class IMount {
public:
    virtual ~IMount() = default;
    virtual bool exists(const std::string& path) const = 0;
    virtual std::optional<Bytes> read(const std::string& path) const = 0;
    virtual std::vector<std::string> list() const = 0;
    virtual std::string describe() const = 0;
};

std::unique_ptr<IMount> makeDirectoryMount(const std::filesystem::path& root);

// Virtual file system mirroring Refractor's fileManager.
// Mounts are attached at a virtual prefix (e.g. "objects"), matching
// `fileManager.mountArchive <archive> <virtualPath>`. Earlier mounts take
// precedence, which is how mods override base game content.
class Vfs {
public:
    void mount(std::unique_ptr<IMount> m, std::string_view virtualPrefix = {});
    bool mountArchive(const std::filesystem::path& archive, std::string_view virtualPrefix);
    bool mountDirectory(const std::filesystem::path& dir, std::string_view virtualPrefix = {});

    bool exists(std::string_view path) const;
    std::optional<Bytes> read(std::string_view path) const;
    std::optional<std::string> readText(std::string_view path) const;
    std::vector<std::string> list() const;
    size_t mountCount() const { return mounts_.size(); }

private:
    struct Entry { std::string prefix; std::unique_ptr<IMount> mount; };
    const Entry* resolve(const std::string& normalized, std::string& rel) const;
    std::vector<Entry> mounts_;
};

} // namespace respawn
