import { describe, expect, it } from "vitest";
import { asideAnchor, asideFrame, asideSide } from "./companionAside";

const AREA = { x: 0, y: 0, width: 1920, height: 1040 };

/** Her card beside her. */
describe("what goes beside the companion", () => {
  it("goes on the side of her screen with more room, the left where that is not known, and her window grows away from it", () => {
    expect(asideSide({ x: 1500, y: 400, width: 248, height: 420, area: AREA }, 124)).toBe("left");
    expect(asideSide({ x: 100, y: 400, width: 248, height: 420, area: AREA }, 124)).toBe("right");
    // On a second screen, to the first one's right.
    expect(asideSide({ x: 2000, y: 400, width: 248, height: 420, area: { ...AREA, x: 1920 } }, 124)).toBe("right");
    expect(asideSide(null, 124)).toBe("left");
    expect(asideAnchor("left")).toBe("bottom-right");
    expect(asideAnchor("right")).toBe("bottom-left");
  });

  it("stands as high as she is, its bottom no lower than her caption's", () => {
    // Her labels 420 tall, her middle 200 down them: a short card is centred on her.
    expect(asideFrame(200, 200, 420, 600)).toEqual({ top: 100, maxHeight: undefined, tail: 100 });
    // A tall one rises from her caption's bottom rather than going below it.
    expect(asideFrame(460, 200, 420, 600)).toEqual({ top: -40, maxHeight: undefined, tail: 240 });
    // Where the room is not known, the same.
    expect(asideFrame(460, 200, 420, undefined).top).toBe(-40);
    // Its pointer at her chest rather than her middle.
    expect(asideFrame(200, 200, 420, 600, 170).tail).toBe(70);
  });

  it("keeps below her screen's top, and is cut to the room there where it does not fit", () => {
    // 20 pixels over her labels: it may rise 12 past their top.
    expect(asideFrame(460, 200, 420, 20)).toEqual({ top: -12, maxHeight: 432, tail: 212 });
    // Her labels against the top: the card runs from the margin to her caption's bottom.
    expect(asideFrame(460, 200, 420, 0)).toEqual({ top: 8, maxHeight: 412, tail: 192 });
    // Its pointer stays on it: a line pushed down by the screen's top points up at her face from its corner.
    expect(asideFrame(60, 10, 420, 0).tail).toBe(14);
    expect(asideFrame(60, 410, 420, 600).tail).toBe(46);
  });
});
