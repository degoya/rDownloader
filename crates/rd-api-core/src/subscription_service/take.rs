//! Which of the entries a source lists one poll takes, and the archive rows they become.

use super::*;

/// What one poll takes of a source's list, and how many new entries it leaves to the next.
pub(super) struct Taken<'a> {
    pub(super) items: Vec<(&'a rd_subscription::DiscoveredItem, Entry)>,
    pub(super) left: usize,
}

/// How a taken entry is judged.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Entry {
    /// By the backlog policy and the filters.
    Listed,
    /// As history: a poll before this one cut it off.
    Past,
}

/// Takes the entries of one poll.
///
/// The bound counts the entries the archive does not hold yet: cutting the list itself takes the
/// same first entries at every poll and never the ones behind them (RD-1620-16). A first poll
/// takes everything, since it decides what the past is and whatever it left out would be new to
/// the next one; its length is bounded by the source. Entries the archive holds pass through, for
/// it refreshes the ones that wait for review.
pub(super) async fn take_items<'a>(
    database: &Database,
    subscription: &Subscription,
    items: &'a [rd_subscription::DiscoveredItem],
    primed: bool,
) -> anyhow::Result<Taken<'a>> {
    let cap = items_per_poll(subscription.kind);
    if !primed || items.len() <= cap {
        return Ok(Taken {
            items: items.iter().map(|item| (item, Entry::Listed)).collect(),
            left: 0,
        });
    }
    let mut new = Vec::new();
    // The date of the oldest entry the archive holds of this list.
    let mut oldest: Option<rd_core::Timestamp> = None;
    for (index, item) in items.iter().enumerate() {
        let key = rd_subscription::key_of(item);
        if !database
            .subscription_knows_item(subscription.id, &key)
            .await?
        {
            new.push(index);
        } else if let Some(published) = item.published_at {
            oldest = Some(oldest.map_or(published, |oldest| oldest.min(published)));
        }
    }
    // The oldest first, so that what waits is always newer than what was taken. The sort is
    // stable: a list without dates is taken in its own order.
    new.sort_by_key(|index| items[*index].published_at);
    let left = new.len().saturating_sub(cap);
    let waiting: std::collections::HashSet<usize> = new.drain(new.len() - left..).collect();
    let new: std::collections::HashSet<usize> = new.into_iter().collect();
    let taken = items
        .iter()
        .enumerate()
        .filter(|(index, _)| !waiting.contains(index))
        .map(|(index, item)| {
            // Behind the bound and older than everything archived of this list: an earlier poll
            // cut it off, and to take it for news would queue a source's history.
            let past = index >= cap
                && new.contains(&index)
                && subscription.kind.has_backlog()
                && item
                    .published_at
                    .is_some_and(|published| oldest.is_some_and(|oldest| published < oldest));
            (item, if past { Entry::Past } else { Entry::Listed })
        })
        .collect();
    Ok(Taken { items: taken, left })
}

/// Most new items one poll of `kind` archives.
///
/// An indexer poll is the exception (RD-1150-05): it stops paging where it meets its archive, so
/// an entry it brought and this cap left out would sit below the next poll's stopping point and
/// never come back. Everything one indexer poll can bring is taken.
fn items_per_poll(kind: rd_core::SubscriptionKind) -> usize {
    match kind {
        rd_core::SubscriptionKind::Indexer => rd_subscription::MAX_INDEXER_ITEMS,
        _ => rd_core::MAX_ITEMS_PER_POLL,
    }
}

/// The archive rows of one poll's items: each accepted or skipped, with the reason why.
pub(super) fn item_records(
    subscription: &Subscription,
    items: &[(&rd_subscription::DiscoveredItem, Entry)],
    primed: bool,
    now: rd_core::Timestamp,
) -> Vec<NewSubscriptionItem> {
    let mut records = Vec::with_capacity(items.len());
    let filters = rd_subscription::PreparedFilters::new(&subscription.filters);
    for (item, entry) in items {
        // The adapter's own refusal (RD-190-13) is as final as a filter's, and stored the
        // same way.
        let decision = match item.refused {
            Some(reason) => Err(reason),
            None if *entry == Entry::Past => Err(rd_core::FilterReason::Backlog),
            None => filters.evaluate(
                &rd_subscription::candidate_of(item),
                subscription.backlog,
                primed,
                now,
            ),
        };
        let (state, reason) = match decision {
            // Pending even when it is about to be queued: it becomes `Queued` once the
            // LinkGrabber has it, and not a moment before.
            Ok(()) => (SubscriptionItemState::Pending, None),
            // Stored, not dropped: a rejected item that were simply not written would be
            // rediscovered on every poll forever, and the reason is what makes an
            // over-strict filter visible instead of looking like an empty channel.
            Err(reason) => (SubscriptionItemState::Skipped, Some(reason)),
        };
        records.push(NewSubscriptionItem {
            item_key: rd_subscription::key_of(item),
            title: item.title.clone(),
            url: item.url.clone(),
            published_at: item.published_at,
            duration_seconds: item.duration_seconds,
            state,
            reason,
            source_category: item.source_category.clone(),
            media_type: item.media_type.clone(),
            attributes: item.attributes.clone(),
            // Two sources, in this order (RD-101-17). The adapter reports a password only
            // when the indexer wrote a real one where the specification wants its `0`/`1`
            // flag; far more common is the SABnzbd convention in the title, which the NZB
            // import already understands but only after the title has become a file name.
            // Reading it here means a torrent hit keeps its password too.
            password: item
                .password
                .clone()
                .or_else(|| rd_files::strip_password_marker(&item.title).1),
        });
    }
    records
}
