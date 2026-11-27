#pragma once
#include "script/ConInterpreter.h"

#include <map>
#include <memory>
#include <string>
#include <vector>

namespace respawn::script {

struct Property {
    std::string name;  // lower-cased method name, e.g. "geometry", "addtemplate"
    Args args;
};

// A Refractor ObjectTemplate: the data definition every in-game object
// (vehicles, weapons, bundles, effects...) is instanced from.
struct ObjectTemplate {
    std::string type;   // e.g. PlayerControlObject, GenericFireArm, Bundle
    std::string name;   // unique, case-insensitive
    std::vector<Property> properties;  // in declaration order; repeats preserved
    std::vector<std::string> children; // from addTemplate (lower-cased names)

    const Property* find(std::string_view prop) const;  // last occurrence wins
};

// Registry implementing a Refractor template namespace such as
// `ObjectTemplate.*`, `GeometryTemplate.*`, `WeaponTemplate.*`,
// `AiTemplate.*` or `LodSelectorTemplate.*`. All share the
// create / activeSafe / active / <property> pattern.
class TemplateRegistry {
public:
    explicit TemplateRegistry(std::string ns = "ObjectTemplate") : ns_(std::move(ns)) {}
    void bind(ConInterpreter& con);
    const std::string& name() const { return ns_; }

    ObjectTemplate* get(std::string_view name);
    const std::map<std::string, std::unique_ptr<ObjectTemplate>>& all() const { return templates_; }
    ObjectTemplate* active() { return active_; }

private:
    void handle(const Args& args, const CallSite& site);
    std::string ns_;
    std::map<std::string, std::unique_ptr<ObjectTemplate>> templates_;
    ObjectTemplate* active_ = nullptr;
};

using ObjectTemplateRegistry = TemplateRegistry;

} // namespace respawn::script
