import sys,os,tempfile
sys.path.insert(0,os.path.dirname(__file__))
from cdp import *
exe=sys.argv[1];srv=ThreadingHTTPServer(("127.0.0.1",0),H);threading.Thread(target=srv.serve_forever,daemon=True).start()
b=Browser(exe,tempfile.mkdtemp(),"--autoplay-policy=no-user-gesture-required");x=b.page(f"http://127.0.0.1:{srv.server_port}/")
print(exe,b.ev(x,"""(async()=>{
await new Promise((r,j)=>{const s=document.createElement('script');s.src='https://cdn.jsdelivr.net/npm/shaka-player@4.11.7/dist/shaka-player.compiled.js';s.onload=r;s.onerror=()=>j('no shaka');document.head.append(s)});
const v=document.createElement('video');v.muted=true;document.body.append(v);const p=new shaka.Player();await p.attach(v);
p.configure({drm:{servers:{'com.widevine.alpha':'https://cwip-shaka-proxy.appspot.com/no_auth'}}});
try{await p.load('https://storage.googleapis.com/shaka-demo-assets/angel-one-widevine/dash.mpd')}catch(e){return 'shaka error '+e.code+' '+JSON.stringify(e.data)}
await v.play();const t0=performance.now();while(v.currentTime<4&&performance.now()-t0<20000)await new Promise(r=>setTimeout(r,200));
return JSON.stringify({time:v.currentTime,drm:p.drmInfo()?.keySystem,encrypted:!!v.mediaKeys,frames:v.getVideoPlaybackQuality(),size:[v.videoWidth,v.videoHeight],err:v.error?.message})})()"""));b.close()
