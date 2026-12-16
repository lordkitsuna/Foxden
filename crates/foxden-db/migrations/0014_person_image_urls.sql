-- The photo URL an NFO gives for a credit (`<actor><thumb>`); the person
-- item takes the first as its primary image when it has none.
ALTER TABLE item_people ADD COLUMN image_url text;
