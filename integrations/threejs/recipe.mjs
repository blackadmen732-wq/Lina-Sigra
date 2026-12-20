// Copyright (c) 2026 Jahf Mark Aldonza
// SPDX-License-Identifier: Apache-2.0
// Deterministic, bounded procedural recipe. No scripts, network or model calls.
export function expandRecipe(recipe) {
    const {schema,algorithm,resolution:n,spacing:s,heightScale:k,peak,erosionDivisor:d,treeThreshold:t}=recipe??{};
    if(schema!=="sigra.spatial.recipe.v1" || algorithm!=="hill-v1" ||
       !Number.isInteger(n)||n<2||n>512 ||
       !Number.isFinite(s)||s<=0||s>1000 || !Number.isFinite(k)||k<=0||k>1000 ||
       !Number.isSafeInteger(peak)||Math.abs(peak)>500000 ||
       !Number.isSafeInteger(d)||d<1||d>1000000 ||
       !Number.isSafeInteger(t)||Math.abs(t)>1000000)
        throw new Error("Invalid or unsupported spatial recipe");
    const heights=new Array(n*n), trees=[];
    const center=Math.floor((n-1)/2);
    for(let z=0;z<n;z++) for(let x=0;x<n;x++){
        const dx=x-center,dz=z-center;
        const h=peak-Math.trunc((dx*dx+dz*dz)/d)+(x*13+z*7)%11-5;
        heights[z*n+x]=h;
        if(x>0&&z>0&&x<n-1&&z<n-1&&(x*17+z*11)%7===0&&h>t) trees.push([x,z]);
    }
    return {schema:"sigra.spatial.v1",resolution:n,spacing:s,heightScale:k,heights,trees};
}
export function materializeScene(input) {
    return input?.schema==="sigra.spatial.recipe.v1"?expandRecipe(input):input;
}
