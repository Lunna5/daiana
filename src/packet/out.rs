//! Outbound WebSocket packets sent by the server to connected clients (Server -> Client).

use bytes::{Buf, BufMut, Bytes, BytesMut};
use uuid::Uuid;

const OP_CONNECTED: u8 = 0x0;
const OP_DISCONNECTED: u8 = 0x1;
const OP_MESSAGE: u8 = 0x2;
const OP_SERVER_INFO: u8 = 0x3;
const OP_TEMP_CODE_RESPONSE: u8 = 0x4;

/// Errors that can occur when parsing raw binary WebSocket frames into packets.
#[derive(Debug, PartialEq, Eq)]
pub enum ParseError {
    /// The leading opcode byte is not recognized.
    InvalidOpCode(u8),
    /// The buffer contains fewer bytes than expected for the packet structure.
    IncompleteData,
    /// String payload contains invalid UTF-8 byte sequences.
    InvalidUtf8,
}

/// Outbound packet transmitted to connected clients.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WsPacket {
    /// Notification that a new client connected to the room (Opcode 0x0).
    /// Format: `[0x00][16B Client UUID]`
    ClientConnected {
        /// The UUID of the connected client.
        client_id: Uuid,
    },
    /// Notification that a client disconnected from the room (Opcode 0x1).
    /// Format: `[0x01][16B Client UUID]`
    ClientDisconnected {
        /// The UUID of the disconnected client.
        client_id: Uuid,
    },
    /// Routed message payload from a verified client sender (Opcode 0x2).
    /// Format: `[0x02][16B Sender UUID][Payload Bytes]`
    Message {
        /// The UUID of the sender assigned and verified by the server.
        sender_id: Uuid,
        /// The raw message payload bytes.
        payload: Bytes,
    },
    /// Administrative or system message from the server (Opcode 0x3).
    /// Format: `[0x03][UTF-8 Text Bytes]`
    ServerInfo {
        /// The text message.
        message: String,
    },
    TempCodeResponse {
        code: Uuid,
    },
}

impl WsPacket {
    /// Serializes this packet into a binary [`Bytes`] buffer.
    pub fn to_bytes(&self) -> Bytes {
        match self {
            WsPacket::ClientConnected { client_id } => {
                let mut buf = BytesMut::with_capacity(17);
                buf.put_u8(OP_CONNECTED);
                buf.put_slice(client_id.as_bytes());
                buf.freeze()
            }
            WsPacket::ClientDisconnected { client_id } => {
                let mut buf = BytesMut::with_capacity(17);
                buf.put_u8(OP_DISCONNECTED);
                buf.put_slice(client_id.as_bytes());
                buf.freeze()
            }
            WsPacket::Message { sender_id, payload } => {
                let mut buf = BytesMut::with_capacity(17 + payload.len());
                buf.put_u8(OP_MESSAGE);
                buf.put_slice(sender_id.as_bytes());
                buf.put_slice(payload);
                buf.freeze()
            }
            WsPacket::ServerInfo { message } => {
                let msg_bytes = message.as_bytes();
                let mut buf = BytesMut::with_capacity(1 + msg_bytes.len());
                buf.put_u8(OP_SERVER_INFO);
                buf.put_slice(msg_bytes);
                buf.freeze()
            }
            WsPacket::TempCodeResponse { code } => {
                let mut buf = BytesMut::with_capacity(17);
                buf.put_u8(OP_TEMP_CODE_RESPONSE);
                buf.put_slice(code.as_bytes());
                buf.freeze()
            }
        }
    }

    /// Deserializes a binary [`Bytes`] buffer into a [`WsPacket`].
    pub fn from_bytes(mut data: Bytes) -> Result<Self, ParseError> {
        if !data.has_remaining() {
            return Err(ParseError::IncompleteData);
        }

        let opcode = data.get_u8();

        match opcode {
            OP_CONNECTED => {
                if data.remaining() < 16 {
                    return Err(ParseError::IncompleteData);
                }
                let mut uuid_bytes = [0u8; 16];
                data.copy_to_slice(&mut uuid_bytes);
                Ok(WsPacket::ClientConnected {
                    client_id: Uuid::from_bytes(uuid_bytes),
                })
            }
            OP_DISCONNECTED => {
                if data.remaining() < 16 {
                    return Err(ParseError::IncompleteData);
                }
                let mut uuid_bytes = [0u8; 16];
                data.copy_to_slice(&mut uuid_bytes);
                Ok(WsPacket::ClientDisconnected {
                    client_id: Uuid::from_bytes(uuid_bytes),
                })
            }
            OP_MESSAGE => {
                if data.remaining() < 16 {
                    return Err(ParseError::IncompleteData);
                }
                let mut uuid_bytes = [0u8; 16];
                data.copy_to_slice(&mut uuid_bytes);
                Ok(WsPacket::Message {
                    sender_id: Uuid::from_bytes(uuid_bytes),
                    payload: data,
                })
            }
            OP_SERVER_INFO => {
                let text = String::from_utf8(data.to_vec()).map_err(|_| ParseError::InvalidUtf8)?;
                Ok(WsPacket::ServerInfo { message: text })
            }
            OP_TEMP_CODE_RESPONSE => {
                if data.remaining() < 16 {
                    return Err(ParseError::IncompleteData);
                }
                let mut uuid_bytes = [0u8; 16];
                data.copy_to_slice(&mut uuid_bytes);
                Ok(WsPacket::TempCodeResponse {
                    code: Uuid::from_bytes(uuid_bytes),
                })
            }
            _ => Err(ParseError::InvalidOpCode(opcode)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_client_connected_roundtrip() {
        let client_id = Uuid::new_v4();
        let packet = WsPacket::ClientConnected { client_id };
        let bytes = packet.to_bytes();
        assert_eq!(bytes.len(), 17);
        assert_eq!(bytes[0], OP_CONNECTED);

        let parsed = WsPacket::from_bytes(bytes).expect("Failed to parse packet");
        assert_eq!(parsed, packet);
    }

    #[test]
    fn test_client_disconnected_roundtrip() {
        let client_id = Uuid::new_v4();
        let packet = WsPacket::ClientDisconnected { client_id };
        let bytes = packet.to_bytes();
        assert_eq!(bytes.len(), 17);
        assert_eq!(bytes[0], OP_DISCONNECTED);

        let parsed = WsPacket::from_bytes(bytes).expect("Failed to parse packet");
        assert_eq!(parsed, packet);
    }

    #[test]
    fn test_message_roundtrip() {
        let sender_id = Uuid::new_v4();
        let payload = Bytes::from_static(b"hello world payload");
        let packet = WsPacket::Message {
            sender_id,
            payload: payload.clone(),
        };
        let bytes = packet.to_bytes();
        assert_eq!(bytes[0], OP_MESSAGE);

        let parsed = WsPacket::from_bytes(bytes).expect("Failed to parse message packet");
        assert_eq!(parsed, packet);
    }

    #[test]
    fn test_server_info_roundtrip() {
        let message = "Welcome to the room!".to_string();
        let packet = WsPacket::ServerInfo {
            message: message.clone(),
        };
        let bytes = packet.to_bytes();
        assert_eq!(bytes[0], OP_SERVER_INFO);

        let parsed = WsPacket::from_bytes(bytes).expect("Failed to parse server info");
        assert_eq!(parsed, packet);
    }

    #[test]
    fn test_invalid_opcode() {
        let data = Bytes::from_static(&[0xFF, 0x01, 0x02]);
        let err = WsPacket::from_bytes(data).unwrap_err();
        assert_eq!(err, ParseError::InvalidOpCode(0xFF));
    }

    #[test]
    fn test_empty_data() {
        let data = Bytes::new();
        let err = WsPacket::from_bytes(data).unwrap_err();
        assert_eq!(err, ParseError::IncompleteData);
    }

    #[test]
    fn test_truncated_uuid() {
        let data = Bytes::from_static(&[OP_CONNECTED, 1, 2, 3]);
        let err = WsPacket::from_bytes(data).unwrap_err();
        assert_eq!(err, ParseError::IncompleteData);
    }

    #[test]
    fn test_invalid_utf8_server_info() {
        let data = Bytes::from_static(&[OP_SERVER_INFO, 0xFF, 0xFE]);
        let err = WsPacket::from_bytes(data).unwrap_err();
        assert_eq!(err, ParseError::InvalidUtf8);
    }

    #[test]
    fn test_temp_code_response_roundtrip() {
        let code = Uuid::new_v4();
        let packet = WsPacket::TempCodeResponse { code };
        let bytes = packet.to_bytes();
        assert_eq!(bytes.len(), 17);
        assert_eq!(bytes[0], OP_TEMP_CODE_RESPONSE);

        let parsed = WsPacket::from_bytes(bytes).expect("Failed to parse temp code response");
        assert_eq!(parsed, packet);
    }

    #[test]
    fn test_temp_code_response_truncated() {
        let data = Bytes::from_static(&[OP_TEMP_CODE_RESPONSE, 1, 2, 3]);
        let err = WsPacket::from_bytes(data).unwrap_err();
        assert_eq!(err, ParseError::IncompleteData);
    }
}
