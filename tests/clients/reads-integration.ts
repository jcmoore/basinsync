// Reads of Flows by a client that browsers can use, with links to a real S3 server.
import assert from "node:assert/strict";
import {GetObjectCommand,PutObjectCommand} from "@aws-sdk/client-s3";
import {RSocket,type Payload} from "../../rsocket/typescript/socket";
import {eventually,fixture,freePort,within} from "./analogue-fixture";
import {fromKey} from "./bulkorder";
import {commit,epilogueStatus,form,latestBlob,parseResponse,reserve,type ApiError,type CommitResponse,type Edge,type HeapResponse,type LatestMarker,type Origin,type Retainer} from "./client";
import {all,concat,nestedMessage,wrap,NESTED} from "./envbuf";
import {encode,toObject} from "./flexbuffer";
import {stringify} from "./json0";
import {decode as unlex,encode as lex} from "./lexidecimal";
import {committedKeys} from "./listing";
import {objectKeys} from "./object-keys";
import {report,scenario} from "./scenarios";

const tag="0zgb",ADMIN="an administrator known to nobody else";
type Link={url:string;headers:Record<string,string>};
type Observed={timelines:{jet:{milestone:string}}};
type Reply=Observed&{error:{code:string}|null;after:string;through:string;events:Uint8Array|null;link:Link|null;latest:{milestone:string;update:Uint8Array;strength:Uint8Array}|null};
type Range={flow:string;after?:number;through?:number|null;tail?:boolean};
const tuple=(command:string,query:unknown):Payload=>({metadata:null,data:encode([Symbol.species,"sync.memoremix.com",`sts/0/databasin/${command}`,query])});
const text=new TextEncoder(),none=async function*():AsyncGenerator<Payload>{};

async function connect(url:string,key?:string):Promise<RSocket>{
  const metadata=key===undefined?null:new Uint8Array([0x81,...text.encode(key)]);
  return RSocket.connect(url,{setup:{metadataMime:"message/x.rsocket.authentication.v0",payload:{metadata,data:new Uint8Array()}}});
}
/** The payloads of one stream, asked for one at a time. */
async function* stream(socket:RSocket,request:Payload):AsyncGenerator<Reply,undefined>{
  for await(const {data} of socket.requestStream(request,1))yield toObject<Reply>(data);
}
const readflow=({flow,after=0,through=null,tail=false}:Range)=>tuple("readflow",{flow,after:lex(BigInt(after)),through:through===null?null:lex(BigInt(through)),tail});
const get=(link:Link,headers=link.headers)=>fetch(link.url,{headers});
/** The events of a payload, each as its number, wherever they are. */
async function events(reply:Reply):Promise<number[]>{
  let feed=reply.events??new Uint8Array();
  if(reply.link){
    const response=await get(reply.link);assert.equal(response.status,206,await response.clone().text());
    feed=new Uint8Array(await response.arrayBuffer());
  }
  const found=numbers(feed);
  assert.equal(unlex(reply.through)-unlex(reply.after),BigInt(found.length));
  return found;
}
const numbers=(feed:Uint8Array)=>all(feed).map(frame=>nestedMessage(feed.slice(frame.start,frame.end))[8]!);
const level=(n:number)=>new Uint8Array([n]);
/** Append events numbered from `from` to `to`, in one request. */
async function append(socket:RSocket,flow:string,from:number,to:number,size=1000,strength=level(7)):Promise<void>{
  const numbers=Array.from({length:to-from+1},(_,i)=>from+i),id=(n:number)=>text.encode(n===0?"":`u${n}`);
  const feed=concat(numbers.map(n=>wrap(wrap(new Uint8Array(size).fill(n)),NESTED)));
  const deltas={[flow]:{milestone:lex(BigInt(from-1)),updates:[from-1,to].map(id),events:feed,weakness:strength,strength}};
  const [answer]=await Array.fromAsync(socket.requestChannel(tuple("deltaflow",{deltas}),none()));
  assert.equal(toObject<Reply>(answer!.data).error,null);
}
const upTo=(from:number,to:number)=>Array.from({length:to-from},(_,i)=>from+i+1);

const f=await fixture("reads");
async function served(environment:Record<string,string>={}){
  const bucket=await f.bucket(),address=`127.0.0.1:${await freePort()}`;
  const app=await f.server(bucket,{BASINSYNC_JET_LISTEN:address,BASINSYNC_BACKUP_INTERVAL_MS:"50",BASINSYNC_BULK_TARGET_BYTES:"3000",...environment});
  return {...app,bucket,jet:`ws://${address}`};
}
/** Commit a marker to a Flow, once a BulkOrder has the event that it covers. */
async function covering(url:string,flow:string,blob:Uint8Array,viewpoint:bigint,covers:bigint,edges:Edge[]=[]):Promise<Response>{
  const response=await eventually(()=>commit(url,flow,blob,viewpoint,undefined,edges,{},covers),({status})=>status!==422);
  assert.equal(response.status,201,await response.clone().text());return response;
}
try{
  await scenario(tag,"ranges come from links and feeds alike",async()=>{
    const app=await served();
    assert.equal((await commit(app.url,"flow",new Uint8Array(),1n)).status,201);
    const socket=await connect(app.jet),first=async(range:Range)=>(await stream(socket,readflow(range)).next()).value as Reply;
    for(const from of [1,5,9])await append(socket,"flow",from,from+3);
    const {link}=await eventually(()=>first({flow:"flow",after:1,through:2}),reply=>reply.link!==null);assert(link);
    let links=0;
    for(const [after,through] of [[0,null],[1,2],[2,11],[7,null],[12,null],[3,3]] as const){
      const got:number[]=[];
      for await(const reply of stream(socket,readflow({flow:"flow",after,through}))){
        assert.deepEqual([reply.error,Number(unlex(reply.after))],[null,after+got.length]);
        assert.deepEqual([Number(unlex(reply.latest!.milestone)),Buffer.from(reply.latest!.update).toString(),[...reply.latest!.strength]],[12,"u12",[7]]);
        got.push(...await events(reply));links+=Number(reply.link!==null);
      }
      assert.deepEqual(got,upTo(after,through??12));
    }
    assert(links>0);
    // The signature is for these headers alone, and for the object as it was.
    const {Range:_,...whole}=link.headers;
    for(const headers of [whole,{...link.headers,Range:"bytes=0-"},{...link.headers,"If-Match":"\"other\""}])assert.equal((await get(link,headers)).status,403);
    const Key=decodeURIComponent(new URL(link.url).pathname).slice(app.bucket.length+2);
    await f.s3.send(new PutObjectCommand({Bucket:app.bucket,Key,Body:new Uint8Array(4000)}));
    assert.equal((await get(link)).status,412);
    for(const [range,code] of [[{flow:"nowhere"},"flow_not_found"],[{flow:"flow",after:13},"conflict"],[{flow:"Flow"},"malformed"]] as const)
      assert.equal((await first(range)).error?.code,code);
    socket.close();await f.stop(app.process);
  });
  await scenario(tag,"a tail has each event once, until its grant goes",async()=>{
    const app=await served({BASINSYNC_ADMIN_KEY:ADMIN}),headers={authorization:`Bearer ${ADMIN}`};
    assert.equal((await fetch(`${app.url}/api/v0/epilogue`,{method:"PUT",body:form("flow",new Uint8Array(),1n),headers})).status,201);
    const keys=async(method:string,path:string,body:unknown)=>{const response=await fetch(`${app.url}/api/v0/keys${path}`,{method,headers,body:JSON.stringify(body)});assert(response.ok);return await response.json() as {key:{id:string};secret:string};};
    const {key,secret}=await keys("POST","",{name:"a reader",grants:[{relation:"reader",object:"flow:flow"}]});
    const writer=await connect(app.jet,ADMIN),reader=await connect(app.jet,secret);
    const tail=stream(reader,readflow({flow:"flow",tail:true})),got:number[]=[];
    assert.deepEqual(await events((await tail.next()).value!),[],"it says at once that there is nothing");
    for(let from=1;from<=30;from+=3){
      await append(writer,"flow",from,from+2,from===16?500_000:1000);
      while(got.length<from+2)got.push(...await events((await within(tail.next(),"an event",15000)).value!));
    }
    assert.deepEqual(got,upTo(0,30));
    const last=tail.next();
    await keys("PATCH",`/${key.id.replace(/^00/,"0")}`,{grants:[]});
    assert.equal((await within(last,"the refusal",15000)).value!.error?.code,"forbidden");
    assert.equal((await tail.next()).done,true);
    writer.close();reader.close();await f.stop(app.process);
  });
  await scenario("0zgd flow compaction","a compacted Flow keeps what its marker and later events need",async()=>{
    const environment={BASINSYNC_CLEANUP_INTERVAL_MS:"20",BASINSYNC_FLOW_ORDER_MAX_AGE_MS:"50"},app=await served(environment);
    const committed=(viewpoint:bigint,covers:bigint,edges:Edge[]=[])=>covering(app.url,"flow",text.encode(`marker ${viewpoint}`),viewpoint,covers,edges);
    await committed(1n,0n);
    const names=["dropped","retained","leased"],auth=names.map(name=>({auth:[0,0,text.encode(name)] as Edge["auth"]}));
    const nodes=names.map((name,at)=>({...auth[at]!,roots:[0],length:name.length,edges:[]}));
    const reserved=async(at:number[],strength:number)=>parseResponse<HeapResponse>(await reserve(app.url,[[0,"lease",{flow:"flow",strength:level(strength)}]],at.map(n=>nodes[n]!)));
    const links=[...Object.values((await reserved([0,1],7)).results!),...Object.values((await reserved([2],8)).results!)].map(result=>result.actions);
    for(const [at,{write}] of links.entries())assert((await fetch(write!.url,{method:"PUT",headers:write!.headers,body:names[at]!})).ok);
    /** The status of each node's young and old copy. */
    const copies=()=>Promise.all(links.map(async({preview,read})=>[(await get(preview!)).status,(await get(read)).status]));
    const socket=await connect(app.jet);
    await append(socket,"flow",1,2);
    for(const from of [3,5])await append(socket,"flow",from,from+1,1000,level(8));
    // Each retains what it does for good, so both copies of the first two are there for a while.
    await committed(2n,2n,[auth[0]!]);
    await committed(3n,4n,[auth[1]!]);
    await eventually(copies,([dropped,retained])=>dropped![1]===200&&retained![1]===200);
    const compactions=async(url:string,init?:RequestInit)=>{
      const response=await fetch(`${url}/api/v0/compactions${init?"":"?flow=flow"}`,init);
      return {status:response.status,...await parseResponse<{error?:string;latest?:bigint;compaction:Record<"requested"|"viewpoint"|"finished",bigint>&{locked:bigint|null}}>(response)};
    };
    const compact=(viewpoint:bigint)=>compactions(app.url,{method:"POST",headers:{"content-type":"application/json"},body:stringify({flow:"flow",viewpoint})});
    const high=await compact(4n);assert.deepEqual([high.status,high.error,high.latest],[422,"viewpoint_too_high",3n]);
    const asked=await compact(3n);assert.deepEqual([asked.status,asked.compaction.requested],[202,3n]);
    const done={requested:3n,viewpoint:3n,finished:3n,locked:null};
    const finished=(url:string)=>eventually(()=>compactions(url),({compaction})=>compaction.finished===3n,15000);
    assert.deepEqual((await finished(app.url)).compaction,done);
    await eventually(copies,([dropped])=>dropped!.every(status=>status===404));
    const [,retained,leased]=await copies();assert(retained!.includes(200)&&leased!.includes(200));
    assert.equal((await reserved([0],7)).retainers![0]!.code,"lease_too_weak");
    // A reader with only the bucket starts from the latest marker.
    const [flow]=await committedKeys(f.s3,app.bucket,"userspace/flows/flow/"),prefix=flow!.split("/").slice(0,4).join("/");
    const body=async(Key:string)=>{const {Body,Metadata}=await f.s3.send(new GetObjectCommand({Bucket:app.bucket,Key}));return {bytes:await Body!.transformToByteArray(),covers:Metadata!.covers};};
    const markers=await Promise.all((await committedKeys(f.s3,app.bucket,`${prefix}/epilogue/`)).map(body));
    assert.deepEqual(markers.flatMap(({covers})=>covers??[]),["4"]);
    const left:number[]=[];
    for(const key of (await committedKeys(f.s3,app.bucket,`${prefix}/analogue/`)).reverse()){
      const {lowest,start}=fromKey(objectKeys.analogue+key.slice(`${prefix}/analogue/`.length));
      assert.equal(lowest,BigInt(5+left.length));
      left.push(...numbers((await body(key)).bytes.slice(0,start)));
    }
    assert.deepEqual(left,[5,6]);
    socket.close();await f.stop(app.process);
    // Another server has it from the bucket.
    const address=`127.0.0.1:${await freePort()}`,next=await f.server(app.bucket,{BASINSYNC_JET_LISTEN:address,...environment});
    assert.deepEqual((await finished(next.url)).compaction,done);
    const again=await connect(`ws://${address}`),read=(after:number)=>Array.fromAsync(stream(again,readflow({flow:"flow",after})));
    assert.deepEqual((await read(3)).map(reply=>reply.error?.code),["compacted"]);
    assert.deepEqual((await Promise.all((await read(4)).map(events))).flat(),[5,6]);
    again.close();await f.stop(next.process);
  });
  await scenario("0zge flow branching","a branch is read through its source until its first marker",async()=>{
    const environment={BASINSYNC_CLEANUP_INTERVAL_MS:"20",BASINSYNC_FLOW_ORDER_MAX_AGE_MS:"50"},app=await served(environment);
    const committed=(url:string,flow:string,viewpoint:bigint,covers:bigint)=>covering(url,flow,text.encode(`marker ${viewpoint}`),viewpoint,covers);
    const api=async<T>(url:string,path:string,body?:unknown)=>{
      const init=body===undefined?{}:{method:"POST",headers:{"content-type":"application/json"},body:stringify(body)};
      const response=await fetch(`${url}/api/v0/${path}`,init);
      return {status:response.status,...await parseResponse<T&{error?:string}>(response)};
    };
    const compaction=async(url:string)=>(await api<{compaction:unknown}>(url,"compactions?flow=flow")).compaction;
    const reaches=(url:string,expected:unknown)=>eventually(()=>compaction(url),found=>Bun.deepEquals(found,expected),15000);
    let socket=await connect(app.jet);
    const read=async(flow:string,after:number,through:number|null)=>(await Promise.all((await Array.fromAsync(stream(socket,readflow({flow,after,through})))).map(events))).flat();
    await committed(app.url,"flow",1n,0n);
    await append(socket,"flow",1,4);
    await committed(app.url,"flow",2n,2n);await committed(app.url,"flow",3n,4n);
    // What isn't in a BulkOrder yet will be.
    const made=await eventually(()=>api<{origin:Origin}>(app.url,"branches",{destination:"fork",source:"flow",milestone:3n}),({status})=>status===201);
    const origin={source:"flow",viewpoint:2n,milestone:3n,locked:true};
    assert.deepEqual(made.origin,origin);
    assert.equal((await api(app.url,"compactions",{flow:"flow",viewpoint:3n})).status,202);
    await reaches(app.url,{requested:3n,viewpoint:2n,finished:2n,locked:2n});
    await append(socket,"fork",1,2);
    const inherits=async(url:string)=>{
      const found=await epilogueStatus(url,"fork");assert.deepEqual([found.latest,found.origin],[null,origin]);
      const {marker}=await api<{marker:LatestMarker}>(url,"epilogue/marker?flow=flow&viewpoint=0x2");
      assert.deepEqual([marker.viewpoint,marker.covers],[2n,2n]);
      assert.equal(Buffer.from(await latestBlob(marker)).toString(),"marker 2");
      assert.deepEqual([await read("flow",2,3),await read("fork",0,null)],[[3],[1,2]]);
    };
    await inherits(app.url);
    socket.close();await f.stop(app.process);
    // Another server has it from the bucket.
    const address=`127.0.0.1:${await freePort()}`,next=await f.server(app.bucket,{BASINSYNC_JET_LISTEN:address,...environment});
    socket=await connect(`ws://${address}`);await inherits(next.url);
    await committed(next.url,"fork",1n,0n);
    await reaches(next.url,{requested:3n,viewpoint:3n,finished:3n,locked:null});
    assert.deepEqual((await epilogueStatus(next.url,"fork")).origin,{...origin,locked:false});
    assert.equal((await api(next.url,"epilogue/marker?flow=flow&viewpoint=0x2")).error,"compacted");
    assert.deepEqual(await read("fork",0,null),[1,2]);
    socket.close();await f.stop(next.process);
  });
  await scenario("0zge kernel compaction","what both compactions have passed is nowhere, and a server starts without it",async()=>{
    const environment={BASINSYNC_CLEANUP_INTERVAL_MS:"20",BASINSYNC_FLOW_ORDER_MAX_AGE_MS:"50",BASINSYNC_BACKUP_INTERVAL_MS:"0"},app=await served(environment);
    const committed=(url:string,viewpoint:bigint,covers:bigint)=>covering(url,"flow",text.encode(`the ${viewpoint}. marker`),viewpoint,covers);
    let socket=await connect(app.jet);
    await committed(app.url,1n,0n);await append(socket,"flow",1,2);await append(socket,"flow",3,4);await committed(app.url,2n,2n);
    type Progress=Record<"requested"|"through"|"finished",bigint>;
    const api=async(url:string,path:string,body?:unknown)=>{
      const init=body===undefined?{}:{method:"POST",headers:{"content-type":"application/json"},body:stringify(body)};
      const response=await fetch(`${url}/api/v0/compactions${path}`,init);
      return {status:response.status,...await parseResponse<{error?:string;latest?:bigint;compaction:Progress}>(response)};
    };
    const every=async()=>Promise.all((await committedKeys(f.s3,app.bucket,"")).map(async Key=>{
      const {Body}=await f.s3.send(new GetObjectCommand({Bucket:app.bucket,Key}));return [Key,Buffer.from(await Body!.transformToByteArray())] as const;
    }));
    const secrets=[Buffer.from("the 1. marker"),Buffer.alloc(1000,1),Buffer.alloc(1000,2)];
    const left=async()=>{const objects=await every();return secrets.map(secret=>objects.some(([,bytes])=>bytes.includes(secret)));};
    assert.equal((await api(app.url,"",{flow:"flow",viewpoint:2n})).status,202);
    await eventually(()=>api(app.url,"?flow=flow"),({compaction})=>"finished" in compaction&&compaction.finished===2n,15000);
    assert.deepEqual(await left(),[true,true,true]);
    const reservoirs=["basin","jet"] as const,through:Record<string,bigint>={};
    const reached=(url:string,reservoir:string)=>eventually(()=>api(url,`/kernel?reservoir=${reservoir}`),({compaction:{requested,finished}})=>requested>0n&&finished>=requested,15000);
    for(const reservoir of reservoirs){
      const high=await api(app.url,"/kernel",{reservoir,milestone:1n<<40n});
      assert.deepEqual([high.status,high.error],[422,"milestone_too_high"]);
      const asked=await api(app.url,"/kernel",{reservoir,milestone:null});
      assert.equal(asked.status,202);assert(asked.compaction.requested>=high.latest!);
      const {compaction}=await reached(app.url,reservoir);
      assert.equal(compaction.through,compaction.finished);through[reservoir]=compaction.finished;
    }
    assert.deepEqual(await left(),[false,false,false]);
    const objects=await every();
    for(const reservoir of reservoirs){
      const prefix=`kernelspace/${reservoir}/timeline/`,timeline=objects.filter(([key])=>key.startsWith(prefix));
      const evicted=timeline.filter(([,bytes])=>bytes.equals(Buffer.from([0xde,0xad]))).map(([key])=>~unlex(key.slice(prefix.length)));
      assert.deepEqual(evicted.reverse(),upTo(0,Number(through[reservoir])).map(BigInt));
    }
    socket.close();await f.stop(app.process);
    const address=`127.0.0.1:${await freePort()}`,next=await f.server(app.bucket,{BASINSYNC_JET_LISTEN:address,...environment});
    socket=await connect(`ws://${address}`);
    for(const reservoir of reservoirs)assert.equal((await reached(next.url,reservoir)).compaction.finished,through[reservoir]);
    await append(socket,"flow",5,6);await committed(next.url,3n,4n);
    const read=await Array.fromAsync(stream(socket,readflow({flow:"flow",after:2})));
    assert.deepEqual((await Promise.all(read.map(events))).flat(),[3,4,5,6]);
    const {latest}=await epilogueStatus(next.url,"flow");assert.equal(Buffer.from(await latestBlob(latest!)).toString(),"the 3. marker");
    socket.close();await f.stop(next.process);
  });
  await scenario("0zgc heap leases","leases keep nodes, whatever later markers cover",async()=>{
    const app=await served({BASINSYNC_CLEANUP_INTERVAL_MS:"20",BASINSYNC_FLOW_ORDER_MAX_AGE_MS:"50"});
    assert.equal((await commit(app.url,"flow",new Uint8Array(),1n)).status,201);
    const nodes=["used","kept"].map(name=>({roots:[0],auth:[0,0,text.encode(name)] as [number,number,Uint8Array],length:name.length,edges:[]}));
    const lease=(n:number):Retainer=>[0,"lease",{flow:"flow",strength:level(n)}];
    const reserved=async(retainer:Retainer)=>{
      const response=await reserve(app.url,[retainer],nodes);assert.equal(response.status,200);
      return parseResponse<HeapResponse>(response);
    };
    const {results}=await reserved(lease(7));
    const stored=await Promise.all(nodes.map(async(_,at)=>{
      const {write,preview,read}=results![at].actions;
      const put=await fetch(write!.url,{method:"PUT",headers:write!.headers,body:["used","kept"][at]!});assert(put.ok);
      return async()=>(await Promise.all([preview!,read].map(async link=>(await get(link)).status))).includes(200);
    }));
    const [used,kept]=[stored[0]!,stored[1]!],socket=await connect(app.jet);
    await append(socket,"flow",1,2);
    await append(socket,"flow",3,3,1000,level(8));
    // Neither a marker that covers what relied on both, nor its sweep, ends the lease.
    assert((await used())&&(await kept()));
    const second=await covering(app.url,"flow",new Uint8Array(),2n,3n,[{auth:nodes[1]!.auth}]);
    const committed=(await parseResponse<CommitResponse>(second)).timelines.basin.milestone;
    await eventually(()=>epilogueStatus(app.url,"flow"),status=>status.timelines.basin.milestone>committed);
    assert.equal((await epilogueStatus(app.url,"flow")).latest!.covers,3n);
    for(const [covers,error] of [[2n,"covers_too_low"],[4n,"covers_too_high"]] as const){
      const refused=await commit(app.url,"flow",new Uint8Array(),3n,undefined,[],{},covers);assert.equal(refused.status,422);
      const answer=await parseResponse<ApiError&{latest?:bigint}>(refused);assert.deepEqual([answer.error,answer.covers??answer.latest],[error,3n]);
    }
    assert.equal((await reserved(lease(7))).retainers,null);assert((await used())&&(await kept()));
    socket.close();await f.stop(app.process);
  });
}finally{await f.close();}
if(!report())process.exitCode=1;
