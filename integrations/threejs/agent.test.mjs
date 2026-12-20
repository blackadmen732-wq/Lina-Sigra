import assert from "node:assert/strict";
import {spawnSync} from "node:child_process";
import {fileURLToPath} from "node:url";
const [file,threePath]=process.argv.slice(2);
const requests=[
    {id:1,command:"describe"},{id:2,command:"inspect",cells:[{x:16,z:16}]},
    {id:3,command:"apply",patch:{baseRevision:0,heights:[{x:16,z:16,height:200}],materialColor:0x224466}},
    {id:4,command:"apply",patch:{baseRevision:0,heights:[{x:16,z:16,height:999}]}},
    {id:5,command:"inspect",cells:[{x:16,z:16}]},{id:6,command:"snapshot"},
    {id:7,command:"exec",cmd:"not allowed"}
];
const r=spawnSync(process.execPath,[fileURLToPath(new URL("./agent.mjs",import.meta.url)),file,threePath],
    {input:requests.map(x=>JSON.stringify(x)).join("\n")+"\n"+"x".repeat(262145)+"\n"+JSON.stringify({id:8,command:"inspect"})+"\n",encoding:"utf8",maxBuffer:16*1024*1024});
assert.equal(r.status,0,r.stderr);
const rows=r.stdout.trim().split("\n").map(x=>JSON.parse(x));
assert.equal(rows.length,9);
assert.equal(rows[0].result.protocol,"sigra.spatial.agent.v1");
assert.equal(rows[1].result.revision,0);
assert.equal(rows[2].result.revision,1);
assert.equal(rows[3].ok,false);
assert.equal(rows[4].result.cells[0].height,200);
assert.equal(rows[5].result.scene.materialColor,0x224466);
assert.equal(rows[6].ok,false);
assert.equal(rows[7].ok,false);
assert.equal(rows[8].result.revision,1);
console.log("Persistent AI protocol passed: inspection, edit, stale revision rejection, export, disallowed command and oversized-message recovery.");
