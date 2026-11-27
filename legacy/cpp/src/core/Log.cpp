#include "core/Log.h"
#include <cstdio>

namespace respawn::log {

static Level g_level = Level::Info;

void setLevel(Level level) { g_level = level; }

void write(Level level, std::string_view message) {
    if (level < g_level) return;
    static constexpr const char* tags[] = {"debug", "info", "warn", "error"};
    std::fprintf(level >= Level::Warn ? stderr : stdout, "[%s] %.*s\n",
                 tags[static_cast<int>(level)], static_cast<int>(message.size()), message.data());
}

} // namespace respawn::log
