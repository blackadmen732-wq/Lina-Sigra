# Spatial Delta — preview 2

The first preview connected native Sigra to Three.js. This preview removes
avoidable geometry work, reduces scene payloads, and makes scene editing
accessible to AI agents. No changes to Sigra ownership, effects, native backend
or prior verification semantics were necessary. The speedups below are in the
Spatial bridge, not general-purpose native code execution.

## Compact declarative scene recipes

`examples/spatial_recipe.sg` emits a versioned, finite procedural recipe (154
bytes for the original terrain). The bridge expands it into exactly the same
1,089 terrain heights and 119 vegetation locations as the original 7,037-byte
Sigra JSON export. That's 45.7x smaller (97.8% reduction) for this particular
procedurally reproducible scene. Arbitrary hand-modelled meshes cannot generally
be compressed into this recipe; it also transfers generation computation to the
consumer. No network or AI inference is part of regeneration.

The native `grid_cells` contract proves via VERUM/Z3 that a grid resolution
between 2 and 512 has between 4 and 262,144 vertices, with checked integer
multiplication. This is a source-level proof under the supported verifier model,
not a proof of the JavaScript adapter or all geometry. Runtime checks remain.

## Geometry preparation

The bridge directly writes typed arrays instead of allocating temporary arrays
for each vertex, triangle and tree. It uses a compact per-vertex duplicate marker
and 16-bit indices when all vertex IDs fit, otherwise 32-bit indices.
The original sample's explicit prepared buffers decrease from 39,072 to 26,784
bytes (31.4%). These figures exclude normals, matrices, JavaScript objects,
WebGL resources and all other allocations.

## Incremental scene session

`createSpatialSession(THREE, recipeOrScene)` starts a scene once. A patch carries
the expected revision, bounded height edits and/or a material color. It validates
the entire patch before applying any change, rejects stale revisions, updates
only affected positions, neighboring vertex normals and matching tree matrices,
and coalesces pending buffer upload ranges (maximum 128 before falling back to a
full attribute range). Material-only edits do not recalculate geometry. Bounds
expand conservatively to avoid incorrectly culling a changed mesh; they may
overestimate until a new session/rebuild. This is fixed-topology heightfield
editing, not arbitrary mesh modelling, lighting recomputation or full GPU
optimization. It uses the same area-weighted indexed face normal arithmetic as
Three.js; tests compare actual Float32 normal and position buffers exactly.
Applications should edit managed terrain through the session API, not by
mutating internal Three.js objects. Snapshots allow explicit full export.

## CPU measurements (shared cloud, December 19, 2026 Eastern)

Actual Three.js r183 / Node 24.24, Xeon Platinum 8573C. 512x512 terrain,
262,144 vertices, 522,242 terrain triangles and 17,458 instanced trees.
21 timed samples per method, warmed up and interleaved.

| Operation | Reference median | Delta median | Improvement |
| --- | ---: | ---: | ---: |
| Prepare identical typed geometry (previous preview vs optimized) | 29.314 ms | 4.788 ms | 6.12x |
| Edit one interior non-tree terrain vertex, update normals and bounds | 52.544 ms (full normal and bounds rebuild) | 0.060 ms | about 880x |

Every timed terrain edit was checked against a full recomputation; position
and normal arrays are identical and incremental bounds contain the exact full
bounds. The update touched nine normals for a single vertex, rather than
recomputing all 262,144. A nominal 120 bytes of updated position/normal
attribute spans versus 6,291,456 bytes for both full attributes. This is **not**
measured GPU traffic or FPS; actual upload policy, draw calls, renderer and
hardware determine frame performance. The 880x result is specific to sparse
edits versus a full rebuild. A similarly optimized Rust or Three.js algorithm
could use the same incremental method. Broad Rust comparisons remain unproven.
Raw samples: [RESULTS-delta-preview.json](../integrations/threejs/RESULTS-delta-preview.json).

Reproduce with real Three.js 0.183.2 and Node:
```sh
(cd compiler && cargo build --offline)
compiler/target/debug/sigra build examples/spatial_recipe.sg -o /tmp/sigra-recipe
/tmp/sigra-recipe > /tmp/sigra-recipe.json
git show 8c90bdc3e71b812f602fad2bbae0f1946e0e59fd:integrations/threejs/spatial.mjs > /tmp/old-spatial.mjs
node integrations/threejs/benchmark.mjs /tmp/sigra-recipe.json /absolute/three/build/three.module.js /tmp/old-spatial.mjs
```

## Cortex: persistent AI scene tool

`agent.mjs` reads JSONL on stdin, writes JSONL on stdout and holds one scene
in memory. It has no model API, shell execution, request-controlled file paths,
or network service. A local trusted launcher supplies the scene and Three.js
module. Input messages are bounded to 256 KiB before parsing and output observes
stream backpressure. Large full exports are explicit only. Example:

```sh
node integrations/threejs/agent.mjs /tmp/sigra-recipe.json /absolute/three/build/three.module.js
```

Send each line to the running process:
```json
{"id":1,"command":"inspect","cells":[{"x":16,"z":16}]}
{"id":2,"command":"apply","patch":{"baseRevision":0,"heights":[{"x":16,"z":16,"height":155}]}}
{"id":3,"command":"snapshot"}
```

The inspect reply for that cell is 317 bytes; the patch reply identifies changed
vertices, normals, tree transforms, revision and nominal modified bytes.
An AI agent can call this program with its normal local tool integration, and
does not need to read the scene source or all vertex data. This is not a
registered Claude/Codex MCP server yet; no live model has been invoked.

## Test and preview

```sh
THREE_MODULE=/absolute/three/build/three.module.js sh scripts/test-spatial.sh
```

The offline tests cover recipe equivalence, index widths, exact normals, updated
tree transforms, conservative bounds, validation and stale revisions, snapshots,
upload ranges, request limits and disallowed commands. Tests use the actual
Three.js object implementation with no GPU renderer. Compiler unit,
VERUM, velocity and build cache regressions also pass (51 reported tests).
The previous full compiler regression suite passed 128 tests; its compiler
core was not modified in this preview.

The browser preview in the previous instructions accepts the compact recipe in
`scene.json` and adds interactive raise/lower-center controls. Local Chromium
launch was attempted but the cloud image's browser executable was missing;
visual rendering and GPU frame timing remain unverified. No paid runners used.
