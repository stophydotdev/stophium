const VS = 'attribute vec2 p; void main(){gl_Position=vec4(p,0.,1.);gl_PointSize=1.;}';
function shader(gl, type, src) {
  const s = gl.createShader(type); gl.shaderSource(s, src); gl.compileShader(s);
  return s;
}
function compiles(gl, type, src) {
  const s = shader(gl, type, src);
  return gl.getShaderParameter(s, gl.COMPILE_STATUS) ? true : 'compile: ' + gl.getShaderInfoLog(s);
}
function program(gl, fs) {
  const p = gl.createProgram();
  gl.attachShader(p, shader(gl, gl.VERTEX_SHADER, VS));
  gl.attachShader(p, shader(gl, gl.FRAGMENT_SHADER,
      fs || 'precision mediump float; void main(){gl_FragColor=vec4(1.);}'));
  gl.linkProgram(p); gl.useProgram(p);
  return p;
}
function bindTex(gl) { const t = gl.createTexture(); gl.bindTexture(gl.TEXTURE_2D, t); return t; }
function texImage(gl, internal, format, type) {
  bindTex(gl); gl.texImage2D(gl.TEXTURE_2D, 0, internal, 4, 4, 0, format, type, null);
}
function compressed(gl, format, bytes) {
  bindTex(gl); gl.compressedTexImage2D(gl.TEXTURE_2D, 0, format, 4, 4, 0, new Uint8Array(bytes));
}
function attach(gl, attachment, tex, level) {
  const fb = gl.createFramebuffer(); gl.bindFramebuffer(gl.FRAMEBUFFER, fb);
  gl.framebufferTexture2D(gl.FRAMEBUFFER, attachment, gl.TEXTURE_2D, tex, level);
  return fb;
}
function complete(gl) {
  const ok = gl.checkFramebufferStatus(gl.FRAMEBUFFER) === gl.FRAMEBUFFER_COMPLETE;
  gl.bindFramebuffer(gl.FRAMEBUFFER, null);
  return ok || 'framebuffer incomplete';
}
function renderbuffer(gl, internal) {
  const rb = gl.createRenderbuffer(); gl.bindRenderbuffer(gl.RENDERBUFFER, rb);
  gl.renderbufferStorage(gl.RENDERBUFFER, internal, 4, 4);
  const fb = gl.createFramebuffer(); gl.bindFramebuffer(gl.FRAMEBUFFER, fb);
  gl.framebufferRenderbuffer(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.RENDERBUFFER, rb);
  return fb;
}
function textureTarget(gl, internal, format, type) {
  const t = bindTex(gl); gl.texImage2D(gl.TEXTURE_2D, 0, internal, 4, 4, 0, format, type, null);
  attach(gl, gl.COLOR_ATTACHMENT0, t, 0);
  return complete(gl);
}
function sampleLinear(gl, internal, type, data) {
  const prog = program(gl, 'precision highp float; uniform sampler2D t; void main(){gl_FragColor=texture2D(t, vec2(0.5,0.5));}');
  const src = bindTex(gl);
  gl.texImage2D(gl.TEXTURE_2D, 0, internal, 2, 1, 0, gl.RGBA, type, data);
  for (const [k, v] of [[gl.TEXTURE_MIN_FILTER, gl.LINEAR], [gl.TEXTURE_MAG_FILTER, gl.LINEAR],
                        [gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE], [gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE]])
    gl.texParameteri(gl.TEXTURE_2D, k, v);
  const dst = gl.createTexture(); gl.bindTexture(gl.TEXTURE_2D, dst);
  gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, 1, 1, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
  const fb = attach(gl, gl.COLOR_ATTACHMENT0, dst, 0);
  gl.bindTexture(gl.TEXTURE_2D, src);
  const buf = gl.createBuffer(); gl.bindBuffer(gl.ARRAY_BUFFER, buf);
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1,-1, 3,-1, -1,3]), gl.STATIC_DRAW);
  const loc = gl.getAttribLocation(prog, 'p');
  gl.enableVertexAttribArray(loc); gl.vertexAttribPointer(loc, 2, gl.FLOAT, false, 0, 0);
  gl.viewport(0, 0, 1, 1);
  gl.drawArrays(gl.TRIANGLES, 0, 3);
  const px = new Uint8Array(4); gl.readPixels(0, 0, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, px);
  gl.disableVertexAttribArray(loc); gl.bindFramebuffer(gl.FRAMEBUFFER, null);
  return (px[0] > 100 && px[0] < 156) || 'sampled ' + px[0];
}
function frag(ext, body, decl) {
  return '#extension ' + ext + ' : enable\nprecision mediump float;\n' + (decl || '') + '\nvoid main(){' + body + '}';
}
function frag3(ext, decl, body) {
  return '#version 300 es\n#extension ' + ext + ' : require\nprecision mediump float;\n' + decl + '\nout vec4 o;\nvoid main(){' + body + '}';
}
function vert3(ext, decl, body) {
  return '#version 300 es\n#extension ' + ext + ' : require\n' + decl + '\nvoid main(){' + body + 'gl_Position=vec4(0.);}';
}
function floatBlend(gl, two) {
  program(gl);
  const fb = renderbuffer(gl, two ? gl.RGBA32F : 0x8814);
  if (gl.checkFramebufferStatus(gl.FRAMEBUFFER) !== gl.FRAMEBUFFER_COMPLETE) {
    gl.bindFramebuffer(gl.FRAMEBUFFER, null); return 'no float target';
  }
  gl.enable(gl.BLEND); gl.drawArrays(gl.POINTS, 0, 1); gl.disable(gl.BLEND);
  gl.bindFramebuffer(gl.FRAMEBUFFER, null);
}
const USES = {
  ANGLE_instanced_arrays: (gl, x) => { program(gl); x.drawArraysInstancedANGLE(gl.POINTS, 0, 1, 2); },
  EXT_blend_minmax: (gl, x) => { gl.blendEquation(x.MIN_EXT); gl.blendEquation(gl.FUNC_ADD); },
  EXT_clip_control: (gl, x) => { x.clipControlEXT(x.UPPER_LEFT_EXT, x.ZERO_TO_ONE_EXT); x.clipControlEXT(x.LOWER_LEFT_EXT, x.NEGATIVE_ONE_TO_ONE_EXT); },
  EXT_color_buffer_float: (gl, x) => { renderbuffer(gl, gl.RGBA32F); return complete(gl); },
  EXT_color_buffer_half_float: (gl, x) => { renderbuffer(gl, x.RGBA16F_EXT); return complete(gl); },
  EXT_conservative_depth: (gl, x) => compiles(gl, gl.FRAGMENT_SHADER, frag3('GL_EXT_conservative_depth', 'layout (depth_any) out highp float gl_FragDepth;', 'gl_FragDepth=0.5;o=vec4(1.);')),
  EXT_depth_clamp: (gl, x) => { gl.enable(x.DEPTH_CLAMP_EXT); gl.disable(x.DEPTH_CLAMP_EXT); },
  EXT_disjoint_timer_query: (gl, x) => { const q = x.createQueryEXT(); x.beginQueryEXT(x.TIME_ELAPSED_EXT, q); x.endQueryEXT(x.TIME_ELAPSED_EXT); },
  EXT_disjoint_timer_query_webgl2: (gl, x) => { const q = gl.createQuery(); gl.beginQuery(x.TIME_ELAPSED_EXT, q); gl.endQuery(x.TIME_ELAPSED_EXT); },
  EXT_float_blend: (gl, x, two) => floatBlend(gl, two),
  EXT_frag_depth: (gl, x) => compiles(gl, gl.FRAGMENT_SHADER, frag('GL_EXT_frag_depth', 'gl_FragDepthEXT=0.5;gl_FragColor=vec4(1.);')),
  EXT_polygon_offset_clamp: (gl, x) => { x.polygonOffsetClampEXT(1, 1, 0.5); x.polygonOffsetClampEXT(0, 0, 0); },
  EXT_render_snorm: (gl, x) => textureTarget(gl, gl.R8_SNORM, gl.RED, gl.BYTE),
  EXT_shader_texture_lod: (gl, x) => compiles(gl, gl.FRAGMENT_SHADER, frag('GL_EXT_shader_texture_lod', 'gl_FragColor=texture2DLodEXT(t,vec2(0.),0.);', 'uniform sampler2D t;')),
  EXT_sRGB: (gl, x) => texImage(gl, x.SRGB_ALPHA_EXT, x.SRGB_ALPHA_EXT, gl.UNSIGNED_BYTE),
  EXT_texture_compression_bptc: (gl, x) => compressed(gl, x.COMPRESSED_RGBA_BPTC_UNORM_EXT, 16),
  EXT_texture_compression_rgtc: (gl, x) => compressed(gl, x.COMPRESSED_RED_RGTC1_EXT, 8),
  EXT_texture_filter_anisotropic: (gl, x) => { bindTex(gl); gl.texParameterf(gl.TEXTURE_2D, x.TEXTURE_MAX_ANISOTROPY_EXT, 4); },
  EXT_texture_mirror_clamp_to_edge: (gl, x) => { bindTex(gl); gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, x.MIRROR_CLAMP_TO_EDGE_EXT); },
  EXT_texture_norm16: (gl, x) => textureTarget(gl, x.R16_EXT, gl.RED, gl.UNSIGNED_SHORT),
  KHR_parallel_shader_compile: (gl, x) => typeof gl.getProgramParameter(program(gl), x.COMPLETION_STATUS_KHR) === 'boolean',
  NV_shader_noperspective_interpolation: (gl, x) => compiles(gl, gl.VERTEX_SHADER, vert3('GL_NV_shader_noperspective_interpolation', 'noperspective out float v;', 'v=1.;')),
  OES_draw_buffers_indexed: (gl, x) => { x.enableiOES(gl.BLEND, 0); x.blendEquationiOES(0, gl.FUNC_ADD); x.disableiOES(gl.BLEND, 0); },
  OES_element_index_uint: (gl, x) => {
    program(gl); const b = gl.createBuffer(); gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, b);
    gl.bufferData(gl.ELEMENT_ARRAY_BUFFER, new Uint32Array([0]), gl.STATIC_DRAW);
    gl.drawElements(gl.POINTS, 1, gl.UNSIGNED_INT, 0);
  },
  OES_fbo_render_mipmap: (gl, x) => {
    const t = bindTex(gl);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, 4, 4, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
    gl.texImage2D(gl.TEXTURE_2D, 1, gl.RGBA, 2, 2, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
    gl.texImage2D(gl.TEXTURE_2D, 2, gl.RGBA, 1, 1, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
    attach(gl, gl.COLOR_ATTACHMENT0, t, 1); return complete(gl);
  },
  OES_sample_variables: (gl, x) => compiles(gl, gl.FRAGMENT_SHADER, frag3('GL_OES_sample_variables', '', 'o=vec4(float(gl_SampleID));')),
  OES_shader_multisample_interpolation: (gl, x) => compiles(gl, gl.FRAGMENT_SHADER, frag3('GL_OES_shader_multisample_interpolation', 'sample in float v;', 'o=vec4(v);')),
  OES_standard_derivatives: (gl, x) => compiles(gl, gl.FRAGMENT_SHADER, frag('GL_OES_standard_derivatives', 'gl_FragColor=vec4(dFdx(gl_FragCoord.x));')),
  OES_texture_float: (gl, x) => texImage(gl, gl.RGBA, gl.RGBA, gl.FLOAT),
  OES_texture_float_linear: (gl, x, two) => sampleLinear(gl, two ? gl.RGBA32F : gl.RGBA, gl.FLOAT, new Float32Array([0,0,0,0, 1,1,1,1])),
  OES_texture_half_float: (gl, x) => texImage(gl, gl.RGBA, gl.RGBA, x.HALF_FLOAT_OES),
  OES_texture_half_float_linear: (gl, x) => sampleLinear(gl, gl.RGBA, 0x8D61, new Uint16Array([0,0,0,0, 0x3c00,0x3c00,0x3c00,0x3c00])),
  OES_vertex_array_object: (gl, x) => { const v = x.createVertexArrayOES(); x.bindVertexArrayOES(v); x.bindVertexArrayOES(null); return !!v; },
  OVR_multiview2: (gl, x) => gl.getParameter(x.MAX_VIEWS_OVR) > 0 || 'no views',
  WEBGL_blend_func_extended: (gl, x) => { gl.blendFunc(x.SRC1_COLOR_WEBGL, gl.ONE); gl.blendFunc(gl.ONE, gl.ZERO); },
  WEBGL_clip_cull_distance: (gl, x) => compiles(gl, gl.VERTEX_SHADER, vert3('GL_ANGLE_clip_cull_distance', '', 'gl_ClipDistance[0]=1.;')),
  WEBGL_color_buffer_float: (gl, x) => { renderbuffer(gl, x.RGBA32F_EXT); return complete(gl); },
  WEBGL_compressed_texture_s3tc: (gl, x) => compressed(gl, x.COMPRESSED_RGBA_S3TC_DXT1_EXT, 8),
  WEBGL_compressed_texture_s3tc_srgb: (gl, x) => compressed(gl, x.COMPRESSED_SRGB_S3TC_DXT1_EXT, 8),
  WEBGL_compressed_texture_etc: (gl, x) => compressed(gl, x.COMPRESSED_RGB8_ETC2, 8),
  WEBGL_compressed_texture_etc1: (gl, x) => compressed(gl, x.COMPRESSED_RGB_ETC1_WEBGL, 8),
  WEBGL_compressed_texture_astc: (gl, x) => compressed(gl, x.COMPRESSED_RGBA_ASTC_4x4_KHR, 16),
  WEBGL_debug_renderer_info: (gl, x) => typeof gl.getParameter(x.UNMASKED_RENDERER_WEBGL) === 'string',
  WEBGL_debug_shaders: (gl, x) => x.getTranslatedShaderSource(shader(gl, gl.VERTEX_SHADER, VS)).length > 0,
  WEBGL_depth_texture: (gl, x) => texImage(gl, gl.DEPTH_COMPONENT, gl.DEPTH_COMPONENT, gl.UNSIGNED_SHORT),
  WEBGL_draw_buffers: (gl, x) => {
    const t = bindTex(gl); gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, 4, 4, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
    attach(gl, x.COLOR_ATTACHMENT0_WEBGL, t, 0); x.drawBuffersWEBGL([x.COLOR_ATTACHMENT0_WEBGL]);
    return complete(gl);
  },
  WEBGL_lose_context: (gl, x) => typeof x.loseContext === 'function' && typeof x.restoreContext === 'function',
  WEBGL_multi_draw: (gl, x) => { program(gl); x.multiDrawArraysWEBGL(gl.POINTS, new Int32Array([0]), 0, new Int32Array([1]), 0, 1); },
  WEBGL_polygon_mode: (gl, x) => { x.polygonModeWEBGL(gl.FRONT_AND_BACK, x.LINE_WEBGL); x.polygonModeWEBGL(gl.FRONT_AND_BACK, x.FILL_WEBGL); },
  WEBGL_provoking_vertex: (gl, x) => { x.provokingVertexWEBGL(x.FIRST_VERTEX_CONVENTION_WEBGL); x.provokingVertexWEBGL(x.LAST_VERTEX_CONVENTION_WEBGL); },
  WEBGL_stencil_texturing: (gl, x) => {
    bindTex(gl); gl.texImage2D(gl.TEXTURE_2D, 0, gl.DEPTH24_STENCIL8, 4, 4, 0, gl.DEPTH_STENCIL, gl.UNSIGNED_INT_24_8, null);
    gl.texParameteri(gl.TEXTURE_2D, x.DEPTH_STENCIL_TEXTURE_MODE_WEBGL, x.STENCIL_INDEX_WEBGL);
  },
};
function plain(v) {
  if (v === null || typeof v !== 'object') return v;
  return v.length !== undefined ? Array.from(v) : String(v);
}
function glProbe(gl, enums, two) {
  if (!gl) return null;
  const out = {exts: gl.getSupportedExtensions(), enabled: {}, params: {}, use: {}};
  const objects = {};
  for (const name of out.exts) { objects[name] = gl.getExtension(name); out.enabled[name] = !!objects[name]; }
  for (const e of enums) out.params[e] = plain(gl.getParameter(e));
  while (gl.getError()) {}
  const dbg = objects.WEBGL_debug_renderer_info;
  out.unmasked = dbg ? [gl.getParameter(dbg.UNMASKED_VENDOR_WEBGL), gl.getParameter(dbg.UNMASKED_RENDERER_WEBGL)] : null;
  if (objects.WEBGL_debug_shaders)
    out.translated = objects.WEBGL_debug_shaders.getTranslatedShaderSource(shader(gl, gl.VERTEX_SHADER, VS)).split('\n')[0];
  for (const name of out.exts) {
    const use = USES[name];
    let result;
    try { result = use ? use(gl, objects[name], two) : 'enabled'; } catch (e) { result = 'threw ' + e; }
    const error = gl.getError();
    while (gl.getError()) {}
    out.use[name] = error ? 'GL error ' + error : result === undefined || result === true ? true : result;
  }
  return out;
}
async function gpuProbe(cfg) {
  if (!self.navigator.gpu) return {gpu: false};
  const adapter = await navigator.gpu.requestAdapter();
  if (!adapter) return {adapter: null};
  const out = {features: [...adapter.features].sort(), limits: {}};
  for (const k in adapter.limits) out.limits[k] = adapter.limits[k];
  out.info = {vendor: adapter.info.vendor, architecture: adapter.info.architecture,
              isFallbackAdapter: adapter.info.isFallbackAdapter};
  try {
    const device = await adapter.requestDevice({requiredFeatures: out.features, requiredLimits: out.limits});
    const limits = {}; for (const k in device.limits) limits[k] = device.limits[k];
    const missing = out.features.filter(f => !device.features.has(f));
    const extra = [...device.features].filter(f => !adapter.features.has(f));
    const off = Object.keys(out.limits).filter(k => limits[k] !== out.limits[k]);
    device.pushErrorScope('validation');
    const tex = device.createTexture({size: [out.limits.maxTextureDimension2D, 1], format: 'rgba8unorm', usage: GPUTextureUsage.TEXTURE_BINDING});
    const err = await device.popErrorScope();
    tex.destroy();
    out.device = {ok: !missing.length && !extra.length && !off.length && !err, missing, extra, off,
                  maxTexture2D: err ? String(err.message).slice(0, 80) : 'created'};
    device.destroy();
  } catch (e) { out.device = {ok: false, error: String(e)}; }
  if (cfg.hiddenFeature) {
    const a = await navigator.gpu.requestAdapter();
    try { (await a.requestDevice({requiredFeatures: [cfg.hiddenFeature]})).destroy(); out.hiddenFeature = 'accepted'; }
    catch (e) { out.hiddenFeature = e.name; }
  }
  return out;
}
function draw(gl) {
  const prog = program(gl, 'precision highp float; void main(){gl_FragColor=vec4(fract(gl_FragCoord.xy/13.), fract(gl_FragCoord.x*gl_FragCoord.y/97.), 1.);}');
  const buf = gl.createBuffer(); gl.bindBuffer(gl.ARRAY_BUFFER, buf);
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1,-1, 3,-1, -1,3]), gl.STATIC_DRAW);
  const loc = gl.getAttribLocation(prog, 'p');
  gl.enableVertexAttribArray(loc); gl.vertexAttribPointer(loc, 2, gl.FLOAT, false, 0, 0);
  gl.drawArrays(gl.TRIANGLES, 0, 3);
}
function b64(bytes) { let s = ''; for (const b of bytes) s += String.fromCharCode(b); return btoa(s); }
function pixelProbe(make) {
  const attrs = {preserveDrawingBuffer: true, antialias: false};
  const gl1 = make(32, 32).getContext('webgl', attrs); draw(gl1);
  const full1 = new Uint8Array(32 * 32 * 4); gl1.readPixels(0, 0, 32, 32, gl1.RGBA, gl1.UNSIGNED_BYTE, full1);
  const gl = make(32, 32).getContext('webgl2', attrs); draw(gl);
  const full = new Uint8Array(32 * 32 * 4); gl.readPixels(0, 0, 32, 32, gl.RGBA, gl.UNSIGNED_BYTE, full);
  const at = (x, y) => full.subarray((y * 32 + x) * 4, (y * 32 + x) * 4 + 4).join();
  const sub = new Uint8Array(8 * 8 * 4); gl.readPixels(4, 4, 8, 8, gl.RGBA, gl.UNSIGNED_BYTE, sub);
  let subOk = true;
  for (let y = 0; y < 8; y++) for (let x = 0; x < 8; x++)
    if (sub.subarray((y * 8 + x) * 4, (y * 8 + x) * 4 + 4).join() !== at(4 + x, 4 + y)) subOk = false;
  gl.pixelStorei(gl.PACK_ROW_LENGTH, 12); gl.pixelStorei(gl.PACK_SKIP_PIXELS, 2); gl.pixelStorei(gl.PACK_SKIP_ROWS, 1);
  const packed = new Uint8Array(12 * 5 * 4).fill(0xab); gl.readPixels(4, 4, 8, 4, gl.RGBA, gl.UNSIGNED_BYTE, packed);
  gl.pixelStorei(gl.PACK_ROW_LENGTH, 0); gl.pixelStorei(gl.PACK_SKIP_PIXELS, 0); gl.pixelStorei(gl.PACK_SKIP_ROWS, 0);
  let packOk = true, gapsOk = true;
  for (let r = 0; r < 5; r++) for (let c = 0; c < 12; c++) {
    const px = packed.subarray((r * 12 + c) * 4, (r * 12 + c) * 4 + 4).join();
    const written = r >= 1 && c >= 2 && c < 10;
    if (written && px !== at(4 + c - 2, 4 + r - 1)) packOk = false;
    if (!written && px !== '171,171,171,171') gapsOk = false;
  }
  const pbo = gl.createBuffer(); gl.bindBuffer(gl.PIXEL_PACK_BUFFER, pbo);
  gl.bufferData(gl.PIXEL_PACK_BUFFER, 32 * 32 * 4, gl.STREAM_READ);
  gl.readPixels(0, 0, 32, 32, gl.RGBA, gl.UNSIGNED_BYTE, 0);
  const viaPbo = new Uint8Array(32 * 32 * 4); gl.getBufferSubData(gl.PIXEL_PACK_BUFFER, 0, viaPbo);
  return {full1: b64(full1), full: b64(full), viaPbo: b64(viaPbo), subOk, packOk, gapsOk};
}
async function runAll(cfg, make) {
  const attrs = {preserveDrawingBuffer: true, antialias: false};
  const out = {};
  if (cfg.pixels) { out.pixels = pixelProbe(make); return out; }
  if (!cfg.caveatOnly) {
  out.webgl1 = glProbe(make(64, 64).getContext('webgl', attrs), cfg.enums1, false);
  out.webgl2 = glProbe(make(64, 64).getContext('webgl2', attrs), cfg.enums2, true);
  out.webgpu = await gpuProbe(cfg);
  }
  const c = make(16, 16); let message = null;
  c.addEventListener('webglcontextcreationerror', e => { message = e.statusMessage; });
  const gl = c.getContext('webgl', {failIfMajorPerformanceCaveat: true});
  out.caveat = {created: !!gl, message};
  return out;
}
