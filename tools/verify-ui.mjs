import {chromium} from 'playwright';
import {createServer} from 'node:http';
import {readFile,mkdir,writeFile} from 'node:fs/promises';
import path from 'node:path';
import {fileURLToPath} from 'node:url';
import assert from 'node:assert/strict';
const root=path.resolve(path.dirname(fileURLToPath(import.meta.url)),'..');
const output=path.join(root,'evidence','previews');await mkdir(output,{recursive:true});
const temp=path.join(root,'.browser-temp');await mkdir(temp,{recursive:true});process.env.TEMP=temp;process.env.TMP=temp;
const dist=path.join(root,'dist');
const mime={'.html':'text/html; charset=utf-8','.js':'text/javascript; charset=utf-8','.css':'text/css; charset=utf-8','.svg':'image/svg+xml','.png':'image/png'};
const server=createServer(async(req,res)=>{try{let file=path.resolve(dist,'.'+decodeURIComponent(new URL(req.url,'http://127.0.0.1').pathname));if(file===dist)file=path.join(dist,'index.html');if(!file.startsWith(dist+path.sep))throw Error('outside assets');const bytes=await readFile(file);res.writeHead(200,{'content-type':mime[path.extname(file)]||'application/octet-stream','content-security-policy':"default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; object-src 'none'"});res.end(bytes);}catch{res.writeHead(404);res.end();}});
await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));const base=`http://127.0.0.1:${server.address().port}`;
const errors=[],blocked=[],dialogs=[],results=[];let browser;
const click=async(page,selector)=>page.evaluate(s=>{const el=document.querySelector(s);if(!el)throw Error('missing '+s);el.click();},selector);
const setInput=async(page,selector,value)=>page.evaluate(({s,value})=>{const el=document.querySelector(s);if(!el)throw Error('missing '+s);const proto=el instanceof HTMLTextAreaElement?HTMLTextAreaElement.prototype:HTMLInputElement.prototype;Object.getOwnPropertyDescriptor(proto,'value').set.call(el,String(value));el.dispatchEvent(new Event('input',{bubbles:true}));el.dispatchEvent(new Event('change',{bubbles:true}));},{s:selector,value});
async function waitSaved(page){await page.waitForFunction(()=>document.querySelector('.app-shell')?.getAttribute('data-saving')==='false');}
async function verifyBounds(page,name){const result=await page.evaluate(()=>({width:innerWidth,scroll:document.documentElement.scrollWidth,bad:[...document.querySelectorAll('.workspace .device-actions,.settings-footer,.brand-bar,.client-entry')].filter(el=>{const r=el.getBoundingClientRect();return r.width&& (r.left< -1||r.right>innerWidth+1);}).map(el=>el.className)}));assert.ok(result.scroll<=result.width+1,`${name}: horizontal overflow ${JSON.stringify(result)}`);assert.deepEqual(result.bad,[],`${name}: clipped actions`);results.push({name,...result});}
async function screenshot(page,name){await verifyBounds(page,name);await page.screenshot({path:path.join(output,name+'.png'),fullPage:true,animations:'disabled'});}
async function prepare(context){await context.route('**/*',async route=>{const url=route.request().url();if(url.startsWith(base+'/')||url.startsWith('data:'))return route.continue();blocked.push(new URL(url).origin);return route.abort();});const page=await context.newPage();page.on('pageerror',e=>errors.push(String(e)));page.on('dialog',async d=>{dialogs.push(d.type());await d.dismiss();});await page.goto(base,{waitUntil:'networkidle'});await page.waitForSelector('.workspace .device');return page;}
try{
 browser=await chromium.launch({channel:'msedge',headless:true,args:['--no-first-run','--no-default-browser-check','--disable-background-networking','--disable-component-update','--disable-sync','--disable-extensions','--disable-features=Translate'],env:{...process.env,TEMP:temp,TMP:temp}});
 const context=await browser.newContext({viewport:{width:1120,height:860},colorScheme:'light',acceptDownloads:false});const page=await prepare(context);
 // 确认首屏展示链路状态（直连/中继/空闲）与非默认端口标记
 const initialText=await page.locator('.workspace').textContent();
 assert.ok(initialText.includes('直连 (P2P)')&&initialText.includes('中继 (DERP: SIN)')&&initialText.includes('空闲 / 待建连')&&initialText.includes(':21119'),'missing link or custom port badges');
 results.push({name:'link-and-custom-port-badges',passed:true});
 await screenshot(page,'01-clean-list');
 await click(page,'[data-testid="settings-toggle"]');await click(page,'[data-testid="preset-soft"]');await waitSaved(page);await page.waitForFunction(()=>document.querySelector('.app-shell')?.classList.contains('cards'));
 await screenshot(page,'02-soft-cards');
 await click(page,'[data-testid="preset-compact"]');await waitSaved(page);await page.waitForFunction(()=>document.documentElement.dataset.theme==='dark');
 await click(page,'[data-testid="settings-toggle"]');await screenshot(page,'03-dark-compact');
 await click(page,'[data-testid="settings-toggle"]');await click(page,'[data-testid="preset-clean"]');await waitSaved(page);await screenshot(page,'04-appearance-settings');
 await click(page,'.workspace .favorite');await page.waitForFunction(()=>!window.__TAIL_PROBE_PREVIEW__.state().devices[0].preference.favorite);
 await click(page,'[data-testid="tab-devices"]');
 // 验证只读节点摘要、快捷复制与设备自定义端口编辑/校验
 const summaryText=await page.locator('[data-testid="node-summary"]').textContent();
 assert.ok(summaryText.includes('workstation.test.ts.net')&&summaryText.includes('TCP 21119'),'node summary missing expected fields');
 await click(page,'[data-testid="copy-endpoint"]');
 await page.waitForFunction(()=>document.querySelector('[role="status"]')?.textContent.includes('100.90.0.20:21119'));
 await setInput(page,'[aria-label="设备自定义端口"]',0);await click(page,'[data-testid="save-device"]');
 await page.waitForFunction(()=>document.querySelector('[role="status"]')?.textContent.includes('1–65535'));
 await setInput(page,'[aria-label="设备备注"]','办公主机 · 自定义备注');await setInput(page,'[aria-label="设备分组"]','工作');await setInput(page,'[aria-label="设备自定义端口"]',22119);await click(page,'[data-testid="save-device"]');await page.waitForFunction(()=>window.__TAIL_PROBE_PREVIEW__.state().devices[0].preference.alias==='办公主机 · 自定义备注'&&window.__TAIL_PROBE_PREVIEW__.state().devices[0].effectivePort===22119);assert.equal(await page.evaluate(()=>window.__TAIL_PROBE_PREVIEW__.state().devices[0].preference.favorite),false);results.push({name:'device-editor-custom-port-summary-and-copy',passed:true});
 await screenshot(page,'05-device-settings');
 // 验证单设备立即检测按钮
 await click(page,'[aria-label="立即检测 家中 Mac"]');
 await page.waitForFunction(()=>window.__TAIL_PROBE_PREVIEW__.state().devices[1].state==='Reachable');
 results.push({name:'single-device-probe-button',passed:true});
 await click(page,'[data-testid="tab-general"]');await click(page,'.config-actions button:first-child');await page.waitForFunction(()=>document.querySelector('[aria-label="配置 JSON"]').value.includes('preferences'));
 const exported=await page.evaluate(()=>JSON.parse(document.querySelector('[aria-label="配置 JSON"]').value));assert.deepEqual(Object.keys(exported).sort(),['devices','preferences','version']);assert.equal(exported.devices['v2:'+'1'.repeat(64)].port,22119);
 exported.devices['v2:'+'1'.repeat(64)].alias='导入后的设备备注';await setInput(page,'[aria-label="配置 JSON"]',JSON.stringify(exported));await click(page,'.config-actions button:nth-child(2)');await page.waitForFunction(()=>window.__TAIL_PROBE_PREVIEW__.state().devices[0].preference.alias==='导入后的设备备注');await click(page,'[data-testid="tab-devices"]');assert.equal(await page.locator('[aria-label="设备备注"]').inputValue(),'导入后的设备备注');results.push({name:'config-import-updates-open-editor',passed:true});
 await click(page,'[data-testid="tab-connection"]');await setInput(page,'[aria-label="RustDesk 直接访问端口"]',0);await click(page,'[data-testid="apply-policy"]');await page.waitForFunction(()=>document.querySelector('[role="status"]')?.textContent.includes('端口须为'));assert.equal(await page.evaluate(()=>window.__TAIL_PROBE_PREVIEW__.state().preferences.policy.port),21118);assert.equal(await page.locator('.app-shell').getAttribute('data-saving'),'false');await click(page,'.editor-actions button:nth-child(2)');
 await click(page,'[data-testid="tab-appearance"]');await setInput(page,'[aria-label="自定义强调色"]','#');await page.waitForFunction(()=>document.querySelector('[role="status"]')?.textContent.includes('强调色须为'));await click(page,'[data-testid="tab-connection"]');await setInput(page,'[aria-label="RustDesk 直接访问端口"]',23118);await click(page,'[data-testid="apply-policy"]');await page.waitForFunction(()=>document.querySelector('.app-shell')?.getAttribute('aria-busy')==='false');assert.equal(await page.evaluate(()=>window.__TAIL_PROBE_PREVIEW__.state().preferences.policy.port),21118);await click(page,'.editor-actions button:nth-child(2)');await click(page,'[data-testid="tab-appearance"]');await setInput(page,'[aria-label="自定义强调色"]','#2563eb');await waitSaved(page);assert.equal(await page.evaluate(()=>window.__TAIL_PROBE_PREVIEW__.state().preferences.policy.port),21118);
 await click(page,'[data-testid="tab-connection"]');await setInput(page,'[aria-label="RustDesk 直接访问端口"]',23118);await click(page,'[data-testid="apply-policy"]');await page.waitForFunction(()=>window.__TAIL_PROBE_PREVIEW__.state().preferences.policy.port===23118);await setInput(page,'[aria-label="RustDesk 直接访问端口"]',21118);await click(page,'[data-testid="apply-policy"]');await page.waitForFunction(()=>window.__TAIL_PROBE_PREVIEW__.state().preferences.policy.port===21118);results.push({name:'policy-explicit-apply-invalid-input-and-cancel-isolation',passed:true});
 await click(page,'[data-testid="reset-defaults"]');await click(page,'.inline-confirm.important button');await page.waitForFunction(()=>window.__TAIL_PROBE_PREVIEW__.state().devices[0].preference.alias===''&&window.__TAIL_PROBE_PREVIEW__.state().devices[0].effectivePort===21118);results.push({name:'restore-defaults-inline-confirmation',passed:true});
 await click(page,'[data-testid="settings-toggle"]');await click(page,'[data-testid="ready-filter"]');await waitSaved(page);await page.waitForFunction(()=>document.querySelectorAll('.workspace .device').length===2);results.push({name:'ready-only-filter',visibleDevices:2});
 await page.evaluate(()=>window.__TAIL_PROBE_PREVIEW__.scenario('offline'));await page.waitForFunction(()=>document.querySelector('.empty-state'));await verifyBounds(page,'all-offline-with-ready-filter');
 await page.evaluate(()=>window.__TAIL_PROBE_PREVIEW__.scenario('empty'));await page.waitForFunction(()=>document.querySelector('.empty-state h2')?.textContent.includes('暂时没有'));await screenshot(page,'06-empty-state');
 const narrowContext=await browser.newContext({viewport:{width:420,height:950},deviceScaleFactor:2,colorScheme:'light',acceptDownloads:false});const narrow=await prepare(narrowContext);
 await narrow.evaluate(()=>window.__TAIL_PROBE_PREVIEW__.scenario('long'));await narrow.waitForFunction(()=>document.querySelector('.device-title')?.textContent.includes('跨区域'));
 await click(narrow,'[data-testid="settings-toggle"]');await setInput(narrow,'[aria-label="字号"]',20);await waitSaved(narrow);await screenshot(narrow,'07-narrow-high-dpi');
 await click(narrow,'[data-testid="tab-general"]');await screenshot(narrow,'08-narrow-general');
 console.log(JSON.stringify({diagnostic:{errors,dialogs,blocked}}));
 await writeFile(path.join(root,'evidence','frontend-diagnostic.json'),JSON.stringify({errors,dialogs,blocked},null,2));
 assert.equal(errors.length,0,errors.join('\n'));assert.equal(dialogs.length,0);
 // 外部请求始终拦截。若本机软件向浏览器注入脚本，可显式允许其来源出现在诊断报告中。
 const expectedOrigin=process.env.TAILPROBE_EXPECT_BLOCKED_ORIGIN;
 assert.ok(blocked.every(origin=>origin===expectedOrigin),'unexpected external resource origin');
 const report={renderer:'installed Edge in headless mode, isolated temporary profile',actualProductionReactBuild:true,mode:'mock devices only',osMouseKeyboardClipboardActions:0,desktopScreenshots:0,nativeTauriLaunched:false,realClientsLaunched:false,externalRequestsAllowed:0,blockedInjectedScriptOrigins:[...new Set(blocked)],blockedRequestCount:blocked.length,browserDialogs:dialogs,pageErrors:errors,checks:results,previews:8};
 await writeFile(path.join(root,'evidence','frontend-verification.json'),JSON.stringify(report,null,2));console.log(JSON.stringify(report,null,2));
}finally{if(browser)await browser.close();await new Promise(resolve=>server.close(resolve));}
