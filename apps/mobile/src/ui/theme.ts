import { createContext, useContext } from "react";
import { StyleSheet } from "react-native";

/**
 * Direction A ("graphite", chosen 2026-10-10): the desktop's neutral greys and a
 * monochrome accent, in a light and a dark variant that follow the phone. The
 * main action sits on a light grey ground with dark words, as on the desktop
 * (no black blocks for buttons).
 */
export type Palette = {
  bg: string; card: string; raised: string; sunken: string;
  line: string; lineStrong: string;
  text: string; text2: string; muted: string;
  primary: string; onPrimary: string;
  secondary: string; onSecondary: string; secondaryLine: string;
  success: string; successSoft: string; successText: string;
  warning: string; warningSoft: string; warningLine: string; warningText: string;
  danger: string; dangerSoft: string;
  bubble: string; onBubble: string;
  code: string; onCode: string;
  /** A command in colour (the desktop's `.cmd-*`, commandHighlight.ts). */
  syntaxName: string; syntaxFlag: string; syntaxString: string; syntaxVar: string; syntaxNumber: string; syntaxOp: string; syntaxComment: string;
  nav: string; navLine: string;
  chip: string; chipLine: string; chipOn: string; onChipOn: string;
  input: string; inputLine: string;
  scrim: string; star: string;
  avatar: string; avatarLine: string;
};

const DARK: Palette = {
  bg: "#1d1e21", card: "#232428", raised: "#2a2b30", sunken: "#18191b",
  line: "#2c2e33", lineStrong: "#3a3c42",
  text: "#eeeff1", text2: "#b9bcc3", muted: "#8c9098",
  primary: "#34363c", onPrimary: "#eeeff1",
  secondary: "#2a2b30", onSecondary: "#eeeff1", secondaryLine: "#34363c",
  success: "#4fbf7f", successSoft: "#1f3329", successText: "#6fd39a",
  warning: "#f2c66d", warningSoft: "#2b261d", warningLine: "#4a3c22", warningText: "#f2c66d",
  danger: "#ff6b7d", dangerSoft: "#3a2226",
  bubble: "#2e3035", onBubble: "#eeeff1",
  code: "#141517", onCode: "#d6d8dc",
  syntaxName: "#82aaff", syntaxFlag: "#7fdbca", syntaxString: "#e6c07b", syntaxVar: "#89ddff", syntaxNumber: "#f78c6c", syntaxOp: "#a4adba", syntaxComment: "#7d8590",
  nav: "#18191b", navLine: "#26272b",
  chip: "#26272b", chipLine: "#303237", chipOn: "#3a3c42", onChipOn: "#eeeff1",
  input: "#232428", inputLine: "#34363c",
  scrim: "rgba(0, 0, 0, 0.55)", star: "#f2c66d",
  avatar: "#26272b", avatarLine: "#34363c",
};

const LIGHT: Palette = {
  bg: "#f7f8fa", card: "#ffffff", raised: "#f0f1f4", sunken: "#eceef1",
  line: "#e6e8ec", lineStrong: "#d5d9df",
  text: "#16181c", text2: "#4a4f57", muted: "#6b717b",
  primary: "#e9ebef", onPrimary: "#16181c",
  secondary: "#ffffff", onSecondary: "#16181c", secondaryLine: "#dfe2e7",
  success: "#1f9d55", successSoft: "#e3f5ea", successText: "#1f7a45",
  warning: "#d99a12", warningSoft: "#fdf6e8", warningLine: "#f0dcae", warningText: "#8a5a0b",
  danger: "#d93a4f", dangerSoft: "#fdeced",
  bubble: "#e9ebef", onBubble: "#16181c",
  code: "#f1f2f4", onCode: "#2b2f36",
  syntaxName: "#1f5fbf", syntaxFlag: "#0b7a75", syntaxString: "#a45a00", syntaxVar: "#1a6e9a", syntaxNumber: "#b23a00", syntaxOp: "#5b6470", syntaxComment: "#6b717b",
  nav: "#ffffff", navLine: "#e6e8ec",
  chip: "#eef0f3", chipLine: "#e3e6ea", chipOn: "#ffffff", onChipOn: "#16181c",
  input: "#ffffff", inputLine: "#dfe2e7",
  scrim: "rgba(16, 18, 22, 0.4)", star: "#d99a12",
  avatar: "#ffffff", avatarLine: "#e3e6ea",
};

export type Theme = {
  dark: boolean;
  colors: Palette;
  radius: { sm: number; md: number; lg: number; pill: number };
  font: { mono: string };
};

const shared = { radius: { sm: 8, md: 12, lg: 16, pill: 999 }, font: { mono: "monospace" } };
export const DARK_THEME: Theme = { dark: true, colors: DARK, ...shared };
export const LIGHT_THEME: Theme = { dark: false, colors: LIGHT, ...shared };
export const themeFor = (scheme: string | null | undefined): Theme => scheme === "dark" ? DARK_THEME : LIGHT_THEME;

export const ThemeContext = createContext<Theme>(LIGHT_THEME);
export const useTheme = () => useContext(ThemeContext);

/** Styles built once per theme. */
export function makeStyles<T extends StyleSheet.NamedStyles<T>>(build: (theme: Theme) => T): () => T {
  const cache = new Map<Theme, T>();
  return () => {
    const theme = useTheme();
    let styles = cache.get(theme);
    if (!styles) { styles = StyleSheet.create(build(theme)); cache.set(theme, styles); }
    return styles;
  };
}

/** The desktop's Agent colours (styles.css `.agent-avatar-mark`). */
export function agentColor(agent: string, colors: Palette): string {
  switch (agent) {
    case "claude": return "#d97757";
    case "antigravity": return "#4285f4";
    case "muse": return "#6d5dfc";
    default: return colors.text;
  }
}

/** Type scale: one place for every size the screens use. */
export const type = {
  display: { fontSize: 28, lineHeight: 34, fontWeight: "700" as const, letterSpacing: -0.2 },
  title: { fontSize: 17, lineHeight: 23, fontWeight: "600" as const },
  body: { fontSize: 15, lineHeight: 22 },
  bodyStrong: { fontSize: 15, lineHeight: 22, fontWeight: "600" as const },
  small: { fontSize: 13, lineHeight: 18 },
  smallStrong: { fontSize: 13, lineHeight: 18, fontWeight: "600" as const },
  caption: { fontSize: 12, lineHeight: 16 },
  label: { fontSize: 13, lineHeight: 18, fontWeight: "600" as const },
};
