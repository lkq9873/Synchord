import { useState } from "react";

import { MenuKeys } from "./ComposerCommandMenu";
import { useUiText } from "./locale";
import { useModalBehavior } from "./modalBehavior";
import { SLOT_NAME_MAX, SLOT_TEXT_MAX, slotKey, slotTitle, type PromptSlot, type PromptSlots } from "./promptSlots";

/** The id of a slot's row, for the composer's active descendant. */
export const presetOptionId = (listId: string, index: number) => `${listId}-preset-${index}`;

/**
 * `/presets` in the `/` menu: its ten slots in place of the commands. A filled one fills the box, to send as it is or
 * to change first; an empty one opens the editor; the keys 1 to 9 and 0
 * choose one at once, Esc goes back to the commands.
 */
export function PresetSlotsMenu({ slots, active, listId, onActivate, onChoose, onEdit }: {
  slots: PromptSlots;
  active: number;
  listId: string;
  onActivate: (index: number) => void;
  onChoose: (index: number) => void;
  onEdit: (index: number) => void;
}) {
  const text = useUiText().presets;
  const keys = useUiText().commandMenu.keys;
  return (
    <div className="command-menu preset-slots" onMouseDown={(event) => event.preventDefault()}>
      <div aria-label={text.title} className="command-menu-list" id={listId} role="listbox">
        <div aria-labelledby={`${listId}-presets`} className="command-menu-group" role="group">
          <div className="command-menu-group-label" id={`${listId}-presets`}><span>{text.title}</span></div>
          {slots.map((slot, index) => (
            <div aria-selected={index === active} className={`command-menu-row preset-slot${index === active ? " is-active" : ""}${slot ? "" : " is-empty"}`}
              id={presetOptionId(listId, index)} key={index} onClick={() => onChoose(index)} onMouseMove={() => { if (index !== active) onActivate(index); }} role="option">
              <span className="command-menu-name"><strong>{slotKey(index)} · {slot ? slotTitle(slot) : text.empty}</strong></span>
              <span className="command-menu-summary">{slot ? slot.text.trim().split("\n", 1)[0] : text.emptyHint}</span>
              {slot && <button aria-label={text.edit(slotKey(index))} className="preset-slot-edit" onClick={(event) => { event.stopPropagation(); onEdit(index); }} title={text.edit(slotKey(index))} type="button">{text.editShort}</button>}
            </div>
          ))}
        </div>
      </div>
      <div aria-live="polite" className="command-menu-detail">
        <div className="command-menu-usage"><code>/presets</code><span>{text.usage}</span></div>
      </div>
      <MenuKeys hints={[[["1", "0"], text.keys.choose], [["↑", "↓"], keys.move], [["Enter"], text.keys.fill], [["Esc"], text.keys.back]]} />
    </div>
  );
}

/**
 * A slot written or changed: a name of its own if wanted, and the words.
 * An empty one starts from the last message sent in this conversation, the
 * one most often worth keeping; the box itself holds `/presets` then.
 */
export function PresetEditor({ index, slot, start, onSave, onDelete, onClose }: {
  index: number;
  slot: PromptSlot | null;
  /** The words an empty slot starts from. */
  start: string;
  onSave: (slot: PromptSlot) => void;
  onDelete: () => void;
  onClose: () => void;
}) {
  const text = useUiText().presets;
  const dialogRef = useModalBehavior(true, onClose);
  const [name, setName] = useState(slot?.name ?? "");
  const [words, setWords] = useState(slot?.text ?? start.slice(0, SLOT_TEXT_MAX));
  const save = () => { if (words.trim()) onSave({ name: name.trim(), text: words }); };
  return (
    <div className="dialog-backdrop" role="presentation" onClick={onClose}>
      <div aria-labelledby="preset-editor-title" aria-modal="true" className="rewind-dialog preset-editor" ref={dialogRef} role="dialog" tabIndex={-1} onClick={(event) => event.stopPropagation()}>
        <h2 id="preset-editor-title">{text.editorTitle(slotKey(index))}</h2>
        {!slot && start && <p className="rewind-note">{text.fromLast}</p>}
        <label className="settings-field">{text.name}<input maxLength={SLOT_NAME_MAX} onChange={(event) => setName(event.target.value.replace(/[\u0000-\u001f\u007f]/g, ""))} placeholder={text.namePlaceholder} value={name} /></label>
        <label className="settings-field">{text.words}<textarea aria-label={text.words} maxLength={SLOT_TEXT_MAX} onChange={(event) => setWords(event.target.value)} onKeyDown={(event) => { if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) { event.preventDefault(); save(); } }} rows={8} value={words} /></label>
        <div className="rewind-actions">
          {slot && <button className="button danger" onClick={onDelete} type="button">{text.delete}</button>}
          <button className="button ghost" onClick={onClose} type="button">{text.cancel}</button>
          <button className="button primary" disabled={!words.trim()} onClick={save} type="button">{text.save}</button>
        </div>
      </div>
    </div>
  );
}
