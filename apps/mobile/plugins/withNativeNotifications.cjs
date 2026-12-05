const { withAndroidManifest, withAppBuildGradle, withProjectBuildGradle, withDangerousMod, withMainApplication } = require("expo/config-plugins");
const fs = require("node:fs/promises"), path = require("node:path");

function publicFirebaseConfig(raw, applicationId) {
  if (!raw || raw.type === "service_account" || raw.private_key || raw.client_email || applicationId !== "app.synchord.mobile"
    || !/^[a-z][a-z0-9-]{4,28}[a-z0-9]$/.test(raw.project_info?.project_id ?? "")
    || !/^[1-9][0-9]{5,20}$/.test(raw.project_info?.project_number ?? "") || !Array.isArray(raw.client)) {
    throw new Error("Use the Android google-services.json client configuration, never a service-account key.");
  }
  const clients = raw.client.filter((c) => c?.client_info?.android_client_info?.package_name === applicationId);
  if (clients.length !== 1 || !/^1:[0-9]+:android:[a-z0-9]+$/.test(clients[0]?.client_info?.mobilesdk_app_id ?? "")
    || !Array.isArray(clients[0].api_key) || !clients[0].api_key.some((k) => /^AIza[0-9A-Za-z_-]{35}$/.test(k?.current_key ?? ""))) {
    throw new Error("The Firebase client must match app.synchord.mobile.");
  }
  return raw.project_info.project_id;
}
function disableAutomaticRegistration(manifest) {
  const app = manifest.manifest.application?.[0];
  if (!app) throw new Error("The Android application manifest is missing.");
  const names = ["firebase_messaging_auto_init_enabled", "firebase_analytics_collection_enabled", "firebase_messaging_notification_delegation_enabled"];
  app["meta-data"] = (app["meta-data"] ?? []).filter((row) => !names.includes(row.$?.["android:name"]));
  app["meta-data"].push(...names.map((name) => ({ $: { "android:name": name, "android:value": "false" } })));
  return manifest;
}
function withoutGoogleServices(source) {
  return source.replace(/^\s*apply\s+plugin:\s*['"]com\.google\.gms\.google-services['"]\s*;?\s*$/gm, "")
    .replace(/^\s*classpath\s*\(?['"]com\.google\.gms:google-services:[^'"]+['"]\)?\s*;?\s*$/gm, "");
}
function installControl(source) {
  const marker = "// Synchord: explicit Firebase notification consent.";
  if (source.includes(marker)) return source;
  const start = "PackageList(this).packages.apply {";
  if (!source.includes(start)) throw new Error("Android package startup changed; review notification consent.");
  return source.replace(start, `${start}\n          ${marker}\n          add(SynchordNotificationControlPackage())`);
}
function controlDependency(source) {
  const marker = "// Synchord: Firebase auto-init control (same version as expo-notifications).";
  if (source.includes(marker)) return source;
  if (!/dependencies\s*\{/.test(source)) throw new Error("Android dependencies changed; review notification consent.");
  return source.replace(/dependencies\s*\{/, `dependencies {\n    ${marker}\n    implementation('com.google.firebase:firebase-messaging:25.0.1')`);
}
module.exports = (config) => {
  const configured = !!config.android?.googleServicesFile;
  for (const mod of [withAppBuildGradle, withProjectBuildGradle]) config = mod(config, (result) => {
    if (!configured) result.modResults.contents = withoutGoogleServices(result.modResults.contents);
    if (mod === withAppBuildGradle) result.modResults.contents = controlDependency(result.modResults.contents);
    return result;
  });
  config = withDangerousMod(config, ["android", async (mod) => {
    // Expo retains this generated file/plugin when an optional config is removed.
    if (!configured) await fs.rm(path.join(mod.modRequest.platformProjectRoot, "app/google-services.json"), { force: true });
    const root = path.join(mod.modRequest.platformProjectRoot, "app/src/main/java/app/synchord/mobile");
    await fs.mkdir(root, { recursive: true });
    await fs.writeFile(path.join(root, "SynchordNotificationControl.kt"), require("./notificationControl.cjs"));
    return mod;
  }]);
  config = withMainApplication(config, (mod) => {
    if (mod.modResults.language !== "kt") throw new Error("Notification consent requires the Kotlin application template.");
    mod.modResults.contents = installControl(mod.modResults.contents); return mod;
  });
  return withAndroidManifest(config, (mod) => { mod.modResults = disableAutomaticRegistration(mod.modResults); return mod; });
};
module.exports.publicFirebaseConfig = publicFirebaseConfig;
module.exports.disableAutomaticRegistration = disableAutomaticRegistration;
module.exports.withoutGoogleServices = withoutGoogleServices;
module.exports.installControl = installControl;
module.exports.controlDependency = controlDependency;
