# Agent test

Compares Stophium with Chrome of the same version for a [browser-use](https://github.com/browser-use/browser-use)
agent on 36 tasks: 12 on a local practice site, 8 on public practice sites, 8 on reference sites and 8 on
sites that commonly run bot protection. A second set of 32 read-only tasks in `normal.py` uses ordinary sites that
showed no bot wall, and has its own results. Run it as root on Linux with Python 3.13, `certutil` and the
Chrome for Testing that Playwright installs.

```sh
python3 tests/agent_eval/test_harness.py       # the money gate, the jail and the graders. Free
python3 tests/agent_eval/run.py check          # every task with a scripted stand-in, no model. Free
python3 tests/agent_eval/run.py check --normal # the same for the ordinary sites. Free
python3 tests/agent_eval/run.py rehearse       # the two commands below with the stand-in. Free
STOPHIUM_EVAL_KEY=... python3 tests/agent_eval/run.py pilot   # 3 tasks, to measure the cost
STOPHIUM_EVAL_KEY=... python3 tests/agent_eval/run.py full    # as many full rounds as fit, at most 3
STOPHIUM_EVAL_KEY=... python3 tests/agent_eval/run.py normal  # the ordinary sites, after full, in the same way
```

`pilot`, `full` and `normal` spend money and together stop at $9.50. Run them in the same container: each needs the
ledger of the one before. None runs twice. Summaries go to `results/`. Transcripts, which hold page content, stay in
`/var/tmp/stophium-eval-private`.

- **The gate** (`gate.py`) alone holds the key. It reserves the worst-case price before each request and prices
  each answer from its usage. A crash or an unclear answer costs the full reservation.
- **The jail** (`jail.py`) runs the agent and browser as `nobody` in its own network, process and mount
  namespaces. It can reach only the gate, the practice site and an HTTPS proxy for public hosts. Services this
  machine may hold credentials for, such as GitHub, are closed to both browsers.
- **Outcomes** follow fixed rules in `run.py` and `tasks.py`. An answer counts only if a page showed it, and a
  block counts only if the page's own text says so.
- Both browsers get the same prompt, model (Claude Sonnet 5.6 at medium effort), 15 steps and 240 seconds. Stophium also gets
  `--enable-features=NetworkServiceSandbox`.

Where a proxy re-signs HTTPS, as in our cloud containers, sites see the proxy's connection and not the
browser's. Block rates from there do not carry over to a direct connection.
