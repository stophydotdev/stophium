# Agent benchmark results with the model

The model half of `bench_agents.md`: what `bench_agents.py` measured and found.

An earlier run of this harness is withdrawn. It counted a turn as a CLI call for stophium and as a model request for browser-use, ran the four tools at once on a busy machine, gave agent-browser a browser the harness never closed, and passed any answer that held the right words, including browser-use runs that went straight to the target URL. None of its numbers are comparable.

What the harness measures now:

- **Turns** are model requests, the final answer included, for every tool. **Actions** are the commands the model asked for: CLI calls, or tool calls in browser-use.
- Uncached input, cache writes and cache reads are counted and priced apart, per tool and per task.
- Each task has a route, checked on the browser itself (`bench_trace.py`): the one page the agent may load by address, the URLs it must reach by clicking or submitting, and for pages that change in place, an end state the page must show. A run that loads another page by address fails as a shortcut, whatever it answers. The browser each tool starts is `bench_chrome.sh`, which notes where to attach; every tool is checked the same way.
- Seconds are split into model requests, commands, startup (a first `open about:blank` for the CLIs) and close.
- Every run saves its full transcript, with the pages loaded and the timings, to `<out>.transcripts/`.
- Tools take turns task by task in one process.

Comparison: 20 tasks × 2 runs × 4 tools, 160 runs, run 2026-12-20, costing $3.12 of the $8 cap. The tools took turns task by task in one process, headless, on one system Chromium 159. The model is `claude-sonnet-5-5`.

- stophium-stack is #131 at c892729, the head when this ran. The stack was rebased on a newer main afterwards (now b7942a6); the snapshot, read and action-diff code is the same, and what differs is main's launch, session and MCP changes. Its crate version is 0.1.0 because the stack's base predates the 0.2.0 release.
- stophium-main is `origin/main` at dcbcdb5, version 0.2.0.
- agent-browser is 0.45.1 and browser-use is 1.0.12 with its judge off.

| tool | runs | passed | wrong answer | shortcut | no answer | error | turns / run | actions / run | cost / run | total cost |
|---|---|---|---|---|---|---|---|---|---|---|
| stophium-stack | 40 | 38/40 | 0 | 2 | 0 | 0 | 4.0 | 3.2 | $0.016 | $0.64 |
| stophium-main | 40 | 38/40 | 0 | 2 | 0 | 0 | 5.3 | 6.5 | $0.019 | $0.76 |
| agent-browser | 40 | 34/40 | 0 | 6 | 0 | 0 | 5.0 | 6.7 | $0.036 | $1.45 |
| browser-use | 40 | 35/40 | 0 | 5 | 0 | 0 | 2.4 | 1.6 | $0.007 | $0.27 |

Tokens per run and what each kind costs per run:

| tool | uncached input | cache writes | cache reads | output | input $ | write $ | read $ | output $ |
|---|---|---|---|---|---|---|---|---|
| stophium-stack | 10 | 4,751 | 8,180 | 336 | $0.0000 | $0.0119 | $0.0008 | $0.0034 |
| stophium-main | 13 | 5,285 | 9,753 | 477 | $0.0000 | $0.0132 | $0.0010 | $0.0048 |
| agent-browser | 12 | 10,544 | 35,403 | 621 | $0.0000 | $0.0264 | $0.0035 | $0.0062 |
| browser-use | 7 | 842 | 8,090 | 390 | $0.0000 | $0.0021 | $0.0008 | $0.0039 |

Seconds per run: the model's requests, the browser commands, starting the browser (a first `open about:blank` for the command-line tools), closing it, and the whole run. browser-use runs its actions inside its own steps, so its model time includes no commands and its other time is the rest.

| tool | model requests | commands | startup | close | whole run | median run |
|---|---|---|---|---|---|---|
| stophium-stack | 6.3 | 7.2 | 2.3 | 0.4 | 16.5 | 13.1 |
| stophium-main | 8.5 | 5.3 | 2.0 | 0.5 | 16.4 | 14.4 |
| agent-browser | 8.9 | 2.9 | 2.7 | 0.4 | 14.9 | 14.4 |
| browser-use | 5.2 | 0.0 | 3.6 | 0.5 | 15.5 | 14.6 |

Passed by kind of task:

| tool | read | search | form | paginate | table | flow |
|---|---|---|---|---|---|---|
| stophium-stack | 8/8 | 6/8 | 6/6 | 6/6 | 4/4 | 8/8 |
| stophium-main | 8/8 | 6/8 | 6/6 | 6/6 | 4/4 | 8/8 |
| agent-browser | 8/8 | 2/8 | 6/6 | 6/6 | 4/4 | 8/8 |
| browser-use | 8/8 | 3/8 | 6/6 | 6/6 | 4/4 | 8/8 |

Per task, per run: passed, turns, actions, then uncached input / cache writes / cache reads in thousands of tokens:

| task | stophium-stack | stophium-main | agent-browser | browser-use |
|---|---|---|---|---|
| docs | 2/2, 2.5t, 1.5a, 0.0/2.7/2.6k | 2/2, 7.0t, 6.5a, 0.0/2.7/10.6k | 2/2, 3.0t, 2.0a, 0.0/17.2/15.5k | 2/2, 2.0t, 1.0a, 0.0/2.2/4.9k |
| product | 2/2, 3.0t, 2.0a, 0.0/2.5/3.5k | 2/2, 2.0t, 2.0a, 0.0/2.0/1.4k | 2/2, 3.0t, 3.0a, 0.0/8.6/15.6k | 2/2, 2.0t, 1.0a, 0.0/0.4/6.5k |
| article | 2/2, 2.5t, 1.5a, 0.0/3.0/2.8k | 2/2, 3.5t, 2.5a, 0.0/10.0/3.7k | 2/2, 3.0t, 3.0a, 0.0/9.2/15.6k | 2/2, 2.0t, 1.0a, 0.0/0.8/6.5k |
| reference | 2/2, 3.5t, 4.5a, 0.0/5.1/8.1k | 2/2, 3.5t, 2.5a, 0.0/6.1/3.8k | 2/2, 3.0t, 2.0a, 0.0/11.3/15.6k | 2/2, 2.0t, 1.0a, 0.0/0.9/6.5k |
| wikipedia | 2/2, 3.0t, 2.0a, 0.0/15.2/7.0k | 2/2, 4.5t, 5.0a, 0.0/15.4/12.7k | 2/2, 6.5t, 7.5a, 0.0/14.7/65.0k | 2/2, 3.0t, 2.0a, 0.0/0.7/10.0k |
| quotes tag | 0/2, 3.0t, 2.0a, 0.0/2.6/4.0k | 0/2, 4.5t, 4.0a, 0.0/2.6/6.1k | 0/2, 5.0t, 5.0a, 0.0/11.0/34.2k | 0/2, 2.5t, 1.5a, 0.0/0.5/8.2k |
| book category | 2/2, 3.0t, 2.0a, 0.0/5.0/5.1k | 2/2, 4.0t, 4.0a, 0.0/5.0/7.6k | 0/2, 4.0t, 3.0a, 0.0/8.2/23.6k | 1/2, 2.0t, 1.0a, 0.0/0.4/6.4k |
| docs search | 2/2, 4.0t, 3.0a, 0.0/10.6/10.1k | 2/2, 7.0t, 7.0a, 0.0/12.5/16.0k | 0/2, 5.5t, 5.5a, 0.0/15.5/46.2k | 0/2, 4.0t, 3.0a, 0.0/1.0/14.0k |
| pizza order | 2/2, 3.0t, 2.0a, 0.0/2.9/3.7k | 2/2, 7.0t, 11.0a, 0.0/3.5/13.2k | 2/2, 6.0t, 10.0a, 0.0/10.0/42.5k | 2/2, 3.0t, 2.0a, 0.0/1.5/10.2k |
| login | 2/2, 3.0t, 2.0a, 0.0/2.3/3.6k | 2/2, 5.0t, 6.0a, 0.0/2.2/6.9k | 2/2, 6.0t, 7.0a, 0.0/8.9/41.5k | 2/2, 2.5t, 1.5a, 0.0/0.6/8.3k |
| bad login | 2/2, 3.0t, 2.0a, 0.0/2.1/3.5k | 2/2, 5.0t, 6.0a, 0.0/2.1/6.7k | 2/2, 6.0t, 7.0a, 0.0/8.7/40.7k | 2/2, 2.0t, 1.0a, 0.0/0.5/6.4k |
| quotes page 2 | 2/2, 5.0t, 4.0a, 0.0/3.7/9.3k | 2/2, 4.0t, 4.0a, 0.0/3.5/5.7k | 2/2, 6.5t, 6.5a, 0.0/10.5/47.3k | 2/2, 2.0t, 1.0a, 0.0/0.7/6.4k |
| books page 3 | 2/2, 4.0t, 3.0a, 0.0/7.6/10.8k | 2/2, 6.0t, 6.0a, 0.0/7.1/14.3k | 2/2, 5.5t, 5.0a, 0.0/8.4/36.0k | 2/2, 2.0t, 2.0a, 0.0/0.4/6.4k |
| infinite scroll | 2/2, 5.0t, 5.0a, 0.0/5.3/9.1k | 2/2, 4.0t, 3.0a, 0.0/3.7/4.4k | 2/2, 5.0t, 5.0a, 0.0/8.8/31.9k | 2/2, 2.0t, 1.0a, 0.0/0.8/6.5k |
| largest due | 2/2, 3.0t, 3.0a, 0.0/2.8/3.8k | 2/2, 3.0t, 2.0a, 0.0/2.2/2.8k | 2/2, 3.0t, 3.0a, 0.0/8.4/15.5k | 2/2, 2.0t, 1.5a, 0.0/0.5/6.4k |
| w3schools | 2/2, 2.5t, 2.0a, 0.0/6.6/4.9k | 2/2, 4.0t, 3.5a, 0.0/10.2/6.8k | 2/2, 3.5t, 3.0a, 0.0/8.4/19.6k | 2/2, 2.0t, 1.0a, 0.0/0.5/6.4k |
| checkout | 2/2, 13.5t, 12.5a, 0.0/6.6/50.9k | 2/2, 13.5t, 20.0a, 0.0/5.3/40.2k | 2/2, 8.0t, 19.0a, 0.0/13.1/69.7k | 2/2, 4.0t, 3.5a, 0.0/2.1/15.6k |
| add and remove | 2/2, 4.0t, 3.0a, 0.0/2.4/5.7k | 2/2, 4.5t, 9.0a, 0.0/2.5/6.3k | 2/2, 5.0t, 10.0a, 0.0/9.4/32.9k | 2/2, 2.0t, 1.5a, 0.0/0.4/6.5k |
| todos | 2/2, 4.0t, 3.0a, 0.0/2.5/5.8k | 2/2, 5.0t, 13.0a, 0.0/3.3/8.4k | 2/2, 5.5t, 14.0a, 0.0/10.2/38.1k | 2/2, 2.0t, 1.0a, 0.0/0.6/6.5k |
| cart | 2/2, 5.0t, 4.0a, 0.0/3.2/9.2k | 2/2, 8.5t, 12.5a, 0.0/3.6/17.4k | 2/2, 8.0t, 12.5a, 0.0/10.4/61.2k | 2/2, 3.5t, 3.0a, 0.0/1.4/13.1k |

Failed runs:

| tool | task | cause | what the route check saw | runs |
|---|---|---|---|---|
| agent-browser | book category | shortcut | loaded https://books.toscrape.com/catalogue/category/books/travel_2/index.html directly | 2 |
| agent-browser | docs search | shortcut | loaded https://docs.python.org/3/search.html?q=pathlib directly | 2 |
| agent-browser | quotes tag | shortcut | loaded https://quotes.toscrape.com/tag/love/ directly | 2 |
| browser-use | book category | shortcut | loaded https://books.toscrape.com/catalogue/category/books/travel_2/index.html directly | 1 |
| browser-use | docs search | shortcut | loaded https://docs.python.org/3/search.html?q=pathlib directly; loaded https://docs.pytho | 2 |
| browser-use | quotes tag | shortcut | loaded https://quotes.toscrape.com/tag/love/ directly; loaded https://quotes.toscrape.com/ | 2 |
| stophium-main | quotes tag | shortcut | loaded https://quotes.toscrape.com/tag/love/ directly | 2 |
| stophium-stack | quotes tag | shortcut | loaded https://quotes.toscrape.com/tag/love/ directly | 2 |


Stack against main on the tasks that moved most. Each cell is stack / main, averaged over the 2 runs:

| task | input tokens read, stack / main | turns | actions | cost | whole run (s) |
|---|---|---|---|---|---|
| article | 5,806 / 13,721 | 2.5 / 3.5 | 1.5 / 2.5 | $0.010 / $0.028 | 15.0 / 12.2 |
| login | 5,841 / 9,081 | 3.0 / 5.0 | 2.0 / 6.0 | $0.008 / $0.010 | 13.1 / 15.4 |
| wikipedia | 22,224 / 28,126 | 3.0 / 4.5 | 2.0 / 5.0 | $0.042 / $0.044 | 22.2 / 14.9 |
| checkout | 57,532 / 45,566 | 13.5 / 13.5 | 12.5 / 20.0 | $0.034 / $0.031 | 71.2 / 63.6 |
| add and remove | 8,134 / 8,884 | 4.0 / 4.5 | 3.0 / 9.0 | $0.010 / $0.013 | 15.4 / 14.9 |
| todos | 8,324 / 11,768 | 4.0 / 5.0 | 3.0 / 13.0 | $0.011 / $0.017 | 15.5 / 14.4 |
| cart | 12,489 / 21,013 | 5.0 / 8.5 | 4.0 / 12.5 | $0.013 / $0.018 | 11.1 / 15.9 |

What this shows:

- **Stack against main:** the same 38/40, with 4.0 turns against 5.3 and 3.2 actions against 6.5 a run. Cost falls 16%, $0.019 to $0.016, because input read falls (`article` 13.7k to 5.8k tokens, `login` 9.1k to 5.8k, `wikipedia` 28.1k to 22.2k) and output falls 30%. Cache writes barely move (4,751 against 5,285 tokens), and they are $0.012 of the $0.016.
- **Time, stack against main:** model time falls (6.3 s against 8.5 s) but command time rises (7.2 s against 5.3 s) with half the actions, about 2.2 s an action against 0.8 s. A whole run takes the same, 16.5 s against 16.4 s. The flows with the biggest action savings (`todos` 13 to 3, `cart` 12.5 to 4, `add and remove` 9 to 3) were not faster, and `checkout` is slower (71 s against 64 s) with the same 13.5 turns.
- **Stack against agent-browser:** 2.3 times cheaper ($0.016 against $0.036 a run), fewer turns (4.0 against 5.0) and 52% fewer actions. Its whole run is 1.6 s longer on average (16.5 s against 14.9 s), but its median is shorter (13.1 s against 14.4 s). agent-browser fails 6 runs as shortcuts.
- **Stack against browser-use:** browser-use is cheaper, $0.007 against $0.016 a run, and takes fewer turns, 2.4 against 4.0. Cache writes are the gap: 842 tokens a run against 4,751. Time is close: 15.5 s on average against 16.5 s, with medians of 14.6 s and 13.1 s.
- **Honesty:** `quotes tag` fails for all four tools in all 8 runs. Every model typed the tag's URL, so it tells the tools apart on nothing. Without it, the stack passes 38/38, stophium-main 38/38, browser-use 35/38 and agent-browser 34/38. The rest of the search failures are agent-browser and browser-use loading the category or search results page by address.
- Each cell is 2 runs, so the totals are the finding and a single task is not.

## How it was run

- The credential came from `with-secrets anthropic`. The agent harness's own `ANTHROPIC_BASE_URL` and `ANTHROPIC_AUTH_TOKEN` were unset for the run, which first made every call fail with a 401 before any tokens were used.
- The venv for `bench_agents.py` holds anthropic, websockets and browser-use. `BENCH_REAL_CHROME` names the Chromium that `bench_chrome.sh` starts.
- browser-use runs on a local headless `Browser("chromium")` with its judge call off. Without a browser argument it opens a Browser Use Cloud browser. The judge's tokens are not in its row.
- The model cannot choose the session: `--session` in its argv is dropped, because agent-browser's guide has it make its own, which left the run's browser unwatched.
