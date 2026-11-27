// respawn-archive: list, verify or extract .rfa (BF1942/BFV) and .zip (BF2) archives.
#include "core/Log.h"
#include "core/RfaArchive.h"
#include "core/ZipArchive.h"

#include <cstdio>
#include <filesystem>
#include <fstream>
#include <string>

using namespace respawn;
namespace fs = std::filesystem;

int main(int argc, char** argv) {
    if (argc < 3) {
        std::puts("usage: respawn-archive <list|verify|extract> <archive> [outdir]");
        return 2;
    }
    std::string cmd = argv[1];
    fs::path file = argv[2];
    std::unique_ptr<IMount> a;
    if (file.extension() == ".zip") a = ZipArchive::open(file);
    else a = RfaArchive::open(file);
    if (!a) { std::fprintf(stderr, "cannot open %s\n", file.string().c_str()); return 1; }

    auto files = a->list();
    if (cmd == "list") {
        for (auto& f : files) std::puts(f.c_str());
        return 0;
    }
    int bad = 0;
    size_t total = 0;
    for (auto& f : files) {
        auto data = a->read(f);
        if (!data) { ++bad; std::fprintf(stderr, "FAIL %s\n", f.c_str()); continue; }
        total += data->size();
        if (cmd == "extract") {
            fs::path out = fs::path(argc > 3 ? argv[3] : ".") / f;
            fs::create_directories(out.parent_path());
            std::ofstream(out, std::ios::binary).write(reinterpret_cast<const char*>(data->data()), static_cast<std::streamsize>(data->size()));
        }
    }
    std::printf("%zu files, %zu bytes, %d failed\n", files.size(), total, bad);
    return bad ? 1 : 0;
}
