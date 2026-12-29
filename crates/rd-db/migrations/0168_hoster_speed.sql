-- RD-1750-02: how fast each hoster delivers, one row per UTC day, hoster and delivering service.
--
-- The scheduler measures once a second in memory and adds what it measured here every few
-- seconds in one transaction, so a crash loses the last seconds and nothing before them.
--
-- hoster is a name rDownloader knows: a domain from a resolver plugin's manifest or from an
-- account's catalogue. 'other' stands for every address it does not know, whose server is
-- never written down, and '*' for all downloads together. via is the slug of the service that
-- fetched the file in the hoster's place, or '' when none did. No file, link or account.
--
-- active_ms counts the time in which at least one file was downloading, once however many were.
-- peak_bytes_per_second is the highest speed over ten seconds. line_bytes is what everything
-- together loaded in that same time. limited_ms is the part of active_ms in which a speed limit
-- of rDownloader applied, braked_ms the part in which the limit was also nearly used up.
CREATE TABLE hoster_speed (
    day TEXT NOT NULL,
    hoster TEXT NOT NULL,
    via TEXT NOT NULL DEFAULT '',
    bytes INTEGER NOT NULL DEFAULT 0,
    active_ms INTEGER NOT NULL DEFAULT 0,
    peak_bytes_per_second INTEGER NOT NULL DEFAULT 0,
    line_bytes INTEGER NOT NULL DEFAULT 0,
    limited_ms INTEGER NOT NULL DEFAULT 0,
    braked_ms INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (day, hoster, via)
) WITHOUT ROWID;
