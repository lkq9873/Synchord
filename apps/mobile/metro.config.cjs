const path = require("node:path");
const { getDefaultConfig } = require("expo/metro-config");

const config = getDefaultConfig(__dirname);
config.watchFolders = [path.resolve(__dirname, "../..")];
// The PWA and native app intentionally use their own compatible React versions.
config.resolver.nodeModulesPaths = [path.join(__dirname, "node_modules")];
// Allow Expo's versioned nested dependencies, while pinning native singletons.
config.resolver.resolveRequest = (context, name, platform) => {
  if (["react", "react-native"].some((module) => name === module || name.startsWith(`${module}/`))) {
    return context.resolveRequest(context, path.join(__dirname, "node_modules", name), platform);
  }
  return context.resolveRequest(context, name, platform);
};
module.exports = config;
