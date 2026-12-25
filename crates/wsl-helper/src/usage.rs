use crate::usage_audit::{AuditConfig, AuditService};
use crate::usage_root::{RootTokenConfig, RootTokenService};
use protocol::{HelperError, HelperRequest, HelperResponse};

/// Handles the Claude behavior audit data plane independently (fully isolated from the Root Token thread).
pub struct AuditWorker {
    service: AuditService,
}

impl AuditWorker {
    pub fn new() -> Self {
        Self {
            service: AuditService::new(AuditConfig::default_config()),
        }
    }

    pub fn handle(&mut self, request: HelperRequest) -> Result<HelperResponse, HelperError> {
        let json = match request {
            HelperRequest::UsageAuditSummary { force_refresh } => {
                self.service.summary_json(force_refresh)
            }
            HelperRequest::UsageAuditToolDetail { id } => self.service.tool_detail_json(&id),
            HelperRequest::UsageAuditSearch { query } => self.service.search_tool_ids_json(&query),
            _ => Err("unsupported audit request".into()),
        }
        .map_err(|message| HelperError::Io { message })?;
        Ok(HelperResponse::JsonPayload { json })
    }
}

/// Handles the Root Token data plane independently (never touches behavior audit store or sing-box).
pub struct RootTokenWorker {
    service: RootTokenService,
}

impl RootTokenWorker {
    pub fn new() -> Self {
        Self {
            service: RootTokenService::new(RootTokenConfig::default_config()),
        }
    }

    pub fn handle(&mut self, request: HelperRequest) -> Result<HelperResponse, HelperError> {
        let json = match request {
            HelperRequest::UsageRootTokens { force_refresh } => {
                self.service.summary_json(force_refresh)
            }
            _ => Err("unsupported Root Token request".into()),
        }
        .map_err(|message| HelperError::Io { message })?;
        Ok(HelperResponse::JsonPayload { json })
    }
}
