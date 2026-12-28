/*
 * watch-tower
 * Copyright (C) 2026 Chris Tisdale
 *
 * This program is free software: you can redistribute it and/or modify
 * it under the terms of the GNU General Public License as published by
 * the Free Software Foundation, either version 3 of the License, or
 * (at your option) any later version.
 *
 * This program is distributed in the hope that it will be useful,
 * but WITHOUT ANY WARRANTY; without even the implied warranty of
 * MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
 * GNU General Public License for more details.
 *
 * You should have received a copy of the GNU General Public License
 * along with this program.  If not, see <http://www.gnu.org/licenses/>.
 */
//! The protocol's messages, generated from `proto/watch_tower_ipc_v1.proto`.
//!
//! `build.rs` generates them, so the `.proto` is the one place to change them.
//! Tests compare encoded messages with stored bytes, so a changed tag or type
//! fails.
//!
//! A connection carries one exchange: the client's [`OpenRequest`], the
//! server's [`OpenResponse`] and, if the request asked to wait and its files
//! were opened, [`FilesClosed`]. There is no greeting: the endpoint's name
//! already fixes the major version and the scope.
//!
//! New behaviour that an older server must not ignore is a new message, which
//! such a server answers with [`open_response::Status::NotOpened`]. A field is
//! added only where an older server may ignore it without harm. Anything else
//! is a new major version.

pub use generated::*;

/// The code `prost-build` generates. Its enum helpers `as_str_name` and
/// `from_str_name` are written by `prost-build` and trip three pedantic and
/// nursery lints; the types generated from the `.proto` trip none.
#[expect(
    clippy::doc_markdown,
    clippy::must_use_candidate,
    clippy::missing_const_for_fn,
    reason = "prost-build writes these enum helpers, and it has no option to leave them out"
)]
mod generated {
    include!(concat!(env!("OUT_DIR"), "/watch_tower.ipc.v1.rs"));
}

impl std::fmt::Display for open_response::Status {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Unspecified => "unspecified",
            Self::Opened => "opened",
            Self::ShuttingDown => "shutting down",
            Self::NotOpened => "not opened",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use prost::Message as _;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().fold(String::new(), |mut hex, byte| {
            use std::fmt::Write as _;
            write!(hex, "{byte:02x}").expect("writes to a string");
            hex
        })
    }

    /// The bytes on the wire must never change within a major version.
    #[test]
    fn messages_encode_to_the_stored_bytes() {
        let request = ClientMessage {
            message: Some(client_message::Message::OpenRequest(OpenRequest {
                paths: vec![b"/a.log".to_vec()],
                new_window: true,
                wait_until_closed: true,
                activation_token: String::new(),
                too_many_files: 0,
            })),
        };

        assert_eq!(
            hex(&request.encode_to_vec()),
            "0a0c0a062f612e6c6f6710011801"
        );

        let with_token = ClientMessage {
            message: Some(client_message::Message::OpenRequest(OpenRequest {
                paths: Vec::new(),
                new_window: false,
                wait_until_closed: false,
                activation_token: "t".to_owned(),
                too_many_files: 0,
            })),
        };

        assert_eq!(hex(&with_token.encode_to_vec()), "0a03220174");
        let too_many = ClientMessage {
            message: Some(client_message::Message::OpenRequest(OpenRequest {
                too_many_files: 101,
                ..OpenRequest::default()
            })),
        };

        assert_eq!(hex(&too_many.encode_to_vec()), "0a022865");
        let response = ServerMessage {
            message: Some(server_message::Message::OpenResponse(OpenResponse {
                status: open_response::Status::Opened.into(),
                detail: String::new(),
            })),
        };

        assert_eq!(hex(&response.encode_to_vec()), "0a020801");
        let closed = ServerMessage {
            message: Some(server_message::Message::FilesClosed(FilesClosed {})),
        };

        assert_eq!(hex(&closed.encode_to_vec()), "1200");
    }

    #[test]
    fn unknown_fields_values_and_messages_are_skipped() {
        // An OpenResponse with status 99 and an unknown field 15.
        let bytes = [0x0a, 0x04, 0x08, 0x63, 0x78, 0x01];
        let decoded = ServerMessage::decode(&bytes[..]).expect("decodes");
        let Some(server_message::Message::OpenResponse(response)) = decoded.message else {
            panic!("not a response: {decoded:?}");
        };

        assert!(open_response::Status::try_from(response.status).is_err());
        // A message the server doesn't know arrives without a variant.
        let unknown = ClientMessage::decode(&[0x2a, 0x00][..]).expect("decodes");
        assert_eq!(unknown.message, None);
    }

    #[test]
    fn random_input_doesnt_panic() {
        let mut state = 0x2545_f491_u32;
        for len in 0..2000 {
            let bytes: Vec<u8> = (0..len % 64)
                .map(|_| {
                    state ^= state << 13;
                    state ^= state >> 17;
                    state ^= state << 5;
                    state.to_le_bytes()[0]
                })
                .collect();

            let _ = ClientMessage::decode(&bytes[..]);
            let _ = ServerMessage::decode(&bytes[..]);
        }
    }
}
