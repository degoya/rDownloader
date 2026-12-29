-- How often in a row the hoster itself refused this download's requests, for a hoster that asks
-- programs to stop after a few tries (RD-1730-10).
ALTER TABLE downloads ADD COLUMN refused_tries INTEGER NOT NULL DEFAULT 0;
