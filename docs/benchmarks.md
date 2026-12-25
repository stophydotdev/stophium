# Benchmarks

71 news articles from 8 sites, one browser, one context, 4 cores, no GPU, median of
2 runs in December 2026.

| | Correct articles per minute | CPU per article | Peak memory |
|---|---|---|---|
| **Stophium**, 10 tabs | **219** (215 to 222) | **1.08 s** | **1,052 MB** |
| Chromium, 4 tabs (its best) | 74 (73 to 75) | 3.18 s | 1,594 MB |
| Chromium, 10 tabs | 59 (58 to 59) | 4.08 s | 2,362 MB |

An article counts when it has 90% of the text Chromium shows after a full load. Each
browser was driven directly over CDP, without a library.

**Why it is faster:** mostly the ads and trackers it does not load. On pages without
them, expect a smaller gap.

**Not measured:** ARM, a visible window, and a machine with a GPU.
