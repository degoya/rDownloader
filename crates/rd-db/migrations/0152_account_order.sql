-- RD-1540-02: the order in which multihoster accounts are offered a link, set by hand. The
-- accounts there are numbered in the order they were listed in before: by provider, then label.
-- A new account is written behind the last one.
ALTER TABLE accounts ADD COLUMN sort_order INTEGER NOT NULL DEFAULT 0;
UPDATE accounts SET sort_order = (
    SELECT COUNT(*) FROM accounts AS earlier
    WHERE earlier.provider < accounts.provider
       OR (earlier.provider = accounts.provider AND earlier.label < accounts.label)
       OR (earlier.provider = accounts.provider AND earlier.label = accounts.label
           AND earlier.id < accounts.id)
);
-- RD-1540-01: whether a download's account was named by hand (the REST or MCP request named
-- one). Such a download keeps it; any other is given an account at each start, from the
-- accounts that cover its hoster and are not held for it.
ALTER TABLE downloads ADD COLUMN account_fixed INTEGER NOT NULL DEFAULT 0;
