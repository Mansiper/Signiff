-- Where a verified move went, or the identifiers a verified rename mapped.
ALTER TABLE annotations ADD COLUMN verification_detail TEXT;
