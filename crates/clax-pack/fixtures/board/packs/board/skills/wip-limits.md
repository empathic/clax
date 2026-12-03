# Work-in-progress limits

A column with a `wip_limit` holds at most that many cards that are not
archived. Read the columns with `board.columns.list()` before moving
several cards into one column, and move cards out of a full column
before moving others in.

`board.move` throws `wip_limit` when the column is full. Do not retry
the same move: tell the person which column is full and what you left
where it was.
