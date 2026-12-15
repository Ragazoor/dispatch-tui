//! Compact identity labels are only for display (identifiers.allium).
/// Start with eight random-end hex digits. Each additional shared nibble
/// needs one more digit, up to the entire UUID for a near-collision.
pub fn unique_suffix(id: u128, peers: impl IntoIterator<Item = u128>) -> String {
    let width = peers
        .into_iter()
        .filter(|other| *other != id)
        .map(|other| ((other ^ id).trailing_zeros() / 4 + 1) as usize)
        .fold(8, usize::max);
    format!("{id:032x}")[32 - width..].to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suffix_expands_until_unique_across_cards() {
        let task = 0x0194ed5b_f38a_71a7_93fe_7d246f201bae;
        let epic = task ^ (1 << 32);
        assert_eq!(unique_suffix(task, [task]), "6f201bae");
        assert_eq!(unique_suffix(task, [task, epic]), "46f201bae");
        assert_eq!(unique_suffix(epic, [task, epic]), "56f201bae");
    }
}
