const fs = require("node:fs"), path = require("node:path");
const { publicFirebaseConfig } = require("./plugins/withNativeNotifications.cjs");

// A personal, explicitly chosen Android client configuration. No credential
// discovery, service-account key, EAS enrollment or Expo push relay is used.
module.exports = ({ config }) => {
  const selected = process.env.SYNCHORD_ANDROID_GOOGLE_SERVICES_FILE;
  if (!selected) return { ...config, android: { ...config.android, googleServicesFile: undefined }, extra: { ...config.extra, synchordFirebase: null } };
  const filename = path.resolve(selected), stat = fs.lstatSync(filename);
  if (stat.isSymbolicLink() || !stat.isFile() || stat.size > 65536) throw new Error("Choose a valid Android Firebase client JSON file.");
  const projectId = publicFirebaseConfig(JSON.parse(fs.readFileSync(filename, "utf8")), config.android?.package);
  return { ...config, android: { ...config.android, googleServicesFile: filename }, extra: { ...config.extra, synchordFirebase: { projectId } } };
};
