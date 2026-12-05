const { withAndroidStyles, withDangerousMod } = require("expo/config-plugins");
const fs = require("node:fs/promises"), path = require("node:path");

// The launch screen was Expo's template placeholder, a grey grid with
// circles nobody replaced. It is the Synchord mark on the app's own background, light and
// dark (withAppearance): before Android
// 12 as the window's background, from 12 on as the system splash's icon --
// the mark alone, so no circle is drawn around it.
const WINDOW = `<?xml version="1.0" encoding="utf-8"?>
<layer-list xmlns:android="http://schemas.android.com/apk/res/android">
  <item android:drawable="@color/splashscreen_background"/>
  <item><bitmap android:gravity="center" android:src="@drawable/splashscreen_mark"/></item>
</layer-list>
`;
const SPLASH_31 = `<?xml version="1.0" encoding="utf-8"?>
<resources>
  <style name="Theme.App.SplashScreen" parent="AppTheme">
    <item name="android:windowBackground">@drawable/splashscreen_window</item>
    <item name="android:windowSplashScreenBackground">@color/splashscreen_background</item>
    <item name="android:windowSplashScreenAnimatedIcon">@mipmap/ic_launcher_foreground</item>
  </style>
</resources>
`;

function launchStyle(styles) {
  const style = styles.resources.style?.find((item) => item.$.name === "Theme.App.SplashScreen");
  if (!style) throw new Error("The launch theme Theme.App.SplashScreen is missing from the Android template.");
  style.item = [...(style.item ?? []).filter((item) => item.$.name !== "android:windowBackground"),
    { $: { name: "android:windowBackground" }, _: "@drawable/splashscreen_window" }];
  return styles;
}

function withLaunchScreen(config) {
  config = withAndroidStyles(config, (mod) => { mod.modResults = launchStyle(mod.modResults); return mod; });
  return withDangerousMod(config, ["android", async (mod) => {
    const res = path.join(mod.modRequest.platformProjectRoot, "app/src/main/res");
    await fs.mkdir(path.join(res, "drawable-xxxhdpi"), { recursive: true });
    await fs.copyFile(path.join(mod.modRequest.projectRoot, "assets/splash-mark.png"), path.join(res, "drawable-xxxhdpi/splashscreen_mark.png"));
    await fs.mkdir(path.join(res, "drawable"), { recursive: true });
    await fs.writeFile(path.join(res, "drawable/splashscreen_window.xml"), WINDOW);
    await fs.mkdir(path.join(res, "values-v31"), { recursive: true });
    await fs.writeFile(path.join(res, "values-v31/styles.xml"), SPLASH_31);
    return mod;
  }]);
}

module.exports = withLaunchScreen;
module.exports.launchStyle = launchStyle;
module.exports.WINDOW = WINDOW;
module.exports.SPLASH_31 = SPLASH_31;
