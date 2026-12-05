use synchord_protocol::TurnOrigin;

/// Who authorized a prompt to start a turn. The optional journal origin is
/// presentation metadata and cannot authorize composer commands.
pub(crate) enum TurnSource {
    User,
    /// A typed user action whose adapter supplies a fixed native command.
    UserAction,
    Forwarded(Option<TurnOrigin>),
}

impl TurnSource {
    pub(crate) fn origin(&self) -> Option<&TurnOrigin> {
        match self {
            Self::User | Self::UserAction => None,
            Self::Forwarded(origin) => origin.as_ref(),
        }
    }

    pub(crate) fn allows_commands(&self) -> bool {
        matches!(self, Self::User | Self::UserAction)
    }
}

/// A CLI that parses commands in its text stream needs a prose prefix to
/// receive these messages as text. The transcript retains the original prompt.
pub(crate) fn forwarded_cli_text(prompt: &str) -> Option<String> {
    prompt
        .trim_start()
        .starts_with(['!', '/', '#'])
        .then(|| format!("Forwarded message:\n\n{prompt}"))
}
