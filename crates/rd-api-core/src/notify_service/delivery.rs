//! The delivery side: the outbox sweep and one attempt at one target.

use super::*;

impl NotificationService {
    /// Works the delivery queue every [`SWEEP`] until the service's stop (RD-1560-08).
    pub(super) fn start_delivering(&self) {
        let service = self.clone();
        crate::background::periodic(
            "notification_delivery",
            Duration::ZERO,
            SWEEP,
            self.inner.shutdown.clone(),
            move || service.clone().delivery_round(),
        );
    }

    async fn delivery_round(self) {
        if let Err(error) = self.sweep().await {
            tracing::warn!(%error, "notification delivery sweep failed");
        }
    }

    pub(super) async fn sweep(&self) -> anyhow::Result<()> {
        let now = rd_core::Timestamp::now();
        // Quiet hours group deliveries rather than dropping them: the queue keeps filling, and
        // what it held is one summary per target when the window ends (RD-1260-04).
        if self.inner.power.defers_notifications(now).await {
            return Ok(());
        }
        let waiting = self.inner.database.due_notification_deliveries(now).await?;
        if waiting.is_empty() {
            return Ok(());
        }
        let targets = self.inner.database.list_notification_targets().await?;
        // One attempt per target at a time: a target that times out must not stall the sweep for
        // every other one. The targets are claimed in the order their deliveries came due.
        let mut claimed: Vec<NotificationTarget> = Vec::new();
        {
            let mut in_flight = self.inner.in_flight.lock().await;
            for delivery in &waiting {
                if let Some(target) = targets
                    .iter()
                    .find(|target| target.id == delivery.target_id && target.enabled)
                    && in_flight.insert(target.id)
                {
                    claimed.push(target.clone());
                }
            }
        }
        if claimed.is_empty() {
            return Ok(());
        }
        // Read again now that the targets are ours: an attempt that ended between the read above
        // and the claim has recorded its deliveries by now, and they are not due any more.
        let due = match self.inner.database.due_notification_deliveries(now).await {
            Ok(due) => due,
            Err(error) => {
                let mut in_flight = self.inner.in_flight.lock().await;
                for target in &claimed {
                    in_flight.remove(&target.id);
                }
                return Err(error);
            }
        };
        for target in claimed {
            let deliveries = due
                .iter()
                .filter(|delivery| delivery.target_id == target.id)
                .cloned()
                .collect();
            // Nothing left to deliver releases the target again.
            let batch = self.next_batch(deliveries).await;
            let service = self.clone();
            tokio::spawn(async move {
                service.attempt(batch, target).await;
            });
        }
        Ok(())
    }

    /// What one attempt at a target carries: everything quiet hours held back for it, as one
    /// summary, or else the oldest due delivery. A delivery counts as held when it was queued
    /// while notifications waited.
    async fn next_batch(&self, deliveries: Vec<Delivery>) -> Vec<Delivery> {
        let mut held = Vec::new();
        let mut first = None;
        for delivery in deliveries {
            if self
                .inner
                .power
                .defers_notifications(delivery.created_at)
                .await
            {
                held.push(delivery);
            } else if first.is_none() {
                first = Some(delivery);
            }
        }
        if held.is_empty() {
            first.into_iter().collect()
        } else {
            held
        }
    }

    /// Delivers `batch` -- one delivery, or a quiet-hours summary of several -- and records the
    /// outcome on each of them.
    pub(super) async fn attempt(&self, batch: Vec<Delivery>, target: NotificationTarget) {
        let language = notification_language(&self.inner.database).await;
        let Some(message) = rd_notify::quiet_summary(&batch, language) else {
            self.inner.in_flight.lock().await.remove(&target.id);
            return;
        };
        let config = target_config(&target);
        // A summary names no single package, so a media server refreshes its whole library.
        let package_path = match batch.as_slice() {
            [only] => only.package_path.clone(),
            _ => None,
        };
        let outcome = if target.kind == rd_notify::TargetKind::Plugin {
            self.deliver_through_plugin(&target, &config, &message, package_path.as_deref())
                .await
        } else if target.kind == rd_notify::TargetKind::WebPush {
            self.deliver_web_push(&message, false).await
        } else {
            match self.resolve_secret(&target).await {
                Ok(secret) => {
                    let vendor = vendor_directory(&self.inner.database).await;
                    rd_notify::send(
                        &super::webhook_reach(&target),
                        &target,
                        &config,
                        &message,
                        secret.as_ref(),
                        vendor.as_deref(),
                    )
                    .await
                }
                Err(unreadable) => unreadable,
            }
        };
        for delivery in batch {
            let attempt = delivery.attempt.saturating_add(1);
            let (state, next) = settle(&outcome, attempt, rd_core::Timestamp::now());
            if state == DeliveryState::Failed {
                // Repeated failure is worth surfacing: a target nobody notices is broken is
                // worse than no target at all.
                tracing::warn!(
                    target = %target.name,
                    attempts = attempt,
                    status = ?outcome.status,
                    "notification target gave up"
                );
            }
            if let Err(error) = self
                .inner
                .database
                .record_notification_attempt(
                    delivery.id,
                    state,
                    attempt,
                    next,
                    outcome.status,
                    outcome.excerpt.clone(),
                )
                .await
            {
                tracing::warn!(%error, "delivery attempt could not be recorded");
            }
        }
        // Only now: until the outcome is recorded the deliveries still read as due, and a sweep
        // that could claim the target would send them a second time.
        self.inner.in_flight.lock().await.remove(&target.id);
    }
}
