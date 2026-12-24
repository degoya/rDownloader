-- RD-1650-18: from which byte on a download makes progress for its retry count.
--
-- retry_mark: the bytes confirmed on the disk when the count last started, or what a restart from
-- zero gave up since, whichever is more. A download that has confirmed enough beyond it starts its
-- count anew and moves the mark there; bytes loaded a second time stay below it and are no
-- progress. Only a reset by hand sets it back to 0.
ALTER TABLE downloads ADD COLUMN retry_mark INTEGER NOT NULL DEFAULT 0;
