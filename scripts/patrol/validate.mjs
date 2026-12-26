import { readFileSync } from "node:fs";
import assert from "node:assert/strict";
const [a,b,...group]=process.argv.slice(2);
const read = (dir, name) => Bun.JSONC.parse(readFileSync(dir+"/"+name,"utf8"));
const before=read(a,"bun.lock"), after=read(b,"bun.lock"), pkg=read(a,"package.json"), next=read(b,"package.json");
const updates=[];
for(const name of group){
  const from=before.packages[name][0].slice(name.length+1),to=after.packages[name][0].slice(name.length+1);
  if(from===to)continue;
  assert.match(to,/^\d+\.\d+\.\d+$/);
  assert(Bun.semver.order(to,from)>0 && Bun.semver.satisfies(to,pkg.dependencies[name]));
  assert.equal(next.dependencies[name],"^"+to);
  pkg.dependencies[name]=before.workspaces[""].dependencies[name]=next.dependencies[name];
  updates.push([name,from,to]);
}
assert.deepEqual(pkg,next);
assert.deepEqual(before.workspaces,after.workspaces);
if(group.includes("react"))assert.equal(next.dependencies.react,next.dependencies["react-dom"]);
const changes=[];
for(const name of new Set([...Object.keys(before.packages),...Object.keys(after.packages)])){
  const old=before.packages[name], item=after.packages[name];
  if(JSON.stringify(old)===JSON.stringify(item))continue;
  if(item){
    assert(item[1]==="" && /^sha512-/.test(item.at(-1)),name);
    assert.match(item[0],/^(@[\w.-]+\/)?[\w.-]+@\d+\.\d+\.\d+$/);
  }
  changes.push([name,old?.[0],item?.[0]]);
}
assert(changes.length<=100);
console.log(JSON.stringify({updates,changes}));
