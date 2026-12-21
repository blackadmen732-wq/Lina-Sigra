import test from 'node:test'
import assert from 'node:assert/strict'
import {readFileSync, mkdtempSync, rmSync, existsSync} from 'node:fs'
import {spawnSync} from 'node:child_process'
import {tmpdir} from 'node:os'
import {join} from 'node:path'
import {build,context,trace} from './sigra.mjs'
const s=readFileSync('pricing.sg','utf8'), p=JSON.parse(readFileSync('pricing.json'))
const compile=(code=s,opts={})=>build(code,{...p,...opts})
test('module executes every case and rejects other inputs',async()=>{
  const {js,report}=compile()
  const {run}=await import('data:text/javascript,'+encodeURIComponent(js))
  for(const [a,b,v] of p.cases) assert.equal(run(a,b),v)
  for(const args of [[100,21],['100',20],[100,20,0],[],[NaN,0]]) assert.throws(()=>run(...args))
  assert.deepEqual(report.excluded,['unused'])
  assert.equal(compile(s.replace('x + 1','x + 2')).js,js)
})
test('wrong sign gives precise counterexample',()=>{
  assert.throws(()=>compile(s.replace('- discount','+ discount')),e=>
    e.details.actual===12000 && e.details.expected===8000 && e.details.expression.line===6)
})
test('original arithmetic example',()=>{
  const opts={entry:'two',cases:[[2]]}
  compile('fn two() -> Int { 1 + 1 }',opts)
  assert.throws(()=>compile('fn two() -> Int { 5 + 5 }',opts),/contract failed/)
})
test('context excludes unrelated bodies',()=>{
  const c=context(s,'discount')
  assert.deepEqual(c.affected,['total'])
  assert.ok(!c.source.includes('unused') && c.snippetBytes<c.sourceBytes)
})
test('graph reader filters unrelated edges and rejects partial indexes',()=>{
  const index={version:1,complete:true,functions:[{name:'total'}],calls:[{from:'total',to:'discount'},{from:'other',to:'a'}]}
  assert.equal(trace(index,'total').edges.length,1)
  assert.throws(()=>trace({...index,complete:false},'total'))
})
for(const [name,opts] of Object.entries({empty:{cases:[]},duplicate:{cases:[p.cases[0],p.cases[0]]},
  size:{maxBytes:12},unsafe:{cases:[[Number.MAX_SAFE_INTEGER,10,0]]},arity:{cases:[[1,2]]}}))
  test(name,()=>assert.throws(()=>compile(s,opts)))
for(const [name,replacement] of Object.entries({recursive:'total(price, percentage)',unknown:'a()',injected:'process.exit()',invalid:'price / 0'}))
  test(name,()=>assert.throws(()=>compile(s.replace('discount(price, percentage)',replacement))))
test('pinned policy required before emitting',()=>{
  const dir=mkdtempSync(join(tmpdir(),'sigra-'))
  try {
    const out=join(dir,'x.mjs')
    const r=spawnSync(process.execPath,['sigra.mjs','build','pricing.sg','pricing.json','wrong',out])
    assert.equal(r.status,1)
    assert.match(r.stderr.toString(),/digest mismatch/)
    assert.ok(!existsSync(out))
  } finally {rmSync(dir,{recursive:true})}
})
import {run as previous} from './baseline.mjs'
import {run as current} from './pricing.mjs'
test('checked-in output is reproducible',()=>assert.equal(compile().js,readFileSync('pricing.mjs','utf8')))
test('small code path matches prior module on 12,321 inputs',()=>{
  const call=(fn,x,y)=>{try{return fn(x,y)}catch(e){return e.name}}
  for(let i=-5;i<=105;i++)for(let j=-5;j<=105;j++)
    assert.equal(call(current,i,j),call(previous,i,j))
})
test('strict types and exact arity',()=>{
  for(const args of [[100,20,1],['100',20],[100,20n],[100,[20]],[100,null],[100,NaN]])
    assert.throws(()=>current(...args),RangeError)
})
test('zero arguments',async()=>{
  const {js}=compile('fn total() -> Int { 2 - 4 }',{cases:[[-2]]})
  const mod=await import('data:text/javascript,'+encodeURIComponent(js))
  assert.equal(mod.run(),-2)
  assert.throws(()=>mod.run(0))
})
test('larger policy retains indexed path',async()=>{
  const cases=Array.from({length:101},(_,i)=>[100,i,10000-100*i])
  const {js}=compile(s,{cases,maxBytes:5000})
  const mod=await import('data:text/javascript,'+encodeURIComponent(js))
  for(const [x,y,v] of cases)assert.equal(mod.run(x,y),v)
  assert.throws(()=>mod.run(100,101))
})
