const { withMainApplication, withDangerousMod } = require("expo/config-plugins");
const fs = require("node:fs/promises"), path = require("node:path");
function installShareIntake(source) {
  const marker = "// Synchord: acknowledge only the saved share Intent.";
  if (source.includes(marker)) return source;
  const start = "PackageList(this).packages.apply {";
  if (!source.includes(start)) throw new Error("Android package startup changed; review share intake.");
  return source.replace(start, `${start}\n          ${marker}\n          add(SynchordShareIntakePackage())`);
}
module.exports = (config) => {
  // Expo autolinking exposes installed SDK modules through its API dependency;
  // SDK 57 may use prebuilt AARs rather than an :expo-sharing Gradle project.
  config = withDangerousMod(config, ["android", async (mod) => {
    const root = path.join(mod.modRequest.platformProjectRoot, "app/src/main/java/app/synchord/mobile");
    await fs.mkdir(root, { recursive: true });
    await fs.writeFile(path.join(root, "SynchordShareIntake.kt"), require("./shareIntake.cjs"));
    await fs.writeFile(path.join(root, "SynchordShareReceipts.kt"), require("./shareReceipts.cjs"));
    return mod;
  }]);
  return withMainApplication(config, (mod) => {
    if (mod.modResults.language !== "kt") throw new Error("Share intake requires the Kotlin application template.");
    mod.modResults.contents = installShareIntake(mod.modResults.contents); return mod;
  });
};
module.exports.installShareIntake = installShareIntake;
