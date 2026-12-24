-- RD-1650-30: what a cleared history leaves behind, so that an automatic subscription does not
-- load again what it had already. `key_hash` is a hash of the item's key, because a key can be the
-- item's address; nothing here says what the item was. `missed_days` counts the days on which the
-- source listed other items and not this one, `counted_at` is the last day it was counted or
-- listed; an item missed for long enough is deleted.
CREATE TABLE subscription_cleared_items (
    subscription_id TEXT NOT NULL REFERENCES subscriptions(id) ON DELETE CASCADE,
    key_hash TEXT NOT NULL,
    missed_days INTEGER NOT NULL DEFAULT 0,
    counted_at TEXT NOT NULL,
    PRIMARY KEY (subscription_id, key_hash)
) WITHOUT ROWID;
