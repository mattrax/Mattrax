import type { MysqlFixture } from "../../enterprise-backend/tests/mysql.js";

/**
 * The tables the policy deployment query reads.
 *
 * Shared by the SQL parity suite and the handler integration test so both
 * exercise the same column types and names against real MySQL.
 */
export const createPolicyDeploymentMysqlTables = async (fixture: MysqlFixture) => {
  const statements = [
    "CREATE TABLE `user` (id varchar(255) PRIMARY KEY, organization_id varchar(255) NOT NULL, disabled boolean NOT NULL DEFAULT false)",
    "CREATE TABLE device (id varchar(255) PRIMARY KEY, organization_id varchar(255) NOT NULL, name varchar(255) NOT NULL, proto varchar(16) NOT NULL)",
    "CREATE TABLE device_apple (device_id varchar(255) PRIMARY KEY, declaration_mode varchar(16))",
    "CREATE TABLE device_declaration (device_id varchar(255) NOT NULL, identifier varchar(512) NOT NULL, valid varchar(32) NOT NULL, active boolean NOT NULL DEFAULT false, server_token text, updated_at datetime(3) NOT NULL, PRIMARY KEY (device_id, identifier))",
    "CREATE TABLE device_command (device_id varchar(255) NOT NULL, request_type varchar(64) NOT NULL, status varchar(32) NOT NULL, updated_at datetime(3) NOT NULL)",
    "CREATE TABLE enterprise_group (id varchar(255) PRIMARY KEY, organization_id varchar(255) NOT NULL)",
    "CREATE TABLE group_device (group_id varchar(255) NOT NULL, device_id varchar(255) NOT NULL, PRIMARY KEY (group_id, device_id))",
    "CREATE TABLE group_exclusion (group_id varchar(255) NOT NULL, target varchar(16) NOT NULL, target_id varchar(255) NOT NULL, PRIMARY KEY (group_id, target, target_id))",
    "CREATE TABLE group_policy (group_id varchar(255) NOT NULL, policy_id varchar(255) NOT NULL, mode varchar(16) NOT NULL DEFAULT 'include', PRIMARY KEY (group_id, policy_id))",
    "CREATE TABLE device_policy (device_id varchar(255) NOT NULL, policy_id varchar(255) NOT NULL, mode varchar(16) NOT NULL DEFAULT 'include', PRIMARY KEY (device_id, policy_id))",
    "CREATE TABLE user_group_member (group_id varchar(255) NOT NULL, user_id varchar(255) NOT NULL, PRIMARY KEY (group_id, user_id))",
    "CREATE TABLE user_group_policy (organization_id varchar(255) NOT NULL, group_id varchar(255) NOT NULL, policy_id varchar(255) NOT NULL, mode varchar(16) NOT NULL DEFAULT 'include', PRIMARY KEY (group_id, policy_id))",
    "CREATE TABLE user_policy (organization_id varchar(255) NOT NULL, user_id varchar(255) NOT NULL, policy_id varchar(255) NOT NULL, mode varchar(16) NOT NULL DEFAULT 'include', PRIMARY KEY (user_id, policy_id))",
    "CREATE TABLE device_user (organization_id varchar(255) NOT NULL, device_id varchar(255) NOT NULL, user_id varchar(255) NOT NULL, PRIMARY KEY (device_id, user_id))",
  ];

  for (const statement of statements) await fixture.query(statement);
};
