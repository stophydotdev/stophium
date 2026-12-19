# Agent benchmark without a model

The scripted half of `bench_agents.md`: `bench_scripted.py` runs six of the tasks as a fixed script and costs nothing.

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
