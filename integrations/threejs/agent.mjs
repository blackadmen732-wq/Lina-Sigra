// A persistent local AI-facing JSONL endpoint. No API key, shell execution,
// arbitrary file paths in requests, network server or model inference.
import {readFileSync,statSync} from "node:fs";
import {once} from "node:events";
import {createSpatialSession} from "./session.mjs";
const [file,threePath]=process.argv.slice(2);
if(!file||!threePath)throw new Error("usage: node agent.mjs scene.json /absolute/three.module.js");
if(statSync(file).size>10*1024*1024)throw new Error("Scene exceeds 10 MiB");
const THREE=await import(threePath);
const session=createSpatialSession(THREE,JSON.parse(readFileSync(file,"utf8")));
const schema={protocol:"sigra.spatial.agent.v1",commands:{
    describe:{},
    inspect:{cells:"optional array of {x,z}; maximum 256"},
    apply:{patch:{baseRevision:"required integer from inspect",heights:"optional array of {x,z,height}; maximum 4096",materialColor:"optional RGB integer"}},
    snapshot:{description:"explicit full scene export, potentially large; does not write files"}
}};
async function respond(msg){if(!process.stdout.write(JSON.stringify(msg)+"\n"))await once(process.stdout,"drain");}
async function handle(line){
    let id=null;
    try{
        const req=JSON.parse(line);
        if(!req||typeof req!=="object"||Array.isArray(req))throw new Error("Expected JSON object");
        id=req.id??null;
        if(id!==null&&!(typeof id==="string"&&id.length<=80)&&!Number.isSafeInteger(id)){
            id=null;throw new Error("Invalid request id");
        }
        let result;
        switch(req.command){
            case "describe":result=schema;break;
            case "inspect":result=session.inspect(req.cells??[]);break;
            case "apply":result=session.apply(req.patch);break;
            case "snapshot":result=session.snapshot();break;
            default:throw new Error("Unknown command");
        }
        await respond({id,ok:true,result});
    }catch(e){await respond({id,ok:false,error:String(e.message||e)});}
}
// Bound request memory before decoding/parsing, including an unterminated line.
const LIMIT=256*1024;
let parts=[],size=0,dropped=false;
function segment(buf){
    if(dropped)return;
    if(size+buf.length>LIMIT){parts=[];size=0;dropped=true;return;}
    parts.push(buf);size+=buf.length;
}
async function finish(){
    if(dropped)await respond({id:null,ok:false,error:"Request exceeds 256 KiB"});
    else if(size)await handle(Buffer.concat(parts,size).toString("utf8"));
    parts=[];size=0;dropped=false;
}
try{
    for await(const chunk of process.stdin){
        let start=0;
        for(let i=0;i<chunk.length;i++)if(chunk[i]===10){
            segment(chunk.subarray(start,i));await finish();start=i+1;
        }
        segment(chunk.subarray(start));
    }
    if(size||dropped)await finish();
}finally{session.dispose();}
