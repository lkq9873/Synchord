import { useEffect, useMemo, useState } from "react";
import { AccessibilityInfo, ActivityIndicator, Animated, Easing, View } from "react-native";
import Svg, { Path } from "react-native-svg";
import { AGENT_GLYPHS } from "../../../desktop/src/agentGlyphs";
import type { AgentKind } from "../../../desktop/src/generated/AgentKind";
import { agentColor, useTheme } from "./theme";

type Track = { duration: number; easing: (value: number) => number; rotate?: [number[], string[]]; scale?: [number[], number[]] };

/**
 * One motion per mark, the desktop's (`.agent-working` in styles.css): Claude
 * Code's spark turns slowly and breathes, Codex's knot turns a sixth at a
 * time, Antigravity's star twinkles through a quarter turn, Grok Build's ring
 * swings once round. Each ends where the shape lies on itself, so the repeat
 * does not jump. Muse Code's petals light in turn and are drawn apart.
 */
export const WORKING_MOTIONS: Record<Exclude<AgentKind, "muse">, Track[]> = {
  claude: [
    { duration: 8000, easing: Easing.linear, rotate: [[0, 1], ["0deg", "360deg"]] },
    { duration: 1600, easing: Easing.inOut(Easing.ease), scale: [[0, 0.5, 1], [1, 0.7, 1]] },
  ],
  codex: [{ duration: 900, easing: Easing.bezier(0.6, 0, 0.3, 1), rotate: [[0, 0.18, 0.82, 1], ["0deg", "0deg", "60deg", "60deg"]] }],
  antigravity: [{ duration: 1500, easing: Easing.bezier(0.45, 0, 0.25, 1), rotate: [[0, 0.5, 1], ["0deg", "45deg", "90deg"]], scale: [[0, 0.5, 1], [1, 0.48, 1]] }],
  grok: [{ duration: 1800, easing: Easing.bezier(0.68, 0.08, 0.32, 0.92), rotate: [[0, 1], ["0deg", "360deg"]] }],
};
/** A petal's round and the step from one petal to the next, in milliseconds. */
const PETALS = { duration: 1400, step: 200 };

/**
 * How many steps into the round a petal lights. The petals are drawn
 * counter-clockwise, so the last lights first and the light goes round
 * clockwise.
 */
export function petalTurn(index: number, count: number): number {
  return count - 1 - index;
}

/** Whether the phone asks for less motion, followed while the mark shows. */
function useReducedMotion(): boolean {
  const [reduced, setReduced] = useState(false);
  useEffect(() => {
    let current = true;
    void AccessibilityInfo.isReduceMotionEnabled().then((value) => { if (current) setReduced(value); }).catch(() => undefined);
    const listening = AccessibilityInfo.addEventListener("reduceMotionChanged", setReduced);
    return () => { current = false; listening.remove(); };
  }, []);
  return reduced;
}

/**
 * What moves beside "Working" while an Agent works: its own mark in its own
 * colour, as on the desktop since 1.0.0, where a
 * spinner turned for every Agent alike. An Agent without a mark keeps the
 * spinner, and a phone that asks for less motion gets the mark standing still.
 */
export function AgentWorkingMark({ agent, size = 18 }: { agent: string; size?: number }) {
  const { colors } = useTheme();
  const glyph = Object.hasOwn(AGENT_GLYPHS, agent) ? AGENT_GLYPHS[agent as AgentKind] : undefined;
  const still = useReducedMotion();
  const tracks: Track[] = useMemo(() => agent === "muse" ? [{ duration: PETALS.duration, easing: Easing.linear }] : WORKING_MOTIONS[agent as Exclude<AgentKind, "muse">] ?? [], [agent]);
  const values = useMemo(() => tracks.map(() => new Animated.Value(0)), [tracks]);
  useEffect(() => {
    if (still || !glyph) return;
    const loops = tracks.map((track, index) => Animated.loop(Animated.timing(values[index], { toValue: 1, duration: track.duration, easing: track.easing, useNativeDriver: true })));
    loops.forEach((loop) => loop.start());
    return () => { loops.forEach((loop) => loop.stop()); values.forEach((value) => value.setValue(0)); };
  }, [glyph, still, tracks, values]);
  if (!glyph) return <ActivityIndicator size="small" color={colors.muted} />;
  const ink = agentColor(agent, colors);
  if (agent === "muse") {
    // One view a petal, so each fades on the native side: at any moment the
    // round is `values[0]`, and a petal is its own step behind the one that
    // lit before it (`petalTurn`).
    return (
      <View style={{ width: size, height: size }}>
        {glyph.paths.map((d, index) => {
          const turn = petalTurn(index, glyph.paths.length);
          const phase = Animated.modulo(Animated.add(values[0], 1 - (turn * PETALS.step) / PETALS.duration), 1);
          const opacity = still ? 1 : phase.interpolate({ inputRange: [0, 0.28, 0.6, 1], outputRange: [0.2, 1, 0.2, 0.2] });
          return (
            <Animated.View key={d} style={{ position: "absolute", top: 0, left: 0, opacity }}>
              <Svg width={size} height={size} viewBox={glyph.viewBox}><Path d={d} fill={ink} /></Svg>
            </Animated.View>
          );
        })}
      </View>
    );
  }
  const transform = still ? [] : tracks.flatMap((track, index) => [
    ...(track.rotate ? [{ rotate: values[index].interpolate({ inputRange: track.rotate[0], outputRange: track.rotate[1] }) }] : []),
    ...(track.scale ? [{ scale: values[index].interpolate({ inputRange: track.scale[0], outputRange: track.scale[1] }) }] : []),
  ]);
  return (
    <Animated.View style={{ width: size, height: size, transform }}>
      <Svg width={size} height={size} viewBox={glyph.viewBox}>{glyph.paths.map((d) => <Path key={d} d={d} fill={ink} />)}</Svg>
    </Animated.View>
  );
}
