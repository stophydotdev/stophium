import json,socket,subprocess,threading,tempfile
from http.server import BaseHTTPRequestHandler,ThreadingHTTPServer
class H(BaseHTTPRequestHandler):
    def do_GET(s):
        s.send_response(200);s.send_header("Content-Type","text/html");s.end_headers();s.wfile.write(b"<!doctype html><title>x</title><body>hi")
    def log_message(s,*a):pass
class Browser:
    def __init__(s,exe,profile,*flags):
        a,b=socket.socketpair();a.settimeout(40);s.s=a;s.r=a.makefile("rb");s.n=0;p=b.fileno()
        s.p=subprocess.Popen(["bash","-c",f'exec "$@" 3<&{p} 4>&{p}',"sh",exe,"--headless","--no-first-run","--remote-debugging-pipe",f"--user-data-dir={profile}",*flags],pass_fds=[p],stderr=subprocess.PIPE,text=True)
        b.close()
    def call(s,m,sess=None,**k):
        s.n+=1;d={"id":s.n,"method":m,"params":k}
        if sess:d["sessionId"]=sess
        s.s.sendall(json.dumps(d).encode()+b"\0")
        while True:
            raw=b"".join(iter(lambda:s.r.read(1),b"\0")) 
            r=json.loads(raw)
            if r.get("id")==s.n:
                if "error" in r: raise RuntimeError(r["error"])
                return r["result"]
    def page(s,url):
        t=s.call("Target.createTarget",url="about:blank")["targetId"]
        x=s.call("Target.attachToTarget",targetId=t,flatten=True)["sessionId"]
        r=s.call("Page.navigate",x,url=url)
        if r.get("errorText"): raise RuntimeError(r["errorText"])
        return x
    def ev(s,x,e):
        r=s.call("Runtime.evaluate",x,expression=e,awaitPromise=True,returnByValue=True)
        return r["result"].get("value",r.get("exceptionDetails"))
    def close(s):
        s.call("Browser.close");s.p.wait(30)
