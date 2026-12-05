import type { ReactNode } from "react";
type Props = Record<string, any> & { children?: ReactNode };
// Shapes render as real SVG elements so icons are present but carry no text.
const Svg = ({ children, width, height, viewBox }: Props) => <svg width={width} height={height} viewBox={viewBox} aria-hidden="true">{children}</svg>;
export default Svg;
export const Path = ({ d, fill }: Props) => <path d={d} fill={fill} />;
export const Circle = ({ cx, cy, r, fill }: Props) => <circle cx={cx} cy={cy} r={r} fill={fill} />;
export const Rect = ({ x, y, width, height, rx, fill }: Props) => <rect x={x} y={y} width={width} height={height} rx={rx} fill={fill} />;
export const Line = ({ x1, y1, x2, y2 }: Props) => <line x1={x1} y1={y1} x2={x2} y2={y2} />;
export const Polyline = ({ points }: Props) => <polyline points={points} />;
