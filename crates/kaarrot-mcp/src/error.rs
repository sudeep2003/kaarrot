#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ArgError {
    #[error("unknown tool `{0}`")]
    UnknownTool(String),
    #[error("missing required argument `{0}`")]
    Missing(&'static str),
    #[error("argument `{name}` must be {expected}")]
    Type {
        name: &'static str,
        expected: &'static str,
    },
    #[error("argument `{name}` must be one of: {allowed}")]
    NotAllowed {
        name: &'static str,
        allowed: String,
    },
    #[error("argument `{name}` is invalid: {reason}")]
    Invalid {
        name: &'static str,
        reason: String,
    },
}
