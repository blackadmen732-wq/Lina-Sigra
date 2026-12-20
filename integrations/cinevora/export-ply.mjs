// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
// Reuse Spatial's validated geometry; no renderer or network required.
import {readFileSync,writeFileSync,statSync} from 'node:fs';
import {pathToFileURL} from 'node:url';
import {prepareSpatial} from '../threejs/spatial.mjs';

export function encodeTerrain(input) {
  const {vertices,indices,positions,summary}=prepareSpatial(input);
  const vertexCount=vertices.length/3, faceCount=indices.length/3;
  const header=Buffer.from([
    'ply','format binary_little_endian 1.0','comment Lina Sigra Spatial terrain, Blender Z-up',
    'element vertex '+vertexCount,'property float x','property float y','property float z',
    'element face '+faceCount,'property list uchar uint vertex_indices','end_header',''
  ].join('\n'),'ascii');
  const body=Buffer.alloc(vertexCount*12 + faceCount*13);
  // Right-handed Y-up -> right-handed Z-up: (x,y,z) -> (x,-z,y).
  // This proper rotation preserves face winding.
  let p=0;
  for(let i=0;i<vertices.length;i+=3){
    body.writeFloatLE(vertices[i],p);body.writeFloatLE(-vertices[i+2],p+4);
    body.writeFloatLE(vertices[i+1],p+8);p+=12;
  }
  for(let i=0;i<indices.length;i+=3){
    body.writeUInt8(3,p);body.writeUInt32LE(indices[i],p+1);
    body.writeUInt32LE(indices[i+1],p+5);body.writeUInt32LE(indices[i+2],p+9);p+=13;
  }
  // Tree points retain the canonical three.js placement, rotated for Blender.
  const treePoints=[];
  for(let i=0;i<positions.length;i+=3)
    treePoints.push([positions[i],-positions[i+2],positions[i+1]]);
  return {ply:Buffer.concat([header,body]),metadata:{
    schema:'sigra.cinevora.terrain.v1',coordinateSystem:'right-handed Z-up',
    vertexCount,faceCount,treePoints,sourceSummary:summary
  }};
}
function main(){
  const [input,output,metadata]=process.argv.slice(2);
  if(!input||!output||!metadata||process.argv.length!==5)
    throw new Error('Usage: node export-ply.mjs recipe.json terrain.ply terrain.json');
  if(statSync(input).size>10*1024*1024)throw new Error('Input exceeds 10 MiB');
  const result=encodeTerrain(JSON.parse(readFileSync(input,'utf8')));
  // Never overwrite existing files; choose new trusted output paths.
  writeFileSync(output,result.ply,{flag:'wx'});
  writeFileSync(metadata,JSON.stringify(result.metadata)+'\n',{flag:'wx'});
  console.log(JSON.stringify({vertexCount:result.metadata.vertexCount,faceCount:result.metadata.faceCount,
    treeCount:result.metadata.treePoints.length,plyBytes:result.ply.length}));
}
if(process.argv[1] && import.meta.url===pathToFileURL(process.argv[1]).href){
  try{main()}catch(e){console.error(e.message);process.exitCode=1;}
}
