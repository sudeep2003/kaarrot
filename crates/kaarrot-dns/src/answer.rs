#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Answer {
    Loopback4,
    Loopback6,
    NoData,
    NxDomain,
    Refused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QClass {
    A,
    Aaaa,
    Other,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answer_match_is_exhaustive() {
        match Answer::Loopback4 {
            Answer::Loopback4
            | Answer::Loopback6
            | Answer::NoData
            | Answer::NxDomain
            | Answer::Refused => {}
        }
    }
}
