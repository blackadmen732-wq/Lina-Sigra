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
