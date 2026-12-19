"""browser-use for bench_agents.py: its own Agent and prompts on a local headless Chromium, with the
judge call off. Run bench_agents.py with the Python of a venv that has browser-use."""

import asyncio
import os


def run(task, model, max_steps):
    """The final answer, the usage in bench_agents.py's terms, and the model requests made."""
    from browser_use import Agent, Browser
    from browser_use.llm import ChatAnthropic

    browser = Browser("chromium", headless=True, executable_path=os.environ.get("STOPHIUM_CHROME"))
    agent = Agent(task, llm=ChatAnthropic(model), browser=browser, judge=False)
    result = asyncio.run(agent.run(max_steps=max_steps))
    usage = dict(result.usage)
    cached = usage.get("cache_read", 0) + usage.get("cache_write", 0)
    fresh = usage.get("input", 0)
    fresh = fresh - cached if fresh >= cached else fresh
    tokens = {
        "input": fresh,
        "cache_write": usage.get("cache_write", 0),
        "cache_read": usage.get("cache_read", 0),
        "output": usage.get("output", 0),
    }
    return result.final_result() or "", tokens, usage.get("requests", 0)
