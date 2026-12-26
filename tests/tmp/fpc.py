import asyncio,sys,tempfile,json
sys.path.insert(0,"/r/python")
from stophwright.async_api import async_playwright
from stophium import open_profile
J="""async()=>{const h=async b=>[...new Uint8Array(await crypto.subtle.digest('SHA-256',b))].slice(0,4).map(x=>x.toString(16).padStart(2,0)).join('');
const c=document.createElement('canvas');const x=c.getContext('2d');x.font='18px serif';x.fillText('Stoph \\u{1F600} é漢',5,30);x.arc(60,60,20,0,6);x.stroke();
const a=new OfflineAudioContext(1,5000,44100);const o=a.createOscillator();o.type='triangle';const k=a.createDynamicsCompressor();o.connect(k);k.connect(a.destination);o.start();const b=await a.startRendering();
return {canvas:await h(new TextEncoder().encode(c.toDataURL())),audio:await h(b.getChannelData(0)),screen:[screen.width,screen.height,innerWidth,innerHeight,devicePixelRatio].join(),cores:navigator.hardwareConcurrency,memory:navigator.deviceMemory,devices:(await navigator.mediaDevices.enumerateDevices()).map(d=>d.kind).join()||'none'}}"""
async def main():
    async with async_playwright() as p:
        for i in range(4):
            c=await open_profile(p,tempfile.mkdtemp(),executable_path=sys.argv[1]);g=c.pages[0]
            await g.route("https://site.test/",lambda r:r.fulfill(body="<p>x",content_type="text/html"))
            await g.goto("https://site.test/");print("RESULT",json.dumps(await g.evaluate(J)));await c.close()
asyncio.run(main())
