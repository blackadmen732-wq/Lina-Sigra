// Run after building examples/spatial.sg and exporting its JSON.
import assert from "node:assert/strict";
import {readFileSync} from "node:fs";
import {prepareSpatial,createSpatialScene} from "./spatial.mjs";
import {materializeScene} from "./recipe.mjs";
const file=process.argv[2];
const input=JSON.parse(readFileSync(file,"utf8"));
const d=prepareSpatial(input);
assert.equal(d.summary.terrainVertices,1089);
assert.equal(d.summary.terrainTriangles,2048);
assert.ok(d.summary.trees>0);
assert.ok(d.indices.every(i=>i<1089));
assert.ok(d.vertices.every(Number.isFinite));
assert.deepEqual(prepareSpatial(input),d);
const mat=materializeScene(input);
assert.throws(()=>prepareSpatial({...input,resolution:100000}));
assert.throws(()=>prepareSpatial({...mat,heights:[]}));
assert.throws(()=>prepareSpatial({...mat,trees:[[33,0]]}));
assert.throws(()=>prepareSpatial({...mat,trees:[[1,1],[1,1]]}));
if(process.argv[3]) {
    const THREE=await import(process.argv[3]);
    const result=createSpatialScene(THREE,input);
    assert.equal(result.scene.getObjectByName("terrain").geometry.attributes.position.count,1089);
    assert.equal(result.scene.getObjectByName("tree-trunks").count,d.summary.trees);
    assert.equal(result.scene.getObjectByName("tree-canopies").count,d.summary.trees);
    result.dispose();
    assert.equal(result.scene.children.length,0);
    console.log("Three.js object construction passed (no GPU renderer)");
}
console.log(JSON.stringify(d.summary));
