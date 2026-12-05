import { Platform } from "react-native";

/** RN Android's third argument sets Origin; the ticket stays in subprotocols. */
export function nativeSocket(origin: string) {
  if (Platform.OS !== "android") throw new Error("This native client currently supports Android only.");
  return (url: string, protocols: string[]): WebSocket => {
    if (url !== `${origin.replace(/^https:/, "wss:")}/phone/api/v1/ws`) {
      throw new Error("The socket is outside the paired desktop gateway.");
    }
    // RN implements this options argument, which the DOM WebSocket type omits.
    const Socket = WebSocket as unknown as new (url: string, protocols: string[], options: { headers: Record<string, string> }) => WebSocket;
    return new Socket(url, protocols, { headers: { Origin: origin } });
  };
}
