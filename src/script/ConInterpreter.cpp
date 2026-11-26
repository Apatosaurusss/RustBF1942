#include "script/ConInterpreter.h"
#include "core/Log.h"
#include "core/Path.h"

#include <charconv>
#include <sstream>

namespace respawn::script {

using path::iequals;
using path::toLower;

Args tokenize(std::string_view line) {
    Args out;
    std::string cur;
    bool inQuote = false, have = false;
    for (char c : line) {
        if (c == '"') { inQuote = !inQuote; have = true; continue; }
        if (!inQuote && (c == ' ' || c == '\t' || c == '\r')) {
            if (have) { out.push_back(cur); cur.clear(); have = false; }
            continue;
        }
        cur += c; have = true;
    }
    if (have) out.push_back(cur);
    return out;
}

ConInterpreter::ConInterpreter(Vfs& vfs) : vfs_(vfs) {}

void ConInterpreter::registerCommand(std::string_view name, Handler h) {
    commands_[toLower(name)] = std::move(h);
}

std::string ConInterpreter::variable(std::string_view name) const {
    auto it = globals_.find(toLower(name));
    return it == globals_.end() ? std::string{} : it->second;
}

bool ConInterpreter::runFile(std::string_view p, const Args& args) {
    auto src = vfs_.readText(p);
    if (!src) { log::warn("con: file not found: {}", p); ++errors_; return false; }
    Scope scope;
    scope.file = path::normalize(p);
    scope.dir = path::parent(scope.file);
    for (size_t i = 0; i < args.size(); ++i) scope.vars["v_arg" + std::to_string(i + 1)] = args[i];
    execute(*src, scope);
    return true;
}

void ConInterpreter::runString(std::string_view source, std::string_view virtualFile, const Args& args) {
    Scope scope;
    scope.file = std::string(virtualFile);
    for (size_t i = 0; i < args.size(); ++i) scope.vars["v_arg" + std::to_string(i + 1)] = args[i];
    execute(source, scope);
}

std::string ConInterpreter::substitute(const std::string& tok, const Scope& scope) const {
    std::string key = toLower(tok);
    if (key.starts_with("v_") || key.starts_with("c_")) {
        if (auto it = scope.vars.find(key); it != scope.vars.end()) return it->second;
        if (auto it = globals_.find(key); it != globals_.end()) return it->second;
        // Refractor: an unset v_argN evaluates to an empty string.
        if (key.starts_with("v_arg")) return {};
    }
    return tok;
}

static bool toNumber(const std::string& s, double& out) {
    if (s.empty()) return false;
    auto r = std::from_chars(s.data(), s.data() + s.size(), out);
    return r.ec == std::errc{} && r.ptr == s.data() + s.size();
}

bool ConInterpreter::evalCondition(const Args& t, size_t start, const Scope& scope) const {
    if (t.size() < start + 1) return false;
    std::string lhs = substitute(t[start], scope);
    if (t.size() < start + 3) return !lhs.empty() && lhs != "0";  // bare truthiness
    const std::string& op = t[start + 1];
    std::string rhs = substitute(t[start + 2], scope);
    double a, b;
    if (toNumber(lhs, a) && toNumber(rhs, b)) {
        if (op == "==") return a == b;
        if (op == "!=") return a != b;
        if (op == "<") return a < b;
        if (op == ">") return a > b;
        if (op == "<=") return a <= b;
        if (op == ">=") return a >= b;
    }
    if (op == "==") return iequals(lhs, rhs);
    if (op == "!=") return !iequals(lhs, rhs);
    log::warn("con: unsupported operator '{}'", op);
    return false;
}

void ConInterpreter::execute(std::string_view source, Scope& scope) {
    if (++depth_ > 64) { log::error("con: recursion limit hit in {}", scope.file); ++errors_; --depth_; return; }

    // Condition stack: each frame tracks whether the current branch runs and
    // whether any branch in the chain has already been taken.
    struct Frame { bool parentActive, active, taken; };
    std::vector<Frame> conds;
    bool inBlockComment = false;
    auto active = [&] { return conds.empty() || (conds.back().parentActive && conds.back().active); };

    std::istringstream in{std::string(source)};
    std::string raw;
    int lineNo = 0;
    while (std::getline(in, raw)) {
        ++lineNo;
        Args t = tokenize(raw);
        if (t.empty()) continue;
        std::string kw = toLower(t[0]);
        CallSite site{scope.file, lineNo};

        if (inBlockComment) { if (kw == "endrem") inBlockComment = false; continue; }
        if (kw == "rem") continue;
        if (kw == "beginrem") { inBlockComment = true; continue; }

        if (kw == "if") {
            bool parent = active();
            bool c = parent && evalCondition(t, 1, scope);
            conds.push_back({parent, c, c});
            continue;
        }
        if (kw == "elseif") {
            if (conds.empty()) { log::warn("{}:{}: elseIf without if", site.file, site.line); ++errors_; continue; }
            auto& f = conds.back();
            bool c = f.parentActive && !f.taken && evalCondition(t, 1, scope);
            f.active = c; f.taken = f.taken || c;
            continue;
        }
        if (kw == "else") {
            if (conds.empty()) { log::warn("{}:{}: else without if", site.file, site.line); ++errors_; continue; }
            auto& f = conds.back();
            f.active = !f.taken; f.taken = true;
            continue;
        }
        if (kw == "endif") {
            if (conds.empty()) { log::warn("{}:{}: endIf without if", site.file, site.line); ++errors_; continue; }
            conds.pop_back();
            continue;
        }
        if (!active()) continue;
        executeLine(t, scope, site);
    }
    if (!conds.empty()) { log::warn("{}: {} unterminated if block(s)", scope.file, conds.size()); ++errors_; }
    --depth_;
}

void ConInterpreter::runNested(const Args& t, Scope& scope, const CallSite& site) {
    if (t.size() < 2) { log::warn("{}:{}: {} needs a file", site.file, site.line, t[0]); ++errors_; return; }
    std::string target = substitute(t[1], scope);
    // Paths are relative to the calling file's directory, falling back to VFS root.
    // BF1942 scripts often omit the extension (`run Init/Terrain`), so ".con" is tried as well.
    std::string resolved;
    for (const std::string& candidate : {path::join(scope.dir, target), path::join(scope.dir, target + ".con"),
                                         path::normalize(target), path::normalize(target + ".con")})
        if (vfs_.exists(candidate)) { resolved = candidate; break; }
    if (resolved.empty()) resolved = path::join(scope.dir, target);
    Args args;
    for (size_t i = 2; i < t.size(); ++i) args.push_back(substitute(t[i], scope));

    auto src = vfs_.readText(resolved);
    if (!src) {
        log::warn("{}:{}: {} target not found: {}", site.file, site.line, t[0], target);
        ++errors_;
        return;
    }
    Scope child;
    child.file = resolved;
    child.dir = path::parent(resolved);
    for (size_t i = 0; i < args.size(); ++i) child.vars["v_arg" + std::to_string(i + 1)] = args[i];
    execute(*src, child);
}

void ConInterpreter::executeLine(const Args& t, Scope& scope, const CallSite& site) {
    std::string kw = toLower(t[0]);

    if (kw == "run" || kw == "include") { runNested(t, scope, site); return; }

    // const C_NAME = value  /  var v_name [= value]
    if (kw == "const" || kw == "var") {
        if (t.size() < 2) { ++errors_; return; }
        std::string name = toLower(t[1]);
        std::string value = (t.size() >= 4 && t[2] == "=") ? substitute(t[3], scope) : std::string{};
        (kw == "const" ? globals_ : scope.vars)[name] = value;
        return;
    }
    // v_name = value  (also captures `v_name = Object.getter` as a literal for now)
    if (t.size() >= 3 && t[1] == "=" && (kw.starts_with("v_") || kw.starts_with("c_"))) {
        std::string value = substitute(t[2], scope);
        if (scope.vars.contains(kw) || !globals_.contains(kw)) scope.vars[kw] = value;
        else globals_[kw] = value;
        return;
    }

    Args args;
    for (size_t i = 1; i < t.size(); ++i) args.push_back(substitute(t[i], scope));

    if (auto it = commands_.find(kw); it != commands_.end()) { it->second(args, site); return; }
    if (auto dot = kw.find('.'); dot != std::string::npos) {
        if (auto it = commands_.find(kw.substr(0, dot) + ".*"); it != commands_.end()) {
            Args withMethod;
            withMethod.push_back(kw.substr(dot + 1));
            withMethod.insert(withMethod.end(), args.begin(), args.end());
            it->second(withMethod, site);
            return;
        }
    }
    ++unhandled_[kw];
    log::debug("{}:{}: unhandled command {}", site.file, site.line, t[0]);
}

} // namespace respawn::script
