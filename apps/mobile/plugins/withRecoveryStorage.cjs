const { withDangerousMod } = require("expo/config-plugins");
const fs = require("node:fs/promises"), path = require("node:path");

// Application resource overrides keep SecureStore's exclusions and add the
// encrypted draft plus Expo's persisted activity-result registry inputs.
const excludes = `    <exclude domain="sharedpref" path="SecureStore" />
    <exclude domain="sharedpref" path="SecureStore.xml" />
    <exclude domain="sharedpref" path="expo.modules.kotlin.PersistentDataManager" />
    <exclude domain="sharedpref" path="expo.modules.kotlin.PersistentDataManager.xml" />
    <exclude domain="file" path="SynchordRecovery/" />
    <exclude domain="file" path="SynchordDrafts/" />
    <exclude domain="file" path="SynchordShares/" />
    <exclude domain="file" path="SynchordNotifications/" />`;
module.exports = (config) => withDangerousMod(config, ["android", async (mod) => {
  const root = path.join(mod.modRequest.platformProjectRoot, "app/src/main/res/xml");
  await fs.mkdir(root, { recursive: true });
  await fs.writeFile(path.join(root, "secure_store_backup_rules.xml"), `<?xml version="1.0" encoding="utf-8"?>\n<full-backup-content>\n${excludes}\n</full-backup-content>\n`);
  await fs.writeFile(path.join(root, "secure_store_data_extraction_rules.xml"), `<?xml version="1.0" encoding="utf-8"?>\n<data-extraction-rules>\n  <cloud-backup>\n${excludes}\n  </cloud-backup>\n  <device-transfer>\n${excludes}\n  </device-transfer>\n</data-extraction-rules>\n`);
  return mod;
}]);
