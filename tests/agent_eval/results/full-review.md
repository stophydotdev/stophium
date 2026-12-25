# Agent test: review of the full run

Stophium let the agent finish about as many tasks as Chrome: 93 of 108 runs against 90 after one grader correction
(91 against 88 as graded). The sample cannot show that either browser is better. The 36 tasks ran in 3 rounds on
both browsers at commit f330919, with no harness change. `pilot.md` and `full.md` are the generated summaries.

| | Stophium | Chrome |
|-|-|-|
| Finished, as graded | 91 of 108 | 88 of 108 |
| Finished, corrected | 93 of 108 | 90 of 108 |
| Local | 36 of 36 (34 as graded) | 36 of 36 (34 as graded) |
| Practice | 24 of 24 | 24 of 24 |
| Reference | 20 of 24 | 20 of 24 |
| Protected | 13 of 24 | 10 of 24 |
| Ended at a block or check page | 15 | 18 |
| Median steps, seconds, cost | 3, 7.3, $0.0079 | 3, 7.2, $0.0087 |

**Correction.** The iframe grader wants the code in printed text and ignores screenshots. In two runs of each
browser the agent read the code from a screenshot. The practice site had received the right voucher and the code
is random, so the answers were right. Counting them changes both browsers by the same two runs.

**Uncertainty.** Corrected, 5 pairs were finished only by Stophium and 2 only by Chrome (exact paired p = 0.45,
which treats rounds as independent although they repeat the same tasks). Drawing whole tasks, the 95% interval of
the difference is 0 to +8 points. All of the net difference is one site, IMDb. Without it both finished 90 of 105.

| Disagreement | Finished by | Cause |
|-|-|-|
| imdb, rounds 1 to 3 | Stophium | Site and browser: IMDb answered Chrome with 403. Three free runs without a model gave the same split. Headless Chrome names itself `HeadlessChrome` and Stophium does not, which is the likely but unproven reason |
| stackoverflow, round 1 | Stophium | Site and model: a check page came first and the agent stopped before it cleared |
| stackoverflow, round 3 | Chrome | The same, the other way round. A script that waits got through in 3 of 3 tries on both browsers |
| pypi, round 2 | Chrome | Site: it shows a captcha now and then, to either browser |
| pypi, round 3 | Stophium | The same, the other way round |
| iframe, rounds 1 and 3 | one each | Harness: the grader correction above |

We found no failure caused by Stophium itself. npm, worldbank, reddit and walmart blocked both browsers in every
round. On npm and worldbank one Cloudflare check host never connected from this container, for either browser, which
may be part of why.

**Money.** The pilot cost $0.0740 and the full run $1.9248, $1.9988 of the $9.50 limit in total. Prices recomputed
from the token counts of all 692 requests give the same sum. No run was excluded, cut off or repeated.

**Limits.** The container's proxy re-signs HTTPS, so sites saw its connection and not the browser's: blocking
results are weak evidence. The runs used one IP address on one day, x64, no GPU, headless mode and one model.
Most tasks take 2 to 5 steps, so this says little about long tasks.
