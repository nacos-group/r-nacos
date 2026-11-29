use std::sync::Arc;

use crate::grpc::HandlerResult;
use crate::{
    common::appdata::AppShareData,
    grpc::{
        api_model::InstanceRequest,
        handler::naming_instance::{handle_instance_body, DE_REGISTER_INSTANCE, REGISTER_INSTANCE},
        nacos_proto::Payload,
        PayloadHandler, RequestMeta,
    },
};
use async_trait::async_trait;

/// 校验持久实例请求 type, 仅支持注册与注销; 其余类型视为非法参数
pub(crate) fn validate_type(r#type: Option<&str>) -> Result<(), String> {
    match r#type {
        Some(REGISTER_INSTANCE) | Some(DE_REGISTER_INSTANCE) => Ok(()),
        other => Err(format!(
            "invalid service type: {}, only support {} or {}",
            other.unwrap_or("None"),
            REGISTER_INSTANCE,
            DE_REGISTER_INSTANCE
        )),
    }
}

pub struct PersistentInstanceRequestHandler {
    app_data: Arc<AppShareData>,
}

impl PersistentInstanceRequestHandler {
    pub fn new(app_data: Arc<AppShareData>) -> Self {
        Self { app_data }
    }
}

#[async_trait]
impl PayloadHandler for PersistentInstanceRequestHandler {
    async fn handle(
        &self,
        request_payload: Payload,
        request_meta: RequestMeta,
    ) -> anyhow::Result<HandlerResult> {
        let body_vec = request_payload.body.unwrap_or_default().value;
        let request: InstanceRequest = serde_json::from_slice(&body_vec)?;
        if let Err(err) = validate_type(request.r#type.as_deref()) {
            return Ok(HandlerResult::error(400, err));
        }
        handle_instance_body(&self.app_data, request, request_meta).await
    }
}

#[cfg(test)]
mod tests {
    use super::validate_type;

    #[test]
    fn test_validate_type_accept_register_and_deregister() {
        assert!(validate_type(Some("registerInstance")).is_ok());
        assert!(validate_type(Some("deregisterInstance")).is_ok());
    }

    #[test]
    fn test_validate_type_reject_unknown_type() {
        let err = validate_type(Some("unknownType")).unwrap_err();
        assert!(err.contains("unknownType"));
    }

    #[test]
    fn test_validate_type_reject_none() {
        let err = validate_type(None).unwrap_err();
        assert!(err.contains("None"));
    }
}
