import unittest

from bench_agents import without_session
from bench_report import report
from bench_tasks import TASKS
from bench_trace import problems


def page(url, transition):
    return {"url": url, "transition": transition}


class RouteTests(unittest.TestCase):
    def route(self, name):
        return next(task for task in TASKS if task[1] == name)[4]

    def test_clicking_through_passes(self):
        navs = [page("https://quotes.toscrape.com/", "typed"), page("https://quotes.toscrape.com/tag/love/", "link"),
                page("https://quotes.toscrape.com/author/Jane-Austen/", "link")]
        self.assertEqual(problems(self.route("quotes tag"), navs, {}), [])

    def test_loading_the_target_directly_fails(self):
        navs = [page("https://quotes.toscrape.com/", "typed"), page("https://quotes.toscrape.com/tag/love/", "typed"),
                page("https://quotes.toscrape.com/author/Jane-Austen/", "link")]
        self.assertEqual(problems(self.route("quotes tag"), navs, {}),
                         ["loaded https://quotes.toscrape.com/tag/love/ directly"])

    def test_skipping_a_step_fails(self):
        navs = [page("https://quotes.toscrape.com/", "typed"), page("https://quotes.toscrape.com/author/Jane-Austen/", "link")]
        self.assertEqual(problems(self.route("quotes tag"), navs, {}), ["never reached /tag/love/"])

    def test_a_probe_that_never_held_fails(self):
        navs = [page("https://quotes.toscrape.com/scroll", "typed")]
        probe = self.route("infinite scroll")["probes"][0]
        self.assertEqual(problems(self.route("infinite scroll"), navs, {probe: False}), [f"never saw {probe}"])


class HarnessTests(unittest.TestCase):
    def test_the_model_cannot_pick_another_session(self):
        self.assertEqual(without_session(["--session", "mine", "open", "x", "--session=y"]), ["open", "x"])

    def test_report_names_the_cause_of_a_failure(self):
        usage = {"input": 1, "cache_write": 2, "cache_read": 3, "output": 4}
        row = {"tool": "t", "task": "docs", "kind": "read", "passed": False, "cause": "shortcut", "route_problems": ["x"],
               "usage": usage, "cost": 0.1, "seconds": 2, "turns": 3, "actions": 4, "model_seconds": 1,
               "tool_seconds": 1, "startup_seconds": 0, "close_seconds": 0}
        path = "/tmp/bench-report-test.jsonl"
        with open(path, "w") as file:
            file.write(__import__("json").dumps(row) + "\n")
        self.assertIn("| t | docs | shortcut | x | 1 |", report(path))


if __name__ == "__main__":
    unittest.main()
