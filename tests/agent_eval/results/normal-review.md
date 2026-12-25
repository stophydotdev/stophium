# Agent test: review of the ordinary sites

On ordinary sites without a bot wall, the agent finished every task on both browsers: 96 of 96 runs on Stophium and
96 of 96 on Chrome. The 32 read-only tasks ran in 3 rounds. Tasks and graders were fixed in commit 48c413c before
the first scored run and not changed. This set is separate from the first one; the two scores should not be added.

| | Stophium | Chrome |
|-|-|-|
| Finished | 96 of 96 | 96 of 96 |
| Documentation and software | 18 of 18 | 18 of 18 |
| Government and statistics | 18 of 18 | 18 of 18 |
| Science and education | 18 of 18 | 18 of 18 |
| Museums, books and culture | 15 of 15 | 15 of 15 |
| Shop, recipe, timetable, map | 12 of 12 | 12 of 12 |
| Italian, Japanese, German, French, Spanish | 15 of 15 | 15 of 15 |
| Median steps, seconds, cost | 3, 7.5, $0.0110 | 3, 7.7, $0.0117 |

**Uncertainty.** No pair disagreed. With 32 tasks that still allows a difference on up to about 9% of tasks like these
(95% bound). The tasks are fairly easy, so they show that ordinary sites work and not which browser is better at hard ones.

**Money.** This set cost $2.5445. The ledger holds $4.5433 of the $9.50 limit for all phases, and prices recomputed
from the token counts of all 1274 requests give the same sum. No run was excluded, cut off or repeated.

**Checks.** The page text the browser returned held the answer in every run except the CSV task, whose sum the agent
computed from the downloaded file. No answer rested on a screenshot alone, and no run fetched pages with Python.

## Sites dropped before the scored runs

58 candidates were loaded in both browsers without a model. Nine showed a bot check. None refused only Stophium.

| Site | Refused |
|-|-|
| budgetbytes.com, gbif.org, inaturalist.org, timeanddate.com | both (Cloudflare) |
| pubchem.ncbi.nlm.nih.gov | both (reCAPTCHA) |
| federalregister.gov | both (request-access page) |
| packages.debian.org, musicbrainz.org | both ran an automatic check, which let them in at least once |
| bulbapedia.bulbagarden.net | Chrome only, in its one load (Cloudflare) |

Four more sites refused a plain script and were never tried in the browsers: chefkoch.de, parkrun.org.uk, sbb.ch and
zeit.de. The other candidates were left out to keep the set near 30 tasks or because the trial address was wrong.
f-droid.org timed out once on Chrome and was kept.

## Open question: openlibrary.org

The site was kept and all its scored runs passed. In free loads through the harness its search page failed with a closed
connection in 5 of 11 loads on Stophium and 0 of 11 on Chrome. Loaded directly, it failed in 0 of 6 on Stophium and
1 of 6 on Chrome. The network log of that Chrome failure shows this container's proxy tunnel resetting during the TLS
handshake. The likely cause is the proxy, but the uneven split is not explained. It needs a check on a direct connection.

**Limits.** As in `full-review.md`: a proxy that re-signs HTTPS, one IP address, one day, x64, no GPU, headless, one model.
