const { strict: assert } = require("node:assert");
const { test } = require("node:test");
const { installNetworkPolicy, trackSharedSources } = require("./withPinnedNetworking.cjs");

test("installs redirect refusal before React Native starts, once", () => {
  const source = "override fun onCreate() {\n    super.onCreate()\n    loadReactNative(this)\n  }";
  const applied = installNetworkPolicy(source);
  assert(applied.indexOf("followRedirects(false)") < applied.indexOf("loadReactNative(this)"));
  assert(applied.includes("followSslRedirects(false)"));
  assert.equal(installNetworkPolicy(applied), applied);
});

test("fails when the generated Android startup no longer matches", () => {
  assert.throws(() => installNetworkPolicy("changed startup"), /startup changed/);
});

test("tracks shared transport and transcript sources, and refuses a changed bundle root", () => {
  const applied = trackSharedSources("def projectRoot = 'mobile'\nreact {}\n");
  assert(applied.includes("../../packages/phone-client"));
  assert(applied.includes("../desktop/src"));
  assert(applied.includes("withPathSensitivity(org.gradle.api.tasks.PathSensitivity.RELATIVE)"));
  assert.equal(trackSharedSources(applied), applied);
  assert.throws(() => trackSharedSources("new template"), /bundle root changed/);
});
