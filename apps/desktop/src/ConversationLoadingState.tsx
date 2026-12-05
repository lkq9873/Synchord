import { useUiText } from "./locale";

export function ConversationLoadingState() {
  const text = useUiText().workbench;
  return (
    <div aria-live="polite" className="conversation-loading" role="status">
      <span className="conversation-loading-spinner" />
      <strong>{text.openingConversation}</strong>
      <small>{text.restoringTranscript}</small>
    </div>
  );
}
