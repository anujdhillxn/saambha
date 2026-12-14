use std::sync::{Arc, Mutex};

/// Most combined output kept from a watched command, trimmed to the tail.
pub(super) const WATCH_OUTPUT_BYTES: usize = 16_384;

#[derive(Default)]
pub(super) struct OutputTail {
    bytes: std::collections::VecDeque<u8>,
    trimmed: bool,
}

impl OutputTail {
    pub(super) fn push(&mut self, chunk: &[u8]) {
        if chunk.len() >= WATCH_OUTPUT_BYTES {
            self.bytes.clear();
            self.bytes.extend(&chunk[chunk.len() - WATCH_OUTPUT_BYTES..]);
            self.trimmed = true;
            return;
        }
        let overflow = (self.bytes.len() + chunk.len()).saturating_sub(WATCH_OUTPUT_BYTES);
        if overflow > 0 {
            self.bytes.drain(..overflow);
            self.trimmed = true;
        }
        self.bytes.extend(chunk);
    }

    pub(super) fn finish(self) -> String {
        let bytes: Vec<u8> = self.bytes.into_iter().collect();
        let text = String::from_utf8_lossy(&bytes);
        let text = text.trim();
        if text.is_empty() {
            "(no output)".into()
        } else if self.trimmed {
            format!("...(trimmed to last {WATCH_OUTPUT_BYTES} bytes)\n{text}")
        } else {
            text.into()
        }
    }
}

pub(super) async fn drain_output(mut reader: impl tokio::io::AsyncRead + Unpin, tail: Arc<Mutex<OutputTail>>) {
    use tokio::io::AsyncReadExt;
    let mut buf = [0u8; 4096];
    while let Ok(n) = reader.read(&mut buf).await {
        if n == 0 {
            break;
        }
        tail.lock().unwrap().push(&buf[..n]);
    }
}

pub(super) fn kill_group(pid: u32) {
    // SAFETY: pid is a positive child PID whose process group was set to its own PID via process_group(0).
    unsafe { libc::kill(-(pid as libc::pid_t), libc::SIGKILL) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_tail_and_says_it_was_trimmed() {
        let mut tail = OutputTail::default();
        tail.push(&vec![b'A'; WATCH_OUTPUT_BYTES]);
        tail.push(b"TAIL");
        let text = tail.finish();
        assert!(text.starts_with(&format!("...(trimmed to last {WATCH_OUTPUT_BYTES} bytes)")), "{text}");
        assert!(text.ends_with("TAIL"));
    }

    #[test]
    fn short_output_is_kept_whole_and_empty_output_says_so() {
        let mut tail = OutputTail::default();
        tail.push(b" hi \n");
        assert_eq!(tail.finish(), "hi");
        assert_eq!(OutputTail::default().finish(), "(no output)");
    }
}
