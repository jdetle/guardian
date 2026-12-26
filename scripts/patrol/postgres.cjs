const {execFileSync:run} = require("node:child_process");
const assert = require("node:assert/strict");
const {Client} = require("pg");
const dir = process.env.TMPDIR;
const db = dir+"/cluster";
run("initdb",["-D",db,"-U","trial","--auth-local=trust","--auth-host=reject","--no-locale","-E","UTF8"]);
run("pg_ctl",["-D",db,"-l",dir+"/db.log","-o","-c listen_addresses='' -k "+dir,"-w","start"]);
(async()=>{
  const client = new Client({host:dir,user:"trial",database:"postgres",connectionTimeoutMillis:5000});
  try {
    await client.connect();
    await client.query("CREATE TEMP TABLE notes (data jsonb)");
    await client.query("BEGIN");
    const value = {note:"review ✓", ids:[1,2]};
    await client.query("INSERT INTO notes VALUES ($1)",[value]);
    assert.deepEqual((await client.query("SELECT data FROM notes")).rows,[{data:value}]);
    await client.query("ROLLBACK");
    assert.equal((await client.query("SELECT data FROM notes")).rowCount,0);
    console.log("PostgreSQL parameterized JSONB round trip and rollback passed");
  } finally {
    await client.end();
    run("pg_ctl",["-D",db,"-m","fast","-w","stop"]);
  }
})().catch(e=>{console.error(e);process.exitCode=1});
