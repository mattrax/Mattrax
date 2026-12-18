-- File scopes were folded into deployment scopes (MySQL 8).

UPDATE sessions
SET scopes = trim(replace(replace(scopes, 'files:read', 'deployments:read'), 'files:write', 'deployments:write'));

UPDATE oauth_requests
SET scopes = trim(replace(replace(scopes, 'files:read', 'deployments:read'), 'files:write', 'deployments:write'));
