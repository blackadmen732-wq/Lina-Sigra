// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
import assert from 'node:assert/strict';
import {encodeTerrain} from './export-ply.mjs';
import {prepareSpatial} from '../threejs/spatial.mjs';
import {expandRecipe} from '../threejs/recipe.mjs';
const recipe={schema:'sigra.spatial.recipe.v1',algorithm:'hill-v1',resolution:33,
  spacing:2,heightScale:0.1,peak:110,erosionDivisor:3,treeThreshold:20};
const a=encodeTerrain(recipe), b=encodeTerrain(expandRecipe(recipe));
assert.deepEqual(a,b);
const canonical=prepareSpatial(recipe);
assert.equal(a.metadata.vertexCount,1089);
assert.equal(a.metadata.faceCount,2048);
assert.equal(a.metadata.treePoints.length,119);
const ending=Buffer.from('end_header\n');
const start=a.ply.indexOf(ending)+ending.length;
assert(start>ending.length);
assert.equal(a.ply.length,start+canonical.vertices.length*4+canonical.indices.length/3*13);
for(let i=0;i<canonical.vertices.length;i+=3){
  const j=start+i*4;
  assert.equal(a.ply.readFloatLE(j),canonical.vertices[i]);
  assert.equal(a.ply.readFloatLE(j+4),-canonical.vertices[i+2]);
  assert.equal(a.ply.readFloatLE(j+8),canonical.vertices[i+1]);
}
for(let i=0;i<canonical.indices.length;i+=3){
  const j=start+canonical.vertices.length*4+i/3*13;
  assert.equal(a.ply.readUInt8(j),3);
  for(let k=0;k<3;k++)assert.equal(a.ply.readUInt32LE(j+1+k*4),canonical.indices[i+k]);
}
for(const bad of [{...recipe,resolution:513},{...recipe,heightScale:Infinity},null])
  assert.throws(()=>encodeTerrain(bad));
const large=encodeTerrain({...recipe,resolution:512});
assert.equal(large.metadata.vertexCount,262144);
assert.equal(large.metadata.faceCount,522242);
console.log('PASS: exact geometry, winding, recipe equivalence, invalid input, 512x512 scale');
