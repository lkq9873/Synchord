import { View } from "react-native";
import Svg, { Circle, Line, Path, Polyline, Rect } from "react-native-svg";
import { AGENT_GLYPHS, type AgentGlyph } from "../../../desktop/src/agentGlyphs";
import type { AgentKind } from "../../../desktop/src/generated/AgentKind";
import { agentColor, useTheme } from "./theme";

/*
 * Line icons from Lucide (https://lucide.dev), ISC License,
 * Copyright (c) for portions of Lucide are held by Cole Bemis 2013-2022 as part
 * of Feather (MIT); all other copyright (c) Lucide Contributors 2022.
 * Drawn on a 24-unit grid with round caps and joins.
 */
type Shape =
  | { d: string; fill?: true }
  | { circle: [number, number, number]; fill?: true }
  | { rect: [number, number, number, number, number]; fill?: true }
  | { line: [number, number, number, number] }
  | { points: string };

const ICONS = {
  chats: [{ d: "M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z" }],
  inbox: [{ points: "22 12 16 12 14 15 10 15 8 12 2 12" }, { d: "M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z" }],
  tasks: [{ d: "m3 17 2 2 4-4" }, { d: "m3 7 2 2 4-4" }, { d: "M13 6h8" }, { d: "M13 12h8" }, { d: "M13 18h8" }],
  settings: [{ d: "M12.22 2h-.44a2 2 0 0 0-2 2v.18a2 2 0 0 1-1 1.73l-.43.25a2 2 0 0 1-2 0l-.15-.08a2 2 0 0 0-2.73.73l-.22.38a2 2 0 0 0 .73 2.73l.15.1a2 2 0 0 1 1 1.72v.51a2 2 0 0 1-1 1.74l-.15.09a2 2 0 0 0-.73 2.73l.22.38a2 2 0 0 0 2.73.73l.15-.08a2 2 0 0 1 2 0l.43.25a2 2 0 0 1 1 1.73V20a2 2 0 0 0 2 2h.44a2 2 0 0 0 2-2v-.18a2 2 0 0 1 1-1.73l.43-.25a2 2 0 0 1 2 0l.15.08a2 2 0 0 0 2.73-.73l.22-.39a2 2 0 0 0-.73-2.73l-.15-.08a2 2 0 0 1-1-1.74v-.5a2 2 0 0 1 1-1.74l.15-.09a2 2 0 0 0 .73-2.73l-.22-.38a2 2 0 0 0-2.73-.73l-.15.08a2 2 0 0 1-2 0l-.43-.25a2 2 0 0 1-1-1.73V4a2 2 0 0 0-2-2z" }, { circle: [12, 12, 3] }],
  back: [{ d: "m15 18-6-6 6-6" }],
  chevronRight: [{ d: "m9 18 6-6-6-6" }],
  chevronDown: [{ d: "m6 9 6 6 6-6" }],
  chevronUp: [{ d: "m18 15-6-6-6 6" }],
  plus: [{ d: "M5 12h14" }, { d: "M12 5v14" }],
  send: [{ d: "m5 12 7-7 7 7" }, { d: "M12 19V5" }],
  stop: [{ rect: [6, 6, 12, 12, 2], fill: true }],
  tune: [{ line: [21, 4, 14, 4] }, { line: [10, 4, 3, 4] }, { line: [21, 12, 12, 12] }, { line: [8, 12, 3, 12] }, { line: [21, 20, 16, 20] }, { line: [12, 20, 3, 20] }, { line: [14, 2, 14, 6] }, { line: [8, 10, 8, 14] }, { line: [16, 18, 16, 22] }],
  terminal: [{ points: "4 17 10 11 4 5" }, { line: [12, 19, 20, 19] }],
  file: [{ d: "M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z" }, { d: "M14 2v4a2 2 0 0 0 2 2h4" }, { d: "M16 13H8" }, { d: "M16 17H8" }],
  pencil: [{ d: "M21.174 6.812a1 1 0 0 0-3.986-3.987L3.842 16.174a2 2 0 0 0-.5.83l-1.321 4.352a.5.5 0 0 0 .623.622l4.353-1.32a2 2 0 0 0 .83-.497z" }, { d: "m15 5 4 4" }],
  globe: [{ circle: [12, 12, 10] }, { d: "M12 2a14.5 14.5 0 0 0 0 20 14.5 14.5 0 0 0 0-20" }, { d: "M2 12h20" }],
  check: [{ d: "M20 6 9 17l-5-5" }],
  x: [{ d: "M18 6 6 18" }, { d: "m6 6 12 12" }],
  star: [{ d: "M11.525 2.295a.53.53 0 0 1 .95 0l2.31 4.679a2.123 2.123 0 0 0 1.595 1.16l5.166.756a.53.53 0 0 1 .294.904l-3.736 3.638a2.123 2.123 0 0 0-.611 1.878l.882 5.14a.53.53 0 0 1-.771.56l-4.618-2.428a2.122 2.122 0 0 0-1.973 0L6.396 21.01a.53.53 0 0 1-.77-.56l.881-5.139a2.122 2.122 0 0 0-.611-1.879L2.16 9.795a.53.53 0 0 1 .294-.906l5.165-.755a2.122 2.122 0 0 0 1.597-1.16z", fill: true }],
  shield: [{ d: "M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z" }, { d: "m9 12 2 2 4-4" }],
  sparkles: [{ d: "M9.937 15.5A2 2 0 0 0 8.5 14.063l-6.135-1.582a.5.5 0 0 1 0-.962L8.5 9.936A2 2 0 0 0 9.937 8.5l1.582-6.135a.5.5 0 0 1 .963 0L14.063 8.5A2 2 0 0 0 15.5 9.937l6.135 1.581a.5.5 0 0 1 0 .964L15.5 14.063a2 2 0 0 0-1.437 1.437l-1.582 6.135a.5.5 0 0 1-.963 0z" }],
  folder: [{ d: "M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z" }],
  help: [{ circle: [12, 12, 10] }, { d: "M9.09 9a3 3 0 0 1 5.83 1c0 2-3 3-3 3" }, { d: "M12 17h.01" }],
  monitor: [{ rect: [2, 3, 20, 14, 2] }, { line: [8, 21, 16, 21] }, { line: [12, 17, 12, 21] }],
  languages: [{ d: "m5 8 6 6" }, { d: "m4 14 6-6 2-3" }, { d: "M2 5h12" }, { d: "M7 2h1" }, { d: "m22 22-5-10-5 10" }, { d: "M14 18h6" }],
  logout: [{ d: "M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4" }, { points: "16 17 21 12 16 7" }, { line: [21, 12, 9, 12] }],
  refresh: [{ d: "M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8" }, { d: "M21 3v5h-5" }, { d: "M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16" }, { d: "M8 16H3v5" }],
  image: [{ rect: [3, 3, 18, 18, 2] }, { circle: [9, 9, 2] }, { d: "m21 15-3.086-3.086a2 2 0 0 0-2.828 0L6 21" }],
  search: [{ circle: [11, 11, 8] }, { d: "m21 21-4.3-4.3" }],
  brain: [{ d: "M12 5a3 3 0 1 0-5.997.125 4 4 0 0 0-2.526 5.77 4 4 0 0 0 .556 6.588A4 4 0 1 0 12 18Z" }, { d: "M12 5a3 3 0 1 1 5.997.125 4 4 0 0 1 2.526 5.77 4 4 0 0 1-.556 6.588A4 4 0 1 1 12 18Z" }, { d: "M15 13a4.5 4.5 0 0 1-3-4 4.5 4.5 0 0 1-3 4" }],
  camera: [{ d: "M14.5 4h-5L7 7H4a2 2 0 0 0-2 2v9a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2V9a2 2 0 0 0-2-2h-3l-2.5-3z" }, { circle: [12, 13, 3] }],
  qr: [{ rect: [3, 3, 5, 5, 1] }, { rect: [16, 3, 5, 5, 1] }, { rect: [3, 16, 5, 5, 1] }, { d: "M21 16h-3a2 2 0 0 0-2 2v3" }, { d: "M21 21v.01" }, { d: "M12 7v3a2 2 0 0 1-2 2H7" }, { d: "M3 12h.01" }, { d: "M12 3h.01" }, { d: "M12 16v.01" }, { d: "M16 12h1" }, { d: "M21 12v.01" }, { d: "M12 21v-1" }],
  alert: [{ d: "m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3" }, { d: "M12 9v4" }, { d: "M12 17h.01" }],
  info: [{ circle: [12, 12, 10] }, { d: "M12 16v-4" }, { d: "M12 8h.01" }],
  clock: [{ circle: [12, 12, 10] }, { points: "12 6 12 12 16 14" }],
  trash: [{ d: "M3 6h18" }, { d: "M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6" }, { d: "M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2" }],
  external: [{ d: "M15 3h6v6" }, { d: "M10 14 21 3" }, { d: "M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6" }],
  wifiOff: [{ d: "M12 20h.01" }, { d: "M8.5 16.429a5 5 0 0 1 7 0" }, { d: "M5 12.859a10 10 0 0 1 5.17-2.69" }, { d: "M19 12.859a10 10 0 0 0-2.007-1.523" }, { d: "M2 8.82a15 15 0 0 1 4.177-2.643" }, { d: "M22 8.82a15 15 0 0 0-11.288-3.764" }, { d: "m2 2 20 20" }],
  bell: [{ d: "M6 8a6 6 0 0 1 12 0c0 7 3 9 3 9H3s3-2 3-9" }, { d: "M10.3 21a1.94 1.94 0 0 0 3.4 0" }],
  circleCheck: [{ circle: [12, 12, 10] }, { d: "m9 12 2 2 4-4" }],
  circleX: [{ circle: [12, 12, 10] }, { d: "m15 9-6 6" }, { d: "m9 9 6 6" }],
  plan: [{ rect: [3, 5, 6, 6, 1] }, { d: "m3 17 2 2 4-4" }, { d: "M13 6h8" }, { d: "M13 12h8" }, { d: "M13 18h8" }],
  workflow: [{ rect: [3, 3, 8, 8, 2] }, { d: "M7 11v4a2 2 0 0 0 2 2h4" }, { rect: [13, 13, 8, 8, 2] }],
  bot: [{ d: "M12 8V4H8" }, { rect: [4, 8, 16, 12, 2] }, { d: "M2 14h2" }, { d: "M20 14h2" }, { d: "M15 13v2" }, { d: "M9 13v2" }],
  wrench: [{ d: "M14.7 6.3a1 1 0 0 0 0 1.4l1.6 1.6a1 1 0 0 0 1.4 0l3.77-3.77a6 6 0 0 1-7.94 7.94l-6.91 6.91a2.12 2.12 0 0 1-3-3l6.91-6.91a6 6 0 0 1 7.94-7.94l-3.76 3.76z" }],
  link: [{ d: "M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71" }, { d: "M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71" }],
  share: [{ circle: [18, 5, 3] }, { circle: [6, 12, 3] }, { circle: [18, 19, 3] }, { line: [8.59, 13.51, 15.42, 17.49] }, { line: [15.41, 6.51, 8.59, 10.49] }],
  rewind: [{ d: "M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8" }, { d: "M3 3v5h5" }],
  phone: [{ rect: [5, 2, 14, 20, 2] }, { d: "M12 18h.01" }],
  more: [{ circle: [12, 12, 1] }, { circle: [19, 12, 1] }, { circle: [5, 12, 1] }],
  // A box with its lid: kept, out of the way.
  archive: [{ rect: [3, 4, 18, 4, 1] }, { d: "M5 8v11a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1V8" }, { line: [10, 12, 14, 12] }],
  expand: [{ d: "M8 3H5a2 2 0 0 0-2 2v3" }, { d: "M21 8V5a2 2 0 0 0-2-2h-3" }, { d: "M3 16v3a2 2 0 0 0 2 2h3" }, { d: "M16 21h3a2 2 0 0 0 2-2v-3" }],
  gauge: [{ d: "M4.5 17a8.5 8.5 0 1 1 15 0" }, { d: "m12 13 4-4.5" }, { circle: [12, 13, 1.3] }],
  copy: [{ rect: [8, 8, 14, 14, 2] }, { d: "M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2" }],
} satisfies Record<string, Shape[]>;

export type IconName = keyof typeof ICONS;

export function Icon({ name, size = 22, color, strokeWidth = 1.9 }: { name: IconName; size?: number; color?: string; strokeWidth?: number }) {
  const { colors } = useTheme();
  const ink = color ?? colors.text;
  return (
    <Svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke={ink} strokeWidth={strokeWidth} strokeLinecap="round" strokeLinejoin="round">
      {(ICONS[name] as Shape[]).map((shape, index) => {
        const fill = "fill" in shape && shape.fill ? ink : "none";
        if ("d" in shape) return <Path key={index} d={shape.d} fill={fill} />;
        if ("circle" in shape) return <Circle key={index} cx={shape.circle[0]} cy={shape.circle[1]} r={shape.circle[2]} fill={fill} />;
        if ("rect" in shape) {
          const [x, y, width, height, rx] = shape.rect;
          return <Rect key={index} x={x} y={y} width={width} height={height} rx={rx} fill={fill} />;
        }
        if ("line" in shape) return <Line key={index} x1={shape.line[0]} y1={shape.line[1]} x2={shape.line[2]} y2={shape.line[3]} />;
        return <Polyline key={index} points={shape.points} />;
      })}
    </Svg>
  );
}

/** The desktop sidebar's avatar: the Agent's own mark on a quiet tile. */
export function AgentAvatar({ agent, size = 40 }: { agent: string; size?: number }) {
  const { colors } = useTheme();
  const glyph: AgentGlyph | undefined = AGENT_GLYPHS[agent as AgentKind];
  const ink = agentColor(agent, colors), mark = Math.round(size * 0.56);
  return (
    <View style={{ width: size, height: size, borderRadius: Math.round(size * 0.3), alignItems: "center", justifyContent: "center",
      backgroundColor: colors.avatar, borderWidth: 1, borderColor: colors.avatarLine }}>
      {glyph
        ? <Svg width={mark} height={mark} viewBox={glyph.viewBox}>{glyph.paths.map((d) => <Path key={d} d={d} fill={ink} />)}</Svg>
        : <Icon name="bot" size={mark} color={ink} />}
    </View>
  );
}
