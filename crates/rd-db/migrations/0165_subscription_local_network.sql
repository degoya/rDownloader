-- RD-1660-04: whether a subscription's entries may point into the person's own network. Every
-- subscription there is keeps doing so, which is what the default says; a new one is written with
-- the value the service decided or was sent.
ALTER TABLE subscriptions ADD COLUMN allow_local_network INTEGER NOT NULL DEFAULT 1
    CHECK (allow_local_network IN (0, 1));
