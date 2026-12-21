-- Whether a subscription chose its packages' priority (RD-1600-08). 0: it has none, and its
-- packages take their category's default_priority (0154) like a pasted link; 1: `priority` is
-- the subscription's own and counts as chosen (RD-1600-02). Existing rows keep their value as
-- chosen (owner, 2026-12-20: unset only where that is certain): a `normal` somebody picked is
-- stored like the default one, and `low` or `high` was always picked.
ALTER TABLE subscriptions ADD COLUMN priority_chosen INTEGER NOT NULL DEFAULT 1;
