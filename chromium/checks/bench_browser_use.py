"""browser-use in its default setup, for bench_agents.py: its own Agent, browser and prompts,
only the model chosen. Run bench_agents.py with the Python of a venv that has browser-use."""

import asyncio


def run(task, model, max_steps):
    """The final answer, the usage in bench_agents.py's terms, and the model requests made."""
    from browser_use import Agent
    from browser_use.llm import ChatAnthropic

    agent = Agent(task, llm=ChatAnthropic(model))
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
