#pragma once
#include "core/Vfs.h"

#include <functional>
#include <map>
#include <string>
#include <string_view>
#include <vector>

namespace respawn::script {

using Args = std::vector<std::string>;

struct CallSite {
    std::string file;
    int line = 0;
};

// Interpreter for the Refractor .con / .inc / .tweak script language.
//
// Supported: `rem`, `beginRem`/`endRem`, `if`/`elseIf`/`else`/`endIf`,
// `run` and `include` with arguments (v_arg1..v_argN), `const`, `var`,
// variable assignment and substitution, quoted strings and
// `Object.method arg...` command dispatch (case-insensitive).
class ConInterpreter {
public:
    using Handler = std::function<void(const Args& args, const CallSite& site)>;

    explicit ConInterpreter(Vfs& vfs);

    // Register a handler for "object.method", or "object.*" as a fallback for a namespace.
    void registerCommand(std::string_view name, Handler h);

    bool runFile(std::string_view path, const Args& args = {});
    void runString(std::string_view source, std::string_view virtualFile = "<string>", const Args& args = {});

    // Statistics useful for compatibility tracking.
    const std::map<std::string, int>& unhandledCommands() const { return unhandled_; }
    int errorCount() const { return errors_; }

    std::string variable(std::string_view name) const;

private:
    struct Scope {
        std::string file;
        std::string dir;
        std::map<std::string, std::string> vars;
    };
    void execute(std::string_view source, Scope& scope);
    void executeLine(const Args& tokens, Scope& scope, const CallSite& site);
    std::string substitute(const std::string& token, const Scope& scope) const;
    bool evalCondition(const Args& tokens, size_t start, const Scope& scope) const;
    void runNested(const Args& tokens, Scope& scope, const CallSite& site);

    Vfs& vfs_;
    std::map<std::string, Handler> commands_;
    std::map<std::string, std::string> globals_;  // `const` values and `var` declared at top level
    std::map<std::string, int> unhandled_;
    int errors_ = 0;
    int depth_ = 0;
};

// Split a single script line into tokens, honouring double quotes.
Args tokenize(std::string_view line);

} // namespace respawn::script
