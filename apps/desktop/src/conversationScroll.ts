export interface ScrollPosition {
  clientHeight: number;
  scrollHeight: number;
  scrollTop: number;
}

export function isNearConversationBottom(position: ScrollPosition, threshold = 72): boolean {
  return position.scrollHeight - position.scrollTop - position.clientHeight <= threshold;
}

/**
 * Whether the conversation follows its latest content after a scroll from
 * `previousTop`. A move up is the reader's, however small, and stops it: near
 * the bottom it used to go on, and each streamed chunk pulled the view back
 * down, so the scrollbar would not move. Content that shrank under the view
 * moves it up too, but leaves it at the very bottom, which still follows.
 */
export function followsAfterScroll(previousTop: number, position: ScrollPosition): boolean {
  const atBottom = position.scrollHeight - position.scrollTop - position.clientHeight <= 1;
  return atBottom || (position.scrollTop >= previousTop && isNearConversationBottom(position));
}
