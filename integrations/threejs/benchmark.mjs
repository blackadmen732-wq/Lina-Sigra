// CPU benchmark for the exact same indexed terrain and normal calculations.
// Usage: node --expose-gc benchmark.mjs recipe.json /absolute/three.module.js [old-spatial.mjs]
import assert from "node:assert/strict";
import {readFileSync} from "node:fs";
import {performance} from "node:perf_hooks";
import {cpus,platform,arch} from "node:os";
import {expandRecipe} from "./recipe.mjs";
import {prepareSpatial,createSpatialScene} from "./spatial.mjs";
import {createSpatialSession} from "./session.mjs";
const [file,threePath,oldPath]=process.argv.slice(2);
const recipe=JSON.parse(readFileSync(file,"utf8"));
const THREE=await import(threePath);
const oldPrepare=oldPath?(await import(oldPath)).prepareSpatial:null;
const full=expandRecipe({...recipe,resolution:512,peak:13000});
const runs=21,n=full.resolution;
function median(a){return [...a].sort((x,y)=>x-y)[Math.floor(a.length/2)];}
const time=fn=>{const t=performance.now();const value=fn();return {ms:performance.now()-t,value};};
const round=x=>Math.round(x*1000)/1000;
// Compare existing phase-1 preparation vs the direct-write/compact-index implementation.
const prep={new:[],old:[]};
for(let i=0;i<runs+4;i++){
    const order=i%2===0?["old","new"]:["new","old"];
    for(const version of order){
        if(version==="old"&&!oldPrepare)continue;
        const r=time(()=>version==="old"?oldPrepare(full):prepareSpatial(full));
        if(i>=4)prep[version].push(r.ms);
        if(version==="old"){
            const expected=prepareSpatial(full);
            assert.deepEqual(r.value.vertices,expected.vertices);
            assert.deepEqual(r.value.indices,expected.indices); // both Uint32 on 512 grid
            assert.deepEqual(r.value.positions,expected.positions);
        }
    }
}
const session=createSpatialSession(THREE,full),baseline=createSpatialScene(THREE,full);
const g=session.scene.getObjectByName("terrain").geometry,bg=baseline.scene.getObjectByName("terrain").geometry;
const trees=new Set(full.trees.map(([x,z])=>z*n+x));
const samples={delta:[],fullRebuild:[]},counts=[];
let revision=0;
for(let i=0;i<runs+5;i++){
    // Interior non-tree cell: exactly the same position, normal and bounding updates.
    let x=2+(i*73+120)%(n-4),z=2+(i*97+60)%(n-4);
    while(trees.has(z*n+x))x= x===n-3?2:x+1;
    const id=z*n+x,h=full.heights[id]+123+i;
    let delta,base;
    const patch=()=>session.apply({baseRevision:revision,heights:[{x,z,height:h}]});
    const rebuild=()=>{
        const p=bg.attributes.position;
        p.array[id*3+1]=h*full.heightScale;p.needsUpdate=true;
        bg.computeVertexNormals();bg.computeBoundingBox();bg.computeBoundingSphere();
    };
    if(i%2===0){delta=time(patch);base=time(rebuild);}
    else{base=time(rebuild);delta=time(patch);}
    revision=delta.value.revision;
    // Validate the complete position and normal buffers after every timed pair.
    assert.deepEqual(g.attributes.position.array,bg.attributes.position.array);
    assert.deepEqual(g.attributes.normal.array,bg.attributes.normal.array);
    assert.ok(g.boundingBox.containsBox(bg.boundingBox));
    // Simulate consumption of upload ranges; no actual GPU transfer is timed.
    g.attributes.position.clearUpdateRanges();g.attributes.normal.clearUpdateRanges();
    if(i>=5){samples.delta.push(delta.ms);samples.fullRebuild.push(base.ms);counts.push(delta.value);}
}
const result={scope:"CPU geometry preparation and single-vertex edit, no GPU or FPS measurement",
    node:process.version,three:THREE.REVISION,system:platform()+" "+arch(),cpu:cpus()[0]?.model,
    runs,resolution:n,vertices:n*n,triangles:(n-1)*(n-1)*2,trees:full.trees.length,
    preparation:{newMedianMs:round(median(prep.new)),oldMedianMs:prep.old.length?round(median(prep.old)):null,
        samples:prep},
    edits:{deltaMedianMs:round(median(samples.delta)),fullRebuildMedianMs:round(median(samples.fullRebuild)),
        ratio:round(median(samples.fullRebuild)/median(samples.delta)),
        fullPositionNormalBytes:g.attributes.position.array.byteLength+g.attributes.normal.array.byteLength,
        nominalDeltaBytes:counts[0].nominalAttributeBytes,dirtyNormals:counts[0].recomputedNormals,samples},
    correctness:"Full position and normal buffers compared after each edit; conservative bounds contain full recompute."};
console.log(JSON.stringify(result,null,2));
session.dispose();baseline.dispose();
