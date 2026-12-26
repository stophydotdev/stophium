import sys,os,tempfile
sys.path.insert(0,os.path.dirname(__file__))
from cdp import *
exe=sys.argv[1];srv=ThreadingHTTPServer(("127.0.0.1",0),H);threading.Thread(target=srv.serve_forever,daemon=True).start()
b=Browser(exe,tempfile.mkdtemp());x=b.page(f"http://127.0.0.1:{srv.server_port}/")
print(b.ev(x,"""(async()=>{const c=document.createElement('canvas');c.width=c.height=1024;const g=c.getContext('webgl2',{antialias:true});
const mk=f=>{const p=g.createProgram();for(const [t,s] of [[g.VERTEX_SHADER,'#version 300 es\\nin vec2 p;void main(){gl_Position=vec4(p,0,1);}'],[g.FRAGMENT_SHADER,f]]){const h=g.createShader(t);g.shaderSource(h,s);g.compileShader(h);if(!g.getShaderParameter(h,g.COMPILE_STATUS))throw Error(g.getShaderInfoLog(h));g.attachShader(p,h)}g.linkProgram(p);g.useProgram(p);return p};
mk('#version 300 es\\nprecision highp float;out vec4 o;void main(){vec2 z=gl_FragCoord.xy/1024.;for(int i=0;i<200;i++)z=vec2(sin(z.x*1.1+z.y),cos(z.y*1.3-z.x));o=vec4(z,0,1);}');
g.bindBuffer(g.ARRAY_BUFFER,g.createBuffer());g.bufferData(g.ARRAY_BUFFER,new Float32Array([-1,-1,3,-1,-1,3]),g.STATIC_DRAW);g.enableVertexAttribArray(0);g.vertexAttribPointer(0,2,g.FLOAT,false,0,0);
const px=new Uint8Array(4),ts=[];for(let i=0;i<6;i++){const t=performance.now();g.drawArrays(g.TRIANGLES,0,3);g.readPixels(0,0,1,1,g.RGBA,g.UNSIGNED_BYTE,px);ts.push(Math.round(performance.now()-t))}
const names=['MAX_TEXTURE_SIZE','MAX_SAMPLES','MAX_COLOR_ATTACHMENTS','MAX_DRAW_BUFFERS','SUBPIXEL_BITS','MAX_TEXTURE_LOD_BIAS','MAX_3D_TEXTURE_SIZE','MAX_ARRAY_TEXTURE_LAYERS','MAX_UNIFORM_BUFFER_BINDINGS','UNIFORM_BUFFER_OFFSET_ALIGNMENT','MAX_COMBINED_TEXTURE_IMAGE_UNITS'];
return JSON.stringify({ms:ts,lim:Object.fromEntries(names.map(n=>[n,g.getParameter(g[n])])),ext:g.getSupportedExtensions(),webgpu:!!(navigator.gpu&&await navigator.gpu.requestAdapter())})})()"""));b.close()
