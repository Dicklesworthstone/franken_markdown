// Public exporter contract with isolated existing-wrapper bindings. No Rust or
// rebuilt WASM is implied by these adapter tests; browser boot has its own probe.
import assert from 'node:assert/strict';
import {test, after} from 'node:test';
import {mkdtemp, copyFile, writeFile, rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {pathToFileURL} from 'node:url';
const dir = await mkdtemp(join(tmpdir(),'fmd-offline-contract-'));
after(() => rm(dir,{recursive:true,force:true}));
await writeFile(join(dir,'package.json'),'{"type":"module"}');
for(const file of ['interactive.js','interactive_runtime.mjs','interactive_preview.mjs','render_typography.mjs','pdf_page.mjs','pdf_running.mjs']) await copyFile(new URL(file,import.meta.url),join(dir,file));
await writeFile(join(dir,'franken_markdown.js'),`
export const state={calls:[], gate:null,legacy:false,preWorker:false,missingPreview:false,mismatchedSource:false};
export async function init(bytes) { state.calls.push({kind:'init',bytes}); if(state.gate) await state.gate; }
export async function renderInteractiveHtml(source,options) {
  state.calls.push({kind:'render',source,options});
  const preview=state.missingPreview?'':'<div id="fmd-app-body"><main><div class="fmd-content" id="fmd-content">Legacy shell preview</div>\\n  </main>\\n</div>\\n';
  const text='<!DOCTYPE html>\\n<html><head></head><body>'+preview+'<script type="application/json" id="fmd-raw-source">'
    +JSON.stringify(state.mismatchedSource?'Different source':source).replace(/</g,'\\\\u003c')+'</script>\\n<script>\\n'
    +(state.legacy?'/* old app */':"window.addEventListener('fmd-native-ready', () => {});" + (state.preWorker ? '' : '/* fmd-async-preview-v1 */'))
    +'\\n</script>\\n</body>\\n</html>\\n';
  return {format:'interactive-html',mimeType:'text/html; charset=utf-8',extension:'html',
    bytes:new TextEncoder().encode(text),sourceLength:0,diagnostics:[{message:'initial diagnostic'}],
    text:()=>text,blob:()=>new Blob([text]),filename:(name='document')=>name+'.html'};
}
`);
const {renderOfflineWorkspace}=await import(pathToFileURL(join(dir,'interactive.js')));
const {createNativeWorkspaceRenderer}=await import(pathToFileURL(join(dir,'interactive_runtime.mjs')));
const {state}=await import(pathToFileURL(join(dir,'franken_markdown.js')));
const wasm=()=>Uint8Array.of(0,97,115,109,1,0,0,0);
const runtime=()=>({bindings:'export default async function() {}',wasm:wasm()});
function payload(output) {
  return JSON.parse(output.text().split('<script type="application/json" id="fmd-native-runtime">')[1].split('</script>')[0]);
}
function reset() {state.calls=[];state.gate=null;state.legacy=false;state.preWorker=false;state.missingPreview=false;state.mismatchedSource=false;}
function pdfBindings(archival = 39) {
  const calls = [];
  const bindings = {renderHtmlConfiguredAdvanced() {throw Error('Unexpected preview render');}};
  for (const [name, arity] of [['renderPdfConfiguredMulti', 28], ['renderPdfConfiguredPage', 29],
    ['renderPdfConfiguredRunning', 33], ['renderPdfConfiguredRunningImages', 36],
    ['renderPdfConfiguredGrid', 37], ['renderPdfConfiguredArchival', archival]]) {
    if (arity === null) continue;
    const render = (...args) => {
      calls.push({name, args});
      const bytes = new TextEncoder().encode('%PDF-ADAPTER\n' + args[0]);
      return {bytes, mimeType: 'application/pdf', diagnosticsJson: () => '[]', free() {bytes.fill(0);}};
    };
    Object.defineProperty(render, 'length', {value: arity});
    bindings[name] = render;
  }
  return {bindings, calls};
}

function profileBindings(htmlArity = 22, pdfArity = 40) {
  const bindings = {}, calls = [];
  for (const [name, arity, format] of [
    ['renderHtmlConfiguredAdvanced', 19, 'html'], ['renderPdfConfiguredMulti', 28, 'pdf'],
    ['renderHtmlConfiguredProfiled', htmlArity, 'html'], ['renderPdfConfiguredProfiled', pdfArity, 'pdf'],
  ]) {
    if (arity === null) continue;
    const render = (...args) => {
      calls.push({name, args});
      const text = format === 'html' ? '<html><head></head><body>Native preview adapter</body></html>' : '%PDF-ADAPTER';
      return {bytes: new TextEncoder().encode(text), mimeType: format === 'html' ? 'text/html' : 'application/pdf',
        diagnosticsJson: () => '[{"message":"Native render diagnostic"}]', free() {}};
    };
    Object.defineProperty(render, 'length', {value: arity}); bindings[name] = render;
  }
  return {bindings, calls};
}

test('one-shot dialect admission rejects aliases and invalid values before source, runtime or asset getters', async () => {
  for (const profile of ['', 'commonmark', 'gfm', 'gfm+', 'extended', 'CommonMark-GFM', ' gfm-plus', 'gfm-plus ',
    null, false, 0, {}, ['gfm-plus'], new String('gfm-plus'), Symbol('gfm-plus')]) {
    reset(); let reads = 0;
    const unread = () => { reads++; throw Error('Resource read before profile admission'); };
    const options = {profile, get pdfImages() {return unread();}, get fontAssets() {return unread();}};
    const supplied = {get bindings() {return unread();}, get wasm() {return unread();}};
    await assert.rejects(renderOfflineWorkspace({toString: unread}, supplied, options), {code: 'INVALID_OPTIONS'});
    assert.equal(reads, 0); assert.deepEqual(state.calls, []);
  }
});

test('one-shot palette is captured before startup and never leaves an unrelated shell preview', async () => {
  for (const appearance of ['auto', 'light', 'dark', 'charcoal', 'high-contrast-light', 'high-contrast-dark']) {
    reset(); let release;
    state.gate = new Promise(resolve => {release = resolve;});
    const options = {appearance}, pending = renderOfflineWorkspace('# Palette', runtime(), options);
    options.appearance = 'light'; release();
    const result = await pending, saved = payload(result);
    assert.equal(saved.options.appearance, appearance);
    assert.doesNotMatch(result.text(), />Legacy shell preview<\/div>/);
    assert.match(result.text(), /Preview pending: the selected document appearance/);
    assert.deepEqual(result.diagnostics, []);
    assert.equal(Object.hasOwn(result, 'appearance'), false, 'packaging alone does not claim native rendering');
    const f = profileBindings();
    assert.throws(() => createNativeWorkspaceRenderer(f.bindings, saved), {code: 'UNSUPPORTED_WASM_PACKAGE'});
  }
});

test('one-shot invalid, inherited and accessor palettes fail before source or resource reads', async () => {
  for (const options of [{appearance: null}, {appearance: 'Dark'}, {appearance: false},
    Object.create({appearance: 'dark'}), {get appearance() {assert.fail('palette accessor invoked');}}]) {
    reset(); const unread = () => {assert.fail('input read before palette admission');};
    await assert.rejects(renderOfflineWorkspace({toString: unread}, {get wasm() {unread();}}, options), {code: 'INVALID_OPTIONS'});
    assert.equal(state.calls.length, 0);
  }
});

for (const profile of ['commonmark-gfm', 'gfm-plus']) {
  test(`one-shot ${profile} is captured once before init and survives saved renderer dispatch`, async () => {
    reset(); let release, reads = 0, selected = profile;
    state.gate = new Promise(resolve => {release = resolve;});
    const options = {title: 'Owned', get profile() {reads++; return selected;}};
    const pending = renderOfflineWorkspace('Term\n: definition', runtime(), options);
    const capturedReads = reads, started = state.calls.map(call => call.kind);
    selected = profile === 'commonmark-gfm' ? 'gfm-plus' : 'commonmark-gfm';
    options.title = 'Later'; release();
    const result = await pending, saved = payload(result);
    assert.equal(capturedReads, 1); assert.deepEqual(started, ['init']);
    assert.equal(reads, 1); assert.equal(saved.options.profile, profile); assert.equal(saved.options.title, 'Owned');
    assert.deepEqual(state.calls.find(call => call.kind === 'render').options, {title: 'Owned', lang: undefined});
    assert.deepEqual(result.diagnostics, []);
    assert.doesNotMatch(result.text(), />Legacy shell preview<\/div>/);
    assert.match(result.text(), /Preview pending: the selected Markdown dialect/);
    const f = profileBindings(), renderer = createNativeWorkspaceRenderer(f.bindings, saved);
    assert.deepEqual(f.calls, []);
    renderer.html('Term\n: definition'); renderer.pdf('Term\n: definition');
    assert.deepEqual(f.calls.map(call => call.name), ['renderHtmlConfiguredProfiled', 'renderPdfConfiguredProfiled']);
    assert.equal(f.calls[0].args.length, 22); assert.equal(f.calls[0].args[21], profile);
    assert.equal(f.calls[1].args.length, 40); assert.equal(f.calls[1].args[39], profile);
    assert.deepEqual(renderer.diagnostics, [{message: 'Native render diagnostic'}]);
    const reopened = payload(await renderOfflineWorkspace('Term\n: definition', runtime(), renderer.settings));
    assert.deepEqual(reopened, saved);
    createNativeWorkspaceRenderer(f.bindings, reopened).html('Term\n: definition');
    assert.equal(f.calls.at(-1).args[21], profile);
  });
}

test('an omitted one-shot dialect retains default shell output, diagnostics and legacy render dispatch', async () => {
  for (const options of [{}, {profile: undefined}]) {
    reset(); const result = await renderOfflineWorkspace('Source', runtime(), options), saved = payload(result);
    assert.equal(Object.hasOwn(saved.options, 'profile'), false);
    assert.deepEqual(result.diagnostics, [{message: 'initial diagnostic'}]);
    assert.match(result.text(), />Legacy shell preview<\/div>/);
    const f = profileBindings(null, null), renderer = createNativeWorkspaceRenderer(f.bindings, saved);
    renderer.html('Source'); renderer.pdf('Source');
    assert.deepEqual(f.calls.map(call => call.name), ['renderHtmlConfiguredAdvanced', 'renderPdfConfiguredMulti']);
    assert.equal(f.calls[0].args.length, 19); assert.equal(f.calls[1].args.length, 27);
  }
});

test('profiled one-shot output only replaces a verified shell preview and retains exact hostile source', async () => {
  for (const fault of ['missingPreview', 'mismatchedSource']) {
    reset(); state[fault] = true;
    await assert.rejects(renderOfflineWorkspace('Source', runtime(), {profile: 'commonmark-gfm'}),
      {code: 'UNSUPPORTED_WASM_PACKAGE'});
  }
  reset();
  const source = '<div class="fmd-content" id="fmd-content">\n</div>\n  </main>\n</div>\n'
    + '<script type="application/json" id="fmd-raw-source">"Different"</script>\n</script>\u2028';
  const result = await renderOfflineWorkspace(source, runtime(), {profile: 'commonmark-gfm'});
  const retained = result.text().split('<script type="application/json" id="fmd-raw-source">')[1].split('</script>')[0];
  assert.equal(JSON.parse(retained), source);
  assert.equal(result.sourceLength, Buffer.byteLength(source));
  assert.match(result.text(), /Preview pending: the selected Markdown dialect/);
});

test('profiled one-shot payloads refuse missing or short native capabilities without legacy fallback', async () => {
  reset(); const saved = payload(await renderOfflineWorkspace('Source', runtime(), {profile: 'commonmark-gfm'}));
  for (const [html, pdf] of [[null, 40], [21, 40], [22, null], [22, 39]]) {
    const f = profileBindings(html, pdf);
    assert.throws(() => createNativeWorkspaceRenderer(f.bindings, saved), {code: 'UNSUPPORTED_WASM_PACKAGE'});
    assert.deepEqual(f.calls, []);
  }
});

test('PDF typesetting and archival policy are owned before init and reopen separately from shell settings',async()=>{
  reset();let release;state.gate=new Promise(resolve=>{release=resolve;});
  const options={title:'Owned',font:'serif',fontScale:1.25,author:'A',
    typography:{homogeneous:true,pareto:true},optimalPagination:true,strictPagination:true,footnoteBacklinks:true,
    baselineGridPt:13.375,microtype:'expansion',pdfA:'2b',pdfAStrict:true};
  const pending=renderOfflineWorkspace('Source',runtime(),options);
  options.typography.pareto=false;options.baselineGridPt=24;options.title='Later';
  options.pdfA='off';options.pdfAStrict=false;options.footnoteBacklinks=false;release();
  const p=payload(await pending);
  assert.deepEqual(p.options.typography,{homogeneous:true,pareto:true});
  assert.equal(p.options.baselineGridPt,13.375);assert.equal(p.options.strictPagination,true);
  assert.equal(p.options.footnoteBacklinks,true);
  assert.equal(p.options.microtype,'expansion');assert.equal(p.options.title,'Owned');
  assert.equal(p.options.pdfA,'2b');assert.equal(p.options.pdfAStrict,true);
  assert.deepEqual(state.calls.find(call=>call.kind==='render').options,{title:'Owned',lang:undefined});
  const f=pdfBindings();
  const renderer=createNativeWorkspaceRenderer(f.bindings,p);
  assert.equal(new TextDecoder().decode(renderer.pdf('Source')),'%PDF-ADAPTER\nSource');
  assert.deepEqual(f.calls.map(call=>call.name),['renderPdfConfiguredArchival']);
  assert.deepEqual(f.calls[0].args.slice(36),['2b',true,13.375]);
  assert.equal(f.calls[0].args[3],'Owned');
  assert.equal(f.calls[0].args[35],'homogeneous,pareto,optimal-pagination,strict-pagination,footnote-backlinks,expansion');
});

for(const [key,token] of [['footnoteBacklinks','footnote-backlinks'],['splitFootnotes','split-footnotes']])
test(`offline ${key} is captured before init and preserves omission and false across save and reopen`,async()=>{
  for(const value of [undefined,false,true]) {
    reset();
    const options=value===undefined?{}:{[key]:value};
    const pending=renderOfflineWorkspace('Source',runtime(),options);
    options[key]=!value;
    const p=payload(await pending),f=pdfBindings(null);
    const renderer=createNativeWorkspaceRenderer(f.bindings,p);
    assert.equal(Object.hasOwn(p.options,key),value!==undefined);
    assert.equal(p.options[key],value);
    const reopened=payload(await renderOfflineWorkspace('Source',runtime(),renderer.settings));
    assert.deepEqual(reopened,p);
    createNativeWorkspaceRenderer(f.bindings,reopened).pdf('Source');
    assert.equal(f.calls[0].args.length,value?28:27);
    assert.equal(f.calls[0].args[27],value?token:undefined);
  }
});

test('archival policy spelling survives saved workspace reopening and a second export',async()=>{
  for(const options of [{},{pdfA:'off'},{pdfAStrict:false},{pdfA:'off',pdfAStrict:false},
    {pdfA:'2b'},{pdfA:'2b',pdfAStrict:false},{pdfA:'2b',pdfAStrict:true}]) {
    reset();
    const p=payload(await renderOfflineWorkspace('Source',runtime(),options));
    // Old ordinary bindings must remain usable; a pre-grid archival binding is
    // sufficient when the saved document has no baseline grid.
    const f=pdfBindings(options.pdfA==='2b'?38:null);
    const renderer=createNativeWorkspaceRenderer(f.bindings,p);
    for(const key of ['pdfA','pdfAStrict']) {
      assert.equal(Object.hasOwn(p.options,key),Object.hasOwn(options,key));
      assert.equal(p.options[key],options[key]);
      assert.equal(Object.hasOwn(renderer.settings,key),Object.hasOwn(options,key));
    }
    const reopened=payload(await renderOfflineWorkspace('Source',runtime(),renderer.settings));
    assert.deepEqual(reopened,p);
    createNativeWorkspaceRenderer(f.bindings,reopened).pdf('Source');
    const {name,args}=f.calls[0];
    assert.equal(name,options.pdfA==='2b'?'renderPdfConfiguredArchival':'renderPdfConfiguredMulti');
    assert.equal(args.length,options.pdfA==='2b'?38:27);
    if(options.pdfA==='2b') assert.deepEqual(args.slice(36),['2b',options.pdfAStrict??false]);
  }
});

test('invalid archival policy rejects before initializing or creating the HTML shell',async()=>{
  for(const options of [{pdfA:'3b'},{pdfA:null},{pdfA:true},{pdfAStrict:true},
    {pdfA:'off',pdfAStrict:true},{pdfA:'2b',pdfAStrict:'true'},{pdfAStrict:null}]) {
    reset();
    await assert.rejects(renderOfflineWorkspace('Source',runtime(),options),{code:'INVALID_OPTIONS'});
    assert.deepEqual(state.calls,[]);
  }
});

test('saved archival workspaces refuse missing or too-old native bindings without ordinary fallback',async()=>{
  for(const [arity,grid] of [[null,undefined],[37,undefined],[38,12]]) {
    reset();
    const p=payload(await renderOfflineWorkspace('Source',runtime(),{pdfA:'2b',baselineGridPt:grid}));
    const f=pdfBindings(arity);
    assert.throws(()=>createNativeWorkspaceRenderer(f.bindings,p),{code:'UNSUPPORTED_WASM_PACKAGE'});
    assert.deepEqual(f.calls,[]);
  }
});

test('invalid or incompatible PDF typesetting is refused before runtime initialization',async()=>{
  for(const options of [{baselineGridPt:12,fitToPages:2},{baselineGridPt:145},
    {strictPagination:'true'},{footnoteBacklinks:'true'},{footnoteBacklinks:null},{footnoteBacklinks:1},
    {splitFootnotes:'true'},{splitFootnotes:null},{splitFootnotes:1},
    {typography:{pareto:1}},{microtype:'unknown'},{fitToPages:0}]) {
    reset();await assert.rejects(renderOfflineWorkspace('x',runtime(),options));assert.equal(state.calls.length,0);
  }
});

test('public output contains runtime/assets, enforces offline CSP and preserves result helpers',async()=>{
  reset();
  const result=await renderOfflineWorkspace('Café 中 😀',runtime(),{title:'Title',font:'serif',toc:true,pdfImages:[{destination:'a.png',bytes:Uint8Array.of(3,4)}]});
  const p=payload(result);
  assert.equal(result.sourceLength,Buffer.byteLength('Café 中 😀'));
  assert.equal(p.options.title,'Title'); assert.equal(p.options.font,'serif'); assert.equal(p.options.toc,true);
  assert.equal(p.images[0].bytes,'AwQ='); assert.deepEqual([...Buffer.from(p.wasm,'base64')],[...wasm()]);
  assert.match(result.text(),/<head>\n<meta http-equiv="Content-Security-Policy"/);
  assert.match(result.text(),/'wasm-unsafe-eval'/); assert.doesNotMatch(result.text(),/'unsafe-eval'/);
  assert.ok(result.text().indexOf('bootNativeWorkspace') < result.text().lastIndexOf("window.addEventListener('fmd-native-ready'"));
  assert.equal(await result.blob().text(),result.text()); assert.equal(result.blob().type,'text/html; charset=utf-8');
  assert.equal(result.filename('named'),'named.html'); assert.equal(result.diagnostics[0].message,'initial diagnostic');
  assert.ok(Object.isFrozen(result)); assert.equal(state.calls[0].kind,'init');
  assert.deepEqual([...state.calls[0].bytes],[...wasm()]);
});

test('capture owns source, scalar settings and exact image/font/runtime views before asynchronous init',async()=>{
  reset(); let release;
  state.gate=new Promise(resolve=>{release=resolve;});
  const backing=Uint8Array.of(99,1,2,3,88), font=Uint8Array.of(6,7), module=wasm();
  let source='# Before';
  const options={title:'before',fontScale:1.25,pdfImages:[{destination:' before.png ',bytes:new DataView(backing.buffer,1,3)}],fontAssets:[{slot:'body-regular',weight:555,bytes:font}]};
  const supplied={bindings:'// original\nexport default async function() {}',wasm:module};
  const pending=renderOfflineWorkspace({toString:()=>source},supplied,options);
  backing.fill(0);font.fill(0);module.fill(0);source='# After';
  options.title='after';options.fontScale=2;options.pdfImages[0].destination='after'; options.pdfImages.length=0;
  options.fontAssets[0].slot='mono-regular';options.fontAssets[0].weight=999;supplied.bindings='changed';
  release(); const result=await pending; const p=payload(result);
  assert.deepEqual([...Buffer.from(p.wasm,'base64')],[...wasm()]);
  assert.equal(p.bindings,'// original\nexport default async function() {}');
  assert.equal(p.options.title,'before');assert.equal(p.options.fontScale,1.25);
  assert.deepEqual(p.images,[{destination:'before.png',bytes:'AQID'}]);
  assert.deepEqual(p.fonts,[{slot:'body-regular',weight:555,bytes:'Bgc='}]);
  assert.equal(state.calls[1].source,'# Before');assert.deepEqual([...state.calls[0].bytes],[...wasm()]);
});

test('base64 chunk boundaries preserve exact byte views, including pooled Buffer and typed-array slices',async()=>{
  for(const size of [1,2,3,24575,24576,24577,49157]) {
    reset(); const backing=Buffer.alloc(size+10); for(let i=0;i<backing.length;i++) backing[i]=i%251;
    const bytes=backing.subarray(3,size+3);
    const p=payload(await renderOfflineWorkspace('x',runtime(),{pdfImages:[{destination:'x.png',bytes}]}));
    assert.deepEqual(Buffer.from(p.images[0].bytes,'base64'),bytes);
  }
});

test('script terminators and tokenizer-state attacks remain inert JSON, including binding source',async()=>{
  reset(); const hostile='</ScRiPt><script>alert(1)</script>\n<!--<script>--></script>\u2028\u2029';
  const r=runtime();r.bindings='// '+hostile;
  const result=await renderOfflineWorkspace(hostile,r,{title:hostile,pdfImages:[{destination:'</script>.png',bytes:Uint8Array.of(1)}]});
  const data=result.text().split('<script type="application/json" id="fmd-native-runtime">')[1].split('</script>')[0];
  assert.doesNotMatch(data,/[<\u2028\u2029]/);
  assert.equal(JSON.parse(data).bindings,r.bindings);
  assert.equal((result.text().match(/<script(?:\s|>)/g)||[]).length,4);
});

test('old compiled controllers fail explicitly even when Markdown contains the new protocol text',async()=>{
  reset();state.legacy=true;
  await assert.rejects(renderOfflineWorkspace("window.addEventListener('fmd-native-ready'",runtime()), {code:'UNSUPPORTED_WASM_PACKAGE'});
});

test('counts reject sparse/oversized arrays before reading their entries or initializing WASM',async()=>{
  for(const key of ['pdfImages','fontAssets']) {
    reset(); let reads=0; const list=new Array(key==='pdfImages'?4097:6);
    Object.defineProperty(list,0,{get(){reads++;throw Error('entry read');}});
    await assert.rejects(renderOfflineWorkspace('x',runtime(),{[key]:list}),/at most/);
    assert.equal(reads,0);assert.equal(state.calls.length,0);
  }
});

test('invalid options, duplicates, malformed strings and binary inputs fail before init',async()=>{
  const cases=[
    [{font:'unknown'},/font/], [{darkMode:'dark'},/darkMode/], [{fontScale:NaN},/fontScale/],
    [{fontScale:4},/fontScale/], [{toc:'yes'},/boolean/], [{tocDepth:7},/tocDepth/],
    [{metadataEpochSeconds:-1},/metadata/], [{title:'\ud800'},/surrogate/],
    [{allowRawHtml:true},/Unsupported/], [{customCss:'雪'.repeat(350000)},/UTF-8 limit/],
    [{pdfImages:[{destination:'x',bytes:Uint8Array.of(1)},{destination:' x ',bytes:Uint8Array.of(2)}]},/unique/],
    [{pdfImages:[{destination:'a\n.png',bytes:Uint8Array.of(1)}]},/control/],
    [{fontAssets:[{slot:'bad',bytes:Uint8Array.of(1)}]},/slot/],
    [{fontAssets:[{slot:'body-bold',weight:1001,bytes:Uint8Array.of(1)}]},/weight/],
    [{fontAssets:[{slot:'body-bold',bytes:Uint8Array.of(1)},{slot:'body-bold',bytes:Uint8Array.of(2)}]},/unique/],
    [{pdfImages:[{destination:'x',bytes:new Uint8Array()}]},/length/],
    [{pdfImages:[{destination:'x',bytes:new Uint8Array(new SharedArrayBuffer(1))}]},TypeError],
  ];
  for(const [options,pattern] of cases) {
    reset();await assert.rejects(renderOfflineWorkspace('x',runtime(),options),pattern);assert.equal(state.calls.length,0);
  }
  reset();const detached=Uint8Array.of(1);structuredClone(detached.buffer,{transfer:[detached.buffer]});
  await assert.rejects(renderOfflineWorkspace('x',runtime(),{pdfImages:[{destination:'x',bytes:detached}]}),TypeError);
  await assert.rejects(renderOfflineWorkspace('x',{bindings:'a',wasm:Uint8Array.of(1)}),/WebAssembly/);
  await assert.rejects(renderOfflineWorkspace('\udc00',runtime()),/surrogate/);
  assert.equal(state.calls.length,0);
});

test('aggregate limits reject before initialization and separate calls never share captured resources',async()=>{
  reset();const bytes=new Uint8Array(32*1024*1024);
  await assert.rejects(renderOfflineWorkspace('x',runtime(),{pdfImages:Array.from({length:5},(_,i)=>({destination:String(i),bytes}))}),/combined/);
  assert.equal(state.calls.length,0);
  const outputs=await Promise.all([1,2].map(value=>renderOfflineWorkspace(String(value),runtime(),{pdfImages:[{destination:'x',bytes:Uint8Array.of(value)}]})));
  assert.equal(payload(outputs[0]).images[0].bytes,'AQ=='); assert.equal(payload(outputs[1]).images[0].bytes,'Ag==');
});


test('native but pre-worker controllers are refused even when source advertises the marker', async()=>{
  reset(); state.preWorker=true;
  const source="fmd-async-preview-v1 window.addEventListener('fmd-native-ready'";
  await assert.rejects(renderOfflineWorkspace(source,runtime()), {code:'UNSUPPORTED_WASM_PACKAGE'});
  assert.equal(state.calls.filter(call=>call.kind==='render').length,1);
  reset();
});

test('one-shot workspace captures paper and running bands before initialization and reopens the complete PDF request',async()=>{
  reset();let release;state.gate=new Promise(resolve=>{release=resolve;});
  const running={header:{left:'{chapter}',right:'{section}',rule:true,image:{dest:' logo.png ',position:'right',heightPt:20}},
    footer:{center:'{page} / {pages}'},skipFirstPage:true};
  const page={size:{widthPt:792,heightPt:612},margins:{topPt:24,rightPt:36,bottomPt:48,leftPt:60}};
  const pending=renderOfflineWorkspace('Source',runtime(),{page,running,pdfImages:[{destination:'logo.png',bytes:Uint8Array.of(1,2,3)}]});
  running.header.left='Changed';running.header.image.dest='other.png';page.size.widthPt=500;page.margins.leftPt=1;release();
  const p=payload(await pending);
  assert.deepEqual(p.options.pageGeometry,[792,612,24,36,48,60]);
  assert.deepEqual(p.options.running,{header:{left:'{chapter}',right:'{section}',rule:true,image:{dest:'logo.png',position:'right',heightPt:20}},
    footer:{center:'{page} / {pages}'},skipFirstPage:true});
  assert.deepEqual(state.calls.find(call=>call.kind==='render').options,{title:undefined,lang:undefined});
  const f=pdfBindings(null);delete f.bindings.renderPdfConfiguredPage;
  const renderer=createNativeWorkspaceRenderer(f.bindings,p);
  renderer.pdf('Current source');
  assert.equal(f.calls[0].name,'renderPdfConfiguredRunningImages');assert.equal(f.calls[0].args.length,35);
  assert.deepEqual([...f.calls[0].args[27]],[792,612,24,36,48,60]);
  assert.deepEqual(f.calls[0].args[28],['{chapter}','','{section}','','{page} / {pages}','']);
  assert.deepEqual(f.calls[0].args.slice(29,33),[true,false,true,['logo.png','']]);
  assert.deepEqual([...f.calls[0].args[33]],[1,0]);assert.deepEqual([...f.calls[0].args[34]],[20,0]);
});

test('one-shot paper and running options use their shared admission before initialization',async()=>{
  let reads=0;
  const accessor=Object.defineProperty({},'left',{get(){reads++;return 'wrong';}});
  for(const options of [
    {page:null},{page:{size:'a3'}},{page:{margins:-1}},{page:{size:{widthPt:144,heightPt:144},margins:72}},
    {running:null},{running:{header:accessor}},{running:{header:{left:'\ud800'}}},
    {running:{header:{left:'é'.repeat(2049)}}},{running:{skipFirstPage:true}},
    {running:{header:{image:{dest:'x',heightPt:0}}}},
  ]) {
    reset();await assert.rejects(renderOfflineWorkspace('Source',runtime(),options));assert.deepEqual(state.calls,[]);
  }
  assert.equal(reads,0);
  reset();const p=payload(await renderOfflineWorkspace('Source',runtime(),{running:{header:{left:''},skipFirstPage:false}}));
  const f=pdfBindings(null);delete f.bindings.renderPdfConfiguredRunning;
  createNativeWorkspaceRenderer(f.bindings,p).pdf('Source');
  assert.equal(f.calls[0].name,'renderPdfConfiguredMulti');assert.equal(f.calls[0].args.length,27);
});

test('one-shot workspaces capture their stylesheet before initialization and isolate it from the editor shell', async () => {
  reset();
  const css = '/* Café */\r\nmain{color:teal}';
  const options = {customCss: css};
  const output = renderOfflineWorkspace('Text', runtime(), options);
  options.customCss = 'p{color:red}';
  const workspace = await output;
  assert.equal(payload(workspace).options.customCss, css);
  assert.deepEqual(state.calls.find(call => call.kind === 'render').options, {title: undefined, lang: undefined});
  assert.match(workspace.text(), /Preview pending: the document stylesheet/);
});
