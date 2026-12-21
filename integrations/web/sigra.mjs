import {readFileSync, writeFileSync, renameSync, mkdtempSync, rmSync} from 'node:fs'
import {dirname, join} from 'node:path'
import {pathToFileURL} from 'node:url'
import {createHash} from 'node:crypto'

const read = path => readFileSync(path, 'utf8')
const hash = s => createHash('sha256').update(s).digest('hex')
import {context as snippet, build as compile, trace} from './core.mjs'
export {trace}
export function context(source,name){return {...snippet(source,name),revision:hash(source)}}
export function build(source,policy){
  const out=compile(source,policy)
  return {js:out.js,report:{...out.report,sourceHash:hash(source),outputHash:hash(out.js)}}
}
function fail(message){throw new Error(message)}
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
