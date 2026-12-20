# Sigra → CINEVORA Spatial bridge (preview)
This adapter reuses the existing validated Spatial recipe and typed geometry buffers; it does not introduce a parallel terrain generator or copy CINEVORA's private implementation. It exports a binary PLY terrain and a JSON manifest of tree positions. A proper right-handed rotation converts Three.js Y-up to Blender Z-up without reversing face winding.

## Reproduce, offline
Build Lina Sigra from the nexus-verum-preview compiler (Rust + clang), then:
```sh
node integrations/cinevora/export-ply.test.mjs
cd compiler
cargo build --offline
target/debug/sigra build ../examples/spatial_recipe.sg -o /tmp/sigra-recipe
/tmp/sigra-recipe > /tmp/sigra-recipe.json
cd ..
# Outputs must not already exist.
node integrations/cinevora/export-ply.mjs /tmp/sigra-recipe.json /tmp/sigra-terrain.ply /tmp/sigra-terrain.json
blender -b --factory-startup --python-exit-code 1 --python integrations/cinevora/blendlink_probe.py -- /absolute/path/to/CINEVORA /tmp/sigra-terrain.ply /tmp/sigra-terrain.json /tmp/sigra-cinevora-evidence.json
```
The final command requires your authorized CINEVORA checkout with BlendLink and its addon. It imports a real Blender mesh and calls the actual authenticated BlendLink hello and scene operations. The probe creates no production scene or network service, requires no paid APIs, and is explicitly headless/factory-startup. For a normal production, import the PLY asset in Blender and connect CINEVORA as usual. The output JSON lists the actual tree anchor points; an approved scene tool can instance production assets there.

## Evidence
Node test: exact binary position/index equality with Spatial; recipe and expanded scene equality; invalid inputs rejected; 512² resolution accepted. Blender 4.3.2 headless: 33² sample imported with 1,089 vertices, 2,048 triangles, 119 tree anchors; authenticated CINEVORA scene read passed.
Second Blender test: 512² sample imported 262,144 vertices and 522,242 triangles; CINEVORA scene read passed.

## Limits / next work
- Export is a full mesh handoff, not incremental Blender editing. Incremental Three.js updates remain in Spatial Delta.
- Tree anchors are metadata, not modeled vegetation; materials, lighting, camera and GPU rendering are unchanged. No performance comparison to Rust or Blender's own procedures is established by this bridge.
- VERUM's scalar proof checker remains experimental and is not a proof of the entire compiler, the PLY writer, or Blender. Do not remove runtime checks.
- The root license/notices, Cargo package metadata and historical license changes need review for consistency before cross-project distribution.
- Use the existing CINEVORA production router and shot cache for later integration. No files in the private CINEVORA repository were changed.
