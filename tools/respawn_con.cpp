// respawn-con: run Refractor .con scripts against real game data and report
// what the engine understood. Primary compatibility-tracking tool.
#include "core/Log.h"
#include "core/Path.h"
#include "script/ConInterpreter.h"
#include "script/ObjectTemplate.h"

#include <algorithm>
#include <cstdio>
#include <cstring>
#include <filesystem>
#include <memory>
#include <string>
#include <vector>

using namespace respawn;
namespace fs = std::filesystem;

static void usage() {
    std::puts(
        "usage: respawn-con [options] [script.con] [args...]\n"
        "  --mount <archive>   mount a .rfa/.zip archive at the VFS root (repeatable)\n"
        "  --scan <dir>        run every .con file under a VFS directory (e.g. objects),\n"
        "                      the way BF1942 loads its object folders\n"
        "  --root <dir>        game/mod directory (mounted at VFS root, default '.')\n"
        "  --archives <file>   run an archive list (e.g. ServerArchives.con) first;\n"
        "                      fileManager.mountArchive paths resolve against --root\n"
        "  --dump <template>   print a template's properties\n"
        "  --verbose           debug logging");
}

int main(int argc, char** argv) {
    fs::path root = ".";
    std::string archives, dump, script, scan;
    std::vector<std::string> mounts;
    script::Args args;
    for (int i = 1; i < argc; ++i) {
        std::string a = argv[i];
        auto next = [&]() -> std::string { if (i + 1 >= argc) { usage(); std::exit(2); } return argv[++i]; };
        if (a == "--root") root = next();
        else if (a == "--archives") archives = next();
        else if (a == "--dump") dump = next();
        else if (a == "--mount") mounts.push_back(next());
        else if (a == "--scan") scan = next();
        else if (a == "--verbose") log::setLevel(log::Level::Debug);
        else if (a == "-h" || a == "--help") { usage(); return 0; }
        else if (script.empty()) script = a;
        else args.push_back(a);
    }
    if (script.empty() && scan.empty()) { usage(); return 2; }

    Vfs vfs;
    script::ConInterpreter con(vfs);
    std::vector<std::unique_ptr<script::TemplateRegistry>> registries;
    for (const char* ns : {"ObjectTemplate", "GeometryTemplate", "WeaponTemplate", "AiTemplate",
                           "AiTemplatePlugin", "LodSelectorTemplate", "KitTemplate"}) {
        registries.push_back(std::make_unique<script::TemplateRegistry>(ns));
        registries.back()->bind(con);
    }
    script::TemplateRegistry& templates = *registries.front();

    con.registerCommand("filemanager.mountarchive", [&](const script::Args& a, const script::CallSite& s) {
        if (a.empty()) return;
        fs::path archive = root / a[0];
        if (!vfs.mountArchive(archive, a.size() > 1 ? a[1] : "")) log::warn("{}:{}: mount failed", s.file, s.line);
    });

    // Archive lists are read from disk directly; they bootstrap the VFS.
    if (!archives.empty()) {
        Vfs bootstrap;
        bootstrap.mountDirectory(fs::path(archives).parent_path().empty() ? fs::path(".") : fs::path(archives).parent_path());
        script::ConInterpreter boot(bootstrap);
        boot.registerCommand("filemanager.mountarchive", [&](const script::Args& a, const script::CallSite&) {
            if (!a.empty()) vfs.mountArchive(root / a[0], a.size() > 1 ? a[1] : "");
        });
        boot.runFile(fs::path(archives).filename().string());
    }
    for (auto& m : mounts) vfs.mountArchive(m, "");
    vfs.mountDirectory(root);
    log::info("vfs: {} mount(s)", vfs.mountCount());

    if (!scan.empty()) {
        std::string prefix = path::normalize(scan) + "/";
        int n = 0;
        for (auto& f : vfs.list())
            if (f.starts_with(prefix) && f.ends_with(".con")) { con.runFile(f); ++n; }
        log::info("scan: ran {} script(s) under {}", n, scan);
    }
    if (!script.empty() && !con.runFile(script, args)) return 1;

    for (auto& reg : registries) {
        if (reg->all().empty()) continue;
        std::map<std::string, int> byType;
        for (auto& [_, t] : reg->all()) ++byType[t->type];
        std::printf("\n%s: %zu templates\n", reg->name().c_str(), reg->all().size());
        for (auto& [type, n] : byType) std::printf("  %-32s %d\n", type.c_str(), n);
    }

    std::vector<std::pair<std::string, int>> unhandled(con.unhandledCommands().begin(), con.unhandledCommands().end());
    std::sort(unhandled.begin(), unhandled.end(), [](auto& x, auto& y) { return x.second > y.second; });
    std::printf("\n%zu unhandled command kinds, %d script errors\n", unhandled.size(), con.errorCount());
    for (size_t i = 0; i < std::min<size_t>(unhandled.size(), 20); ++i)
        std::printf("  %-40s %d\n", unhandled[i].first.c_str(), unhandled[i].second);

    if (!dump.empty()) {
        auto* t = templates.get(dump);
        if (!t) { std::printf("\nno template '%s'\n", dump.c_str()); return 1; }
        std::printf("\n%s (%s)\n", t->name.c_str(), t->type.c_str());
        for (auto& p : t->properties) {
            std::printf("  %s", p.name.c_str());
            for (auto& v : p.args) std::printf(" %s", v.c_str());
            std::printf("\n");
        }
    }
    return 0;
}
