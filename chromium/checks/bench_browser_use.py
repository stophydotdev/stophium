"""browser-use for bench_agents.py: its own Agent and prompts on a local headless Chromium, with the
judge call off. Run bench_agents.py with the Python of a venv that has browser-use."""

import asyncio
import time

from pydantic_core import to_jsonable_python


def time_requests(model):
    """Keeps the seconds of each request the pydantic-ai model makes; returns the list."""
    seconds = []

    class Timed(type(model)):
        async def request(self, *args, **kwargs):
            started = time.monotonic()
            try:
                return await super().request(*args, **kwargs)
            finally:
                seconds.append(time.monotonic() - started)

    model.__class__ = Timed
    return seconds


def plain(value):
    """JSON of a message with every embedded file, such as a screenshot, cut to its size."""
    if isinstance(value, dict):
        return {key: f"<{len(item)} characters of data>" if key == "data" and isinstance(item, str)
                and len(item) > 1000 else plain(item) for key, item in value.items()}
    if isinstance(value, list):
        return [plain(item) for item in value]
    return value


async def drive(task, model, max_steps, chrome):
    from browser_use import Agent, Browser
    from browser_use.llm import ChatAnthropic

    chat = ChatAnthropic(model)
    model_object = chat.pydantic_model()
    seconds = time_requests(model_object)
    chat.pydantic_model = lambda: model_object
    browser = Browser("chromium", headless=True, executable_path=chrome, keep_alive=True)
    started = time.monotonic()
    await browser.start()
    startup = time.monotonic() - started
    result = await Agent(task, llm=chat, browser=browser, judge=False).run(max_steps=max_steps)
    started = time.monotonic()
    await browser.stop()
    return result, seconds, startup, time.monotonic() - started


def run(task, model, max_steps, chrome):
    """What a run of browser-use gives bench_agents.py: the answer, the usage in its terms, the model
    requests and actions made, the seconds of each part and the whole transcript."""
    result, seconds, startup, close = asyncio.run(drive(task, model, max_steps, chrome))
    usage = dict(result.usage)
    cached = usage.get("cache_read", 0) + usage.get("cache_write", 0)
    messages = to_jsonable_python(result.messages, bytes_mode="base64")
    actions = sum(part.get("part_kind") == "tool-call" for message in messages
                  for part in message.get("parts", []) if message.get("kind") == "response")
    return {
        "answer": result.final_result() or "",
        "usage": {
            "input": max(usage.get("input", 0) - cached, 0),
            "cache_write": usage.get("cache_write", 0),
            "cache_read": usage.get("cache_read", 0),
            "output": usage.get("output", 0),
        },
        "turns": usage.get("requests", 0),
        "actions": actions,
        "model_seconds": sum(seconds),
        "startup_seconds": startup,
        "close_seconds": close,
        "transcript": plain(messages),
    }
