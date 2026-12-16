use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum FrameError {
    #[error("frame size {size} exceeds max {max}")]
    TooLarge {
        size: u64,
        max: u64,
    },

    #[error("payload size {size} overflows the 4-byte length prefix")]
    PayloadOverflowsLengthPrefix {
        size: u64,
    },
}

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum IpcError {
    #[error("encode: {0}")]
    Encode(#[source] serde_json::Error),

    #[error("decode: {0}")]
    Decode(#[source] serde_json::Error),

    #[error("frame: {0}")]
    Frame(#[from] FrameError),

    #[error("unexpected EOF after {bytes} buffered bytes")]
    UnexpectedEof {
        bytes: usize,
    },

    #[error("io: {kind}")]
    Io {
        kind: std::io::ErrorKind,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum IpcErrorKind {
    Encode,
    Decode,
    FrameTooLarge {
        size: u64,
        max: u64,
    },
    FramePayloadOverflowsLengthPrefix {
        size: u64,
    },
    FrameOther {
        description: String,
    },
    UnexpectedEof {
        bytes: usize,
    },
    Io {
        kind: std::io::ErrorKind,
    },
}

impl std::fmt::Display for IpcErrorKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Encode => write!(f, "encode error"),
            Self::Decode => write!(f, "decode error"),
            Self::FrameTooLarge { size, max } => {
                write!(f, "frame size {size} exceeds max {max}")
            }
            Self::FramePayloadOverflowsLengthPrefix { size } => {
                write!(f, "payload size {size} overflows the 4-byte length prefix")
            }
            Self::FrameOther { description } => write!(f, "frame: {description}"),
            Self::UnexpectedEof { bytes } => {
                write!(f, "unexpected EOF after {bytes} buffered bytes")
            }
            Self::Io { kind } => write!(f, "io: {kind}"),
        }
    }
}

impl IpcError {
    #[must_use]
    pub fn kind(&self) -> IpcErrorKind {
        match self {
            Self::Encode(_) => IpcErrorKind::Encode,
            Self::Decode(_) => IpcErrorKind::Decode,
            #[allow(unreachable_patterns)]
            Self::Frame(fe) => match fe {
                FrameError::TooLarge { size, max } => IpcErrorKind::FrameTooLarge {
                    size: *size,
                    max: *max,
                },
                FrameError::PayloadOverflowsLengthPrefix { size } => {
                    IpcErrorKind::FramePayloadOverflowsLengthPrefix { size: *size }
                }
                other => IpcErrorKind::FrameOther {
                    description: other.to_string(),
                },
            },
            Self::UnexpectedEof { bytes } => IpcErrorKind::UnexpectedEof { bytes: *bytes },
            Self::Io { kind } => IpcErrorKind::Io { kind: *kind },
        }
    }

    #[must_use]
    pub fn message(&self) -> String {
        self.to_string()
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    #[test]
    fn frame_error_to_kind_is_exhaustive() {
        fn assert_paired(e: FrameError) {
            let kind = IpcError::Frame(e.clone()).kind();
            match e {
                FrameError::TooLarge { .. } => {
                    assert!(matches!(kind, IpcErrorKind::FrameTooLarge { .. }));
                }
                FrameError::PayloadOverflowsLengthPrefix { .. } => {
                    assert!(matches!(
                        kind,
                        IpcErrorKind::FramePayloadOverflowsLengthPrefix { .. }
                    ));
                }
            }
        }
        assert_paired(FrameError::TooLarge { size: 1, max: 0 });
        assert_paired(FrameError::PayloadOverflowsLengthPrefix { size: u64::MAX });
    }

    #[test]
    fn unexpected_eof_maps_to_kind() {
        let e = IpcError::UnexpectedEof { bytes: 17 };
        assert_eq!(e.kind(), IpcErrorKind::UnexpectedEof { bytes: 17 });
    }

    #[test]
    fn io_maps_to_kind() {
        let e = IpcError::Io {
            kind: std::io::ErrorKind::ConnectionReset,
        };
        assert_eq!(
            e.kind(),
            IpcErrorKind::Io {
                kind: std::io::ErrorKind::ConnectionReset
            }
        );
    }

    #[test]
    fn ipc_error_kind_display_matches_thiserror_format() {
        let cases: &[(IpcErrorKind, &str)] = &[
            (IpcErrorKind::Encode, "encode error"),
            (IpcErrorKind::Decode, "decode error"),
            (
                IpcErrorKind::FrameTooLarge { size: 5, max: 4 },
                "frame size 5 exceeds max 4",
            ),
            (
                IpcErrorKind::FramePayloadOverflowsLengthPrefix { size: u64::MAX },
                "payload size 18446744073709551615 overflows the 4-byte length prefix",
            ),
            (
                IpcErrorKind::FrameOther {
                    description: "x".into(),
                },
                "frame: x",
            ),
            (
                IpcErrorKind::UnexpectedEof { bytes: 17 },
                "unexpected EOF after 17 buffered bytes",
            ),
            (
                IpcErrorKind::Io {
                    kind: std::io::ErrorKind::BrokenPipe,
                },
                "io: broken pipe",
            ),
        ];
        for (kind, want) in cases {
            assert_eq!(&kind.to_string(), want, "kind = {kind:?}");
        }
    }

    #[test]
    fn frame_error_display_unchanged_by_thiserror() {
        let e = FrameError::TooLarge { size: 17, max: 16 };
        assert_eq!(e.to_string(), "frame size 17 exceeds max 16");
        let e = FrameError::PayloadOverflowsLengthPrefix { size: 1 << 33 };
        assert_eq!(
            e.to_string(),
            "payload size 8589934592 overflows the 4-byte length prefix"
        );
    }

    #[test]
    fn ipc_error_message_equals_display() {
        let e = IpcError::Frame(FrameError::TooLarge { size: 5, max: 4 });
        assert_eq!(e.message(), e.to_string());
    }
}
