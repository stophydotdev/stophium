import json
import unittest

from live import read, summarize


class LiveComparison(unittest.TestCase):
    def test_native_and_routed_filtering_are_separate_experiments(self):
        def run(native):
            rows = []
            for name in ("stophium", "patchright"):
                rows.append({"name": name, "version": "159", "text": True, "native-text": native,
                             "width": 1, "sites": 1})
                rows.append({"name": name, "url": "local", "ms": 10, "digest": "a",
                             "batch": 0, "batchMs": 10})
            return read(map(json.dumps, rows))
        self.assertTrue(summarize([run(True)])["nativeText"])
        with self.assertRaisesRegex(ValueError, "same versions, mode and URLs"):
            summarize([run(True), run(False)])

    def test_a_repeated_pass_does_not_count_as_reversing_order(self):
        meta = {name: ("1", False, 1, 1, False) for name in ("stophium", "patchright")}
        sample = {"ms": 10, "digest": "a", "batch": 0, "batchMs": 10}
        pair = {"stophium": sample, "patchright": sample}
        run = (meta, {"url": pair})
        with self.assertRaisesRegex(ValueError, "unbalanced order"):
            summarize([run, run])
        reversed_run = (meta, {"url": dict(reversed(pair.items()))})
        self.assertEqual(summarize([run, reversed_run])["pairs"], 2)

    def test_site_wins_average_both_orders_and_exclude_incomplete_sites(self):
        meta = {name: ("1", False, 1, 2, False) for name in ("stophium", "patchright")}
        def sample(ms):
            return {"ms": ms, "digest": "a", "batch": 0, "batchMs": ms}
        first = {"stophium": sample(10), "patchright": sample(50)}
        second = {"patchright": sample(20), "stophium": sample(30)}
        failed = {"patchright": sample(20), "stophium": dict(sample(1), error="http")}
        report = summarize([(meta, {"a": first, "b": first}), (meta, {"a": second, "b": failed})])
        self.assertEqual(report["pairs"], 3)
        self.assertEqual(report["completeSites"], 1)
        self.assertEqual(report["medianSiteSavingMs"], 15)
        self.assertEqual(report["stophium"]["wins"], 2)
        self.assertEqual(report["stophium"]["siteWins"], 1)
        self.assertEqual(report["patchright"]["siteWins"], 0)

    def test_errors_and_skips_do_not_win_on_latency(self):
        meta = {"stophium": ("1", False, 3, 4, False), "patchright": ("2", False, 3, 4, False)}
        fast = {"batch": 0, "batchMs": 600, "ms": 100, "digest": "a"}
        slow = {"batch": 0, "batchMs": 600, "ms": 600, "digest": "b"}
        limit = {"batch": 1, "batchMs": 1, "ms": 1, "error": "http", "status": 429}
        run = {
            "one": {"stophium": fast, "patchright": slow},
            "two": {"stophium": slow, "patchright": slow},
            "three": {"stophium": slow, "patchright": limit},
            "four": {"stophium": limit},
        }
        report = summarize([(meta, run)])
        self.assertEqual(report["pairs"], 2)
        self.assertEqual(report["completeSites"], 2)
        self.assertEqual(report["medianSiteSavingMs"], 250)
        self.assertEqual(report["stophium"]["siteWins"], 1)
        self.assertEqual(report["patchright"]["siteWins"], 0)
        self.assertEqual(report["stophium"]["elapsedSeconds"], 0.601)
        self.assertEqual(report["identicalText"], 1)
        self.assertEqual(report["stophium"]["medianMs"], 350)
        self.assertEqual(report["stophium"]["wins"], 1)
        self.assertEqual(report["patchright"]["wins"], 0)
        self.assertEqual(report["patchright"]["attempts"], 3)
        self.assertEqual(report["patchright"]["passed"], 2)
        with self.assertRaises(ValueError):
            summarize([(meta, run), (meta, {"one": run["one"]})])
