//! The procedures whose success is recorded. Mirrors `AUDITED_PROCEDURES` in
//! `apps/api/src/auth/security-audit.ts`.

pub struct Audited {
    /// The procedure's path with dots.
    pub procedure: &'static str,
    pub event: &'static str,
    /// What kind of credential or setting changed.
    pub kind: Option<&'static str>,
    /// Input fields copied into the record, by dotted path; the last part names them there.
    /// Identifiers and choices only, never values a person typed.
    pub fields: &'static [&'static str],
}

const fn audited(
    procedure: &'static str,
    event: &'static str,
    kind: Option<&'static str>,
    fields: &'static [&'static str],
) -> Audited {
    Audited {
        procedure,
        event,
        kind,
        fields,
    }
}

pub const PROCEDURES: [Audited; 58] = [
    audited("apiKeys.create", "credential.created", Some("api_key"), &[]),
    audited(
        "apiKeys.revoke",
        "credential.deleted",
        Some("api_key"),
        &["id"],
    ),
    audited(
        "mcpClients.disconnect",
        "credential.deleted",
        Some("mcp_client"),
        &["id"],
    ),
    audited(
        "models.connect",
        "credential.created",
        Some("model"),
        &["provider"],
    ),
    audited(
        "models.organizationConnections.create",
        "credential.created",
        Some("organization_model"),
        &["provider"],
    ),
    audited(
        "models.organizationConnections.remove",
        "credential.deleted",
        Some("organization_model"),
        &["id"],
    ),
    audited(
        "organizations.vault.signIn",
        "credential.changed",
        Some("organization_login_session"),
        &["loginId"],
    ),
    audited(
        "organizations.vault.revokeSession",
        "credential.deleted",
        Some("organization_login_session"),
        &["loginId"],
    ),
    audited(
        "organizations.vault.remove",
        "credential.deleted",
        Some("organization_login_session"),
        &["loginId"],
    ),
    audited(
        "models.finishOAuth",
        "credential.created",
        Some("model"),
        &[],
    ),
    audited(
        "models.disconnect",
        "credential.deleted",
        Some("model"),
        &["provider"],
    ),
    audited("mcp.servers.create", "credential.created", Some("mcp"), &[]),
    audited(
        "mcp.servers.addAccount",
        "credential.created",
        Some("mcp"),
        &[],
    ),
    audited(
        "mcp.servers.createForBots",
        "credential.created",
        Some("mcp"),
        &[],
    ),
    audited(
        "mcp.servers.createInSpaces",
        "credential.created",
        Some("mcp"),
        &[],
    ),
    audited(
        "mcp.servers.createForOrganization",
        "credential.created",
        Some("mcp"),
        &[],
    ),
    audited(
        "mcp.servers.connect",
        "credential.created",
        Some("mcp"),
        &["botId"],
    ),
    audited(
        "mcp.servers.update",
        "credential.changed",
        Some("mcp"),
        &["id"],
    ),
    audited(
        "mcp.servers.save",
        "credential.changed",
        Some("mcp"),
        &["id"],
    ),
    audited(
        "mcp.servers.remove",
        "credential.deleted",
        Some("mcp"),
        &["id"],
    ),
    audited(
        "mcp.oauth.complete",
        "credential.created",
        Some("mcp_oauth"),
        &[],
    ),
    audited(
        "mcp.oauth.disconnect",
        "credential.deleted",
        Some("mcp_oauth"),
        &["serverId"],
    ),
    audited(
        "capabilities.install",
        "credential.created",
        Some("connector"),
        &["kind"],
    ),
    audited(
        "capabilities.deviceFlow.poll",
        "credential.created",
        Some("connector"),
        &[],
    ),
    audited(
        "capabilities.remove",
        "credential.deleted",
        Some("connector"),
        &["id"],
    ),
    audited(
        "connections.revoke",
        "credential.deleted",
        Some("connection"),
        &["connectionId"],
    ),
    audited(
        "integrationSetup.save",
        "credential.changed",
        Some("integration_provider"),
        &[],
    ),
    audited(
        "messaging.deployment.save",
        "credential.changed",
        Some("deployment_messaging"),
        &["provider"],
    ),
    audited(
        "messaging.deployment.setEnabled",
        "credential.changed",
        Some("deployment_messaging"),
        &["provider", "enabled"],
    ),
    audited(
        "messaging.deployment.remove",
        "credential.deleted",
        Some("deployment_messaging"),
        &["provider"],
    ),
    audited(
        "cloudAccounts.connect",
        "credential.changed",
        Some("cloud_account"),
        &["provider"],
    ),
    audited(
        "cloudAccounts.disconnect",
        "credential.deleted",
        Some("cloud_account"),
        &["provider"],
    ),
    audited(
        "agentSecrets.put",
        "credential.changed",
        Some("agent_secret"),
        &[],
    ),
    audited(
        "agentSecrets.remove",
        "credential.deleted",
        Some("agent_secret"),
        &["id"],
    ),
    audited(
        "botSecrets.put",
        "credential.changed",
        Some("bot_secret"),
        &["botId", "destination.name"],
    ),
    audited(
        "botSecrets.remove",
        "credential.deleted",
        Some("bot_secret"),
        &["botId", "name"],
    ),
    audited(
        "vault.put",
        "credential.changed",
        Some("vault_credential"),
        &["scope", "destination.name"],
    ),
    audited(
        "vault.remove",
        "credential.deleted",
        Some("vault_credential"),
        &["scope", "name"],
    ),
    audited(
        "bots.rotateWebhookSecret",
        "credential.changed",
        Some("webhook"),
        &["botId"],
    ),
    audited(
        "voice.connect",
        "credential.created",
        Some("voice"),
        &["provider"],
    ),
    audited(
        "voice.disconnect",
        "credential.deleted",
        Some("voice"),
        &["provider"],
    ),
    audited(
        "memory.connectProvider",
        "credential.created",
        Some("memory"),
        &[],
    ),
    audited(
        "memory.updateProvider",
        "credential.changed",
        Some("memory"),
        &[],
    ),
    audited(
        "memory.disconnectProvider",
        "credential.deleted",
        Some("memory"),
        &[],
    ),
    audited(
        "paymentWallet.connect",
        "credential.changed",
        Some("payment_wallet"),
        &[],
    ),
    audited(
        "paymentWallet.disconnect",
        "credential.deleted",
        Some("payment_wallet"),
        &[],
    ),
    audited(
        "deployment.update",
        "deployment.settings.changed",
        None,
        &["signupsEnabled", "computerHost"],
    ),
    audited(
        "updater.apply",
        "deployment.settings.changed",
        Some("server_update"),
        &[],
    ),
    audited(
        "computerProvider.update",
        "credential.changed",
        Some("computer_provider"),
        &["provider"],
    ),
    audited(
        "computerProvider.account.update",
        "credential.changed",
        Some("computer_provider"),
        &["provider"],
    ),
    audited(
        "mcp.assignments.approve",
        "approval.decided",
        Some("mcp"),
        &["botId", "serverId"],
    ),
    audited(
        "mcp.assignments.dismiss",
        "approval.decided",
        Some("mcp"),
        &["botId", "serverId"],
    ),
    audited(
        "approvalRules.set",
        "approval.policy.changed",
        None,
        &["effect", "matchKind"],
    ),
    audited(
        "approvalRules.remove",
        "approval.policy.changed",
        None,
        &["id"],
    ),
    audited(
        "models.setRole",
        "approval.policy.changed",
        None,
        &["role", "scope"],
    ),
    audited(
        "autoReview.set",
        "approval.policy.changed",
        None,
        &["enabled", "skipApprovals"],
    ),
    audited(
        "spendingLimit.set",
        "approval.policy.changed",
        Some("spending_limit"),
        &["limit.currency", "limit.period"],
    ),
    audited(
        "spaceSettings.setOverride",
        "approval.policy.changed",
        None,
        &["setting", "enabled"],
    ),
];
