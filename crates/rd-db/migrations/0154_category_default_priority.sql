-- The priority a new package of a category gets when it brings none of its own (RD-1590-04):
-- -1 low, 0 normal, 1 high, as packages.priority; NULL leaves it at normal.
ALTER TABLE categories ADD COLUMN default_priority INTEGER NULL;
