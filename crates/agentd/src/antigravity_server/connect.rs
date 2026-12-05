use std::time::Duration;

use serde_json::Value;

const SERVICE: &str = "exa.language_server_pb.LanguageServerService";
/// What Synchord sends in one piece: a message, with its pictures.
const MAX_REQUEST: usize = 16 * 1024 * 1024;
/// What the server answers in one piece. A conversation's whole record, and
/// the first frame a subscriber to it is sent, grow with the conversation:
/// measured on 2.19.1, some 45 KB a turn for the record and 9 KB a step for
/// the frame, so that the 16 MiB allowed until 1.9.0 was a few hundred turns,
/// after which the conversation could not be opened.
const MAX_ANSWER: usize = 128 * 1024 * 1024;

#[derive(Clone)]
pub(crate) struct Client {
    http: reqwest::Client,
    port: u16,
    csrf: String,
    pub(crate) generation: u64,
}

impl Client {
    pub(crate) fn new(port: u16, csrf: String, generation: u64) -> Result<Self, String> {
        Ok(Self {
            http: reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(3))
                .build()
                .map_err(|_| "Cannot create the Antigravity local client".to_owned())?,
            port,
            csrf,
            generation,
        })
    }

    fn request(&self, method: &str) -> Result<reqwest::RequestBuilder, String> {
        if method.is_empty() || !method.bytes().all(|c| c.is_ascii_alphanumeric()) {
            return Err("Invalid Antigravity local method".into());
        }
        Ok(self
            .http
            .post(format!("http://127.0.0.1:{}/{SERVICE}/{method}", self.port))
            .header("Connect-Protocol-Version", "1")
            .header("x-codeium-csrf-token", &self.csrf))
    }

    pub(crate) async fn call(&self, method: &str, body: &Value) -> Result<Value, String> {
        self.call_with_timeout(method, body, Duration::from_secs(20))
            .await
    }

    pub(crate) async fn call_with_timeout(
        &self,
        method: &str,
        body: &Value,
        deadline: Duration,
    ) -> Result<Value, String> {
        tokio::time::timeout(deadline, async {
            let bytes =
                serde_json::to_vec(body).map_err(|_| "Cannot encode Antigravity request")?;
            if bytes.len() > MAX_REQUEST {
                return Err("Antigravity request is too large".into());
            }
            let response = self
                .request(method)?
                .header("Content-Type", "application/json")
                .body(bytes)
                .send()
                .await
                .map_err(|_| "Antigravity local server did not answer")?;
            let status = response.status();
            let mut response = response;
            let mut bytes = Vec::new();
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|_| "Antigravity response was interrupted")?
            {
                if bytes.len() + chunk.len() > MAX_ANSWER {
                    return Err("Antigravity response is too large".into());
                }
                bytes.extend_from_slice(&chunk);
            }
            let value: Value =
                serde_json::from_slice(&bytes).map_err(|_| "Antigravity returned invalid JSON")?;
            if !status.is_success() {
                return Err(remote_error(&value));
            }
            Ok(value)
        })
        .await
        .map_err(|_| "Antigravity local call timed out".to_owned())?
    }

    pub(crate) async fn stream(&self, method: &str, body: &Value) -> Result<Stream, String> {
        let bytes =
            serde_json::to_vec(body).map_err(|_| "Cannot encode Antigravity stream request")?;
        if bytes.len() > MAX_REQUEST {
            return Err("Antigravity stream request is too large".into());
        }
        let mut frame = Vec::with_capacity(bytes.len() + 5);
        frame.push(0);
        frame.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
        frame.extend(bytes);
        let response = tokio::time::timeout(
            Duration::from_secs(20),
            self.request(method)?
                .header("Content-Type", "application/connect+json")
                .body(frame)
                .send(),
        )
        .await
        .map_err(|_| "Antigravity stream timed out")?
        .map_err(|_| "Antigravity stream did not connect")?;
        if !response.status().is_success() {
            return Err("Antigravity rejected the stream".into());
        }
        if response
            .headers()
            .get("content-type")
            .and_then(|h| h.to_str().ok())
            .is_none_or(|h| h.split(';').next() != Some("application/connect+json"))
        {
            return Err("Antigravity returned an unsupported stream codec".into());
        }
        Ok(Stream {
            response,
            buffer: Vec::new(),
            ended: false,
        })
    }
}

pub(crate) struct Stream {
    response: reqwest::Response,
    buffer: Vec<u8>,
    ended: bool,
}

impl Stream {
    pub(crate) async fn next(&mut self) -> Result<Option<Value>, String> {
        if self.ended {
            return Ok(None);
        }
        loop {
            if let Some((value, end)) = decode_frame(&mut self.buffer)? {
                if end {
                    self.ended = true;
                    if value.get("error").is_some() {
                        return Err(remote_error(&value["error"]));
                    }
                    return Ok(None);
                }
                return Ok(Some(value));
            }
            let Some(chunk) = self
                .response
                .chunk()
                .await
                .map_err(|_| "Antigravity stream was interrupted")?
            else {
                return Err("Antigravity stream ended without a closing frame".into());
            };
            if self.buffer.len() + chunk.len() > MAX_ANSWER + 5 {
                return Err("Antigravity stream frame is too large".into());
            }
            self.buffer.extend_from_slice(&chunk);
        }
    }
}

fn decode_frame(buffer: &mut Vec<u8>) -> Result<Option<(Value, bool)>, String> {
    if buffer.len() < 5 {
        return Ok(None);
    }
    let flags = buffer[0];
    if flags != 0 && flags != 2 {
        return Err("Unsupported Antigravity stream flags".into());
    }
    let length = u32::from_be_bytes(buffer[1..5].try_into().unwrap()) as usize;
    if length > MAX_ANSWER {
        return Err("Antigravity stream frame is too large".into());
    }
    if buffer.len() < length + 5 {
        return Ok(None);
    }
    let value = serde_json::from_slice(&buffer[5..5 + length])
        .map_err(|_| "Invalid Antigravity stream JSON")?;
    buffer.drain(..5 + length);
    Ok(Some((value, flags == 2)))
}

fn remote_error(value: &Value) -> String {
    // Codes are bounded vendor enum strings. Do not print an arbitrary error
    // body, which can contain account data or echoed request contents.
    let code = value
        .get("code")
        .and_then(Value::as_str)
        .filter(|s| s.len() <= 80 && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_'))
        .unwrap_or("unknown");
    format!("Antigravity local server returned {code}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn frames_handle_fragmentation_coalescing_and_end_errors() {
        let mut frame = vec![0, 0, 0, 0, 7];
        frame.extend_from_slice(br#"{"a":1}"#);
        let mut buffer = frame[..8].to_vec();
        assert!(decode_frame(&mut buffer).unwrap().is_none());
        buffer.extend_from_slice(&frame[8..]);
        buffer.extend_from_slice(&[2, 0, 0, 0, 2, b'{', b'}']);
        assert_eq!(
            decode_frame(&mut buffer).unwrap(),
            Some((json!({"a":1}), false))
        );
        assert_eq!(decode_frame(&mut buffer).unwrap(), Some((json!({}), true)));
        assert!(buffer.is_empty());
        assert!(decode_frame(&mut vec![1, 0, 0, 0, 0]).is_err());
        assert!(decode_frame(&mut vec![0, 255, 255, 255, 255]).is_err());
        assert!(decode_frame(&mut vec![0, 0, 0, 0, 1, b'x']).is_err());
        assert_eq!(
            remote_error(&json!({"code":"permission_denied","message":"private"})),
            "Antigravity local server returned permission_denied"
        );
    }
}
