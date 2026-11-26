#include "core/Vfs.h"
#include "core/Log.h"
#include "core/Path.h"
#include "core/RfaArchive.h"
#include "core/ZipArchive.h"

#include <fstream>
#include <map>
#include <set>

namespace fs = std::filesystem;

namespace respawn {

namespace {

class DirectoryMount final : public IMount {
public:
    explicit DirectoryMount(fs::path root) : root_(std::move(root)) {
        // Build a case-insensitive index so Windows-authored paths resolve on any OS.
        std::error_code ec;
        for (auto it = fs::recursive_directory_iterator(root_, ec); !ec && it != fs::recursive_directory_iterator(); it.increment(ec)) {
            if (it->is_regular_file())
                index_[path::normalize(fs::relative(it->path(), root_).generic_string())] = it->path();
        }
    }
    bool exists(const std::string& p) const override { return index_.contains(p); }
    std::optional<Bytes> read(const std::string& p) const override {
        auto it = index_.find(p);
        if (it == index_.end()) return std::nullopt;
        std::ifstream f(it->second, std::ios::binary);
        if (!f) return std::nullopt;
        return Bytes((std::istreambuf_iterator<char>(f)), std::istreambuf_iterator<char>());
    }
    std::vector<std::string> list() const override {
        std::vector<std::string> out;
        for (auto& [k, _] : index_) out.push_back(k);
        return out;
    }
    std::string describe() const override { return "dir:" + root_.string(); }
private:
    fs::path root_;
    std::map<std::string, fs::path> index_;
};

} // namespace

std::unique_ptr<IMount> makeDirectoryMount(const fs::path& root) {
    return std::make_unique<DirectoryMount>(root);
}

void Vfs::mount(std::unique_ptr<IMount> m, std::string_view virtualPrefix) {
    log::debug("vfs: mount {} at '{}'", m->describe(), virtualPrefix);
    mounts_.push_back({path::normalize(virtualPrefix), std::move(m)});
}

bool Vfs::mountArchive(const fs::path& archive, std::string_view virtualPrefix) {
    std::unique_ptr<IMount> m;
    if (path::toLower(archive.extension().string()) == ".rfa") m = RfaArchive::open(archive);
    else m = ZipArchive::open(archive);
    if (!m) { log::warn("vfs: cannot open archive {}", archive.string()); return false; }
    mount(std::move(m), virtualPrefix);
    return true;
}

bool Vfs::mountDirectory(const fs::path& dir, std::string_view virtualPrefix) {
    if (!fs::is_directory(dir)) { log::warn("vfs: not a directory {}", dir.string()); return false; }
    mount(makeDirectoryMount(dir), virtualPrefix);
    return true;
}

const Vfs::Entry* Vfs::resolve(const std::string& n, std::string& rel) const {
    for (auto& e : mounts_) {
        if (e.prefix.empty()) rel = n;
        else if (n.size() > e.prefix.size() && n.compare(0, e.prefix.size(), e.prefix) == 0 && n[e.prefix.size()] == '/')
            rel = n.substr(e.prefix.size() + 1);
        else continue;
        if (e.mount->exists(rel)) return &e;
    }
    return nullptr;
}

bool Vfs::exists(std::string_view p) const {
    std::string rel;
    return resolve(path::normalize(p), rel) != nullptr;
}

std::optional<Bytes> Vfs::read(std::string_view p) const {
    std::string rel;
    if (auto* e = resolve(path::normalize(p), rel)) return e->mount->read(rel);
    return std::nullopt;
}

std::optional<std::string> Vfs::readText(std::string_view p) const {
    auto b = read(p);
    if (!b) return std::nullopt;
    return std::string(b->begin(), b->end());
}

std::vector<std::string> Vfs::list() const {
    std::set<std::string> out;
    for (auto& e : mounts_)
        for (auto& f : e.mount->list())
            out.insert(e.prefix.empty() ? f : e.prefix + "/" + f);
    return {out.begin(), out.end()};
}

} // namespace respawn
