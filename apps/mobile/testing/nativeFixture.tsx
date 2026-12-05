import { forwardRef, useImperativeHandle, type ReactNode } from "react";
type Props = Record<string, any> & { children?: ReactNode };
// Headless control bindings only. This does not emulate Android layout, the
// keyboard, touch, lifecycle, or notification delivery; use a device for those.
// Flattened as React Native's StyleSheet does: arrays within arrays, and no
// entry for a false or empty one.
const flat = (style: any): object[] => Array.isArray(style) ? style.flatMap(flat) : style ? [style] : [];
const css = (style: any) => Object.fromEntries(Object.entries(Object.assign({}, ...flat(style))).filter(([key]) => !["textAlignVertical"].includes(key)));
export const View = ({ children, style, accessibilityRole }: Props) => <div role={accessibilityRole} style={css(style)}>{children}</div>;
// Text held long (a message copied) is a context-menu event too.
export const Text = ({ children, style, accessibilityRole, onLongPress }: Props) => <span role={accessibilityRole} style={css(style)} onContextMenu={onLongPress ? (event) => { event.preventDefault(); onLongPress(); } : undefined}>{children}</span>;
// A long press is a context-menu event here.
export const Pressable = ({ children, style, onPress, onLongPress, disabled, accessibilityLabel, accessibilityRole, accessibilityState }: Props) => <button type="button" aria-label={accessibilityLabel} role={accessibilityRole} aria-selected={accessibilityRole === "tab" ? accessibilityState?.selected : undefined} aria-checked={accessibilityRole === "radio" || accessibilityRole === "checkbox" ? accessibilityState?.checked : undefined} aria-expanded={accessibilityState?.expanded} disabled={disabled} onClick={onPress} onContextMenu={onLongPress ? (event) => { event.preventDefault(); onLongPress(); } : undefined} style={css(typeof style === "function" ? style({ pressed: false }) : style)}>{children}</button>;
export const Switch = ({ value, onValueChange, disabled, accessibilityLabel }: Props) => <button type="button" role="switch" aria-label={accessibilityLabel} aria-checked={!!value} disabled={disabled} onClick={() => onValueChange?.(!value)} />;
export const TextInput = ({ accessibilityLabel, value, onChangeText, editable, multiline, placeholder, style }: Props) => {
  const shared = { "aria-label": accessibilityLabel, value: value ?? "", onChange: (event: any) => onChangeText?.(event.target.value), disabled: editable === false, placeholder, style: css(style) };
  return multiline ? <textarea {...shared} /> : <input {...shared} />;
};
export const ScrollView = View, KeyboardAvoidingView = View;
export const SafeAreaProvider = View, SafeAreaView = View;
export const useSafeAreaInsets = () => ({ top: 0, right: 0, bottom: 0, left: 0 });
let scheme: "light" | "dark" = "light";
export const useColorScheme = () => scheme;
export function simulateColorScheme(value: "light" | "dark") { scheme = value; }
export const Keyboard = { addListener: () => ({ remove() {} }), dismiss() {} };
export const Image = Object.assign(({ source, accessibilityLabel, onError, style }: Props) => <img src={source?.uri} alt={accessibilityLabel} onError={onError} style={css(style)} />, {
  getSize: (_uri: string, success: (width: number, height: number) => void) => success(4000, 3000),
});
export const Modal = ({ visible, children, onRequestClose }: Props) => visible ? <div role="dialog" onKeyDown={(event) => { if (event.key === "Escape") onRequestClose?.(); }}>{children}</div> : null;
export const ActivityIndicator = ({ accessibilityLabel }: Props) => <span role="status" aria-label={accessibilityLabel} />;

// Animated, as far as the working mark uses it: values that can be combined
// and interpolated, loops that say whether they are running, and a view.
type Running = { duration: number; easing: unknown };
export const runningLoops = new Set<Running>();
class AnimatedNode {
  interpolate(range: { inputRange: number[]; outputRange: Array<number | string> }) { return Object.assign(new AnimatedNode(), { range }); }
}
class AnimatedValue extends AnimatedNode {
  constructor(public value: number) { super(); }
  setValue(value: number) { this.value = value; }
}
export const Animated = {
  Value: AnimatedValue,
  View: ({ children, style }: Props) => {
    const flat = { ...(Array.isArray(style) ? Object.assign({}, ...style) : style) };
    const moving = Array.isArray(flat.transform) && flat.transform.length > 0 || flat.opacity instanceof AnimatedNode;
    delete flat.transform; if (flat.opacity instanceof AnimatedNode) delete flat.opacity;
    return <div data-animated={moving ? "moving" : "still"} style={css(flat)}>{children}</div>;
  },
  add: (..._nodes: unknown[]) => new AnimatedNode(),
  modulo: (..._nodes: unknown[]) => new AnimatedNode(),
  timing: (_value: AnimatedValue, config: Running) => config,
  loop: (config: Running) => ({ start() { runningLoops.add(config); }, stop() { runningLoops.delete(config); } }),
};
export const Easing = { linear: (value: number) => value, ease: (value: number) => value, inOut: (easing: (value: number) => number) => easing, bezier: (..._points: number[]) => (value: number) => value };
let reducedMotion = false;
const motionListeners = new Set<(reduced: boolean) => void>();
export const AccessibilityInfo = {
  isReduceMotionEnabled: async () => reducedMotion,
  addEventListener: (_event: string, listener: (reduced: boolean) => void) => { motionListeners.add(listener); return { remove() { motionListeners.delete(listener); } }; },
};
export function simulateReducedMotion(value: boolean) { reducedMotion = value; for (const listener of motionListeners) listener(value); }
// An inverted list is drawn from its end: its footer first, its rows last to
// first, then its header -- the order a person reads it in.
export const FlatList = forwardRef(({ data, renderItem, keyExtractor, ListHeaderComponent, ListEmptyComponent, ListFooterComponent, contentContainerStyle, inverted }: Props, ref) => {
  useImperativeHandle(ref, () => ({ scrollToEnd() {} }));
  const rows = data.map((item: any, index: number) => <div key={keyExtractor(item)}>{renderItem({ item, index })}</div>);
  return <div data-inverted={inverted ? "true" : undefined} style={css(contentContainerStyle)}>{inverted ? ListFooterComponent : ListHeaderComponent}{data.length ? (inverted ? rows.reverse() : rows) : ListEmptyComponent}{inverted ? ListHeaderComponent : ListFooterComponent}</div>;
});
export const StyleSheet = { create: <T,>(value: T): T => value, hairlineWidth: 1 };
export const Platform = { OS: "android", constants: { Release: "16" } };
const linkListeners = new Set<(event: { url: string }) => void>();
export const Linking = { openURL: async (_url: string) => undefined, openSettings: async () => undefined,
  addEventListener: (_event: string, listener: (event: { url: string }) => void) => { linkListeners.add(listener); return { remove: () => linkListeners.delete(listener) }; },
};
export function simulateLink(url: string) { for (const listener of linkListeners) listener({ url }); }
const appStateListeners = new Set<(state: string) => void>();
export const AppState = { currentState: "active", addEventListener: (_event: string, listener: (state: string) => void) => {
  appStateListeners.add(listener); return { remove: () => appStateListeners.delete(listener) };
} };
export function simulateAppState(state: string) { AppState.currentState = state; for (const listener of appStateListeners) listener(state); }
export const BackHandler = { addEventListener: () => ({ remove() {} }) };
export const NativeModules = { SynchordNotificationControl: { setAutoInitEnabled: async (_enabled: boolean) => {} } };
