const { AndroidConfig, withAndroidColors, withAndroidColorsNight } = require("expo/config-plugins");

// The launch screen takes the app's own background in light and dark mode
// (theme.ts), so a dark phone does not flash white before the first screen.
const SPLASH = { light: "#F7F8FA", dark: "#1D1E21" };
const assign = (resources, value) => AndroidConfig.Colors.assignColorValue(resources, { name: "splashscreen_background", value });

module.exports = function withAppearance(config) {
  config = withAndroidColors(config, (mod) => { mod.modResults = assign(mod.modResults, SPLASH.light); return mod; });
  return withAndroidColorsNight(config, (mod) => { mod.modResults = assign(mod.modResults, SPLASH.dark); return mod; });
};
module.exports.SPLASH = SPLASH;
