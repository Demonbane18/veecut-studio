//! Plain output, for custom commands and CLIs without an event stream: stdout is the reply as
//! written, without guessing at JSON.

use super::{Output, Stream};

/// Plain output keeps nothing during a run.
pub(super) struct State;

impl State {
    pub(super) fn decode(&self, stream: Stream, line: String, emit: &mut dyn FnMut(Output)) {
        emit(match stream {
            Stream::Stdout => Output::Answer(line),
            Stream::Stderr => Output::Log(line),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::protocol::tests::decode_all;
    use crate::agent::protocol::{Decoder, Protocol};

    #[test]
    fn plain_stdout_is_reply_without_json_guessing_and_stderr_is_log() {
        for line in [
            "Applied the note.",
            r#"{"type":"text","part":{"text":"literal JSON"}}"#,
            r#"{"type":"item.started","item":{"type":"command_execution","id":"item_1","command":"veecut ops"}}"#,
        ] {
            assert_eq!(
                decode_all(Protocol::Plain, &[line]),
                [Output::Answer(line.into())]
            );
            let mut out = Vec::new();
            Decoder::new(Protocol::Plain).decode(Stream::Stderr, line.into(), &mut |o| out.push(o));
            assert_eq!(out, [Output::Log(line.into())]);
        }
    }
}
