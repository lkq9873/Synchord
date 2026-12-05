//! Which of Grok Build's prompts each turn of a conversation is, and what
//! Synchord sends Grok for a turn.
//!
//! Grok keeps one prompt per message it took, and names them by index in
//! `_x.ai/rewind/points` (`prompt_index` from 0, each with a `prompt_preview`
//! of its first line); its fork (`_x.ai/session/fork`) and rewind
//! (`_x.ai/rewind/execute`) cut at an index. Synchord's turns do not count
//! alike: a command Synchord answers and `/goal` make no prompt, `/loop`,
//! `/imagine` and `/imagine-video` make one in Grok's own words, and a turn
//! begun by Grok or by Synchord for a team or review makes one whatever it
//! says. Turns are matched to prompts from the newest back, each as what it
//! sent, so that a prompt Grok holds from before Synchord's turns (a session
//! opened from Grok's own history) does not shift the count; a turn that does
//! not match refuses rather than cutting at a guessed index.

use serde_json::Value;

use crate::session::{ForkTurn, slash_command_name};

const NOT_LINED_UP: &str =
    "Grok Build's prompt history does not line up with this conversation at this turn.";

/// `/imagine <description>`, as Grok's own interface sends it (1.0.46, read
/// from what its TUI sent a loopback model).
fn imagine(description: &str) -> String {
    format!(
        "Call the image_gen tool immediately, passing the user's prompt below verbatim — do not rewrite, embellish, or expand it. After the tool completes, briefly acknowledge and mention where the image was saved.\n\nPrompt: {description}"
    )
}

/// `/imagine-video <description>`, likewise.
fn imagine_video(description: &str) -> String {
    format!("{IMAGINE_VIDEO}\n\nUser prompt: {description}")
}

const IMAGINE_VIDEO: &str = r#"# Imagine Video

Video starts from an image — there is no text-to-video tool. Default to `image_to_video`; use `reference_to_video` when the user explicitly asks for it, a shot genuinely needs multiple reference images, or the subject should speak in a specific preset voice (`voices`).

If a video tool fails with a zero-data-retention (ZDR) storage error, relay that error verbatim and stop the workflow — do not generate more source images or retry.

## Default: single clip

Unless the user asks for a long video, multiple scenes, or a multi-shot sequence, generate **one** video:

1. Create a source image with `image_gen` that stages the first frame (composition, subject, lighting).
2. Call `image_to_video` with that image and a short prompt describing the motion or camera move (1–2 sentences, present tense).
3. After the tool completes, mention the saved file path so the user can find it.

## Longer / multi-shot videos

When the user requests a longer video, multiple scenes, or a narrative sequence:

1. **Plan the story as shots** — break the idea into distinct shots, one beat each.
2. **Favor frequent, short shots** — prefer more 6s clips over fewer long ones; more cuts keep it dynamic.
3. **Create each shot's source image** with `image_gen` (or `image_edit` to combine references), keeping characters and settings consistent across shots.
4. **Animate each shot with `image_to_video`** — the source image becomes frame 1.
5. **Assemble with FFmpeg** using stream copy (`ffmpeg -f concat ... -c copy` — never re-encode). Keep every shot at the same resolution and frame rate so the concat works. After assembly, mention the final output path.

## Shot guidance

- **Prompt-craft:** one short, vivid moment in present tense with a clear camera movement, in 1–2 sentences.
- **Minimal but interesting:** one clear subject, one simple motion or camera move per shot. Avoid complex multi-action animation; make the shot compelling through composition, lighting, and a strong moment.
- **Complex source image?** Intricate frames (busy geometry, fine detail, heavy reflections) warp when animated. Keep the subject fixed and move only the camera (slow push-in, orbit, or parallax), or break into simpler shots. For new shots, generate a simpler, animation-friendly base image rather than animating a busy one.
- **`image_to_video` animates from frame 1** — stage the first frame with `image_gen`/`image_edit` before animating.
- **Aspect ratio:** set it on the source image (`image_gen` `aspect_ratio`); don't re-crop an existing video.
- **Duration:** 6s or 10s only (prefer 6s); round to the nearest. `reference_to_video` accepts 1–15s.
- **Speaking subjects:** to give a subject a voice, use `reference_to_video` with `voices` (up to 3 preset voice identifiers, e.g. "ara", "eve") and tag them in the prompt as `<AUDIO_0>`…; combine with reference `images` tagged `<IMAGE_0>`… for a consistent character.
- **Real people:** reference-first — drive the video from a verified reference image; never animate a named person without one.
- Don't loop the same clip unless asked."#;

/// What Grok is sent for a `/imagine` or `/imagine-video` prompt, as its own
/// interface sends it; `Err` names the usage when the description is missing.
/// `None` for any other prompt.
pub(super) fn imagine_prompt(prompt: &str) -> Option<Result<String, &'static str>> {
    let command = slash_command_name(prompt)?;
    let description = prompt.trim_start()[1 + command.len()..].trim();
    if command.eq_ignore_ascii_case("imagine") {
        Some(if description.is_empty() {
            Err("Usage: /imagine <description>")
        } else {
            Ok(imagine(description))
        })
    } else if command.eq_ignore_ascii_case("imagine-video") {
        Some(if description.is_empty() {
            Err("Usage: /imagine-video <description>")
        } else {
            Ok(imagine_video(description))
        })
    } else {
        None
    }
}

/// Whether Grok's rewind picker shows `prompt` as `preview`: its first
/// non-empty line, a longer one cut to 57 characters and `...` (upstream
/// `rewind_preview.rs`; 1.0.46 counts characters, Chinese and accented text
/// measured 2026-10-05). Only that the line starts with what was kept is
/// relied on, not where Grok cut it.
pub(super) fn grok_shows(preview: Option<&str>, prompt: &str) -> bool {
    let first = prompt.lines().map(str::trim).find(|line| !line.is_empty());
    match (preview, first) {
        (None, None) => true,
        (Some(preview), Some(first)) => {
            preview == first
                || preview.strip_suffix("...").is_some_and(|kept| {
                    !kept.is_empty() && first.chars().count() > 60 && first.starts_with(kept)
                })
        }
        _ => false,
    }
}

/// What a turn left among Grok's prompts.
enum Sent {
    /// None: Synchord answered it, or it was `/goal`.
    Nothing,
    /// One, whatever it says: begun by Grok, or by Synchord in its own words.
    Any,
    /// `/loop`, which Grok rewrites (`# /loop -- schedule a recurring
    /// prompt`, or its usage when given nothing).
    Loop,
    Words(String),
}

fn sent(turn: &ForkTurn) -> Sent {
    if turn.answered_by_synchord() {
        return Sent::Nothing;
    }
    if turn.background {
        return Sent::Any;
    }
    if let Some(skill) = &turn.skill {
        return Sent::Words(if turn.prompt.is_empty() {
            format!("/{skill}")
        } else {
            format!("/{skill} {}", turn.prompt)
        });
    }
    match slash_command_name(&turn.prompt) {
        Some(command) if command.eq_ignore_ascii_case("goal") => Sent::Nothing,
        Some(command) if command.eq_ignore_ascii_case("loop") => Sent::Loop,
        _ => Sent::Words(match imagine_prompt(&turn.prompt) {
            Some(Ok(sent)) => sent,
            _ => turn.prompt.clone(),
        }),
    }
}

/// The prompt index of each of `turns` -- the newest turns of the
/// conversation, oldest first -- matched with Grok's prompts from the newest
/// back: `Some` for a turn that is one of them. Also how many prompts precede
/// the first of `turns`.
fn walk(points: &Value, turns: &[ForkTurn]) -> Result<(Vec<Option<u64>>, usize), String> {
    let mut points: Vec<(u64, Option<&str>)> = points
        .get("rewind_points")
        .and_then(Value::as_array)
        .ok_or("Grok Build did not report its prompt history.")?
        .iter()
        .filter_map(|point| {
            Some((
                point.get("prompt_index")?.as_u64()?,
                point.get("prompt_preview").and_then(Value::as_str),
            ))
        })
        .collect();
    points.sort_by_key(|(index, _)| *index);
    let mut before = points.len();
    let mut found = vec![None; turns.len()];
    for (at, turn) in turns.iter().enumerate().rev() {
        let expected = sent(turn);
        if matches!(expected, Sent::Nothing) {
            continue;
        }
        let Some(&(index, preview)) = before.checked_sub(1).map(|last| &points[last]) else {
            return Err(NOT_LINED_UP.to_owned());
        };
        let matched = match &expected {
            Sent::Nothing => unreachable!("passed over above"),
            Sent::Any => true,
            Sent::Loop => preview.is_some_and(|preview| {
                preview.starts_with("# /loop") || preview.starts_with("Usage: /loop")
            }),
            Sent::Words(words) => grok_shows(preview, words),
        };
        if !matched {
            return Err(NOT_LINED_UP.to_owned());
        }
        before -= 1;
        found[at] = Some(index);
    }
    Ok((found, before))
}

/// The prompt index a fork through `turns`' last keeps up to, inclusive;
/// `later` are the turns after it.
pub(super) fn fork_index(
    points: &Value,
    turns: &[ForkTurn],
    later: &[ForkTurn],
) -> Result<u64, String> {
    let cut = turns.last().ok_or("No turn to fork from.")?;
    let from_cut: Vec<ForkTurn> = std::iter::once(cut).chain(later).cloned().collect();
    let (found, before) = walk(points, &from_cut)
        .map_err(|error| format!("{error} Fork the whole conversation instead."))?;
    found[0]
        .or_else(|| before.checked_sub(1).map(|last| last as u64))
        .ok_or_else(|| "No Grok Build prompt precedes this point to fork from.".to_owned())
}

/// The prompt index of `turns`' first, to rewind to before it; `turns` run
/// from it to the newest.
pub(super) fn rewind_index(points: &Value, turns: &[ForkTurn]) -> Result<u64, String> {
    let (found, _) = walk(points, turns).map_err(|error| format!("{error} It was not rewound."))?;
    found.first().copied().flatten().ok_or_else(|| {
        "That message made no prompt in Grok Build's conversation (a command), so there is nothing to rewind to."
            .to_owned()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use synchord_protocol::TurnId;

    fn turn(prompt: &str) -> ForkTurn {
        ForkTurn {
            id: TurnId::new(),
            prompt: prompt.to_owned(),
            skill: None,
            stop_reason: Some("end_turn".to_owned()),
            background: false,
        }
    }

    #[test]
    fn grok_previews_match_the_first_line_however_it_was_cut() {
        assert!(grok_shows(
            Some("Fix the parser"),
            "\n  Fix the parser\nand more"
        ));
        assert!(!grok_shows(Some("Fix the parser"), "Fix the parser too"));
        assert!(grok_shows(
            Some(&format!("{}...", "x".repeat(57))),
            &"x".repeat(70)
        ));
        assert!(!grok_shows(Some(&"x".repeat(60)), &"x".repeat(70)));
        assert!(grok_shows(Some(&"y".repeat(60)), &"y".repeat(60)));
        let chinese = "修".repeat(70);
        assert!(grok_shows(
            Some(&format!("{}...", "修".repeat(57))),
            &chinese
        ));
        // Cut elsewhere, as by bytes.
        assert!(grok_shows(
            Some(&format!("{}...", "修".repeat(19))),
            &chinese
        ));
        assert!(!grok_shows(Some("修..."), "修"));
        assert!(grok_shows(None, "  \n "));
        assert!(!grok_shows(None, "Fix it"));
    }

    /// The points Grok 1.0.41 listed after `/goal help`, `/loop`, `/goal
    /// clear` and `/loop 60s C9-TICK`, and one more prompt.
    #[test]
    fn grok_forks_count_expanded_loops_and_skip_goal_commands() {
        let points = json!({"rewind_points": [
            {"prompt_index": 0, "prompt_preview": "Usage: /loop [interval] <prompt>"},
            {"prompt_index": 1, "prompt_preview": "# /loop -- schedule a recurring prompt"},
            {"prompt_index": 2, "prompt_preview": "check the build"}
        ]});
        let turns = [
            turn("/goal help"),
            turn("/loop"),
            turn("/goal clear"),
            turn("/loop 60s C9-TICK"),
            turn("check the build"),
        ];
        let fork = |through: usize| fork_index(&points, &turns[..=through], &turns[through + 1..]);
        assert_eq!(fork(1), Ok(0));
        assert_eq!(fork(2), Ok(0));
        assert_eq!(fork(3), Ok(1));
        assert_eq!(fork(4), Ok(2));
        // A goal alone leaves no prompt to fork from.
        assert!(fork(0).is_err());
        // A loop Grok did not expand does not line up.
        let unexpanded =
            json!({"rewind_points": [{"prompt_index": 0, "prompt_preview": "/loop 60s x"}]});
        assert!(fork_index(&unexpanded, &[turn("/loop 60s x")], &[]).is_err());
    }

    #[test]
    fn a_message_is_found_among_grok_prompts_by_its_words() {
        let points = json!({"rewind_points": [
            {"prompt_index": 0, "prompt_preview": "Typed in Grok before"},
            {"prompt_index": 1, "prompt_preview": "Fix it"},
            {"prompt_index": 2, "prompt_preview": "The user sent a message while you were working:"},
            {"prompt_index": 3, "prompt_preview": "Fix it"},
            {"prompt_index": 4, "prompt_preview": "Call the image_gen tool immediately, passing the user's p..."}
        ]});
        let mut begun = turn("");
        begun.background = true;
        let mut answered = turn("/context");
        answered.stop_reason = Some("client_command".to_owned());
        let turns = [
            turn("Fix it"),
            begun,
            turn("/goal pause"),
            turn("Fix it"),
            answered,
            turn("/imagine a red square"),
        ];
        let rewind = |from: usize| rewind_index(&points, &turns[from..]);
        assert_eq!(rewind(5), Ok(4));
        assert_eq!(rewind(3), Ok(3));
        assert_eq!(rewind(1), Ok(2));
        // The first "Fix it" is the second prompt: one came before Synchord's.
        assert_eq!(rewind(0), Ok(1));
        // A command made no prompt.
        assert!(rewind(2).unwrap_err().contains("made no prompt"));
        assert!(rewind(4).unwrap_err().contains("made no prompt"));
        // A prompt no turn here shows -- one sent elsewhere, after -- refuses.
        let elsewhere = json!({"rewind_points": [
            {"prompt_index": 0, "prompt_preview": "Fix it"},
            {"prompt_index": 1, "prompt_preview": "Typed in Grok after"}
        ]});
        assert!(
            rewind_index(&elsewhere, &turns[..1])
                .unwrap_err()
                .contains("does not line up")
        );
        assert!(rewind_index(&json!({}), &turns).is_err());
    }

    #[test]
    fn imagine_is_sent_as_grok_sends_it() {
        let Some(Ok(sent)) = imagine_prompt("/imagine  a red square ") else {
            panic!()
        };
        assert!(sent.starts_with("Call the image_gen tool immediately"));
        assert!(sent.ends_with("\n\nPrompt: a red square"));
        let Some(Ok(video)) = imagine_prompt("/imagine-video a red square spinning") else {
            panic!()
        };
        assert!(video.starts_with("# Imagine Video\n"));
        assert!(video.ends_with(
            "Don't loop the same clip unless asked.\n\nUser prompt: a red square spinning"
        ));
        assert_eq!(
            imagine_prompt("/imagine"),
            Some(Err("Usage: /imagine <description>"))
        );
        assert_eq!(
            imagine_prompt("/imagine-video  "),
            Some(Err("Usage: /imagine-video <description>"))
        );
        assert_eq!(imagine_prompt("/imaginex a"), None);
        assert_eq!(imagine_prompt("imagine a"), None);
    }

    #[test]
    fn shell_and_failed_client_commands_do_not_block_rewind_or_fork() {
        let points = json!({"rewind_points": [
            {"prompt_index": 0, "prompt_preview": "first"},
            {"prompt_index": 1, "prompt_preview": "second"}
        ]});
        let make = |prompt: &str, stop_reason: &str| {
            let mut t = turn(prompt);
            t.stop_reason = Some(stop_reason.to_owned());
            t
        };
        let turns = [
            turn("first"),
            make("! true", "synchord_user_shell"),
            make("! false", "shell_failed"),
            make("! rm -rf /", "shell_approval_refused"),
            make("! sleep 10", "shell_cancelled"),
            make("/usage", "client_command_failed"),
            make("/context", "protocol_error"),
            turn("second"),
        ];
        assert_eq!(rewind_index(&points, &turns[0..]), Ok(0));
        assert_eq!(rewind_index(&points, &turns[7..]), Ok(1));
        assert_eq!(fork_index(&points, &turns[..=0], &turns[1..]), Ok(0));
        assert_eq!(fork_index(&points, &turns[..=5], &turns[6..]), Ok(0));
        assert_eq!(fork_index(&points, &turns[..=7], &[]), Ok(1));
    }
}
