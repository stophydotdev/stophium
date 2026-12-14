import json
import tempfile
import unittest
from pathlib import Path

from compare import coverage, summarize, targets


class Comparison(unittest.TestCase):
    def test_outliers_and_short_runs(self):
        runs = [dict(version="159", passed=10, cycles=10, contexts=2, pssKiB=204800, afterCloseKiB=153600,
                     launchMs=ms, perSecond=4, p50Ms=300, p95Ms=800) for ms in (120, 100, 3000)]
        result = summarize(runs)
        self.assertEqual(result["launchMs"], 120)
        self.assertEqual(result["loadedMiBPerContext"], 100)
        self.assertEqual(result["afterCloseMiB"], 150)
        self.assertEqual(result["attempts"], 30)
        baseline = dict(launchMs=240, loadedMiBPerContext=150, perSecond=2, p50Ms=301, p95Ms=650)
        self.assertEqual(targets(result, baseline), {
            "fasterLaunch": True, "lessMemory": True, "higherThroughput": True,
            "lowerP50": True, "lowerP95": False,
            "startup2x": True, "memory30pctLess": True, "throughput2x": True,
        })
        self.assertIsNone(result["observed99.9pct"])
        for passed, expected in [(998, False), (999, True)]:
            summary = summarize([dict(runs[0], passed=passed, cycles=1000)])
            self.assertEqual(summary["observed99.9pct"], expected)

    def test_twinr_major_does_not_imply_a_matching_build(self):
        with tempfile.TemporaryDirectory() as root:
            twinr = Path(root)
            path = twinr / "profiles/chrome/159.json"
            path.parent.mkdir(parents=True)
            path.write_text(json.dumps(dict(browser="chrome", version="159.0.0.0",
                                            build="Google Chrome for Testing 159.0.8154.59")))
            self.assertEqual(coverage(twinr, "stophium", "159.0.8154.58"), "major-only")
            self.assertEqual(coverage(twinr, "playwright", "159.0.8154.59"), "exact")
            self.assertEqual(coverage(twinr, "camoufox", "159.0"), "missing")
