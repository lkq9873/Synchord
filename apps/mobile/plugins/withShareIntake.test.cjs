const { strict: assert } = require("node:assert"), { test } = require("node:test");
const fs = require("node:fs"), path = require("node:path");
const { installShareIntake } = require("./withShareIntake.cjs");
test("binds saved-share acknowledgement to the installed SDK's singleton, rejecting a changed SDK contract", () => {
  const root = path.dirname(require.resolve("expo-sharing/package.json"));
  const sdk = JSON.parse(fs.readFileSync(path.join(root, "package.json"), "utf8"));
  assert.equal(sdk.version, "57.0.22");
  const singleton = fs.readFileSync(path.join(root, "android/src/main/java/expo/modules/sharing/SharingSingleton.kt"), "utf8");
  assert.match(singleton, /object SharingSingleton/); assert.match(singleton, /var intent: Intent\? = null/);
});
test("registers the generated Android share bridge once and refuses an unknown startup template", () => {
  const installed = installShareIntake("PackageList(this).packages.apply {\n}\n");
  assert(installed.includes("add(SynchordShareIntakePackage())")); assert.equal(installShareIntake(installed), installed);
  assert.throws(() => installShareIntake("changed startup"));
});
