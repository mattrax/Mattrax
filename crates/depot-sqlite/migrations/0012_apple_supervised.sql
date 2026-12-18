-- Record whether an Apple device is supervised (SQLite).

ALTER TABLE apple_devices ADD COLUMN supervised INTEGER NULL;
