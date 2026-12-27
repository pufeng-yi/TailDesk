import {useCallback,useEffect,useRef,useState} from 'react';
import {api} from './bridge';
import {defaults,type Preferences,type ViewState} from './types';
export function validatePolicy(x:Preferences['policy']){if(!Number.isInteger(x.port)||x.port<1||x.port>65535)return '端口须为 1–65535 的单个整数';if(!Number.isInteger(x.intervalSeconds)||x.intervalSeconds<5||x.intervalSeconds>3600||!Number.isInteger(x.timeoutMs)||x.timeoutMs<200||x.timeoutMs>10000||!Number.isInteger(x.retries)||x.retries<0||x.retries>2)return '预检参数超出允许范围';return '';}
function validate(p:Preferences){if(!/^#[0-9a-fA-F]{6}$/.test(p.accent))return '强调色须为 #RRGGBB';if(!Number.isInteger(p.radius)||!Number.isInteger(p.fontSize)||!Number.isInteger(p.panelOpacity)||p.radius<0||p.radius>24||p.fontSize<12||p.fontSize>20||p.panelOpacity<86||p.panelOpacity>100)return '外观参数超出允许范围';return validatePolicy(p.policy);}
export function useRuntime(){
 const [view,setView]=useState<ViewState|null>(null),[preferences,setPreferences]=useState<Preferences>(defaults),[status,setStatus]=useState(''),[error,setError]=useState(''),[pending,setPending]=useState(false);
 const ref=useRef<{view:ViewState|null;draft:Preferences;generation:number;saved:number;saving:boolean;cancel:number;timer:ReturnType<typeof setTimeout>|null;waiters:((ok:boolean)=>void)[]}>({view:null,draft:defaults(),generation:0,saved:0,saving:false,cancel:0,timer:null,waiters:[]});
 const settle=(ok:boolean)=>{for(const done of ref.current.waiters.splice(0))done(ok);};
 const receive=useCallback((v:ViewState)=>{ref.current.view=v;setView(v);if(ref.current.generation===ref.current.saved){ref.current.draft=v.preferences;setPreferences(v.preferences);}},[]);
 const saveRef=useRef<()=>Promise<void>>(async()=>{});
 saveRef.current=async()=>{
  const r=ref.current;if(r.saving||r.generation===r.saved||!r.view)return;
  const message=validate(r.draft);if(message){setError(message);setStatus('未保存');settle(false);return;}
  r.saving=true;const generation=r.generation;const token=r.cancel;const draft=structuredClone(r.draft);setStatus('正在保存…');
  try{let result:ViewState;try{result=await api.save(draft,r.view.configRevision);}catch(e){if(token!==r.cancel)return;if(!String(e).includes('更新'))throw e;const fresh=await api.get();if(token!==r.cancel)return;r.view=fresh;result=await api.save(draft,fresh.configRevision);}
   if(token!==r.cancel){receive(await api.get());return;}
   r.saved=Math.max(r.saved,generation);r.view=result;setView(result);setError('');if(r.generation===generation){r.draft=result.preferences;setPreferences(result.preferences);setStatus('已保存到本机');setPending(false);settle(true);}
  }catch(e){setError(String(e));setStatus('未保存');settle(false);}
  finally{r.saving=false;if(r.generation!==generation&&r.generation!==r.saved){r.timer=setTimeout(()=>void saveRef.current(),200);}}
 };
 const edit=useCallback((fn:(p:Preferences)=>Preferences)=>{const r=ref.current;r.draft=fn(structuredClone(r.draft));r.generation++;setPreferences(r.draft);setPending(true);setStatus('即时预览');if(r.timer)clearTimeout(r.timer);r.timer=setTimeout(()=>void saveRef.current(),350);},[]);
 const cancelDraft=useCallback(()=>{const r=ref.current;if(r.timer)clearTimeout(r.timer);r.cancel++;r.generation++;r.saved=r.generation;if(r.view){r.draft=r.view.preferences;setPreferences(r.draft);}for(const done of r.waiters.splice(0))done(false);setPending(false);setError('');setStatus('');},[]);
 const flush=useCallback(async()=>{const r=ref.current;if(r.generation===r.saved)return true;if(r.timer)clearTimeout(r.timer);return new Promise<boolean>(resolve=>{r.waiters.push(resolve);void saveRef.current();});},[]);
 const action=useCallback(async<T,>(fn:()=>Promise<T>)=>{try{setError('');const value=await fn();const fresh=await api.get();receive(fresh);return value;}catch(e){setError(String(e));return undefined;}},[receive]);
 useEffect(()=>{let alive=true;const update=()=>api.get().then(v=>{if(alive)receive(v);}).catch(e=>{if(alive)setError(String(e));});void update();const timer=setInterval(()=>void update(),1000);return()=>{alive=false;clearInterval(timer);if(ref.current.timer)clearTimeout(ref.current.timer);};},[receive]);
 return {view,preferences,edit,status,error,setError,pending,cancelDraft,flush,action,receive};
}
