//! Exact selection for session addresses (identifiers.allium).
pub(crate) fn unique_session<T>(matches: impl IntoIterator<Item = T>) -> Result<T, String> {
    let mut matches = matches.into_iter();
    match (matches.next(), matches.next()) {
        (Some(target), None) => Ok(target),
        (None, _) => Err("unknown or inactive session UUID".to_owned()),
        _ => Err("ambiguous session UUID".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ambiguous_and_unknown_sessions_are_never_selected() {
        assert!(unique_session(Vec::<u8>::new()).is_err());
        assert!(unique_session([1, 2]).is_err());
        assert_eq!(unique_session([1]), Ok(1));
    }
}
