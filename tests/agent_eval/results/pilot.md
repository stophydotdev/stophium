# Agent test: pilot

3 pairs of runs over 3 tasks.

| | Stophium | Chrome |
|-|-|-|
| correct | 2 | 2 |
| wrong | 0 | 0 |
| gave up | 0 | 0 |
| blocked | 1 | 1 |
| limit | 0 | 0 |
| harness error | 0 | 0 |
| runs that met a block page | 1 | 1 |
| median steps | 2 | 3 |
| median seconds | 6.1 | 6.5 |
| median cost, $ | 0.0122 | 0.0098 |

- Finished: no pair disagreed. That does not prove the browsers are equal: 3 pairs are few.
- Met a block page: no pair disagreed. That does not prove the browsers are equal: 3 pairs are few.

| Round | Task | Kind | Stophium | Chrome |
|-|-|-|-|-|
| 1 | checkout | local | correct | correct |
| 1 | books | practice | correct | correct |
| 1 | npm | protected | blocked (Cloudflare) | blocked (Cloudflare) |

Runs whose browser was not confirmed sandboxed: 0.
This phase cost $0.0740. The ledger holds $0.0740 spent and $0.0000 still reserved, of $9.50.
Tokens: 58 input, 16758 cache write, 97960 cache read, 2222 output.
