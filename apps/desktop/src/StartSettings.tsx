import type { ReactNode } from "react";

import { Icon } from "./Icon";
import { useUiText } from "./locale";

/**
 * One choice an Agent starts with: a row of its own in the panel beside the Agent in the Agent
 * menu, its name on the left and what it is on the right; its options open in
 * a block beside that row on a click. One changed from its default is also a
 * tag under the box, whose × puts it back.
 */
export interface StartSetting {
  id: string;
  name: string;
  /** What it is now, said in its row. */
  value: string;
  /** Changed from its default, said on its tag under the box. */
  tag?: string;
  /** Back to its default, from the tag's ×. */
  reset?: () => void;
  /**
   * Its options. `done` closes the menu, for a dialog that opens from one
   * (a prompt written, tools limited, a folder chosen); `chosen` follows a
   * choice: the block closes, the menu stays open on the row for the next.
   */
  render: (done: () => void, chosen: () => void) => ReactNode;
}

/** The changed ones, under the box: each says what it is and goes back to its default with its ×. */
export function StartSettingTags({ settings, disabled }: { settings: readonly StartSetting[]; disabled?: boolean }) {
  const text = useUiText().workbench;
  const changed = settings.filter((setting) => setting.tag);
  if (changed.length === 0) return null;
  return <div aria-label={text.changedStartSettings} className="start-setting-tags" role="group">
    {changed.map((setting) => {
      const about = text.startSettingAbout(setting.name, setting.value);
      return <span className="start-setting-tag" data-setting={setting.id} key={setting.id} title={about}>
        <span>{setting.tag}</span>
        {setting.reset && <button aria-label={text.resetStartSetting(setting.name)} disabled={disabled} onClick={setting.reset} title={text.resetStartSetting(setting.name)} type="button">
          <Icon name="close" size={11} />
        </button>}
      </span>;
    })}
  </div>;
}
