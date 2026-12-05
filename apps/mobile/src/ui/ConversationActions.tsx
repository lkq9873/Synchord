import { useState } from "react";
import type { PhoneConnection } from "../../../../packages/phone-client/connection";
import type { PhoneForms } from "../../../../packages/phone-client/forms";
import type { PhoneSessionSummary } from "../../../desktop/src/phoneContract";
import { Button, Confirm, Field, Group, Input, Row, Sheet } from "./kit";
import { CommandStatus, Note } from "./shell";
import { useStrings } from "./strings";

/**
 * What a person can do with a conversation from the phone, as the desktop's
 * list does it:
 * favourite it, rename it, archive it, delete it. Each is a command of the
 * desktop's ledger, with its outcome said under it.
 */
export function ConversationActions({ client, forms, active, session, visible, onClose, onDeleted }: {
  client: PhoneConnection; forms: PhoneForms; active: boolean; session: PhoneSessionSummary;
  visible: boolean; onClose(): void; onDeleted?(): void;
}) {
  const strings = useStrings(), text = strings.manage;
  const [renaming, setRenaming] = useState(false);
  const [name, setName] = useState("");
  const [confirming, setConfirming] = useState(false);
  const title = session.title || strings.common.untitled;
  const supported = client.snapshot().features?.includes("manage") ?? false;
  const key = (what: string) => `manage:${what}:${session.sessionId}`;
  const busy = (what: string) => forms.locked(key(what));
  // A press after a confirmed result is a new intent, not a retry of the old one.
  const run = (what: string, prepare: Parameters<PhoneForms["submit"]>[1], after?: () => void) => {
    try { if (!busy(what)) forms.reset(key(what)); } catch { return; }
    void forms.submit(key(what), prepare).then(() => after?.(), () => undefined);
  };

  return (
    <>
      <Sheet visible={visible && !renaming} title={title} onClose={onClose} closeLabel={strings.common.close}>
        {!supported && <Note icon="info">{text.unavailable}</Note>}
        <Group>
          <Row first icon="star" title={session.favorite ? text.unfavorite : text.favorite} disabled={!active || !supported || busy("favorite")}
            onPress={() => run("favorite", () => client.actions.prepareFavorite(session.sessionId, !session.favorite), onClose)} />
          <Row icon="pencil" title={text.rename} disabled={!active || !supported || busy("rename")}
            onPress={() => { setName(session.title); setRenaming(true); }} />
          <Row icon="archive" title={session.archived ? text.unarchive : text.archive} disabled={!active || !supported || busy("archive")}
            onPress={() => run("archive", () => client.actions.prepareArchive(session.sessionId, !session.archived), onClose)} />
          <Row icon="trash" danger title={text.delete} disabled={!active || !supported || busy("delete")} onPress={() => setConfirming(true)} />
        </Group>
        {(["favorite", "rename", "archive", "delete"] as const).map((what) => <CommandStatus key={what} formKey={key(what)} forms={forms} active={active} />)}
      </Sheet>
      <Sheet visible={visible && renaming} title={text.renameTitle} onClose={() => setRenaming(false)} closeLabel={strings.common.close}
        footer={<Button variant="primary" label={text.save} disabled={!active || !name.trim() || busy("rename")}
          onPress={() => run("rename", () => client.actions.prepareRename(session.sessionId, name), () => { setRenaming(false); onClose(); })} />}>
        <Field label={text.name}>
          <Input accessibilityLabel={text.name} value={name} onChangeText={setName} autoFocus maxLength={200} returnKeyType="done" />
        </Field>
        <CommandStatus formKey={key("rename")} forms={forms} active={active} />
      </Sheet>
      <Confirm visible={visible && confirming} title={text.deleteTitle} body={text.deleteBody(title)} danger confirmLabel={text.delete} cancelLabel={strings.common.cancel}
        busy={busy("delete")} onCancel={() => setConfirming(false)}
        onConfirm={() => run("delete", () => client.actions.prepareDelete(session.sessionId), () => { setConfirming(false); onClose(); onDeleted?.(); })} />
    </>
  );
}
