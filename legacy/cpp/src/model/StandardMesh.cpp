#include "model/StandardMesh.h"

#include <bit>
#include <cstring>
#include <format>

namespace respawn::model {

namespace {

constexpr std::uint32_t kCollisionMagic = 0xEB97C2FAu;

// Bounds-checked little-endian reader. After the first failed read every
// further read fails too, so callers can check once per logical step.
class Reader {
public:
    Reader(const std::uint8_t* data, size_t size) : d_(data), n_(size) {}
    explicit Reader(const Bytes& b) : Reader(b.data(), b.size()) {}

    bool ok() const { return ok_; }
    size_t pos() const { return p_; }
    size_t remaining() const { return ok_ ? n_ - p_ : 0; }
    const std::string& error() const { return err_; }

    bool fail(std::string what) {
        if (ok_) { ok_ = false; err_ = std::format("{} at offset {}", what, p_); }
        return false;
    }
    bool need(std::uint64_t bytes, const char* what) {
        if (!ok_) return false;
        if (bytes > n_ - p_) return fail(std::format("truncated {} (need {} bytes, {} left)", what, bytes, n_ - p_));
        return true;
    }
    std::uint8_t u8() {
        if (!need(1, "u8")) return 0;
        return d_[p_++];
    }
    std::uint16_t u16() {
        if (!need(2, "u16")) return 0;
        std::uint16_t v = std::uint16_t(d_[p_] | (d_[p_ + 1] << 8));
        p_ += 2;
        return v;
    }
    std::uint32_t u32() {
        if (!need(4, "u32")) return 0;
        std::uint32_t v = std::uint32_t(d_[p_]) | (std::uint32_t(d_[p_ + 1]) << 8) |
                          (std::uint32_t(d_[p_ + 2]) << 16) | (std::uint32_t(d_[p_ + 3]) << 24);
        p_ += 4;
        return v;
    }
    float f32() { return std::bit_cast<float>(u32()); }
    Vec3 vec3() { Vec3 v; v.x = f32(); v.y = f32(); v.z = f32(); return v; }
    std::string str(const char* what) {
        std::uint32_t len = u32();
        if (!need(len, what)) return {};
        std::string s(reinterpret_cast<const char*>(d_ + p_), len);
        p_ += len;
        return s;
    }
    Bytes bytes(std::uint64_t len, const char* what) {
        if (!need(len, what)) return {};
        Bytes b(d_ + p_, d_ + p_ + len);
        p_ += size_t(len);
        return b;
    }
    void skip(size_t len) { if (need(len, "data")) p_ += len; }

private:
    const std::uint8_t* d_;
    size_t n_, p_ = 0;
    bool ok_ = true;
    std::string err_;
};

class Writer {
public:
    Bytes out;
    void u8(std::uint8_t v) { out.push_back(v); }
    void u16(std::uint16_t v) { out.push_back(std::uint8_t(v)); out.push_back(std::uint8_t(v >> 8)); }
    void u32(std::uint32_t v) { for (int i = 0; i < 4; ++i) out.push_back(std::uint8_t(v >> (8 * i))); }
    void f32(float v) { u32(std::bit_cast<std::uint32_t>(v)); }
    void vec3(const Vec3& v) { f32(v.x); f32(v.y); f32(v.z); }
    void str(const std::string& s) { u32(std::uint32_t(s.size())); out.insert(out.end(), s.begin(), s.end()); }
    void bytes(const Bytes& b) { out.insert(out.end(), b.begin(), b.end()); }
};

// Decode the documented part of a collision block. The block is kept whole in
// `raw`; a block that does not match the known layout is kept raw only.
SmCollision decodeCollision(Bytes block) {
    SmCollision c;
    Reader r(block);
    if (r.u32() == kCollisionMagic) {
        c.version = r.u32();
        std::uint32_t nv = r.u32();
        if (r.need(std::uint64_t(nv) * 16, "collision vertices")) {
            c.vertices.resize(nv);
            for (auto& v : c.vertices) { v.position = r.vec3(); v.material = r.u16(); r.u16(); }
        }
        std::uint32_t nf = r.u32();
        if (r.need(std::uint64_t(nf) * 8, "collision faces")) {
            c.faces.resize(nf);
            for (auto& f : c.faces) {
                for (auto& i : f.v) i = r.u16();
                f.material = r.u16();
            }
        }
        bool valid = r.ok();
        for (auto& f : c.faces)
            for (auto i : f.v) if (i >= c.vertices.size()) valid = false;
        if (!valid) { c.vertices.clear(); c.faces.clear(); }
    }
    c.raw = std::move(block);
    return c;
}

bool readLod(Reader& r, SmLod& lod) {
    std::uint32_t count = r.u32();
    // Each header is at least 40 bytes; reject absurd counts before allocating.
    if (!r.need(std::uint64_t(count) * 40, "material headers")) return false;
    lod.materials.resize(count);
    struct Counts { std::uint32_t stride, vertices, indices; };
    std::vector<Counts> counts(count);
    for (std::uint32_t m = 0; m < count; ++m) {
        auto& mat = lod.materials[m];
        mat.name = r.str("material name");
        for (int i = 0; i < 3; ++i)
            if (r.u32() != 0 && r.ok()) return r.fail("unexpected non-zero material field");
        std::uint32_t prim = r.u32();
        if (r.ok() && prim != 4 && prim != 5) return r.fail(std::format("unsupported primitive type {}", prim));
        mat.primitive = SmPrimitive(prim);
        mat.format = r.u32();
        counts[m].stride = r.u32();
        counts[m].vertices = r.u32();
        counts[m].indices = r.u32();
        mat.flags = r.u32();
        if (!r.ok()) return false;
        if (mat.format != 0x411 && mat.format != 0x2411)
            return r.fail(std::format("unknown vertex format 0x{:x}", mat.format));
        if (counts[m].stride != mat.stride())
            return r.fail(std::format("stride {} does not match format 0x{:x}", counts[m].stride, mat.format));
        if (mat.primitive == SmPrimitive::TriangleList && counts[m].indices % 3 != 0)
            return r.fail("triangle list index count is not a multiple of 3");
    }
    for (std::uint32_t m = 0; m < count; ++m) {
        auto& mat = lod.materials[m];
        const auto& c = counts[m];
        if (!r.need(std::uint64_t(c.vertices) * c.stride + std::uint64_t(c.indices) * 2, "vertex/index data")) return false;
        mat.vertices.resize(c.vertices);
        for (auto& v : mat.vertices) {
            v.position = r.vec3();
            v.normal = r.vec3();
            v.uv0 = {r.f32(), r.f32()};
            if (mat.hasUv1()) v.uv1 = {r.f32(), r.f32()};
        }
        mat.indices.resize(c.indices);
        for (auto& i : mat.indices) {
            i = r.u16();
            if (i >= c.vertices) return r.fail(std::format("index {} out of range ({} vertices)", i, c.vertices));
        }
    }
    return r.ok();
}

bool readMeshSet(Reader& r, std::vector<SmLod>& lods) {
    std::uint32_t count = r.u32();
    if (!r.need(std::uint64_t(count) * 4, "LOD list")) return false;
    lods.resize(count);
    for (auto& lod : lods)
        if (!readLod(r, lod)) return false;
    return true;
}

void writeMeshSet(Writer& w, const std::vector<SmLod>& lods) {
    w.u32(std::uint32_t(lods.size()));
    for (auto& lod : lods) {
        w.u32(std::uint32_t(lod.materials.size()));
        for (auto& m : lod.materials) {
            w.str(m.name);
            w.u32(0); w.u32(0); w.u32(0);
            w.u32(std::uint32_t(m.primitive));
            w.u32(m.format);
            w.u32(m.stride());
            w.u32(std::uint32_t(m.vertices.size()));
            w.u32(std::uint32_t(m.indices.size()));
            w.u32(m.flags);
        }
        for (auto& m : lod.materials) {
            for (auto& v : m.vertices) {
                w.vec3(v.position);
                w.vec3(v.normal);
                w.f32(v.uv0[0]); w.f32(v.uv0[1]);
                if (m.hasUv1()) { w.f32(v.uv1[0]); w.f32(v.uv1[1]); }
            }
            for (auto i : m.indices) w.u16(i);
        }
    }
}

// Collision block from decoded data, for meshes built in code (no raw bytes).
Bytes encodeCollision(const SmCollision& c) {
    Writer w;
    w.u32(kCollisionMagic);
    w.u32(c.version ? c.version : 5);
    w.u32(std::uint32_t(c.vertices.size()));
    for (auto& v : c.vertices) { w.vec3(v.position); w.u16(v.material); w.u16(0); }
    w.u32(std::uint32_t(c.faces.size()));
    for (auto& f : c.faces) { for (auto i : f.v) w.u16(i); w.u16(f.material); }
    return w.out;
}

} // namespace

std::optional<StandardMesh> StandardMesh::parse(const Bytes& data, std::string* error) {
    Reader r(data);
    StandardMesh m;
    auto failed = [&]() -> std::optional<StandardMesh> {
        if (error) *error = r.ok() ? "invalid mesh" : r.error();
        return std::nullopt;
    };

    m.version = r.u32();
    if (r.ok() && m.version != 9 && m.version != 10) { r.fail(std::format("unsupported version {}", m.version)); return failed(); }
    if (r.u32() != 0 && r.ok()) { r.fail("unexpected non-zero header field"); return failed(); }
    m.boundsMin = r.vec3();
    m.boundsMax = r.vec3();
    if (m.version >= 10) m.unknownV10 = r.u8();

    std::uint32_t ncol = r.u32();
    if (!r.need(std::uint64_t(ncol) * 4, "collision list")) return failed();
    for (std::uint32_t i = 0; i < ncol && r.ok(); ++i) {
        std::uint32_t size = r.u32();
        Bytes block = r.bytes(size, "collision block");
        if (r.ok()) m.collision.push_back(decodeCollision(std::move(block)));
    }
    if (!r.ok() || !readMeshSet(r, m.lods)) return failed();

    std::uint32_t nextra = r.u32();
    if (!r.need(std::uint64_t(nextra) * 4, "extra mesh sets")) return failed();
    m.extraMeshSets.resize(nextra);
    for (auto& set : m.extraMeshSets)
        if (!readMeshSet(r, set)) return failed();

    std::uint32_t tsize = r.u32();
    m.trailer = r.bytes(tsize, "trailer");
    if (!r.ok()) return failed();
    if (r.remaining() != 0) { r.fail(std::format("{} unexpected trailing bytes", r.remaining())); return failed(); }
    return m;
}

std::optional<StandardMesh> StandardMesh::load(const Vfs& vfs, std::string_view path, std::string* error) {
    auto data = vfs.read(path);
    if (!data) {
        if (error) *error = "file not found";
        return std::nullopt;
    }
    return parse(*data, error);
}

Bytes StandardMesh::serialize() const {
    Writer w;
    w.u32(version);
    w.u32(0);
    w.vec3(boundsMin);
    w.vec3(boundsMax);
    if (version >= 10) w.u8(unknownV10);
    w.u32(std::uint32_t(collision.size()));
    for (auto& c : collision) {
        Bytes block = c.raw.empty() ? encodeCollision(c) : c.raw;
        w.u32(std::uint32_t(block.size()));
        w.bytes(block);
    }
    writeMeshSet(w, lods);
    w.u32(std::uint32_t(extraMeshSets.size()));
    for (auto& set : extraMeshSets) writeMeshSet(w, set);
    w.u32(std::uint32_t(trailer.size()));
    w.bytes(trailer);
    return w.out;
}

std::vector<std::array<std::uint16_t, 3>> SmMaterial::triangles() const {
    std::vector<std::array<std::uint16_t, 3>> out;
    if (primitive == SmPrimitive::TriangleList) {
        out.reserve(indices.size() / 3);
        for (size_t t = 0; t + 2 < indices.size(); t += 3) out.push_back({indices[t], indices[t + 1], indices[t + 2]});
        return out;
    }
    for (size_t k = 0; k + 2 < indices.size(); ++k) {
        std::uint16_t a = indices[k], b = indices[k + 1], c = indices[k + 2];
        if (a == b || b == c || a == c) continue;
        if (k & 1) std::swap(a, b);
        out.push_back({a, b, c});
    }
    return out;
}

size_t StandardMesh::usedLodCount() const {
    size_t n = 0;
    for (auto& l : lods) if (!l.empty()) ++n;
    return n;
}

} // namespace respawn::model
