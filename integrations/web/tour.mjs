import {build,context} from './sigra.mjs'
import {readFileSync} from 'node:fs'
import {strict as assert} from 'node:assert'
const source=readFileSync('pricing.sg','utf8')
const policy=JSON.parse(readFileSync('pricing.json'))
const wrong=source.replace('- discount','+ discount')
const brief=context(wrong,'total')
const log=console.log
log('01   REQUIREMENT')
log('Input      $100.00   /   20% off')
log('Expected   $'+(policy.cases[0][2]/100).toFixed(2))
log('02   ONE BAD EDIT')
log(brief.source)
log('03   BUILD CHECK')
assert.throws(()=>build(wrong,policy),e=>{
  const d=e.details
  log('BLOCKED    '+e.message)
  log('Location   pricing.sg:'+d.expression.line+':'+d.expression.column)
  log('Expected   $'+(d.expected/100).toFixed(2))
  log('Received   $'+(d.actual/100).toFixed(2))
  return d.actual===12000 && d.expected===8000
})
log('04   AGENT CONTEXT')
log('Function   '+brief.name+'()')
log('Calls      '+brief.calls.join(', '))
log('Source     '+brief.snippetBytes+' of '+brief.sourceBytes+' bytes')
log('05   CORRECTED SOURCE')
log(context(source,'total').source)
const {js,report}=build(source,policy)
log('06   BUILD PASSED')
log('Checked    '+report.checked+' approved inputs')
log('Excluded   '+report.excluded.join(', ')+'()')
log('Output     '+report.bytes+' bytes of JavaScript')
const mod=await import('data:text/javascript,'+encodeURIComponent(js))
log('07   EXECUTION')
log('run(100, 20)   $'+(mod.run(100,20)/100).toFixed(2))
log('run(35, 10)    $'+(mod.run(35,10)/100).toFixed(2))
assert.throws(()=>mod.run(100,25),e=>{log('run(100, 25)   '+e.message);return e instanceof RangeError})
