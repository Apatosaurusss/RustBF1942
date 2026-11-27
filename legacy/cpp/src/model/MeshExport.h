#pragma once
#include "model/StandardMesh.h"

#include <string>

namespace respawn::model {

struct ExportOptions {
    size_t lod = 0;            // which render LOD to export
    bool collision = false;    // also export the collision meshes
};

// Both exporters convert to a right-handed system: z is negated and the
// winding is reversed (see docs/formats/sm.md). Material names are kept;
// textures are not referenced yet (they come from the .rs files).

// Wavefront OBJ (one group per material, `usemtl <name>`; v flipped to 1 - v).
std::string toObj(const StandardMesh& mesh, const ExportOptions& opt = {});

// Binary glTF 2.0 (.glb): one mesh with a primitive per material, plus a
// separate node per collision mesh when requested.
Bytes toGlb(const StandardMesh& mesh, const ExportOptions& opt = {});

} // namespace respawn::model
