const { withAndroidManifest, withMainApplication, withAppBuildGradle } = require("expo/config-plugins");

const MARKER = "// Synchord: never redirect a paired desktop request.";
const NETWORK_POLICY = `${MARKER}
    com.facebook.react.modules.network.OkHttpClientProvider.setOkHttpClientFactory {
      com.facebook.react.modules.network.OkHttpClientProvider.createClientBuilder()
        .followRedirects(false)
        .followSslRedirects(false)
        .connectTimeout(15, java.util.concurrent.TimeUnit.SECONDS)
        .readTimeout(30, java.util.concurrent.TimeUnit.SECONDS)
        .build()
    }`;

function installNetworkPolicy(source) {
  if (source.includes(MARKER)) return source;
  const insertion = "super.onCreate()";
  if (!source.includes(insertion)) throw new Error("Android application startup changed; review the paired-network policy.");
  return source.replace(insertion, `${insertion}\n    ${NETWORK_POLICY}`);
}

const SHARED_MARKER = "// Synchord: shared sources must invalidate the native bundle cache.";
function trackSharedSources(source) {
  if (source.includes(SHARED_MARKER)) return source;
  if (!source.includes("def projectRoot =")) throw new Error("Android bundle root changed; review shared-source tracking.");
  return `${source}\n${SHARED_MARKER}
tasks.withType(com.facebook.react.tasks.BundleHermesCTask).configureEach {
  inputs.files(
    fileTree(new File(projectRoot, "../../packages/phone-client")) { include "**/*.ts" },
    fileTree(new File(projectRoot, "../desktop/src")) { include "**/*.ts", "**/*.tsx" }
  ).withPropertyName("synchordSharedSources").withPathSensitivity(org.gradle.api.tasks.PathSensitivity.RELATIVE)
}
`;
}

module.exports = (config) => {
  config = withAndroidManifest(config, (mod) => {
    const application = mod.modResults.manifest.application?.[0];
    if (!application?.$) throw new Error("The Android application manifest is missing.");
    application.$["android:usesCleartextTraffic"] = "false";
    return mod;
  });
  config = withAppBuildGradle(config, (mod) => {
    if (mod.modResults.language !== "groovy") throw new Error("Android build configuration changed; review shared-source tracking.");
    mod.modResults.contents = trackSharedSources(mod.modResults.contents);
    return mod;
  });
  return withMainApplication(config, (mod) => {
    if (mod.modResults.language !== "kt") throw new Error("Synchord's Android network policy requires the Kotlin application template.");
    mod.modResults.contents = installNetworkPolicy(mod.modResults.contents);
    return mod;
  });
};
module.exports.installNetworkPolicy = installNetworkPolicy;
module.exports.trackSharedSources = trackSharedSources;
