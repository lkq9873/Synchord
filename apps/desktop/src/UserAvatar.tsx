import type { CSSProperties } from "react";

import { Icon } from "./Icon";
import { initials, type UserProfile } from "./userProfile";

/** The user's picture; else their name's initials; else a figure. */
export function UserAvatar({ profile, name, size = 30 }: { profile: UserProfile; name: string; size?: number }) {
  const letters = initials(name);
  return <span aria-hidden="true" className="user-avatar" style={{ "--user-avatar-size": `${size}px` } as CSSProperties}>
    {profile.avatar ? <img alt="" src={profile.avatar.dataUrl} /> : letters ? <b>{letters}</b> : <Icon name="user" size={Math.round(size * 0.62)} />}
  </span>;
}
