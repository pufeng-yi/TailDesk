import {invoke} from '@tauri-apps/api/core';
import {defaults,defaultDevice,type ViewState,type Preferences,type DevicePreference,type ConnectionMode} from './types';
export const desktop=Boolean((window as unknown as Record<string,unknown>).__TAURI_INTERNALS__);
const clone=<T,>(v:T):T=>structuredClone(v);
function syncEffectivePorts(state:ViewState){
 const fallback=state.preferences.policy.port;
 for(const d of state.devices)d.effectivePort=d.preference.port??fallback;
}
function seed():ViewState{const t=Date.now();return {version:'2.1.0',configRevision:0,preferences:defaults(),devices:[
 {key:'v2:'+'1'.repeat(64),identityToken:'a'.repeat(64),name:'设计工作站',dnsName:'workstation.test.ts.net',tags:[],os:'windows',ip:'100.90.0.20',online:true,own:true,authorized:true,linkMode:'direct',linkLabel:'直连 (P2P)',relay:null,lastSeen:null,effectivePort:21119,state:'Reachable',stateLabel:'端口可达',elapsedMs:24,checkedAt:t,attempts:1,preference:{...defaultDevice(),alias:'设计工作站',group:'常用设备',favorite:true,pinned:true,port:21119}},
 {key:'v2:'+'2'.repeat(64),identityToken:'b'.repeat(64),name:'home-mac',dnsName:'home-mac.test.ts.net',tags:[],os:'macOS',ip:'100.90.0.11',online:true,own:true,authorized:true,linkMode:'relay',linkLabel:'中继 (DERP: SIN)',relay:'SIN',lastSeen:null,effectivePort:21118,state:'Timeout',stateLabel:'连接超时',elapsedMs:3000,checkedAt:t,attempts:2,preference:{...defaultDevice(),alias:'家中 Mac',group:'家庭',favorite:true}},
 {key:'v2:'+'3'.repeat(64),identityToken:'c'.repeat(64),name:'lab-linux',dnsName:'lab-linux.test.ts.net',tags:['tag:lab'],os:'linux',ip:'100.90.0.31',online:false,own:true,authorized:true,linkMode:'offline',linkLabel:'离线',relay:null,lastSeen:new Date(t-7200_000).toISOString(),effectivePort:21118,state:'Offline',stateLabel:'设备离线',elapsedMs:0,checkedAt:null,attempts:0,preference:{...defaultDevice(),alias:'实验室主机',icon:'server',group:'实验室'}},
 {key:'v2:'+'4'.repeat(64),identityToken:'d'.repeat(64),name:'共享笔记本',dnsName:'shared-laptop.test.ts.net',tags:['tag:guest'],os:'windows',ip:'100.90.0.42',online:true,own:false,authorized:false,linkMode:'idle',linkLabel:'空闲 / 待建连',relay:null,lastSeen:null,effectivePort:21118,state:'Unselected',stateLabel:'待授权检测',elapsedMs:0,checkedAt:null,attempts:0,preference:defaultDevice()}
 ],networkName:'个人网络 · 脱敏示例',busy:false,notice:'',error:false,rounds:3,lastUpdate:t,nextUpdate:t+30000,visible:true,tailscale:{path:'C:/Program Files/Tailscale/tailscale.exe',trust:'已验证官方数字签名',trusted:true},rustdesk:{path:'E:/Apps/RustDesk/RustDesk.exe',trust:'已验证官方数字签名',trusted:true},notifications:[],autostartEnabled:false,configPath:'便携目录/data/settings.json'};}
let mock=seed();
type PreviewControls={scenario:(name:string)=>void;state:()=>ViewState;calls:()=>string[]};
const trace:string[]=[];
if(!desktop)(window as unknown as {__TAIL_PROBE_PREVIEW__:PreviewControls}).__TAIL_PROBE_PREVIEW__={scenario:(name)=>{const old=mock;mock=seed();mock.preferences=old.preferences;mock.configRevision=old.configRevision;syncEffectivePorts(mock);if(name==='offline')mock.devices.forEach(d=>{d.online=false;d.linkMode='offline';d.linkLabel='离线';d.state='Offline';d.stateLabel='设备离线';});if(name==='empty')mock.devices=[];if(name==='long')mock.devices[0].preference.alias='跨区域设计与协作工作站—这是一条用于检查窄窗口截断和高缩放布局的长设备备注';},state:()=>clone(mock),calls:()=>[...trace]};
async function call<T>(name:string,args:Record<string,unknown>={}):Promise<T>{
 if(desktop)return invoke<T>(name,args);
 trace.push(name);
 switch(name){
 case 'get_state':return clone(mock) as T;
 case 'save_preferences':mock.preferences=clone(args.preferences as Preferences);syncEffectivePorts(mock);mock.configRevision++;return clone(mock) as T;
 case 'save_device':{const pref=clone(args.preference as DevicePreference);if(pref.port!==undefined&&pref.port!==null&&(!Number.isInteger(pref.port)||pref.port<1||pref.port>65535))throw new Error('设备自定义端口须为 1–65535 的单个 TCP 端口。');if(pref.port===undefined)pref.port=null;const d=mock.devices.find(d=>d.key===args.key);if(d){d.preference=pref;d.effectivePort=pref.port??mock.preferences.policy.port;}mock.configRevision++;return clone(mock) as T;}
 case 'authorize_device':{const d=mock.devices.find(d=>d.key===args.key);if(d){if(d.identityToken!==args.identityToken)throw new Error('所见设备身份已改变');d.authorized=Boolean(args.allow);d.state=d.authorized?'Reachable':'Unselected';d.stateLabel=d.authorized?'端口可达':'待授权检测';d.checkedAt=Date.now();}return clone(mock) as T;}
 case 'refresh':mock.rounds++;mock.lastUpdate=Date.now();mock.nextUpdate=Date.now()+mock.preferences.policy.intervalSeconds*1000;return undefined as T;
 case 'probe_device':{const d=mock.devices.find(d=>d.key===args.key);if(!d||d.identityToken!==args.identityToken)throw new Error('所见设备身份已改变');if(!d.online||!d.authorized)throw new Error('目标离线、地址无效或尚未单独授权检测。');d.state='Reachable';d.stateLabel='端口可达';d.elapsedMs=19;d.attempts=1;d.checkedAt=Date.now();mock.lastUpdate=Date.now();mock.notice=`已完成单设备检测：${d.preference.alias||d.name} (TCP ${d.effectivePort})。`;return undefined as T;}
 case 'connect_device':{const d=mock.devices.find(d=>d.key===args.key);if(!d||d.identityToken!==args.identityToken)throw new Error('所见设备身份已改变');mock.notice=`演示${args.mode==='files'?'文件传输':'远程控制'}：已核对入口 (TCP ${d.effectivePort})，未启动客户端或访问设备。`;return undefined as T;}
 case 'reset_preferences':mock.preferences=defaults();mock.devices.forEach(d=>d.preference=defaultDevice());syncEffectivePorts(mock);mock.configRevision++;return clone(mock) as T;
 case 'export_preferences':{const data=JSON.stringify({version:2,preferences:mock.preferences,devices:Object.fromEntries(mock.devices.map(d=>[d.key,d.preference]))},null,2);return ['便携目录/data/exports/TailProbe-preferences-demo.json',data] as T;}
 case 'import_preferences':{const data=JSON.parse(args.text as string);if(Object.keys(data).some(k=>!['version','preferences','devices'].includes(k)))throw new Error('导入不能包含凭证、可信客户端路径或开机启动授权');if(data.version!==2||!data.preferences||!data.devices)throw new Error('偏好格式无效');mock.preferences={...defaults(),...data.preferences,fields:{...defaults().fields,...(data.preferences.fields||{})}};for(const d of mock.devices)if(data.devices[d.key])d.preference={...defaultDevice(),...data.devices[d.key]};syncEffectivePorts(mock);mock.configRevision++;return clone(mock) as T;}
 case 'set_autostart':mock.autostartEnabled=Boolean(args.enabled);return undefined as T;
 case 'clear_notifications':mock.notifications=[];return undefined as T;
 case 'discover_clients':mock.notice='演示：客户端自动定位入口可用，未执行本机程序。';return undefined as T;
 case 'trust_client':mock.notice='演示：不会信任或执行任何实际路径。';return clone(mock) as T;
 default:throw new Error('离屏预览不执行此原生操作');
 }
}
export const api={
 get:()=>call<ViewState>('get_state'),save:(preferences:Preferences,revision:number)=>call<ViewState>('save_preferences',{preferences,revision}),
 device:(key:string,preference:DevicePreference,revision:number)=>call<ViewState>('save_device',{key,preference,revision}),
 authorize:(key:string,identityToken:string,allow:boolean)=>call<ViewState>('authorize_device',{key,identityToken,allow}),refresh:()=>call<void>('refresh'),
 probeDevice:(key:string,identityToken:string)=>call<void>('probe_device',{key,identityToken}),
 connect:(key:string,identityToken:string,mode:ConnectionMode)=>call<void>('connect_device',{key,identityToken,mode}),
 reset:()=>call<ViewState>('reset_preferences',{confirmed:true}),export:()=>call<[string,string]>('export_preferences'),import:(text:string)=>call<ViewState>('import_preferences',{text}),
 autostart:(enabled:boolean)=>call<void>('set_autostart',{enabled,confirmed:true}),clearNotices:()=>call<void>('clear_notifications'),discover:()=>call<void>('discover_clients'),
 trust:(path:string,tailscale:boolean)=>call<ViewState>('trust_client',{path,tailscale,confirmed:true}),window:(action:'hide'|'quit'|'cancel-exit')=>call<void>('window_action',{action})
};
