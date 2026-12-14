import assert from "node:assert/strict";
import { test } from "node:test";

import { compareDevice } from "./device.ts";

test("device comparison checks supplied fields, including zero, and reports only names", () => {
  const actual = { navigator: { maxTouchPoints: 1, hardwareConcurrency: 8 }, screen: { width: 1280 } };
  const expected = { id: "fixture", navigator: { maxTouchPoints: 0 }, screen: { width: 1280 } };
  assert.deepEqual(compareDevice(expected, actual), ["navigator.maxTouchPoints"]);
  assert.throws(() => compareDevice({ id: "empty" }, actual), /no supported/);
});
