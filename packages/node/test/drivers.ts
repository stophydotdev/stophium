import { firefox } from "camoufox-driver";
import { chromium as patchright } from "patchright-core";
import { chromium as playwright } from "playwright-core";

import { launch } from "../src/index.ts";

type Started = ReturnType<typeof launch | typeof firefox.launch | typeof patchright.launch>;

export function start(driver: string, executablePath: string): Started {
  switch (driver) {
    case "stophium": return launch({ chrome: executablePath });
    case "playwright": return playwright.launch({ executablePath });
    case "patchright": return patchright.launch({ executablePath });
    case "camoufox": return firefox.launch({ executablePath });
    default: throw new Error(`unknown driver: ${driver}`);
  }
}
