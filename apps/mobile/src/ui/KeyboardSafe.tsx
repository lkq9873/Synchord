import { useRef, useState, type ReactNode } from "react";
import { KeyboardAvoidingView, View } from "react-native";

/**
 * A screen's part that keeps clear of the keyboard.
 *
 * React Native's KeyboardAvoidingView reads its own frame against its
 * parent, but the keyboard's top against the window. Below a header that
 * left out the header and the status bar, and the composer stayed under the
 * keyboard (on a Galaxy S25: Android draws the app
 * edge to edge and does not shrink its window for the keyboard). Where the
 * part begins in the window is measured and given as the offset.
 */
export function KeyboardSafe({ children }: { children: ReactNode }) {
  const frame = useRef<View>(null);
  const [offset, setOffset] = useState(0);
  const measure = () => frame.current?.measureInWindow?.((_x, y) => {
    if (Number.isFinite(y)) setOffset(Math.max(0, Math.round(y)));
  });
  return (
    <View ref={frame} collapsable={false} onLayout={measure} style={{ flex: 1 }}>
      <KeyboardAvoidingView behavior="padding" keyboardVerticalOffset={offset} style={{ flex: 1 }}>{children}</KeyboardAvoidingView>
    </View>
  );
}
