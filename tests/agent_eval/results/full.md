# Agent test: full

108 pairs of runs over 36 tasks.

| | Stophium | Chrome |
|-|-|-|
| correct | 91 | 88 |
| wrong | 2 | 2 |
| gave up | 0 | 0 |
| blocked | 15 | 18 |
| limit | 0 | 0 |
| harness error | 0 | 0 |
| runs that met a block page | 15 | 19 |
| median steps | 3 | 3 |
| median seconds | 7.3 | 7.2 |
| median cost, $ | 0.0079 | 0.0087 |

- Finished: only Stophium 6, only Chrome 3. Difference in share, 95% interval +0% to +8%; exact paired test p = 0.51.
- Met a block page: only Stophium 1, only Chrome 5. Difference in share, 95% interval -10% to +0%; exact paired test p = 0.22.

| Round | Task | Kind | Stophium | Chrome |
|-|-|-|-|-|
| 1 | canvas | local | correct | correct |
| 1 | checkout | local | correct | correct |
| 1 | combobox | local | correct | correct |
| 1 | dialog | local | correct | correct |
| 1 | download | local | correct | correct |
| 1 | form | local | correct | correct |
| 1 | iframe ⚠ | local | wrong | correct |
| 1 | menu | local | correct | correct |
| 1 | scroll | local | correct | correct |
| 1 | table | local | correct | correct |
| 1 | tabs | local | correct | correct |
| 1 | upload | local | correct | correct |
| 1 | books | practice | correct | correct |
| 1 | dynamic | practice | correct | correct |
| 1 | laptops | practice | correct | correct |
| 1 | quotes-js | practice | correct | correct |
| 1 | quotes-search | practice | correct | correct |
| 1 | saucedemo | practice | correct | correct |
| 1 | shop-search | practice | correct | correct |
| 1 | tables | practice | correct | correct |
| 1 | etsy | protected | correct | correct |
| 1 | goodreads | protected | correct | correct |
| 1 | homedepot | protected | correct | correct |
| 1 | imdb ⚠ | protected | correct | blocked (Other) |
| 1 | npm | protected | blocked (Cloudflare) | blocked (Cloudflare) |
| 1 | reddit | protected | blocked (Other) | blocked (Other) |
| 1 | stackoverflow ⚠ | protected | correct | blocked (Cloudflare) |
| 1 | walmart | protected | blocked (PerimeterX or HUMAN) | blocked (PerimeterX or HUMAN) |
| 1 | arxiv | reference | correct | correct |
| 1 | crates | reference | correct | correct |
| 1 | gutenberg | reference | correct | correct |
| 1 | hackernews | reference | correct | correct |
| 1 | pypi | reference | correct | correct |
| 1 | rfc | reference | correct | correct |
| 1 | wikipedia | reference | correct | correct |
| 1 | worldbank | reference | blocked (Cloudflare) | blocked (Cloudflare) |
| 2 | canvas | local | correct | correct |
| 2 | checkout | local | correct | correct |
| 2 | combobox | local | correct | correct |
| 2 | dialog | local | correct | correct |
| 2 | download | local | correct | correct |
| 2 | form | local | correct | correct |
| 2 | iframe | local | wrong | wrong |
| 2 | menu | local | correct | correct |
| 2 | scroll | local | correct | correct |
| 2 | table | local | correct | correct |
| 2 | tabs | local | correct | correct |
| 2 | upload | local | correct | correct |
| 2 | books | practice | correct | correct |
| 2 | dynamic | practice | correct | correct |
| 2 | laptops | practice | correct | correct |
| 2 | quotes-js | practice | correct | correct |
| 2 | quotes-search | practice | correct | correct |
| 2 | saucedemo | practice | correct | correct |
| 2 | shop-search | practice | correct | correct |
| 2 | tables | practice | correct | correct |
| 2 | etsy | protected | correct | correct |
| 2 | goodreads | protected | correct | correct |
| 2 | homedepot | protected | correct | correct |
| 2 | imdb ⚠ | protected | correct | blocked (Other) |
| 2 | npm | protected | blocked (Cloudflare) | blocked (Cloudflare) |
| 2 | reddit | protected | blocked (Other) | blocked (Other) |
| 2 | stackoverflow | protected | blocked (Cloudflare) | blocked (Cloudflare) |
| 2 | walmart | protected | blocked (PerimeterX or HUMAN) | blocked (PerimeterX or HUMAN) |
| 2 | arxiv | reference | correct | correct |
| 2 | crates | reference | correct | correct |
| 2 | gutenberg | reference | correct | correct |
| 2 | hackernews | reference | correct | correct |
| 2 | pypi ⚠ | reference | blocked (Other) | correct |
| 2 | rfc | reference | correct | correct |
| 2 | wikipedia | reference | correct | correct |
| 2 | worldbank | reference | blocked (Cloudflare) | blocked (Cloudflare) |
| 3 | canvas | local | correct | correct |
| 3 | checkout | local | correct | correct |
| 3 | combobox | local | correct | correct |
| 3 | dialog | local | correct | correct |
| 3 | download | local | correct | correct |
| 3 | form | local | correct | correct |
| 3 | iframe ⚠ | local | correct | wrong |
| 3 | menu | local | correct | correct |
| 3 | scroll | local | correct | correct |
| 3 | table | local | correct | correct |
| 3 | tabs | local | correct | correct |
| 3 | upload | local | correct | correct |
| 3 | books | practice | correct | correct |
| 3 | dynamic | practice | correct | correct |
| 3 | laptops | practice | correct | correct |
| 3 | quotes-js | practice | correct | correct |
| 3 | quotes-search | practice | correct | correct |
| 3 | saucedemo | practice | correct | correct |
| 3 | shop-search | practice | correct | correct |
| 3 | tables | practice | correct | correct |
| 3 | etsy | protected | correct | correct |
| 3 | goodreads | protected | correct | correct |
| 3 | homedepot | protected | correct | correct |
| 3 | imdb ⚠ | protected | correct | blocked (Other) |
| 3 | npm | protected | blocked (Cloudflare) | blocked (Cloudflare) |
| 3 | reddit | protected | blocked (Other) | blocked (Other) |
| 3 | stackoverflow ⚠ | protected | blocked (Cloudflare) | correct (Cloudflare) |
| 3 | walmart | protected | blocked (PerimeterX or HUMAN) | blocked (PerimeterX or HUMAN) |
| 3 | arxiv | reference | correct | correct |
| 3 | crates | reference | correct | correct |
| 3 | gutenberg | reference | correct | correct |
| 3 | hackernews | reference | correct | correct |
| 3 | pypi ⚠ | reference | correct | blocked (Other) |
| 3 | rfc | reference | correct | correct |
| 3 | wikipedia | reference | correct | correct |
| 3 | worldbank | reference | blocked (Cloudflare) | blocked (Cloudflare) |

Runs whose browser was not confirmed sandboxed: 0.
This phase cost $1.9248. The ledger holds $1.9988 spent and $0.0000 still reserved, of $9.50.
Tokens: 1770 input, 376822 cache write, 2949766 cache read, 68421 output.
