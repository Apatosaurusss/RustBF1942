// respawn-mesh: inspect, validate and convert BF1942 StandardMesh (.sm) files.
#include "core/Log.h"
#include "core/Path.h"
#include "model/MeshExport.h"
#include "model/StandardMesh.h"

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <fstream>
#include <map>
#include <string>
#include <vector>

using namespace respawn;
using namespace respawn::model;
namespace fs = std::filesystem;

static void usage() {
    std::puts(
        "usage: respawn-mesh [--mount <archive|dir>]... <command> ...\n"
        "  info  <mesh>                  print LODs, materials, collision\n"
        "  obj   <mesh> <out.obj>        convert to Wavefront OBJ\n"
        "  gltf  <mesh> <out.glb>        convert to binary glTF 2.0\n"
        "  check                         parse every .sm in the mounts, verify the round trip (bounds: warning)\n"
        "options for obj/gltf: --lod <n> (default 0), --collision\n"
        "<mesh> is a path inside the mounts, or a file on disk when nothing is mounted.");
}

static bool writeFile(const fs::path& p, const void* data, size_t size) {
    std::ofstream f(p, std::ios::binary);
    f.write(static_cast<const char*>(data), static_cast<std::streamsize>(size));
    return bool(f);
}

static void printInfo(const StandardMesh& m) {
    std::printf("version %u, bounds (%g %g %g) .. (%g %g %g)\n", m.version, m.boundsMin.x, m.boundsMin.y, m.boundsMin.z,
                m.boundsMax.x, m.boundsMax.y, m.boundsMax.z);
    for (size_t l = 0; l < m.lods.size(); ++l) {
        auto& lod = m.lods[l];
        if (lod.empty()) { std::printf("lod %zu: empty\n", l); continue; }
        std::printf("lod %zu:\n", l);
        for (auto& mat : lod.materials)
            std::printf("  %-40s %6zu verts %6zu tris  format 0x%x flags %u\n", mat.name.c_str(), mat.vertices.size(),
                        mat.triangles().size(), mat.format, mat.flags);
    }
    for (size_t i = 0; i < m.collision.size(); ++i) {
        auto& c = m.collision[i];
        std::printf("collision %zu: v%u, %zu verts, %zu faces, %zu bytes\n", i, c.version, c.vertices.size(), c.faces.size(), c.raw.size());
    }
    for (size_t i = 0; i < m.extraMeshSets.size(); ++i) {
        size_t tris = 0;
        for (auto& lod : m.extraMeshSets[i]) for (auto& mat : lod.materials) tris += mat.triangles().size();
        std::printf("extra mesh set %zu: %zu LODs, %zu tris\n", i, m.extraMeshSets[i].size(), tris);
    }
    std::printf("trailer: %zu bytes\n", m.trailer.size());
}

// Bounds in the header equal the min/max of the LOD 0 positions in every retail file.
static bool boundsMatch(const StandardMesh& m) {
    if (m.lods.empty()) return true;
    bool any = false;
    Vec3 lo{1e30f, 1e30f, 1e30f}, hi{-1e30f, -1e30f, -1e30f};
    for (auto& mat : m.lods[0].materials)
        for (auto& v : mat.vertices) {
            any = true;
            lo = {std::min(lo.x, v.position.x), std::min(lo.y, v.position.y), std::min(lo.z, v.position.z)};
            hi = {std::max(hi.x, v.position.x), std::max(hi.y, v.position.y), std::max(hi.z, v.position.z)};
        }
    if (!any) return true;
    auto eq = [](float a, float b) { return std::fabs(a - b) <= 1e-4f * std::max(1.0f, std::fabs(a)); };
    return eq(lo.x, m.boundsMin.x) && eq(lo.y, m.boundsMin.y) && eq(lo.z, m.boundsMin.z) &&
           eq(hi.x, m.boundsMax.x) && eq(hi.y, m.boundsMax.y) && eq(hi.z, m.boundsMax.z);
}

int main(int argc, char** argv) {
    std::vector<std::string> mounts, pos;
    ExportOptions opt;
    for (int i = 1; i < argc; ++i) {
        std::string a = argv[i];
        auto next = [&]() -> std::string { if (i + 1 >= argc) { usage(); std::exit(2); } return argv[++i]; };
        if (a == "--mount") mounts.push_back(next());
        else if (a == "--lod") opt.lod = std::stoul(next());
        else if (a == "--collision") opt.collision = true;
        else if (a == "--verbose") log::setLevel(log::Level::Debug);
        else if (a.starts_with("--")) { usage(); return 2; }
        else pos.push_back(a);
    }
    if (pos.empty()) { usage(); return 2; }
    const std::string cmd = pos[0];

    Vfs vfs;
    for (auto& m : mounts) {
        bool ok = fs::is_directory(m) ? vfs.mountDirectory(m) : vfs.mountArchive(m, "");
        if (!ok) { std::fprintf(stderr, "cannot mount %s\n", m.c_str()); return 1; }
    }

    if (cmd == "check") {
        if (mounts.empty()) { usage(); return 2; }
        int total = 0, parseFail = 0, boundsFail = 0, roundTripFail = 0;
        std::map<std::uint32_t, int> versions;
        size_t tris = 0;
        for (auto& f : vfs.list()) {
            if (!f.ends_with(".sm")) continue;
            ++total;
            auto data = vfs.read(f);
            std::string err;
            auto m = data ? StandardMesh::parse(*data, &err) : std::nullopt;
            if (!m) { ++parseFail; std::printf("PARSE  %s: %s\n", f.c_str(), err.c_str()); continue; }
            ++versions[m->version];
            if (!boundsMatch(*m)) { ++boundsFail; std::printf("warning: header bounds differ from LOD 0 in %s\n", f.c_str()); }
            if (m->serialize() != *data) { ++roundTripFail; std::printf("ROUND  %s\n", f.c_str()); }
            if (!m->lods.empty())
                for (auto& mat : m->lods[0].materials) tris += mat.triangles().size();
        }
        std::printf("%d meshes:", total);
        for (auto& [v, n] : versions) std::printf(" v%u x%d", v, n);
        std::printf(", %zu LOD0 triangles; %d parse failures, %d round-trip mismatches, %d bounds warnings\n",
                    tris, parseFail, roundTripFail, boundsFail);
        return parseFail || roundTripFail ? 1 : 0;
    }

    if (pos.size() < 2) { usage(); return 2; }
    std::optional<Bytes> data;
    if (mounts.empty()) {
        std::ifstream f(pos[1], std::ios::binary);
        if (f) data = Bytes((std::istreambuf_iterator<char>(f)), std::istreambuf_iterator<char>());
    } else {
        data = vfs.read(pos[1]);
    }
    if (!data) { std::fprintf(stderr, "cannot read %s\n", pos[1].c_str()); return 1; }
    std::string err;
    auto mesh = StandardMesh::parse(*data, &err);
    if (!mesh) { std::fprintf(stderr, "%s: %s\n", pos[1].c_str(), err.c_str()); return 1; }

    if (cmd == "info") { printInfo(*mesh); return 0; }
    if (pos.size() < 3) { usage(); return 2; }
    if (opt.lod >= mesh->lods.size() || mesh->lods[opt.lod].empty())
        std::fprintf(stderr, "warning: LOD %zu has no geometry\n", opt.lod);
    if (cmd == "obj") {
        std::string s = toObj(*mesh, opt);
        return writeFile(pos[2], s.data(), s.size()) ? 0 : 1;
    }
    if (cmd == "gltf") {
        Bytes b = toGlb(*mesh, opt);
        return writeFile(pos[2], b.data(), b.size()) ? 0 : 1;
    }
    usage();
    return 2;
}
