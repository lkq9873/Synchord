// expo-clipboard in the headless tests: the text last written, as the
// device's clipboard would hold it (the native module needs Expo's runtime).
export let copied: string | undefined;
export async function setStringAsync(text: string) { copied = text; return true; }
export async function getStringAsync() { return copied ?? ""; }
