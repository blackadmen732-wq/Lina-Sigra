import {run as old} from './baseline.mjs'
import {run as fast} from './pricing.mjs'
import {statSync} from 'node:fs'
import {strict as assert} from 'node:assert'
const N=500000,prices=new Int32Array(N),discounts=new Int32Array(N)
let seed=42
for(let i=0;i<N;i++){
  seed=(Math.imul(seed,1664525)+1013904223)>>>0
  const k=seed>>>30
  prices[i]=[100,100,35,35][k]
  discounts[i]=[20,0,10,100][k]
}
function time(fn){
  let sum=0
  const start=process.hrtime.bigint()
  for(let i=0;i<N;i++)sum+=fn(prices[i],discounts[i])
  return [Number(process.hrtime.bigint()-start)/1e6,sum]
}
const samples=[[],[]]
for(let i=0;i<13;i++){
  const [a,b]=i%2?[time(old),time(fast)]:[time(fast),time(old)].reverse()
  assert.equal(a[1],b[1])
  if(i>=2){samples[0].push(a[0]);samples[1].push(b[0])}
}
const [before,after]=samples.map(s=>s.sort((a,b)=>a-b)[5])
console.log(JSON.stringify({node:process.version,calls:N,rounds:11,before,after,speedup:before/after,
 bytes:['baseline.mjs','pricing.mjs'].map(f=>statSync(f).size),samples}))
