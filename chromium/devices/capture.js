document.getElementById("fallback").hidden = true;
(async () => {
  const within = (promise, ms) => Promise.race([promise, new Promise((done) => setTimeout(() => done(null), ms))]);
  const attempt = (work) => within(new Promise((done) => done(work())).catch(() => null), 5000);
  const warnings = [];

  const glNames = [
    "ALIASED_LINE_WIDTH_RANGE", "ALIASED_POINT_SIZE_RANGE", "ALPHA_BITS", "BLUE_BITS", "DEPTH_BITS",
    "GREEN_BITS", "MAX_COMBINED_TEXTURE_IMAGE_UNITS", "MAX_CUBE_MAP_TEXTURE_SIZE",
    "MAX_FRAGMENT_UNIFORM_VECTORS", "MAX_RENDERBUFFER_SIZE", "MAX_TEXTURE_IMAGE_UNITS", "MAX_TEXTURE_SIZE",
    "MAX_VARYING_VECTORS", "MAX_VERTEX_ATTRIBS", "MAX_VERTEX_TEXTURE_IMAGE_UNITS",
    "MAX_VERTEX_UNIFORM_VECTORS", "MAX_VIEWPORT_DIMS", "RED_BITS", "SAMPLES", "SAMPLE_BUFFERS",
    "STENCIL_BITS", "SUBPIXEL_BITS",
  ];
  const gl2Names = [
    "MAX_3D_TEXTURE_SIZE", "MAX_ARRAY_TEXTURE_LAYERS", "MAX_CLIENT_WAIT_TIMEOUT_WEBGL",
    "MAX_COLOR_ATTACHMENTS", "MAX_COMBINED_FRAGMENT_UNIFORM_COMPONENTS", "MAX_COMBINED_UNIFORM_BLOCKS",
    "MAX_COMBINED_VERTEX_UNIFORM_COMPONENTS", "MAX_DRAW_BUFFERS", "MAX_ELEMENT_INDEX",
    "MAX_ELEMENTS_INDICES", "MAX_ELEMENTS_VERTICES", "MAX_FRAGMENT_INPUT_COMPONENTS",
    "MAX_FRAGMENT_UNIFORM_BLOCKS", "MAX_FRAGMENT_UNIFORM_COMPONENTS", "MAX_PROGRAM_TEXEL_OFFSET",
    "MAX_SAMPLES", "MAX_SERVER_WAIT_TIMEOUT", "MAX_TEXTURE_LOD_BIAS",
    "MAX_TRANSFORM_FEEDBACK_INTERLEAVED_COMPONENTS", "MAX_TRANSFORM_FEEDBACK_SEPARATE_ATTRIBS",
    "MAX_TRANSFORM_FEEDBACK_SEPARATE_COMPONENTS", "MAX_UNIFORM_BLOCK_SIZE", "MAX_UNIFORM_BUFFER_BINDINGS",
    "MAX_VARYING_COMPONENTS", "MAX_VERTEX_OUTPUT_COMPONENTS", "MAX_VERTEX_UNIFORM_BLOCKS",
    "MAX_VERTEX_UNIFORM_COMPONENTS", "MIN_PROGRAM_TEXEL_OFFSET", "UNIFORM_BUFFER_OFFSET_ALIGNMENT",
  ];
  const extensionNames = {
    EXT_texture_filter_anisotropic: ["MAX_TEXTURE_MAX_ANISOTROPY_EXT"],
    WEBGL_draw_buffers: ["MAX_COLOR_ATTACHMENTS_WEBGL", "MAX_DRAW_BUFFERS_WEBGL"],
  };
  const glContext = (kind, names) => {
    try {
      const gl = document.createElement("canvas").getContext(kind);
      if (!gl) return null;
      const extensions = gl.getSupportedExtensions() ?? [];
      const parameters = {};
      const read = (source, name) => {
        const pname = source[name];
        if (typeof pname !== "number") return;
        const value = gl.getParameter(pname);
        if (typeof value === "number") parameters[pname] = [value];
        else if (ArrayBuffer.isView(value)) parameters[pname] = Array.from(value);
      };
      for (const name of names) read(gl, name);
      for (const [extension, extensionParams] of Object.entries(extensionNames)) {
        const ext = extensions.includes(extension) && gl.getExtension(extension);
        if (ext) for (const name of extensionParams) read(ext, name);
      }
      const info = gl.getExtension("WEBGL_debug_renderer_info");
      return {
        gl: info
          ? {
              unmaskedVendor: String(gl.getParameter(info.UNMASKED_VENDOR_WEBGL)),
              unmaskedRenderer: String(gl.getParameter(info.UNMASKED_RENDERER_WEBGL)),
            }
          : {},
        extensions,
        parameters,
      };
    } catch {
      return null;
    }
  };
  const gl1 = glContext("webgl", glNames);
  const gl2 = glContext("webgl2", [...glNames, ...gl2Names]);
  const webgl = gl1 && { ...gl1.gl, extensions: gl1.extensions, parameters: gl1.parameters };
  const webgl2 = gl2 && { extensions: gl2.extensions, parameters: gl2.parameters };

  const webgpu = await attempt(async () => {
    const adapter = navigator.gpu && (await navigator.gpu.requestAdapter());
    if (!adapter) return null;
    const info = adapter.info ?? (adapter.requestAdapterInfo ? await adapter.requestAdapterInfo() : null);
    if (!info) return null;
    const limits = {};
    for (const name in adapter.limits) {
      if (typeof adapter.limits[name] === "number") limits[name] = adapter.limits[name];
    }
    return {
      vendor: info.vendor ?? "",
      architecture: info.architecture ?? "",
      device: info.device ?? "",
      description: info.description ?? "",
      features: [...adapter.features],
      limits,
    };
  });

  const platform = await attempt(async () => {
    const data = navigator.userAgentData;
    const os = { Windows: "windows", macOS: "macos", Linux: "linux" }[data?.platform];
    if (!os) return null;
    const values = await data.getHighEntropyValues(["platformVersion", "architecture", "bitness"]);
    return {
      os,
      platformVersion: values.platformVersion,
      architecture: values.architecture,
      bitness: values.bitness,
    };
  });

  // Chrome loads voices after the first call; voiceschanged says when.
  const voices = await within(new Promise((done) => {
    if (!window.speechSynthesis) return done(null);
    const ready = () => {
      const list = speechSynthesis.getVoices();
      if (list.length) done(list);
    };
    speechSynthesis.addEventListener("voiceschanged", ready);
    ready();
  }), 5000).then((list) => (list ?? (window.speechSynthesis ? speechSynthesis.getVoices() : null))?.map((voice) => ({
    name: voice.name,
    lang: voice.lang,
    voiceURI: voice.voiceURI,
    localService: voice.localService,
    default: voice.default,
  })));

  const fontCandidates = [
    "Agency FB", "Algerian", "Aptos", "Arial", "Arial Black", "Arial Narrow", "Arial Nova", "Bahnschrift",
    "Baskerville Old Face", "Bell MT", "Berlin Sans FB", "Bodoni MT", "Book Antiqua", "Bookman Old Style",
    "Bradley Hand ITC", "Britannic Bold", "Broadway", "Calibri", "Calibri Light", "Californian FB",
    "Cambria", "Cambria Math", "Candara", "Cascadia Code", "Cascadia Mono", "Castellar", "Centaur",
    "Century", "Century Gothic", "Century Schoolbook", "Chiller", "Colonna MT", "Comic Sans MS",
    "Consolas", "Constantia", "Cooper Black", "Copperplate Gothic Bold", "Corbel", "Courier New",
    "Curlz MT", "Dubai", "Ebrima", "Edwardian Script ITC", "Elephant", "Engravers MT", "Footlight MT Light",
    "Forte", "Franklin Gothic Book", "Franklin Gothic Medium", "Freestyle Script", "French Script MT",
    "Gabriola", "Gadugi", "Garamond", "Georgia", "Gigi", "Gill Sans MT", "Gloucester MT Extra Condensed",
    "Goudy Old Style", "Haettenschweiler", "Harlow Solid Italic", "High Tower Text", "HoloLens MDL2 Assets",
    "Impact", "Imprint MT Shadow", "Ink Free", "Javanese Text", "Jokerman", "Juice ITC", "Kristen ITC",
    "Kunstler Script", "Leelawadee", "Leelawadee UI", "Lucida Bright", "Lucida Calligraphy",
    "Lucida Console", "Lucida Fax", "Lucida Handwriting", "Lucida Sans", "Lucida Sans Typewriter",
    "Lucida Sans Unicode", "Magneto", "Maiandra GD", "Malgun Gothic", "Marlett", "Matura MT Script Capitals",
    "Meiryo", "Meiryo UI", "Microsoft Himalaya", "Microsoft JhengHei", "Microsoft New Tai Lue",
    "Microsoft PhagsPa", "Microsoft Sans Serif", "Microsoft Tai Le", "Microsoft Uighur", "Microsoft YaHei",
    "Microsoft Yi Baiti", "MingLiU-ExtB", "Mistral", "Modern No. 20", "Mongolian Baiti", "Monotype Corsiva",
    "MS Gothic", "MS Mincho", "MS Outlook", "MS PGothic", "MS Reference Sans Serif", "MS Reference Specialty",
    "MS UI Gothic", "MT Extra", "MV Boli", "Myanmar Text", "Niagara Engraved", "Nirmala UI", "Old English Text MT",
    "Onyx", "Palace Script MT", "Palatino Linotype", "Papyrus", "Parchment", "Perpetua", "Playbill",
    "Poor Richard", "Pristina", "Rage Italic", "Ravie", "Rockwell", "Script MT Bold", "Segoe Fluent Icons",
    "Segoe MDL2 Assets", "Segoe Print", "Segoe Script", "Segoe UI", "Segoe UI Emoji", "Segoe UI Historic",
    "Segoe UI Symbol", "Segoe UI Variable", "Showcard Gothic", "SimHei", "SimSun", "SimSun-ExtB", "Sitka Text",
    "Snap ITC", "Stencil", "Sylfaen", "Symbol", "Tahoma", "Tempus Sans ITC", "Times New Roman",
    "Trebuchet MS", "Tw Cen MT", "Verdana", "Viner Hand ITC", "Vivaldi", "Vladimir Script", "Webdings",
    "Wide Latin", "Wingdings", "Wingdings 2", "Wingdings 3", "Yu Gothic", "Yu Gothic UI", "Yu Mincho",
    "Academy Engraved LET", "American Typewriter", "Andale Mono", "Apple Braille", "Apple Chancery",
    "Apple Color Emoji", "Apple SD Gothic Neo", "Apple Symbols", "AppleGothic", "AppleMyungjo", "Arial Hebrew",
    "Arial Rounded MT Bold", "Avenir", "Avenir Next", "Avenir Next Condensed", "Ayuthaya", "Baghdad",
    "Bangla MN", "Bangla Sangam MN", "Baskerville", "Beirut", "Big Caslon", "Bodoni 72", "Bodoni 72 Oldstyle",
    "Bodoni 72 Smallcaps", "Bodoni Ornaments", "Bradley Hand", "Brush Script MT", "Chalkboard",
    "Chalkboard SE", "Chalkduster", "Charter", "Cochin", "Copperplate", "Corsiva Hebrew", "Courier",
    "Damascus", "DecoType Naskh", "Devanagari MT", "Didot", "DIN Alternate", "DIN Condensed", "Euphemia UCAS",
    "Farah", "Futura", "Galvji", "Geeza Pro", "Geneva", "Gill Sans", "Gujarati MT", "Gurmukhi MN",
    "Heiti SC", "Heiti TC", "Helvetica", "Helvetica Neue", "Herculanum", "Hiragino Kaku Gothic ProN",
    "Hiragino Maru Gothic ProN", "Hiragino Mincho ProN", "Hiragino Sans", "Hoefler Text", "Iowan Old Style",
    "ITF Devanagari", "Kailasa", "Kefa", "Khmer Sangam MN", "Kohinoor Bangla", "Kohinoor Devanagari",
    "Krungthep", "Lao Sangam MN", "Lucida Grande", "Luminari", "Malayalam Sangam MN", "Marker Felt",
    "Menlo", "Microsoft Sans Serif", "Mishafi", "Monaco", "Mukta Mahee", "Muna", "Myanmar Sangam MN",
    "Nadeem", "New Peninsula", "New York", "Noteworthy", "Noto Nastaliq Urdu", "Optima", "Oriya Sangam MN",
    "Palatino", "Party LET", "Phosphate", "PingFang HK", "PingFang SC", "PingFang TC", "Plantagenet Cherokee",
    "PT Mono", "PT Sans", "PT Serif", "Raanana", "Rockwell", "Sana", "Sathu", "Savoye LET", "SF Mono",
    "SF Pro", "SF Pro Display", "SF Pro Text", "Shree Devanagari 714", "SignPainter", "Silom", "Sinhala Sangam MN",
    "Skia", "Snell Roundhand", "Songti SC", "Songti TC", "STIXGeneral", "STIX Two Text", "Sukhumvit Set",
    "Superclarendon", "Tamil Sangam MN", "Telugu Sangam MN", "Thonburi", "Times", "Trattatello",
    "Waseem", "Zapf Dingbats", "Zapfino",
    "Abyssinica SIL", "Bitstream Charter", "Bitstream Vera Sans", "Bitstream Vera Sans Mono",
    "Bitstream Vera Serif", "C059", "Caladea", "Cantarell", "Carlito", "Comfortaa", "Courier 10 Pitch",
    "D050000L", "DejaVu Math TeX Gyre", "DejaVu Sans", "DejaVu Sans Condensed", "DejaVu Sans Mono",
    "DejaVu Serif", "DejaVu Serif Condensed", "Droid Arabic Naskh", "Droid Sans", "Droid Sans Fallback",
    "Droid Sans Mono", "Droid Serif", "Fira Code", "Fira Mono", "Fira Sans", "FreeMono", "FreeSans",
    "FreeSerif", "Gentium", "Hack", "Inconsolata", "Inter", "Jomolhari", "Kacst Book", "Khmer OS",
    "Lato", "Liberation Mono", "Liberation Sans", "Liberation Sans Narrow", "Liberation Serif",
    "Linux Biolinum O", "Linux Libertine O", "Lohit Devanagari", "Lohit Tamil", "Lohit Bengali",
    "Mukti Narrow", "Nimbus Mono PS", "Nimbus Roman", "Nimbus Sans", "Nimbus Sans Narrow", "Noto Color Emoji",
    "Noto Emoji", "Noto Kufi Arabic", "Noto Mono", "Noto Naskh Arabic", "Noto Sans", "Noto Sans Arabic",
    "Noto Sans Armenian", "Noto Sans Bengali", "Noto Sans CJK JP", "Noto Sans CJK KR", "Noto Sans CJK SC",
    "Noto Sans CJK TC", "Noto Sans Devanagari", "Noto Sans Display", "Noto Sans Georgian", "Noto Sans Hebrew",
    "Noto Sans Mono", "Noto Sans Symbols", "Noto Sans Symbols2", "Noto Sans Thai", "Noto Serif",
    "Noto Serif CJK JP", "Noto Serif CJK SC", "Noto Serif Display", "OpenSymbol", "Open Sans", "Oxygen",
    "Oxygen Mono", "P052", "Padauk", "Quicksand", "Roboto", "Roboto Mono", "Roboto Slab", "Samyak Devanagari",
    "Source Code Pro", "Source Sans Pro", "Source Serif Pro", "Standard Symbols PS", "TeX Gyre Adventor",
    "TeX Gyre Bonum", "TeX Gyre Cursor", "TeX Gyre Heros", "TeX Gyre Pagella", "TeX Gyre Schola",
    "TeX Gyre Termes", "Ubuntu", "Ubuntu Condensed", "Ubuntu Mono", "Ubuntu Sans", "Ubuntu Sans Mono",
    "UnDotum", "URW Bookman", "URW Gothic", "WenQuanYi Micro Hei", "WenQuanYi Zen Hei", "Z003",
  ];
  const fonts = (() => {
    try {
      const context = document.createElement("canvas").getContext("2d");
      const sample = "mmmmmmmmmmlli10OQWwqg@#$%&*~";
      const width = (font) => {
        context.font = `72px ${font}`;
        return context.measureText(sample).width;
      };
      const generics = ["monospace", "sans-serif", "serif"];
      const base = generics.map(width);
      return [...new Set(fontCandidates)].filter((family) =>
        generics.some((generic, i) => width(`"${family}", ${generic}`) !== base[i]));
    } catch {
      return null;
    }
  })();

  const quota = await attempt(async () => (await navigator.storage.estimate()).quota);

  const record = {
    id: "",
    capturedFrom: `${navigator.userAgent}, captured ${new Date().toISOString().slice(0, 10)}`,
    navigator: {
      hardwareConcurrency: navigator.hardwareConcurrency,
      ...(navigator.deviceMemory === undefined ? {} : { deviceMemory: navigator.deviceMemory }),
      maxTouchPoints: navigator.maxTouchPoints,
    },
    screen: {
      width: screen.width,
      height: screen.height,
      availWidth: screen.availWidth,
      availHeight: screen.availHeight,
      availLeft: screen.availLeft ?? 0,
      availTop: screen.availTop ?? 0,
      colorDepth: screen.colorDepth,
      pixelDepth: screen.pixelDepth,
      devicePixelRatio: window.devicePixelRatio,
    },
  };
  if (webgl) record.webgl = webgl;
  if (webgl2) record.webgl2 = webgl2;
  if (webgpu) record.webgpu = webgpu;
  if (typeof quota === "number") record.storage = { quotaBytes: quota };
  if (platform) record.platform = platform;
  if (fonts) record.fonts = fonts;
  if (voices) record.voices = voices;

  if (!webgl) warnings.push("WebGL is unavailable, so the webgl section is omitted.");
  else if (!webgl.unmaskedRenderer) warnings.push("WebGL debug renderer info is unavailable, so the unmasked strings are omitted.");
  if (!webgl2) warnings.push("WebGL 2 is unavailable, so the webgl2 section is omitted.");
  if (!platform) warnings.push("navigator.userAgentData is unavailable (needs Chrome on Windows, macOS or Linux over a secure context), so the platform section is omitted.");
  if (!fonts) warnings.push("The font probe failed, so the fonts list is omitted.");
  if (!voices) warnings.push("speechSynthesis is unavailable, so the voices list is omitted.");
  else if (!voices.length) warnings.push("Chrome listed no voices within 5 seconds, so the record says this device has none.");
  if (!webgpu) warnings.push("WebGPU is unavailable, so the webgpu section is omitted.");
  if (typeof quota !== "number") warnings.push("The storage quota is unavailable, so the storage section is omitted.");
  else if (quota < 2 ** 30) warnings.push("The storage quota is under 1 GiB. Incognito or a nearly full disk gives this; capture again in a normal window.");
  if (navigator.deviceMemory === undefined) warnings.push("navigator.deviceMemory is unavailable (needs a secure context or Chrome), so it is omitted.");
  if (/HeadlessChrome/.test(navigator.userAgent) || navigator.webdriver) warnings.push("This browser looks automated. Capture on a person's own Chrome.");

  const slug = (text) => text.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "");
  const osName = () => {
    if (record.platform) return record.platform.os;
    const platform = navigator.userAgentData?.platform ?? navigator.platform ?? "";
    const agent = navigator.userAgent;
    if (/win/i.test(platform) || /Windows/.test(agent)) return "windows";
    if (/mac/i.test(platform) || /Macintosh/.test(agent)) return "macos";
    if (/linux|x11/i.test(platform) || /Linux/.test(agent)) return "linux";
    return slug(platform) || "unknown";
  };
  const gpuParts = () => {
    if (!webgl?.unmaskedRenderer) return [];
    const inner = /^ANGLE \((.*)\)$/.exec(webgl.unmaskedRenderer)?.[1];
    const parts = inner ? inner.split(", ") : [webgl.unmaskedVendor, webgl.unmaskedRenderer];
    const vendor = (parts[0] || webgl.unmaskedVendor).replace(/\(R\)|\(TM\)/gi, "").trim();
    let model = (parts[1] || "")
      .replace(/ANGLE Metal Renderer:\s*/i, "")
      .replace(/\(0x[0-9a-f]+\)/gi, "")
      .replace(/Direct3D.*$/i, "")
      .replace(/\(R\)|\(TM\)/gi, "")
      .replace(/^Mesa\s+/i, "")
      .replace(/\(.*\)/, "")
      .trim();
    if (model.toLowerCase().startsWith(vendor.toLowerCase())) model = model.slice(vendor.length).trim();
    return [vendor, model];
  };
  record.id = slug([osName(), ...gpuParts()].join(" "));

  const pretty = document.getElementById("out");
  const field = document.getElementById("id");
  const hint = document.getElementById("idHint");
  const copy = document.getElementById("copy");
  const copied = document.getElementById("copied");
  const valid = () => /^[a-z0-9][a-z0-9-]*$/.test(field.value);
  const tooLarge = () => Math.ceil(new TextEncoder().encode(JSON.stringify(record)).length / 3) * 4 > 48 * 1024;
  if (tooLarge()) warnings.push("This record is over 48 KiB once minified and base64-encoded, so Chrome will refuse it.");
  const show = () => {
    record.id = field.value;
    pretty.textContent = JSON.stringify(record, null, 2);
    copy.disabled = !valid();
    hint.className = valid() ? "hint" : "hint bad";
    hint.textContent = valid()
      ? "Suggested as os-gpu-vendor-gpu-model. Edit it if it reads wrong."
      : "The id is required: lowercase letters, digits and dashes, as in windows-nvidia-rtx-3060.";
    copied.textContent = "";
  };

  const warn = document.getElementById("warnings");
  for (const text of warnings) {
    const line = document.createElement("div");
    line.className = "warn";
    line.textContent = text;
    warn.append(line);
  }

  field.value = record.id;
  field.addEventListener("input", show);
  copy.addEventListener("click", async () => {
    const text = pretty.textContent;
    try {
      await navigator.clipboard.writeText(text);
    } catch {
      const area = document.createElement("textarea");
      area.value = text;
      document.body.append(area);
      area.select();
      document.execCommand("copy");
      area.remove();
    }
    copied.textContent = "Copied. Save it as ~/.cache/stophium/devices/" + field.value + ".json";
  });
  show();
})();
