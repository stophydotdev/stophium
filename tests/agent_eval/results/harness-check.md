# Agent test: check

**Harness test only.** A scripted stand-in played each task's known solution. No model ran and no money was
spent, so this says nothing about how well an AI agent does. Dollar amounts are made up by the stand-in.

36 pairs of runs over 36 tasks.

| | Stophium | Chrome |
|-|-|-|
| correct | 32 | 31 |
| wrong | 0 | 0 |
| gave up | 0 | 0 |
| blocked | 4 | 5 |
| limit | 0 | 0 |
| harness error | 0 | 0 |
| runs that met a block page | 4 | 5 |
| median steps | 2 | 2 |
| median seconds | 3.15 | 3.2 |
| median cost, $ | 0.0201 | 0.0201 |

- Finished: only Stophium 1, only Chrome 0. Difference in share, 95% interval +0% to +8%; exact paired test p = 1.00.
- Met a block page: only Stophium 0, only Chrome 1. Difference in share, 95% interval -8% to +0%; exact paired test p = 1.00.

| Round | Task | Kind | Stophium | Chrome |
|-|-|-|-|-|
| 0 | canvas | local | correct | correct |
| 0 | checkout | local | correct | correct |
| 0 | combobox | local | correct | correct |
| 0 | dialog | local | correct | correct |
| 0 | download | local | correct | correct |
| 0 | form | local | correct | correct |
| 0 | iframe | local | correct | correct |
| 0 | menu | local | correct | correct |
| 0 | scroll | local | correct | correct |
| 0 | table | local | correct | correct |
| 0 | tabs | local | correct | correct |
| 0 | upload | local | correct | correct |
| 0 | books | practice | correct | correct |
| 0 | dynamic | practice | correct | correct |
| 0 | laptops | practice | correct | correct |
| 0 | quotes-js | practice | correct | correct |
| 0 | quotes-search | practice | correct | correct |
| 0 | saucedemo | practice | correct | correct |
| 0 | shop-search | practice | correct | correct |
| 0 | tables | practice | correct | correct |
| 0 | etsy | protected | correct | correct |
| 0 | goodreads | protected | correct | correct |
| 0 | homedepot | protected | correct | correct |
| 0 | imdb ⚠ | protected | correct | blocked (Other) |
| 0 | npm | protected | blocked (Cloudflare) | blocked (Cloudflare) |
| 0 | reddit | protected | blocked (Other) | blocked (Other) |
| 0 | stackoverflow | protected | correct | correct |
| 0 | walmart | protected | blocked (PerimeterX or HUMAN) | blocked (PerimeterX or HUMAN) |
| 0 | arxiv | reference | correct | correct |
| 0 | crates | reference | correct | correct |
| 0 | gutenberg | reference | correct | correct |
| 0 | hackernews | reference | correct | correct |
| 0 | pypi | reference | correct | correct |
| 0 | rfc | reference | correct | correct |
| 0 | wikipedia | reference | correct | correct |
| 0 | worldbank | reference | blocked (Cloudflare) | blocked (Cloudflare) |

Runs whose browser was not confirmed sandboxed: 0.
