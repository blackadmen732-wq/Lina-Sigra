# Spatial / Velocity preview 1

This is a first implementation, not a new grammar, ray tracer, WebGPU compiler,
or claim to be faster than Rust. It builds on the native Sigra compiler and VERUM.
No new Rust dependencies, paid runner, AI API or GPU is required for CPU tests.

## Velocity: common list append path

Generated LLVM checks whether the list is full before calling its growth routine.
When a buffer has space, native code directly appends the element. After growing,
the pointer is reloaded because realloc may move the allocation. List indexing,
ownership, integer checks and verification are unchanged. Runtime list allocation
and growth now reject integer/size overflow before allocating; impossible
allocations exit 102 rather than allocating a truncated buffer.

Test: `cd compiler && cargo test --offline --test velocity`.

### Geometry benchmark, December 19, 2026 (US Eastern)

2 million vertices (three f64 each), prepared in a capacity-reserved list and
transformed to a checksum; all 63 timed runs matched 2547499945.438. Same algorithm
and floating-point operation order, clang -O2 and rustc -C opt-level=2 with
overflow checks enabled. Interleaved randomized order, 21 measurements each.
The old compiler is preview parent da694d1939d86447695eacdfa77f19a66ad7f9aa.
Machine: Intel Xeon Platinum 8573C, shared cloud CPU; no GPU.

| Version | Median wall time | Median peak RSS | Executable bytes (unstripped) |
| --- | ---: | ---: | ---: |
| Before | 38.480 ms | 47,616 KiB | 17,336 |
| Velocity | 36.527 ms | 47,616 KiB | 17,328 |
| Checked Rust | 35.022 ms | 47,748 KiB | 4,519,584 |

Approximately 5.1% lower median time than the old compiler, and 4.3% slower
than checked Rust on this workload. Outliers were large, so the difference
is not a decisive performance result. Binary sizes reflect different default
linking and symbol choices and are not an apples-to-apples runtime footprint
comparison. Measurements include process startup; this is CPU geometry work,
not rendering FPS. Raw results and methodology are in
[benchmarks/geometry](../benchmarks/geometry/RESULTS-preview.json).

Reproduce with:
```sh
(cd compiler && cargo build --offline --release)
python3 benchmarks/velocity.py --sigra compiler/target/release/sigra --runs 21
# Add --baseline /path/to/earlier/sigra to compare versions.
```

## Spatial: native scene exporter and real Three.js object bridge

`examples/spatial.sg` generates a deterministic 33x33 terrain height field and
119 vegetation positions in native Sigra. The versioned JSON export is 7,037
bytes in the sample. The adapter validates dimensions, bounds, finite numeric
data and duplicate positions; it creates typed vertex and index buffers, computes
normals, and creates actual Three.js terrain, two instanced tree meshes, and
lights. It does not create 238 separate tree objects. No AI inference is needed.

The sample summary is 1,089 vertices, 2,048 terrain triangles, 119 trees,
39,072 bytes of prepared typed buffers (excluding GPU, material, tree geometry,
normal and other allocations). The read-only inspector returns structured JSON
for an AI coding agent. This is the first Cortex-facing scene inspection surface,
not a full agent server or visual reasoning engine.

```sh
sh scripts/test-spatial.sh
# Optional actual Three.js integration (tested with Three.js 0.183.2):
THREE_MODULE=/absolute/path/to/three/build/three.module.js sh scripts/test-spatial.sh
```

To view the sample using a local web server:
```sh
(cd compiler && cargo build --offline)
compiler/target/debug/sigra build examples/spatial.sg -o /tmp/sigra-spatial
/tmp/sigra-spatial > integrations/threejs/scene.json
cd integrations/threejs
npm install --no-save --package-lock=false three@0.183.2
python3 -m http.server 8000 --bind 127.0.0.1
```
Open http://127.0.0.1:8000/preview.html. The preview uses WebGL and a camera
orbit; a GPU-capable browser is needed. The CLI inspector:
`node integrations/threejs/inspect.mjs integrations/threejs/scene.json`.

The headless tests verify buffer generation and actual Three.js object creation
and disposal, not rendering quality or GPU timing. Next: bulk vector kernels,
incremental scene updates, binary assets, WebGPU kernels, and fixed-quality
GPU comparison against a conventional Three.js scene.
