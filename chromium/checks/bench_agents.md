# Agent benchmark: stophium, agent-browser and browser-use

Goal: an agent driving stophium finishes web tasks with fewer tokens, in less time, and at least as accurately as with agent-browser or browser-use.

## What is measured

- `bench_tasks.py`: 20 tasks on public pages that hold still. There are 4 reads, 4 searches that open a result, 3 forms, 3 paginations, 2 tables and 4 flows of 4 or more actions. Each task names the words its answer must hold; every expected answer was checked against the live page on 2026-12-19.
- `bench_agents.py`: one model, `claude-sonnet-5-5`, at its default sampling and effort, at most 30 turns.
  - stophium and agent-browser are each one `browser` tool that takes an argv array, taught by the tool's own `skills get core`.
  - browser-use runs its default `Agent`, browser and prompts (`bench_browser_use.py`).
  - Each run records the answer, the route checks, turns, actions, input tokens (uncached, cache writes and cache reads), output tokens, seconds by part and model cost at $2 / $2.50 / $0.10 / $10 per million. `report` prints the tables.
- `bench_scripted.py`: no model. Six of the tasks run as a fixed script, each tool the way its own guide teaches. It counts what the agent would read (tiktoken o200k), the commands, which stand for model turns, and the time. It repeats exactly and costs nothing.

Results: `bench_scripted.md` without a model, `bench_agents_results.md` with one.

## Known gaps

- `snapshot --scope main` finds the main content in the accessibility tree: the `main` landmark, else the largest article. `read` uses stophy-parser's detection on the HTML. They usually pick the same region, but they are not one detector: stophy-parser does not expose the element it picks.
- browser-use's default `Agent` also calls a judge model after each task. It is off here, so browser-use's figures are lower than its default setup would give.
- The route checks see pages loaded and the state a page ends in. A change made and undone inside one script call, such as sorting the products, is not seen, so `checkout` does not check the sort. A shortcut by script, such as setting `location.href`, looks like a click.
