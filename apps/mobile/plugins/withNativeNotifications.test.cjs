const { strict: assert } = require("node:assert"), { test } = require("node:test");
const fs = require("node:fs"), os = require("node:os"), path = require("node:path");
const { publicFirebaseConfig, disableAutomaticRegistration, withoutGoogleServices, installControl, controlDependency } = require("./withNativeNotifications.cjs");
const configure = require("../app.config.cjs");
const app = require("../app.json").expo;
const fixture = () => ({ project_info: { project_id: "synchord-fixture", project_number: "123456789000" }, client: [{
  client_info: { mobilesdk_app_id: "1:123456789000:android:abcdef123", android_client_info: { package_name: "app.synchord.mobile" } },
  api_key: [{ current_key: "AIza" + "a".repeat(35) }],
}] });
test("requires Android public client configuration and the exact application package", () => {
  assert.equal(publicFirebaseConfig(fixture(), app.android.package), "synchord-fixture");
  for (const raw of [{ type: "service_account", private_key: "fixture" }, { ...fixture(), private_key: "fixture" },
    { ...fixture(), project_info: { project_id: "../../secrets", project_number: "123456789000" } },
    { ...fixture(), client: [] }, { ...fixture(), client: [...fixture().client, ...fixture().client] }]) assert.throws(() => publicFirebaseConfig(raw, app.android.package));
  assert.throws(() => publicFirebaseConfig(fixture(), "app.other.mobile"));
});
test("builds unconfigured without discovery and configured only from an explicitly selected fixture file", () => {
  const previous = process.env.SYNCHORD_ANDROID_GOOGLE_SERVICES_FILE, root = fs.mkdtempSync(path.join(os.tmpdir(), "synchord-push-fixture-"));
  try {
    delete process.env.SYNCHORD_ANDROID_GOOGLE_SERVICES_FILE;
    const empty = configure({ config: app }); assert.equal(empty.extra.synchordFirebase, null); assert.equal(empty.android.googleServicesFile, undefined);
    const file = path.join(root, "android-client-fixture.json"); fs.writeFileSync(file, JSON.stringify(fixture())); process.env.SYNCHORD_ANDROID_GOOGLE_SERVICES_FILE = file;
    const configured = configure({ config: app }); assert.equal(configured.android.googleServicesFile, file); assert.deepEqual(configured.extra.synchordFirebase, { projectId: "synchord-fixture" });
    fs.writeFileSync(file, JSON.stringify({ type: "service_account", private_key: "fixture-only" })); assert.throws(() => configure({ config: app }), /Android/);
    fs.writeFileSync(file, "x".repeat(65537)); assert.throws(() => configure({ config: app }), /valid Android/);
  } finally { if (previous === undefined) delete process.env.SYNCHORD_ANDROID_GOOGLE_SERVICES_FILE; else process.env.SYNCHORD_ANDROID_GOOGLE_SERVICES_FILE = previous; fs.rmSync(root, { recursive: true, force: true }); }
});
test("keeps Firebase and analytics auto-init disabled before user consent, idempotently", () => {
  const manifest = { manifest: { application: [{ "meta-data": [{ $: { "android:name": "unrelated", "android:value": "true" } },
    { $: { "android:name": "firebase_messaging_auto_init_enabled", "android:value": "true" } }] }] } };
  disableAutomaticRegistration(manifest); disableAutomaticRegistration(manifest);
  const rows = manifest.manifest.application[0]["meta-data"];
  assert.equal(rows.length, 4); assert.equal(rows[0].$["android:value"], "true");
  assert.equal(rows.filter((r) => r.$["android:value"] === "false").length, 3);
});
test("an unconfigured rebuild removes only the former Google plugin hooks", () => {
  const raw = "dependencies {\n classpath 'com.google.gms:google-services:4.4.4'\n classpath 'keep:dependency:1'\n}\napply plugin: 'com.google.gms.google-services'\napply plugin: 'com.android.application'\n";
  const clean = withoutGoogleServices(raw); assert(!clean.includes("com.google.gms")); assert(clean.includes("keep:dependency:1")); assert(clean.includes("com.android.application"));
  assert.equal(withoutGoogleServices(clean), clean);
});
test("binds explicit Firebase consent to the actual Android package and the SDK dependency", () => {
  const main = "PackageList(this).packages.apply {\n}\n", installed = installControl(main);
  assert(installed.includes("add(SynchordNotificationControlPackage())")); assert.equal(installControl(installed), installed); assert.throws(() => installControl("new application"));
  const source = controlDependency("dependencies {}\n"), sdk = fs.readFileSync(require.resolve("expo-notifications/package.json").replace("package.json", "android/build.gradle"), "utf8");
  assert(source.includes("firebase-messaging:25.0.1")); assert(sdk.includes("firebase-messaging:25.0.1")); assert.equal(controlDependency(source), source);
});
