# Agent benchmark: stophium, agent-browser and browser-use

Goal: an agent driving stophium finishes web tasks with fewer tokens, in less time, and at least as accurately as with agent-browser or browser-use.

## What is measured

- `bench_tasks.py`: 20 tasks on public pages that hold still. There are 4 reads, 4 searches that open a result, 3 forms, 3 paginations, 2 tables and 4 flows of 4 or more actions. Each task names the words its answer must hold; every expected answer was checked against the live page on 2026-12-19.
- `bench_agents.py`: one model, `claude-sonnet-5-5`, at its default sampling and effort, at most 30 turns.
  - stophium and agent-browser are each one `browser` tool that takes an argv array, taught by the tool's own `skills get core`.
  - browser-use runs its default `Agent`, browser and prompts (`bench_browser_use.py`).
  - Each run records the answer, the route checks, turns, actions, input tokens (uncached, cache writes and cache reads), output tokens, seconds by part and model cost at $2 / $2.50 / $0.10 / $10 per million. `report` prints the tables.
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

An earlier run of this harness is withdrawn. It counted a turn as a CLI call for stophium and as a model request for browser-use, ran the four tools at once on a busy machine, gave agent-browser a browser the harness never closed, and passed any answer that held the right words, including browser-use runs that went straight to the target URL. None of its numbers are comparable.

What the harness measures now:

- **Turns** are model requests, the final answer included, for every tool. **Actions** are the commands the model asked for: CLI calls, or tool calls in browser-use.
- Uncached input, cache writes and cache reads are counted and priced apart, per tool and per task.
- Each task has a route, checked on the browser itself (`bench_trace.py`): the one page the agent may load by address, the URLs it must reach by clicking or submitting, and for pages that change in place, an end state the page must show. A run that loads another page by address fails as a shortcut, whatever it answers. The browser each tool starts is `bench_chrome.sh`, which notes where to attach; every tool is checked the same way.
- Seconds are split into model requests, commands, startup (a first `open about:blank` for the CLIs) and close.
- Every run saves its full transcript, with the pages loaded and the timings, to `<out>.transcripts/`.
- Tools take turns task by task in one process.

Baseline: stophium-main (`origin/main`, fff84de) and browser-use 1.0.12, 1 run of each of the 20 tasks, `claude-sonnet-5-5`, one headless system Chromium 159, run 2026-12-20 and costing $0.49. The stack, agent-browser and a full 3-run comparison are not rerun here.

| tool | runs | passed | wrong answer | shortcut | no answer | error | turns / run | actions / run | cost / run | total cost |
|---|---|---|---|---|---|---|---|---|---|---|
| stophium-main | 20 | 19/20 | 0 | 1 | 0 | 0 | 5.5 | 6.7 | $0.018 | $0.36 |
| browser-use | 20 | 17/20 | 0 | 3 | 0 | 0 | 2.2 | 1.4 | $0.006 | $0.13 |

Tokens per run and what each kind costs per run:

| tool | uncached input | cache writes | cache reads | output | input $ | write $ | read $ | output $ |
|---|---|---|---|---|---|---|---|---|
| stophium-main | 13 | 4,813 | 10,847 | 490 | $0.0000 | $0.0120 | $0.0011 | $0.0049 |
| browser-use | 6 | 807 | 7,515 | 356 | $0.0000 | $0.0020 | $0.0008 | $0.0036 |

Seconds per run: the model's requests, the browser commands, starting the browser (a first `open about:blank` for the command-line tools), closing it, and the whole run. browser-use runs its actions inside its own steps, so its model time includes no commands and its other time is the rest.

| tool | model requests | commands | startup | close | whole run | median run |
|---|---|---|---|---|---|---|
| stophium-main | 8.7 | 3.9 | 0.6 | 0.1 | 13.5 | 12.8 |
| browser-use | 4.5 | 0.0 | 1.1 | 0.2 | 10.0 | 8.3 |

Passed by kind of task:

| tool | read | search | form | paginate | table | flow |
|---|---|---|---|---|---|---|
| stophium-main | 4/4 | 3/4 | 3/3 | 3/3 | 2/2 | 4/4 |
| browser-use | 4/4 | 1/4 | 3/3 | 3/3 | 2/2 | 4/4 |

Per task, per run: passed, turns, actions, then uncached input / cache writes / cache reads in thousands of tokens:

| task | stophium-main | browser-use |
|---|---|---|
| docs | 1/1, 6.0t, 5.0a, 0.0/1.0/9.5k | 1/1, 2.0t, 1.0a, 0.0/0.6/6.4k |
| product | 1/1, 3.0t, 2.0a, 0.0/0.6/4.3k | 1/1, 2.0t, 2.0a, 0.0/0.5/6.5k |
| article | 1/1, 4.0t, 3.0a, 0.0/8.7/5.9k | 1/1, 2.0t, 1.0a, 0.0/0.7/6.5k |
| reference | 1/1, 4.0t, 3.0a, 0.0/4.6/6.0k | 1/1, 2.0t, 1.0a, 0.0/1.2/6.5k |
| wikipedia | 1/1, 5.0t, 5.0a, 0.0/14.2/14.5k | 1/1, 2.0t, 1.0a, 0.0/0.5/6.5k |
| quotes tag | 0/1, 4.0t, 4.0a, 0.0/1.2/6.4k | 0/1, 2.0t, 1.0a, 0.0/0.5/6.5k |
| book category | 1/1, 6.0t, 7.0a, 0.0/5.1/16.5k | 0/1, 2.0t, 1.0a, 0.0/0.4/6.4k |
| docs search | 1/1, 7.0t, 8.0a, 0.0/13.0/18.9k | 0/1, 3.0t, 2.0a, 0.0/0.7/10.1k |
| pizza order | 1/1, 7.0t, 11.0a, 0.0/3.5/13.1k | 1/1, 3.0t, 2.0a, 0.0/1.5/10.2k |
| login | 1/1, 5.0t, 6.0a, 0.0/2.2/6.9k | 1/1, 2.0t, 1.0a, 0.0/0.4/6.5k |
| bad login | 1/1, 6.0t, 6.0a, 0.0/2.1/8.0k | 1/1, 2.0t, 2.0a, 0.0/0.5/6.4k |
| quotes page 2 | 1/1, 4.0t, 4.0a, 0.0/3.6/4.9k | 1/1, 2.0t, 1.0a, 0.0/0.8/6.4k |
| books page 3 | 1/1, 6.0t, 6.0a, 0.0/6.5/14.3k | 1/1, 2.0t, 1.0a, 0.0/0.4/6.4k |
| infinite scroll | 1/1, 5.0t, 4.0a, 0.0/4.6/6.1k | 1/1, 2.0t, 1.0a, 0.0/0.9/6.5k |
| largest due | 1/1, 3.0t, 2.0a, 0.0/2.2/2.8k | 1/1, 2.0t, 1.0a, 0.0/0.5/6.4k |
| w3schools | 1/1, 3.0t, 2.0a, 0.0/7.8/2.8k | 1/1, 2.0t, 1.0a, 0.0/0.5/6.5k |
| checkout | 1/1, 14.0t, 20.0a, 0.0/5.3/42.3k | 1/1, 3.0t, 2.0a, 0.0/1.6/10.6k |
| add and remove | 1/1, 4.0t, 9.0a, 0.0/2.6/5.3k | 1/1, 2.0t, 1.0a, 0.0/0.4/6.5k |
| todos | 1/1, 5.0t, 13.0a, 0.0/3.4/8.4k | 1/1, 2.0t, 1.0a, 0.0/0.6/6.5k |
| cart | 1/1, 9.0t, 13.0a, 0.0/4.1/19.9k | 1/1, 4.0t, 4.0a, 0.0/3.0/16.1k |

Failed runs:

| tool | task | cause | what the route check saw | runs |
|---|---|---|---|---|
| browser-use | book category | shortcut | loaded https://books.toscrape.com/catalogue/category/books/travel_2/index.html directly | 1 |
| browser-use | docs search | shortcut | loaded https://docs.python.org/3/search.html?q=pathlib directly; loaded https://docs.pytho | 1 |
| browser-use | quotes tag | shortcut | loaded https://quotes.toscrape.com/tag/love/ directly; loaded https://quotes.toscrape.com/ | 1 |
| stophium-main | quotes tag | shortcut | loaded https://quotes.toscrape.com/tag/love/ directly | 1 |


What this shows:

- stophium-main needs 5.5 turns and 6.7 actions a run against 2.2 and 1.4 for browser-use, and costs $0.018 a run against $0.006. Cache writes are most of the gap: 4,813 tokens a run against 807, which is $0.012 against $0.002 of the cost. Uncached input is a dozen tokens for both.
- A run takes 13.5 s against 10.0 s. stophium-main spends 3.9 s of it in commands and 8.7 s in model requests, against 4.5 s of model requests for browser-use, so the turns are what cost the time.
- browser-use fails 3 of the 4 search tasks as shortcuts: it loads the category, search results or tag page by address, where the task says to click or use the search box. stophium-main fails one the same way (`quotes tag`). Its low action count is partly that.
- With one run per task, a pass or fail on one task is not a rate. Treat the totals as a baseline to repeat with more runs.

## How it was run

- The credential came from `with-secrets anthropic`. The agent harness's own `ANTHROPIC_BASE_URL` and `ANTHROPIC_AUTH_TOKEN` were unset for the run, which first made every call fail with a 401 before any tokens were used.
- The venv for `bench_agents.py` holds anthropic, websockets and browser-use. `BENCH_REAL_CHROME` names the Chromium that `bench_chrome.sh` starts.
- browser-use runs on a local headless `Browser("chromium")` with its judge call off. Without a browser argument it opens a Browser Use Cloud browser. The judge's tokens are not in its row.
- The model cannot choose the session: `--session` in its argv is dropped, because agent-browser's guide has it make its own, which left the run's browser unwatched.

## Known gaps

- `snapshot --scope main` finds the main content in the accessibility tree: the `main` landmark, else the largest article. `read` uses stophy-parser's detection on the HTML. They usually pick the same region, but they are not one detector: stophy-parser does not expose the element it picks.
- browser-use's default `Agent` also calls a judge model after each task. It is off here, so browser-use's figures are lower than its default setup would give.
- The route checks see pages loaded and the state a page ends in. A change made and undone inside one script call, such as sorting the products, is not seen, so `checkout` does not check the sort. A shortcut by script, such as setting `location.href`, looks like a click.
