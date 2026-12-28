use std::sync::Arc;

use actix_web::{http::header, web, HttpRequest, HttpResponse};

use crate::common::appdata::AppShareData;
use crate::naming::core::{NamingCmd, NamingResult};
use crate::naming::NamingUtils;
use crate::openapi::prometheus::model::build_sd_targets;

/// 三个SD接口共用逻辑：鉴权、命名空间兜底、查询NamingActor、组装SD响应
async fn sd_response(
    namespace_id: Option<Arc<String>>,
    service_name: Option<Arc<String>>,
    req: HttpRequest,
    app: web::Data<Arc<AppShareData>>,
) -> HttpResponse {
    if let Err(resp) = super::check_sd_auth(&req, &app).await {
        return resp;
    }
    let namespace_id =
        namespace_id.map(|ns| Arc::new(NamingUtils::default_namespace(ns.to_string())));
    match app
        .naming_addr
        .send(NamingCmd::QuerySdInstanceList {
            namespace_id,
            service_name,
        })
        .await
    {
        Ok(Ok(NamingResult::SdInstanceList(list))) => HttpResponse::Ok()
            .insert_header(header::ContentType(mime::APPLICATION_JSON))
            .body(build_sd_targets(&list)),
        Ok(Err(e)) => HttpResponse::InternalServerError().body(e.to_string()),
        Err(e) => HttpResponse::InternalServerError().body(e.to_string()),
        _ => HttpResponse::InternalServerError().body("naming result type error"),
    }
}

/// GET /nacos/prometheus 全量接口：输出所有命名空间下所有服务的实例
pub(crate) async fn metric(
    req: HttpRequest,
    app: web::Data<Arc<AppShareData>>,
) -> HttpResponse {
    sd_response(None, None, req, app).await
}

/// GET /nacos/prometheus/namespaceId/{namespaceId} 命名空间级接口
pub(crate) async fn metric_namespace(
    req: HttpRequest,
    path: web::Path<(String,)>,
    app: web::Data<Arc<AppShareData>>,
) -> HttpResponse {
    let namespace_id = Arc::new(path.into_inner().0);
    sd_response(Some(namespace_id), None, req, app).await
}

/// GET /nacos/prometheus/namespaceId/{namespaceId}/service/{service} 服务级接口
pub(crate) async fn metric_namespace_service(
    req: HttpRequest,
    path: web::Path<(String, String)>,
    app: web::Data<Arc<AppShareData>>,
) -> HttpResponse {
    let (namespace_id, service_name) = path.into_inner();
    sd_response(
        Some(Arc::new(namespace_id)),
        Some(Arc::new(service_name)),
        req,
        app,
    )
    .await
}
