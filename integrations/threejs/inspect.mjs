// A minimal read-only machine interface for AI tools: no model or API key required.
import {readFileSync} from "node:fs";
import {prepareSpatial} from "./spatial.mjs";
try {
    if(process.argv.length!==3) throw new Error("usage: node inspect.mjs scene.json");
    const data=prepareSpatial(JSON.parse(readFileSync(process.argv[2],"utf8")));
    console.log(JSON.stringify(data.summary,null,2));
} catch(e) {
    console.error(e.message);
    process.exitCode=1;
}
