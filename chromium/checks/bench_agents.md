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

## Results with the model (`bench_agents.py`)

Not run yet. The task's credential helper, `with-secrets anthropic`, does not exist in the sandbox this was built in. The only Anthropic credentials there belong to the agent harness itself, so they were not used. The harness was checked end to end with a scripted stand-in for the SDK, on stophium and on agent-browser. browser-use 1.0.12 is installed and its doctor passes, but it has not run a task.

To run it, first measure one task and check the cost, then size the runs to stay near $40:

    export STOPHIUM_CHROME=...   # and ANTHROPIC_API_KEY, never printed
    uv run --with anthropic chromium/checks/bench_agents.py run --tool stophium \
        --binary target/release/stophium --tasks checkout --out one.jsonl
    python3 chromium/checks/bench_agents.py report one.jsonl
    # then, per tool, --runs 3 over all 20 tasks; the before build with --label stophium-before

## Known gaps

- `snapshot --scope main` finds the main content in the accessibility tree: the `main` landmark, else the largest article. `read` uses stophy-parser's detection on the HTML. They usually pick the same region, but they are not one detector: stophy-parser does not expose the element it picks.
- browser-use's default `Agent` also calls a judge model after each task. Its tokens count toward browser-use, because that is its default setup.
