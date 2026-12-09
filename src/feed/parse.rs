use crate::models::FeedItem;

/// Deserialise a JSON byte slice as a `Vec<FeedItem>`.
///
/// The SINGLE feed-stdout decode, called by all three feed entry points:
/// [`crate::feed::FeedCycle::run`] (which both the auto-poll path and the
/// manual "r" refresh share) and `cmd_verify_feed` (the `verify-feed` CLI).
/// Three separate
/// `serde_json` call sites were three places a change to the feed wire format
/// could land in one path and not the others — the shape that produced the
/// `reviews_parent` parent-flat bug in the sync layer. See `feeds.allium`'s
/// `FeedItemParse` block.
///
/// Per-FIELD rules are not here: strict `tag`, `url_type` and `signals`
/// rejection are properties of [`FeedItem`]'s `Deserialize` impl, so they
/// apply to every caller identically and cannot diverge per path.
///
/// The rules serde cannot express are: [`FeedItem::validate`] (an item's
/// non-empty id and its cross-field review rule, which serde's field
/// attributes cannot see) and the one rule across items, that no two share an
/// `external_id`. An offending item rejects the WHOLE emission, exactly as an
/// unknown `tag` does, because each is a producer bug a silent per-item drop
/// would hide. See `AReviewTaggedFeedItemNamesItsPr` and
/// `EveryItemHasItsOwnId` in `docs/specs/feeds.allium`.
///
/// Presentation of the error stays with each caller.
pub fn parse_feed_items(bytes: &[u8]) -> anyhow::Result<Vec<FeedItem>> {
    let items: Vec<FeedItem> = serde_json::from_slice(bytes)?;
    let mut seen = std::collections::HashSet::new();
    for item in &items {
        item.validate().map_err(|e| anyhow::anyhow!(e))?;
        if !seen.insert(item.external_id.as_str()) {
            anyhow::bail!(
                "feed emission names external_id {:?} more than once — see \
EveryItemHasItsOwnId in docs/specs/feeds.allium.",
                item.external_id
            );
        }
    }
    Ok(items)
}

#[cfg(test)]
mod tests;
