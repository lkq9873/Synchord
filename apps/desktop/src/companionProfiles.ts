import claudeAgentArt from "./assets/companion/art/claude-agent.webp";
import claudeAvatar from "./assets/companion/art/claude-avatar.webp";
import claudeArt from "./assets/companion/art/claude.webp";
import geminiAgentArt from "./assets/companion/art/gemini-agent.webp";
import geminiAvatar from "./assets/companion/art/gemini-avatar.webp";
import geminiArt from "./assets/companion/art/gemini.webp";
import gptAgentArt from "./assets/companion/art/gpt-agent.webp";
import gptAvatar from "./assets/companion/art/gpt-avatar.webp";
import gptArt from "./assets/companion/art/gpt.webp";
import grokAgentArt from "./assets/companion/art/grok-agent.webp";
import grokAvatar from "./assets/companion/art/grok-avatar.webp";
import grokArt from "./assets/companion/art/grok.webp";
import museAgentArt from "./assets/companion/art/muse-agent.webp";
import museAvatar from "./assets/companion/art/muse-avatar.webp";
import museArt from "./assets/companion/art/muse.webp";
import synchordAgentArt from "./assets/companion/art/synchord-agent.webp";
import synchordAvatar from "./assets/companion/art/synchord-avatar.webp";
import synchordArt from "./assets/companion/art/synchord.webp";
import type { ClipPet } from "./companionClips";
import type { Locale } from "./i18n";

/**
 * Who the companion picker shows: each
 * character's bust in a row, and for the one looked at her base art, her
 * name, and the same plain facts for each (how she looks is in the picture beside them): whose she is, how she is
 * obtained, that one by the button (i18n's `petBuiltIn` and
 * `companionPack.note`), and what she does, in the actions table beside her
 * (CompanionPicker.tsx), whose long-task row is hers. No lines of hers and no
 * persona. One whose clips are made is a companion to choose
 * (`pet`); the others are shown, marked as being made, so the art is seen
 * before her clips are. Synchord's own is Synchord-chan in English and
 * Synchordちゃん in Japanese (娘 is ちゃん, and chan).
 */
export interface CompanionProfile {
  id: "synchord" | "claude" | "gpt" | "gemini" | "grok" | "muse";
  pet?: ClipPet;
  name: Record<Locale, string>;
  /** Whose she is: Synchord's own, or inspired by an Agent and not its maker's. */
  line: Record<Locale, string>;
  /** What she does while a long task runs, as the actions table's long-task row says it. */
  longTask: Record<Locale, string>;
  art: string;
  /**
   * Her focused form's signature art (专注, Focused, 集中), shown by the
   * switch under her picture;
   * Synchord-chan's is drawn as 合奏.
   */
  agentArt?: string;
  /** Her bust, 160 pixels square, in the picker's row (the person's avatars). */
  avatar: string;
}

/** Every one of them 娘, -chan, ちゃん. */
const chan = (name: string): Record<Locale, string> => ({ en: `${name}-chan`, "zh-Hans": `${name} 娘`, ja: `${name}ちゃん` });

const inspiredBy = (agent: string): Record<Locale, string> => ({
  en: `Inspired by ${agent}. Unofficial and unaffiliated.`,
  "zh-Hans": `灵感来自 ${agent}，非官方、与原厂无关`,
  ja: `${agent} 着想の非公式キャラ（公式とは無関係）`,
});

/** `CHANGE_AFTER_MS` in words, for every one who changes into her focused form: the long-task row of the actions table. */
const CHANGES_ON_A_LONG_TASK: Record<Locale, string> = {
  en: "Focused after ~2 mins; relaxes when done",
  "zh-Hans": "运行约两分钟进入专注，完成后放松下来",
  ja: "約 2 分で集中し、終わるとひと息つきます",
};

export const COMPANION_PROFILES: readonly CompanionProfile[] = [
  {
    id: "synchord",
    pet: "synchord",
    name: chan("Synchord"),
    line: { en: "Original Synchord character, bundled with the app.", "zh-Hans": "Synchord 原创角色，随软件自带", ja: "Synchord のオリジナルキャラ（標準搭載）" },
    // She changes as the five do since her focus form (drawn as 合奏) came in, 2026-11-25.
    longTask: CHANGES_ON_A_LONG_TASK,
    art: synchordArt,
    agentArt: synchordAgentArt,
    avatar: synchordAvatar,
  },
  {
    id: "claude",
    pet: "claude",
    name: chan("Claude"),
    line: inspiredBy("Claude"),
    longTask: CHANGES_ON_A_LONG_TASK,
    art: claudeArt,
    agentArt: claudeAgentArt,
    avatar: claudeAvatar,
  },
  {
    id: "gpt",
    pet: "gpt",
    name: chan("GPT"),
    line: inspiredBy("GPT"),
    longTask: CHANGES_ON_A_LONG_TASK,
    art: gptArt,
    agentArt: gptAgentArt,
    avatar: gptAvatar,
  },
  {
    id: "gemini",
    pet: "gemini",
    name: chan("Gemini"),
    line: inspiredBy("Gemini"),
    longTask: CHANGES_ON_A_LONG_TASK,
    art: geminiArt,
    agentArt: geminiAgentArt,
    avatar: geminiAvatar,
  },
  {
    id: "grok",
    pet: "grok",
    name: chan("Grok"),
    line: inspiredBy("Grok"),
    longTask: CHANGES_ON_A_LONG_TASK,
    art: grokArt,
    agentArt: grokAgentArt,
    avatar: grokAvatar,
  },
  {
    id: "muse",
    pet: "muse",
    name: chan("Muse"),
    line: inspiredBy("Muse"),
    longTask: CHANGES_ON_A_LONG_TASK,
    art: museArt,
    agentArt: museAgentArt,
    avatar: museAvatar,
  },
];

/** The profile of a companion who can be chosen, if she has one. */
export function profileOfPet(pet: string): CompanionProfile | undefined {
  return COMPANION_PROFILES.find((profile) => profile.pet === pet);
}
