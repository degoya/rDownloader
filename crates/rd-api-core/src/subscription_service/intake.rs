//! The one path from a subscription item into the LinkGrabber.
//!
//! Split out of `subscription_service.rs` for size (RD-110-37); the items are unchanged and
//! are re-exported from the parent module, so every path into them stayed the same.

use rd_db::Database;

use crate::{ApiError, link_check_service::LinkCheckService};

/// The handles the intake needs, so the poll loop and the review action share one path.
pub struct SubscriptionIntake<'a> {
    pub database: &'a Database,
    pub link_check: &'a LinkCheckService,
    pub media_settings: &'a rd_media::SharedMediaSettings,
    pub gallery_settings: &'a rd_gallery::SharedGallerySettings,
}

/// Hands subscription URLs to the ordinary LinkGrabber intake.
///
/// Deliberately the same path a pasted link takes: routing rules, categories, the online
/// check and the review list all apply, and a subscription gets no privileges a person does
/// not have. Both ways an item can be accepted come through here — the automatic poll, and a
/// person queueing a reviewed item — because an item that only changed state in the database
/// never reaches the LinkGrabber at all.
///
/// The subscription's `priority`, when set, counts as chosen (owner, 2026-12-18;
/// RD-1600-02): the packages keep it, and a category change leaves it as it is, the same as a
/// priority a person picked (RD-1590-06). `None`: they take their category's default, as a
/// pasted link's do (owner, 2026-12-20; RD-1600-08).
///
/// How far the links may reach is the subscription's choice (RD-1660-04): as a pasted link,
/// because people subscribe to services of their own, at home and on this machine, and those link
/// to themselves; or the internet only, held by the rule of a proposed link (RD-150-03).
pub async fn hand_urls_to_intake(
    intake: &SubscriptionIntake<'_>,
    subscription: &rd_core::Subscription,
    links: Vec<crate::collector_intake::DeclaredLink>,
    category_id: Option<rd_core::CategoryId>,
) -> Result<(), ApiError> {
    let media = intake.media_settings.read().await.clone();
    let gallery = intake.gallery_settings.read().await.clone();
    crate::collector_intake::submit_plain_links_as(
        crate::collector_intake::PlainIntake {
            database: intake.database,
            link_check: intake.link_check,
            media: &media,
            gallery: &gallery,
            source: rd_core::IngressSource::Subscription,
            source_label: Some(subscription.name.clone()),
            category_id,
            priority: subscription.priority,
            reach: subscription.entry_reach(),
        },
        links,
    )
    .await
    .map(|_| ())
}
