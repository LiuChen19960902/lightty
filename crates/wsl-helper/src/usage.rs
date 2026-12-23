use crate::usage_audit::{AuditConfig, AuditService};
use crate::usage_root::{RootTokenConfig, RootTokenService};
use protocol::{HelperError, HelperRequest, HelperResponse};

/// 独立处理 AI Agent 行为审计数据面（与多 Agent Token 统计线程完全隔离）。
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
            _ => Err("不支持的审计请求".into()),
        }
        .map_err(|message| HelperError::Io { message })?;
        Ok(HelperResponse::JsonPayload { json })
    }
}

/// 独立处理多 Agent Token 用量统计数据面（仅只读扫描本地会话日志）。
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
            _ => Err("不支持的 Root Token 请求".into()),
        }
        .map_err(|message| HelperError::Io { message })?;
        Ok(HelperResponse::JsonPayload { json })
    }
}
