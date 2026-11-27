#include "model/MeshExport.h"

#include <algorithm>
#include <bit>
#include <cmath>
#include <cstring>
#include <format>
#include <limits>

namespace respawn::model {

namespace {

// Finite floats only: JSON and most importers reject NaN/inf.
float finite(float v) { return std::isfinite(v) ? v : 0.0f; }

std::string jsonString(const std::string& s) {
    std::string o = "\"";
    for (unsigned char c : s) {
        if (c == '"' || c == '\\') { o += '\\'; o += char(c); }
        else if (c < 0x20) o += std::format("\\u{:04x}", c);
        else if (c < 0x80) o += char(c);
        else o += std::format("\\u{:04x}", c);  // names are Latin-1 in the file
    }
    return o + "\"";
}

const SmLod* pickLod(const StandardMesh& m, size_t lod) {
    return lod < m.lods.size() ? &m.lods[lod] : nullptr;
}

} // namespace

std::string toObj(const StandardMesh& mesh, const ExportOptions& opt) {
    std::string o = "# exported by respawn-mesh\n";
    size_t base = 1;  // OBJ indices are 1-based and global
    if (const SmLod* lod = pickLod(mesh, opt.lod)) {
        for (auto& m : lod->materials) {
            o += std::format("g {}\nusemtl {}\n", m.name, m.name);
            for (auto& v : m.vertices) o += std::format("v {} {} {}\n", finite(v.position.x), finite(v.position.y), -finite(v.position.z));
            for (auto& v : m.vertices) o += std::format("vn {} {} {}\n", finite(v.normal.x), finite(v.normal.y), -finite(v.normal.z));
            for (auto& v : m.vertices) o += std::format("vt {} {}\n", finite(v.uv0[0]), 1.0f - finite(v.uv0[1]));
            for (auto& t : m.triangles()) {
                size_t a = base + t[0], b = base + t[2], c = base + t[1];
                o += std::format("f {0}/{0}/{0} {1}/{1}/{1} {2}/{2}/{2}\n", a, b, c);
            }
            base += m.vertices.size();
        }
    }
    if (opt.collision) {
        for (size_t i = 0; i < mesh.collision.size(); ++i) {
            auto& c = mesh.collision[i];
            o += std::format("g collision{}\n", i);
            for (auto& v : c.vertices) o += std::format("v {} {} {}\n", finite(v.position.x), finite(v.position.y), -finite(v.position.z));
            for (auto& f : c.faces) o += std::format("f {} {} {}\n", base + f.v[0], base + f.v[2], base + f.v[1]);
            base += c.vertices.size();
        }
    }
    return o;
}

Bytes toGlb(const StandardMesh& mesh, const ExportOptions& opt) {
    Bytes bin;
    std::vector<std::string> views, accessors, materials, meshes, nodes;

    auto align4 = [&] { while (bin.size() % 4) bin.push_back(0); };
    auto putF = [&](float f) { auto u = std::bit_cast<std::uint32_t>(finite(f)); for (int i = 0; i < 4; ++i) bin.push_back(std::uint8_t(u >> (8 * i))); };
    auto putU16 = [&](std::uint16_t v) { bin.push_back(std::uint8_t(v)); bin.push_back(std::uint8_t(v >> 8)); };
    // Adds a bufferView + accessor for data appended by `fill`; returns the accessor index.
    auto addAccessor = [&](size_t count, const char* type, int componentType, int target, auto fill, const std::string& extra = {}) {
        align4();
        size_t off = bin.size();
        fill();
        views.push_back(std::format(R"({{"buffer":0,"byteOffset":{},"byteLength":{},"target":{}}})", off, bin.size() - off, target));
        accessors.push_back(std::format(R"({{"bufferView":{},"componentType":{},"count":{},"type":"{}"{}}})",
                                        views.size() - 1, componentType, count, type, extra));
        return accessors.size() - 1;
    };
    auto positions = [&](auto const& verts, auto getPos) {
        float lo[3] = {std::numeric_limits<float>::max(), std::numeric_limits<float>::max(), std::numeric_limits<float>::max()};
        float hi[3] = {-lo[0], -lo[1], -lo[2]};
        for (auto& v : verts) {
            Vec3 p = getPos(v);
            float c[3] = {finite(p.x), finite(p.y), -finite(p.z)};
            for (int k = 0; k < 3; ++k) { lo[k] = std::min(lo[k], c[k]); hi[k] = std::max(hi[k], c[k]); }
        }
        std::string mm = std::format(R"(,"min":[{},{},{}],"max":[{},{},{}])", lo[0], lo[1], lo[2], hi[0], hi[1], hi[2]);
        return addAccessor(verts.size(), "VEC3", 5126, 34962, [&] {
            for (auto& v : verts) { Vec3 p = getPos(v); putF(p.x); putF(p.y); putF(-p.z); }
        }, mm);
    };

    std::vector<std::string> prims;
    if (const SmLod* lod = pickLod(mesh, opt.lod)) {
        for (auto& m : lod->materials) {
            auto tris = m.triangles();
            if (m.vertices.empty() || tris.empty()) continue;
            materials.push_back(std::format(R"({{"name":{},"pbrMetallicRoughness":{{"metallicFactor":0}}}})", jsonString(m.name)));
            size_t pos = positions(m.vertices, [](const SmVertex& v) { return v.position; });
            size_t nrm = addAccessor(m.vertices.size(), "VEC3", 5126, 34962, [&] {
                for (auto& v : m.vertices) { putF(v.normal.x); putF(v.normal.y); putF(-v.normal.z); }
            });
            size_t uv0 = addAccessor(m.vertices.size(), "VEC2", 5126, 34962, [&] {
                for (auto& v : m.vertices) { putF(v.uv0[0]); putF(v.uv0[1]); }
            });
            std::string attrs = std::format(R"("POSITION":{},"NORMAL":{},"TEXCOORD_0":{})", pos, nrm, uv0);
            if (m.hasUv1()) {
                size_t uv1 = addAccessor(m.vertices.size(), "VEC2", 5126, 34962, [&] {
                    for (auto& v : m.vertices) { putF(v.uv1[0]); putF(v.uv1[1]); }
                });
                attrs += std::format(R"(,"TEXCOORD_1":{})", uv1);
            }
            size_t idx = addAccessor(tris.size() * 3, "SCALAR", 5123, 34963, [&] {
                for (auto& t : tris) { putU16(t[0]); putU16(t[2]); putU16(t[1]); }
            });
            prims.push_back(std::format(R"({{"attributes":{{{}}},"indices":{},"material":{}}})", attrs, idx, materials.size() - 1));
        }
    }
    auto join = [](const std::vector<std::string>& v) {
        std::string o;
        for (size_t i = 0; i < v.size(); ++i) o += (i ? "," : "") + v[i];
        return o;
    };
    if (!prims.empty()) {
        meshes.push_back(std::format(R"({{"name":"render","primitives":[{}]}})", join(prims)));
        nodes.push_back(std::format(R"({{"name":"render","mesh":{}}})", meshes.size() - 1));
    }
    if (opt.collision) {
        for (size_t i = 0; i < mesh.collision.size(); ++i) {
            auto& c = mesh.collision[i];
            if (c.vertices.empty() || c.faces.empty()) continue;
            size_t pos = positions(c.vertices, [](const SmCollision::Vertex& v) { return v.position; });
            size_t idx = addAccessor(c.faces.size() * 3, "SCALAR", 5123, 34963, [&] {
                for (auto& f : c.faces) { putU16(f.v[0]); putU16(f.v[2]); putU16(f.v[1]); }
            });
            meshes.push_back(std::format(R"({{"name":"collision{}","primitives":[{{"attributes":{{"POSITION":{}}},"indices":{}}}]}})", i, pos, idx));
            nodes.push_back(std::format(R"({{"name":"collision{}","mesh":{}}})", i, meshes.size() - 1));
        }
    }
    align4();

    std::vector<std::string> nodeIds;
    for (size_t i = 0; i < nodes.size(); ++i) nodeIds.push_back(std::to_string(i));
    std::string json = std::format(R"({{"asset":{{"version":"2.0","generator":"respawn-mesh"}},"scene":0,"scenes":[{{"nodes":[{}]}}],"nodes":[{}])",
                                   join(nodeIds), join(nodes));
    if (!meshes.empty()) json += std::format(R"(,"meshes":[{}])", join(meshes));
    if (!materials.empty()) json += std::format(R"(,"materials":[{}])", join(materials));
    if (!accessors.empty()) json += std::format(R"(,"accessors":[{}],"bufferViews":[{}])", join(accessors), join(views));
    if (!bin.empty()) json += std::format(R"(,"buffers":[{{"byteLength":{}}}])", bin.size());
    json += "}";
    while (json.size() % 4) json += ' ';

    Bytes out;
    auto put32 = [&](std::uint32_t v) { for (int i = 0; i < 4; ++i) out.push_back(std::uint8_t(v >> (8 * i))); };
    size_t total = 12 + 8 + json.size() + (bin.empty() ? 0 : 8 + bin.size());
    put32(0x46546C67);  // "glTF"
    put32(2);
    put32(std::uint32_t(total));
    put32(std::uint32_t(json.size()));
    put32(0x4E4F534A);  // "JSON"
    out.insert(out.end(), json.begin(), json.end());
    if (!bin.empty()) {
        put32(std::uint32_t(bin.size()));
        put32(0x004E4942);  // "BIN\0"
        out.insert(out.end(), bin.begin(), bin.end());
    }
    return out;
}

} // namespace respawn::model
