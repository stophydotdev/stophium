"""Runs one task with browser-use, as `nobody` inside the jail. Reads its settings from stdin, prints one JSON line."""

import asyncio
import json
import os
import pathlib
import re
import sys
import time

os.environ["ANONYMIZED_TELEMETRY"] = "false"
from browser_use import Agent
from browser_use.agent import loop
from browser_use.browser import local
from browser_use.browser.browser import Browser
from pydantic_ai.messages import ModelRequest, ModelResponse, TextPart, ToolCallPart, ToolReturnPart
from pydantic_ai.models.anthropic import AnthropicModel
from pydantic_ai.providers.anthropic import AnthropicProvider

WORK = pathlib.Path.cwd()


def merged(options, arguments):
    """Chrome obeys only the last --enable-features, so ours is joined with any other."""
    prefix = "--enable-features="
    features = [name for item in [*options, *arguments] if item.startswith(prefix) for name in item[len(prefix) :].split(",")]
    rest = [item for item in [*options, *arguments] if not item.startswith(prefix)]
    return [*([prefix + ",".join(dict.fromkeys(features))] if features else []), *rest]


def model(settings):
    # This browser-use release predates the model. The Opus 5.5 profile keeps out options the model rejects, and an
    # unforced last turn keeps the tool list unchanged, which the model requires once it has returned thinking.
    loop.delivery_tool_choice = lambda *_: "auto"
    provider = AnthropicProvider(api_key="dummy-key-the-gate-adds-the-real-one", base_url=settings["gate"])
    profile = AnthropicProvider.model_profile("claude-opus-5-5")
    return AnthropicModel(
        settings["model"], provider=provider, profile=profile, settings={"max_tokens": settings["max_tokens"]}
    )


async def pages(browser):
    """What the open tabs show when the run is over: the last word on whether a site blocked the browser."""
    cdp, found = browser._cdp(), []
    look = (
        "JSON.stringify({url: location.href, title: document.title, text: (document.body?.innerText || '').slice(0, 3000), "
        "frames: [...document.querySelectorAll('iframe')].map((frame) => frame.src).join(' ').slice(0, 1000)})"
    )
    for target in (await asyncio.to_thread(cdp, "Target.getTargets"))["targetInfos"]:
        if target["type"] != "page":
            continue
        try:
            session = await asyncio.to_thread(cdp, "Target.attachToTarget", targetId=target["targetId"], flatten=True)
            shown = await asyncio.wait_for(
                asyncio.to_thread(cdp, "Runtime.evaluate", session_id=session["sessionId"], expression=look), 10
            )
            found.append(json.loads(shown["result"]["value"]))
        except Exception as error:
            found.append({"url": target["url"], "title": target["title"], "text": "", "error": str(error)[:200]})
    return found


def processes(browser):
    """Each browser process with the kernel's word on its system-call filter: 2 means the sandbox is on."""
    found = []
    for folder in pathlib.Path("/proc").glob("[0-9]*"):
        try:
            line = (folder / "cmdline").read_bytes().replace(b"\0", b" ").decode()
            filtered = re.search(r"^Seccomp:\s*(\d)", (folder / "status").read_text(), re.M)[1]
        except OSError:
            continue
        if line.startswith(browser + " "):
            kind = re.search(r"--type=(\S+)", line)
            part = re.search(r"--utility-sub-type=(\S+)", line)
            found.append({"kind": part[1] if part else kind[1] if kind else "browser", "seccomp": int(filtered),
                          "no_sandbox": "--no-sandbox" in line, "command": "" if kind else line})  # fmt: skip
    return found


def transcript(messages):
    steps = []
    for message in messages:
        for part in message.parts:
            if isinstance(message, ModelResponse) and isinstance(part, TextPart):
                steps.append({"kind": "text", "text": part.content})
            elif isinstance(message, ModelResponse) and isinstance(part, ToolCallPart):
                steps.append({"kind": "call", "tool": part.tool_name, "text": part.args_as_json_str()})
            elif isinstance(message, ModelRequest) and isinstance(part, ToolReturnPart):
                content = part.content if isinstance(part.content, list) else [part.content]
                text = "\n".join(item if isinstance(item, str) else "[image]" for item in content)
                steps.append({"kind": "result", "tool": part.tool_name, "text": text})
    return steps


async def main():
    settings = json.load(sys.stdin)
    arguments = local.chrome_args
    local.chrome_args = lambda *args, **kwargs: merged(
        [f"--proxy-server={settings['proxy']}", *settings["options"]], arguments(*args, **kwargs)
    )
    browser = Browser("chromium", executable_path=settings["browser"], headless=True, keep_alive=True)
    output = {}
    try:
        agent = Agent(
            settings["task"], model(settings), browser=browser, mode=settings["mode"], reasoning=settings["reasoning"],
            workspace=WORK / "files", judge=False, web_search=False,
        )  # fmt: skip
        started = time.monotonic()
        result = await agent.run(max_steps=settings["steps"], timeout=settings["seconds"])
        output = {
            "status": result.status, "success": result.success, "text": result.text, "steps": result.steps,
            "seconds": round(time.monotonic() - started, 1), "usage": dict(result.usage), "error": result.error,
            "transcript": transcript(result.messages),
        }  # fmt: skip
        try:
            output["pages"] = await asyncio.wait_for(pages(browser), 30)
        except Exception as error:
            output["pages_error"] = str(error)[:300]
        output["processes"] = processes(settings["browser"])
    except Exception as error:
        output["error"] = f"{type(error).__name__}: {error}"[:1000]
    finally:
        try:
            await agent.close()
            await browser.stop()
        except Exception as error:
            output["stop_error"] = str(error)[:300]
    print("RESULT " + json.dumps(output), flush=True)


asyncio.run(main())
