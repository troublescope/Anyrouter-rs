import { test } from 'node:test';
import assert from 'node:assert/strict';
import { Miniflare, convertV4MiniflareOptions } from 'miniflare';
import { resolve } from 'node:path';
import { readFileSync, readdirSync } from 'node:fs';
import { webcrypto, createHash } from 'node:crypto';

const mock = `
const frame = v => 'data: ' + JSON.stringify(v) + '\\n\\n';
let freepiAttempts = {}; let freepiResetSeen = false;
export default { async fetch(req) {
  const url = new URL(req.url);
  if (url.hostname === 'encrypted.example') {
    const token = req.headers.get('authorization');
    if (token !== 'Bearer stored-provider-1234' && token !== 'Bearer upstream-test') return new Response('bad credential',{status:401});
    if (!url.pathname.endsWith('/models')) return Response.json({id:'key-test',choices:[{index:0,message:{role:'assistant',content:token === 'Bearer upstream-test' ? 'binding' : 'encrypted'},finish_reason:'stop'}]});
  }
  if (url.pathname === '/token') {
    const form=await req.formData();
    if(form.get('refresh_token')!=='refresh-test') return new Response('bad oauth',{status:400});
    return Response.json({access_token:'oauth-test',expires_in:3600});
  }
  if (url.pathname.endsWith('/models')) return Response.json({data:[{id:'m',context_length:1000000,supported_parameters:['tools']}]});
  if (url.pathname.endsWith('/session/reset')) { freepiResetSeen = true; return new Response(null,{status:204}); }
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
  if (url.pathname.endsWith('/completions') && !url.pathname.endsWith('/chat/completions')) {
    if (v.stream) {
      if (url.hostname === 'empty.example') return new Response(': upstream ping\\n\\n',{headers:{'content-type':'text/event-stream'}});
      const first = frame({id:'cmpl_test',object:'text_completion',model:v.model,created:1,choices:[{index:0,text:'hello',finish_reason:null}]});
      const end = frame({id:'cmpl_test',object:'text_completion',model:v.model,choices:[{index:0,text:'',finish_reason:'stop'}]}) + frame({id:'cmpl_test',object:'text_completion',model:v.model,choices:[],usage:{prompt_tokens:2,completion_tokens:1,total_tokens:3}}) + 'data: [DONE]\\n\\n';
      const encoder = new TextEncoder();
      return new Response(new ReadableStream({async start(c) {
        c.enqueue(encoder.encode(first));
        if (url.hostname === 'broken.example') { await new Promise(r=>setTimeout(r,30)); c.close(); return; }
        c.enqueue(encoder.encode(end)); c.close();
      }}),{headers:{'content-type':'text/event-stream','connection':'keep-alive'}});
    }
    return Response.json({id:'cmpl_test',object:'text_completion',model:v.model,created:1,choices:[{index:0,text:'hello',finish_reason:'stop'}],usage:{prompt_tokens:2,completion_tokens:1,total_tokens:3},received_model:v.model,prompt:v.prompt,vendor:v.vendor});
  }
  if (url.pathname.endsWith('/embeddings')) return Response.json({object:'list',model:v.model,data:[{object:'embedding',index:0,embedding:[0.1,0.2]}],usage:{prompt_tokens:2,total_tokens:2},received_model:v.model,input:v.input,vendor:v.vendor});
  if (url.pathname.endsWith('/images/generations')) return Response.json({created:1,model:v.model,data:[{url:'https://example.com/i.png',b64_json:'aGVsbG8=',revised_prompt:v.prompt}],received_model:v.model,prompt:v.prompt,vendor:v.vendor});
  if (url.pathname.endsWith('/responses')) {
    if (url.hostname === 'jarvis.example' && v.input?.some?.(i=>i.content==='large-forced-stream')) {
      const frames = 'event: response.created\\ndata: {"type":"response.created","response":{"id":"large"}}\\n\\n' + Array.from({length:6000},()=>frame({type:'response.output_text.delta',delta:'x'.repeat(100)})).join('') + frame({type:'response.completed',response:{usage:{input_tokens:1,output_tokens:1}}});
      return new Response(frames,{headers:{'content-type':'text/event-stream'}});
    }
    if (url.hostname === 'jarvis.example' && !v.stream) return Response.json({error:{message:'streaming required'}},{status:400});
    if (!v.stream) { const inputText = typeof v.input==='string' ? v.input : (v.input||[]).map(i=>typeof i.content==='string'?i.content:'').join(''); return Response.json({id:'resp_mock',object:'response',model:v.model,status:'completed',output:[...(inputText?[{type:'message',id:'msg_mock',role:'assistant',status:'completed',content:[{type:'output_text',text:'resp:'+inputText,annotations:[]}]}]:[]),...(url.hostname==='xingchi.example'?[{type:'reasoning',summary:[{type:'summary_text',text:'store='+v.store+' ua='+req.headers.get('user-agent')}]}]:[])],error:null,vendor:v.vendor,previous_response_id:v.previous_response_id}); }
    return new Response('event: response.created\\ndata: {"type":"response.created"}\\n\\nevent: response.output_text.delta\\ndata: {"type":"response.output_text.delta","delta":"hello"}\\n\\nevent: response.vendor\\ndata: {"type":"response.vendor","signature":"keep"}\\n\\nevent: response.completed\\ndata: {"type":"response.completed"}\\n\\n',{headers:{'content-type':'text/event-stream'}});
  }
  if (url.pathname.endsWith('/messages')) {
    if (!v.stream) { const promptText=(v.messages||[]).flatMap(m=>Array.isArray(m.content)?m.content.filter(b=>b.type==='text').map(b=>b.text):(typeof m.content==='string'?[m.content]:[])).join(''); return Response.json({id:'msg_mock',type:'message',role:'assistant',model:'m',content:[{type:'text',text:'native:'+promptText}],stop_reason:'end_turn',usage:{input_tokens:2,output_tokens:1}}); }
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
  if (url.hostname === 'agentrouter.example' && v.model === 'claude-x') return Response.json({error:{message:'This model requires the /v1/responses endpoint'}},{status:400});
  if (url.hostname === 'freepi.example' && v.model === 'concurrent-m') { freepiAttempts[v.model] = (freepiAttempts[v.model]||0)+1; if (freepiAttempts[v.model] === 1) return Response.json({error:{message:'concurrent_session: account busy'}},{status:409}); }
  return Response.json({id:'test',object:'chat.completion',model:v.model,choices:[{index:0,message:{role:'assistant',content:'hello',vendor:v.vendor,received_model:v.model,...(url.hostname==='agentrouter.example'?{reasoning:'think2'}:{}),tool_result:v.messages?.find(m=>m.role==='tool')?.content},finish_reason:'stop'}],usage:{prompt_tokens:2,completion_tokens:1,total_tokens:3},...(url.hostname==='freepi.example'?{freepi_session:req.headers.get('x-session-id'),freepi_turn:req.headers.get('x-turn-id'),freepi_version:req.headers.get('x-client-version'),freepi_reset_seen:freepiResetSeen}:{})});
}}`;

const provider = (id, host, type='openai_compat') => ({id,type,base_url:`https://${host}/v1`,keys:[{id:'k',secret:'UPSTREAM_KEY'}],models:[{id:'m',capabilities:{context:1000000,vision:true,tools:true}},{id:'emb',capabilities:{embeddings:true}},{id:'img',capabilities:{imageGen:true}}]});
const config = {
  config_version: 1,
  providers: [provider('good','good.example'),provider('fail','fail.example'),provider('empty','empty.example'),provider('broken','broken.example'),provider('reject','reject.example'),provider('claude','claude.example','anthropic'),provider('slow','slow.example'),provider('responses','responses.example','openai_responses'),provider('malformed','malformed.example'),provider('xingchi','xingchi.example','xingchi'),provider('jarvis','jarvis.example','jarvis'),{...provider('agentrouter','agentrouter.example','agentrouter'),models:[{id:'m',capabilities:{context:1000000,tools:true}},{id:'gpt-x',capabilities:{tools:true}},{id:'claude-x'}]},{...provider('freepi','freepi.example','freepi'),models:[{id:'m',capabilities:{context:1000000,tools:true}},{id:'concurrent-m'}]},{...provider('oauth','oauth.example','antigravity'),keys:[],oauth:{token_url:'https://oauth.example/token',client_id_secret:'OAUTH_CLIENT',refresh_token_secret:'OAUTH_REFRESH',project:'test-project'}}],
  combos: { fallback:['fail/m','good/m'], premature:['empty/m','good/m'], committed:['broken/m','good/m'], bad:['reject/m','good/m'], malformed:['malformed/m','good/m'], 'tpl-fallback':['fail/m','claude/m'], 'emb-fallback':['fail/emb','good/emb'], 'img-fallback':['fail/img','good/img'], rr:['good/m','claude/m'] },
  combo_strategies: { rr:'round_robin' },
  aliases: {fast:'good/m'},
  gateway_keys:[{id:'g',label:'test',secret:'GATEWAY_KEY',rate_limit:200,token_saver:true},{id:'limited',label:'limited',secret:'GATEWAY_KEY2',rate_limit:2,allowed_models:['good/m'],token_saver:true}]
};

// Apply the real migration so the tests cannot drift from the deployed schema.
// exec() splits on newlines here, so run each statement with prepare() instead.
const d1For = async mf => {
  const d1 = await mf.getD1Database('DB');
  const dir = resolve('migrations');
  for (const file of readdirSync(dir).filter(name => name.endsWith('.sql')).sort()) {
    const sql = readFileSync(resolve(dir, file), 'utf8');
    for (const statement of sql.split(';').map(s => s.trim()).filter(Boolean)) await d1.prepare(statement).run();
  }
  return d1;
};

test('encryption secret validation preserves binding-only configurations', async t => {
  const value='stored-provider-1234';
  const nonce=webcrypto.getRandomValues(new Uint8Array(12));
  const key=await webcrypto.subtle.importKey('raw',Buffer.alloc(32,7),'AES-GCM',false,['encrypt']);
  const ciphertext=await webcrypto.subtle.encrypt({name:'AES-GCM',iv:nonce,additionalData:Buffer.from('anyrouter:provider-key:v1:secure:k'),tagLength:128},key,Buffer.from(value));
  const stored=[{label:'k',enabled:true,masked:'********1234',nonce:Buffer.from(nonce).toString('base64'),ciphertext:Buffer.from(ciphertext).toString('base64')}];
  for (const [name,secret] of [['missing',undefined],['malformed','not-base64'],['wrong length',Buffer.alloc(16,7).toString('base64')],['wrong key',Buffer.alloc(32,8).toString('base64')]]) {
    await t.test(name,async()=>{
      const mf=new Miniflare(convertV4MiniflareOptions({workers:[{
        name:'gateway',modulesRoot:resolve('build'),modules:[{type:'ESModule',path:resolve('build/index.js')},{type:'CompiledWasm',path:resolve('build/index_bg.wasm')}],
        compatibilityDate:'2026-12-16',kvNamespaces:['CONFIG'],d1Databases:['DB'],bindings:{ADMIN_KEY:'admin-test',GATEWAY_KEY:'gateway-test',UPSTREAM_KEY:'upstream-test',...(secret===undefined?{}:{ENCRYPTION_KEY:secret})},outboundService:'mock'
      },{name:'mock',modules:true,script:mock,compatibilityDate:'2026-12-16'}]}));
      try {
        const kv=await mf.getKVNamespace('CONFIG');const d1=await d1For(mf);
        await kv.put('config',JSON.stringify({...config,providers:[provider('secure','encrypted.example')],gateway_keys:[config.gateway_keys[0]],aliases:{},combos:{},combo_strategies:{}}));
        const request=()=>mf.dispatchFetch('https://gateway.example/v1/chat/completions',{method:'POST',headers:{authorization:'Bearer gateway-test','content-type':'application/json'},body:JSON.stringify({model:'secure/m',messages:[{role:'user',content:'hi'}]})});
        const legacy=await request();assert.equal(legacy.status,200);assert.equal((await legacy.json()).choices[0].message.content,'binding');
        if (name!=='wrong key') {
          const added=await mf.dispatchFetch('https://gateway.example/admin/providers/secure/keys',{method:'POST',headers:{authorization:'Bearer admin-test','content-type':'application/json'},body:JSON.stringify({label:'k',value})});
          assert.equal(added.status,503);const error=await added.text();assert.ok(!error.includes(value));if(secret) assert.ok(!error.includes(secret));
          assert.equal((await d1.prepare('SELECT COUNT(*) AS n FROM provider_keys WHERE provider = ?').bind('secure').first()).n,0);
        }
        for (const k of stored) await d1.prepare('INSERT OR REPLACE INTO provider_keys (provider,label,enabled,masked,nonce,ciphertext,updated_at) VALUES (?,?,?,?,?,?,?)').bind('secure',k.label,k.enabled?1:0,k.masked,k.nonce,k.ciphertext,Date.now()).run();
        // An admin change invalidates the cached negative result without decrypting it.
        const changed=await mf.dispatchFetch('https://gateway.example/admin/providers/secure/keys/k',{method:'PATCH',headers:{authorization:'Bearer admin-test','content-type':'application/json'},body:'{"enabled":true}'});
        assert.equal(changed.status,200);await changed.text();
        const failed=await request();assert.equal(failed.status,503);assert.ok(!(await failed.text()).includes(value));
        if(name==='missing') {
          await d1.prepare("UPDATE provider_keys SET ciphertext = ? WHERE provider = 'secure' AND label = 'k'").bind('A'.repeat(5501)).run();
          const oversized=await request();assert.equal(oversized.status,503);await oversized.text();
        }
      } finally { await mf.dispose(); }
    });
  }
});

test('admin UI is public, hardened and storage-free', async () => {
  // Deliberately no KV and no D1 binding: any storage read or write would fail the
  // request, so a 200 here is proof that the page performs zero D1 and zero KV calls.
  const mf = new Miniflare(convertV4MiniflareOptions({workers:[{
    name:'gateway',modulesRoot:resolve('build'),modules:[{type:'ESModule',path:resolve('build/index.js')},{type:'CompiledWasm',path:resolve('build/index_bg.wasm')}],
    compatibilityDate:'2026-12-16',bindings:{ADMIN_KEY:'admin-test',GATEWAY_KEY:'gateway-test'}
  }]}));
  try {
    const page = await mf.dispatchFetch('https://gateway.example/admin/ui');
    assert.equal(page.status,200);
    assert.equal(page.headers.get('content-type'),'text/html; charset=utf-8');
    const csp = page.headers.get('content-security-policy');
    for (const directive of ["default-src 'none'","script-src 'self' 'unsafe-inline'","style-src 'self' 'unsafe-inline'","connect-src 'self'","frame-ancestors 'none'","base-uri 'none'","form-action 'none'"]) assert.ok(csp.includes(directive),directive);
    assert.equal(page.headers.get('x-frame-options'),'DENY');
    assert.equal(page.headers.get('x-content-type-options'),'nosniff');
    assert.equal(page.headers.get('referrer-policy'),'no-referrer');
    assert.equal(page.headers.get('cache-control'),'public, max-age=3600');
    assert.equal(page.headers.get('access-control-allow-origin'),null);
    const html = await page.text();
    assert.ok(html.startsWith('<!doctype html>'));
    assert.ok(html.length < 20 * 1024);
    assert.ok(!html.includes('http://') && !html.includes('https://'));
    for (const method of ['POST','PUT','PATCH','DELETE']) {
      const denied = await mf.dispatchFetch('https://gateway.example/admin/ui',{method,headers:{'content-type':'application/json'},body:method==='DELETE'?undefined:'{}'});
      assert.equal(denied.status,405,method);
      await denied.text();
    }
    // Every endpoint the page calls still requires ADMIN_KEY; a gateway key is not enough.
    const value='stored-provider-1234';
    for (const [method,path] of [['GET','/admin/providers'],['GET','/admin/providers/good/keys'],['POST','/admin/providers/good/keys'],['PATCH','/admin/providers/good/keys/primary'],['DELETE','/admin/providers/good/keys/primary']]) {
      const denied = await mf.dispatchFetch(`https://gateway.example${path}`,{method,headers:{authorization:'Bearer gateway-test','content-type':'application/json'},body:['POST','PATCH'].includes(method)?JSON.stringify({label:'primary',value,enabled:true}):undefined});
      assert.equal(denied.status,401,`${method} ${path}`);
      assert.ok(!(await denied.text()).includes(value));
    }
  } finally { await mf.dispose(); }
});

test('WASM gateway in workerd', async t => {
  const mf = new Miniflare(convertV4MiniflareOptions({workers:[{
    name:'gateway',modulesRoot:resolve('build'),modules:[{type:'ESModule',path:resolve('build/index.js')},{type:'CompiledWasm',path:resolve('build/index_bg.wasm')}],
    compatibilityDate:'2026-12-16',kvNamespaces:['CONFIG'],d1Databases:['DB'],bindings:{ADMIN_KEY:'admin-test',GATEWAY_KEY:'gateway-test',GATEWAY_KEY2:'gateway-two',UPSTREAM_KEY:'upstream-test',FIRECRAWL_API_KEY:'firecrawl-test',OAUTH_CLIENT:'client-test',OAUTH_REFRESH:'refresh-test',ENCRYPTION_KEY:Buffer.alloc(32,7).toString('base64')},outboundService:'mock'
  },{name:'mock',modules:true,script:mock,compatibilityDate:'2026-12-16'}]}));
  t.after(()=>mf.dispose());
  const kv = await mf.getKVNamespace('CONFIG');
  const d1 = await d1For(mf);
  await kv.put('config',JSON.stringify(config));
  const call = (path, body, headers={}) => mf.dispatchFetch(`https://gateway.example${path}`,{method:body===undefined?'GET':'POST',headers:{authorization:'Bearer gateway-test','content-type':'application/json',...headers},body:body===undefined?undefined:JSON.stringify(body)});
  // Early rejection can close the upload socket; keep these requests out of the shared pool.
  const callRetry = async (path, body, headers={}) => { let last; for (let i=0;i<3;i++) { try { return await call(path,body,{'connection':'close',...headers}); } catch (e) { last=e; } } throw last; };
  const chat = (model,stream=false) => ({model,stream,messages:[{role:'user',content:'hi'}]});

  await t.test('health, CORS and protocol auth errors',async()=>{
    const health=await mf.dispatchFetch('https://gateway.example/health');assert.equal(health.status,200);
    const preflight=await mf.dispatchFetch('https://gateway.example/v1/messages',{method:'OPTIONS',headers:{'access-control-request-headers':'authorization,x-api-key'}});assert.equal(preflight.status,204);assert.equal(preflight.headers.get('access-control-allow-origin'),'*');
    const denied=await mf.dispatchFetch('https://gateway.example/v1/messages',{method:'POST',body:'{}'});assert.equal(denied.status,401);assert.equal((await denied.json()).type,'error');
  });
  await t.test('admin UI is served from memory and leaves storage untouched',async()=>{
    const before=await kv.get('config');
    const count=async()=>(await d1.prepare('SELECT COUNT(*) AS n FROM provider_keys').first()).n;
    const keys=await count();
    const page=await mf.dispatchFetch('https://gateway.example/admin/ui');
    assert.equal(page.status,200);await page.text();
    assert.equal(await kv.get('config'),before);
    assert.equal(await count(),keys);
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
    const getNew=async()=>{const r=await call('/admin/providers/new',undefined,{authorization:'Bearer admin-test'});assert.equal(r.status,200);return r.json();};
    const patchNew=(body)=>mf.dispatchFetch('https://gateway.example/admin/providers/new',{method:'PATCH',headers:{authorization:'Bearer admin-test','content-type':'application/json'},body:JSON.stringify(body)});
    let newProvider=await getNew();assert.equal(newProvider.models.length,1);assert.equal(newProvider.models[0].enabled,true);const newModelId=newProvider.models[0].id;
    const disabledModel=await patchNew({models:newProvider.models.map(m=>({...m,enabled:false}))});assert.equal(disabledModel.status,200);await disabledModel.text();
    const hiddenModel=await call('/v1/models?provider=new');assert.ok(!(await hiddenModel.json()).data.some(m=>m.id==='new/'+newModelId));
    const blockedModel=await call('/v1/chat/completions',chat('new/'+newModelId));assert.equal(blockedModel.status,503);await blockedModel.text();
    const resync=await call('/admin/providers/new/sync-models',{}, {authorization:'Bearer admin-test'});assert.equal(resync.status,200);await resync.text();
    newProvider=await getNew();assert.equal(newProvider.models[0].id,newModelId);assert.equal(newProvider.models[0].enabled,false);
    const enabledModel=await patchNew({models:newProvider.models.map(m=>({...m,enabled:true}))});assert.equal(enabledModel.status,200);await enabledModel.text();
    const visibleModel=await call('/v1/models?provider=new');assert.ok((await visibleModel.json()).data.some(m=>m.id==='new/'+newModelId));
  });
  await t.test('admin gateway client keys: show once, policy, lifecycle, D1 hash-only',async()=>{
    const headers={authorization:'Bearer admin-test','content-type':'application/json'};
    const admin=(method,path,body)=>mf.dispatchFetch(`https://gateway.example${path}`,{method,headers,body:body===undefined?undefined:JSON.stringify(body)});
    const gateway=(key,path='/v1/models')=>mf.dispatchFetch(`https://gateway.example${path}`,{headers:{authorization:'Bearer '+key}});
    // Admin endpoints reject missing/gateway credentials before touching D1.
    for (const [method,path,body] of [['GET','/admin/gateway-keys',undefined],['POST','/admin/gateway-keys',{label:'denied',policy:'g'}],['PATCH','/admin/gateway-keys/1',{enabled:false}],['DELETE','/admin/gateway-keys/1',undefined],['POST','/admin/gateway-keys/1/rotate',{}],['POST','/admin/gateway-keys/bulk-delete',{ids:[1]}]]) {
      for (const auth of [undefined,'Bearer gateway-test']) {
        const denied=await mf.dispatchFetch(`https://gateway.example${path}`,{method,headers:{...(auth?{authorization:auth}:{}),'content-type':'application/json'},body:body===undefined?undefined:JSON.stringify(body)});
        assert.equal(denied.status,401,`${method} ${path}`);
        const text=await denied.text();assert.ok(!text.includes('admin-test'));
      }
    }
    // GATEWAY_KEY env fallback still authenticates.
    const fallback=await mf.dispatchFetch('https://gateway.example/v1/models',{headers:{authorization:'Bearer gateway-test'}});assert.equal(fallback.status,200);await fallback.text();
    const created=await admin('POST','/admin/gateway-keys',{label:'client-a',policy:'g'});
    assert.equal(created.status,201);const body=await created.json();
    const key=body.key;assert.match(key,/^ar-[A-Za-z0-9_-]{43}$/);
    assert.equal(body.label,'client-a');assert.equal(body.policy,'g');assert.equal(body.prefix,key.slice(0,8));assert.equal(body.enabled,true);assert.equal(body.expires_at,null);
    assert.ok(!JSON.stringify(body).includes('key_hash'));
    const listed=await admin('GET','/admin/gateway-keys');assert.equal(listed.status,200);const list=await listed.json();
    const row=list.find(item=>item.label==='client-a');assert.ok(row);assert.equal(row.prefix,key.slice(0,8));assert.equal(row.policy,'g');
    assert.ok(!('key_hash' in row));assert.ok(!JSON.stringify(list).includes(key));assert.ok(!JSON.stringify(list).includes('key_hash'));
    const single=await admin('GET',`/admin/gateway-keys/${body.id}`);assert.equal(single.status,200);assert.ok(!(await single.text()).includes(key));
    const models=await gateway(key);assert.equal(models.status,200);const modelData=await models.json();assert.ok(modelData.data.some(m=>m.id==='good/m'));
    const stored=(await d1.prepare('SELECT * FROM gateway_keys WHERE label = ?').bind('client-a').all()).results;
    assert.equal(stored.length,1);
    assert.equal(stored[0].key_hash,createHash('sha256').update(key).digest('hex'));
    assert.equal(stored[0].prefix,key.slice(0,8));
    const tables=(await d1.prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' AND name NOT LIKE '_cf_%'").all()).results;
    let dump='';
    for (const table of tables) {
      const rows=await d1.prepare(`SELECT * FROM "${table.name.replaceAll('"','""')}"`).all();
      dump+=JSON.stringify(rows.results);
    }
    assert.ok(tables.some(table=>table.name==='gateway_keys'));
    assert.ok(!dump.includes(key));assert.ok(!JSON.stringify(stored).includes(key));
    // Validation and duplicate labels do not echo secrets.
    const dup=await admin('POST','/admin/gateway-keys',{label:'client-a',policy:'g'});assert.equal(dup.status,409);assert.ok(!(await dup.text()).includes(key));
    const badPolicy=await admin('POST','/admin/gateway-keys',{label:'client-bad',policy:'missing'});assert.equal(badPolicy.status,400);await badPolicy.text();
    const badLabel=await admin('POST','/admin/gateway-keys',{label:'bad label',policy:'g'});assert.equal(badLabel.status,400);await badLabel.text();
    // Policy from config applies to the D1 key.
    const limited=await admin('POST','/admin/gateway-keys',{label:'client-limited',policy:'limited'});assert.equal(limited.status,201);const limitedBody=await limited.json();
    const limitedModels=await gateway(limitedBody.key);assert.equal(limitedModels.status,200);const limitedData=await limitedModels.json();
    assert.ok(limitedData.data.some(m=>m.id==='good/m'));
    assert.ok(!limitedData.data.some(m=>m.id==='good/emb'||m.id==='claude/m'));
    // Disable takes effect immediately on this isolate (cache purged).
    const disabled=await admin('PATCH',`/admin/gateway-keys/${body.id}`,{enabled:false});assert.equal(disabled.status,200);assert.equal((await disabled.json()).enabled,false);
    const denied=await gateway(key);assert.equal(denied.status,401);const deniedBody=await denied.json();assert.equal(deniedBody.error.message,'Invalid gateway API key');
    const enabled=await admin('PATCH',`/admin/gateway-keys/${body.id}`,{enabled:true});assert.equal(enabled.status,200);assert.equal((await gateway(key)).status,200);
    // Expiry can be created in the past or patched; active key authenticates first.
    const expired=await admin('POST','/admin/gateway-keys',{label:'client-expired',policy:'g',expires_at:Date.now()-1000});assert.equal(expired.status,201);const expiredBody=await expired.json();
    assert.equal(typeof expiredBody.expires_at,'number');assert.equal((await gateway(expiredBody.key)).status,401);
    const future=await admin('POST','/admin/gateway-keys',{label:'client-future',policy:'g',expires_at:new Date(Date.now()+60000).toISOString()});assert.equal(future.status,201);const futureBody=await future.json();
    assert.equal((await gateway(futureBody.key)).status,200);
    const nowExpired=await admin('PATCH',`/admin/gateway-keys/${futureBody.id}`,{expires_at:Date.now()-1});assert.equal(nowExpired.status,200);assert.equal((await gateway(futureBody.key)).status,401);
    const cleared=await admin('PATCH',`/admin/gateway-keys/${futureBody.id}`,{expires_at:null});assert.equal(cleared.status,200);assert.equal((await gateway(futureBody.key)).status,200);
    // Bulk revoke multiple keys in one request and purge their cached lookups.
    const bulk1=await admin('POST','/admin/gateway-keys',{label:'bulk-1',policy:'g'});assert.equal(bulk1.status,201);const bulk1Body=await bulk1.json();
    const bulk2=await admin('POST','/admin/gateway-keys',{label:'bulk-2',policy:'g'});assert.equal(bulk2.status,201);const bulk2Body=await bulk2.json();
    assert.equal((await gateway(bulk1Body.key)).status,200);assert.equal((await gateway(bulk2Body.key)).status,200);
    const bulkDeleted=await admin('POST','/admin/gateway-keys/bulk-delete',{ids:[bulk1Body.id,bulk2Body.id,999999]});assert.equal(bulkDeleted.status,200);
    const bulkResult=await bulkDeleted.json();assert.equal(bulkResult.ok,true);assert.equal(bulkResult.deleted,2);
    assert.equal((await gateway(bulk1Body.key)).status,401);assert.equal((await gateway(bulk2Body.key)).status,401);
    const afterBulk=await admin('GET','/admin/gateway-keys');const afterBulkList=await afterBulk.json();
    assert.ok(!afterBulkList.some(item=>item.label==='bulk-1'||item.label==='bulk-2'));
    const badBulk=await admin('POST','/admin/gateway-keys/bulk-delete',{ids:[]});assert.equal(badBulk.status,400);await badBulk.text();
    // Revoke after a warm cached lookup must be immediate.
    assert.equal((await gateway(key)).status,200);
    const revoked=await admin('DELETE',`/admin/gateway-keys/${body.id}`);assert.equal(revoked.status,200);
    assert.equal((await gateway(key)).status,401);
    const gone=await admin('GET',`/admin/gateway-keys/${body.id}`);assert.equal(gone.status,404);await gone.text();
    // Rotate replaces the hash and purges the old cached key.
    const created2=await admin('POST','/admin/gateway-keys',{label:'client-rotate',policy:'g'});assert.equal(created2.status,201);const oldKey=(await created2.json());
    assert.equal((await gateway(oldKey.key)).status,200);
    const rotated=await admin('POST',`/admin/gateway-keys/${oldKey.id}/rotate`,{});assert.equal(rotated.status,200);const rotatedBody=await rotated.json();
    assert.match(rotatedBody.key,/^ar-[A-Za-z0-9_-]{43}$/);assert.notEqual(rotatedBody.key,oldKey.key);assert.equal(rotatedBody.prefix,rotatedBody.key.slice(0,8));
    assert.equal((await gateway(oldKey.key)).status,401);assert.equal((await gateway(rotatedBody.key)).status,200);
    // Error bodies never leak the issued key or admin secret.
    for (const [path,method,data] of [[`/admin/gateway-keys/${oldKey.id}`,'PATCH',{policy:'missing'}],['/admin/gateway-keys','POST',{label:'client-rotate',policy:'g'}]]) {
      const response=await admin(method,path,data);const text=await response.text();assert.ok(!text.includes(rotatedBody.key)&&!text.includes('admin-test'));
      assert.ok(response.status===400||response.status===409);
    }
  });
  await t.test('encrypted provider keys, masking, binding fallback and admin auth',async()=>{
    const headers={authorization:'Bearer admin-test'};
    const path='/admin/providers/secure/keys';
    const value='stored-provider-1234';
    const created=await call('/admin/providers',provider('secure','encrypted.example'),headers);
    assert.equal(created.status,200);await created.text();
    const request=async()=>{const r=await call('/v1/chat/completions',chat('secure/m'));assert.equal(r.status,200);return (await r.json()).choices[0].message.content;};
    const change=(method,label,body)=>mf.dispatchFetch(`https://gateway.example${path}/${label}`,{method,headers:{...headers,'content-type':'application/json'},body:body===undefined?undefined:JSON.stringify(body)});
    assert.equal(await request(),'binding');
    for (const [method,suffix,body] of [['POST','',{label:'k',value}],['GET','/k',undefined],['DELETE','/k',undefined],['PATCH','/k',{enabled:false}]]) {
      const denied=await mf.dispatchFetch(`https://gateway.example${path}${suffix}`,{method,headers:{authorization:'Bearer gateway-test','content-type':'application/json'},body:body===undefined?undefined:JSON.stringify(body)});
      assert.equal(denied.status,401);assert.ok(!(await denied.text()).includes(value));
    }
    assert.equal((await d1.prepare('SELECT COUNT(*) AS n FROM provider_keys WHERE provider = ?').bind('secure').first()).n,0);
    const before=await kv.get('config');
    for (const label of ['k','other']) {
      const added=await call(path,{label,value},headers);assert.equal(added.status,200);assert.deepEqual(await added.json(),{label,masked:'********1234'});
    }
    assert.equal(await kv.get('config'),before);
    const stored=(await d1.prepare('SELECT label,enabled,masked,nonce,ciphertext FROM provider_keys WHERE provider = ? ORDER BY id').bind('secure').all()).results;
    assert.equal(stored.length,2);assert.ok(!JSON.stringify(stored).includes(value));
    assert.notEqual(stored[0].nonce,stored[1].nonce);assert.notEqual(stored[0].ciphertext,stored[1].ciphertext);
    const encryptionKey=await webcrypto.subtle.importKey('raw',Buffer.alloc(32,7),'AES-GCM',false,['decrypt']);
    const algorithm=k=>({name:'AES-GCM',iv:Buffer.from(k.nonce,'base64'),additionalData:Buffer.from(`anyrouter:provider-key:v1:secure:${k.label}`),tagLength:128});
    const plaintext=await webcrypto.subtle.decrypt(algorithm(stored[0]),encryptionKey,Buffer.from(stored[0].ciphertext,'base64'));
    assert.equal(Buffer.from(plaintext).toString(),value);
    await assert.rejects(webcrypto.subtle.decrypt({...algorithm(stored[0]),additionalData:Buffer.from('wrong provider or label')},encryptionKey,Buffer.from(stored[0].ciphertext,'base64')));
    const item=await call(`${path}/k`,undefined,headers);assert.equal(item.status,200);assert.deepEqual(await item.json(),{label:'k',masked:'********1234',enabled:true});
    const listed=await call(path,undefined,headers);assert.equal(listed.status,200);const list=await listed.json();assert.equal(list.length,2);assert.ok(!JSON.stringify(list).includes('ciphertext'));
    for (let i=0;i<3;i++) assert.equal(await request(),'encrypted');
    const probe=await call('/admin/providers/secure/test',{},headers);assert.equal(probe.status,200);await probe.text();
    const exported=await call('/admin/export',undefined,headers);const backup=await exported.json();assert.ok(!JSON.stringify(backup).includes(value));assert.ok(!JSON.stringify(backup).includes('ciphertext'));
    const imported=await call('/admin/import',backup,headers);assert.equal(imported.status,200);await imported.text();assert.equal(await request(),'encrypted');
    const rawImport=structuredClone(backup);rawImport.providers.find(p=>p.id==='secure').keys.push({label:'raw',value});
    const invalidImport=await call('/admin/import',rawImport,headers);assert.equal(invalidImport.status,400);assert.ok(!(await invalidImport.text()).includes(value));
    const invalid=await call(path,{label:'bad',value:'private\r\nheader'},headers);assert.equal(invalid.status,400);assert.ok(!(await invalid.text()).includes('private'));
    const duplicate=await call(path,{label:'k',value},headers);assert.equal(duplicate.status,409);await duplicate.text();
    // A changed D1 row must not be read on the warm request path.
    const tampered=structuredClone(stored);tampered[0].ciphertext='A'.repeat(tampered[0].ciphertext.length);
    await d1.prepare("UPDATE provider_keys SET ciphertext = ? WHERE provider = 'secure' AND label = 'k'").bind(tampered[0].ciphertext).run();
    assert.equal(await request(),'encrypted');
    assert.equal((await d1.prepare("SELECT ciphertext FROM provider_keys WHERE provider = 'secure' AND label = 'k'").first()).ciphertext,tampered[0].ciphertext);
    const refresh=await change('PATCH','other',{enabled:true});assert.equal(refresh.status,200);await refresh.text();
    const corrupt=await call('/v1/chat/completions',chat('secure/m'));assert.equal(corrupt.status,503);assert.ok(!(await corrupt.text()).includes(value));
    // Delete the corrupt key without needing to decrypt it; the other key still works.
    const deleted=await change('DELETE','k');assert.equal(deleted.status,200);await deleted.text();assert.equal(await request(),'encrypted');
    const missing=await call(`${path}/k`,undefined,headers);assert.equal(missing.status,200);assert.equal((await missing.json()).secret,'UPSTREAM_KEY');
    const disabled=await change('PATCH','other',{enabled:false});assert.equal(disabled.status,200);await disabled.text();assert.equal(await request(),'binding');
    const enabled=await change('PATCH','other',{enabled:true});assert.equal(enabled.status,200);await enabled.text();assert.equal(await request(),'encrypted');
    const removed=await change('DELETE','other');assert.equal(removed.status,200);await removed.text();assert.equal(await request(),'binding');
    const shadow=await call(path,{label:'k',value},headers);assert.equal(shadow.status,200);await shadow.text();
    const disabledShadow=await change('PATCH','k',{enabled:false});assert.equal(disabledShadow.status,200);await disabledShadow.text();
    const blockedBinding=await call('/v1/chat/completions',chat('secure/m'));assert.equal(blockedBinding.status,503);await blockedBinding.text();
    const deletedShadow=await change('DELETE','k');assert.equal(deletedShadow.status,200);await deletedShadow.text();assert.equal(await request(),'binding');
    const legacyAdded=await call(path,{id:'legacy',secret:'UPSTREAM_KEY'},headers);assert.equal(legacyAdded.status,200);await legacyAdded.text();
    const legacyDisabled=await change('PATCH','legacy',{enabled:false});assert.equal(legacyDisabled.status,200);await legacyDisabled.text();
    const legacyDeleted=await change('DELETE','legacy');assert.equal(legacyDeleted.status,200);await legacyDeleted.text();
    const noBinding={...provider('stored-only','encrypted.example'),keys:[]};
    const createdOnly=await call('/admin/providers',noBinding,headers);assert.equal(createdOnly.status,200);await createdOnly.text();
    const addedOnly=await call('/admin/providers/stored-only/keys',{label:'primary',value},headers);assert.equal(addedOnly.status,200);await addedOnly.text();
    const only=await call('/v1/chat/completions',chat('stored-only/m'));assert.equal(only.status,200);assert.equal((await only.json()).choices[0].message.content,'encrypted');
    const disableOnly=await mf.dispatchFetch('https://gateway.example/admin/providers/stored-only/keys/primary',{method:'PATCH',headers:{...headers,'content-type':'application/json'},body:JSON.stringify({enabled:false})});assert.equal(disableOnly.status,200);await disableOnly.text();
    const noEnabled=await call('/v1/chat/completions',chat('stored-only/m'));assert.equal(noEnabled.status,503);await noEnabled.text();
  });
  await t.test('completions native pass-through JSON and SSE',async()=>{
    const r=await call('/v1/completions',{model:'good/m',prompt:'Say hi',vendor:{x:1}});assert.equal(r.status,200);assert.equal(r.headers.get('x-anyrouter-provider'),'good');const v=await r.json();assert.equal(v.object,'text_completion');assert.equal(v.choices[0].text,'hello');assert.equal(v.choices[0].finish_reason,'stop');assert.equal(v.usage.total_tokens,3);assert.equal(v.model,'good/m');assert.equal(v.received_model,'m');assert.equal(v.prompt,'Say hi');assert.deepEqual(v.vendor,{x:1});
    const s=await call('/v1/completions',{model:'good/m',prompt:'Say hi',stream:true});assert.equal(s.status,200);const text=await s.text();assert.match(text,/"object":"text_completion"/);assert.match(text,/"text":"hello"/);assert.ok(!text.includes('"delta"'));assert.ok(text.endsWith('data: [DONE]\n\n'));
  });
  await t.test('completions translated to chat-only providers',async()=>{
    const anthropic=await call('/v1/completions',{model:'claude/m',prompt:'Say hi'});assert.equal(anthropic.status,200);const av=await anthropic.json();assert.equal(av.object,'text_completion');assert.equal(av.choices[0].text,'native:Say hi');assert.equal(av.choices[0].finish_reason,'stop');assert.equal(av.usage.prompt_tokens,2);assert.equal(av.usage.completion_tokens,1);
    const responses=await call('/v1/completions',{model:'responses/m',prompt:'Say hi'});assert.equal(responses.status,200);assert.equal((await responses.json()).choices[0].text,'resp:Say hi');
    const antigravity=await call('/v1/completions',{model:'oauth/m',prompt:'Say hi'});assert.equal(antigravity.status,200);assert.equal((await antigravity.json()).choices[0].text,'OAuth works');
    const stream=await call('/v1/completions',{model:'claude/m',prompt:'Say hi',stream:true});assert.equal(stream.status,200);const text=await stream.text();assert.match(text,/"object":"text_completion"/);assert.match(text,/"finish_reason":"stop"/);assert.ok(text.endsWith('data: [DONE]\n\n'));
  });
  await t.test('completions fallback before output and committed stream',async()=>{
    const http=await call('/v1/completions',{model:'fallback',prompt:'hi'});assert.equal(http.status,200);assert.equal(http.headers.get('x-anyrouter-provider'),'good');await http.text();
    const premature=await call('/v1/completions',{model:'premature',prompt:'hi',stream:true});assert.equal(premature.status,200);assert.equal(premature.headers.get('x-anyrouter-provider'),'good');const ptext=await premature.text();assert.match(ptext,/"text":"hello"/);assert.ok(ptext.endsWith('data: [DONE]\n\n'));
    const translated=await call('/v1/completions',{model:'tpl-fallback',prompt:'hi'});assert.equal(translated.status,200);assert.equal(translated.headers.get('x-anyrouter-provider'),'claude');await translated.text();
    const committed=await call('/v1/completions',{model:'committed',prompt:'hi',stream:true});assert.equal(committed.status,200);assert.equal(committed.headers.get('x-anyrouter-provider'),'broken');const ctext=await committed.text();assert.match(ctext,/"text":"hello"/);assert.match(ctext,/stream_incomplete/);assert.ok(!ctext.includes('[DONE]'));
  });
  await t.test('completions rejections, defaults and auth error shape',async()=>{
    for (const [extra,needle] of [[{prompt:['a','b']},/prompt must be a string/],[{echo:true},/echo/],[{logprobs:5},/logprobs/],[{best_of:2},/best_of/],[{suffix:'tail'},/suffix/]]) {
      const r=await call('/v1/completions',{model:'good/m',prompt:'hi',...extra});assert.equal(r.status,400,JSON.stringify(extra));const v=await r.json();assert.match(v.error.message,needle);assert.equal(v.error.type,'invalid_request_error');
    }
    const defaults=await call('/v1/completions',{model:'good/m',prompt:'hi',echo:false,logprobs:null,best_of:1,suffix:null});assert.equal(defaults.status,200);await defaults.text();
    const denied=await mf.dispatchFetch('https://gateway.example/v1/completions',{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify({model:'good/m',prompt:'hi'})});assert.equal(denied.status,401);assert.equal((await denied.json()).error.type,'authentication_error');
  });
  await t.test('completions body limiter and translation bound',async()=>{
    const large={model:'good/m',prompt:'x'.repeat(300001)};
    const unauthorized=await callRetry('/v1/completions',{model:'good/m',prompt:'x'.repeat(1048576)},{authorization:'Bearer wrong'});assert.equal(unauthorized.status,401);await unauthorized.text();
    const oversized=await callRetry('/v1/completions',{model:'good/m',prompt:'x'.repeat(1048576)});assert.equal(oversized.status,413);await oversized.text();
    const native=await call('/v1/completions',large);assert.equal(native.status,200);await native.text();
    const translated=await call('/v1/completions',{model:'claude/m',prompt:'x'.repeat(300001)});assert.equal(translated.status,413);await translated.text();
  });
  await t.test('embeddings and images pass-through with capability and provider gating',async()=>{
    const emb=await call('/v1/embeddings',{model:'good/emb',input:'hello',vendor:{x:1}});assert.equal(emb.status,200);assert.equal(emb.headers.get('x-anyrouter-provider'),'good');const ev=await emb.json();assert.deepEqual(ev.data[0].embedding,[0.1,0.2]);assert.equal(ev.received_model,'emb');assert.equal(ev.model,'good/emb');assert.equal(ev.input,'hello');assert.deepEqual(ev.vendor,{x:1});
    const img=await call('/v1/images/generations',{model:'good/img',prompt:'a cat',vendor:{y:2}});assert.equal(img.status,200);assert.equal(img.headers.get('x-anyrouter-provider'),'good');const iv=await img.json();assert.equal(iv.data[0].url,'https://example.com/i.png');assert.equal(iv.received_model,'img');assert.equal(iv.model,'good/img');assert.equal(iv.prompt,'a cat');
    const noCapEmb=await call('/v1/embeddings',{model:'good/m',input:'hello'});assert.equal(noCapEmb.status,503);await noCapEmb.text();
    const noCapImg=await call('/v1/images/generations',{model:'good/m',prompt:'a cat'});assert.equal(noCapImg.status,503);await noCapImg.text();
    const wrongTypeEmb=await call('/v1/embeddings',{model:'claude/emb',input:'hello'});assert.equal(wrongTypeEmb.status,503);assert.match((await wrongTypeEmb.json()).error.message,/openai_compat/);
    const wrongTypeImg=await call('/v1/images/generations',{model:'claude/img',prompt:'a cat'});assert.equal(wrongTypeImg.status,503);await wrongTypeImg.text();
    const large=await call('/v1/embeddings',{model:'good/emb',input:'x'.repeat(300001)});assert.equal(large.status,200);await large.text();
  });
  await t.test('embeddings and images fallback before output',async()=>{
    const emb=await call('/v1/embeddings',{model:'emb-fallback',input:'hello'});assert.equal(emb.status,200);assert.equal(emb.headers.get('x-anyrouter-provider'),'good');await emb.text();
    const img=await call('/v1/images/generations',{model:'img-fallback',prompt:'a cat'});assert.equal(img.status,200);assert.equal(img.headers.get('x-anyrouter-provider'),'good');await img.text();
  });
  await t.test('embeddings and images validation, models filters, allowed models and rate limit',async()=>{
    for (const [path,body] of [['/v1/embeddings',{model:'good/emb'}],['/v1/embeddings',{model:'good/emb',input:''}],['/v1/embeddings',{model:'good/emb',input:'x',stream:true}],['/v1/images/generations',{model:'good/img'}],['/v1/images/generations',{model:'good/img',prompt:''}],['/v1/images/generations',{model:'good/img',prompt:'x',stream:true}]]) {
      const r=await call(path,body);assert.equal(r.status,400,path+' '+JSON.stringify(body));await r.text();
    }
    const modelsEmb=await call('/v1/models?embeddings=true');const mv=await modelsEmb.json();assert.ok(mv.data.some(m=>m.id==='good/emb'));assert.ok(mv.data.every(m=>m.capabilities.embeddings===true));
    const modelsImg=await call('/v1/models?imageGen=true');const iv2=await modelsImg.json();assert.ok(iv2.data.some(m=>m.id==='good/img'));assert.ok(iv2.data.every(m=>m.capabilities.imageGen===true));
    const limitedHeaders={'x-api-key':'gateway-two','content-type':'application/json'};
    const deniedModel=await mf.dispatchFetch('https://gateway.example/v1/embeddings',{method:'POST',headers:limitedHeaders,body:JSON.stringify({model:'good/emb',input:'hello'})});assert.equal(deniedModel.status,403);await deniedModel.text();
    const ok1=await mf.dispatchFetch('https://gateway.example/v1/completions',{method:'POST',headers:limitedHeaders,body:JSON.stringify({model:'good/m',prompt:'hi'})});assert.equal(ok1.status,200);await ok1.text();
    const limited=await mf.dispatchFetch('https://gateway.example/v1/completions',{method:'POST',headers:limitedHeaders,body:JSON.stringify({model:'good/m',prompt:'hi'})});assert.equal(limited.status,429);await limited.text();
  });
  await t.test('combo round_robin rotates start provider while ordered stays put',async()=>{
    const seen=[];
    for (let i=0;i<3;i++) { const r=await call('/v1/chat/completions',chat('rr')); assert.equal(r.status,200); seen.push(r.headers.get('x-anyrouter-provider')); await r.text(); }
    assert.ok(seen[0] && seen[1] && seen[0]!==seen[1], JSON.stringify(seen));
    assert.equal(seen[2],seen[0]);
    const ordered1=await call('/v1/chat/completions',chat('fallback'));assert.equal(ordered1.headers.get('x-anyrouter-provider'),'good');await ordered1.text();
    const ordered2=await call('/v1/chat/completions',chat('fallback'));assert.equal(ordered2.headers.get('x-anyrouter-provider'),'good');await ordered2.text();
  });
  await t.test('dedicated provider types xingchi jarvis agentrouter freepi',async()=>{
    const xing=await call('/v1/chat/completions',chat('xingchi/m'));assert.equal(xing.status,200);assert.equal(xing.headers.get('x-anyrouter-provider'),'xingchi');const xv=await xing.json();assert.equal(xv.choices[0].message.content,'resp:hi');assert.match(xv.choices[0].message.reasoning_content,/store=false ua=opencode\//);
    const jarvis=await call('/v1/chat/completions',chat('jarvis/m'));assert.equal(jarvis.status,200);const jv=await jarvis.json();assert.equal(jv.choices[0].message.content,'hello');assert.equal(jv.choices[0].finish_reason,'stop');
    const jarvisStream=await call('/v1/chat/completions',chat('jarvis/m',true));assert.equal(jarvisStream.status,200);const jstext=await jarvisStream.text();assert.match(jstext,/"content":"hello"/);assert.ok(jstext.endsWith('data: [DONE]\n\n'));
    const agentGpt=await call('/v1/chat/completions',chat('agentrouter/gpt-x'));assert.equal(agentGpt.status,200);assert.equal((await agentGpt.json()).choices[0].message.content,'resp:hi');
    const agentClaude=await call('/v1/chat/completions',chat('agentrouter/claude-x'));assert.equal(agentClaude.status,200);assert.equal((await agentClaude.json()).choices[0].message.content,'resp:hi');
    const agentChat=await call('/v1/chat/completions',chat('agentrouter/m'));assert.equal(agentChat.status,200);const av=await agentChat.json();assert.equal(av.choices[0].message.reasoning_content,'think2');assert.ok(!('reasoning' in av.choices[0].message));
    const freepi=await call('/v1/chat/completions',chat('freepi/m'));assert.equal(freepi.status,200);const fv=await freepi.json();const uuidRe=/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;assert.match(fv.freepi_session,uuidRe);assert.match(fv.freepi_turn,uuidRe);assert.equal(fv.freepi_version,'0.6.34');
    const concurrent=await call('/v1/chat/completions',chat('freepi/concurrent-m'));assert.equal(concurrent.status,200);assert.equal((await concurrent.json()).freepi_reset_seen,true);
  });
  await t.test('forced-stream aggregation accepts many bounded frames over 1 MiB',async()=>{
    const r=await call('/v1/chat/completions',{model:'jarvis/m',messages:[{role:'user',content:'large-forced-stream'}]});
    assert.equal(r.status,200);const v=await r.json();assert.equal(v.choices[0].message.content,'x'.repeat(600000));assert.equal(v.choices[0].finish_reason,'stop');
  });
  await t.test('large native body and auth before semaphore',async()=>{
    const large={...chat('good/m'),messages:[{role:'user',content:'x'.repeat(800000)}]};
    const unauthorized=await callRetry('/v1/chat/completions',large,{authorization:'Bearer wrong'});assert.equal(unauthorized.status,401);await unauthorized.text();
    const r=await call('/v1/chat/completions',large);assert.equal(r.status,200);await r.text();
    const off=await call('/v1/chat/completions',{...large,search:'off'});assert.equal(off.status,200);await off.text();
    const invalid=await call('/v1/chat/completions',{...large,max_tokens:-1});assert.equal(invalid.status,400);await invalid.text();
    const role=await call('/v1/chat/completions',{...large,messages:[{role:'invalid',content:'x'.repeat(800000)}]});assert.equal(role.status,400);await role.text();
    const oversized=await callRetry('/v1/chat/completions',{...large,messages:[{role:'user',content:'x'.repeat(1048576)}]});assert.equal(oversized.status,413);await oversized.text();
  });
  await t.test('heartbeat after output while upstream waits',async()=>{
    const r=await call('/v1/chat/completions',chat('slow/m',true));assert.equal(r.status,200);const text=await r.text();assert.match(text,/: keep-alive\n\n/);assert.ok(text.endsWith('data: [DONE]\n\n'));
  });
  await t.test('encrypted key cache expires after 45 seconds',async()=>{
    const value='stored-provider-1234';
    const headers={authorization:'Bearer admin-test'};
    const create=await call('/admin/providers',provider('ttl','encrypted.example'),headers);assert.equal(create.status,200);await create.text();
    const added=await call('/admin/providers/ttl/keys',{label:'primary',value},headers);assert.equal(added.status,200);await added.text();
    const request=()=>call('/v1/chat/completions',chat('ttl/m'));
    let response=await request();assert.equal(response.status,200);assert.equal((await response.json()).choices[0].message.content,'encrypted');
    const stored=(await d1.prepare("SELECT ciphertext FROM provider_keys WHERE provider = 'ttl' AND label = 'primary'").all()).results;
    await d1.prepare("UPDATE provider_keys SET ciphertext = ? WHERE provider = 'ttl' AND label = 'primary'").bind('A'.repeat(stored[0].ciphertext.length)).run();
    response=await request();assert.equal(response.status,200);assert.equal((await response.json()).choices[0].message.content,'encrypted');
    await new Promise(resolve=>setTimeout(resolve,45_100));
    response=await request();assert.equal(response.status,503);assert.ok(!(await response.text()).includes(value));
  });
});

test('D1 gateway keys work without a GATEWAY_KEY secret binding',async()=>{
  const mf=new Miniflare(convertV4MiniflareOptions({workers:[{
    name:'gateway',modulesRoot:resolve('build'),modules:[{type:'ESModule',path:resolve('build/index.js')},{type:'CompiledWasm',path:resolve('build/index_bg.wasm')}],
    compatibilityDate:'2026-12-16',kvNamespaces:['CONFIG'],d1Databases:['DB'],bindings:{ADMIN_KEY:'admin-test',UPSTREAM_KEY:'upstream-test'}
  }]}));
  try {
    const kv=await mf.getKVNamespace('CONFIG');const d1=await d1For(mf);
    const cfg={...config,providers:[provider('good','good.example')],aliases:{},combos:{},combo_strategies:{},gateway_keys:[config.gateway_keys[0]]};
    await kv.put('config',JSON.stringify(cfg));
    const adminHeaders={authorization:'Bearer admin-test','content-type':'application/json'};
    const created=await mf.dispatchFetch('https://gateway.example/admin/gateway-keys',{method:'POST',headers:adminHeaders,body:JSON.stringify({label:'d1-only',policy:'g'})});
    assert.equal(created.status,201);const body=await created.json();assert.match(body.key,/^ar-[A-Za-z0-9_-]{43}$/);
    const ok=await mf.dispatchFetch('https://gateway.example/v1/models',{headers:{authorization:'Bearer '+body.key}});assert.equal(ok.status,200);await ok.text();
    const unset=await mf.dispatchFetch('https://gateway.example/v1/models',{headers:{authorization:'Bearer gateway-test'}});assert.equal(unset.status,401);await unset.text();
    const stored=(await d1.prepare('SELECT key_hash, prefix FROM gateway_keys').all()).results;
    assert.equal(stored.length,1);assert.ok(!JSON.stringify(stored).includes(body.key));
  } finally { await mf.dispose(); }
});

test('oversized stored configuration fails closed without leaking data',async()=>{
  const mf=new Miniflare(convertV4MiniflareOptions({workers:[{
    name:'gateway',modulesRoot:resolve('build'),modules:[{type:'ESModule',path:resolve('build/index.js')},{type:'CompiledWasm',path:resolve('build/index_bg.wasm')}],compatibilityDate:'2026-12-16',kvNamespaces:['CONFIG'],bindings:{ADMIN_KEY:'admin-test'}
  }]}));
  try {
    const kv=await mf.getKVNamespace('CONFIG');await kv.put('config',JSON.stringify({padding:'sensitive-marker'.repeat(75000)}));
    const r=await mf.dispatchFetch('https://gateway.example/admin/export',{headers:{authorization:'Bearer admin-test'}});
    assert.equal(r.status,500);assert.ok(!(await r.text()).includes('sensitive-marker'));
    const health=await mf.dispatchFetch('https://gateway.example/health');assert.equal(health.status,200);await health.text();
  } finally { await mf.dispose(); }
});
