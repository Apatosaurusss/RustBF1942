// Minimal self-contained test runner (no external dependencies).
#include "core/Lzo.h"
#include "core/Path.h"
#include "core/RfaArchive.h"
#include "core/Vfs.h"
#include "script/ConInterpreter.h"
#include "script/ObjectTemplate.h"
#include "image/Image.h"
#include "world/World.h"

#include <cstdio>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <functional>
#include <string>
#include <vector>

using namespace respawn;
namespace fs = std::filesystem;

static int g_failures = 0;
#define CHECK(cond) do { if (!(cond)) { std::fprintf(stderr, "  FAIL %s:%d: %s\n", __FILE__, __LINE__, #cond); ++g_failures; } } while (0)

struct Test { const char* name; std::function<void()> fn; };
static std::vector<Test>& tests() { static std::vector<Test> t; return t; }
#define TEST(n) static void n(); static bool n##_reg = (tests().push_back({#n, n}), true); static void n()

// A tiny in-memory mount for script tests.
class MemoryMount final : public IMount {
public:
    std::map<std::string, std::string> files;
    bool exists(const std::string& p) const override { return files.contains(p); }
    std::optional<Bytes> read(const std::string& p) const override {
        auto it = files.find(p);
        if (it == files.end()) return std::nullopt;
        return Bytes(it->second.begin(), it->second.end());
    }
    std::vector<std::string> list() const override { std::vector<std::string> o; for (auto& [k, _] : files) o.push_back(k); return o; }
    std::string describe() const override { return "memory"; }
};

static void put32(Bytes& b, std::uint32_t v) { for (int i = 0; i < 4; ++i) b.push_back(static_cast<std::uint8_t>(v >> (8 * i))); }

// ---------------------------------------------------------------- path

TEST(path_normalize) {
    CHECK(path::normalize("Objects\\Vehicles\\Land\\Willy\\Objects.con") == "objects/vehicles/land/willy/objects.con");
    CHECK(path::normalize("a/b/../c/./d//e") == "a/c/d/e");
    CHECK(path::join("objects/soldiers/ussoldier", "../Common/CommonSoldierData.inc") == "objects/soldiers/common/commonsoldierdata.inc");
}

// ---------------------------------------------------------------- lzo

TEST(lzo_literals_only) {
    // 0x11+5 => 5 literals, then end marker 0x11 0x00 0x00.
    const std::uint8_t in[] = {17 + 5, 'h', 'e', 'l', 'l', 'o', 0x11, 0x00, 0x00};
    std::uint8_t out[5];
    CHECK(lzo::decompress1x(in, sizeof in, out, sizeof out) == 5);
    CHECK(std::string(reinterpret_cast<char*>(out), 5) == "hello");
}

TEST(lzo_m2_match) {
    // "abcd" literals then an M2 match: len 3, distance 4 => "abcdabc".
    // M2 byte: ((len-1)<<5) | ((dist-1)&7)<<2, next byte (dist-1)>>3.
    const std::uint8_t in[] = {17 + 4, 'a', 'b', 'c', 'd', (2 << 5) | (3 << 2), 0, 0x11, 0, 0};
    std::uint8_t out[7];
    CHECK(lzo::decompress1x(in, sizeof in, out, sizeof out) == 7);
    CHECK(std::string(reinterpret_cast<char*>(out), 7) == "abcdabc");
}

TEST(lzo_rejects_bad_input) {
    std::uint8_t out[16];
    const std::uint8_t truncated[] = {17 + 5, 'h', 'e'};
    CHECK(lzo::decompress1x(truncated, sizeof truncated, out, sizeof out) == -1);
    const std::uint8_t badDistance[] = {17 + 1, 'a', (2 << 5) | (7 << 2), 0xff, 0x11, 0, 0};
    CHECK(lzo::decompress1x(badDistance, sizeof badDistance, out, sizeof out) == -1);
    const std::uint8_t tooBig[] = {17 + 5, 'h', 'e', 'l', 'l', 'o', 0x11, 0, 0};
    CHECK(lzo::decompress1x(tooBig, sizeof tooBig, out, 3) == -1);
}

// ---------------------------------------------------------------- rfa

TEST(rfa_synthetic_roundtrip) {
    // Build an archive with one compressed file "Objects/Test.con" = "hello".
    Bytes f;
    put32(f, 0);  // directory offset, patched below
    put32(f, 1);  // compressed
    std::uint32_t dataOffset = static_cast<std::uint32_t>(f.size());
    const std::uint8_t lzoData[] = {17 + 5, 'h', 'e', 'l', 'l', 'o', 0x11, 0, 0};
    put32(f, 1);                 // one segment
    put32(f, sizeof lzoData);    // compressed size
    put32(f, 5);                 // uncompressed size
    put32(f, 0);                 // offset after segment table
    f.insert(f.end(), std::begin(lzoData), std::end(lzoData));
    std::uint32_t stored = static_cast<std::uint32_t>(f.size()) - dataOffset;
    std::uint32_t dir = static_cast<std::uint32_t>(f.size());
    for (int i = 0; i < 4; ++i) f[i] = static_cast<std::uint8_t>(dir >> (8 * i));
    put32(f, 1);
    std::string name = "Objects/Test.con";
    put32(f, static_cast<std::uint32_t>(name.size()));
    f.insert(f.end(), name.begin(), name.end());
    put32(f, stored); put32(f, 5); put32(f, dataOffset); put32(f, 0); put32(f, 0); put32(f, 0x028a0220);
    put32(f, 0);  // trailer

    fs::path tmp = fs::temp_directory_path() / "respawn_test.rfa";
    std::ofstream(tmp, std::ios::binary).write(reinterpret_cast<const char*>(f.data()), static_cast<std::streamsize>(f.size()));
    Vfs vfs;
    CHECK(vfs.mountArchive(tmp, ""));
    CHECK(vfs.exists("OBJECTS\\test.CON"));
    auto text = vfs.readText("objects/test.con");
    CHECK(text && *text == "hello");
    fs::remove(tmp);
}

TEST(rfa_retail_objects) {
    // Runs only when a retail archive is present (never committed; see README).
    fs::path p = fs::path(RESPAWN_GAMEDATA) / "objects.rfa";
    if (!fs::exists(p)) { std::printf("  (skipped: %s not present)\n", p.string().c_str()); return; }
    auto a = RfaArchive::open(p);
    CHECK(a != nullptr);
    if (!a) return;
    int bad = 0;
    for (auto& f : a->list()) if (!a->read(f)) ++bad;
    CHECK(bad == 0);
    CHECK(a->exists("objects/vehicles/land/willy/objects.con"));
}

// ---------------------------------------------------------------- script

TEST(tokenize_quotes) {
    auto t = script::tokenize("game.setName \"Wake Island\"  2\t3\r");
    CHECK(t.size() == 4);
    CHECK(t[1] == "Wake Island");
    CHECK(t[3] == "3");
}

TEST(con_conditionals_and_comments) {
    Vfs vfs;
    script::ConInterpreter con(vfs);
    std::vector<std::string> seen;
    con.registerCommand("test.hit", [&](const script::Args& a, const script::CallSite&) { seen.push_back(a.at(0)); });
    con.runString(
        "rem test.hit no\n"
        "beginRem\n test.hit no\nendRem\n"
        "if v_arg1 == Server\n test.hit server\n"
        "elseIf v_arg1 == Client\n test.hit client\n"
        "  if v_arg2 > 10\n   test.hit big\n  else\n   test.hit small\n  endIf\n"
        "else\n test.hit other\nendIf\n"
        "const C_X = 42\n"
        "test.hit C_X\n",
        "<t>", {"client", "12"});
    CHECK((seen == std::vector<std::string>{"client", "big", "42"}));
    CHECK(con.errorCount() == 0);
}

TEST(con_run_include_relative_with_args) {
    Vfs vfs;
    auto mem = std::make_unique<MemoryMount>();
    mem->files["objects/soldiers/us/objects.con"] = "include ../Common/Data.inc us 3\n";
    mem->files["objects/soldiers/common/data.inc"] = "var v_n = v_arg2\ntest.got v_arg1 v_n\n";
    vfs.mount(std::move(mem));
    script::ConInterpreter con(vfs);
    script::Args got;
    con.registerCommand("test.got", [&](const script::Args& a, const script::CallSite&) { got = a; });
    CHECK(con.runFile("Objects/Soldiers/US/Objects.con"));
    CHECK((got == script::Args{"us", "3"}));
    CHECK(con.errorCount() == 0);
}

TEST(template_registry) {
    Vfs vfs;
    script::ConInterpreter con(vfs);
    script::TemplateRegistry objects("ObjectTemplate"), ai("AiTemplate");
    objects.bind(con);
    ai.bind(con);
    con.runString(
        "ObjectTemplate.create Bundle house_m1\n"
        "objectTemplate.geometry house_m1\n"
        "ObjectTemplate.addTemplate door\n"
        "ObjectTemplate.setPosition 1/2/3\n"
        "AiTemplate.create HouseAi\n"
        "AiTemplate.degeneration 0.5\n"
        "ObjectTemplate.activeSafe Bundle HOUSE_M1\n"
        "ObjectTemplate.geometry house_m2\n");
    auto* t = objects.get("house_m1");
    CHECK(t && t->type == "Bundle");
    CHECK(t && t->children.size() == 1 && t->children[0] == "door");
    CHECK(t && t->find("geometry") && t->find("geometry")->args[0] == "house_m2");
    CHECK(ai.get("houseai") && ai.get("houseai")->type.empty());
    CHECK(con.unhandledCommands().empty());
}

// ---------------------------------------------------------------- world

TEST(vec3_parse) {
    auto v = parseVec3("827.51/104.00/-815.91");
    CHECK(v && v->x == 827.51f && v->y == 104.0f && v->z == -815.91f);
    CHECK(parseVec3("1/2") && parseVec3("1/2")->z == 0);
    CHECK(!parseVec3("a/b/c"));
}

TEST(world_object_placement) {
    Vfs vfs;
    script::ConInterpreter con(vfs);
    World world;
    world.bind(con);
    con.runString("Object.create Hangar1_M1\nObject.absolutePosition 1/2/3\nObject.rotation 90/0/0\n"
                  "Object.geometry.scale 2/1/1\nObject.setTeam 2\n");
    CHECK(world.objects().size() == 1);
    auto& o = world.objects()[0];
    CHECK(o.templateName == "hangar1_m1" && o.position.z == 3 && o.rotation.x == 90 && o.scale.x == 2 && o.team == 2);
}

TEST(terrain_heights) {
    // 2x2 heightmap over 8 m: raw value 256 * k => k * yScale metres.
    auto mem = std::make_unique<MemoryMount>();
    std::string raw;
    for (std::uint16_t v : {256, 512, 768, 1024}) { raw += char(v & 255); raw += char(v >> 8); }
    mem->files["levels/x/heightmap.raw"] = raw;
    Vfs vfs;
    vfs.mount(std::move(mem));
    std::map<std::string, script::Args> props{{"file", {"Levels\\X\\Heightmap"}}, {"worldsize", {"8"}}, {"yscale", {"0.5"}}};
    auto t = Terrain::load(vfs, props);
    CHECK(t && t->resolution == 2);
    if (!t) return;
    CHECK(t->sample(0, 0) == 0.5f && t->sample(1, 0) == 1.0f && t->sample(0, 1) == 1.5f);
    CHECK(std::abs(t->heightAt(2, 2) - 1.25f) < 1e-5f);  // bilinear midpoint
}

// ---------------------------------------------------------------- image

TEST(dds_dxt1_block) {
    Bytes d(128, 0);
    auto set32 = [&](size_t o, std::uint32_t v) { for (int i = 0; i < 4; ++i) d[o + i] = std::uint8_t(v >> (8 * i)); };
    d[0] = 'D'; d[1] = 'D'; d[2] = 'S'; d[3] = ' ';
    set32(12, 4); set32(16, 4); set32(80, 0x4);
    d[84] = 'D'; d[85] = 'X'; d[86] = 'T'; d[87] = '1';
    // c0 = pure red (0xF800), c1 = pure blue (0x001F); index row 0 = 0,1,2,3
    const std::uint8_t block[8] = {0x00, 0xF8, 0x1F, 0x00, 0b11100100, 0, 0, 0};
    d.insert(d.end(), block, block + 8);
    auto img = decodeDds(d);
    CHECK(img && img->width == 4);
    if (!img) return;
    CHECK(img->at(0, 0)[0] == 255 && img->at(0, 0)[2] == 0);
    CHECK(img->at(1, 0)[0] == 0 && img->at(1, 0)[2] == 255);
    CHECK(img->at(2, 0)[0] == 170 && img->at(2, 0)[2] == 85);  // 2/3 red + 1/3 blue
    CHECK(img->at(0, 1)[0] == 255);                            // index 0
}

int main() {
    for (auto& t : tests()) {
        int before = g_failures;
        t.fn();
        std::printf("%s %s\n", g_failures == before ? "ok  " : "FAIL", t.name);
    }
    std::printf("%d failure(s)\n", g_failures);
    return g_failures ? EXIT_FAILURE : EXIT_SUCCESS;
}
