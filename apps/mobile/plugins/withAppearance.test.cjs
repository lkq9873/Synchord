const { strict: assert } = require("node:assert"), { test } = require("node:test");
const { AndroidConfig } = require("expo/config-plugins");
const { SPLASH } = require("./withAppearance.cjs");
const theme = require("node:fs").readFileSync(require("node:path").join(__dirname, "../src/ui/theme.ts"), "utf8");

test("launches on the app's own light and dark background", () => {
  const light = AndroidConfig.Colors.assignColorValue({ resources: {} }, { name: "splashscreen_background", value: SPLASH.light });
  assert.equal(AndroidConfig.Colors.getColorsAsObject(light).splashscreen_background, "#F7F8FA");
  // The same greys the screens draw with, so nothing flashes between them.
  assert.match(theme, new RegExp(`bg: "${SPLASH.light}"`, "i"));
  assert.match(theme, new RegExp(`bg: "${SPLASH.dark}"`, "i"));
});
