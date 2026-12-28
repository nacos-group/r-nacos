use std::collections::BTreeMap;
use std::sync::Arc;

use serde::Serialize;

use crate::naming::model::Instance;

/// SD固定label：实例所属集群名，字段名大小写与Java Nacos保持一致
pub const LABEL_CLUSTER_NAME: &str = "__meta_clusterName";
/// SD固定label：实例注册时是否填写了自定义元数据（true/false）
pub const LABEL_CUSTOM_METADATA: &str = "__custom_metadata";

/// Prometheus HTTP SD协议条目：{"targets":[ip:port],"labels":{...}}
#[derive(Debug, Serialize)]
pub struct SdTarget {
    pub targets: Vec<String>,
    pub labels: BTreeMap<String, String>,
}

/// 元数据键归一化：键中"."与"-"替换为"_"，对齐Java PrometheusUtils
fn normalize_label_key(key: &str) -> String {
    key.replace('.', "_").replace('-', "_")
}

/// 单实例SD条目组装：targets为ip:port；labels含归一化元数据与固定label
fn build_sd_target(instance: &Instance) -> SdTarget {
    let mut labels = BTreeMap::new();
    for (k, v) in instance.metadata.iter() {
        let key = normalize_label_key(k);
        //固定label语义优先，跳过归一化后与固定键冲突的元数据键
        if key == LABEL_CLUSTER_NAME || key == LABEL_CUSTOM_METADATA {
            continue;
        }
        labels.insert(key, v.clone());
    }
    labels.insert(
        LABEL_CLUSTER_NAME.to_owned(),
        instance.cluster_name.clone(),
    );
    labels.insert(
        LABEL_CUSTOM_METADATA.to_owned(),
        (!instance.metadata.is_empty()).to_string(),
    );
    SdTarget {
        targets: vec![format!("{}:{}", instance.ip, instance.port)],
        labels,
    }
}

/// 组装SD响应体：裸JSON数组（Prometheus HTTP SD协议要求），空列表输出[]
pub fn build_sd_targets(instances: &[Arc<Instance>]) -> String {
    let list: Vec<SdTarget> = instances.iter().map(|i| build_sd_target(i)).collect();
    serde_json::to_string(&list).unwrap_or_else(|_| "[]".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn build_instance(
        ip: &str,
        port: u32,
        cluster: &str,
        metadata: HashMap<String, String>,
    ) -> Instance {
        let mut instance = Instance::new(ip.to_owned(), port);
        instance.cluster_name = cluster.to_owned();
        instance.metadata = Arc::new(metadata);
        instance
    }

    //U1: 元数据键归一化
    #[test]
    fn test_normalize_label_key() {
        assert_eq!(normalize_label_key("app.name"), "app_name");
        assert_eq!(normalize_label_key("region-east"), "region_east");
        assert_eq!(normalize_label_key("a.b-c.d"), "a_b_c_d");
        assert_eq!(normalize_label_key("plainKey"), "plainKey");
    }

    //U2场景1: 含元数据的实例组装
    #[test]
    fn test_build_sd_target_with_metadata() {
        let mut metadata = HashMap::new();
        metadata.insert("app.name".to_owned(), "svc".to_owned());
        metadata.insert("region-east".to_owned(), "1".to_owned());
        let instance = build_instance("10.0.0.1", 8080, "DEFAULT", metadata);
        let target = build_sd_target(&instance);
        assert_eq!(target.targets, vec!["10.0.0.1:8080".to_owned()]);
        assert_eq!(target.labels.get(LABEL_CLUSTER_NAME).unwrap(), "DEFAULT");
        assert_eq!(target.labels.get(LABEL_CUSTOM_METADATA).unwrap(), "true");
        assert_eq!(target.labels.get("app_name").unwrap(), "svc");
        assert_eq!(target.labels.get("region_east").unwrap(), "1");
        assert!(!target.labels.contains_key("app.name"));
        assert!(!target.labels.contains_key("region-east"));
    }

    //U2场景2: 无元数据的实例组装
    #[test]
    fn test_build_sd_target_without_metadata() {
        let instance = build_instance("10.0.0.2", 9090, "C1", HashMap::new());
        let target = build_sd_target(&instance);
        assert_eq!(target.targets, vec!["10.0.0.2:9090".to_owned()]);
        assert_eq!(target.labels.get(LABEL_CLUSTER_NAME).unwrap(), "C1");
        assert_eq!(target.labels.get(LABEL_CUSTOM_METADATA).unwrap(), "false");
        assert_eq!(target.labels.len(), 2);
    }

    //U2场景3: 元数据键与固定label冲突时固定label优先
    #[test]
    fn test_build_sd_target_fixed_label_priority() {
        let mut metadata = HashMap::new();
        metadata.insert(LABEL_CLUSTER_NAME.to_owned(), "HACK".to_owned());
        metadata.insert(LABEL_CUSTOM_METADATA.to_owned(), "HACK".to_owned());
        metadata.insert("k".to_owned(), "v".to_owned());
        let instance = build_instance("10.0.0.3", 7070, "DEFAULT", metadata);
        let target = build_sd_target(&instance);
        assert_eq!(target.labels.get(LABEL_CLUSTER_NAME).unwrap(), "DEFAULT");
        assert_eq!(target.labels.get(LABEL_CUSTOM_METADATA).unwrap(), "true");
        assert_eq!(target.labels.get("k").unwrap(), "v");
    }

    //U3: 空实例列表输出为空JSON数组
    #[test]
    fn test_build_sd_targets_empty() {
        let instances: Vec<Arc<Instance>> = Vec::new();
        let body = build_sd_targets(&instances);
        assert_eq!(body, "[]");
        let parsed: Vec<serde_json::Value> = serde_json::from_str(&body).unwrap();
        assert_eq!(parsed.len(), 0);
    }
}
