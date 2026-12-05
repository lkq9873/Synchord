import { generateKeyPairSync } from "node:crypto";
import type { FcmCredentials } from "./fcmProvider";
export const fixtureFcmKey = generateKeyPairSync("rsa", { modulusLength: 2048 });
export const fixtureFcmCredentials: FcmCredentials = { projectId: "synchord-fixture", clientEmail: "sender@synchord-fixture.iam.gserviceaccount.com",
  privateKey: fixtureFcmKey.privateKey.export({ type: "pkcs8", format: "pem" }) as string };
export const fixtureFcmRegistration = (token = "fixture-device-registration-token") => ({ provider: "fcm" as const, projectId: fixtureFcmCredentials.projectId,
  token, notifications: { approval: true, input: true, turnCompleted: true } });
