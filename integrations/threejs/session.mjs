// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
// Spatial Delta: bounded transactional edits against a fixed terrain topology.
// AI sends a small revisioned patch, not full geometry. No model needed at runtime.
import {createSpatialScene} from "./spatial.mjs";
import {materializeScene} from "./recipe.mjs";

function ranges(attribute, ids, stride) {
    if(!ids.size) return;
    // Coalesce pending uploads, including changes from multiple edits before a render.
    const spans=attribute.updateRanges.map(r=>[r.start,r.start+r.count]);
    for(const i of ids)spans.push([i*stride,(i+1)*stride]);
    spans.sort((a,b)=>a[0]-b[0]);
    const merged=[];
    for(const span of spans){
        const last=merged[merged.length-1];
        if(last&&span[0]<=last[1])last[1]=Math.max(last[1],span[1]);
        else merged.push(span);
    }
    attribute.clearUpdateRanges();
    if(merged.length>128)attribute.addUpdateRange(0,attribute.array.length);
    else for(const [start,end] of merged)attribute.addUpdateRange(start,end-start);
    attribute.needsUpdate=true;
}

// Recompute one vertex using exactly the indexed triangles Three.js would use,
// in row-major order. Float32 accumulation mirrors the full normal calculation.
function updateNormal(i,n,pos,norm,idx) {
    const x=i%n,z=Math.floor(i/n),f=Math.fround;
    let nx=0,ny=0,nz=0;
    for(let cz=Math.max(0,z-1);cz<=Math.min(z,n-2);cz++){
        for(let cx=Math.max(0,x-1);cx<=Math.min(x,n-2);cx++){
            const begin=(cz*(n-1)+cx)*6;
            for(let j=begin;j<begin+6;j+=3){
                const a=idx[j],b=idx[j+1],c=idx[j+2];
                if(a!==i&&b!==i&&c!==i)continue;
                const A=a*3,B=b*3,C=c*3;
                const ux=pos[C]-pos[B],uy=pos[C+1]-pos[B+1],uz=pos[C+2]-pos[B+2];
                const vx=pos[A]-pos[B],vy=pos[A+1]-pos[B+1],vz=pos[A+2]-pos[B+2];
                nx=f(nx+(uy*vz-uz*vy)); ny=f(ny+(uz*vx-ux*vz)); nz=f(nz+(ux*vy-uy*vx));
            }
        }
    }
    const inv=1/(Math.sqrt(nx*nx+ny*ny+nz*nz)||1);
    const p=i*3;norm[p]=nx*inv;norm[p+1]=ny*inv;norm[p+2]=nz*inv;
}

export function createSpatialSession(THREE, input) {
    input=materializeScene(input);
    const result=createSpatialScene(THREE,input); // validates before construction
    const {scene}=result,n=input.resolution,k=input.heightScale;
    const raw=Int32Array.from(input.heights), spacing=input.spacing;
    const treeCells=input.trees.map(t=>[...t]);
    const treeAt=new Int32Array(n*n);treeAt.fill(-1);
    treeCells.forEach(([x,z],i)=>{treeAt[z*n+x]=i;});
    const terrain=scene.getObjectByName("terrain"),g=terrain.geometry;
    const pos=g.getAttribute("position"),normal=g.getAttribute("normal"),idx=g.index.array;
    const meshes=[scene.getObjectByName("tree-trunks"),scene.getObjectByName("tree-canopies")];
    const offsets=[0.8,2.9];
    g.computeBoundingBox();g.computeBoundingSphere();
    for(const m of meshes){m.geometry.computeBoundingBox();m.computeBoundingBox();m.computeBoundingSphere();}
    pos.setUsage(THREE.DynamicDrawUsage); normal.setUsage(THREE.DynamicDrawUsage);
    for(const m of meshes)m.instanceMatrix.setUsage(THREE.DynamicDrawUsage);
    let revision=0,disposed=false;
    const point=new THREE.Vector3(),newBox=new THREE.Box3();
    const check=()=>{if(disposed)throw new Error("Disposed spatial session");};
    const validCell=(x,z)=>Number.isInteger(x)&&Number.isInteger(z)&&x>=0&&z>=0&&x<n&&z<n;
    function inspect(cells=[]){
        check();
        if(!Array.isArray(cells)||cells.length>256)throw new Error("At most 256 query cells");
        const selected=cells.map(c=>{
            if(!c||!validCell(c.x,c.z))throw new Error("Invalid query cell");
            const id=c.z*n+c.x;
            return {x:c.x,z:c.z,height:raw[id],worldY:pos.array[id*3+1],tree:treeAt[id]>=0};
        });
        const box=g.boundingBox;
        return {schema:"sigra.spatial.delta.v1",revision,resolution:n,
            terrainVertices:n*n,terrainTriangles:idx.length/3,trees:meshes[0].count,
            conservativeBounds:{min:box.min.toArray(),max:box.max.toArray()},cells:selected,
            materialColor:terrain.material.color.getHex()};
    }
    function apply(patch){
        check();
        if(!patch||patch.baseRevision!==revision||!Number.isSafeInteger(revision+1))
            throw new Error("Revision conflict");
        if(Object.keys(patch).some(key=>!["baseRevision","heights","materialColor"].includes(key)))
            throw new Error("Unsupported patch field");
        const edits=patch.heights??[];
        if(!Array.isArray(edits)||edits.length>4096)throw new Error("At most 4096 height edits");
        const color=patch.materialColor;
        if(color!==undefined&&(!Number.isInteger(color)||color<0||color>0xffffff))
            throw new Error("Invalid material color");
        // Fully validate before touching scene state.
        const changes=new Map();
        for(const e of edits){
            if(!e||!validCell(e.x,e.z)||!Number.isSafeInteger(e.height)||Math.abs(e.height)>1e6||
              Object.keys(e).some(key=>!["x","z","height"].includes(key)))throw new Error("Invalid height edit");
            const id=e.z*n+e.x;
            if(changes.has(id))throw new Error("Duplicate height edit");
            changes.set(id,e.height);
        }
        const changed=new Set(),dirtyNormals=new Set(),dirtyTrees=new Set();
        for(const [i,h] of changes){
            if(raw[i]===h)continue;
            raw[i]=h;changed.add(i);
            const p=i*3,x=i%n,z=Math.floor(i/n);
            pos.array[p+1]=h*k;
            point.set(pos.array[p],pos.array[p+1],pos.array[p+2]);
            g.boundingBox.expandByPoint(point);
            for(let dz=-1;dz<=1;dz++)for(let dx=-1;dx<=1;dx++){
                if(validCell(x+dx,z+dz))dirtyNormals.add((z+dz)*n+x+dx);
            }
            const tree=treeAt[i];
            if(tree>=0){
                dirtyTrees.add(tree);
                for(let m=0;m<meshes.length;m++){
                    const mesh=meshes[m],y=Math.fround(pos.array[p+1]+offsets[m]);
                    mesh.instanceMatrix.array[tree*16+13]=y;
                    newBox.copy(mesh.geometry.boundingBox).translate(point.set(pos.array[p],y,pos.array[p+2]));
                    mesh.boundingBox.union(newBox);
                }
            }
        }
        for(const i of dirtyNormals) updateNormal(i,n,pos.array,normal.array,idx);
        ranges(pos,changed,3);ranges(normal,dirtyNormals,3);
        for(const mesh of meshes){
            ranges(mesh.instanceMatrix,dirtyTrees,16);
            if(dirtyTrees.size)mesh.boundingBox.getBoundingSphere(mesh.boundingSphere);
        }
        if(changed.size)g.boundingBox.getBoundingSphere(g.boundingSphere);
        const materialChanged=color!==undefined&&terrain.material.color.getHex()!==color;
        if(materialChanged)terrain.material.color.setHex(color);
        if(changed.size||materialChanged)revision++;
        return {revision,changedVertices:changed.size,recomputedNormals:dirtyNormals.size,
            movedTrees:dirtyTrees.size,materialChanged,
            nominalAttributeBytes:changed.size*12+dirtyNormals.size*12+dirtyTrees.size*128};
    }
    function snapshot(){
        check();
        return {revision,scene:{schema:"sigra.spatial.v1",resolution:n,spacing,
            heightScale:k,heights:Array.from(raw),trees:treeCells.map(t=>[...t]),
            materialColor:terrain.material.color.getHex()}};
    }
    return {scene,inspect,apply,snapshot,dispose(){if(!disposed){disposed=true;result.dispose();}}};
}
