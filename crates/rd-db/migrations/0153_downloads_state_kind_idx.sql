-- RD-1560-20: the startable rows of a few kinds, read by every dispatch pass while each counted
-- place is taken (a live recording or a pooled Usenet file may still start then). Through
-- `downloads_state_idx` alone, SQLite looked at every waiting row to compare its kind.
CREATE INDEX downloads_state_kind_idx ON downloads(state, kind);
