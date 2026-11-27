#include "world/World.h"
#include "core/Log.h"
#include "core/Path.h"

#include <algorithm>
#include <charconv>
#include <cmath>

namespace respawn {

std::optional<Vec3> parseVec3(std::string_view s) {
    float v[3] = {0, 0, 0};
    for (int i = 0; i < 3 && !s.empty(); ++i) {
        auto slash = s.find('/');
        std::string_view part = s.substr(0, slash);
        auto r = std::from_chars(part.data(), part.data() + part.size(), v[i]);
        if (r.ec != std::errc{}) return std::nullopt;
        s = slash == std::string_view::npos ? std::string_view{} : s.substr(slash + 1);
    }
    return Vec3{v[0], v[1], v[2]};
}

void World::bind(script::ConInterpreter& con) {
    con.registerCommand("object.*", [this](const script::Args& a, const script::CallSite& s) { handle(a, s); });
}

void World::handle(const script::Args& a, const script::CallSite& s) {
    const std::string& m = a[0];
    if (m == "create") {
        if (a.size() < 2) return;
        ObjectInstance o;
        o.templateName = path::toLower(a[1]);
        o.sourceFile = s.file;
        objects_.push_back(std::move(o));
        return;
    }
    if (objects_.empty()) { log::warn("{}:{}: Object.{} before Object.create", s.file, s.line, m); return; }
    ObjectInstance& o = objects_.back();
    auto vec = [&]() -> std::optional<Vec3> {
        if (a.size() < 2) return std::nullopt;
        auto v = parseVec3(a[1]);
        if (!v) log::warn("{}:{}: bad vector '{}'", s.file, s.line, a[1]);
        return v;
    };
    auto num = [&](int& out) { if (a.size() >= 2) std::from_chars(a[1].data(), a[1].data() + a[1].size(), out); };

    if (m == "absoluteposition") { if (auto v = vec()) o.position = *v; }
    else if (m == "rotation") { if (auto v = vec()) o.rotation = *v; }
    else if (m == "geometry.scale") { if (auto v = vec()) o.scale = *v; }
    else if (m == "setteam") num(o.team);
    else if (m == "setosid") num(o.osId);
    else if (m == "setname") { if (a.size() >= 2) o.name = a[1]; }
    else log::debug("{}:{}: Object.{} ignored", s.file, s.line, m);
}

float Terrain::sample(int i, int j) const {
    i = std::clamp(i, 0, resolution - 1);
    j = std::clamp(j, 0, resolution - 1);
    return heights[size_t(j) * resolution + i] * yScale / 256.0f;
}

float Terrain::heightAt(float x, float z) const {
    float cell = worldSize / resolution;
    float fx = x / cell, fz = z / cell;
    int i = int(std::floor(fx)), j = int(std::floor(fz));
    float tx = fx - i, tz = fz - j;
    float a = sample(i, j), b = sample(i + 1, j), c = sample(i, j + 1), d = sample(i + 1, j + 1);
    return (a * (1 - tx) + b * tx) * (1 - tz) + (c * (1 - tx) + d * tx) * tz;
}

std::optional<Terrain> Terrain::load(const Vfs& vfs, const std::map<std::string, script::Args>& p) {
    auto str = [&](const char* k) { auto it = p.find(k); return it == p.end() || it->second.empty() ? std::string{} : it->second[0]; };
    auto flt = [&](const char* k, float def) { std::string v = str(k); float f = def; if (!v.empty()) std::from_chars(v.data(), v.data() + v.size(), f); return f; };

    Terrain t;
    t.heightmapFile = str("file");
    t.materialMapFile = str("materialmap");
    t.texBaseName = str("texbasename");
    t.detailTexName = str("detailtexname");
    t.worldSize = flt("worldsize", 0);
    t.yScale = flt("yscale", 1);
    t.waterLevel = flt("waterlevel", 0);
    t.seaFloorLevel = flt("seafloorlevel", 0);

    auto raw = vfs.read(t.heightmapFile + ".raw");
    if (!raw) { log::warn("terrain: heightmap {}.raw not found", t.heightmapFile); return std::nullopt; }
    size_t n = raw->size() / 2;
    t.resolution = int(std::lround(std::sqrt(double(n))));
    if (size_t(t.resolution) * t.resolution != n || t.worldSize <= 0) { log::warn("terrain: unexpected heightmap size {}", raw->size()); return std::nullopt; }
    t.heights.resize(n);
    for (size_t i = 0; i < n; ++i) t.heights[i] = std::uint16_t((*raw)[2 * i] | (*raw)[2 * i + 1] << 8);
    if (auto mat = vfs.read(t.materialMapFile + ".raw")) t.materials = std::move(*mat);
    return t;
}

} // namespace respawn
