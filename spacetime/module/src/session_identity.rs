//! Dispatch conversation identities, independent of harness resume tokens.

pub fn is_uuid_v7(id: u128) -> bool {
    (id >> 76) & 15 == 7 && (id >> 62) & 3 == 2
}

pub fn conversation_id(previous: Option<u128>, resumed: bool, fresh: impl FnOnce() -> Result<u128, String>) -> Result<u128, String> {
    if resumed {
        return previous.filter(|id| is_uuid_v7(*id))
            .ok_or_else(|| "resume requires a valid prior Dispatch session UUIDv7".to_owned());
    }
    let id = fresh()?;
    if !is_uuid_v7(id) || Some(id) == previous {
        return Err("a replacement session requires a fresh UUIDv7".to_owned());
    }
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    const OLD: u128 = 0x0194ed5b_f38a_71a7_93fe_7d246f201bae;
    const NEW: u128 = OLD + 1;

    #[test]
    fn only_a_resume_reuses_an_address() {
        assert_eq!(conversation_id(None, false, || Ok(OLD)), Ok(OLD));
        assert_eq!(conversation_id(Some(OLD), true, || unreachable!()), Ok(OLD));
        assert_eq!(conversation_id(Some(OLD), false, || Ok(NEW)), Ok(NEW));
        assert!(conversation_id(Some(OLD), false, || Ok(OLD)).is_err());
    }

    #[test]
    fn no_fallback_on_missing_or_invalid_resume() {
        for bad in [None, Some(0), Some(42), Some(OLD ^ (1 << 62))] {
            assert!(conversation_id(bad, true, || unreachable!()).is_err());
        }
    }
}
