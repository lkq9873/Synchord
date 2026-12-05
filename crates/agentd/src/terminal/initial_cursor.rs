//! ConPTY's INHERIT_CURSOR negotiation for a fresh, plain-text auth terminal.
//! The cursor starts at 1,1. Consume only the initial query; later terminal
//! controls belong to the application/client, as does all ordinary output.
const QUERY: &[u8] = b"\x1b[6n";
pub(super) const ANSWER: &[u8] = b"\x1b[1;1R";

pub(super) struct InitialCursor {
    active: bool,
    pending: Vec<u8>,
}

impl InitialCursor {
    pub(super) fn new(active: bool) -> Self {
        Self {
            active,
            pending: Vec::new(),
        }
    }

    pub(super) fn feed(&mut self, chunk: &[u8]) -> (Vec<u8>, bool) {
        if !self.active {
            return (chunk.to_vec(), false);
        }
        self.pending.extend_from_slice(chunk);
        let compared = self.pending.len().min(QUERY.len());
        if self.pending[..compared] != QUERY[..compared] {
            self.active = false;
            return (std::mem::take(&mut self.pending), false);
        }
        if self.pending.len() < QUERY.len() {
            return (Vec::new(), false);
        }
        self.active = false;
        let output = self.pending.split_off(QUERY.len());
        self.pending.clear();
        (output, true)
    }

    pub(super) fn finish(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.pending)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fragmented_initial_query_gets_one_reply_and_preserves_the_login_output() {
        let stream = b"\x1b[6nhttps://example.invalid/device\r\nCODE-1234\r\n\x1b[6n";
        for split in 0..=stream.len() {
            let mut cursor = InitialCursor::new(true);
            let (mut output, first) = cursor.feed(&stream[..split]);
            let (tail, second) = cursor.feed(&stream[split..]);
            output.extend(tail);
            output.extend(cursor.finish());
            assert_eq!(usize::from(first) + usize::from(second), 1);
            assert_eq!(output, stream[QUERY.len()..]);
            assert_eq!(ANSWER, b"\x1b[1;1R");
        }
    }

    #[test]
    fn ordinary_clients_output_and_unfinished_controls_pass_through() {
        for enabled in [false, true] {
            for stream in [b"login\r\n\x1b[6n".as_slice(), b"\x1b[31mred", b"\x1b["] {
                let mut cursor = InitialCursor::new(enabled);
                let mut output = Vec::new();
                for byte in stream {
                    let (bytes, reply) = cursor.feed(&[*byte]);
                    assert!(!reply);
                    output.extend(bytes);
                }
                output.extend(cursor.finish());
                assert_eq!(output, stream);
            }
        }
        let mut cursor = InitialCursor::new(false);
        assert_eq!(cursor.feed(QUERY), (QUERY.to_vec(), false));
    }
}
