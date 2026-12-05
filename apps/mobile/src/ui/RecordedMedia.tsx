import { useLayoutEffect, useRef, useState, useSyncExternalStore } from "react";
import { Image, Modal, Pressable, ScrollView, Text, View } from "react-native";
import { SafeAreaProvider, useSafeAreaInsets } from "react-native-safe-area-context";
import type { PhoneConnection } from "../../../../packages/phone-client/connection";
import type { PhoneSessionResults } from "../../../../packages/phone-client/results";
import type { ToolImage } from "../../../desktop/src/generated/ToolImage";
import type { AttachmentSummary } from "../../../desktop/src/generated/AttachmentSummary";
import { formatAttachmentSize } from "../../../desktop/src/attachments";
import { Icon } from "./icons";
import { Button, T } from "./kit";
import { Note } from "./shell";
import { useStrings, useText } from "./strings";
import { type, useTheme } from "./theme";

export type RecordedScope = { client: PhoneConnection; sessionId: string; active: boolean };
type StoredImage = Extract<ToolImage, { type: "stored" }>;
const MAX_IMAGE_BYTES = 5 * 1024 * 1024;
const MAX_OUTPUT_BYTES = 1024 * 1024;
const MAX_OUTPUT_PAGES = 64;
function utf8Bytes(text: string): number {
  let bytes = 0;
  for (const character of text) {
    const code = character.codePointAt(0)!;
    bytes += code < 0x80 ? 1 : code < 0x800 ? 2 : code < 0x10000 ? 3 : 4;
    if (bytes > MAX_OUTPUT_BYTES) break;
  }
  return bytes;
}

function useGeneration(client: PhoneConnection) {
  return useSyncExternalStore(client.subscribe, () => client.generation, () => client.generation);
}

/** Only an explicit press reads. Disclosures/unmounts and connection changes
 * discard late replies; rapid presses cannot create concurrent requests. */
function useRecordedRequest(scope: RecordedScope, generation: number) {
  const [reading, setReading] = useState(false);
  const lifetime = useRef({ live: true, pending: false });
  useLayoutEffect(() => {
    const current = { live: true, pending: false }; lifetime.current = current;
    return () => { current.live = false; };
  }, []);
  async function run<T>(read: (results: PhoneSessionResults) => Promise<T>, accept: (result: T) => void, fail: (cause: unknown) => void) {
    const current = lifetime.current;
    const usable = () => current.live && scope.client.open && scope.client.generation === generation;
    if (!scope.active || current.pending || !usable()) return;
    current.pending = true; setReading(true);
    try {
      const result = await read(scope.client.results(scope.sessionId));
      if (usable()) accept(result);
    } catch (cause) { if (usable()) fail(cause); }
    finally { current.pending = false; if (usable()) setReading(false); }
  }
  return { reading, run };
}

export function RecordedImages({ images, scope, name }: { images: ToolImage[]; scope: RecordedScope; name?: string }) {
  const text = useText().toolImages, generation = useGeneration(scope.client);
  return (
    <View style={{ gap: 8 }}>
      {images.map((image, index) => image.type === "stored"
        ? <StoredPicture key={`${scope.sessionId}:${generation}:${index}:${image.imageId}:${image.mimeType}:${image.byteLen}`} {...{ image, scope, generation }}
          label={name ?? text.image(index + 1)} viewLabel={name ? text.viewNamed(name) : text.view(index + 1)} />
        : <Note key={`missing:${index}`} icon="image">{`${text.unavailable(image.count)} ${text.reason[image.reason]}`}</Note>)}
    </View>
  );
}

/** A full-screen look at one loaded picture. */
export function ImageViewer({ uri, label, onClose, onError }: { uri: string; label: string; onClose(): void; onError?(): void }) {
  const strings = useStrings();
  return (
    <Modal visible animationType="fade" statusBarTranslucent navigationBarTranslucent onRequestClose={onClose}>
      <SafeAreaProvider><ViewerBody {...{ uri, label, onClose, onError }} closeLabel={strings.media.closeImage} /></SafeAreaProvider>
    </Modal>
  );
}
function ViewerBody({ uri, label, onClose, onError, closeLabel }: { uri: string; label: string; onClose(): void; onError?(): void; closeLabel: string }) {
  const insets = useSafeAreaInsets();
  return (
    <View style={{ flex: 1, backgroundColor: "#000000", paddingTop: insets.top, paddingBottom: insets.bottom }}>
      <View style={{ flexDirection: "row", alignItems: "center", paddingHorizontal: 8, paddingVertical: 4, gap: 8 }}>
        <Pressable accessibilityRole="button" accessibilityLabel={closeLabel} onPress={onClose} hitSlop={8}
          style={{ width: 44, height: 44, alignItems: "center", justifyContent: "center" }}>
          <Icon name="x" size={24} color="#ffffff" />
        </Pressable>
        <Text numberOfLines={1} style={[type.small, { color: "#e5e7eb", flex: 1 }]}>{label}</Text>
      </View>
      <Image accessibilityLabel={label} source={{ uri }} resizeMode="contain" resizeMethod="resize" style={{ flex: 1, width: "100%" }} onError={onError} />
    </View>
  );
}

function StoredPicture({ image, scope, generation, label, viewLabel }: { image: StoredImage; scope: RecordedScope; generation: number; label: string; viewLabel: string }) {
  const text = useText().toolImages, strings = useStrings(), { colors, radius } = useTheme();
  const [uri, setUri] = useState<string>(), [error, setError] = useState<string>(), [expanded, setExpanded] = useState(false);
  const { reading, run } = useRecordedRequest(scope, generation);
  const read = () => {
    setError(undefined);
    void run((results) => results.toolImage(image.imageId), (result) => {
      // The typed reader validates bytes and ownership; the picture record must
      // also agree before a bounded data URI reaches the native decoder.
      if (result.mimeType !== image.mimeType || result.byteLen !== image.byteLen || result.byteLen > MAX_IMAGE_BYTES) {
        throw new Error(strings.media.mismatch);
      }
      setUri(`data:${result.mimeType};base64,${result.dataBase64}`);
    }, (cause) => setError(cause instanceof Error ? cause.message : text.loadFailed));
  };
  const failed = () => { setExpanded(false); setUri(undefined); setError(text.loadFailed); };
  const meta = `${image.mimeType.replace("image/", "").toUpperCase()} · ${formatAttachmentSize(image.byteLen)}`;
  if (uri) return (
    <View style={{ gap: 6 }}>
      <Pressable accessibilityRole="button" accessibilityLabel={strings.media.enlarge} onPress={() => setExpanded(true)}
        style={{ borderRadius: radius.md, overflow: "hidden", borderWidth: 1, borderColor: colors.line, backgroundColor: colors.sunken }}>
        <Image accessibilityLabel={label} source={{ uri }} resizeMode="contain" resizeMethod="resize" style={{ width: "100%", height: 220 }} onError={failed} />
      </Pressable>
      <T variant="caption" tone="muted">{label} · {meta}</T>
      {expanded && <ImageViewer uri={uri} label={label} onClose={() => setExpanded(false)} onError={failed} />}
    </View>
  );
  return (
    <View style={{ flexDirection: "row", alignItems: "center", gap: 10, padding: 10, borderRadius: radius.md, borderWidth: 1, borderColor: colors.line, backgroundColor: colors.card }}>
      <View style={{ width: 40, height: 40, borderRadius: 8, backgroundColor: colors.raised, alignItems: "center", justifyContent: "center" }}>
        <Icon name="image" size={20} color={colors.muted} />
      </View>
      <View style={{ flex: 1, minWidth: 0 }}>
        <T variant="smallStrong" lines={1}>{label}</T>
        {error ? <Text accessibilityRole="alert" numberOfLines={2} style={[type.caption, { color: colors.danger }]}>{error}</Text> : <T variant="caption" tone="muted" lines={1}>{meta}</T>}
      </View>
      <Button small label={reading ? text.loading : error ? text.retry : viewLabel} disabled={!scope.active || !scope.client.open || reading} onPress={read} />
    </View>
  );
}

export function MessageAttachments({ attachments, scope }: { attachments: AttachmentSummary[]; scope: RecordedScope }) {
  if (!attachments.length) return null;
  return (
    <View style={{ gap: 8 }}>
      {attachments.map((attachment, index) => attachment.image
        ? <RecordedImages key={`${index}:${attachment.name}`} images={[attachment.image]} scope={scope} name={attachment.name} />
        : <Note key={`${index}:${attachment.name}`} icon="file">{`${attachment.name} · ${formatAttachmentSize(attachment.sizeBytes)}`}</Note>)}
    </View>
  );
}

/** A phone reads one page per press, never an unbounded automatic loop. */
export function WholeOutput({ toolCallId, scope }: { toolCallId: string; scope: RecordedScope }) {
  const generation = useGeneration(scope.client);
  return <OutputPages key={`${scope.sessionId}:${generation}:${toolCallId}`} {...{ toolCallId, scope, generation }} />;
}

function OutputPages({ toolCallId, scope, generation }: { toolCallId: string; scope: RecordedScope; generation: number }) {
  const strings = useStrings(), text = useText().timeline, { colors, radius, font } = useTheme();
  const [state, setState] = useState<{ pages: string[]; bytes: number; offset: number; end: boolean; cut: boolean }>({ pages: [], bytes: 0, offset: 0, end: false, cut: false });
  const [error, setError] = useState<string>();
  const { reading, run } = useRecordedRequest(scope, generation);
  const read = () => {
    if (state.end || state.cut) return;
    setError(undefined);
    void run((results) => results.toolOutput(toolCallId, state.offset), (page) => {
      // Cursor ownership is checked by the scoped reader. Never infer a byte
      // cursor from JS text.length (Unicode would skip or repeat output).
      const bytes = state.bytes + utf8Bytes(page.text);
      const fits = page.nextOffset <= MAX_OUTPUT_BYTES && bytes <= MAX_OUTPUT_BYTES;
      const pages = fits ? [...state.pages, page.text] : state.pages;
      setState({ pages, bytes: fits ? bytes : state.bytes, offset: page.nextOffset, end: fits && page.end,
        cut: !fits || (!page.end && (page.nextOffset >= MAX_OUTPUT_BYTES || bytes >= MAX_OUTPUT_BYTES || pages.length >= MAX_OUTPUT_PAGES)) });
    }, (cause) => setError(cause instanceof Error ? cause.message : strings.media.outputFailed));
  };
  return (
    <View style={{ gap: 8 }}>
      {!!state.pages.length && (
        <View style={{ gap: 6 }}>
          <T variant="label" tone="text2">{text.wholeOutput}</T>
          <ScrollView nestedScrollEnabled style={{ maxHeight: 320, borderRadius: radius.md, backgroundColor: colors.code }} contentContainerStyle={{ padding: 10 }}>
            <Text selectable style={{ fontFamily: font.mono, fontSize: 12.5, lineHeight: 18, color: colors.onCode }}>
              {state.pages.join("") || (state.end ? strings.media.outputEmpty : strings.media.pagesEmpty)}
            </Text>
          </ScrollView>
        </View>
      )}
      {state.pages.length > 0 && !state.end && !state.cut && <Note>{strings.media.moreOutput}</Note>}
      {state.cut && <Note icon="info">{strings.media.outputLimit}</Note>}
      {!!error && <Note icon="alert" tone="danger">{error}</Note>}
      {!state.end && !state.cut && (
        <View style={{ flexDirection: "row" }}>
          <Button small icon={state.pages.length ? "chevronDown" : "terminal"} disabled={!scope.active || !scope.client.open || reading}
            label={reading ? text.readingWholeOutput : error ? strings.media.retry : state.pages.length ? strings.media.readMore : text.readWholeOutput} onPress={read} />
        </View>
      )}
    </View>
  );
}

