#!/usr/bin/env python3

import argparse
import base64
import hashlib
import http.server
import json
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import threading

HERE = os.path.dirname(os.path.abspath(__file__))
with open(os.path.join(HERE, "gpu_test_record.json")) as f:
    TEST_RECORD = json.load(f)
with open(os.path.join(HERE, "gpu_probe.js")) as f:
    PROBE_JS = f.read()

ENUMS1 = [3379, 3386, 3408, 33901, 33902, 34024, 34076, 34921, 34930, 35660,
          35661, 36347, 36348, 36349, 34047, 34852, 36063]
ENUMS2 = ENUMS1 + [32883, 35071, 35379, 35374, 35377, 36203, 33001, 33000,
                   37157, 35373, 35657, 35077, 36183, 37137, 34045, 35978,
                   35979, 35968, 35376, 35375, 35659, 37154, 35371, 35658,
                   35076, 35380]


PAGE_HTML = """<!doctype html><script src="/probe.js"></script><script>
(async () => {
  let result;
  try {
    const cfg = await (await fetch('/config.json')).json();
    const page = await runAll(cfg, (w, h) => {
      const c = document.createElement('canvas'); c.width = w; c.height = h; return c;
    });
    const worker = new Worker('/worker.js');
    const fromWorker = await new Promise(done => {
      worker.onmessage = e => done(e.data);
      worker.onerror = e => done({error: String(e.message)});
      worker.postMessage(cfg);
    });
    result = {page, worker: fromWorker};
  } catch (e) { result = {error: String(e && e.stack || e)}; }
  await fetch('/result', {method: 'POST', body: JSON.stringify(result)});
})();
</script>"""

WORKER_JS = """importScripts('/probe.js');
onmessage = async e => {
  try { postMessage(await runAll(e.data, (w, h) => new OffscreenCanvas(w, h))); }
  catch (err) { postMessage({error: String(err && err.stack || err)}); }
};"""

HEADFUL_FLAGS = ["--use-gl=angle", "--use-angle=gl", "--ignore-gpu-blocklist",
                 "--in-process-gpu"]


def run_chrome(chrome, mode, cfg, extra_flags, timeout=120):
    result = {}
    done = threading.Event()
    files = {"/": ("text/html", PAGE_HTML), "/probe.js": ("text/javascript", PROBE_JS),
             "/worker.js": ("text/javascript", WORKER_JS),
             "/config.json": ("application/json", json.dumps(cfg))}

    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            kind, body = files.get(self.path, ("text/plain", ""))
            data = body.encode()
            self.send_response(200 if self.path in files else 404)
            self.send_header("Content-Type", kind)
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def do_POST(self):
            body = self.rfile.read(int(self.headers["Content-Length"]))
            result["value"] = json.loads(body)
            self.send_response(204)
            self.end_headers()
            done.set()

        def log_message(self, *args):
            pass

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    profile = tempfile.mkdtemp(prefix="gpu-check-")
    url = f"http://127.0.0.1:{server.server_address[1]}/"
    command = [chrome, "--no-sandbox", f"--user-data-dir={profile}",
               "--no-first-run", "--enable-unsafe-webgpu", *extra_flags]
    if mode == "headless":
        command = [command[0], "--headless", *command[1:]]
    else:
        command = ["xvfb-run", "-a", *command, *HEADFUL_FLAGS]
    chrome_process = subprocess.Popen(command + [url], stdout=subprocess.DEVNULL,
                                      stderr=subprocess.DEVNULL, start_new_session=True)
    try:
        if not done.wait(timeout):
            return {"error": "timed out"}
        return result["value"]
    finally:
        os.killpg(chrome_process.pid, signal.SIGKILL)
        chrome_process.wait()
        server.shutdown()
        shutil.rmtree(profile, ignore_errors=True)


def digest(value):
    return hashlib.sha256(json.dumps(value, sort_keys=True).encode()).hexdigest()[:10]


def stock_digests(run):
    out = {}
    for where in ("page", "worker"):
        side = run.get(where) or {}
        for version in ("webgl1", "webgl2"):
            gl = side.get(version) or {}
            for part in ("exts", "params", "use", "unmasked", "translated"):
                out[f"{where}.{version}.{part}"] = digest(gl.get(part))
        gpu = side.get("webgpu") or {}
        for part in ("features", "limits", "info", "device"):
            out[f"{where}.webgpu.{part}"] = digest(gpu.get(part))
        out[f"{where}.caveat"] = digest(side.get("caveat"))
    return out


def as_list(value):
    return value if isinstance(value, list) else [value]


def compare_gl(stock, seen, record_section, version):
    if not seen:
        return {"error": "no context"}
    record_exts = record_section.get("extensions")
    expected = [e for e in stock["exts"] if e in record_exts] if record_exts else stock["exts"]
    wrong = {}
    for key, want in (record_section.get("parameters") or {}).items():
        got = seen["params"].get(key)
        if got is None or as_list(got) != want:
            wrong[key] = [got, want]
    failed = {name: r for name, r in seen["use"].items() if r is not True and r != "enabled"}
    return {
        "params_match": not wrong, "params_checked": len(record_section.get("parameters") or {}),
        "params_wrong": wrong,
        "exts_match": seen["exts"] == expected, "exts_shown": len(seen["exts"]),
        "exts_not_in_backend": [e for e in (record_exts or []) if e not in stock["exts"]],
        "exts_all_enabled": all(seen["enabled"].values()),
        "exts_used": sum(1 for r in seen["use"].values() if r is True),
        "exts_enabled_only": sorted(n for n, r in seen["use"].items() if r == "enabled"),
        "exts_failed": failed,
    }


def compare_gpu(stock, seen, record_section):
    if not seen or "features" not in seen or "features" not in stock:
        return {"error": "no adapter", "stock": stock, "seen": seen}
    record_features = set(record_section.get("features", stock["features"]))
    expected = sorted(set(stock["features"]) & record_features)
    want_limits = dict(stock["limits"])
    clamped = {}
    for name, value in record_section.get("limits", {}).items():
        if name not in want_limits:
            continue
        backend = want_limits[name]
        shown = max(backend, value) if name.startswith("min") else min(backend, value)
        if shown != value:
            clamped[name] = {"record": value, "backend": backend}
        want_limits[name] = shown
    wrong = {k: [seen["limits"].get(k), v] for k, v in want_limits.items() if seen["limits"].get(k) != v}
    return {
        "features_match": seen["features"] == expected, "features_shown": len(seen["features"]),
        "features_not_in_backend": sorted(record_features - set(stock["features"])),
        "limits_match": not wrong, "limits_wrong": wrong, "limits_clamped_to_backend": clamped,
        "isFallbackAdapter": seen["info"]["isFallbackAdapter"],
        "stock_isFallbackAdapter": stock["info"]["isFallbackAdapter"],
        "device": seen.get("device"), "hidden_feature_request": seen.get("hiddenFeature"),
    }


def compare(stock, seen, record):
    out = {}
    for where in ("page", "worker"):
        side, base = seen.get(where) or {}, stock.get(where) or {}
        if "error" in side or "error" in base:
            out[where] = {"error": side.get("error") or base.get("error")}
            continue
        webgl = record.get("webgl", {})
        unmasked = [webgl.get("unmaskedVendor"), webgl.get("unmaskedRenderer")]
        out[where] = {
            "webgl1": compare_gl(base["webgl1"], side["webgl1"], webgl, 1),
            "webgl2": compare_gl(base["webgl2"], side["webgl2"], record.get("webgl2", {}), 2),
            "unmasked_match": all((side[v] or {}).get("unmasked") == unmasked for v in ("webgl1", "webgl2")),
            "webgpu": compare_gpu(base["webgpu"], side["webgpu"], record.get("webgpu", {})),
            "caveat": {"stock": base["caveat"], "record": side["caveat"]},
        }
    return out


def pixel_digests(run):
    return {where: digest((run.get(where) or {}).get("pixels")) for where in ("page", "worker")}


def pixels_report(chrome):
    cfg = {"pixels": True}
    plain = run_chrome(chrome, "headless", cfg, [])
    seeded = run_chrome(chrome, "headless", cfg, ["--stophium-seed=12345"])
    again = run_chrome(chrome, "headless", cfg, ["--stophium-seed=12345"])
    other = run_chrome(chrome, "headless", cfg, ["--stophium-seed=999"])
    out = {"pixels_without_seed": pixel_digests(plain)}
    for where in ("page", "worker"):
        try:
            p, s, a, o = (r[where]["pixels"] for r in (plain, seeded, again, other))
        except (KeyError, TypeError):
            out[where] = {"error": [plain.get("error"), seeded.get("error")]}
            continue
        base, noisy = base64.b64decode(p["full"]), base64.b64decode(s["full"])
        changed = [abs(x - y) for x, y in zip(base, noisy) if x != y]
        out[where] = {
            "webgl2_bytes_changed": len(changed), "max_delta": max(changed, default=0),
            "webgl1_changed": p["full1"] != s["full1"],
            "same_seed_same_pixels": s["full"] == a["full"] and s["full1"] == a["full1"],
            "other_seed_differs": o["full"] != s["full"],
            "subrect_agrees": s["subOk"], "pack_rows_agree": s["packOk"],
            "pack_gaps_untouched": s["gapsOk"],
            "pbo_matches_direct_without_seed": p["full"] == p["viaPbo"],
            "pbo_path_noised": s["viaPbo"] != p["viaPbo"],
        }
    return out


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--chrome", default="out/dev/chrome")
    parser.add_argument("--record", help="persona record JSON (default: the test record)")
    parser.add_argument("--stock-only", action="store_true")
    args = parser.parse_args()
    record = json.load(open(args.record)) if args.record else TEST_RECORD
    if not record["id"].startswith("test-") and not args.record:
        sys.exit("the built-in record must be a test- record")
    modes = ["headless"] + (["headful"] if shutil.which("xvfb-run") else [])
    enums1 = sorted(set(ENUMS1) | {int(k) for k in record.get("webgl", {}).get("parameters", {})})
    enums2 = sorted(set(ENUMS2) | {int(k) for k in record.get("webgl2", {}).get("parameters", {})})
    record_file = tempfile.NamedTemporaryFile("w", suffix=".json", delete=False)
    json.dump(record, record_file)
    record_file.close()
    try:
        for mode in modes:
            cfg = {"enums1": enums1, "enums2": enums2}
            stock = run_chrome(args.chrome, mode, cfg, [])
            summary = {"mode": mode}
            if "error" in stock:
                print(json.dumps({**summary, "stock_error": stock["error"]}), flush=True)
                continue
            page = stock["page"]
            summary["stock"] = {
                "digests": stock_digests(stock),
                "renderer": (page.get("webgl1") or {}).get("unmasked"),
                "translated": (page.get("webgl1") or {}).get("translated"),
                "adapter": (page.get("webgpu") or {}).get("info"),
                "caveat": page.get("caveat"),
                "exts_failed": {v: {n: r for n, r in ((page.get(v) or {}).get("use") or {}).items()
                                    if r is not True} for v in ("webgl1", "webgl2")},
            }
            if args.stock_only:
                print(json.dumps(summary), flush=True)
                continue
            gpu = page.get("webgpu") or {}
            hidden = sorted(set(gpu.get("features", [])) - set(record.get("webgpu", {}).get("features", gpu.get("features", []))))
            cfg["hiddenFeature"] = hidden[0] if hidden else None
            seen = run_chrome(args.chrome, mode, cfg, [f"--stophium-persona={record_file.name}"])
            if "error" in seen:
                summary["record_error"] = seen["error"]
            else:
                summary["record"] = compare(stock, seen, record)
                summary["hidden_feature"] = cfg["hiddenFeature"]
            print(json.dumps(summary), flush=True)
        cfg = {"caveatOnly": True}
        for name, flags in (("swiftshader-webgl", ["--use-gl=angle", "--use-angle=swiftshader-webgl"]),
                            ("disable-gpu", ["--disable-gpu", "--enable-unsafe-swiftshader"]),
                            ("gl-disabled", ["--use-gl=disabled"])):
            errors = {"stock": run_chrome(args.chrome, "headless", cfg, flags)}
            if not args.stock_only:
                errors["record"] = run_chrome(args.chrome, "headless", cfg,
                                              flags + [f"--stophium-persona={record_file.name}"])
            print(json.dumps({"context_error": name, **errors}), flush=True)
        if args.stock_only:
            plain = run_chrome(args.chrome, "headless", {"pixels": True}, [])
            print(json.dumps({"pixels_without_seed": pixel_digests(plain)}), flush=True)
        else:
            print(json.dumps({"noise": pixels_report(args.chrome)}), flush=True)
    finally:
        os.unlink(record_file.name)


if __name__ == "__main__":
    main()
