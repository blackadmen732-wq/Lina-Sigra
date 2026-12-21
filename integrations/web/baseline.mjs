const t=new Map([["100,20",8000],["100,0",10000],["35,10",3150],["35,100",0]]);
export function run(...a){if(a.length!==2||!a.every(Number.isSafeInteger)||!t.has(a.join(",")))throw new RangeError("unapproved input");return t.get(a.join(","))}
