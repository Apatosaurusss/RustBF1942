// respawn-map: load a BF1942 level the way the game does, report compatibility
// and render a top-down overview (terrain colour map + hill shading + objects).
#include "core/Log.h"
#include "core/Path.h"
#include "image/Image.h"
#include "script/ConInterpreter.h"
#include "script/ObjectTemplate.h"
#include "world/World.h"

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <format>
#include <map>
#include <memory>
#include <set>
#include <string>
#include <vector>

using namespace respawn;
namespace fs = std::filesystem;

static void usage() {
    std::puts(
        "usage: respawn-map --mount <archive>... --level <name> [options]\n"
        "  --mode <conquest|ctf|tdm|coop>   game mode scripts to run (default conquest)\n"
        "  --png <file>                     write an overview image\n"
        "  --size <px>                      overview size (default 2048)\n"
        "  --verbose");
}

struct Marker { std::uint8_t r, g, b; int radius; };

int main(int argc, char** argv) {
    std::vector<std::string> mounts;
    std::string level, mode = "conquest", png;
    int size = 2048;
    for (int i = 1; i < argc; ++i) {
        std::string a = argv[i];
        auto next = [&]() -> std::string { if (i + 1 >= argc) { usage(); std::exit(2); } return argv[++i]; };
        if (a == "--mount") mounts.push_back(next());
        else if (a == "--level") level = next();
        else if (a == "--mode") mode = next();
        else if (a == "--png") png = next();
        else if (a == "--size") size = std::stoi(next());
        else if (a == "--verbose") log::setLevel(log::Level::Debug);
        else { usage(); return 2; }
    }
    if (level.empty() || mounts.empty()) { usage(); return 2; }

    Vfs vfs;
    for (auto& m : mounts) if (!vfs.mountArchive(m, "")) return 1;

    script::ConInterpreter con(vfs);
    std::map<std::string, std::unique_ptr<script::TemplateRegistry>> reg;
    for (const char* ns : {"ObjectTemplate", "GeometryTemplate", "WeaponTemplate", "AiTemplate",
                           "AiTemplatePlugin", "LodSelectorTemplate", "KitTemplate"}) {
        auto r = std::make_unique<script::TemplateRegistry>(ns);
        r->bind(con);
        reg[path::toLower(ns)] = std::move(r);
    }
    World world;
    world.bind(con);

    // 1. Object library (every .con under objects/).
    int scripts = 0;
    for (auto& f : vfs.list())
        if (f.starts_with("objects/") && f.ends_with(".con")) { con.runFile(f); ++scripts; }
    size_t libraryObjects = world.objects().size();

    // 2. Level scripts, in game order.
    std::string dir = "bf1942/levels/" + path::toLower(level);
    if (!vfs.exists(dir + "/init.con")) { log::error("level {} not found in mounted archives", level); return 1; }
    con.runFile(dir + "/init.con");
    con.runFile(dir + "/staticobjects.con");
    con.runFile(dir + "/" + mode + ".con", {"host"});

    // 3. Terrain.
    std::optional<Terrain> terrain;
    for (auto& [_, t] : reg["geometrytemplate"]->all()) {
        if (!path::iequals(t->type, "patchTerrain")) continue;
        std::map<std::string, script::Args> props;
        for (auto& p : t->properties) props[p.name] = p.args;
        terrain = Terrain::load(vfs, props);
    }

    // ---- Report
    auto& objs = world.objects();
    std::vector<const ObjectInstance*> placed;
    for (size_t i = libraryObjects; i < objs.size(); ++i) placed.push_back(&objs[i]);
    auto* otr = reg["objecttemplate"].get();
    std::map<std::string, int> missing, byType;
    double heightErr = 0; int heightN = 0, floating = 0;
    for (auto* o : placed) {
        auto* t = otr->get(o->templateName);
        if (!t) { ++missing[o->templateName]; continue; }
        ++byType[t->type];
        if (terrain && o->sourceFile.ends_with("staticobjects.con")) {
            float d = o->position.y - terrain->heightAt(o->position.x, o->position.z);
            heightErr += std::abs(d); ++heightN;
            if (d > 3) ++floating;
        }
    }
    std::printf("level %s (%s)\n", level.c_str(), mode.c_str());
    std::printf("  object library: %d scripts, %zu object templates, %zu geometries\n", scripts,
                otr->all().size(), reg["geometrytemplate"]->all().size());
    if (terrain)
        std::printf("  terrain: %dx%d samples, %.0f m, yScale %.2f, water %.2f m, height %.1f..%.1f m\n",
                    terrain->resolution, terrain->resolution, terrain->worldSize, terrain->yScale, terrain->waterLevel,
                    terrain->sample(0, 0) * 0 + *std::min_element(terrain->heights.begin(), terrain->heights.end()) * terrain->yScale / 256,
                    *std::max_element(terrain->heights.begin(), terrain->heights.end()) * terrain->yScale / 256);
    std::printf("  placed objects: %zu (%zu with known templates)\n", placed.size(), placed.size() - [&] { size_t n = 0; for (auto& [_, c] : missing) n += c; return n; }());
    for (auto& [t, n] : byType) std::printf("    %-24s %d\n", t.c_str(), n);
    if (heightN) std::printf("  static objects vs terrain: mean |dy| %.2f m, %d more than 3 m above ground\n", heightErr / heightN, floating);
    if (!missing.empty()) {
        std::printf("  templates not found (%zu):", missing.size());
        for (auto& [t, n] : missing) std::printf(" %s(%d)", t.c_str(), n);
        std::printf("\n");
    }
    std::printf("  script errors %d, unhandled command kinds %zu\n", con.errorCount(), con.unhandledCommands().size());

    if (png.empty() || !terrain) return 0;

    // ---- Overview image
    // Colour map: texBaseName + "XXxZZ.dds" tiles (XX = column west to east, ZZ = row south to north).
    std::vector<std::vector<std::optional<Image>>> tiles;
    int grid = 0;
    while (vfs.exists(std::format("{}{:02}x00.dds", terrain->texBaseName, grid))) ++grid;
    tiles.assign(grid, std::vector<std::optional<Image>>(grid));
    for (int a = 0; a < grid; ++a)
        for (int b = 0; b < grid; ++b)
            if (auto bytes = vfs.read(std::format("{}{:02}x{:02}.dds", terrain->texBaseName, a, b))) tiles[a][b] = decodeDds(*bytes);

    Image img(size, size);
    const float ws = terrain->worldSize;
    auto toPixel = [&](float x, float z, int& px, int& py) {  // north (z+) is up
        px = int(x / ws * size);
        py = int((1 - z / ws) * size);
    };
    const float light[3] = {-0.5f, 0.7f, 0.5f};
    float cell = ws / terrain->resolution;
    for (int py = 0; py < size; ++py)
        for (int px = 0; px < size; ++px) {
            float x = (px + 0.5f) / size * ws, z = (1 - (py + 0.5f) / size) * ws;
            float u = x / ws, v = z / ws;
            float col[3] = {120, 120, 120};
            if (grid) {
                int ta = std::min(int(u * grid), grid - 1), tb = std::min(int(v * grid), grid - 1);
                auto& t = tiles[ta][tb];
                if (t) {
                    float lu = u * grid - std::min(int(u * grid), grid - 1), lv = v * grid - std::min(int(v * grid), grid - 1);
                    int tx = std::clamp(int(lu * t->width), 0, t->width - 1), ty = std::clamp(int(lv * t->height), 0, t->height - 1);
                    const std::uint8_t* c = t->at(tx, ty);
                    col[0] = c[0]; col[1] = c[1]; col[2] = c[2];
                }
            }
            float h = terrain->heightAt(x, z);
            float dx = (terrain->heightAt(x + cell, z) - terrain->heightAt(x - cell, z)) / (2 * cell);
            float dz = (terrain->heightAt(x, z + cell) - terrain->heightAt(x, z - cell)) / (2 * cell);
            float nx = -dx, ny = 1, nz = -dz, len = std::sqrt(nx * nx + ny * ny + nz * nz);
            float shade = std::clamp((nx * light[0] + ny * light[1] + nz * light[2]) / len / 0.7f, 0.35f, 1.25f);
            std::uint8_t* o = img.at(px, py);
            if (h < terrain->waterLevel) {
                float depth = std::clamp((terrain->waterLevel - h) / 20.0f, 0.0f, 1.0f);
                float w[3] = {40, 90, 130};
                for (int i = 0; i < 3; ++i) col[i] = col[i] * (1 - depth) * 0.4f + w[i] * (0.6f + 0.4f * depth);
                shade = 1;
            }
            for (int i = 0; i < 3; ++i) o[i] = std::uint8_t(std::clamp(col[i] * shade, 0.0f, 255.0f));
            o[3] = 255;
        }

    auto dot = [&](const Vec3& p, Marker m) {
        int cx, cy;
        toPixel(p.x, p.z, cx, cy);
        int r = m.radius * size / 2048;
        for (int y = -r - 1; y <= r + 1; ++y)
            for (int x = -r - 1; x <= r + 1; ++x) {
                int X = cx + x, Y = cy + y;
                if (X < 0 || Y < 0 || X >= size || Y >= size) continue;
                int d2 = x * x + y * y;
                if (d2 > (r + 1) * (r + 1)) continue;
                std::uint8_t* o = img.at(X, Y);
                bool edge = d2 > r * r;
                o[0] = edge ? 0 : m.r; o[1] = edge ? 0 : m.g; o[2] = edge ? 0 : m.b;
            }
    };
    auto teamColour = [](int team) -> Marker {
        if (team == 1) return {220, 60, 50, 0};
        if (team == 2) return {60, 120, 230, 0};
        return {235, 235, 235, 0};
    };
    for (auto* o : placed) {
        auto* t = otr->get(o->templateName);
        std::string type = t ? path::toLower(t->type) : "";
        Marker m{200, 200, 200, 0};
        if (!t) m = {255, 0, 255, 4};
        else if (type == "bundle" || type == "simpleobject" || type == "obstacle") {
            int cx, cy;  // scenery: a single darkened pixel
            toPixel(o->position.x, o->position.z, cx, cy);
            if (cx >= 0 && cy >= 0 && cx < size && cy < size) for (int i = 0; i < 3; ++i) img.at(cx, cy)[i] = std::uint8_t(img.at(cx, cy)[i] / 2);
            continue;
        }
        else if (type == "controlpoint") { m = teamColour(o->team); m.radius = 14; }
        else if (type == "objectspawner") { m = teamColour(o->team); m.radius = 7; m.r = std::uint8_t(m.r * 0.8 + 40); m.g = std::uint8_t(m.g * 0.8 + 40); }
        else if (type == "spawnpoint") { m = {255, 210, 60, 3}; }
        dot(o->position, m);
    }
    if (!writePng(img, png)) { log::error("cannot write {}", png); return 1; }
    std::printf("  wrote %s (%dx%d, %d m per pixel)\n", png.c_str(), size, size, int(ws / size));
    return 0;
}
