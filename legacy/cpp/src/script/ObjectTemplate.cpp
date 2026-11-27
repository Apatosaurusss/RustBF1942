#include "script/ObjectTemplate.h"
#include "core/Log.h"
#include "core/Path.h"

namespace respawn::script {

const Property* ObjectTemplate::find(std::string_view prop) const {
    std::string key = path::toLower(prop);
    for (auto it = properties.rbegin(); it != properties.rend(); ++it)
        if (it->name == key) return &*it;
    return nullptr;
}

void TemplateRegistry::bind(ConInterpreter& con) {
    con.registerCommand(ns_ + ".*", [this](const Args& a, const CallSite& s) { handle(a, s); });
}

ObjectTemplate* TemplateRegistry::get(std::string_view name) {
    auto it = templates_.find(path::toLower(name));
    return it == templates_.end() ? nullptr : it->second.get();
}

void TemplateRegistry::handle(const Args& a, const CallSite& s) {
    const std::string& method = a[0];  // already lower-cased by the interpreter

    if (method == "create" || method == "activesafe") {
        // Most namespaces use `create <type> <name>`; AiTemplate uses `create <name>`.
        if (a.size() < 2) { log::warn("{}:{}: {}.{} needs a name", s.file, s.line, ns_, method); return; }
        const std::string& type = a.size() >= 3 ? a[1] : std::string{};
        const std::string& name = a.size() >= 3 ? a[2] : a[1];
        std::string key = path::toLower(name);
        auto& slot = templates_[key];
        if (!slot || method == "create") {
            if (slot && method == "create") log::debug("{}:{}: redefining template {}", s.file, s.line, name);
            slot = std::make_unique<ObjectTemplate>();
            slot->type = type;
            slot->name = name;
        }
        active_ = slot.get();
        return;
    }
    if (method == "active") {
        if (a.size() < 2) return;
        active_ = get(a[1]);
        if (!active_) log::warn("{}:{}: {}.active unknown template {}", s.file, s.line, ns_, a[1]);
        return;
    }
    if (!active_) {
        log::warn("{}:{}: {}.{} with no active template", s.file, s.line, ns_, method);
        return;
    }
    if (method == "addtemplate" && a.size() >= 2) active_->children.push_back(path::toLower(a[1]));
    active_->properties.push_back({method, Args(a.begin() + 1, a.end())});
}

} // namespace respawn::script
