-- The note of `ack_feedback`, and the revision a comment was written on.
ALTER TABLE feedback ADD COLUMN note TEXT;
ALTER TABLE feedback ADD COLUMN revision INTEGER;
