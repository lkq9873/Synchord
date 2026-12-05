const { strict: assert } = require("node:assert"), { test } = require("node:test");
const fs = require("node:fs"), path = require("node:path");
const withLaunchScreen = require("./withLaunchScreen.cjs");
const { launchStyle, WINDOW, SPLASH_31 } = withLaunchScreen;

// The template's style, as Expo writes it: the placeholder as the window.
const template = () => ({ resources: { style: [
  { $: { name: "AppTheme", parent: "Theme.AppCompat.DayNight.NoActionBar" }, item: [] },
  { $: { name: "Theme.App.SplashScreen", parent: "AppTheme" }, item: [{ $: { name: "android:windowBackground" }, _: "@drawable/splashscreen_logo" }] },
] } });

test("launches on the Synchord mark and the app's background, not Expo's placeholder", () => {
  const style = launchStyle(template()).resources.style.find((item) => item.$.name === "Theme.App.SplashScreen");
  const backgrounds = style.item.filter((item) => item.$.name === "android:windowBackground");
  assert.deepEqual(backgrounds.map((item) => item._), ["@drawable/splashscreen_window"]);
  assert.match(WINDOW, /@color\/splashscreen_background/);
  assert.match(WINDOW, /@drawable\/splashscreen_mark/);
  assert.doesNotMatch(WINDOW + SPLASH_31, /splashscreen_logo/);
});

test("draws no circle on Android 12 and later: the mark alone, without an icon background", () => {
  assert.match(SPLASH_31, /windowSplashScreenAnimatedIcon">@mipmap\/ic_launcher_foreground</);
  assert.match(SPLASH_31, /windowSplashScreenBackground">@color\/splashscreen_background</);
  assert.doesNotMatch(SPLASH_31, /windowSplashScreenIconBackgroundColor/);
});

test("refuses a template without the launch theme rather than launching on the placeholder", () => {
  assert.throws(() => launchStyle({ resources: { style: [] } }), /Theme\.App\.SplashScreen/);
});

test("ships the mark it draws", () => {
  const mark = path.join(__dirname, "../assets/splash-mark.png");
  assert.ok(fs.statSync(mark).size > 0);
});
