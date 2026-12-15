import unittest

from latency import summarize


def run():
    yield {"kind": "start", "sites": 4, "rounds": 2}
    for url in ("complete", "different", "blocked", "failed"):
        for index, order in enumerate((("stophium", "patchright"), ("patchright", "stophium"))):
            for name in order:
                row = dict(kind="result", round=index, url=url, name=name, digest="same", status=200,
                           chars=250, ms=10 if name == "stophium" else 15)
                if index == 1 and name == "patchright":
                    if url == "different":
                        row.update(digest="changed")
                    if url == "blocked":
                        row.update(kind="skip", reason="redirect")
                    if url == "failed":
                        row.update(error="content", ms=1)
                yield row


class Latency(unittest.TestCase):
    def test_only_complete_matched_sites_contribute_to_each_round(self):
        report = summarize(run())
        self.assertEqual(report["completeSites"], 1)
        self.assertEqual(report["matchedPairs"], 5)
        self.assertEqual(report["stophium"]["siteWins"], 1)
        self.assertEqual(report["stophium"]["pairWins"], 2)
        self.assertEqual(report["patchright"]["roundsMs"], [[15, 15], [15, 15]])
        self.assertEqual(report["counts"]["patchright"]["skip/redirect"], 1)

    def test_incomplete_or_unbalanced_runs_cannot_claim_a_win(self):
        rows = list(run())
        with self.assertRaisesRegex(ValueError, "incomplete"):
            summarize(rows[:-1])
        with self.assertRaisesRegex(ValueError, "duplicate"):
            summarize(rows + [rows[-1]])
        rows[1], rows[2] = rows[2], rows[1]
        with self.assertRaisesRegex(ValueError, "unbalanced"):
            summarize(rows)
