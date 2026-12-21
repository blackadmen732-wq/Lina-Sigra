import {readFileSync, writeFileSync, renameSync, mkdtempSync, rmSync} from 'node:fs'
import {dirname, join} from 'node:path'
import {pathToFileURL} from 'node:url'
import {createHash} from 'node:crypto'

const read = path => readFileSync(path, 'utf8')
const hash = s => createHash('sha256').update(s).digest('hex')
function fail(message, details = {}) {
  throw Object.assign(new Error(message), {details})
}

// Pure, single-expression subset. Never evaluate input as JavaScript.
function parse(source) {
  const tokens = []
  for (const m of source.matchAll(/\/\/[^\n]*|\s+|->|[a-zA-Z_]\w*|\d+|./gs)) {
    if (!m[0].trim() || m[0].startsWith('//')) continue
    tokens.push({s:m[0], at:m.index})
    if (tokens.length > 4096) fail('source exceeds 4096 tokens')
  }
  let i = 0
  const current = () => tokens[i] ?? {s:'',at:source.length}
  function location(token) {
    const prefix = source.slice(0, token.at)
    return {line:prefix.split('\n').length, column:prefix.length-prefix.lastIndexOf('\n')}
  }
  function take(expected) {
    const t = current()
    if (!t.s || (expected && t.s !== expected))
      fail('expected '+(expected || 'expression'), {...location(t), found:t.s})
    i++
    return t
  }
  const functions = new Map()
  while (current().s) {
    const first = take('fn')
    const id = () => {
      const t = take()
      if (!/^[a-zA-Z_]\w*$/.test(t.s)) fail('identifier required', location(t))
      return t.s
    }
    const name = id()
    if (functions.has(name)) fail('duplicate function', {name,...location(first)})
    take('(')
    const args = []
    while (current().s !== ')') {
      if (args.length) take(',')
      const param = id()
      if (args.includes(param)) fail('duplicate argument',{name,param})
      args.push(param)
      take(':')
      take('Int')
    }
    take(')')
    take('->')
    take('Int')
    take('{')
    const calls = new Set()
    function expr(min = 0) {
      const t = take()
      let node
      if (t.s === '(') {
        node = expr()
        take(')')
      } else if (/^(0|[1-9]\d*)$/.test(t.s) && Number.isSafeInteger(Number(t.s))) {
        node = {literal:t.s}
      } else if (/^[a-zA-Z_]\w*$/.test(t.s) && current().s === '(') {
        take('(')
        const values = []
        while (current().s !== ')') {
          if (values.length) take(',')
          values.push(expr())
        }
        take(')')
        calls.add(t.s)
        node = {call:t.s,values,at:location(t)}
      } else if (args.includes(t.s)) node = {arg:args.indexOf(t.s)}
      else fail('unknown parameter or unsupported expression',{name,...location(t),token:t.s})
      for (;;) {
        const op = current().s
        const prec = op === '*' ? 2 : op === '+' || op === '-' ? 1 : 0
        if (prec <= min) return node
        const at = location(take())
        node = {op,left:node,right:expr(prec),at}
      }
    }
    const body = expr()
    const end = take('}')
    functions.set(name,{name,args,body,calls:[...calls],...location(first),
      source:source.slice(first.at,end.at+1)})
  }
  return functions
}

export function context(source,name) {
  const all = parse(source)
  const f = all.get(name)
  if (!f) fail('unknown function',{name})
  const affected = new Set([name])
  for (const target of affected)
    for (const g of all.values()) if (g.calls.includes(target)) affected.add(g.name)
  return {revision:hash(source),name,line:f.line,source:f.source,calls:f.calls,
    affected:[...affected].slice(1),sourceBytes:Buffer.byteLength(source),
    snippetBytes:Buffer.byteLength(f.source)}
}

// Also works on full programs via the existing native compiler's persistent index.
export function trace(index,name) {
  if (index.version !== 1 || !index.complete) fail('incomplete or unsupported index')
  const matches = index.functions.filter(f=>f.name === name)
  if (matches.length !== 1) fail('unknown or ambiguous function',{name})
  const edges = index.calls.filter(e=>e.from===name || e.to===name)
  return {target:matches[0],edges:edges.slice(0,20),omitted:Math.max(0,edges.length-20)}
}

export function build(source,policy) {
  const all = parse(source)
  const {entry,cases,maxBytes} = policy
  const root = all.get(entry)
  if (!root || !Array.isArray(cases) || !cases.length || cases.length>4096 ||
      !Number.isSafeInteger(maxBytes) || maxBytes<1) fail('invalid entry, cases or byte budget')
  const seen = new Set(), active = new Set()
  let budget = 2000000
  function run(name,args,at) {
    const f = all.get(name)
    if (!f || args.length!==f.args.length || active.has(name))
      fail('missing function, wrong arity or recursion',{name,...at})
    seen.add(name)
    active.add(name)
    function evaluate(n) {
      if (--budget<0) fail('evaluation budget exceeded')
      if (n.literal !== undefined) return BigInt(n.literal)
      if (n.arg !== undefined) return args[n.arg]
      if (n.call) return run(n.call,n.values.map(evaluate),n.at)
      const a=evaluate(n.left), b=evaluate(n.right)
      const v=n.op==='+'?a+b:n.op==='-'?a-b:a*b
      if (!Number.isSafeInteger(Number(v))) fail('unsafe intermediate integer',{name,...n.at})
      return v
    }
    const value=evaluate(f.body)
    active.delete(name)
    return value
  }
  const table=new Map()
  for (const row of cases) {
    if (!Array.isArray(row) || row.length!==root.args.length+1 || !row.every(Number.isSafeInteger))
      fail('invalid contract row',{row})
    const args=row.slice(0,-1), expected=row.at(-1), key=args.join(',')
    if (table.has(key)) fail('duplicate input',{args})
    const actual=Number(run(entry,args.map(BigInt)))
    if (actual!==expected) fail('contract failed',{entry,args,expected,actual,
      ...context(source,entry),expression:root.body.at || {line:root.line}})
    table.set(key,actual)
  }
  const js='const t=new Map('+JSON.stringify([...table])+');\n'+
    'export function run(...a){if(a.length!=='+root.args.length+
    '||!a.every(Number.isSafeInteger)||!t.has(a.join(",")))throw new RangeError("unapproved input");return t.get(a.join(","))}\n'
  const bytes=Buffer.byteLength(js)
  if(bytes>maxBytes) fail('output exceeds byte budget',{bytes,maxBytes})
  return {js,report:{entry,checked:table.size,bytes,excluded:[...all.keys()].filter(k=>!seen.has(k)),
    sourceHash:hash(source),outputHash:hash(js)}}
}

function main([cmd,file,arg,pin,out]) {
  const src=read(file)
  if(cmd==='trace') return trace(JSON.parse(src),arg)
  if(cmd==='context') return context(src,arg)
  if(cmd==='hash') return hash(src)
  if(cmd!=='build'||!out?.endsWith('.mjs')) fail('expected build FILE POLICY SHA256 OUTPUT.mjs')
  const policy=read(arg)
  if(hash(policy)!==pin) fail('policy digest mismatch')
  const {js,report}=build(src,JSON.parse(policy))
  const dir=mkdtempSync(join(dirname(out),'.sigra-'))
  try {
    writeFileSync(join(dir,'module'),js)
    renameSync(join(dir,'module'),out)
  } finally { rmSync(dir,{recursive:true,force:true}) }
  return {...report,policyHash:pin}
}
if(process.argv[1] && import.meta.url===pathToFileURL(process.argv[1]).href) {
  try {console.log(JSON.stringify(main(process.argv.slice(2))))}
  catch(e){ console.error(JSON.stringify({error:e.message,...e.details})); process.exitCode=1 }
}
