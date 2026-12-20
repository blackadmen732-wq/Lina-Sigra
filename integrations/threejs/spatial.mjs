// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
// A renderer-independent typed terrain buffer and optional Three.js adapter.
// THREE is explicitly supplied by the application; no network requests or renderer needed.
import {materializeScene} from "./recipe.mjs";
export function prepareSpatial(input) {
    input=materializeScene(input);
    if (!input || input.schema !== "sigra.spatial.v1") throw new Error("Unsupported scene schema");
    const {resolution:n, spacing:s, heightScale:k, heights, trees, materialColor} = input;
    if(materialColor!==undefined&&(!Number.isInteger(materialColor)||materialColor<0||materialColor>0xffffff))
        throw new Error("Invalid material color");
    if (!Number.isInteger(n) || n < 2 || n > 512 ||
        !Number.isFinite(s) || s <= 0 || s > 1000 ||
        !Number.isFinite(k) || k <= 0 || k > 1000 ||
        !Array.isArray(heights) || heights.length !== n*n ||
        !Array.isArray(trees) || trees.length > n*n) throw new Error("Invalid scene dimensions");
    const vertices = new Float32Array(n*n*3);
    const indices = n*n<=65536 ? new Uint16Array((n-1)*(n-1)*6) : new Uint32Array((n-1)*(n-1)*6);
    const offset = (n-1)*s/2;
    let minY = Infinity, maxY = -Infinity, j = 0;
    for (let z=0; z<n; z++) for (let x=0; x<n; x++) {
        const i=z*n+x, h=heights[i];
        if (!Number.isSafeInteger(h) || Math.abs(h)>1e6) throw new Error("Invalid elevation");
        const v=i*3;
        vertices[v]=x*s-offset; vertices[v+1]=h*k; vertices[v+2]=z*s-offset;
        minY=Math.min(minY,vertices[i*3+1]); maxY=Math.max(maxY,vertices[i*3+1]);
        if (x<n-1 && z<n-1) {
            indices[j++]=i; indices[j++]=i+n; indices[j++]=i+1;
            indices[j++]=i+1; indices[j++]=i+n; indices[j++]=i+n+1;
        }
    }
    const positions = new Float32Array(trees.length*3);
    const seen = new Uint8Array(n*n);
    trees.forEach((t,i)=>{
        if (!Array.isArray(t) || t.length!==2 || !t.every(v=>Number.isInteger(v)&&v>=0&&v<n))
            throw new Error("Invalid vegetation point");
        const index=t[1]*n+t[0];
        if (seen[index]) throw new Error("Duplicate vegetation point");
        seen[index]=1;
        const a=index*3,b=i*3;
        positions[b]=vertices[a]; positions[b+1]=vertices[a+1]; positions[b+2]=vertices[a+2];
    });
    return {vertices,indices,positions,summary:{
        schema:input.schema, terrainVertices:n*n, terrainTriangles:indices.length/3,
        trees:trees.length, bounds:{min:[-offset,minY,-offset],max:[offset,maxY,offset]},
        typedBufferBytes:vertices.byteLength+indices.byteLength+positions.byteLength
    }};
}

// Creates actual Three.js geometry and one instanced canopy and trunk mesh.
// GPU timing and screen rendering are responsibilities of the caller.
export function createSpatialScene(THREE, input) {
    input=materializeScene(input);
    const data=prepareSpatial(input);
    const scene=new THREE.Scene();
    const terrainGeometry=new THREE.BufferGeometry();
    terrainGeometry.setAttribute("position",new THREE.BufferAttribute(data.vertices,3));
    terrainGeometry.setIndex(new THREE.BufferAttribute(data.indices,1));
    terrainGeometry.computeVertexNormals();
    const terrain=new THREE.Mesh(terrainGeometry,new THREE.MeshStandardMaterial({color:input.materialColor??0x476e3b,roughness:0.95}));
    terrain.name="terrain"; terrain.receiveShadow=true; scene.add(terrain);
    const count=data.summary.trees;
    const canopies=new THREE.InstancedMesh(new THREE.ConeGeometry(0.9,2.8,7),
        new THREE.MeshStandardMaterial({color:0x265d38,roughness:0.9}),count);
    const trunks=new THREE.InstancedMesh(new THREE.CylinderGeometry(0.14,0.21,1.6,6),
        new THREE.MeshStandardMaterial({color:0x67442c,roughness:0.95}),count);
    const matrix=new THREE.Matrix4();
    for (let i=0;i<count;i++) {
        const [x,y,z]=data.positions.subarray(i*3,i*3+3);
        trunks.setMatrixAt(i,matrix.makeTranslation(x,y+0.8,z));
        canopies.setMatrixAt(i,matrix.makeTranslation(x,y+2.9,z));
    }
    for (const [mesh,name] of [[trunks,"tree-trunks"],[canopies,"tree-canopies"]]) {
        mesh.name=name; mesh.instanceMatrix.needsUpdate=true;
        mesh.computeBoundingSphere(); mesh.castShadow=true; scene.add(mesh);
    }
    const sky=new THREE.HemisphereLight(0xd4e7ff,0x52613d,2);
    const sun=new THREE.DirectionalLight(0xffedce,2.5);
    sun.position.set(30,45,20);
    scene.add(sky,sun);
    return {scene,summary:data.summary,dispose(){
        for (const mesh of [terrain,trunks,canopies]) {
            mesh.geometry.dispose(); mesh.material.dispose();
            if (typeof mesh.dispose==="function") mesh.dispose();
        }
        scene.clear();
    }};
}
