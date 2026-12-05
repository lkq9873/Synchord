//! Redact credential-shaped text while preserving line breaks and indentation.
const REDACTED: &str = "[redacted]";

fn is_private_key_start(line: &str) -> bool {
    line.contains("-----BEGIN ") && line.contains("PRIVATE KEY")
}

fn is_private_key_end(line: &str) -> bool {
    line.contains("-----END ") && line.contains("PRIVATE KEY")
}

pub(super) fn text(input: &str) -> String {
    let lines: Vec<&str> = input.split_inclusive('\n').collect();
    let mut output = String::with_capacity(input.len());
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index];
        if is_private_key_start(line) {
            // Only swallow up to a matching END in the same block: a heading
            // quoted alone (an error, an explanation) must not take what
            // follows with it.
            let mut end_at = None;
            if is_private_key_end(line) {
                end_at = Some(index);
            } else {
                for (next, following) in lines.iter().enumerate().skip(index + 1) {
                    if following.starts_with("## ") || is_private_key_start(following) {
                        break;
                    }
                    if is_private_key_end(following) {
                        end_at = Some(next);
                        break;
                    }
                }
            }
            output.push_str("[redacted private key]");
            if line.ends_with('\n') {
                output.push('\n');
            }
            index = end_at.map_or(index + 1, |end| end + 1);
            continue;
        }
        let (content, newline) = match line.strip_suffix('\n') {
            Some(stripped) => match stripped.strip_suffix('\r') {
                Some(cr_stripped) => (cr_stripped, "\r\n"),
                None => (stripped, "\n"),
            },
            None => (line, ""),
        };
        output.push_str(&redact_line(content));
        output.push_str(newline);
        index += 1;
    }
    output
}

fn redact_line(content: &str) -> String {
    let line = url_credentials(content);
    let line = bearer_tokens(&line);
    let line = command_credentials(&line);
    let line = phrase_labels(&line);
    let line = xml_values(&line);
    let line = labeled_values(&line);
    known_tokens(&line)
}

fn bearer_tokens(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut out = String::new();
    let mut copied = 0;
    let mut cursor = 0;
    while cursor + 6 <= bytes.len() {
        let is_bearer = bytes[cursor..cursor + 6].eq_ignore_ascii_case(b"bearer")
            && (cursor == 0 || !key_byte(bytes[cursor - 1]))
            && (cursor + 6 >= bytes.len() || !key_byte(bytes[cursor + 6]));
        if !is_bearer {
            cursor += 1;
            continue;
        }
        let mut value = cursor + 6;
        while value < bytes.len() && whitespace(bytes[value]) {
            value += 1;
        }
        if value >= bytes.len() {
            break;
        }
        let mut end = value;
        while end < bytes.len()
            && !bytes[end].is_ascii_whitespace()
            && !matches!(bytes[end], b'"' | b'\'' | b',' | b';' | b')' | b']' | b'}')
        {
            end += 1;
        }
        if end <= value {
            cursor = value;
            continue;
        }
        out.push_str(&line[copied..value]);
        out.push_str(REDACTED);
        copied = end;
        cursor = end;
    }
    out.push_str(&line[copied..]);
    out
}

fn command_credentials(line: &str) -> String {
    let bytes = line.as_bytes();
    let lower = line.to_ascii_lowercase();
    let wants_separate_p = lower.contains("sshpass") || lower.contains("mysql");
    let mut out = String::new();
    let mut copied = 0;
    let mut cursor = 0;
    while cursor < bytes.len() {
        // `-u user:password`
        if cursor + 2 <= bytes.len()
            && &bytes[cursor..cursor + 2] == b"-u"
            && (cursor == 0 || bytes[cursor - 1].is_ascii_whitespace())
            && cursor + 2 < bytes.len()
            && bytes[cursor + 2].is_ascii_whitespace()
        {
            let mut value = cursor + 2;
            while value < bytes.len() && whitespace(bytes[value]) {
                value += 1;
            }
            let (token_end, inner_start, inner_end) = quoted_or_token(bytes, value);
            if let Some(colon) = line[inner_start..inner_end].find(':') {
                let secret_start = inner_start + colon + 1;
                if secret_start < inner_end {
                    out.push_str(&line[copied..secret_start]);
                    out.push_str(REDACTED);
                    copied = inner_end;
                    cursor = token_end;
                    continue;
                }
            }
            cursor = token_end.max(cursor + 2);
            continue;
        }
        // `-p<password>` attached
        if cursor + 2 <= bytes.len()
            && &bytes[cursor..cursor + 2] == b"-p"
            && (cursor == 0 || bytes[cursor - 1].is_ascii_whitespace())
            && cursor + 2 < bytes.len()
            && !bytes[cursor + 2].is_ascii_whitespace()
            && bytes[cursor + 2] != b'='
        {
            let mut end = cursor + 2;
            while end < bytes.len()
                && !bytes[end].is_ascii_whitespace()
                && !matches!(bytes[end], b'"' | b'\'' | b';' | b')')
            {
                end += 1;
            }
            let attached = &line[cursor + 2..end];
            let is_port = !attached.is_empty()
                && attached
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || byte == b':');
            if end > cursor + 2 && !is_port {
                out.push_str(&line[copied..cursor + 2]);
                out.push_str(REDACTED);
                copied = end;
                cursor = end;
                continue;
            }
            cursor += 2;
            continue;
        }
        // `-p <password>` as sshpass and mysql take it
        if wants_separate_p
            && cursor + 2 <= bytes.len()
            && &bytes[cursor..cursor + 2] == b"-p"
            && (cursor == 0 || bytes[cursor - 1].is_ascii_whitespace())
            && cursor + 2 < bytes.len()
            && bytes[cursor + 2].is_ascii_whitespace()
        {
            let mut value = cursor + 2;
            while value < bytes.len() && whitespace(bytes[value]) {
                value += 1;
            }
            let (token_end, inner_start, inner_end) = quoted_or_token(bytes, value);
            if inner_end > inner_start {
                out.push_str(&line[copied..inner_start]);
                out.push_str(REDACTED);
                copied = inner_end;
                cursor = token_end;
                continue;
            }
            cursor += 2;
            continue;
        }
        cursor += 1;
    }
    out.push_str(&line[copied..]);
    out
}

/// The span of the token at `start`, and the span inside any quotes around it.
fn quoted_or_token(bytes: &[u8], start: usize) -> (usize, usize, usize) {
    if start < bytes.len() && matches!(bytes[start], b'"' | b'\'') {
        let end = quoted_end(bytes, start, bytes[start]);
        let inner_end = if end > start + 1 && bytes[end - 1] == bytes[start] {
            end - 1
        } else {
            end
        };
        (end, start + 1, inner_end)
    } else {
        let mut end = start;
        while end < bytes.len()
            && !bytes[end].is_ascii_whitespace()
            && !matches!(bytes[end], b';' | b',' | b')')
        {
            end += 1;
        }
        (end, start, end)
    }
}

fn phrase_labels(line: &str) -> String {
    let mut result = line.to_owned();
    // Two-word English labels and the Chinese and Japanese words for one.
    const PHRASES: &[&str] = &[
        "API Key",
        "Secret Key",
        "Access Key",
        "Private Key",
        "Encryption Key",
        "Client Secret",
        "Auth Token",
        "密码",
        "密碼",
        "口令",
        "密钥",
        "密鑰",
        "パスワード",
    ];
    for phrase in PHRASES {
        result = redact_after_label(&result, phrase);
    }
    result
}

fn redact_after_label(line: &str, label: &str) -> String {
    let lower_line = line.to_lowercase();
    let lower_label = label.to_lowercase();
    let mut out = String::new();
    let mut copied = 0;
    let mut search_from = 0;
    // Byte offsets in the lowered copy line up with the original's for the
    // labels sought here: ASCII phrases fold in place, and the CJK labels
    // have no case to fold.
    while let Some(found) = lower_line[search_from..].find(&lower_label) {
        let start = search_from + found;
        let after = start + lower_label.len();
        let bytes = line.as_bytes();
        let mut value = after;
        while value < bytes.len() && whitespace(bytes[value]) {
            value += 1;
        }
        // Markdown around the label, then its colon (either width) or equals.
        while value < bytes.len() && matches!(bytes[value], b'*' | b'`') {
            value += 1;
        }
        let rest = &line[value..];
        if let Some(stripped) = rest.strip_prefix('：').or_else(|| rest.strip_prefix(':')) {
            value += rest.len() - stripped.len();
        } else if rest.starts_with('=') {
            value += 1;
        } else {
            search_from = after;
            continue;
        }
        while value < bytes.len() && whitespace(bytes[value]) {
            value += 1;
        }
        while value < bytes.len() && matches!(bytes[value], b'*' | b'`') {
            value += 1;
        }
        if value >= bytes.len() {
            search_from = after;
            continue;
        }
        let end = value_end(bytes, value);
        if end <= value {
            search_from = after;
            continue;
        }
        out.push_str(&line[copied..value]);
        out.push_str(REDACTED);
        copied = end;
        search_from = end;
    }
    out.push_str(&line[copied..]);
    out
}

fn xml_values(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut out = String::new();
    let mut copied = 0;
    let mut cursor = 0;
    while cursor < bytes.len() {
        if bytes[cursor] != b'<' {
            cursor += 1;
            continue;
        }
        let Some(tag_end) = line[cursor..].find('>').map(|at| cursor + at) else {
            break;
        };
        let tag = line[cursor + 1..tag_end].trim();
        if tag.starts_with('/') || !sensitive_label(tag) {
            cursor = tag_end + 1;
            continue;
        }
        let value = tag_end + 1;
        let Some(close) = line[value..].find("</").map(|at| value + at) else {
            cursor = tag_end + 1;
            continue;
        };
        if close <= value {
            cursor = tag_end + 1;
            continue;
        }
        out.push_str(&line[copied..value]);
        out.push_str(REDACTED);
        copied = close;
        cursor = close;
    }
    out.push_str(&line[copied..]);
    out
}

/// The end of an unquoted labelled value: the line's end, a query string's
/// next parameter, a closing tag or quote, or its statement's semicolon.
fn value_end(bytes: &[u8], value: usize) -> usize {
    if value < bytes.len() && matches!(bytes[value], b'"' | b'\'') {
        return quoted_end(bytes, value, bytes[value]);
    }
    let mut end = bytes.len();
    while end > value && whitespace(bytes[end - 1]) {
        end -= 1;
    }
    let mut at = value;
    while at < end {
        if bytes[at] == b'&' {
            let mut next = at + 1;
            while next < end && key_byte(bytes[next]) {
                next += 1;
            }
            if next > at + 1 && next < end && bytes[next] == b'=' {
                end = at;
                break;
            }
        }
        if matches!(bytes[at], b'"' | b'\'') || bytes[at] == b';' {
            end = at;
            break;
        }
        if bytes[at] == b'<' && at + 1 < end && bytes[at + 1] == b'/' {
            end = at;
            break;
        }
        at += 1;
    }
    while end > value && matches!(bytes[end - 1], b')' | b']' | b'}' | b'>' | b',') {
        end -= 1;
    }
    end
}

fn url_credentials(mut line: &str) -> String {
    let mut out = String::new();
    while let Some(scheme) = line.find("://") {
        let start = scheme + 3;
        let after = &line[start..];
        let end = after
            .find(|ch: char| {
                matches!(ch, '/' | '?' | '#' | '\'' | '"' | '>' | ')') || ch.is_whitespace()
            })
            .unwrap_or(after.len());
        out.push_str(&line[..start]);
        let (authority, rest) = after.split_at(end);
        out.push_str(
            authority
                .rsplit_once('@')
                .map_or(authority, |(_, host)| host),
        );
        line = rest;
    }
    out.push_str(line);
    out
}

fn key_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')
}

fn sensitive_label(key: &str) -> bool {
    let normalized = key.replace(['-', '_'], "").to_ascii_lowercase();
    if matches!(
        normalized.as_str(),
        "authorization"
            | "proxyauthorization"
            | "cookie"
            | "setcookie"
            | "token"
            | "secret"
            | "credential"
            | "credentials"
            | "passwd"
            | "passphrase"
            | "pwd"
            | "awsaccesskeyid"
            | "awssecretaccesskey"
            | "sshprivatekey"
            | "privatekey"
    ) {
        return true;
    }
    if [
        "apikey",
        "apitoken",
        "accesstoken",
        "refreshtoken",
        "authtoken",
        "sessiontoken",
        "password",
        "passphrase",
        "clientsecret",
        "signingsecret",
        "webhooksecret",
        "bottoken",
    ]
    .iter()
    .any(|suffix| normalized.ends_with(suffix))
    {
        return true;
    }
    // `*_KEY`, `*_PASS` and their camelCase kin (`SECRET_KEY`, `DB_PASS`,
    // `secretKey`): a separator or a capital marks the suffix off from a
    // word that merely ends the same way, as `monkey` does.
    let marked = key.contains(['_', '-']) || key.chars().any(|ch| ch.is_ascii_uppercase());
    marked
        && (normalized.ends_with("key") && normalized.len() > 3
            || normalized.ends_with("pass") && normalized.len() > 4
            || normalized.ends_with("token") && normalized.len() > 5
            || normalized.ends_with("secret") && normalized.len() > 6)
}

fn is_type_name(word: &str) -> bool {
    const PRIMITIVES: &[&str] = &[
        "string", "str", "number", "boolean", "bool", "int", "integer", "float", "double",
        "decimal", "char", "byte", "bytes", "long", "short", "object", "any", "unknown", "void",
        "date",
    ];
    PRIMITIVES.contains(&word.to_ascii_lowercase().as_str())
        || word.contains('<')
        || word.ends_with("[]")
        || (word.len() > 1
            && word
                .chars()
                .next()
                .is_some_and(|ch| ch.is_ascii_uppercase())
            && word.chars().all(|ch| ch.is_ascii_alphabetic()))
}

fn whitespace(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\r')
}

fn labeled_values(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut out = String::new();
    let mut copied = 0;
    let mut cursor = 0;
    while cursor < bytes.len() {
        if !key_byte(bytes[cursor]) {
            cursor += 1;
            continue;
        }
        let start = cursor;
        while cursor < bytes.len() && key_byte(bytes[cursor]) {
            cursor += 1;
        }
        let key = &line[start..cursor];
        if !sensitive_label(key) {
            continue;
        }
        // What wraps the label (Markdown `*` and backticks, the quotes of a
        // PHP or JSON key) is not part of the assignment that follows it.
        let mut at = cursor;
        while at < bytes.len() && matches!(bytes[at], b'*' | b'`' | b'"' | b'\'') {
            at += 1;
        }
        let spaced_from = at;
        while at < bytes.len() && whitespace(bytes[at]) {
            at += 1;
        }
        let had_space = at > spaced_from;
        while at < bytes.len() && matches!(bytes[at], b'*' | b'`') {
            at += 1;
        }
        let mut value = None;
        if at < bytes.len() && bytes[at] == b':' {
            if at + 1 < bytes.len() && bytes[at + 1] == b'=' {
                // `password := "…"` (Go).
                let mut next = at + 2;
                while next < bytes.len() && whitespace(bytes[next]) {
                    next += 1;
                }
                while next < bytes.len() && matches!(bytes[next], b'*' | b'`') {
                    next += 1;
                }
                while next < bytes.len() && whitespace(bytes[next]) {
                    next += 1;
                }
                value = Some(next);
            } else {
                let mut next = at + 1;
                while next < bytes.len() && whitespace(bytes[next]) {
                    next += 1;
                }
                while next < bytes.len() && matches!(bytes[next], b'*' | b'`') {
                    next += 1;
                }
                while next < bytes.len() && whitespace(bytes[next]) {
                    next += 1;
                }
                // `: <type> = <value>` names its value after the type; a
                // bare type with no `=` after it is an annotation, and the
                // name it annotates is not a credential.
                let word_end = {
                    let mut end = next;
                    while end < bytes.len()
                        && (key_byte(bytes[end])
                            || matches!(bytes[end], b'.' | b'<' | b'>' | b'[' | b']' | b'|'))
                    {
                        end += 1;
                    }
                    end
                };
                let word = &line[next..word_end];
                let mut after_word = word_end;
                while after_word < bytes.len() && whitespace(bytes[after_word]) {
                    after_word += 1;
                }
                if after_word < bytes.len()
                    && bytes[after_word] == b'='
                    && !(after_word + 1 < bytes.len() && bytes[after_word + 1] == b'=')
                    && !word.is_empty()
                {
                    let mut next_value = after_word + 1;
                    while next_value < bytes.len() && whitespace(bytes[next_value]) {
                        next_value += 1;
                    }
                    while next_value < bytes.len() && matches!(bytes[next_value], b'*' | b'`') {
                        next_value += 1;
                    }
                    value = Some(next_value);
                } else if !word.is_empty()
                    && is_type_name(word)
                    && (after_word >= bytes.len()
                        || matches!(bytes[after_word], b';' | b',' | b'}' | b')' | b'|'))
                {
                    value = None;
                } else {
                    value = Some(next);
                }
            }
        } else if at < bytes.len() && bytes[at] == b'=' {
            // `=` alone, or the `=>` of PHP and Ruby hashes.
            let mut next = at + 1;
            if next < bytes.len() && bytes[next] == b'>' {
                next += 1;
            }
            while next < bytes.len() && whitespace(bytes[next]) {
                next += 1;
            }
            while next < bytes.len() && matches!(bytes[next], b'*' | b'`') {
                next += 1;
            }
            value = Some(next);
        } else if at < bytes.len() && bytes[at] == b',' {
            // A function's next string argument: `define('DB_PASSWORD', '…')`.
            let mut next = at + 1;
            while next < bytes.len() && whitespace(bytes[next]) {
                next += 1;
            }
            if next < bytes.len() && matches!(bytes[next], b'"' | b'\'') {
                value = Some(next);
            }
        } else if key.starts_with("--") && (had_space || at > cursor) {
            value = Some(at);
        } else if had_space
            && matches!(
                key.replace(['-', '_'], "").to_ascii_lowercase().as_str(),
                "password" | "passwd" | "pwd" | "token" | "secret" | "credential" | "credentials"
            )
        {
            // `.netrc` and its kin: `… password <value>` with no separator.
            value = Some(at);
        }
        let Some(value) = value else {
            continue;
        };
        if value >= bytes.len() {
            continue;
        }
        let end = value_end(bytes, value);
        if end <= value {
            continue;
        }
        out.push_str(&line[copied..value]);
        out.push_str(REDACTED);
        copied = end;
        cursor = end;
    }
    out.push_str(&line[copied..]);
    out
}

fn quoted_end(bytes: &[u8], start: usize, quote: u8) -> usize {
    let mut escaped = false;
    for (offset, &byte) in bytes[start + 1..].iter().enumerate() {
        if byte == b'\n' {
            return start + 1 + offset;
        }
        if !escaped && byte == quote {
            return start + 2 + offset;
        }
        escaped = !escaped && byte == b'\\';
    }
    bytes.len()
}

fn known_tokens(line: &str) -> String {
    let mut out = String::new();
    let mut start = 0;
    for (index, ch) in line.char_indices() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.') {
            continue;
        }
        let value = &line[start..index];
        out.push_str(if token(value) { REDACTED } else { value });
        out.push(ch);
        start = index + ch.len_utf8();
    }
    let value = &line[start..];
    out.push_str(if token(value) { REDACTED } else { value });
    out
}

fn token(value: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "sk-",
        "xai-",
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "ghr_",
        "github_pat_",
        "glpat-",
        "xoxb-",
        "xoxp-",
        "xoxa-",
        "xapp-",
        "AIza",
        "ya29.",
        "pypi-",
        "npm_",
        "hf_",
        "rk_live_",
        "pk_live_",
        "sk_live_",
    ];
    PREFIXES.iter().any(|prefix| {
        value.strip_prefix(prefix).is_some_and(|suffix| {
            // A word-segmented name (`hf_hub_download`, `$npm_package_version`)
            // is a name, not a credential: a token's tail is one random run.
            suffix.len() >= 8
                && !suffix.contains('_')
                && suffix
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.'))
        })
    }) || (value.len() == 20
        && (value.starts_with("AKIA") || value.starts_with("ASIA"))
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte.is_ascii_uppercase()))
        || (value.starts_with("eyJ") && value.split('.').count() == 3 && value.len() >= 24)
}

#[cfg(test)]
mod tests {
    #[test]
    fn redacts_tokens_and_labeled_values_without_flattening_markdown() {
        let redacted = super::text(concat!(
            "## Message\n\n",
            "  first line, then ghp_synthetic012345 and https://owner:pass@example.org/path?access_token=secret123&other=ok.\n",
            "  export ANTHROPIC_API_KEY=\"synthetic replacement test\"\n",
            "  curl -H 'Authorization: Bearer another-secret'\n",
            "{\"password\":\"quoted-secret\",\"note\":\"keep\"}\n",
            // A key's headers in two pieces, so no file of the repository holds one whole.
            "-----BEGIN OPENSSH ",
            "PRIVATE KEY-----\nprivate contents\n-----END OPENSSH ",
            "PRIVATE KEY-----\n",
            "  kept indentation\n",
        ));
        for original in [
            "ghp_synthetic012345",
            "owner:pass",
            "secret123",
            "synthetic replacement test",
            "another-secret",
            "quoted-secret",
            "private contents",
        ] {
            assert!(!redacted.contains(original), "{redacted}");
        }
        assert!(redacted.starts_with("## Message\n\n  first line"));
        assert!(redacted.contains("example.org/path?access_token=[redacted]&other=ok."));
        assert!(redacted.contains("\"note\":\"keep\""));
        assert!(redacted.ends_with("  kept indentation\n"));
    }

    /// Each line is a shape a coding conversation holds a credential in; the
    /// second string is the credential, which the export must not carry.
    /// These carry a label the redaction knows, and lose something else.
    const KNOWN_LABELS: &[(&str, &str)] = &[
        // An assistant's reply is Markdown: the label in bold.
        ("- **Password:** hunter2-bold-label", "hunter2-bold-label"),
        ("**Token**: tok-bold-word-0001", "tok-bold-word-0001"),
        ("`DB_PASSWORD`: code-label-0002", "code-label-0002"),
        // A recognized label whose value is not the next word.
        (
            "const apiKey: string = \"typed-assign-0003\";",
            "typed-assign-0003",
        ),
        ("password := \"go-assign-0004\"", "go-assign-0004"),
        ("'password' => 'php-arrow-0005',", "php-arrow-0005"),
        ("define('DB_PASSWORD', 'wp-define-0006');", "wp-define-0006"),
        ("Password: correct horse battery-0007", "horse battery-0007"),
        ("DB_PASSWORD=p@ss,tail-0008", "tail-0008"),
        (
            "machine example.org login me password netrc-0009",
            "netrc-0009",
        ),
        ("<password>xml-value-0010</password>", "xml-value-0010"),
    ];

    /// Labels and commands the redaction has no word for.
    const OTHER_SHAPES: &[(&str, &str)] = &[
        (
            "SECRET_KEY = 'django-insecure-0011'",
            "django-insecure-0011",
        ),
        ("ENCRYPTION_KEY=enc-key-value-0012", "enc-key-value-0012"),
        ("DB_PASS=db-pass-value-0013", "db-pass-value-0013"),
        ("API Key: two-word-label-0014", "two-word-label-0014"),
        ("密码：cn-label-0015", "cn-label-0015"),
        // A command's own way of taking a credential.
        (
            "curl -u admin:basic-auth-0016 https://example.org/api",
            "basic-auth-0016",
        ),
        ("mysql -u root -pmysql-flag-0017 shop", "mysql-flag-0017"),
        (
            "sshpass -p 'sshpass-flag-0018' ssh host",
            "sshpass-flag-0018",
        ),
        (
            "headers: { \"X-Auth\": \"Bearer bearer-only-0019\" }",
            "bearer-only-0019",
        ),
        // A private key that is not OpenSSH's or PEM's.
        (
            "-----BEGIN PGP PRIVATE KEY BLOCK-----\nlQOYBGpgp-block-0020\n-----END PGP PRIVATE KEY BLOCK-----",
            "lQOYBGpgp-block-0020",
        ),
    ];

    fn left_in(shapes: &[(&str, &str)]) -> Vec<String> {
        shapes
            .iter()
            .filter_map(|(line, secret)| {
                let redacted = super::text(line);
                redacted
                    .contains(secret)
                    .then(|| format!("{line:?} -> {redacted:?}"))
            })
            .collect()
    }

    #[test]
    fn a_known_label_loses_its_credential_however_it_is_written() {
        let left = left_in(KNOWN_LABELS);
        assert!(
            left.is_empty(),
            "{} of {} left in the export:\n{}",
            left.len(),
            KNOWN_LABELS.len(),
            left.join("\n")
        );
    }

    #[test]
    fn other_common_shapes_of_a_credential_are_taken_out() {
        let left = left_in(OTHER_SHAPES);
        assert!(
            left.is_empty(),
            "{} of {} left in the export:\n{}",
            left.len(),
            OTHER_SHAPES.len(),
            left.join("\n")
        );
    }

    /// A private key's first line quoted alone -- in an error message, in an
    /// explanation -- has no last line after it.
    #[test]
    fn a_private_key_heading_named_alone_keeps_what_follows() {
        let redacted = super::text(concat!(
            "## Assistant\n\n",
            "ssh-keygen wants the file to begin with -----BEGIN OPENSSH ",
            "PRIVATE KEY----- and yours does not.\n\n",
            "Run `ssh-keygen -p -f ~/.ssh/id_ed25519` to rewrite it.\n\n",
            "## User\n\nThat fixed it.\n\n",
            "## Changed files\n\n- notes.md\n",
        ));
        for kept in ["Run `ssh-keygen -p", "That fixed it.", "- notes.md"] {
            assert!(redacted.contains(kept), "{redacted}");
        }
    }

    #[test]
    fn unlisted_spellings_of_a_credential_are_taken_out() {
        for (line, secret) in [
            ("Passphrase: probe-pass-9001", "probe-pass-9001"),
            ("CLIENT_SECRET=probe-secret-9002", "probe-secret-9002"),
            ("my_refresh_token: probe-token-9003", "probe-token-9003"),
            ("パスワード：probe-jp-9004", "probe-jp-9004"),
            ("AWS_SECRET_ACCESS_KEY=probe-aws-9005", "probe-aws-9005"),
            ("custom_secret_key = 'probe-key-9006'", "probe-key-9006"),
        ] {
            let out = super::text(line);
            assert!(!out.contains(secret), "{line} -> {out}");
        }
        // keep: a port mapping and a plain word key heading stay
        assert_eq!(
            super::text("docker -p 8080:80 app\n"),
            "docker -p 8080:80 app\n"
        );
    }

    /// Names every Python and Node project has are not credentials.
    #[test]
    fn library_and_environment_names_are_kept() {
        let text = concat!(
            "path = hf_hub_download(repo_id=\"org/model\", filename=\"config.json\")\n",
            "echo $npm_package_version $npm_config_registry\n",
            "class LoginForm { password: string; token: Token }\n",
        );
        assert_eq!(super::text(text), text);
    }
}
