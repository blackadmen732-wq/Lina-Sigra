import assert from "node:assert/strict";
import {readFileSync} from "node:fs";
import {expandRecipe} from "./recipe.mjs";
import {createSpatialSession} from "./session.mjs";
import {createSpatialScene,prepareSpatial} from "./spatial.mjs";
const [recipeFile,fullFile,threeFile]=process.argv.slice(2);
const recipe=JSON.parse(readFileSync(recipeFile,"utf8"));
const full=JSON.parse(readFileSync(fullFile,"utf8"));
assert.deepEqual(expandRecipe(recipe),full);
assert.deepEqual(prepareSpatial(recipe),prepareSpatial(full));
assert.throws(()=>expandRecipe({...recipe,resolution:513}));
assert.throws(()=>expandRecipe({...recipe,algorithm:"unknown"}));
assert.equal(prepareSpatial(full).indices.BYTES_PER_ELEMENT,2);
const large={...recipe,resolution:257,peak:6000};
assert.equal(prepareSpatial(large).indices.BYTES_PER_ELEMENT,4);
const THREE=await import(threeFile);
const session=createSpatialSession(THREE,recipe);
const g=session.scene.getObjectByName("terrain").geometry;
const [tx,tz]=full.trees[0],n=full.resolution;
const edits=[{x:tx,z:tz,height:245},{x:0,z:0,height:-500},{x:16,z:16,height:77}];
const unchanged=session.inspect([{x:0,z:0}]);
assert.throws(()=>session.apply({baseRevision:0,heights:[edits[0],{x:500,z:0,height:1}]}));
assert.deepEqual(session.inspect([{x:0,z:0}]),unchanged);
assert.throws(()=>session.apply({baseRevision:0,heights:[edits[0],edits[0]]}));
const out=session.apply({baseRevision:0,heights:edits,materialColor:0x123456});
assert.equal(out.revision,1);
assert.equal(out.changedVertices,3);
assert.equal(out.movedTrees,full.trees.filter(([x,z])=>edits.some(e=>e.x===x&&e.z===z)).length);
assert.ok(out.recomputedNormals<=27);
assert.throws(()=>session.apply({baseRevision:0,heights:[]}));
assert.equal(session.apply({baseRevision:1,heights:edits}).revision,1);
for(const e of edits)full.heights[e.z*n+e.x]=e.height;
const rebuilt=createSpatialScene(THREE,full);
const bg=rebuilt.scene.getObjectByName("terrain").geometry;
assert.deepEqual(g.attributes.position.array,bg.attributes.position.array);
assert.deepEqual(g.attributes.normal.array,bg.attributes.normal.array);
for(const name of ["tree-trunks","tree-canopies"]){
    const m=session.scene.getObjectByName(name),r=rebuilt.scene.getObjectByName(name);
    assert.deepEqual(m.instanceMatrix.array,r.instanceMatrix.array);
    r.computeBoundingBox();
    assert.ok(m.boundingBox.containsBox(r.boundingBox));
}
bg.computeBoundingBox();
assert.ok(g.boundingBox.containsBox(bg.boundingBox));
assert.equal(session.inspect([{x:tx,z:tz}]).cells[0].height,245);
assert.equal(session.inspect().materialColor,0x123456);
// Thirty deterministic sparse updates, with full normal recomputation as oracle.
for(let i=0;i<30;i++){
    const x=(i*11+3)%n,z=(i*7+1)%n,h=i*17-200;
    const rev=session.inspect().revision;
    session.apply({baseRevision:rev,heights:[{x,z,height:h}]});
    bg.attributes.position.array[(z*n+x)*3+1]=h*full.heightScale;
    bg.computeVertexNormals();
    assert.deepEqual(g.attributes.normal.array,bg.attributes.normal.array);
}
for(const attr of [g.attributes.position,g.attributes.normal])
    assert.ok(attr.updateRanges.length<=128);
const saved=session.snapshot();
const restored=createSpatialSession(THREE,saved.scene);
assert.deepEqual(restored.scene.getObjectByName("terrain").geometry.attributes.position.array,g.attributes.position.array);
assert.deepEqual(restored.scene.getObjectByName("terrain").geometry.attributes.normal.array,g.attributes.normal.array);
assert.equal(restored.inspect().materialColor,0x123456);
restored.dispose();
session.dispose();rebuilt.dispose();
assert.throws(()=>session.inspect());
console.log("Recipe equivalence, adaptive indices, atomic patches, exact normals, tree transforms, bounds, upload coalescing and disposal passed.");
