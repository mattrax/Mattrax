CREATE TABLE `deployment_identity` (
	`id` varchar(255) PRIMARY KEY,
	`public_key` varchar(64) NOT NULL,
	`fingerprint` varchar(255) NOT NULL,
	`algorithm` varchar(16) NOT NULL DEFAULT 'Ed25519',
	`sealed_private_key` text NOT NULL,
	`created_at` datetime(3) NOT NULL,
	`updated_at` datetime(3) NOT NULL,
	`rotated_at` datetime(3),
	CONSTRAINT `deployment_identity_fingerprint_unique` UNIQUE INDEX(`fingerprint`)
);
