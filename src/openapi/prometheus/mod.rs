use std::sync::Arc;

use actix_web::web;
use actix_web::web::ServiceConfig;
use actix_web::{HttpRequest, HttpResponse};

use crate::common::appdata::AppShareData;
use crate::common::constant::{AUTHORIZATION_HEADER, EMPTY_ARC_STRING};
use crate::common::datetime_utils;
use crate::openapi::middle::auth_middle::{
    get_user_session, header_token, AccessInfo,
};
use crate::raft::cache::model::{CacheKey, CacheType};
use crate::user::{UserManagerReq, UserManagerResult};

pub(crate) mod api;
pub(crate) mod model;

/// Prometheus SD接口路由注册：全局/命名空间级/服务级三个GET接口
pub fn prometheus_route_config(config: &mut ServiceConfig) {
    config.service(
        web::scope("/nacos/prometheus")
            .service(web::resource("").route(web::get().to(api::metric)))
            .service(
                web::resource("/namespaceId/{namespaceId}")
                    .route(web::get().to(api::metric_namespace)),
            )
            .service(
                web::resource("/namespaceId/{namespaceId}/service/{service}")
                    .route(web::get().to(api::metric_namespace_service)),
            ),
    );
}

/// SD接口鉴权：鉴权开关关闭时匿名放行；开启时优先校验Basic Auth凭证，
/// Basic头解析或校验失败返回403，无Basic凭证时回退兼容Bearer token/accessToken
pub(crate) async fn check_sd_auth(
    req: &HttpRequest,
    app: &Arc<AppShareData>,
) -> Result<(), HttpResponse> {
    if !app.sys_config.openapi_enable_auth {
        return Ok(());
    }
    if let Some(value) = req
        .headers()
        .get(AUTHORIZATION_HEADER)
        .and_then(|v| v.to_str().ok())
    {
        if let Some(encoded) = value
            .split_once(char::is_whitespace)
            .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("Basic"))
            .map(|(_, encoded)| encoded.trim())
        {
            let valid = match decode_basic_credentials(encoded) {
                Some((username, password)) => matches!(
                    app.user_manager
                        .send(UserManagerReq::CheckUser {
                            name: Arc::new(username),
                            password,
                        })
                        .await,
                    Ok(Ok(UserManagerResult::CheckUserResult(true, _)))
                ),
                None => false,
            };
            return if valid {
                Ok(())
            } else {
                Err(forbidden_response(req, app))
            };
        }
    }
    check_sd_token_credential(req, app).await
}

/// 解码Basic凭证：base64(user:password)
fn decode_basic_credentials(encoded: &str) -> Option<(String, String)> {
    let decoded = crate::common::crypto_utils::decode_base64(encoded).ok()?;
    let text = String::from_utf8(decoded).ok()?;
    let (username, password) = text.split_once(':')?;
    Some((username.to_owned(), password.to_owned()))
}

/// 回退兼容现有client API凭证：校验逻辑与ApiCheckAuth中间件一致
async fn check_sd_token_credential(
    req: &HttpRequest,
    app: &Arc<AppShareData>,
) -> Result<(), HttpResponse> {
    let token = if let Some(token) = header_token(req.headers()) {
        token
    } else if let Ok(info) = serde_urlencoded::from_str::<AccessInfo>(req.query_string()) {
        Arc::new(info.access_token.to_string())
    } else {
        EMPTY_ARC_STRING.clone()
    };
    if token.is_empty() {
        return Err(forbidden_response(req, app));
    }
    match get_user_session(app, CacheKey::new(CacheType::ApiTokenSession, token)).await {
        Ok(Some(_)) => Ok(()),
        _ => Err(forbidden_response(req, app)),
    }
}

/// 403响应，沿用现有openapi鉴权中间件的手写JSON风格
fn forbidden_response(req: &HttpRequest, app: &Arc<AppShareData>) -> HttpResponse {
    let body = format!(
        "{{\"timestamp\":\"{}\",\"status\":403,\"error\":\"Forbidden\",\"message\":\"unknown user!\",\"path\":\"{}\"}}",
        datetime_utils::get_now_timestamp_str(&app.timezone_offset),
        req.path()
    );
    HttpResponse::Forbidden()
        .insert_header(("Content-Type", "application/json;charset=UTF-8"))
        .body(body)
}
