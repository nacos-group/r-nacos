use crate::cache::actor_model::CacheManagerRaftResult;
use crate::common::appdata::AppShareData;
use crate::common::constant::{ACCESS_TOKEN_HEADER, AUTHORIZATION_HEADER, EMPTY_ARC_STRING};
use crate::common::datetime_utils;
use crate::common::model::TokenSession;
use crate::metrics::core::MetricsManager;
use crate::metrics::metrics_key::MetricsKey;
use crate::metrics::model::{MetricsItem, MetricsRecord, MetricsRequest};
use crate::raft::cache::model::{CacheKey, CacheType};
use crate::raft::cluster::model::{RouterRequest, RouterResponse};
use actix::Addr;
use actix_http::body::EitherBody;
use actix_http::HttpMessage;
use actix_web::dev::{Service, ServiceRequest, ServiceResponse, Transform};
use actix_web::{dev, web, Error, HttpResponse};
use futures_util::future::LocalBoxFuture;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::future::{ready, Ready};
use std::sync::Arc;
use std::time::SystemTime;

lazy_static::lazy_static! {
    pub static ref IGNORE_PATH: Vec<&'static str> = {
        #[cfg_attr(not(feature = "debug"), allow(unused_mut))]
        let mut v = vec![
            "/nacos/v1/auth/login", "/nacos/v1/auth/users/login","/nacos/v3/auth/user/login","/rnacos/v1/auth/user/login" ,"/nacos/metrics","/nacos/v1/raft/close-write"
        ];
        #[cfg(feature = "debug")]
        v.push("/nacos/v1/raft/inject-error");
        v
    };
    pub static ref API_PATH: Regex = Regex::new(r"(?i)/nacos/.*").unwrap();
    pub static ref R_NACOS_API_PATH: Regex = Regex::new(r"(?i)/rnacos/v1/.*").unwrap();
    pub static ref IGNORE_METRICS_PATH: Vec<&'static str> = vec![
        "/nacos/v1/cs/configs/listener"
    ];
    //Prometheus SD路径前缀豁免：通用token校验跳过，鉴权由prometheus模块自行实现
    pub static ref IGNORE_PREFIX_PATH: Vec<&'static str> = vec!["/nacos/prometheus"];
    //pub static ref PARM_AUTH_TOKEN: Regex = Regex::new(r"accessToken=(\w*)").unwrap();
}

#[derive(Clone)]
pub struct ApiCheckAuth {
    app_share_data: Arc<AppShareData>,
}

impl ApiCheckAuth {
    pub fn new(app_share_data: Arc<AppShareData>) -> Self {
        Self { app_share_data }
    }
}

impl<S, B> Transform<S, ServiceRequest> for ApiCheckAuth
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error> + 'static,
    S::Future: 'static,
    B: 'static,
{
    type Response = ServiceResponse<EitherBody<B>>;
    type Error = Error;
    type InitError = ();
    type Transform = ApiCheckAuthMiddleware<S>;
    type Future = Ready<Result<Self::Transform, Self::InitError>>;

    fn new_transform(&self, service: S) -> Self::Future {
        ready(Ok(ApiCheckAuthMiddleware {
            service: Arc::new(service),
            app_share_data: self.app_share_data.clone(),
        }))
    }
}

#[derive(Clone)]
pub struct ApiCheckAuthMiddleware<S> {
    service: Arc<S>,
    app_share_data: Arc<AppShareData>,
}

impl<S, B> Service<ServiceRequest> for ApiCheckAuthMiddleware<S>
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error> + 'static,
    S::Future: 'static,
    B: 'static,
{
    type Response = ServiceResponse<EitherBody<B>>;
    type Error = Error;
    type Future = LocalBoxFuture<'static, Result<Self::Response, Self::Error>>;

    dev::forward_ready!(service);

    fn call(&self, req: ServiceRequest) -> Self::Future {
        let start = SystemTime::now();
        let mut request = req;
        let enable_auth = self.app_share_data.sys_config.openapi_enable_auth;
        let path = request.path();
        let is_check_path = if enable_auth {
            (API_PATH.is_match(path) || R_NACOS_API_PATH.is_match(path))
                && !IGNORE_PATH.contains(&path)
                && !IGNORE_PREFIX_PATH.iter().any(|p| path.starts_with(p))
        } else {
            true
        };
        let ignore_metrics = IGNORE_METRICS_PATH.contains(&path);
        let app_share_data = self.app_share_data.clone();
        let service = self.service.clone();
        Box::pin(async move {
            let offset = &app_share_data.timezone_offset;
            let token = if enable_auth && is_check_path {
                if let Some(token) = header_token(request.headers()) {
                    token
                } else if let Ok(info) =
                    serde_urlencoded::from_str::<AccessInfo>(request.query_string())
                {
                    Arc::new(info.access_token.to_string())
                } else {
                    peek_body_token(&mut request).await
                }
            } else {
                EMPTY_ARC_STRING.clone()
            };
            let pass = if !enable_auth || !is_check_path {
                true
            } else if token.is_empty() {
                false
            } else if let Ok(Some(session)) = get_user_session(
                &app_share_data,
                CacheKey::new(CacheType::ApiTokenSession, token.clone()),
            )
            .await
            {
                request.extensions_mut().insert(session);
                true
            } else {
                false
            };
            //log::info!( "open api auth: {}|{}|{}|{}|{}|{}", &token, open_auth, is_check_path, pass, request.path(), request.query_string() );
            if pass {
                let res = service.call(request);
                // forwarded responses map to "left" body
                //record_req_metrics(&app_share_data.metrics_manager,duration,false);
                //res.await.map(ServiceResponse::map_into_left_body)
                res.await.map(move |item| {
                    let success = item.response().status().as_u16() < 400;
                    let duration = SystemTime::now()
                        .duration_since(start)
                        .unwrap_or_default()
                        .as_secs_f64();
                    if !ignore_metrics {
                        record_req_metrics(&app_share_data.metrics_manager, duration, success);
                    }
                    ServiceResponse::map_into_left_body(item)
                })
            } else {
                //没有登录
                let body=format!("{{\"timestamp\":\"{}\",\"status\":403,\"error\":\"Forbidden\",\"message\":\"unknown user!\",\"path\":\"{}\"}}"
                                 ,datetime_utils::get_now_timestamp_str(offset),request.path());
                let response = HttpResponse::Forbidden()
                    .insert_header(("Content-Type", "application/json;charset=UTF-8"))
                    .body(body)
                    //.json(ApiResult::<()>::error("AUTH_ERROR".to_owned(), None))
                    .map_into_right_body();
                let (http_request, _pl) = request.into_parts();
                let res = ServiceResponse::new(http_request, response);
                let duration = SystemTime::now()
                    .duration_since(start)
                    .unwrap_or_default()
                    .as_secs_f64();
                record_req_metrics(&app_share_data.metrics_manager, duration, false);
                Ok(res)
            }
        })
    }
}

/// 从请求头提取token：Authorization(Bearer或裸token)优先，其次accessToken头
pub(crate) fn header_token(headers: &actix_web::http::header::HeaderMap) -> Option<Arc<String>> {
    if let Some(value) = headers.get(AUTHORIZATION_HEADER) {
        let value = value.to_str().unwrap_or_default();
        let token = value
            .split_once(char::is_whitespace)
            .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("Bearer"))
            .map_or(value, |(_, token)| token.trim());
        Some(Arc::new(token.to_owned()))
    } else {
        headers
            .get(ACCESS_TOKEN_HEADER)
            .map(|value| Arc::new(value.to_str().unwrap_or_default().to_owned()))
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AccessInfo<'a> {
    pub access_token: &'a str,
}

async fn peek_body_token(request: &mut ServiceRequest) -> Arc<String> {
    let mut result = EMPTY_ARC_STRING.clone();
    if request.method().as_str() == "GET" {
        return result;
    }
    if let Ok(p) = request.extract::<web::Payload>().await {
        if let Ok(v) = p.to_bytes().await {
            //let body_str = String::from_utf8_lossy(v.as_ref());
            //log::info!("body info: {}",body_str.as_ref());
            if let Ok(info) = serde_urlencoded::from_bytes::<AccessInfo>(v.as_ref()) {
                result = Arc::new(info.access_token.to_string())
            }
            request.set_payload(bytes_to_payload(v));
        }
    };
    result
}

fn bytes_to_payload(buf: web::Bytes) -> dev::Payload {
    let (_, mut pl) = actix_http::h1::Payload::create(true);
    pl.unread_data(buf);
    dev::Payload::from(pl)
}

/// 按CacheKey查询ApiTokenSession会话，供通用中间件与SD模块鉴权共用
pub(crate) async fn get_user_session(
    app_share_data: &Arc<AppShareData>,
    key: CacheKey,
) -> anyhow::Result<Option<Arc<TokenSession>>> {
    /*
    let req = CacheManagerReq::Get(key);
    match app_share_data.cache_manager.send(req).await?? {
        CacheManagerResult::Value(CacheValue::ApiTokenSession(session)) => Ok(Some(session)),
        _ => Ok(None),
    }
    */
    let req = crate::cache::actor_model::CacheManagerLocalReq::Get(key);
    if let CacheManagerRaftResult::Value(crate::cache::model::CacheValue::ApiTokenSession(
        session,
    )) = app_share_data
        .direct_cache_manager
        .send(req.clone())
        .await??
    {
        Ok(Some(session))
    } else {
        //再尝试从raft主节点中获取
        if let RouterResponse::CacheQueryResult {
            result:
                CacheManagerRaftResult::Value(crate::cache::model::CacheValue::ApiTokenSession(v)),
        } = app_share_data
            .raft_request_route
            .request_from_main(app_share_data, RouterRequest::CacheQuery { req })
            .await?
        {
            Ok(Some(v))
        } else {
            Ok(None)
        }
    }
}

fn record_req_metrics(metrics_manager: &Addr<MetricsManager>, duration: f64, _success: bool) {
    metrics_manager.do_send(MetricsRequest::BatchRecord(vec![
        MetricsItem::new(
            MetricsKey::HttpRequestHandleRtHistogram,
            MetricsRecord::HistogramRecord(duration as f32 * 1000f32),
        ),
        MetricsItem::new(
            MetricsKey::HttpRequestTotalCount,
            MetricsRecord::CounterInc(1),
        ),
    ]));
}

#[cfg(test)]
mod tests {
    use super::*;
    use actix_web::http::header::{HeaderMap, HeaderValue};

    fn headers(values: &[(&str, &str)]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for (name, value) in values {
            headers.insert(
                actix_web::http::header::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                HeaderValue::from_str(value).unwrap(),
            );
        }
        headers
    }

    #[test]
    fn header_token_keeps_raw_authorization() {
        let headers = headers(&[("authorization", "raw-token")]);
        assert_eq!(header_token(&headers).unwrap().as_str(), "raw-token");
    }

    #[test]
    fn header_token_strips_case_insensitive_bearer_scheme() {
        for value in ["Bearer token", "bearer token", "BEARER\ttoken"] {
            let headers = headers(&[("authorization", value)]);
            assert_eq!(header_token(&headers).unwrap().as_str(), "token");
        }
    }

    #[test]
    fn header_token_supports_access_token_header() {
        let headers = headers(&[("accesstoken", "header-token")]);
        assert_eq!(header_token(&headers).unwrap().as_str(), "header-token");
    }

    #[test]
    fn authorization_has_priority_over_access_token_header() {
        let headers = headers(&[
            ("authorization", "Bearer authorization-token"),
            ("accesstoken", "access-token-header"),
        ]);
        assert_eq!(
            header_token(&headers).unwrap().as_str(),
            "authorization-token"
        );
    }
}
