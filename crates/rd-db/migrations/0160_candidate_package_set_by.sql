-- Who put a LinkGrabber link into its package (RD-1630-07): NULL the grouping, which may group it
-- again; 'hand' somebody who moved it; 'rule' a LinkFilter rule that names a package. A regroup
-- leaves the latter two where they are. Links listed before this column count as grouped.
ALTER TABLE link_candidates ADD COLUMN package_set_by TEXT;
