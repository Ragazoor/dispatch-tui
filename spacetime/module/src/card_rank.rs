//! Numeric board order survives the switch to UUIDs (identifiers.allium).

pub fn legacy_rank(legacy_id: i64, rank: Option<i64>) -> i64 {
    rank.unwrap_or(legacy_id)
}

pub fn next_rank(ranks: impl IntoIterator<Item = i64>) -> Result<i64, String> {
    ranks.into_iter().max().unwrap_or(0).checked_add(1)
        .ok_or_else(|| "no higher card rank is available".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversion_keeps_mixed_board_order_and_new_cards_append() {
        // Legacy task, epic, package, then a task with a manual rank.
        let cards = [(17, None), (6, Some(21)), (8, None), (30, Some(-2))];
        let mut converted = cards.map(|(id, rank)| (id, legacy_rank(id, rank)));
        converted.sort_by_key(|card| card.1);
        assert_eq!(converted.map(|card| card.0), [30, 8, 17, 6]);
        assert_eq!(next_rank(converted.map(|card| card.1)), Ok(22));
        assert_eq!(next_rank([]), Ok(1));
        assert!(next_rank([i64::MAX]).is_err());
    }
}
