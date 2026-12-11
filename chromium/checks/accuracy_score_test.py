"""Scoring that never overstates: `python3 -m unittest accuracy_score_test` in this folder."""

import unittest

from accuracy_score import passed, report
from accuracy_tasks import LIVE, routes

STATS = {"steps": 3, "errors": 0, "wrong": 0, "tokens_in": 1000, "read_chars": 1000, "wall": 9, "cost": 0.1}


class Scoring(unittest.TestCase):
    def test_an_answer_must_be_the_answer_alone(self):
        shown = {"price": "$45.35"}
        self.assertTrue(passed("{price}", shown, [], "`$45.35`", False))
        self.assertFalse(passed("{price}", shown, [], "not $12.00 but $45.35", False))
        license = dict((name, check) for name, _, _, check in LIVE)["pypi-search"]
        self.assertTrue(passed(license, {}, [], "Apache Software License (Apache-2.0)", True))
        self.assertFalse(passed(license, {}, [], "It is MIT, never Apache", True))

    def test_every_scheduled_run_counts_and_infrastructure_failures_show(self):
        ran = {"harness": "cli", "task": "plan", "rep": 1, "live": False, "passed": True, **STATS}
        broke = {"harness": "cli", "task": "plan", "rep": 2, "live": False, "error": "setup"}
        schedule = [{"harness": "cli", "task": "plan", "rep": rep, "live": False} for rep in (1, 2, 3)]
        row = report([ran, broke], schedule).splitlines()[2].split(" | ")
        self.assertEqual(row[1:4], ["33% (1/3)", "0–100%", "2"])

    def test_a_task_serves_only_the_pages_it_reaches(self):
        self.assertEqual(routes("/nest.html"), {"nest.html", "nest-a.html", "nest-b.html", "lib.js"})


if __name__ == "__main__":
    unittest.main()
