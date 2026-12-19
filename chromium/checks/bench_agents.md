# Agent benchmark: stophium, agent-browser and browser-use

Goal: an agent driving stophium finishes web tasks with fewer tokens, in less time, and at least as accurately as with agent-browser or browser-use.

## What is measured

- `bench_tasks.py`: 20 tasks on public pages that hold still. There are 4 reads, 4 searches that open a result, 3 forms, 3 paginations, 2 tables and 4 flows of 4 or more actions. Each task names the words its answer must hold; every expected answer was checked against the live page on 2026-12-19.
- `bench_agents.py`: one model, `claude-sonnet-5-5`, at its default sampling and effort, at most 30 turns.
  - stophium and agent-browser are each one `browser` tool that takes an argv array, taught by the tool's own `skills get core`.
  - browser-use runs its default `Agent`, browser and prompts (`bench_browser_use.py`).
  - Each run records success, input tokens (uncached, cache writes and cache reads), output tokens, wall time and model cost at $2 / $2.50 / $0.10 / $10 per million. `report` prints the tables.
- `bench_scripted.py`: no model. Six of the tasks run as a fixed script, each tool the way its own guide teaches. It counts what the agent would read (tiktoken o200k), the commands, which stand for model turns, and the time. It repeats exactly and costs nothing.

## Results without a model (`bench_scripted.py`)

stophium is this stack. stophium-before is `main` before it, agent-browser is 0.45.1, and all ran on one 2-CPU sandbox. Each cell gives tokens read, commands and seconds; the second of two runs is shown, and both totals agreed within 2%.

| flow | stophium | stophium-before | agent-browser |
|---|---|---|---|
| docs | 5,884, 2, 1.1 | 6,112, 3, 1.2 | 11,166, 3, 1.4 |
| product | 520, 2, 1.2 | 376, 3, 1.4 | 684, 3, 1.6 |
| pizza order | 782, 8, 2.1 | 942, 15, 1.2 | 1,148, 9, 1.9 |
| login | 227, 4, 2.8 | 305, 8, 1.9 | 692, 5, 2.4 |
| checkout | 1,191, 12, 3.5 | 1,674, 24, 1.8 | 2,694, 13, 2.1 |
| todos | 500, 9, 2.4 | 975, 18, 1.0 | 1,105, 10, 1.7 |
| **total** | **9,104, 37, 13.1** | **10,384, 71, 8.6** | **17,489, 43, 11.2** |

What this shows:

- stophium reads 48% fewer tokens than agent-browser and runs 14% fewer commands, which means fewer model turns. Each turn re-sends the conversation, so the saving compounds in a real run.
- Against stophium-before, the stack halves the commands (71 to 37): an action's output now carries what changed, so no snapshot follows it. Tokens fall 12%.
- **Where stophium loses:**
  - Tool time. Each stophium action reads the page before and after and waits until it holds still, about 0.35 s against 0.26 s for agent-browser's `--observe` and 0.12 s for a bare action. In tool time alone, agent-browser is 15% faster over the six flows. One model turn costs seconds, so stophium should still finish sooner end to end, but only the model runs below can show that.
  - Simple reads. On `product`, stophium-before reads fewer tokens (376 against 520), because `open` now prints the page's refs before `read`.

## Second round without a model

The model runs below found browser-use cheapest and agent-browser fastest. The second round made four changes:

- `batch` takes its commands as an argument, and the skill teaches batching every known step.
- `read` is bounded to 4,000 characters, drops link addresses unless `--links` is given, and adds `--match`.
- A snapshot of only refs starts with a 300-character text preview.
- Less work per action: an action inside a batch reads nothing before it, a field action skips the quiet wait, and the snapshot after an action reuses settle's last tree read.

`checkout` here leaves out the sort `select`, which fails on saucedemo on this and the earlier stack alike (`stophium.not_editable`).

| build | tokens | commands | seconds |
|---|---|---|---|
| stack before the second round | 8,925 | 36 | 12.6 |
| second round, one command at a time | 5,782 | 36 | 9.7 |
| second round, each flow one `batch` (`--batch`) | 2,415 | 6 | 10.2 |
| agent-browser 0.45.1 | 17,195 | 42 | 10.6 |

- Bounded reads cut `docs` from 6,015 to 2,247 tokens one command at a time, and to 903 in a batch.
- Less work per action cut tool time 23% (12.6 s to 9.7 s).
- Run as one batch, these known flows take 6 commands instead of 36. In a model run a batch ends wherever the agent needs to see the page first, so the real saving is smaller.

## Results with the model (`bench_agents.py`)

Run on 2026-12-20: 3 runs of all 20 tasks per tool, 240 runs, `claude-sonnet-5-5`. stophium is this stack, stophium-before is `origin/main` (fff84de), agent-browser is 0.45.1, browser-use is 1.0.12. Every tool drove the same system Chromium 159 headless. Cost is computed from the token counts at the prices above and comes to $4.23 with a $0.16 pilot, far under the $40 plan, so nothing was cut.

| tool | success | input tokens | output tokens | model turns | cost | wall time | median time / task |
|---|---|---|---|---|---|---|---|
| stophium | 60/60 | 1,083,958 | 24,688 | 313 | $1.21 | 1,119 s | 14.7 s |
| stophium-before | 60/60 | 925,049 | 28,940 | 395 | $1.10 | 1,113 s | 16.9 s |
| agent-browser | 60/60 | 2,652,346 | 37,804 | 378 | $1.32 | 842 s | 12.6 s |
| browser-use | 60/60 | 650,101 | 26,046 | 173 | $0.45 | 1,038 s | 16.1 s |

Input tokens add uncached, cache-write and cache-read tokens. No run failed, so there are no failures by cause: all 240 answers held the expected words, none hit the 30-turn limit (most turns in one run: 23) and none crashed.

What this shows:

- Against agent-browser, stophium reads 59% fewer input tokens and takes 17% fewer turns, but costs only 8% less, because most of agent-browser's extra input is cache reads at $0.10 per million. Success is equal.
- agent-browser finishes sooner: 25% less total wall time, with a median of 12.6 s a task against 14.7 s. Per model turn it is quicker (2.2 s against 3.6 s), and stophium's fewer turns do not make up the difference. The gap is biggest on `checkout` (27 s against 61 s over a similar number of turns). The scripted comparison above predicted this tool-time cost.
- Against stophium-before, the stack cuts turns 21% (395 to 313) and output tokens 15%, but reads 17% more input tokens, costs 10% more and takes the same time. The turn saving is real on the flows (`pizza order` 11.7 to 8.0, `todos` 15.7 to 10.0, `docs` 5.3 to 2.7). It is lost where `open` and `read` now print more: `article` (13k to 44k tokens), `login` (9k to 16k) and `wikipedia` (30k to 41k).
- browser-use is the cheapest and the fewest turns: $0.45, 173 steps, 7k median input. Each step takes several actions and its own prompt is short. Its per-step time is high (6.0 s), so its wall time is close to stophium's.
- Each task ran 3 times, so a gap of a few cents or seconds on one task is noise. The four tools ran at the same time on one 8-CPU machine that other work was also using, so wall times are comparable between tools but not exact.

## How it was run

- The credential came from `with-secrets anthropic`. The agent harness's own `ANTHROPIC_BASE_URL` and `ANTHROPIC_AUTH_TOKEN` were unset for the run, which first made every call fail with a 401 before any tokens were used.
- Chromium came from `STOPHIUM_CHROME` and `AGENT_BROWSER_EXECUTABLE_PATH`, both the system Chromium, so no tool downloaded a browser.
- `bench_browser_use.py` now uses a local headless `Browser("chromium")` and `judge=False`. Without a browser argument browser-use 1.0 opens a Browser Use Cloud browser, which a local benchmark cannot use. The judge was turned off because it adds one more model request per task; its tokens are not in the browser-use row.

## Known gaps

- `snapshot --scope main` finds the main content in the accessibility tree: the `main` landmark, else the largest article. `read` uses stophy-parser's detection on the HTML. They usually pick the same region, but they are not one detector: stophy-parser does not expose the element it picks.
- browser-use's default `Agent` also calls a judge model after each task. It is off here, so browser-use's figures are lower than its default setup would give.
- All 240 runs passed, so the tasks cannot separate the tools on accuracy; harder tasks would be needed for that.
