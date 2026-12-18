-- Record whether an Apple device is supervised (MySQL 8).

ALTER TABLE apple_devices ADD COLUMN supervised TINYINT NULL;
