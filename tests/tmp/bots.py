import sys,os,tempfile,time,threading
sys.path.insert(0,os.path.dirname(__file__))
from cdp import *
exe=sys.argv[1]
def go(name,url,wait,js):
    try:
        b=Browser(exe,tempfile.mkdtemp());x=b.page(url);time.sleep(wait)
        print(f"##### {name}\n{b.ev(x,js)}\n",flush=True);b.close()
    except Exception as e:print("#####",name,repr(e),flush=True)
J=[("navigator","https://example.com/",1,"(async()=>{const g=document.createElement('canvas').getContext('webgl'),i=g&&g.getExtension('WEBGL_debug_renderer_info');return JSON.stringify([navigator.userAgent,navigator.platform,await navigator.userAgentData.getHighEntropyValues(['architecture','bitness','platformVersion']),g&&g.getParameter(i.UNMASKED_RENDERER_WEBGL)])})()"),
("sannysoft","https://bot.sannysoft.com/",8,"[...document.querySelectorAll('table tr')].filter(r=>r.querySelector('.failed,.warn')).map(r=>r.innerText).join('\\n')+'\\nrows '+document.querySelectorAll('table tr').length+' passed '+document.querySelectorAll('.passed').length"),
("incolumitas","https://bot.incolumitas.com/",14,"(t=>'OK '+(t.match(/\"OK\"/g)||[]).length+' FAIL '+(t.match(/\"[^\"]+\": \"FAIL\"/g)||[]).join())(document.body.innerText)"),
("creepjs","https://abrahamjuliot.github.io/creepjs/",25,"document.body.innerText.split('\\n').filter(l=>/headless|stealth|trust|lies|gpu|ANGLE|confidence/i.test(l)).slice(0,30).join('\\n')"),
("deviceandbrowserinfo","https://deviceandbrowserinfo.com/are_you_a_bot",12,"document.body.innerText.slice(0,1800)"),
("rebrowser","https://bot-detector.rebrowser.net/",8,"document.body.innerText.slice(0,2500)")]
for i in range(0,6,3):
    t=[threading.Thread(target=go,args=j) for j in J[i:i+3]]
    [a.start() for a in t];[a.join() for a in t]
