#include "core/Path.h"
#include <cctype>
#include <vector>

namespace respawn::path {

std::string toLower(std::string_view s) {
    std::string out(s);
    for (auto& c : out) c = static_cast<char>(std::tolower(static_cast<unsigned char>(c)));
    return out;
}

bool iequals(std::string_view a, std::string_view b) {
    if (a.size() != b.size()) return false;
    for (size_t i = 0; i < a.size(); ++i)
        if (std::tolower(static_cast<unsigned char>(a[i])) != std::tolower(static_cast<unsigned char>(b[i])))
            return false;
    return true;
}

std::string normalize(std::string_view p) {
    std::vector<std::string> parts;
    std::string cur;
    auto flush = [&] {
        if (cur.empty() || cur == ".") { cur.clear(); return; }
        if (cur == "..") { if (!parts.empty()) parts.pop_back(); }
        else parts.push_back(cur);
        cur.clear();
    };
    for (char c : p) {
        if (c == '/' || c == '\\') flush();
        else cur += static_cast<char>(std::tolower(static_cast<unsigned char>(c)));
    }
    flush();
    std::string out;
    for (size_t i = 0; i < parts.size(); ++i) { if (i) out += '/'; out += parts[i]; }
    return out;
}

std::string parent(std::string_view n) {
    auto pos = n.rfind('/');
    return pos == std::string_view::npos ? std::string{} : std::string(n.substr(0, pos));
}

std::string join(std::string_view base, std::string_view rel) {
    if (base.empty()) return normalize(rel);
    return normalize(std::string(base) + "/" + std::string(rel));
}

} // namespace respawn::path
