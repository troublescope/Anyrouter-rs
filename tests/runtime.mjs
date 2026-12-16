import { test } from 'node:test';
import assert from 'node:assert/strict';
import { Miniflare, convertV4MiniflareOptions } from 'miniflare';
import { resolve } from 'node:path';

const mock = `
const frame = v => 'data: ' + JSON.stringify(v) + '\\n\\n';
export default { async fetch(req) {
  const url = new URL(req.url);
  if (url.pathname === '/token') {
    const form=await req.formData();
    if(form.get('refresh_token')!=='refresh-test') return new Response('bad oauth',{status:400});
    return Response.json({access_token:'oauth-test',expires_in:3600});
  }
  if (url.pathname.endsWith('/models')) return Response.json({data:[{id:'m',context_length:1000000,supported_parameters:['tools']}]});
  const v = await req.json();
  if (url.hostname === 'api.firecrawl.dev') {
    if(req.headers.get('authorization')!=='Bearer firecrawl-test') return new Response('bad auth',{status:401});
    return Response.json({success:true,data:url.pathname.endsWith('/search')?[{url:'https://example.com',title:'Found'}]:{markdown:'Fetched page',metadata:{title:'Example'}}});
  }
  if (url.hostname === 'oauth.example') {
    if(req.headers.get('authorization')!=='Bearer oauth-test' || v.project!=='test-project') return new Response('bad auth',{status:401});
    return Response.json({response:{candidates:[{content:{parts:[{text:'OAuth works'}]},finishReason:'STOP'}],usageMetadata:{promptTokenCount:2,candidatesTokenCount:3}}});
  }
  if (url.hostname === 'fail.example') return new Response('unavailable',{status:503});
  if (url.hostname === 'reject.example') return new Response('invalid',{status:400});
  if (url.hostname === 'malformed.example') return Response.json({choices:[]});
  if (url.pathname.endsWith('/responses')) {
    if (!v.stream) return Response.json({id:'resp_mock',object:'response',model:v.model,status:'completed',output:[],error:null,vendor:v.vendor,previous_response_id:v.previous_response_id});
    return new Response('event: response.created\\ndata: {"type":"response.created"}\\n\\nevent: response.vendor\\ndata: {"type":"response.vendor","signature":"keep"}\\n\\nevent: response.completed\\ndata: {"type":"response.completed"}\\n\\n',{headers:{'content-type':'text/event-stream'}});
  }
  if (url.pathname.endsWith('/messages')) {
    if (!v.stream) return Response.json({id:'msg_mock',type:'message',role:'assistant',model:'m',content:[{type:'text',text:'native'}],stop_reason:'end_turn',usage:{input_tokens:2,output_tokens:1}});
    return new Response('event: message_start\\ndata: {"type":"message_start","message":{"id":"native","usage":{"input_tokens":2}}}\\n\\nevent: content_block_delta\\ndata: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"native"}}\\n\\nevent: message_delta\\ndata: {"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":1}}\\n\\nevent: message_stop\\ndata: {"type":"message_stop"}\\n\\n',{headers:{'content-type':'text/event-stream'}});
  }
  if (v.stream) {
    if (url.hostname === 'empty.example') return new Response(': upstream ping\\n\\n',{headers:{'content-type':'text/event-stream'}});
    const first = frame({id:'test',object:'chat.completion.chunk',model:v.model,choices:[{index:0,delta:{content:'hello',reasoning_content:'think'},finish_reason:null}]});
    const end = frame({id:'test',object:'chat.completion.chunk',choices:[{index:0,delta:{},finish_reason:'stop'}]}) + frame({id:'test',object:'chat.completion.chunk',choices:[],usage:{prompt_tokens:2,completion_tokens:1,total_tokens:3}}) + 'data: [DONE]\\n\\n';
    const encoder = new TextEncoder();
    return new Response(new ReadableStream({async start(c) {
      c.enqueue(encoder.encode(first));
      if (url.hostname === 'broken.example') { await new Promise(r=>setTimeout(r,30)); c.close(); return; }
      if (url.hostname === 'slow.example') await new Promise(r=>setTimeout(r,15100));
      c.enqueue(encoder.encode(end)); c.close();
    }}),{headers:{'content-type':'text/event-stream','connection':'keep-alive'}});
  }
  if (v.tools?.some(t=>t.function?.name==='web_search') && !v.messages.some(m=>m.role==='tool')) return Response.json({id:'search',model:v.model,choices:[{message:{role:'assistant',content:null,tool_calls:[{id:'search-call',type:'function',function:{name:'web_search',arguments:'{"query":"example"}'}}]},finish_reason:'tool_calls'}]});
  return Response.json({id:'test',object:'chat.completion',model:v.model,choices:[{index:0,message:{role:'assistant',content:'hello',vendor:v.vendor,received_model:v.model,tool_result:v.messages?.find(m=>m.role==='tool')?.content},finish_reason:'stop'}],usage:{prompt_tokens:2,completion_tokens:1,total_tokens:3}});
}}`;

const provider = (id, host, type='openai_compat') => ({id,type,base_url:`https://${host}/v1`,keys:[{id:'k',secret:'UPSTREAM_KEY'}],models:[{id:'m',capabilities:{context:1000000,vision:true,tools:true}}]});
const config = {
  config_version: 1,
  providers: [provider('good','good.example'),provider('fail','fail.example'),provider('empty','empty.example'),provider('broken','broken.example'),provider('reject','reject.example'),provider('claude','claude.example','anthropic'),provider('slow','slow.example'),provider('responses','responses.example','openai_responses'),provider('malformed','malformed.example'),{...provider('oauth','oauth.example','antigravity'),keys:[],oauth:{token_url:'https://oauth.example/token',client_id_secret:'OAUTH_CLIENT',refresh_token_secret:'OAUTH_REFRESH',project:'test-project'}}],
  combos: { fallback:['fail/m','good/m'], premature:['empty/m','good/m'], committed:['broken/m','good/m'], bad:['reject/m','good/m'], malformed:['malformed/m','good/m'] },
  aliases: {fast:'good/m'},
  gateway_keys:[{id:'g',label:'test',secret:'GATEWAY_KEY',rate_limit:200,token_saver:true}]
};

test('WASM gateway in workerd', async t => {
  const mf = new Miniflare(convertV4MiniflareOptions({workers:[{
    name:'gateway',modulesRoot:resolve('build'),modules:[{type:'ESModule',path:resolve('build/index.js')},{type:'CompiledWasm',path:resolve('build/index_bg.wasm')}],
    compatibilityDate:'2026-12-16',kvNamespaces:['CONFIG'],bindings:{ADMIN_KEY:'admin-test',GATEWAY_KEY:'gateway-test',UPSTREAM_KEY:'upstream-test',FIRECRAWL_API_KEY:'firecrawl-test',OAUTH_CLIENT:'client-test',OAUTH_REFRESH:'refresh-test'},outboundService:'mock'
  },{name:'mock',modules:true,script:mock,compatibilityDate:'2026-12-16'}]}));
  t.after(()=>mf.dispose());
  const kv = await mf.getKVNamespace('CONFIG');
  await kv.put('config',JSON.stringify(config));
  const call = (path, body, headers={}) => mf.dispatchFetch(`https://gateway.example${path}`,{method:body===undefined?'GET':'POST',headers:{authorization:'Bearer gateway-test','content-type':'application/json',...headers},body:body===undefined?undefined:JSON.stringify(body)});
  const chat = (model,stream=false) => ({model,stream,messages:[{role:'user',content:'hi'}]});

  await t.test('health, CORS and protocol auth errors',async()=>{
    const health=await mf.dispatchFetch('https://gateway.example/health');assert.equal(health.status,200);
    const preflight=await mf.dispatchFetch('https://gateway.example/v1/messages',{method:'OPTIONS',headers:{'access-control-request-headers':'authorization,x-api-key'}});assert.equal(preflight.status,204);assert.equal(preflight.headers.get('access-control-allow-origin'),'*');
    const denied=await mf.dispatchFetch('https://gateway.example/v1/messages',{method:'POST',body:'{}'});assert.equal(denied.status,401);assert.equal((await denied.json()).type,'error');
  });
  await t.test('x-api-key and pass-through extension',async()=>{
    const r=await mf.dispatchFetch('https://gateway.example/v1/chat/completions',{method:'POST',headers:{'x-api-key':'gateway-test','content-type':'application/json'},body:JSON.stringify({...chat('fast'),vendor:{x:1}})});
    const v=await r.json();assert.equal(r.status,200,JSON.stringify(v));assert.equal(r.headers.get('x-anyrouter-provider'),'good');assert.deepEqual(v.choices[0].message.vendor,{x:1});assert.equal(v.choices[0].message.received_model,'m');
  });
  await t.test('HTTP fallback and nonretryable status',async()=>{
    const r=await call('/v1/chat/completions',chat('fallback'));assert.equal(r.status,200);assert.equal(r.headers.get('x-anyrouter-provider'),'good');await r.text();
    const bad=await call('/v1/chat/completions',chat('bad'));assert.equal(bad.status,400);await bad.text();
  });
  await t.test('SSE fallback before output and no fallback after output',async()=>{
    const r=await call('/v1/chat/completions',chat('premature',true));assert.equal(r.headers.get('x-anyrouter-provider'),'good');const s=await r.text();assert.match(s,/reasoning_content/);assert.match(s,/"total_tokens":3/);assert.ok(s.endsWith('data: [DONE]\n\n'));assert.equal(r.headers.get('connection'),null);
    const broken=await call('/v1/chat/completions',chat('committed',true));assert.equal(broken.headers.get('x-anyrouter-provider'),'broken');const b=await broken.text();assert.match(b,/hello/);assert.match(b,/stream_incomplete/);assert.ok(!b.includes('[DONE]'));
  });
  await t.test('Messages and Responses translated streams',async()=>{
    const messages=await call('/v1/messages',{model:'good/m',max_tokens:20,stream:true,messages:[{role:'user',content:'hi'}]});assert.equal(messages.status,200);assert.match(await messages.text(),/event: message_stop/);
    const responses=await call('/v1/responses',{model:'good/m',input:'hi',stream:true});assert.equal(responses.status,200);const text=await responses.text();assert.match(text,/response.completed/);assert.match(text,/reasoning_summary_text.delta/);
    const native=await call('/v1/messages',{model:'claude/m',max_tokens:20,stream:true,messages:[{role:'user',content:'hi'}]});assert.equal(native.status,200);assert.match(await native.text(),/"id":"native"/);
  });
  await t.test('models filters, count tokens, setup and skill',async()=>{
    const models=await call('/v1/models?tools=true&provider=good&sort=context');const v=await models.json();assert.ok(v.data.some(m=>m.id==='good/m'));assert.ok(v.data.every(m=>m.capabilities.tools===true));
    const count=await call('/v1/messages/count_tokens',{model:'good/m',messages:[{role:'user',content:'12345678'}]});assert.equal((await count.json()).input_tokens,2);
    const setup=await mf.dispatchFetch('https://gateway.example/agent-setup/codex');assert.match(await setup.text(),/wire_api = "responses"/);
    const skill=await mf.dispatchFetch('https://gateway.example/skills/anyrouter-webfetch');assert.match(await skill.text(),/https:\/\/gateway.example\/v1\/webfetch/);
  });
  await t.test('native Responses preserves state and vendor frames; malformed translation returns 502',async()=>{
    const r=await call('/v1/responses',{model:'responses/m',input:'hi',previous_response_id:'resp_old',vendor:{signature:'keep'}});
    assert.equal(r.status,200);const v=await r.json();assert.equal(v.previous_response_id,'resp_old');assert.equal(v.vendor.signature,'keep');
    const s=await call('/v1/responses',{model:'responses/m',input:'hi',stream:true});assert.equal(s.status,200);assert.match(await s.text(),/"signature":"keep"/);
    const bad=await call('/v1/messages',{model:'malformed/m',max_tokens:10,messages:[{role:'user',content:'hi'}]});assert.equal(bad.status,502);await bad.text();
    const fallback=await call('/v1/messages',{model:'malformed',max_tokens:10,messages:[{role:'user',content:'hi'}]});assert.equal(fallback.status,200);assert.equal(fallback.headers.get('x-anyrouter-provider'),'good');await fallback.text();
  });
  await t.test('OAuth refresh, Firecrawl and automatic search continuation',async()=>{
    const oauth=await call('/v1/chat/completions',chat('oauth/m'));assert.equal(oauth.status,200);assert.equal((await oauth.json()).choices[0].message.content,'OAuth works');
    const fetched=await call('/v1/webfetch',{url:'https://example.com'});assert.equal(fetched.status,200);assert.equal((await fetched.json()).markdown,'Fetched page');
    const blocked=await call('/v1/webfetch',{url:'http://127.0.0.1'});assert.equal(blocked.status,400);await blocked.text();
    const searched=await call('/v1/chat/completions',{...chat('good/m'),search:'auto'});assert.equal(searched.status,200);assert.match((await searched.json()).choices[0].message.tool_result,/Found/);
  });
  await t.test('admin CRUD, export/import, version conflict and validation',async()=>{
    const denied=await call('/admin/providers',{});assert.equal(denied.status,401);await denied.text();
    const created=await call('/admin/providers',provider('new','new.example'),{authorization:'Bearer admin-test'});assert.equal(created.status,200);await created.text();
    const list=await call('/admin/providers',undefined,{authorization:'Bearer admin-test'});const version=list.headers.get('x-config-version');assert.ok((await list.json()).some(p=>p.id==='new'));
    const invalid=await call('/admin/providers',{id:'bad',type:'openai_compat',base_url:'http://localhost'},{authorization:'Bearer admin-test'});assert.equal(invalid.status,400);await invalid.text();
    const conflict=await call('/admin/import',config,{authorization:'Bearer admin-test','x-config-version':'0'});assert.equal(conflict.status,409);await conflict.text();
    const exported=await call('/admin/export',undefined,{authorization:'Bearer admin-test'});const backup=await exported.json();assert.ok(backup.config_version>=Number(version));
    const restored=await call('/admin/import',backup,{authorization:'Bearer admin-test'});assert.equal(restored.status,200);await restored.text();
    const sync=await call('/admin/providers/new/sync-models',{}, {authorization:'Bearer admin-test'});assert.equal(sync.status,200);assert.equal((await sync.json()).models,1);
  });
  await t.test('large native body and auth before semaphore',async()=>{
    const large={...chat('good/m'),messages:[{role:'user',content:'x'.repeat(800000)}]};
    const unauthorized=await call('/v1/chat/completions',large,{authorization:'Bearer wrong'});assert.equal(unauthorized.status,401);await unauthorized.text();
    const r=await call('/v1/chat/completions',large);assert.equal(r.status,200);await r.text();
    const off=await call('/v1/chat/completions',{...large,search:'off'});assert.equal(off.status,200);await off.text();
    const invalid=await call('/v1/chat/completions',{...large,max_tokens:-1});assert.equal(invalid.status,400);await invalid.text();
    const role=await call('/v1/chat/completions',{...large,messages:[{role:'invalid',content:'x'.repeat(800000)}]});assert.equal(role.status,400);await role.text();
    const oversized=await call('/v1/chat/completions',{...large,messages:[{role:'user',content:'x'.repeat(1048576)}]});assert.equal(oversized.status,413);await oversized.text();
  });
  await t.test('heartbeat after output while upstream waits',async()=>{
    const r=await call('/v1/chat/completions',chat('slow/m',true));assert.equal(r.status,200);const text=await r.text();assert.match(text,/: keep-alive\n\n/);assert.ok(text.endsWith('data: [DONE]\n\n'));
  });
});
